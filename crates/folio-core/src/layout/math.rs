//! Maths in layout (SPEC §8.2): every formula of a build set by
//! `folio-math`, for the paragraph builder, which sizes the chunks of
//! inline formulas as objects of their lines, and for the page builder,
//! which places displays as the content of their blocks, with the numbers
//! of their lines.
//!
//! Each formula is laid out once per world for its tree and what it is set
//! with (font, size, paint, leading): an edit lays out only the formulas
//! it changed ([`super::Cache`]).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, Color, FontId, Fragment, FragmentItem, ImageBox, Location, Path, PathItem, Point, Scalar,
    Shape, Size, SourceRef, Stroke, Value,
};
use folio_math::layout::{
    DisplayMath, InlineMath, MathFont, MathOptions, MissingGlyph, layout_display, layout_inline,
    layout_text,
};
use folio_math::tex::Locator;
use folio_syntax::{DiagSpan, Span, SubRange, SyntaxKind};

mod draw;
pub(super) use self::draw::{
    from_bez, lower_drawing, placed_kind, resolve_placed, shown_spans, state_items,
};

pub(super) use self::draw::label_paragraphs;
pub use self::draw::resolved;
pub(crate) use self::draw::{ChangedLabel, redraw, relook, resolve_again};
pub use self::draw::{
    MAX_BACKDROP_STACK, Refit, backdrop, backdrop_slice, background_grid, clip_below,
    drawing_items, grid_slice, refitted, resolve_backdrop, trim_grid,
};

use super::Cache;
use super::cache::CachedMath;
use super::flow::Placeholder;
use super::length;
use super::paragraph::{ObjectBreak, ObjectMetrics, PicturePlace, PicturePoint, TextLevel};
use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::fonts::{Fonts, MATH_FONT, Request, chosen_family, fonts};
use crate::image::MAX_SIDE;
use crate::pipeline::{resolution, step_styled};
use crate::resolve::{Resolution, Target};
use crate::span_map::source_ref;
use crate::style::{ComputedStyle, Properties};
use crate::text::{
    Collected, PictureAlign, PicturePoints, TextImage, TextMath, TextObject, TextSlide,
    collect_text, text,
};

/// How far apart an equation and its number are at least, in ems.
const NUMBER_GUTTER: f64 = 0.5;

/// The objects of a build that are not text, sized (SPEC §7.2, §8.2): the
/// formulas laid out, by their index in
/// [`Text::maths`](crate::text::Text::maths), and the images, by their
/// element instance.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Maths {
    /// Each formula, or `None` where no math font could set it.
    pub formulas: EcoVec<Option<LaidMath>>,
    /// Each image of the build's paragraphs, sized.
    pub images: Images,
    /// Each drawing of the build's paragraphs, laid out (SPEC §9).
    pub drawings: Images,
}

/// The images of a build sized, by the location of their elements.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct Images(HashMap<Location, LaidImage>);

impl Images {
    /// The one at `location`.
    pub(super) fn get(&self, location: Location) -> Option<&LaidImage> {
        self.0.get(&location)
    }

    /// Adds the one at `location`.
    pub(super) fn insert(&mut self, location: Location, laid: LaidImage) {
        self.0.insert(location, laid);
    }
}

impl Hash for Images {
    /// Independent of the map's order: the sum of a hash of each entry.
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut sum: u64 = 0;
        for entry in &self.0 {
            let mut hasher = super::flow::Fx::default();
            entry.hash(&mut hasher);
            sum = sum.wrapping_add(hasher.finish());
        }
        state.write_usize(self.0.len());
        state.write_u64(sum);
    }
}

/// An image sized as an object of its line: its size, and what it draws
/// from the start of its baseline, which is its bottom edge.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct LaidImage {
    /// Its size in its line.
    pub metrics: ObjectMetrics,
    /// The image, drawn above the baseline.
    pub items: EcoVec<(Point, FragmentItem)>,
    /// For an image whose file does not exist, the box drawn in its place
    /// (SPEC §7.2, #1341), which `items` hold at this size.
    pub placeholder: Option<Arc<Placeholder>>,
    /// For a drawing, the drawing resolved, which `items` lower (SPEC
    /// §9.4); `None` for an image.
    pub drawing: Option<Arc<resolved::ResolvedDrawing>>,
    /// For the drawing of an animation's state with sampled frames (SPEC
    /// §10.3), its other states resolved in the same box, the state at
    /// `from` first, for the writers that show each frame; empty for any
    /// other drawing, and where the states keep boxes of their own.
    pub states: EcoVec<Arc<resolved::ResolvedDrawing>>,
    /// For a drawing or a slide's picture whose size its lines' width
    /// sets, what sizes it in lines of another width (#1866).
    pub fit: Option<Arc<LineFit>>,
}

impl LaidImage {
    /// The slide's page that a slide's picture draws.
    pub(super) fn picture(&self) -> Option<&Fragment> {
        match self.items.first()? {
            (_, FragmentItem::Group(group)) => Some(group),
            _ => None,
        }
    }
}

/// What sizes a drawing or a slide's picture whose size depends on the
/// width of its lines, in lines of any width (SPEC §7.2, D-1866-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) enum LineFit {
    /// A drawing whose `width` is a part of its line's (D-1141-1).
    Drawing(draw::DrawingFit),
    /// The picture of a handout's slide (SPEC §10.4).
    Slide {
        slide: TextSlide,
        picture: Option<Fragment>,
        /// The slide's source and element instance.
        span: Span,
        location: Location,
    },
}

impl LineFit {
    /// It in lines `line` wide, the first indented by `indent`.
    pub(super) fn at(&self, line: Abs, indent: Abs, cache: &Cache) -> LaidImage {
        self.checked(line, indent, cache).0
    }

    /// It as [`Self::at`] lays it out, with the warnings its layout gives.
    pub(super) fn checked(
        &self,
        line: Abs,
        indent: Abs,
        cache: &Cache,
    ) -> (LaidImage, Vec<Diagnostic>) {
        match self {
            Self::Drawing(fit) => fit.at(line, cache),
            Self::Slide {
                slide,
                picture,
                span,
                location,
            } => (
                laid_slide(slide, picture.as_ref(), *span, *location, line, indent),
                Vec::new(),
            ),
        }
    }

