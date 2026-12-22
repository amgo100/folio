//! Inline boxes (SPEC §7.2): the background, borders and padding of an
//! inline element, drawn around its text and split where its lines break.
//!
//! The text stage records the bytes of a paragraph's text that each such
//! element holds ([`crate::text::TextBox`]). The paragraph builder counts
//! the padding and borders at the box's start and end in the width of the
//! lines they fall on ([`BoxMetrics`]), and setting a line moves its text
//! past them and draws the box behind it ([`draw`]). The box does not make
//! its line taller: it reaches its padding above and below the element's
//! text, as far as it reaches, over the lines around it.
//!
//! Where a line breaks inside a box, `box-decoration-break` says how each
//! part ends: `slice`, the initial value, leaves the sides at the break
//! open, without padding or a border, as if the box were cut there; `clone`
//! closes each part with the padding and borders of the box's sides.

use std::ops::Range;

use ecow::EcoVec;
use folio_component::{Abs, FragmentItem, Paint, Path, Point, Shape, Stroke, Value};
use folio_syntax::Span;
use folio_text::Shaped;

use super::master::{BlockBox, Radius, Sides, unseen};
use super::paragraph::BoxMetrics;
use crate::span_map::source_ref;
use crate::style::{ComputedStyle, Properties};
use crate::text::TextParagraph;

/// The box of an inline element as layout draws it: where it is in its
/// paragraph's text, and its background, borders and padding.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct InlineBox {
    /// The bytes of the paragraph's text it holds.
    pub range: Range<usize>,
    /// The element's node, which its shapes name.
    pub span: Span,
    /// The paint of its border box, if any.
    pub background: Option<Paint>,
    /// Its borders, by side.
    pub border: Sides<Option<Stroke>>,
    /// Its padding, by side.
    pub padding: Sides<Abs>,
    /// The radii of its corners (`border-radius`), in CSS's order.
    pub radius: [Radius; 4],
    /// Whether each part of it a line break makes is closed with the
    /// padding and borders of its sides (`box-decoration-break: clone`).
    pub clone: bool,
}

impl InlineBox {
    /// How far its content is inset from its border box on the left and
    /// the right: its padding and border on each side.
    pub(super) fn inset(&self) -> (Abs, Abs) {
        let thick = |s: &Option<Stroke>| s.as_ref().map_or(Abs::zero(), |s| s.thickness);
        (
            self.padding.left + thick(&self.border.left),
            self.padding.right + thick(&self.border.right),
        )
    }

    /// What the paragraph builder reads of it, in text that runs right to
    /// left where `rtl`: its start is then its right side.
    pub(super) fn metrics(&self, rtl: bool) -> BoxMetrics {
        let (left, right) = self.inset();
        let (start, end) = if rtl { (right, left) } else { (left, right) };
        BoxMetrics {
            range: self.range.clone(),
            start,
            end,
            clone: self.clone,
        }
    }
}

/// Whether an element of a style draws a box around its text when it
/// stands in a line: whether it has a background, a border or padding
/// (SPEC §7.2).
pub fn draws_box(style: &ComputedStyle, props: &Properties) -> bool {
    let padding = inline_box(style, props, Span::detached()).padding;
    paints_box(style, props)
        || [padding.top, padding.right, padding.bottom, padding.left]
            .iter()
            .any(|p| *p > Abs::zero())
}

/// Whether a style gives an element's text a background or a border: what
/// a run-in element, whose padding alone does nothing, draws a box for
/// (SPEC §7.2, D-1643-1).
pub(crate) fn paints_box(style: &ComputedStyle, props: &Properties) -> bool {
    let b = inline_box(style, props, Span::detached());
    let sides = [
        &b.border.top,
        &b.border.right,
        &b.border.bottom,
        &b.border.left,
    ];
    b.background.is_some() || sides.iter().any(|s| s.is_some())
}

/// The box model of an inline element: a block's, without the gutter of a
/// hanging marker (SPEC §4.5), which text in a line does not have.
fn inline_box(style: &ComputedStyle, props: &Properties, span: Span) -> BlockBox {
    let mut out = BlockBox::of(style, props, span, Abs::zero(), Abs::zero());
    if let Some(gutter) = super::master::hanging(style, props) {
        out.padding.left -= gutter;
    }
    out
}

