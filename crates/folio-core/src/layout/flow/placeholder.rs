//! The box that stands for a missing image, and its text (SPEC §7.2,
//! #1341).

use std::hash::Hash;
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Fragment, FragmentItem, Point, Size, Stroke};
use folio_syntax::Span;
use folio_text::Shaped;

use super::paragraph::{ParagraphInfo, SegmentPaint, fill, paints};
use crate::layout::cache::Cache;
use crate::layout::master::BlockBox;
use crate::layout::paragraph::{
    LineSlot, ObjectMetrics, ParagraphInput, ParagraphLayout, ParagraphStyle, SegmentMetrics,
};
use crate::layout::set::set_line;
use crate::layout::{FaceMetrics, input_with};
use crate::style::{ComputedStyle, Properties};
use crate::text::{TextImage, TextParagraph, TextSource};

/// What draws the box that stands for an image whose file does not exist
/// (SPEC §7.2, #1341), at whatever size the image's is: its background and
/// borders, and its text on lines as wide as its content.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Placeholder {
    /// Its box, but for its width, which is the image's.
    block: BlockBox,
    /// Its text, before it is broken into lines.
    text: Label,
}

/// The text of a [`Placeholder`], as the paragraph builder and
/// [`set_line`] read it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct Label {
    shaped: Arc<Shaped>,
    style: ParagraphStyle,
    metrics: EcoVec<SegmentMetrics>,
    paints: EcoVec<SegmentPaint>,
    sources: EcoVec<TextSource>,
    span: Span,
}

impl Placeholder {
    /// The placeholder of `image` whose text is `paragraph`, with the box
    /// `style` gives it. Where that rounds no corner, its corners are the
    /// image's.
    pub(in crate::layout) fn new(
        paragraph: &TextParagraph,
        style: &ComputedStyle,
        image: &TextImage,
        props: &Properties,
        metrics: &mut FaceMetrics<'_>,
    ) -> Self {
        let mut block = BlockBox::of(style, props, paragraph.span, Abs::zero(), Abs::zero());
        if block.radius.iter().all(|r| r.is_zero()) {
            block.radius = crate::layout::math::image_radii(image);
        }
        let input = input_with(paragraph, props, metrics);
        let paints = paragraph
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
        Self {
            block,
            text: Label {
                shaped: paragraph.shaped.clone(),
                style: input.style,
                metrics: input.segments,
                paints,
                sources: paragraph.sources.clone(),
                span: paragraph.span,
            },
        }
    }

    /// What it draws in the box of an image of the size `image`, from the
    /// start of the image's baseline. Its text stands in the middle of the
    /// box, and the lines that do not fit in it are left out, so that the
    /// box keeps the image's size.
    pub(in crate::layout) fn items(
        &self,
        image: ObjectMetrics,
        cache: &Cache,
    ) -> EcoVec<(Point, FragmentItem)> {
        let size = Size::new(image.width, image.ascent);
        let mut own = Fragment::new(size);
        crate::layout::page::decorate(&mut own, &self.block);
        let mut items: Vec<(Point, FragmentItem)> = own.items.into_iter().collect();
        self.set_text(size, cache, &mut items);
        items
            .into_iter()
            .map(|(at, item)| (Point::new(at.x, at.y - size.height), item))
            .collect()
    }