    /// The width that sizes it in lines `line` wide, the first indented by
    /// `indent`, where [`Self::at`] is given no indent: a slide's picture
    /// without a width is as wide as the first line leaves.
    pub(super) fn unindented(&self, line: Abs, indent: Abs) -> Abs {
        match self {
            Self::Slide { slide, .. } if slide.width == Value::Auto => {
                (line - indent.max(Abs::zero())).max(Abs::zero())
            }
            _ => line,
        }
    }

    /// The width of the lines whose part it takes is `width`: `None` where it
    /// takes no part of them.
    pub(super) fn line_of(&self, width: Abs) -> Option<Abs> {
        let part = match self {
            Self::Drawing(fit) => fit.of_line(),
            Self::Slide { slide, .. } => match &slide.width {
                Value::Ratio(ratio) => ratio.get(),
                Value::Auto => 1.0,
                value => crate::style::number(value)?,
            },
        };
        (part > 0.0).then(|| width / part)
    }
}

/// A formula laid out.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum LaidMath {
    /// An inline formula, in chunks.
    Inline(Arc<InlineMath>),
    /// A display, with its numbers.
    Display(Arc<Display>),
}

impl LaidMath {
    /// What its font could not set.
    fn missing(&self) -> &[MissingGlyph] {
        match self {
            Self::Inline(math) => &math.missing,
            Self::Display(display) => &display.math.missing,
        }
    }
}

/// A display and the numbers of its lines.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Display {
    /// The formula.
    pub math: Arc<DisplayMath>,
    /// The number of each line, where it has one.
    pub lines: Vec<Option<Number>>,
    /// The number of the whole equation, where it has one: beside its only
    /// line, or centred beside its lines.
    pub whole: Option<Number>,
}

impl Display {
    /// How far it reaches above the baseline of its first line and below
    /// that of its last, with its numbers, in a block whose content is
    /// `width` wide and whose text is of `size`, as layout sets it there.
    pub fn reach(&self, width: Abs, size: Abs) -> (Abs, Abs) {
        display_content(self, width, size, None).reach()
    }
}

/// What a display takes on a side where another one is next to it, so that
/// two in a row stand apart as two paragraphs would (SPEC §8.2, D-1981-1).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct InRow {
    /// Half its leading, and what it lacks to reach as far from its
    /// baseline as its text would: dropped at a page break, as leading is.
    pub lead: Abs,
    /// The space `space-before` or `space-after` gives it where it is
    /// `auto`, which collapses as other spaces do.
    pub space: Abs,
}

impl InRow {
    /// The space that `auto` gives a display beside another, in ems: that
    /// between paragraphs in the base stylesheet.
    const SPACE: f64 = 0.5;

    /// What stands between two displays, this one below the first and
    /// `other` above the second, but for spaces with a length.
    pub fn beside(self, other: Self) -> Self {
        Self {
            lead: self.lead + other.lead,
            space: self.space.max(other.space),
        }
    }
}

/// What a display whose block is styled by `style` takes above and below it
/// beside another, where it reaches as far above its first baseline and
/// below its last as `reach` says.
pub fn in_row(
    fonts: &Fonts,
    style: &ComputedStyle,
    props: &Properties,
    reach: (Abs, Abs),
) -> (InRow, InRow) {
    in_row_with(&mut super::FaceMetrics::new(fonts), style, props, reach)
}

/// [`in_row`], with the metrics of `faces` read once.
pub(super) fn in_row_with(
    faces: &mut super::FaceMetrics<'_>,
    style: &ComputedStyle,
    props: &Properties,
    reach: (Abs, Abs),
) -> (InRow, InRow) {
    let request = Request::of(style, props);
    let select = |family: &EcoString| faces.fonts.select(family, request.variant);
    let face = request.families.iter().find_map(select);
    let heights = face
        .and_then(|face| faces.get(face))
        .unwrap_or(super::FALLBACK_HEIGHTS);
    let size = length(style, props, "font-size");
    let leading = length(style, props, "leading").max(Abs::zero()) / 2.0;
    let side = |text: f64, reach: Abs, space: &str| InRow {
        lead: leading + (size * text - reach).max(Abs::zero()),
        space: match style.value(props, super::builtin(props, space)) {
            Some(Value::Auto) => size * InRow::SPACE,
            _ => Abs::zero(),
        },
    };
    (
        side(heights.ascent, reach.0, "space-before"),
        side(heights.descent, reach.1, "space-after"),
    )
}

/// An equation's number, set.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Number {
    /// How wide it is.
    pub width: Abs,
    /// How far it reaches above its baseline.
    pub ascent: Abs,
    /// How far it reaches below it.
    pub descent: Abs,
    /// What it draws, from the start of its baseline.
    pub items: EcoVec<(Point, FragmentItem)>,
}

impl Maths {
    /// The size of an object of a paragraph that is a chunk of an inline
    /// formula.
    pub fn object(
        &self,
        object: &TextObject,
    ) -> Option<(ObjectMetrics, &EcoVec<(Point, FragmentItem)>)> {
        // The space a dynamic element keeps beside what it shows (SPEC
        // §10.5): it binds to the text before it and draws nothing.
        if let Some(spacer) = object.spacer {
            static NOTHING: std::sync::LazyLock<EcoVec<(Point, FragmentItem)>> =
                std::sync::LazyLock::new(EcoVec::new);
            let metrics = ObjectMetrics {
                width: spacer.width,
                ascent: spacer.height,
                descent: Abs::zero(),
                shift: Abs::zero(),
                binds: true,
                after: None,
                place: None,
            };
            return Some((metrics, &NOTHING));
        }
        if object.image.is_some() || object.slide.is_some() {
            let laid = self.images.0.get(&object.location)?;
            return Some((laid.metrics, &laid.items));
        }
        if object.drawing.is_some() {
            let laid = self.drawings.0.get(&object.location)?;
            return Some((laid.metrics, &laid.items));
        }
        let chunk = object.math?;
        let Some(Some(LaidMath::Inline(math))) = self.formulas.get(chunk.formula) else {
            return None;
        };
        let laid = math.chunks.get(chunk.chunk)?;
        let metrics = ObjectMetrics {
            width: laid.width,
            ascent: laid.ascent,
            descent: laid.descent,
            shift: Abs::zero(),
            binds: true,
            after: laid.after.map(|after| ObjectBreak {
                penalty: after.penalty,
                space: after.space,
            }),
            place: None,
        };
        Some((metrics, &laid.items))
    }

