//! Paragraphs set on their own lines, apart from any flow (SPEC §9.3).

use std::hash::Hash;

use ecow::EcoVec;
use folio_component::{Abs, FragmentItem, Point, Size};

use super::objects::{InlineObject, object_metrics};
use super::paragraph::{ParagraphInfo, SegmentPaint, fill, paints};
use crate::layout::cache::Cache;
use crate::layout::math::Maths;
use crate::layout::paragraph::LineSlot;
use crate::layout::set::set_line;
use crate::layout::{FaceMetrics, input_with};
use crate::style::Properties;
use crate::text::TextParagraph;

/// A paragraph set on its own lines, apart from any flow: a label of a
/// drawing (SPEC §9.3). Its lines are as long as they need, start-aligned
/// and not indented, and break only where its text forces a break.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Alone {
    /// The size of its lines together.
    pub size: Size,
    /// The baseline of its first line, from its top.
    pub baseline: Abs,
    /// The baseline of its last line, from its top.
    pub last_baseline: Abs,
    /// What it draws, from its top-left corner.
    pub items: EcoVec<(Point, FragmentItem)>,
}

/// Sets `paragraph` on its own lines ([`Alone`]), with its objects sized
/// by `maths`; `None` for a paragraph that sets no line.
pub(in crate::layout) fn set_alone(
    paragraph: &TextParagraph,
    props: &Properties,
    metrics: &mut FaceMetrics<'_>,
    maths: &Maths,
    cache: &Cache,
) -> Option<Alone> {
    let mut input = input_with(paragraph, props, metrics);
    input.style.indent = Abs::zero();
    input.style.hang = None;
    input.style.justify = false;
    input.style.align = crate::layout::paragraph::Align::Start;
    let objects: EcoVec<InlineObject> = if paragraph.objects.iter().any(crate::layout::math::sized)
    {
        paragraph
            .objects
            .iter()
            .map(|o| InlineObject::of(o, maths))
            .collect()
    } else {
        EcoVec::new()
    };
    input.objects = object_metrics(&objects);
    let slot = LineSlot {
        offset: Abs::zero(),
        width: Abs::pt(100_000.0),
    };
    let layout = cache.layout(&input, &[slot], None);
    let first = layout.lines.first()?;
    let last = layout.lines.last()?;
    let base: EcoVec<SegmentPaint> = paragraph
        .segments
        .iter()
        .zip(&input.segments)
        .map(|(seg, m)| SegmentPaint {
            face: seg.face.and_then(|f| u32::try_from(f).ok()),
            size: m.size,
            tracking: m.tracking,
            fill: fill(&seg.style, props),
            shift: m.shift,
            gap: m.gap,
            hyphens: EcoVec::new(),
        })
        .collect();
    let segments = paints(cache, &paragraph.shaped, &layout, &base);
    let left = layout.lines.iter().map(|l| l.x).fold(Abs::inf(), Abs::min);
    let right = layout
        .lines
        .iter()
        .map(|l| l.x + l.width)
        .fold(Abs::zero(), Abs::max);
    let top = first.baseline - first.ascent;
    let info = ParagraphInfo {
        shaped: paragraph.shaped.clone(),
        layout: layout.clone(),
        slot: LineSlot {
            offset: -left,
            width: slot.width,
        },
        style: input.style,
        metrics: input.segments.clone(),
        leading: input.style.leading,
        indent: Abs::zero(),
        widows: 1,
        orphans: 1,
        segments,
        sources: paragraph.sources.clone(),
        span: paragraph.span,
        objects,
        hooked: false,
        notes: EcoVec::new(),
        trailer: None,
        line_slots: EcoVec::new(),
        boxes: crate::layout::inline::boxes(paragraph, props),
        on_grid: None,
        run_ins: EcoVec::new(),
    };
    let mut items = Vec::new();
    for (index, line) in layout.lines.iter().enumerate() {
        set_line(&info, index, line.baseline - top, &mut items);
    }
    Some(Alone {
        size: Size::new(
            (right - left).max(Abs::zero()),
            (last.baseline + last.descent - top).max(Abs::zero()),
        ),
        baseline: first.baseline - top,
        last_baseline: last.baseline - top,
        items: items.into_iter().collect(),
    })
}
