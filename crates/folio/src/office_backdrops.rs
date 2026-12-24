//! The backdrop of a page master as the shapes of Office files (SPEC §7.1,
//! §11.2, §11.3, D-1637-4): each primitive a drawing of its own, where
//! layout places it on the page, its labels text boxes turned by quarter
//! turns, over the shapes of their backgrounds and borders.

use std::sync::Arc;

use folio_component::{Abs, Fragment, FragmentItem, Location, PathItem, Point, Shape, Size, Value};
use folio_core::db::{Build, Db};
use folio_core::layout::{PageBackdropPiece, PageMaster};
use folio_core::style::{PageBackdrop, Properties, Turn};
use folio_core::text::TextParagraph;
use folio_ooxml::content::EMU_PER_PT;
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::shapes::{self, Drawing, Item, Look};
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

/// What a backdrop is called in Office's selection pane.
pub(crate) const NAME: &str = "Folio: backdrop";

/// A primitive of a backdrop as shapes.
pub(crate) struct Piece {
    /// Its shapes in a box of [`Piece::size`], which holds all it draws.
    pub drawing: Drawing,
    /// Where the box stands on the page.
    pub at: Point,
    /// The size of the box.
    pub size: Size,
    /// What it draws in the box, as Folio draws it.
    pub fragment: Fragment,
}

/// The primitives of a backdrop on the pages of `master` as shapes, back to
/// front, each in the box around what it draws. `id` gives the provenance of a node and instance.
pub(crate) fn pieces(
    db: &dyn Db,
    build: Build<'_>,
    backdrop: &Arc<PageBackdrop>,
    master: &PageMaster,
    id: &mut dyn FnMut(Span, Location) -> ProvenanceId,
) -> Vec<Piece> {
    let fonts = folio_core::fonts::fonts(db, build.project(db));
    let Some(styled) = folio_core::pipeline::step_styled(db, build) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for piece in folio_core::layout::page_backdrop_pieces(db, build, backdrop, master) {
        let provenance = id(piece.item.item.span, piece.item.item.location);
        let name = name(&piece);
        // A drawing in the box from `at`, named as the backdrop's.
        let boxed = |(at, size): (Point, Size), items: Vec<Item>, fragment: &Fragment| {
            let mut own = Fragment::new(size);
            own.push_fragment(Point::new(-at.x, -at.y), fragment.clone());
            Piece {
                drawing: Drawing {
                    width: emu(size.width),
                    height: emu(size.height),
                    name: format!("{NAME} {name}"),
                    alt: String::new(),
                    items,
                    provenance,
                },
                at,
                size,
                fragment: own,
            }
        };
        if let Some((resolved, origin)) = &piece.placed.drawing {
            let Some((at, size)) = extent(&piece.fragment) else {
                continue;
            };
            let drawing = crate::office_shapes::drawing(
                resolved,
                size,
                Point::new(origin.x - at.x, origin.y - at.y),
                NAME,
                provenance,
                &mut crate::office_shapes::Names {
                    id: &mut |_, _| provenance,
                    // Its labels are its own primitives.
                    label: &mut |_| None,
                },
            );
            out.push(boxed((at, size), drawing.items, &piece.fragment));
        }
        for label in &piece.placed.labels {
            // Its background and borders, then its text: each a drawing of
            // its own.
            let decorations = label.decorations();
            let mut behind = Fragment::new(master.size);
            for shape in &decorations {
                let source = folio_core::span_map::source_ref(piece.item.item.span);
                behind.push(Point::zero(), FragmentItem::shape(shape.clone(), source));
            }
            if let Some((at, size)) = extent(&behind) {
                let place = |p: Point| (emu(p.x - at.x), emu(p.y - at.y));
                let shapes: Vec<Item> = decorations
                    .iter()
                    .filter_map(|shape| {
                        let name = format!("{name} background");
                        crate::office_shapes::mark_shape(shape, name, provenance, &place)
                    })
                    .map(Item::Shape)
                    .collect();
                if !shapes.is_empty() {
                    out.push(boxed((at, size), shapes, &behind));
                }
            }
            let written = piece.item.label.as_ref();
            let pieces = written.map_or_else(Vec::new, |text| {
                let set = text.set.as_ref().map_or(&[][..], |set| &set.paragraphs);
                runs(set, &styled.properties, fonts, provenance)
            });
            if pieces.is_empty() {
                continue;
            }
            let text = label.text_box();
            let (at, size) = (text.origin, text.size);
            let item = Item::Label(shapes::Label {
                name: name.clone(),
                at: (0, 0),
                width: emu(text.size.width),
                height: emu(text.size.height),
                pieces,
                wraps: false,
                align: shapes::TextAlign::Start,
                baseline: label.baseline().map_or(0, emu),
                line: 0,
                stands: shapes::Stands::Beside,
                // Folio's turns go the other way round.
                turns: match label.turn {
                    Turn::None => 0,
                    Turn::Quarter => 3,
                    Turn::Half => 2,
                    Turn::ThreeQuarters => 1,
                },
                provenance,
            });
            let letters = label.letters(fonts);
            out.push(boxed((at, size), vec![item], &letters));
        }
    }
    out
}