    /// What draws the box that stands for the image of an object whose
    /// file does not exist (SPEC §7.2, #1341), at whatever size it has.
    pub(super) fn placeholder(&self, object: &TextObject) -> Option<Arc<Placeholder>> {
        object.placeholder.as_ref()?;
        self.images.0.get(&object.location)?.placeholder.clone()
    }

    /// The picture of a handout's slide as layout sets it in its line
    /// (SPEC §10.4): the slide's page, scaled and framed, at the top left
    /// of its box.
    pub fn slide(&self, location: Location) -> Option<&Fragment> {
        self.images.0.get(&location)?.picture()
    }

    /// The drawings and slide pictures whose size their lines' width sets,
    /// by location.
    pub(super) fn fitted(&self) -> impl Iterator<Item = (Location, &LaidImage)> {
        (self.drawings.0.iter())
            .chain(&self.images.0)
            .filter(|(_, laid)| laid.fit.is_some())
            .map(|(location, laid)| (*location, laid))
    }

    /// What sizes a drawing or a slide's picture in lines of another
    /// width, for one whose size depends on it.
    pub(super) fn fit(&self, object: &TextObject) -> Option<&Arc<LineFit>> {
        let of = match (&object.drawing, &object.slide) {
            (Some(_), _) => &self.drawings,
            (None, Some(_)) => &self.images,
            (None, None) => return None,
        };
        of.0.get(&object.location)?.fit.as_ref()
    }

    /// The sizes of a paragraph's objects as the paragraph builder reads
    /// them, or none when no object of it is a formula or an image.
    pub fn metrics(&self, objects: &[TextObject]) -> EcoVec<ObjectMetrics> {
        if !objects.iter().any(sized) {
            return EcoVec::new();
        }
        objects
            .iter()
            .map(|o| self.object(o).map(|(m, _)| m).unwrap_or_default())
            .collect()
    }

    /// The drawing of the object at `location` resolved (SPEC §9.4): what
    /// its fragments lower, which the DrawingML writer reads.
    pub fn drawing(&self, location: Location) -> Option<&Arc<resolved::ResolvedDrawing>> {
        self.drawings.0.get(&location)?.drawing.as_ref()
    }

    /// The other sampled states of the animation whose shown state is the
    /// drawing at `location` (SPEC §10.3), each resolved in the box that
    /// drawing has, the state at `from` first: what each frame shows.
    /// Empty where it has no frames or its states keep boxes of their own.
    pub fn drawing_states(&self, location: Location) -> &[Arc<resolved::ResolvedDrawing>] {
        self.drawings
            .0
            .get(&location)
            .map_or(&[], |laid| laid.states.as_slice())
    }

    /// The animations among the drawings with sampled frames, each with
    /// its states in its box (SPEC §10.3), by the location of the drawing
    /// that shows each.
    pub(super) fn frames(&self) -> impl Iterator<Item = (Location, &LaidImage)> {
        self.drawings
            .0
            .iter()
            .filter(|(_, laid)| !laid.states.is_empty())
            .map(|(location, laid)| (*location, laid))
    }

    /// The display at an index.
    pub fn display(&self, index: usize) -> Option<&Arc<Display>> {
        match self.formulas.get(index)? {
            Some(LaidMath::Display(display)) => Some(display),
            _ => None,
        }
    }
}

/// The formulas of a build laid out, or `None` when the document could not
/// be styled. Reports characters the math font has no glyph for. The
/// [`lines`](super::lines) query calls it, and each formula is memoised in
/// the layout cache.
pub(super) fn maths(db: &dyn Db, build: Build<'_>) -> Option<Maths> {
    let collected = collect_text(db, build).as_ref()?;
    let resolution = resolution(db, build)?;
    let fonts = fonts(db, build.project(db));
    let images = images(db, build, collected)?;
    if collected.maths.is_empty() {
        let formulas = EcoVec::new();
        let drawings = draw::drawings(db, build, collected, &formulas, &images);
        return Some(Maths {
            formulas,
            images,
            drawings,
        });
    }
    // The faces of the `math-font` chains, each chosen and checked once.
    let mut chosen: HashMap<EcoVec<EcoString>, Option<ChosenFont>> = HashMap::new();
    let mut reported: HashSet<(Span, EcoString)> = HashSet::new();
    // Where each LaTeX formula's texts were written, read once a formula.
    let mut locators: HashMap<Span, Option<Locator>> = HashMap::new();
    let mut unset_numbers: HashSet<EcoString> = HashSet::new();
    // Word and PowerPoint set the limits of a sum in a line beside its sign,
    // so the layout their files are measured by does too (D-1333-3).
    let office = matches!(
        build.target(db),
        folio_component::Target::Docx | folio_component::Target::Pptx
    );
    let formulas = collected
        .maths
        .iter()
        .map(|m| {
            db.unwind_if_revision_cancelled();
            let chosen = chosen
                .entry(m.settings.families.clone())
                .or_insert_with(|| choose_font(db, fonts, &m.settings.families, m.span))
                .clone()?;
            let bold = m.settings.bold;
            let (name, regular) = (chosen.name, chosen.font);
            let mut options = MathOptions {
                bold,
                font: regular.clone(),
                size: m.settings.size,
                fill: m.settings.fill.clone(),
                leading: m.settings.leading,
                vector: m.settings.vector,
                number: m.settings.number,
                display_style: m.display_style(),
                limits_beside: office && !m.display,
            };
            // Bold in a bold face of the font, where it has every sign of the
            // formula, else by the letters and digits of the regular one
            // (D-2056-1).
            if let Some(heavy) = chosen.bold.filter(|_| bold) {
                let whole = MathOptions {
                    bold: false,
                    font: heavy,
                    ..options.clone()
                };
                let cache = db.layout_cache();
                let (laid, _) = lay_out(cache, m, &whole, regular.clone(), resolution);
                if laid.missing().is_empty() {
                    options = whole;
                }
            }
            let (laid, unset) = lay_out(db.layout_cache(), m, &options, regular, resolution);
            // Each number once a build, however many formulas it numbers.
            for text in unset
                .into_iter()
                .filter(|t| unset_numbers.insert(t.clone()))
            {
                diag::report(
                    db,
                    Diagnostic::warning(
                        m.span,
                        eco_format!(
                            "the math font {name} cannot set the equation number `{text}`, \
                             so it is left out"
                        ),
                    ),
                );
            }
            for glyph in laid.missing() {
                if reported.insert((glyph.span, glyph.text.clone())) {
                    let at = if glyph.span.is_detached() {
                        m.span.into()
                    } else {
                        tex_span(db, build, &mut locators, glyph.span, &glyph.text)
                            .unwrap_or_else(|| glyph.span.into())
                    };
                    diag::report(
                        db,
                        Diagnostic::warning(
                            at,
                            eco_format!(
                                "the math font {name} has no glyph for `{}`, so it is left out",
                                glyph.text
                            ),
                        ),
                    );
                }
            }
            Some(laid)
        })
        .collect();
    // Drawings after formulas: their labels' inline maths read them.
    let drawings = draw::drawings(db, build, collected, &formulas, &images);
    Some(Maths {
        formulas,
        images,
        drawings,
    })
}

