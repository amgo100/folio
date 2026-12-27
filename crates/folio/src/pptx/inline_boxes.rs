//! The boxes of inline elements (SPEC §7.2), drawn as shapes.

use std::collections::{HashMap, HashSet};

use folio_component::{Abs, Fragment, FragmentItem, SourceRef};
use folio_core::text::CollectedParagraph;
use folio_ooxml::deck::{Color, Frame, Shape};
use folio_ooxml::provenance::ProvenanceId;

use super::cx::Cx;
use super::extents::frame_of;
use super::looks::path_bounds;
use super::place::{Free, FreeKind};
use super::steps::Shown;
use super::styles::rgb_color;
use crate::office_shapes::emu_pt;

/// The box of an inline element that a slide draws as a shape: a run
/// cannot have a border, and slide text does not break again unless it
/// is edited (SPEC §7.2, §11.3, D-1631-2).
pub(super) struct InlineShape {
    /// The shape's name, `Folio: ` and the element's.
    pub name: String,
    /// The shapes layout draws for the box come from this node.
    pub source: SourceRef,
    /// The box's background.
    pub fill: Option<folio_ooxml::shapes::Rgba>,
    /// Its border, the first side it has.
    pub line: folio_ooxml::shapes::Line,
    /// The element's provenance.
    pub provenance: ProvenanceId,
}

impl InlineShape {
    /// The shapes of its parts on `page`, or on every page of a step's own.
    pub(super) fn shapes<'s>(
        &'s self,
        parts: &'s InlineParts,
        page: Option<usize>,
    ) -> impl Iterator<Item = Shape> + 's {
        parts
            .get(&self.source)
            .into_iter()
            .flatten()
            .filter(move |p| page.is_none_or(|page| p.page == page))
            .map(|part| self.shape(part))
    }

    /// The shape of a part of the box on a slide: its frame, and the
    /// outlines layout draws for it there, its fill and its borders, so
    /// that only the sides the part closes are drawn and its corners are
    /// rounded as layout rounds them (`border-radius`).
    fn shape(&self, part: &InlinePart) -> Shape {
        let frame = part.frame;
        let item = folio_ooxml::shapes::Item::Shape(folio_ooxml::shapes::Shape {
            name: self.name.clone(),
            geometry: folio_ooxml::shapes::Geometry::Custom(part.paths.clone()),
            fill: self.fill,
            line: Some(self.line.clone()),
            provenance: self.provenance,
            text: None,
        });
        Shape::Drawing {
            frame,
            drawing: Box::new(folio_ooxml::shapes::Drawing {
                width: frame.width,
                height: frame.height,
                name: self.name.clone(),
                alt: String::new(),
                items: vec![item],
                provenance: self.provenance,
            }),
        }
    }
}

/// A part of an inline box on one line of a page, as layout draws it.
#[derive(Debug, Clone)]
pub(super) struct InlinePart {
    /// Its page.
    page: usize,
    /// Where it is on the slide: the union of its shapes.
    frame: Frame,
    /// Its fill's outline, filled, and its borders, stroked, in EMU from
    /// the frame's top-left corner.
    paths: Vec<folio_ooxml::shapes::Path>,
}

/// The parts of inline boxes on a build's pages, by the node their
/// shapes come from (SPEC §7.2).
pub(super) type InlineParts = HashMap<SourceRef, Vec<InlinePart>>;