/// The boxes of a paragraph's inline elements, as layout draws them.
pub(super) fn boxes(paragraph: &TextParagraph, props: &Properties) -> EcoVec<InlineBox> {
    paragraph
        .boxes
        .iter()
        .map(|b| {
            let block = inline_box(&b.style, props, b.span);
            let clone = matches!(
                b.style.value(props, super::builtin(props, "box-decoration-break")),
                Some(Value::Keyword(k)) if k.as_str() == "clone"
            );
            InlineBox {
                range: b.range.clone(),
                span: b.span,
                background: block.background.clone(),
                border: block.border.clone(),
                padding: block.padding.clone(),
                radius: block.radius,
                clone,
            }
        })
        .collect()
}

/// What the paragraph builder reads of a paragraph's boxes, each by the
/// direction of the text it starts with, as setting a line places its
/// sides: its start is its right side in a run that goes right to left.
pub(super) fn box_metrics(boxes: &[InlineBox], shaped: &Shaped) -> EcoVec<BoxMetrics> {
    boxes
        .iter()
        .map(|b| {
            let rtl = shaped
                .items
                .iter()
                .find(|item| item.range.contains(&b.range.start))
                .map_or(shaped.level, |item| item.level)
                % 2
                == 1;
            b.metrics(rtl)
        })
        .collect()
}

/// The part of a box that one line holds, as the line is set.
#[derive(Debug, Clone)]
pub(super) struct LinePart {
    /// The index of the box in its paragraph's boxes.
    pub index: usize,
    /// The bytes of the paragraph's text the part holds.
    pub range: Range<usize>,
    /// Whether the box starts on this line, or its part is closed at its
    /// start all the same (`clone`).
    pub closed_start: bool,
    /// Whether it ends on this line, or is closed at its end all the same.
    pub closed_end: bool,
    /// Whether the left inset was added, at the side it closes.
    pub left: bool,
    /// Whether the right inset was added.
    pub right: bool,
    /// How far it reaches across the line, from its left edge to its
    /// right, as its content is set.
    pub extent: Option<(Abs, Abs)>,
}

/// The parts of a paragraph's boxes that a line of its text, the bytes
/// `content` before the spaces at its end, holds.
pub(super) fn line_parts(boxes: &[InlineBox], content: Range<usize>) -> Vec<LinePart> {
    boxes
        .iter()
        .enumerate()
        .filter(|(_, b)| b.range.start < content.end && b.range.end > content.start)
        .map(|(index, b)| {
            let range = b.range.start.max(content.start)..b.range.end.min(content.end);
            LinePart {
                index,
                closed_start: b.range.start >= content.start || b.clone,
                closed_end: b.range.end <= content.end || b.clone,
                range,
                left: false,
                right: false,
                extent: None,
            }
        })
        .collect()
}

impl LinePart {
    /// Widens its extent to take in `from..to`.
    pub(super) fn take(&mut self, from: Abs, to: Abs) {
        let (lo, hi) = (from.min(to), from.max(to));
        self.extent = Some(match self.extent {
            Some((a, b)) => (a.min(lo), b.max(hi)),
            None => (lo, hi),
        });
    }
}

/// How far the parts' text reaches above and below the baseline, where
/// the box is drawn around it: the ascent and descent of the segments it
/// holds.
type Reach = (Abs, Abs);