/// Whether layout sizes an object: a chunk of a formula, an image or a
/// drawing.
pub(super) fn sized(object: &TextObject) -> bool {
    object.math.is_some()
        || object.image.is_some()
        || object.slide.is_some()
        || object.drawing.is_some()
        || object.spacer.is_some()
}

/// The images of a build's paragraphs sized in the lines of their
/// paragraphs, which are as wide as the content of their blocks in the
/// default master's body (SPEC §7.2): as wide as `width` asks, a length or
/// a part of the lines' width, with the height that keeps the image's
/// shape; with `width: auto`, at its natural size, narrowed to the width
/// the paragraph's first line leaves where it is wider. `None` when the document could not be styled.
fn images(db: &dyn Db, build: Build<'_>, collected: &Collected) -> Option<Images> {
    let mut images = HashMap::new();
    if !collected.paragraphs.iter().any(|p| {
        p.objects
            .iter()
            .any(|o| o.image.is_some() || o.slide.is_some())
    }) {
        return Some(Images(images));
    }
    let styled = step_styled(db, build)?;
    let props = &styled.properties;
    let body = super::PageMaster::of(&styled.page, props).body.size.width;
    let host = super::component_host(db, build.project(db));
    let (slots, _) = super::flow::slots(
        &collected.root,
        &collected.notes,
        props,
        body,
        collected.paragraphs.len(),
        &collected.maths,
        &collected.pictures,
        &super::Containers::new(host.as_ref(), styled, build.target(db)),
    );
    // The pictures of a handout's slides (SPEC §10.4), which a PDF handout
    // draws and a Word handout writes as pictures; a PowerPoint handout
    // leaves its slides out with the text stage's warning.
    let draws = matches!(
        build.target(db),
        folio_component::Target::Pdf | folio_component::Target::Docx
    );
    let pictures = if draws
        && collected
            .paragraphs
            .iter()
            .any(|p| p.objects.iter().any(|o| o.slide.is_some()))
    {
        super::page::handout_slides(db, build).as_ref()
    } else {
        None
    };
    let mut warned = build.is_pass(db) || !draws;
    let places = Places::new(collected);
    let mut metrics = None;
    for (paragraph, slot) in collected.paragraphs.iter().zip(&slots) {
        if !paragraph
            .objects
            .iter()
            .any(|o| o.image.is_some() || o.slide.is_some())
        {
            continue;
        }
        // Hanging markers' gutter takes no width from the line.
        let indent = match paragraph.hang {
            Some(_) => Abs::zero(),
            None => length(&paragraph.style, props, "indent"),
        };
        for object in &paragraph.objects {
            if let Some(slide) = &object.slide {
                let picture = pictures.and_then(|p| p.get(object.location));
                if picture.is_none() && !warned {
                    warned = true;
                    diag::report(
                        db,
                        Diagnostic::warning(
                            object.span,
                            "this slide could not be laid out for the handout, so it and any \
                             other such slide show an empty frame",
                        )
                        .with_hint("build the deck to see what stops the slide"),
                    );
                }
                images.insert(
                    object.location,
                    LaidImage {
                        fit: (!matches!(slide.width, Value::Length(_))).then(|| {
                            Arc::new(LineFit::Slide {
                                slide: slide.clone(),
                                picture: picture.cloned(),
                                span: object.span,
                                location: object.location,
                            })
                        }),
                        ..laid_slide(
                            slide,
                            picture,
                            object.span,
                            object.location,
                            slot.width,
                            indent,
                        )
                    },
                );
                continue;
            }
            let Some(image) = &object.image else {
                continue;
            };
            let place = places.image(object.location);
            let mut laid = laid_image(image, object.location, slot.width, indent, place);
            if let Some(placeholder) = &object.placeholder
                && let Some(text) = text(db, build)
                && let Some(label) = text.paragraphs.get(placeholder.paragraph)
            {
                let metrics = metrics
                    .get_or_insert_with(|| super::FaceMetrics::new(fonts(db, build.project(db))));
                let placeholder =
                    Placeholder::new(label, &placeholder.style, image, props, metrics);
                laid.items = placeholder.items(laid.metrics, db.layout_cache());
                laid.placeholder = Some(Arc::new(placeholder));
            }
            images.insert(object.location, laid);
        }
    }
    Some(Images(images))
}

/// An image of the element instance at `location` sized in lines `line`
/// wide, in a paragraph whose first line is indented by `indent`.
/// `place` is where its own points are ([`Places::image`]).
pub(super) fn laid_image(
    image: &TextImage,
    location: Location,
    line: Abs,
    indent: Abs,
    place: Option<PicturePlace>,
) -> LaidImage {
    let size = image_size(image, line, indent);
    let (view, view_size, radii) = image_view(image, size);
    let metrics = ObjectMetrics {
        width: size.width,
        ascent: size.height,
        descent: Abs::zero(),
        shift: Abs::zero(),
        binds: false,
        after: None,
        place: None,
    };
    let item = FragmentItem::Image(
        ImageBox::new(size, image.loaded.image.clone(), location)
            .with_view(view, view_size)
            .with_radii(radii),
    );
    let items = EcoVec::from([(Point::new(Abs::zero(), -size.height), item)]);
    LaidImage {
        metrics: metrics.placed(place),
        items,
        placeholder: None,
        drawing: None,
        states: EcoVec::new(),
        fit: None,
    }
}

/// Where the pictures of a build's paragraphs with points of their own, or
/// an `align-point`, are placed in their lines (SPEC §7.1).
pub(super) struct Places(HashMap<Location, PicturePoints>);