/// The parts on `pages` of the inline boxes whose shapes come from the
/// nodes in `wanted`, at the slide's `scale`. A part is the shapes of one
/// line that touch: its fill and its sides.
pub(super) fn inline_parts(
    pages: &folio_core::layout::Pages,
    wanted: &HashSet<SourceRef>,
    scale: (f64, f64),
) -> InlineParts {
    /// A part's shapes with where each stands on the page, in points, and
    /// the union of their points.
    struct Found {
        source: SourceRef,
        page: usize,
        shapes: Vec<(folio_component::Shape, (f64, f64))>,
        union: (f64, f64, f64, f64),
    }
    fn walk(
        fragment: &Fragment,
        origin: folio_component::Point,
        page: usize,
        wanted: &HashSet<SourceRef>,
        out: &mut Vec<Found>,
    ) {
        // The parts of this fragment's own line.
        let mut own: Vec<Found> = Vec::new();
        for (at, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, origin + *at, page, wanted, out),
                FragmentItem::Shape { shape, source, .. } if wanted.contains(source) => {
                    let Some((x0, y0, x1, y1)) = path_bounds(&shape.path) else {
                        continue;
                    };
                    let (dx, dy) = ((origin.x + at.x).to_pt(), (origin.y + at.y).to_pt());
                    let (x0, y0, x1, y1) = (x0 + dx, y0 + dy, x1 + dx, y1 + dy);
                    let touching = own.iter_mut().rev().find(|f| {
                        f.source == *source && x0 <= f.union.2 + 0.01 && x1 >= f.union.0 - 0.01
                    });
                    match touching {
                        Some(f) => {
                            let u = f.union;
                            f.union = (u.0.min(x0), u.1.min(y0), u.2.max(x1), u.3.max(y1));
                            f.shapes.push((shape.clone(), (dx, dy)));
                        }
                        None => own.push(Found {
                            source: *source,
                            page,
                            shapes: vec![(shape.clone(), (dx, dy))],
                            union: (x0, y0, x1, y1),
                        }),
                    }
                }
                _ => {}
            }
        }
        out.extend(own);
    }
    let mut found = Vec::new();
    for (i, page) in pages.pages.iter().enumerate() {
        walk(
            &page.fragment,
            folio_component::Point::zero(),
            i,
            wanted,
            &mut found,
        );
    }
    let mut out: InlineParts = HashMap::new();
    for part in found {
        let parts = out.entry(part.source).or_default();
        let (x0, y0, x1, y1) = part.union;
        let origin = folio_component::Point::new(Abs::pt(x0) * scale.0, Abs::pt(y0) * scale.1);
        let size =
            folio_component::Size::new(Abs::pt(x1 - x0) * scale.0, Abs::pt(y1 - y0) * scale.1);
        let emu = |x: f64, y: f64| -> folio_ooxml::shapes::Pt {
            (emu_pt((x - x0) * scale.0), emu_pt((y - y0) * scale.1))
        };
        let paths = part
            .shapes
            .iter()
            .map(|(shape, (dx, dy))| {
                let at = |p: folio_component::Point| emu(p.x.to_pt() + dx, p.y.to_pt() + dy);
                let segments = shape
                    .path
                    .0
                    .iter()
                    .map(|item| match *item {
                        folio_component::PathItem::MoveTo(p) => {
                            folio_ooxml::shapes::Segment::Move(at(p))
                        }
                        folio_component::PathItem::LineTo(p) => {
                            folio_ooxml::shapes::Segment::Line(at(p))
                        }
                        folio_component::PathItem::CubicTo(a, b, p) => {
                            folio_ooxml::shapes::Segment::Cubic(at(a), at(b), at(p))
                        }
                        folio_component::PathItem::ClosePath => folio_ooxml::shapes::Segment::Close,
                    })
                    .collect();
                folio_ooxml::shapes::Path {
                    segments,
                    filled: shape.fill.is_some(),
                    stroked: shape.stroke.is_some(),
                }
            })
            .collect();
        parts.push(InlinePart {
            page: part.page,
            frame: frame_of(origin, size),
            paths,
        });
    }
    out
}