/// Draws the boxes of a line's parts behind its text, with the line's
/// baseline at `baseline`: each part's background over its border box,
/// its top and bottom borders, and the borders of the sides it closes.
/// The shapes name the element, so that the span map finds it and the leak
/// check sees what it draws (SPEC §6.4).
pub(super) fn draw(
    boxes: &[InlineBox],
    parts: &[LinePart],
    reach: &dyn Fn(Range<usize>) -> Reach,
    baseline: Abs,
) -> Vec<(Point, FragmentItem)> {
    let mut out = Vec::new();
    for part in parts {
        let Some((x0, x1)) = part.extent else {
            continue;
        };
        let b = &boxes[part.index];
        let (ascent, descent) = reach(part.range.clone());
        let thick = |s: &Option<Stroke>| s.as_ref().map_or(Abs::zero(), |s| s.thickness);
        let top = baseline - ascent - b.padding.top - thick(&b.border.top);
        let bottom = baseline + descent + b.padding.bottom + thick(&b.border.bottom);
        let (w, h) = (x1 - x0, bottom - top);
        if w <= Abs::zero() || h <= Abs::zero() {
            continue;
        }
        let source = source_ref(b.span);
        let origin = Point::new(x0, top);
        if b.radius.iter().any(|r| !r.is_zero()) {
            rounded(b, part, (w, h), origin, source, &mut out);
            continue;
        }
        if let Some(paint) = &b.background {
            out.push((
                origin,
                FragmentItem::shape(Shape::filled(Path::rect(w, h), paint.clone()), source),
            ));
        }
        let mut line = |stroke: &Stroke, from: Point, to: Point| {
            if unseen(stroke) {
                return;
            }
            let mut path = Path::new();
            path.move_to(from);
            path.line_to(to);
            out.push((
                origin,
                FragmentItem::shape(Shape::stroked(path, stroke.clone()), source),
            ));
        };
        let half = |s: &Stroke| s.thickness / 2.0;
        if let Some(s) = &b.border.top {
            line(s, Point::new(Abs::zero(), half(s)), Point::new(w, half(s)));
        }
        if let Some(s) = &b.border.bottom {
            line(
                s,
                Point::new(Abs::zero(), h - half(s)),
                Point::new(w, h - half(s)),
            );
        }
        if part.left
            && let Some(s) = &b.border.left
        {
            line(s, Point::new(half(s), Abs::zero()), Point::new(half(s), h));
        }
        if part.right
            && let Some(s) = &b.border.right
        {
            line(
                s,
                Point::new(w - half(s), Abs::zero()),
                Point::new(w - half(s), h),
            );
        }
    }
    out
}

/// Draws a part of a box with rounded corners (SPEC §7.2): its background
/// filling the rounded part and its borders along their middles, joined
/// round the corners where they are stroked alike. Only the sides the part
/// closes are rounded and have their borders, as with square corners. A
/// ratio is of the part's shorter side where it is the whole box, and of
/// its height, which every part shares, where a line break splits it, so
/// that its corners are alike on each line (D-1631-3).
pub(super) fn rounded(
    b: &InlineBox,
    part: &LinePart,
    (w, h): (Abs, Abs),
    origin: Point,
    source: folio_component::SourceRef,
    out: &mut Vec<(Point, FragmentItem)>,
) {
    let whole = part.left && part.right;
    let side = if whole { w.min(h) } else { h }.max(Abs::zero());
    let mut r = b.radius.map(|r| r.resolve(side).to_pt());
    if !part.left {
        r[0] = 0.0;
        r[3] = 0.0;
    }
    if !part.right {
        r[1] = 0.0;
        r[2] = 0.0;
    }
    let (w, h) = (w.to_pt(), h.to_pt());
    let radii = folio_draw::fit_radii(w, h, r);
    if let Some(paint) = &b.background {
        let path = super::math::from_bez(&folio_draw::rounded_rect(w, h, radii));
        out.push((
            origin,
            FragmentItem::shape(Shape::filled(path, paint.clone()), source),
        ));
    }
    let has = |s: &Option<Stroke>, closed: bool| s.clone().filter(|s| closed && !unseen(s));
    let strokes = [
        has(&b.border.top, true),
        has(&b.border.right, part.right),
        has(&b.border.bottom, true),
        has(&b.border.left, part.left),
    ];
    let sides = [0, 1, 2, 3].map(|i| strokes[i].as_ref().map(|s| (s.thickness.to_pt(), s)));
    for (path, i) in folio_draw::border_paths(w, h, radii, sides) {
        let Some(stroke) = &strokes[i] else {
            continue;
        };
        out.push((
            origin,
            FragmentItem::shape(
                Shape::stroked(super::math::from_bez(&path), stroke.clone()),
                source,
            ),
        ));
    }
}