impl Places {
    pub(super) fn new(collected: &Collected) -> Self {
        Self(collected.points.iter().copied().collect())
    }

    /// The place of the image at `location`.
    fn image(&self, location: Location) -> Option<PicturePlace> {
        let points = *self.0.get(&location)?;
        // Given from the top; a place is above the foot.
        let up = |y: Scalar| share(1.0 - y.get());
        Some(place(
            points.align,
            points.center.map(|(x, y)| (share(x.get()), up(y))),
            points.baseline.map(up),
        ))
    }

    /// The place of the drawing at `location`, laid out as `resolved`.
    pub(super) fn drawing(
        &self,
        location: Location,
        resolved: &resolved::ResolvedDrawing,
    ) -> Option<PicturePlace> {
        Some(drawing_place(*self.0.get(&location)?, resolved))
    }

    /// The points of the picture at `location`, where it has any.
    pub(super) fn points(&self, location: Location) -> Option<PicturePoints> {
        self.0.get(&location).copied()
    }
}

/// The place of a drawing with its own `points`, laid out as `resolved`.
pub(super) fn drawing_place(
    points: PicturePoints,
    resolved: &resolved::ResolvedDrawing,
) -> PicturePlace {
    // No further off than a picture may be large.
    let by = |by: Abs| PicturePoint {
        share: Scalar::ZERO,
        by: by.clamp(-Abs::pt(MAX_SIDE), Abs::pt(MAX_SIDE)),
    };
    let [x, y] = resolved.unit;
    let up = |v: Scalar| by(Abs::pt(v.get() * y.get()) - resolved.offset.y);
    let across = |v: Scalar| by(Abs::pt(v.get() * x.get()) + resolved.offset.x);
    place(
        points.align,
        points.center.map(|(x, y)| (across(x), up(y))),
        points.baseline.map(up),
    )
}

/// A share of a picture's side.
fn share(share: f64) -> PicturePoint {
    PicturePoint {
        share: Scalar::new(share),
        by: Abs::zero(),
    }
}

/// The place of a picture with its `center` and `baseline` in its box.
fn place(
    align: PictureAlign,
    center: Option<(PicturePoint, PicturePoint)>,
    baseline: Option<PicturePoint>,
) -> PicturePlace {
    let beside_text = match align {
        PictureAlign::Baseline => None,
        PictureAlign::Bottom => Some((PicturePoint::default(), TextLevel::Baseline)),
        PictureAlign::Top => Some((share(1.0), TextLevel::Capitals)),
        PictureAlign::Center => {
            let middle = center.map_or(share(0.5), |(_, y)| y);
            Some((middle, TextLevel::Middle))
        }
    };
    PicturePlace {
        center: center.map(|(x, _)| x),
        baseline: baseline.unwrap_or_default(),
        beside_text,
    }
}

/// The picture of a slide of a handout (SPEC §10.4) in lines `line` wide,
/// the first indented by `indent`: the slide's page, `picture`, scaled to
/// the width its `#slide` element asks for (a ratio or number of the
/// line's width, as an image's), or with `width: auto` all the width the
/// first line leaves, keeping its shape, and framed by a hairline. Where the deck could not be laid out, an
/// empty frame of a 16:9 slide.
pub(super) fn laid_slide(
    slide: &TextSlide,
    picture: Option<&Fragment>,
    span: Span,
    location: Location,
    line: Abs,
    indent: Abs,
) -> LaidImage {
    let max = Abs::pt(MAX_SIDE);
    // A ratio is of the line's width, as an image's is; with none, the
    // width its paragraph's first line leaves, so that it fits there.
    let first = (line - indent.max(Abs::zero())).max(Abs::zero());
    let natural = picture.map_or_else(
        || Size::new(Abs::pt(960.0), Abs::pt(540.0)),
        |picture| picture.size,
    );
    let width = match &slide.width {
        Value::Length(length) => *length,
        Value::Ratio(ratio) => line * ratio.get(),
        value => crate::style::number(value).map_or(first, |number| line * number),
    }
    .max(Abs::zero())
    .min(max);
    let scale = if natural.width > Abs::zero() {
        width.to_pt() / natural.width.to_pt()
    } else {
        0.0
    };
    let size = Size::new(width, (natural.height * scale).max(Abs::zero()).min(max));
    let metrics = ObjectMetrics {
        width: size.width,
        ascent: size.height,
        descent: Abs::zero(),
        shift: Abs::zero(),
        binds: false,
        after: None,
        place: None,
    };
    let mut group = match picture {
        Some(picture) => scaled(picture, scale),
        None => Fragment::new(size),
    };
    group.size = size;
    group.source = source_ref(span);
    group.instance = location.instance;
    // A hairline around the slide, which shows its edge on white paper,
    // inside its box, so that a picture of the box shows all of it.
    let hairline = Abs::pt(0.5);
    let frame = Shape::stroked(
        Path::rect(
            (size.width - hairline).max(Abs::zero()),
            (size.height - hairline).max(Abs::zero()),
        ),
        Stroke::solid(Color::rgb(0x80, 0x80, 0x80), hairline),
    );
    group.items.push((
        Point::new(hairline / 2.0, hairline / 2.0),
        FragmentItem::shape(frame, SourceRef::DETACHED),
    ));
    let items = EcoVec::from([(
        Point::new(Abs::zero(), -size.height),
        FragmentItem::Group(group),
    )]);
    LaidImage {
        metrics,
        items,
        placeholder: None,
        drawing: None,
        states: EcoVec::new(),
        fit: None,
    }
}