    fn set_text(&self, size: Size, cache: &Cache, out: &mut Vec<(Point, FragmentItem)>) {
        let (padding, border) = (&self.block.padding, &self.block.border);
        let thick = |s: &Option<Stroke>| s.as_ref().map_or(Abs::zero(), |s| s.thickness);
        let left = padding.left + thick(&border.left);
        let top = padding.top + thick(&border.top);
        let width = size.width - left - padding.right - thick(&border.right);
        let height = size.height - top - padding.bottom - thick(&border.bottom);
        if width <= Abs::zero() || height <= Abs::zero() {
            return;
        }
        let text = &self.text;
        let slot = LineSlot {
            offset: left,
            width,
        };
        let input = ParagraphInput {
            shaped: &text.shaped,
            style: text.style,
            segments: text.metrics.clone(),
            objects: EcoVec::new(),
            boxes: EcoVec::new(),
        };
        let (layout, fitting) = fitted_lines(&input, Size::new(width, height), cache);
        let Some(first) = layout.lines.first() else {
            return;
        };
        let from = first.baseline - first.ascent;
        let Some(last) = fitting.checked_sub(1).map(|i| &layout.lines[i]) else {
            return;
        };
        let above = top + (height - (last.baseline + last.descent - from)) / 2.0 - from;
        let info = ParagraphInfo {
            line_slots: EcoVec::new(),
            shaped: text.shaped.clone(),
            layout: layout.clone(),
            slot,
            style: text.style,
            metrics: text.metrics.clone(),
            leading: text.style.leading,
            indent: text.style.indent,
            widows: 1,
            orphans: 1,
            segments: paints(cache, &text.shaped, &layout, &text.paints),
            sources: text.sources.clone(),
            span: text.span,
            objects: EcoVec::new(),
            hooked: false,
            notes: EcoVec::new(),
            trailer: None,
            boxes: EcoVec::new(),
            on_grid: None,
            run_ins: EcoVec::new(),
        };
        for (index, line) in layout.lines.iter().take(fitting).enumerate() {
            set_line(&info, index, line.baseline + above, out);
        }
    }
}

/// A text broken into lines for a box whose content is of the size `room`,
/// and how many of its lines fit there.
fn fitted_lines(
    input: &ParagraphInput<'_>,
    room: Size,
    cache: &Cache,
) -> (Arc<ParagraphLayout>, usize) {
    let slot = LineSlot {
        offset: Abs::zero(),
        width: room.width,
    };
    let layout = cache.layout(input, &[slot], None);
    let from = (layout.lines.first()).map_or(Abs::zero(), |l| l.baseline - l.ascent);
    let slack = Abs::pt(0.01);
    let fitting = layout
        .lines
        .iter()
        .take_while(|l| {
            l.baseline + l.descent - from <= room.height + slack && l.width <= room.width + slack
        })
        .count();
    (layout, fitting)
}

/// The text of the box of a missing image (SPEC §7.2, #1341) for the Office
/// writers, whose programs break it into lines themselves: how much of it
/// layout has room for.
#[derive(Debug, Clone)]
pub struct BoxText {
    shaped: Arc<Shaped>,
    style: ParagraphStyle,
    metrics: EcoVec<SegmentMetrics>,
}

impl BoxText {
    /// The text of a build's paragraph `index`; `None` where it has none.
    pub fn new(
        db: &dyn crate::db::Db,
        build: crate::db::Build<'_>,
        props: &Properties,
        index: usize,
    ) -> Option<Self> {
        let text = crate::text::text(db, build).as_ref()?;
        let paragraph = text.paragraphs.get(index)?;
        let fonts = crate::fonts::fonts(db, build.project(db));
        let input = crate::layout::input(paragraph, props, fonts);
        Some(Self {
            shaped: paragraph.shaped.clone(),
            style: input.style,
            metrics: input.segments,
        })
    }

    /// What of it layout shows in a box whose content is of the size
    /// `room`: the text of the lines that fit, how many these are, and how
    /// far apart they stand.
    pub fn fitting(&self, room: Size, cache: &Cache) -> (&str, usize, Abs) {
        let none = ("", 0, Abs::zero());
        if room.width <= Abs::zero() || room.height <= Abs::zero() {
            return none;
        }
        let input = ParagraphInput {
            shaped: &self.shaped,
            style: self.style,
            segments: self.metrics.clone(),
            objects: EcoVec::new(),
            boxes: EcoVec::new(),
        };
        let (layout, count) = fitted_lines(&input, room, cache);
        let lines = &layout.lines[..count];
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return none;
        };
        let apart = match count {
            1 => Abs::zero(),
            _ => (last.baseline - first.baseline) / (count - 1) as f64,
        };
        let text = self.shaped.text();
        (text.get(..last.content_end).unwrap_or(text), count, apart)
    }
}