/// A primitive's name: its element and classes (`shape.border`).
fn name(piece: &PageBackdropPiece) -> String {
    let mut name = piece.item.item.element.name.to_string();
    for class in &piece.item.item.classes {
        name.push('.');
        name.push_str(class);
    }
    name
}

/// A label's text as runs, each in the font it is set in.
pub(crate) fn runs(
    paragraphs: &[TextParagraph],
    props: &Properties,
    fonts: &folio_core::fonts::Fonts,
    provenance: ProvenanceId,
) -> Vec<shapes::Piece> {
    let mut pieces = Vec::new();
    for paragraph in paragraphs {
        let written = &paragraph.shaped.paragraph;
        for (segment, info) in written.segments.iter().zip(&paragraph.segments) {
            let Some(face) = info.face.and_then(|face| fonts.faces().get(face)) else {
                continue;
            };
            let value = |name: &str| info.style.value(props, props.builtin(name));
            let transform = match value("text-transform") {
                Some(Value::Keyword(k)) => k.as_str(),
                _ => "none",
            };
            let text = &written.text[segment.range.clone()];
            let size = match value("font-size") {
                Some(Value::Length(size)) => {
                    (size.to_pt() * 100.0).round().clamp(100.0, 400_000.0) as u32
                }
                _ => 1000,
            };
            // A horizontal space as wide as it is (D-1345-4).
            let spacing = crate::office_shapes::gap_spacing(
                info,
                text.chars().next(),
                f64::from(size) / 100.0,
                fonts,
            );
            pieces.push(shapes::Piece::Run {
                // Office shows capitals itself; small letters are written
                // so (D-1339-1).
                text: match transform {
                    "lowercase" => folio_text::case::transform(
                        text,
                        folio_text::Case::Lower,
                        segment.lang.as_ref(),
                    ),
                    _ => text.to_owned(),
                },
                look: Look {
                    font: face.family.to_string(),
                    size,
                    color: match value("color") {
                        Some(Value::Color(c)) => Rgb(c.r, c.g, c.b),
                        _ => Rgb(0, 0, 0),
                    },
                    bold: match value("font-weight") {
                        Some(Value::Int(weight)) => *weight >= 600,
                        Some(Value::Keyword(k)) => k.as_str() == "bold",
                        _ => false,
                    },
                    italic: matches!(
                        value("font-style"),
                        Some(Value::Keyword(k)) if matches!(k.as_str(), "italic" | "oblique")
                    ),
                    caps: transform == "uppercase",
                    baseline: 0,
                    spacing: spacing.map_or(0, |s| (s * 100.0).round() as i32),
                    hidden: false,
                },
                provenance,
            });
        }
    }
    pieces
}

/// The box around the shapes of a fragment, their lines included.
fn extent(fragment: &Fragment) -> Option<(Point, Size)> {
    fn grow(out: &mut Option<(Point, Point)>, a: Point, b: Point) {
        *out = Some(match *out {
            None => (a, b),
            Some((c, d)) => (
                Point::new(a.x.min(c.x), a.y.min(c.y)),
                Point::new(b.x.max(d.x), b.y.max(d.y)),
            ),
        });
    }
    fn shape(out: &mut Option<(Point, Point)>, shape: &Shape, at: Point) {
        let reach = shape.stroke.as_ref().map_or(Abs::zero(), |s| {
            s.thickness / 2.0 * s.miter_limit.get().max(std::f64::consts::SQRT_2)
        });
        for item in &shape.path.0 {
            let points: &[Point] = match item {
                PathItem::MoveTo(p) | PathItem::LineTo(p) => std::slice::from_ref(p),
                // The control points hold the curve.
                PathItem::CubicTo(a, b, c) => &[*a, *b, *c],
                PathItem::ClosePath => &[],
            };
            for p in points {
                let p = at + *p;
                grow(
                    out,
                    Point::new(p.x - reach, p.y - reach),
                    Point::new(p.x + reach, p.y + reach),
                );
            }
        }
    }
    fn walk(out: &mut Option<(Point, Point)>, fragment: &Fragment, at: Point) {
        for (offset, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(out, group, at + *offset),
                FragmentItem::Shape { shape: s, .. } => shape(out, s, at + *offset),
                _ => {}
            }
        }
    }
    let mut out = None;
    walk(&mut out, fragment, Point::zero());
    let (a, b) = out?;
    Some((a, Size::new(b.x - a.x, b.y - a.y)))
}

/// EMU of a length, rounded.
fn emu(length: Abs) -> i64 {
    (length.to_pt() * EMU_PER_PT as f64).round() as i64
}