/// `fragment` scaled by `k` about its top-left corner: its size, the
/// positions and sizes of what it holds, its glyphs' size, its paths and
/// their strokes.
pub fn scaled(fragment: &Fragment, k: f64) -> Fragment {
    let point = |p: Point| Point::new(p.x * k, p.y * k);
    let size = |s: Size| Size::new(s.width * k, s.height * k);
    let mut out = fragment.clone();
    out.size = size(fragment.size);
    // Nothing sizes a scaled picture in its lines.
    out.line = None;
    out.first_baseline = fragment.first_baseline * k;
    out.last_baseline = fragment.last_baseline * k;
    out.items = fragment
        .items
        .iter()
        .map(|(at, item)| {
            let mut item = item.clone();
            match &mut item {
                FragmentItem::Group(group) => *group = scaled(group, k),
                FragmentItem::Text(run) => run.size = run.size * k,
                FragmentItem::Shape { shape, .. } => {
                    for segment in shape.path.0.make_mut() {
                        *segment = match *segment {
                            PathItem::MoveTo(p) => PathItem::MoveTo(point(p)),
                            PathItem::LineTo(p) => PathItem::LineTo(point(p)),
                            PathItem::CubicTo(a, b, c) => {
                                PathItem::CubicTo(point(a), point(b), point(c))
                            }
                            PathItem::ClosePath => PathItem::ClosePath,
                        };
                    }
                    if let Some(stroke) = &mut shape.stroke {
                        stroke.thickness = stroke.thickness * k;
                        if let Some(dash) = &mut stroke.dash {
                            for length in dash.array.make_mut() {
                                *length = *length * k;
                            }
                            dash.phase = dash.phase * k;
                        }
                    }
                }
                FragmentItem::Object(object) => {
                    object.size = size(object.size);
                    object.baseline = object.baseline * k;
                }
                FragmentItem::Image(image) => *image = image.clone().scaled(k),
                _ => {}
            }
            (point(*at), item)
        })
        .collect();
    out
}

/// The size of an image's box in lines `line` wide, as layout gives it,
/// which the Office writers read too. `indent` is the indent of their
/// paragraph's first line: `width: auto` narrows an image to the width
/// that line leaves, so that it fits on any line. Both sides are at most
/// the largest side layout gives an object.
pub fn image_size(image: &TextImage, line: Abs, indent: Abs) -> Size {
    let max = Abs::pt(MAX_SIDE);
    let natural = image.loaded.size;
    let line = line.max(Abs::zero());
    let width = match &image.width {
        Value::Length(length) => *length,
        Value::Ratio(ratio) => line * ratio.get(),
        value => match crate::style::number(value) {
            Some(number) => line * number,
            None => natural.width.min(line - indent.max(Abs::zero())),
        },
    }
    .max(Abs::zero())
    .min(max);
    // Its box's own shape (`aspect-ratio`, #1633), else the image's.
    let height = match aspect_ratio(&image.fit[0]) {
        Some(aspect) => width / aspect,
        None if natural.width > Abs::zero() => {
            natural.height * (width.to_pt() / natural.width.to_pt())
        }
        None => natural.height,
    };
    Size::new(width, height.max(Abs::zero()).min(max))
}

/// An image's box's width over its height, where `aspect-ratio` gives
/// one greater than zero.
pub(crate) fn aspect_ratio(value: &Value) -> Option<f64> {
    let ratio = match value {
        Value::Ratio(r) => r.get(),
        value => crate::style::number(value)?,
    };
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

/// Where an image is drawn in its box `size` large, and the box's
/// corners that clip it (SPEC §7.2, #1633): the whole image's top-left
/// corner from the box's and its size, as `object-fit` scales it
/// (stretched to the box with `fill`, whole inside it with `contain`,
/// covering it with `cover`) and `object-position` places it in the room
/// the box leaves along each axis (centred where it says nothing); and
/// the box's `border-radius`, fitted to it.
pub fn image_view(image: &TextImage, size: Size) -> (Point, Size, [Abs; 4]) {
    let natural = image.loaded.size;
    let fit = match &image.fit[1] {
        Value::Keyword(k) => k.as_str(),
        _ => "fill",
    };
    let view_size = match fit {
        "contain" | "cover" if natural.width > Abs::zero() && natural.height > Abs::zero() => {
            let (kx, ky) = (
                size.width.to_pt() / natural.width.to_pt(),
                size.height.to_pt() / natural.height.to_pt(),
            );
            let k = match fit {
                "contain" => kx.min(ky),
                _ => kx.max(ky),
            };
            Size::new(natural.width * k, natural.height * k)
        }
        _ => size,
    };
    // Along one axis: a ratio of the room left, a length from the start,
    // or a keyword.
    let place = |value: Option<&Value>, room: Abs| match value {
        Some(Value::Ratio(r)) => room * r.get(),
        Some(Value::Length(length)) => *length,
        Some(Value::Keyword(k)) => match k.as_str() {
            "left" | "top" => Abs::zero(),
            "right" | "bottom" => room,
            _ => room / 2.0,
        },
        _ => room / 2.0,
    };
    let (across, down) = match &image.fit[2] {
        Value::Array(items) => (items.first(), items.get(1)),
        // One keyword of the vertical axis places the image down the box.
        value @ Value::Keyword(k) if matches!(k.as_str(), "top" | "bottom") => (None, Some(value)),
        Value::Auto => (None, None),
        value => (Some(value), None),
    };
    let view = Point::new(
        place(across, size.width - view_size.width),
        place(down, size.height - view_size.height),
    );
    let radius = super::master::radii(Some(&image.fit[3]));
    let side = size.width.min(size.height).max(Abs::zero());
    let radii = folio_draw::fit_radii(
        size.width.to_pt(),
        size.height.to_pt(),
        radius.map(|r| r.resolve(side).to_pt()),
    )
    .map(Abs::pt);
    (view, view_size, radii)
}

/// The radii an image's `border-radius` gives its box's corners, as
/// lengths and shares of the shorter side, for writers that resolve them
/// at another size (#1633).
pub fn image_radii(image: &TextImage) -> [super::master::Radius; 4] {
    super::master::radii(Some(&image.fit[3]))
}

/// The font of a `math-font` chain.
#[derive(Debug, Clone)]
struct ChosenFont {
    font: MathFont,
    /// The bold face of its family, where it has one (D-2056-1).
    bold: Option<MathFont>,
    /// Its family.
    name: EcoString,
}

/// The face of a `math-font` chain (SPEC §8.2): the first family the
/// build has, or New Computer Modern Math, which is bundled, when it has
/// none or the face cannot be read; with its family's name. Warns when no
/// family of the chain is available, when its face cannot be read, and
/// when the face has no MATH table. `None`, with a warning, when not even
/// the fallback can be read: the formulas are left out.
fn choose_font(
    db: &dyn Db,
    fonts: &Fonts,
    families: &[EcoString],
    span: Span,
) -> Option<ChosenFont> {
    let variant = folio_fonts::FontVariant::default();
    let found = chosen_family(fonts, families);
    let (face, name) = match found {
        Some(found) => found,
        None => {
            if !families.is_empty() {
                let names: Vec<String> = families.iter().map(|f| format!("`{f}`")).collect();
                diag::report(
                    db,
                    Diagnostic::warning(
                        span,
                        eco_format!(
                            "no family of `math-font` ({}) is available, so maths is set in {MATH_FONT}",
                            names.join(", ")
                        ),
                    )
                    .with_hint("lock the font in `folio.lock`, or put it in the project's `fonts` directory"),
                );
            }
            match fonts.select(MATH_FONT, variant) {
                Some(face) => (face, EcoString::from(MATH_FONT)),
                None => {
                    report_unreadable(db, span);
                    return None;
                }
            }
        }
    };
    let (font, face, name) = match math_font(db, fonts, face) {
        Some(font) => (font, face, name),
        // A family that cannot be read falls back to the bundled font.
        None if name != MATH_FONT => {
            let fallback = fonts
                .select(MATH_FONT, variant)
                .and_then(|face| Some((math_font(db, fonts, face)?, face)));
            let Some((font, face)) = fallback else {
                report_unreadable(db, span);
                return None;
            };
            diag::report(
                db,
                Diagnostic::warning(
                    span,
                    eco_format!(
                        "{name} cannot be read as a math font, so maths is set in {MATH_FONT}"
                    ),
                ),
            );
            (font, face, EcoString::from(MATH_FONT))
        }
        None => {
            report_unreadable(db, span);
            return None;
        }
    };
    if !font.has_math() {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                eco_format!("{name} is not a math font: it has no MATH table, so maths set in it may look poor"),
            )
            .with_hint(eco_format!("set `math-font` to a font made for maths, such as \"{MATH_FONT}\"")),
        );
    }
    let bold = fonts
        .bold_math_face(&name, face)
        .and_then(|face| math_font(db, fonts, face));
    Some(ChosenFont { font, bold, name })
}

