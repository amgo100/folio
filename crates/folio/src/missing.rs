//! The box that stands for an image whose file does not exist (SPEC §7.2,
//! #1341) in Word and PowerPoint: a shape of the image's size with the
//! box's fill and border, whose own text is the image's description, wrapped
//! and centred in it, so that a teacher can edit or delete it, or put the
//! picture in its place.

use folio_component::{Abs, LineCap, Size, Stroke, Value};
use folio_core::layout::{BlockBox, BoxText, Cache};
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::TextImage;
use folio_ooxml::content::{PictureClip, PictureRadius};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::shapes::{
    self, Cap, Drawing, Geometry, Item, Label, Line, Piece, Preset, Shape, TextAlign,
};
use folio_syntax::Span;

use crate::office_shapes::{emu, emu_pt, rgba, stroke_line};

/// The box of a missing image, with what its writer knows of it before
/// layout sizes it.
#[derive(Debug, Clone)]
pub(crate) struct Missing {
    /// The image's description, or nothing.
    pub alt: String,
    /// The image's provenance.
    pub id: ProvenanceId,
    /// Its box, but for its size.
    boxed: BlockBox,
    /// Its text, whole; none where the shapes writer cannot write it.
    pieces: Vec<Piece>,
    /// The same as layout breaks it into lines.
    text: Option<BoxText>,
    align: TextAlign,
    /// Whether it stands for a camera's live picture (SPEC §13.10).
    pub camera: bool,
}

impl Missing {
    /// The box of `image`, in the style of its part `placeholder`, with the
    /// text `pieces`.
    pub(crate) fn new(
        props: &Properties,
        image: &TextImage,
        style: &ComputedStyle,
        span: Span,
        (pieces, text): (Vec<Piece>, Option<BoxText>),
        id: ProvenanceId,
    ) -> Self {
        let mut boxed = BlockBox::for_office(style, props, span);
        if boxed.radius.iter().all(|r| r.is_zero()) {
            boxed.radius = folio_core::layout::image_radii(image);
        }
        Self {
            alt: image.alt.as_deref().unwrap_or("").to_owned(),
            id,
            boxed,
            pieces,
            text,
            align: match style.value(props, props.builtin("align")) {
                Some(Value::Keyword(k)) if k.as_str() == "center" => TextAlign::Center,
                Some(Value::Keyword(k)) if matches!(k.as_str(), "end" | "right") => TextAlign::End,
                _ => TextAlign::Start,
            },
            camera: image.camera,
        }
    }

    /// Its rounded corners, for a picture in its place.
    pub(crate) fn clip(&self) -> Option<PictureClip> {
        let radii = self.boxed.radius.map(|r| PictureRadius {
            length: emu(r.length),
            share: (r.ratio.get() * 100_000.0).round() as i64,
        });
        let clip = PictureClip {
            crop: [0; 4],
            radii,
        };
        (!clip.is_square()).then_some(clip)
    }

