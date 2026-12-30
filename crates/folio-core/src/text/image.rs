//! Images and icons, and the boxes that stand for missing ones.

use std::sync::Arc;

use ecow::eco_format;
use folio_component::{Abs, QualifiedName, Scalar, Value};

use crate::db::data_file;
use crate::diag::{self, Diagnostic};
use crate::eval::{self, Element};
use crate::image::{LoadedImage, load_image};
use crate::style::{ComputedStyle, StyledNode, builtin_id};

use super::Collector;
use super::builder::Builder;
use super::role::is_builtin;
use super::types::{PictureAlign, PicturePoints, TextImage, TextPlaceholder, TextSource};

/// The width over the height of a box that stands for an image whose file
/// does not exist, where no style gives one: a photograph's.
pub(super) const BLANK_ASPECT: f64 = 1.5;

/// The natural width of such a box, as nothing tells the image's: about
/// what a figure takes of a page, narrowed to its lines as an image is.
pub(super) const BLANK_WIDTH: Abs = Abs::cm(12.0);

impl Collector<'_> {
    /// Appends the object of an `image` or `icon` element: its image, or
    /// the box that stands for one whose file does not exist (SPEC §7.2,
    /// #1341), which a stylesheet that hides it leaves out.
    pub(super) fn image_object(
        &mut self,
        style: &ComputedStyle,
        element: &Element,
        node: &StyledNode,
        out: &mut Builder,
    ) {
        self.picture_points(element, node);
        let missing = element.field(eval::MISSING).is_some();
        let Some(part) = node.part(crate::style::PLACEHOLDER_PART).filter(|part| {
            let display = part.style.value(self.props, builtin_id!("display"));
            missing && element.field("path").is_some() && !matches!(display, Some(Value::None))
        }) else {
            let image = self.image(element, node);
            out.object_with(style, element, node.location, None, image);
            return;
        };
        let aspect = part
            .style
            .value(self.props, builtin_id!("aspect-ratio"))
            .and_then(crate::layout::aspect_ratio)
            .unwrap_or(BLANK_ASPECT);
        let image = self.text_image(&blank_image(aspect), element, node);
        let placeholder = self.placeholder(element, part);
        out.object_with(style, element, node.location, None, Some(image));
        if let Some(object) = out.objects.last_mut() {
            object.placeholder = placeholder;
        }
    }

    /// The box that stands for an image whose file does not exist, in the
    /// style of the image's part `part`: its text is the image's `alt`, or
    /// its path where it has none.
    fn placeholder(&mut self, element: &Element, part: &StyledNode) -> Option<TextPlaceholder> {
        let given = |field: &str| match element.field(field) {
            Some(eval::Value::Str(text)) if !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        };
        let text = given("alt").or_else(|| given("path"))?;
        let mut builder = Builder::default();
        builder.push_part(&text, &part.style, element.span, TextSource::WHOLE, false);
        let paragraph = self.detached(&part.style, element, None, |this| {
            this.finish_as(builder, &part.style, element.span, part.location);
        })?;
        Some(TextPlaceholder {
            paragraph,
            style: part.style.clone(),
        })
    }

    /// The image of an `image` element, read, with the `width` and `alt`
    /// it asks for; `None`, with an error at the element, for a file that
    /// is not an image Folio reads. Evaluation checked that the file
    /// exists.
    fn image(&mut self, element: &Element, node: &StyledNode) -> Option<TextImage> {
        let Some(eval::Value::Str(path)) = element.field("path") else {
            return None;
        };
        let path = crate::project::ProjectPath::new(path.as_str())?;
        let file = data_file(self.db, self.project, path)?;
        match load_image(self.db, file) {
            Ok(loaded) => Some(self.text_image(loaded, element, node)),
            Err(message) => {
                if self.laid_out {
                    diag::report(self.db, Diagnostic::error(element.span, message.clone()));
                }
                None
            }
        }
    }

    /// Records the points of the picture `element`, an image, an icon or a
    /// drawing, where it has some or an `align-point` (SPEC §7.1).
    pub(super) fn picture_points(&mut self, element: &Element, node: &StyledNode) {
        let number = |value: &eval::Value| match value {
            eval::Value::Int(n) => Some(Scalar::new(*n as f64)),
            eval::Value::Float(n) => Some(*n),
            eval::Value::Ratio(r) => Some(Scalar::new(r.get())),
            _ => None,
        };
        let field = |own: &str, drawn: &str| element.field(own).or_else(|| element.field(drawn));
        let generated = self.is_generated(&element.name);
        let named = |own: &'static str| if generated { "" } else { own };
        let center = match field(named("center"), eval::DRAWN_CENTER) {
            Some(eval::Value::Array(xy)) => match xy.as_slice() {
                [x, y] => number(x).zip(number(y)),
                _ => None,
            },
            _ => None,
        };
        let baseline = field(named("baseline"), eval::DRAWN_BASELINE).and_then(number);
        // The `align-point` of a picture that is a margin note is the note's
        // (SPEC §7.6), and that of a drawing with text wrapped around it the
        // float's (§7.7): only an image can be in a line.
        let image = !generated && element.field("path").is_some();
        let own = match node.style.value(self.props, builtin_id!("placement")) {
            Some(Value::Keyword(k)) => k.as_str() != "margin" && (image || k.as_str() != "wrap"),
            _ => true,
        };
        let asked = node.style.value(self.props, builtin_id!("align-point"));
        let asked = asked.filter(|_| own);
        let align = match asked {
            Some(Value::Keyword(k)) => match k.as_str() {
                "top" => PictureAlign::Top,
                "center" => PictureAlign::Center,
                "bottom" => PictureAlign::Bottom,
                _ => PictureAlign::Baseline,
            },
            Some(Value::Call(_, args)) => {
                if self.laid_out
                    && let [Value::Keyword(part)] = args.as_slice()
                {
                    self.report_once(
                        eco_format!("align-point:{:?}", element.span),
                        Diagnostic::warning(
                            element.span,
                            eco_format!(
                                "a picture has no part `{part}`, which its `align-point` names, \
                                 so it stands by its baseline"
                            ),
                        )
                        .with_code(crate::layout::codes::ALIGN_POINT)
                        .with_hint("give the picture a `baseline`, or set another `align-point`"),
                    );
                }
                PictureAlign::Baseline
            }
            _ => PictureAlign::Baseline,
        };
        if center.is_some() || baseline.is_some() || align != PictureAlign::Baseline {
            let points = PicturePoints {
                center,
                baseline,
                align,
            };
            self.points.push((node.location, points));
        }
    }

    /// An image read, as an object of its paragraph: with its element's
    /// `width` and `alt`.
    fn text_image(&self, loaded: &LoadedImage, element: &Element, node: &StyledNode) -> TextImage {
        let width = node
            .style
            .value(self.props, builtin_id!("width"))
            .cloned()
            .unwrap_or(Value::Auto);
        // A `height` above zero sizes an image whose `width` does not,
        // keeping its shape: an icon is `1em` high (SPEC §7.2, #1642). A
        // drawing takes no other `height` either.
        let width = match (&width, node.style.value(self.props, builtin_id!("height"))) {
            (Value::Auto, Some(Value::Length(height)))
                if *height > Abs::zero() && loaded.size.height > Abs::zero() =>
            {
                Value::Length(loaded.size.width * (height.to_pt() / loaded.size.height.to_pt()))
            }
            _ => width,
        };
        TextImage {
            loaded: self.coloured(loaded, &node.style),
            width,
            alt: match element.field("alt") {
                Some(eval::Value::Str(alt)) => Some(alt.clone()),
                _ => None,
            },
            camera: element.field(eval::CAMERA).is_some(),
            fit: [
                builtin_id!("aspect-ratio"),
                builtin_id!("object-fit"),
                builtin_id!("object-position"),
                builtin_id!("border-radius"),
            ]
            .map(|id| {
                node.style
                    .value(self.props, id)
                    .cloned()
                    .unwrap_or(Value::Auto)
            }),
        }
    }

    /// An image read, in the colour of its text where it is an SVG drawing
    /// that paints in `currentColor` (SPEC §7.2, #1642): the `color` its
    /// style computes, as glyphs take it, so that it follows variants,
    /// steps and parts as text does.
    pub(super) fn coloured(&self, loaded: &LoadedImage, style: &ComputedStyle) -> LoadedImage {
        if !loaded.current_color {
            return loaded.clone();
        }
        let Some(Value::Color(color)) = style.value(self.props, builtin_id!("color")) else {
            return loaded.clone();
        };
        match crate::image::recolour(&loaded.image, *color) {
            Some(image) => LoadedImage {
                image,
                ..loaded.clone()
            },
            None => loaded.clone(),
        }
    }
}

/// A blank image of a shape, which sizes the box that stands for an image
/// whose file does not exist (SPEC §7.2, #1341). It is never drawn.
pub(super) fn blank_image(aspect: f64) -> LoadedImage {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
    LoadedImage {
        image: folio_component::Image::new(
            Arc::from(svg.as_bytes()),
            folio_component::ImageFormat::Svg,
        ),
        size: folio_component::Size::new(BLANK_WIDTH, BLANK_WIDTH / aspect),
        text: false,
        current_color: false,
    }
}

/// Whether an element shows an image file: an `image`, or an `icon`
/// (SPEC §7.2, #1642).
pub(super) fn is_image(name: &QualifiedName) -> bool {
    is_builtin(name, "image") || is_builtin(name, "icon")
}