fn report_unreadable(db: &dyn Db, span: Span) {
    diag::report(
        db,
        Diagnostic::warning(
            span,
            eco_format!("the math font cannot be read, so maths is left out"),
        ),
    );
}

/// The math font of a face of a build, read once per world.
fn math_font(db: &dyn Db, fonts: &Fonts, face: usize) -> Option<MathFont> {
    let font = fonts.faces()[face].font()?;
    let text = db.text_cache().font(font.data(), font.index())?;
    db.layout_cache().math_font(face, &font, text)
}

/// Lays out a formula, through the cache, with the numbers of a display,
/// and the numbers the font could not set. The numbers are set in the
/// `regular` face of the font, whatever the weight of the formula.
fn lay_out(
    cache: &Cache,
    m: &TextMath,
    options: &MathOptions,
    regular: MathFont,
    resolution: &Resolution,
) -> (LaidMath, Vec<EcoString>) {
    if !m.display {
        let math = cache.math(&m.formula, options, false, || {
            CachedMath::Inline(Arc::new(layout_inline(&m.formula, options, &source_ref)))
        });
        let laid = match math {
            CachedMath::Inline(math) => LaidMath::Inline(math),
            CachedMath::Display(_) => unreachable!("an inline formula"),
        };
        return (laid, Vec::new());
    }
    let math = match cache.math(&m.formula, options, true, || {
        CachedMath::Display(Arc::new(layout_display(&m.formula, options, &source_ref)))
    }) {
        CachedMath::Display(math) => math,
        CachedMath::Inline(_) => unreachable!("a display"),
    };
    let numbers = MathOptions {
        font: regular,
        bold: false,
        ..options.clone()
    };
    let unset = std::cell::RefCell::new(Vec::new());
    let number = |target: Target| {
        let text = resolution.number(target)?.number.as_ref()?;
        let set = set_number(cache, text, &numbers, m.span);
        if set.is_none() {
            unset.borrow_mut().push(text.clone());
        }
        set
    };
    let lines: Vec<Option<Number>> = (0..m.formula.lines().len())
        .map(|i| {
            number(Target {
                location: m.location,
                line: Some(u32::try_from(i).ok()?),
            })
        })
        .collect();
    let whole = lines
        .iter()
        .all(Option::is_none)
        .then(|| number(Target::element(m.location)))
        .flatten();
    let laid = LaidMath::Display(Arc::new(Display { math, lines, whole }));
    (laid, unset.into_inner())
}

/// An equation's number, set in the math font.
/// An equation's number, set in the math font, once per world for its
/// text, options and source.
fn set_number(
    cache: &Cache,
    text: &EcoString,
    options: &MathOptions,
    span: Span,
) -> Option<Number> {
    let set = cache.number(text, options, span, || {
        layout_text(text, options, source_ref(span))
    })?;
    Some(Number {
        width: set.width,
        ascent: set.ascent,
        descent: set.descent,
        items: set.items,
    })
}

/// The markers of the element a display starts, such as the number of a
/// list item that holds only an equation, set as a line (SPEC §4.5,
/// D-326-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Lead {
    /// How wide it is, with the space after it.
    pub width: Abs,
    /// How far it reaches above its baseline.
    pub ascent: Abs,
    /// How far it reaches below it.
    pub descent: Abs,
    /// What it draws, from the start of its baseline.
    pub items: EcoVec<(Point, FragmentItem)>,
    /// Whether its item is set right to left, so that it stands at the
    /// right.
    pub rtl: bool,
}