    /// Its shape, at the size of its laid-out box, with the words
    /// layout has room for.
    pub(crate) fn drawing(&self, size: Size, cache: &Cache) -> Result<Drawing, shapes::Fallback> {
        let (width, height) = (emu(size.width), emu(size.height));
        let inset = self.boxed.inset();
        let mut radii = self.boxed.radii(size, true, true).map(emu_pt);
        // Office keeps the text of its rounded rectangle clear of its
        // corners; where that is more than the padding, corners that are not
        // all alike make it a path, whose text has the whole shape.
        let clear = radii[0] as f64 * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
        let sides = [inset.left, inset.top, inset.right, inset.bottom];
        if radii.iter().all(|r| *r == radii[0]) && sides.iter().any(|s| clear > emu(*s) as f64) {
            radii[3] = (radii[3] - 1).max(0);
        }
        let geometry = |[x, y, right, bottom]: [i64; 4]| {
            let (width, height) = ((width - x - right).max(1), (height - y - bottom).max(1));
            Geometry::Preset {
                kind: match radii.iter().all(|r| *r == 0) {
                    true => Preset::Rect,
                    // The line runs along the border's middle.
                    false => Preset::Rounded(radii.map(|r| (r - x).max(0))),
                },
                at: (x, y),
                width,
                height,
            }
        };
        let border = &self.boxed.border;
        let sides = [&border.left, &border.top, &border.right, &border.bottom];
        let uniform = sides.iter().all(|s| *s == sides[0]);
        let half = |s: &Option<Stroke>| s.as_ref().map_or(0, |s| emu(s.thickness) / 2);
        let line = sides[0].as_ref().filter(|_| uniform).map(border_line);
        let around = match uniform {
            true => geometry(sides.map(half)),
            false => geometry([0; 4]),
        };
        let (left, top) = (emu(inset.left), emu(inset.top));
        let room = Size::new(
            size.width - inset.left - inset.right,
            size.height - inset.top - inset.bottom,
        );
        let (words, lines, apart) = match &self.text {
            Some(text) => text.fitting(room, cache),
            None => ("", 0, Abs::zero()),
        };
        let text = Label {
            name: "image text".into(),
            at: (left, top),
            width: (width - left - emu(inset.right)).max(1),
            height: (height - top - emu(inset.bottom)).max(1),
            pieces: cut(&self.pieces, words),
            wraps: true,
            align: self.align,
            turns: 0,
            baseline: 0,
            // As far as their font says where the room has none for a
            // line more at layout's distance: another font may need one,
            // and Word cuts what does not fit.
            line: match apart * (lines + 1) as f64 <= room.height {
                true => emu(apart),
                false => 0,
            },
            stands: shapes::Stands::Beside,
            provenance: self.id,
        };
        let mut items = vec![Item::Shape(Shape {
            name: "missing image".into(),
            geometry: around,
            fill: self.boxed.background.as_ref().map(rgba),
            line,
            text: (!text.pieces.is_empty()).then(|| Box::new(text)),
            provenance: self.id,
        })];
        // Borders that differ by side, as lines along their middles.
        if !uniform {
            let [l, t, r, b] = sides.map(half);
            let (x, y) = (width - r, height - b);
            let ends = [
                ((l, 0), (l, height)),
                ((0, t), (width, t)),
                ((x, 0), (x, height)),
                ((0, y), (width, y)),
            ];
            items.extend(sides.iter().zip(ends).filter_map(|(side, (from, to))| {
                Some(Item::Shape(Shape {
                    name: "border".into(),
                    geometry: Geometry::Line { from, to },
                    fill: None,
                    line: Some(border_line(side.as_ref()?)),
                    text: None,
                    provenance: self.id,
                }))
            }));
        }
        let drawing = Drawing {
            width,
            height,
            name: "Folio: missing image".into(),
            alt: self.alt.clone(),
            items,
            provenance: self.id,
        };
        match shapes::coverage(&drawing) {
            Ok(()) => Ok(drawing),
            Err(uncovered) => Err(shapes::Fallback {
                element: "image".into(),
                uncovered,
            }),
        }
    }
}

/// A side of the border as a line, with the round ends that make its dots.
fn border_line(stroke: &Stroke) -> Line {
    Line {
        cap: match stroke.cap {
            LineCap::Butt => Cap::Butt,
            LineCap::Round => Cap::Round,
            LineCap::Square => Cap::Square,
        },
        ..stroke_line(stroke)
    }
}

/// The start of a text that holds the letters of `words`, all a box has
/// room for: the lines after them would run out of the shape. Spaces and
/// soft hyphens, which the pieces may write otherwise, do not count.
fn cut(pieces: &[Piece], words: &str) -> Vec<Piece> {
    let counts = |c: char| !c.is_whitespace() && c != '\u{ad}';
    let mut left = words.chars().filter(|c| counts(*c)).count();
    let mut out = Vec::new();
    for piece in pieces {
        let Piece::Run {
            text,
            look,
            provenance,
        } = piece
        else {
            continue;
        };
        if left == 0 {
            break;
        }
        let letters = text.chars().filter(|c| counts(*c)).count();
        let text = match letters <= left {
            true => text.clone(),
            false => {
                let mut taken = 0;
                text.chars()
                    .take_while(|c| {
                        taken += usize::from(counts(*c));
                        taken <= left
                    })
                    .collect()
            }
        };
        left -= letters.min(left);
        out.push(Piece::Run {
            text,
            look: look.clone(),
            provenance: *provenance,
        });
    }
    if let Some(Piece::Run { text, .. }) = out.last_mut() {
        text.truncate(text.trim_end().len());
    }
    out
}