impl<'a> Cx<'a> {
    /// The boxes of a paragraph's inline elements (SPEC §7.2) as
    /// PowerPoint has them (D-1631-2): a box with a border is a shape
    /// behind the text where Folio's layout sets it, added to `free`; the
    /// fill of one without is the highlight of its runs, returned with the
    /// bytes it covers, outer boxes first. A run has no padding, so a
    /// highlight's is left out and reported; a shape's padding and border
    /// are returned as the space after the character that ends before
    /// each side, by where it ends, in hundredths of a point. A box whose
    /// text a step hides (after `paused_from`) is drawn on a later step.
    #[allow(clippy::type_complexity)]
    pub(super) fn inline_boxes(
        &mut self,
        paragraph: &CollectedParagraph,
        paused_from: Option<usize>,
        free: &mut Vec<Free>,
    ) -> (Vec<(std::ops::Range<usize>, Color)>, Vec<(usize, i32)>) {
        let mut highlights = Vec::new();
        let mut insets = Vec::new();
        for inline in &paragraph.boxes {
            let shown = self.shown(inline.location);
            if shown == Shown::Absent {
                continue;
            }
            // Text a step hides keeps its place, its box's sides too, but
            // the box is drawn from the step that shows it.
            let hidden =
                shown == Shown::Hidden || paused_from.is_some_and(|at| inline.range.start >= at);
            let style = self.step_style(inline.location, &inline.style);
            let laid = folio_core::layout::BlockBox::for_office(style, self.props, inline.span);
            let border = [
                &laid.border.top,
                &laid.border.left,
                &laid.border.bottom,
                &laid.border.right,
            ]
            .into_iter()
            .flatten()
            .next()
            .filter(|_| self.plain.is_none());
            let fill = laid.background.as_ref();
            let provenance = self.id(inline.span, inline.location);
            let first = !hidden
                && self
                    .render
                    .reported_boxes
                    .insert((inline.span, inline.location));
            if first && !hidden && border.is_some() {
                self.render
                    .placed
                    .push((inline.element.to_string(), provenance));
            }
            if border.is_some() {
                let side = |padding: Abs, border: &Option<folio_component::Stroke>| {
                    let width = padding + border.as_ref().map_or(Abs::zero(), |s| s.thickness);
                    (width.to_pt() * 100.0).round() as i32
                };
                let (left, right) = (
                    side(laid.padding.left, &laid.border.left),
                    side(laid.padding.right, &laid.border.right),
                );
                if left != 0 {
                    insets.push((inline.range.start, left));
                }
                if right != 0 {
                    insets.push((inline.range.end, right));
                }
            }
            if hidden {
                continue;
            }
            match border {
                Some(stroke) => free.push(Free {
                    location: inline.location,
                    kind: FreeKind::Inline(Box::new(InlineShape {
                        name: format!("Folio: {}", inline.element.name),
                        source: folio_core::span_map::source_ref(inline.span),
                        fill: fill.map(crate::office_shapes::rgba),
                        line: crate::office_shapes::stroke_line(stroke),
                        provenance,
                    })),
                }),
                None => {
                    if let Some(folio_component::Paint::Solid(c)) = fill {
                        highlights.push((inline.range.clone(), rgb_color(*c)));
                        // Office Math in a slide's text takes no highlight.
                        let text = &paragraph.paragraph.text;
                        if first
                            && text
                                .get(inline.range.clone())
                                .is_some_and(|t| t.contains(folio_text::OBJECT))
                        {
                            self.render.unsupported.push((
                                "background",
                                "math".to_owned(),
                                provenance,
                            ));
                        }
                    }
                    let padding = laid.padding;
                    if first
                        && [padding.top, padding.right, padding.bottom, padding.left]
                            .into_iter()
                            .any(|p| p > Abs::zero())
                    {
                        self.render.unsupported.push((
                            "padding",
                            inline.element.to_string(),
                            provenance,
                        ));
                    }
                    // A highlight has square corners.
                    if first && laid.radius.iter().any(|r| !r.is_zero()) {
                        self.render.unsupported.push((
                            "border-radius",
                            inline.element.to_string(),
                            provenance,
                        ));
                    }
                }
            }
        }
        (highlights, insets)
    }
}