/// The content of the block of a display, `width` wide: the formula
/// centred, and its numbers at the end of the lines they number, or below
/// it, one after another, where they do not fit beside it. A `lead` starts
/// the first line, where a text item's marker would, in a box without a
/// source, and the formula keeps clear of it. Its items are positioned
/// from the block's content box, and its height is that of the formula
/// with its numbers. The baselines are those of its first and last lines,
/// from its top.
pub(super) fn display_content(
    display: &Display,
    width: Abs,
    size: Abs,
    lead: Option<&Lead>,
) -> DisplayContent {
    let math = &display.math;
    let gutter = size * NUMBER_GUTTER;
    // Numbers, each with the baseline it sits on.
    let mut numbers: Vec<(&Number, Abs)> = Vec::new();
    for (number, baseline) in display.lines.iter().zip(&math.baselines) {
        if let Some(number) = number {
            numbers.push((number, *baseline));
        }
    }
    if let Some(number) = &display.whole {
        let baseline = match math.baselines.as_slice() {
            [one] => *one,
            _ => (math.height - number.ascent - number.descent) / 2.0 + number.ascent,
        };
        numbers.push((number, baseline));
    }
    let widest = numbers
        .iter()
        .map(|(n, _)| n.width)
        .max()
        .unwrap_or_default();
    // A lead takes the start of the first line: the left, or the right in
    // a right-to-left item, where the numbers stand, so that they go below.
    let lead_width = lead.map_or(Abs::zero(), |l| l.width);
    let rtl = lead.is_some_and(|l| l.rtl);
    let (start, end) = if rtl {
        (Abs::zero(), width - lead_width)
    } else {
        (lead_width, width)
    };
    let centred = ((width - math.width) / 2.0)
        .min(end - math.width)
        .max(start);
    // Beside the formula where it fits with the gutter, at the formula's
    // place moved as far towards the start as needed.
    let beside =
        numbers.is_empty() || (!rtl && centred.min(width - widest - gutter - math.width) >= start);
    if !beside {
        // Each number on a line of its own below the formula.
        let mut bottom = math.height;
        for (number, baseline) in &mut numbers {
            *baseline = bottom + gutter / 2.0 + number.ascent;
            bottom = *baseline + number.descent;
        }
    }
    let x = if numbers.is_empty() || !beside {
        centred
    } else {
        centred.min(width - widest - gutter - math.width)
    }
    .max(start);
    let first = math.baselines.first().copied().unwrap_or(math.height);
    // Numbers that reach above or below the formula make room for it.
    let lead_at = lead.map(|l| (l.ascent, l.descent, first));
    let above = numbers
        .iter()
        .map(|(n, baseline)| (n.ascent, n.descent, *baseline))
        .chain(lead_at)
        .map(|(ascent, _, baseline)| ascent - baseline)
        .max()
        .unwrap_or_default()
        .max(Abs::zero());
    let below = numbers
        .iter()
        .map(|(n, baseline)| (n.ascent, n.descent, *baseline))
        .chain(lead_at)
        .map(|(_, descent, baseline)| baseline + descent - math.height)
        .max()
        .unwrap_or_default()
        .max(Abs::zero());
    let mut items = EcoVec::with_capacity(math.items.len());
    // The lead first, as it is read first, in a box of its own that no node
    // makes, so that the PDF writer tags it as the label of the item around
    // the display, not as part of the formula (SPEC §11.1, #407). A display
    // with numbers but no lead has an empty box in its place, so that the
    // writer tells the boxes apart by order alone: the first is the lead,
    // the others the numbers (#658).
    if lead.is_none() && !numbers.is_empty() {
        items.push((
            Point::new(Abs::zero(), first + above),
            FragmentItem::Group(Fragment::new(Size::zero())),
        ));
    }
    if let Some(lead) = lead {
        let lx = if rtl { width - lead_width } else { Abs::zero() };
        let mut group = Fragment::new(Size::new(lead.width, lead.ascent + lead.descent));
        group.first_baseline = lead.ascent;
        group.last_baseline = lead.ascent;
        for (pos, item) in &lead.items {
            group.push(Point::new(pos.x, pos.y + lead.ascent), item.clone());
        }
        items.push((
            Point::new(lx, first + above - lead.ascent),
            FragmentItem::Group(group),
        ));
    }
    for (pos, item) in &math.items {
        items.push((Point::new(pos.x + x, pos.y + above), item.clone()));
    }
    // Each number after the formula, as it is read after it, in a box of
    // its own that no node makes, so that the PDF writer tags it after the
    // `Formula`, whose alternate description does not read it (SPEC §8.2,
    // §11.1, #658).
    for (number, baseline) in numbers {
        let nx = width - number.width;
        let mut group = Fragment::new(Size::new(number.width, number.ascent + number.descent));
        group.first_baseline = number.ascent;
        group.last_baseline = number.ascent;
        for (pos, item) in &number.items {
            group.push(Point::new(pos.x, pos.y + number.ascent), item.clone());
        }
        items.push((
            Point::new(nx, baseline + above - number.ascent),
            FragmentItem::Group(group),
        ));
    }
    let last = math.baselines.last().copied().unwrap_or(math.height);
    DisplayContent {
        size: Size::new(width, above + math.height + below),
        items,
        baselines: (above + first, above + last),
    }
}

/// The content of a display's block.
pub(super) struct DisplayContent {
    pub size: Size,
    pub items: EcoVec<(Point, FragmentItem)>,
    /// The baselines of its first and last lines, from its top.
    pub baselines: (Abs, Abs),
}

impl DisplayContent {
    /// How far it reaches above its first baseline and below its last.
    pub(super) fn reach(&self) -> (Abs, Abs) {
        (self.baselines.0, self.size.height - self.baselines.1)
    }
}

/// A display wider than its space by more than this many points is reported.
pub(super) const OVERFULL_DISPLAY: f64 = 0.1;

/// How far a display, with the lead beside it `lead` wide, is wider than
/// its block's content, or zero.
pub(super) fn display_overflow(display: &Display, width: Abs, lead: Abs) -> Abs {
    (display.math.width + lead - width).max(Abs::zero())
}

/// The id a face's glyph runs name it by: its index in the build's faces.
pub(super) fn font_id(face: usize) -> FontId {
    FontId(u32::try_from(face).unwrap_or(u32::MAX))
}

/// The part of a LaTeX formula (`$:tex ..$`) that wrote `text`, as a
/// diagnostic span: the formula's span with a sub-range at the command or
/// character that stands for it (#721). Every node of a LaTeX formula has
/// the formula's span, so a warning about what it sets would otherwise
/// point at the whole formula, where its errors point at their command.
/// `None` for a span that is not of a LaTeX formula, or text not found.
fn tex_span(
    db: &dyn Db,
    build: Build<'_>,
    locators: &mut HashMap<Span, Option<Locator>>,
    span: Span,
    text: &str,
) -> Option<DiagSpan> {
    let locator = locators.entry(span).or_insert_with(|| {
        let id = span.id()?;
        let file = build
            .project(db)
            .sources(db)
            .values()
            .copied()
            .find(|file| file.source(db).id() == id)?;
        let source = file.source(db);
        let node = source.find(span)?;
        (node.kind() == SyntaxKind::TexText)
            .then(|| Locator::new(node.leaf_text(), crate::eval::MAX_NESTING))
    });
    let range = locator.as_ref()?.find(text)?;
    Some(DiagSpan::from_span(
        span,
        SubRange::new(range.start, range.end),
    ))
}
