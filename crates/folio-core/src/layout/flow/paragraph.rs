//! The paragraphs of a flow: their lines broken at a width, and how their
//! text is set.

use std::hash::Hash;
use std::ops::Range;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Color, Em, Paint, SourceRef, Value};
use folio_syntax::Span;
use folio_text::{Glyph, ItemKind, Shaped};

use super::leaf::Leaf;
use super::notes::Anchor;
use super::objects::{InlineObject, object_metrics};
use super::shared::Caches;
use crate::layout::cache::Cache;
use crate::layout::inline::InlineBox;
use crate::layout::overlay::OnGrid;
use crate::layout::paragraph::{
    BoxMetrics, LineSlot, ObjectMetrics, ParagraphInput, ParagraphLayout, ParagraphStyle,
    SegmentMetrics,
};
use crate::span_map::source_ref;
use crate::style::{ComputedStyle, Properties};
use crate::text::{TextBlock, TextFlow, TextMath, TextParagraph, TextRunIn, TextSource};

/// A paragraph broken into lines, with what breaking it at another width
/// and setting its lines needs.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct ParagraphInfo {
    /// The paragraph shaped.
    pub shaped: Arc<Shaped>,
    /// Its lines, broken at the width of `slot`.
    pub layout: Arc<ParagraphLayout>,
    /// The slot its lines are placed in, from the left of the body.
    pub slot: LineSlot,
    /// What the paragraph builder reads of its style.
    pub style: ParagraphStyle,
    /// What the paragraph builder reads of each of its segments.
    pub metrics: EcoVec<SegmentMetrics>,
    /// The space between one line's descent and the next line's ascent.
    pub leading: Abs,
    /// The indent of the first line.
    pub indent: Abs,
    /// The fewest lines that may start a page.
    pub widows: usize,
    /// The fewest lines that may end a page.
    pub orphans: usize,
    /// How each segment of the paragraph is painted.
    pub segments: EcoVec<SegmentPaint>,
    /// Ranges of the text that are the text of a source node, in order.
    pub sources: EcoVec<TextSource>,
    /// The element whose content the paragraph is.
    pub span: Span,
    /// Its objects, in the order of the text, when any has a size; else
    /// none, and its objects are drawn as nothing.
    pub objects: EcoVec<InlineObject>,
    /// Whether the test hook of [`Regions::object`](crate::layout::Regions::object)
    /// sized its objects, so that its lines are not those [`lines`](crate::layout::lines)
    /// broke.
    pub hooked: bool,
    /// The footnotes anchored in it, in the order of the text (SPEC §7.8).
    pub notes: EcoVec<Anchor>,
    /// Where the `align-end` block trailer it ends with starts in its
    /// text (SPEC §5.1, §5.2), which its line sets flush with the end of
    /// the slot.
    pub trailer: Option<usize>,
    /// The slot of each line, from the left of the body, where text wraps
    /// around a float (SPEC §7.7): the last repeats for the lines past it.
    /// Empty where every line is in `slot`.
    pub line_slots: EcoVec<LineSlot>,
    /// The boxes of its inline elements (SPEC §7.2), drawn behind their
    /// text.
    pub boxes: EcoVec<InlineBox>,
    /// The lines of the space it lies over (`display: overlay`, SPEC §6.3),
    /// which the lines of `layout` stand on.
    pub on_grid: Option<OnGrid>,
    /// The run-in elements it starts with (SPEC §7.2), each set in a box
    /// of its own on each line it is on.
    pub run_ins: EcoVec<TextRunIn>,
}

impl ParagraphInfo {
    /// Whether it holds a picture or drawing in `range` of its text.
    pub(super) fn has_picture(&self, range: &Range<usize>) -> bool {
        self.picture(range).is_some()
    }

    /// The size of the tallest picture or drawing in `range`, where there
    /// is one.
    pub(super) fn picture(&self, range: &Range<usize>) -> Option<ObjectMetrics> {
        (self.objects.iter())
            .filter(|o| o.is_picture() && range.contains(&o.at))
            .map(|o| o.metrics.unwrap_or_default())
            .max_by_key(|m| m.ascent)
    }

    /// Whether it holds a formula, or anything else but pictures and spaces
    /// that is not text, in `range`.
    pub(super) fn has_formula(&self, range: &Range<usize>) -> bool {
        self.objects.iter().any(|o| {
            !o.is_picture()
                && range.contains(&o.at)
                && o.metrics.is_some_and(|m| m.ascent > Abs::zero())
        })
    }
}

/// `layout` on the lines of the space it lies over, where it lies over any.
pub(super) fn on_grid(grid: Option<&OnGrid>, layout: Arc<ParagraphLayout>) -> Arc<ParagraphLayout> {
    match grid {
        Some(grid) => grid.paragraph(&layout),
        None => layout,
    }
}

/// How a segment of a paragraph is set.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct SegmentPaint {
    /// Its face, as an index into [`Fonts::faces`](crate::fonts::Fonts::faces).
    pub face: Option<u32>,
    /// Its font size.
    pub size: Abs,
    /// The space added after every character.
    pub tracking: Abs,
    /// The paint of its glyphs.
    pub fill: Paint,
    /// How far its glyphs are raised above the baseline.
    pub shift: Abs,
    /// How wide it is set where it is a horizontal space (SPEC §4.2).
    pub gap: Option<Abs>,
    /// The hyphens its lines need, inserted ones (`-`) and the explicit
    /// ones Polish repeats: each with its glyphs in the segment's font, in
    /// font units of the units per em they come with.
    pub hyphens: EcoVec<(char, EcoVec<Glyph>, u16)>,
}

impl ParagraphInfo {
    /// The paragraph broken into lines in a region `width` wide, whose
    /// blocks are as much narrower or wider than in the body as the region
    /// is: itself where that is the width it was broken at, or else broken
    /// through the line-break cache, with the hyphens its new lines need,
    /// and shared with the flows that break it at that width too. The
    /// second value says whether it was broken again.
    ///
    /// Blocks are as much narrower as their body because their padding and
    /// borders are lengths; what depends on the body's width (tables, and
    /// images sized by a ratio) is laid out in a flow of that width
    /// instead (SPEC §7.1), or for a table in a block that takes in the
    /// margin column at each width it has ([`Band::others`](super::band::Band::others)), and a row
    /// that continues keeps the flows of its cells. So this serves a
    /// paragraph that continues onto a page of
    /// another width, at the width it started at, and the region widths
    /// that the test hooks give.
    pub(in crate::layout) fn at_width(
        self: &Arc<Self>,
        body: Abs,
        width: Abs,
        caches: Caches<'_>,
    ) -> (Arc<Self>, bool) {
        if width == body {
            return (self.clone(), false);
        }
        (self.broken_at(body, width, self.style, caches), true)
    }

    /// The rest of the paragraph, from byte `start` of its text, where a
    /// line of it starts, broken as [`Self::at_width`] breaks the whole: its
    /// first line has no indent and no hanging markers (SPEC §7.8,
    /// D-1967-1).
    pub(in crate::layout) fn rest_at(
        self: &Arc<Self>,
        start: usize,
        body: Abs,
        width: Abs,
        caches: Caches<'_>,
    ) -> Arc<Self> {
        let style = ParagraphStyle {
            from: Some(start),
            indent: Abs::zero(),
            hang: None,
            ..self.style
        };
        let rest = Arc::new(Self {
            style,
            indent: Abs::zero(),
            ..(**self).clone()
        });
        rest.broken_at(body, width, style, caches)
    }

    /// The paragraph as [`Self::at_width`] gives it, set a line longer
    /// where its spaces stretch far enough for that
    /// ([`ParagraphStyle::looser`]).
    pub(in crate::layout) fn looser_at(
        self: &Arc<Self>,
        body: Abs,
        width: Abs,
        caches: Caches<'_>,
    ) -> Arc<Self> {
        let style = ParagraphStyle {
            looser: true,
            ..self.style
        };
        self.broken_at(body, width, style, caches)
    }

    /// The paragraph broken again in a region `width` wide, as `style`
    /// asks.
    fn broken_at(
        self: &Arc<Self>,
        body: Abs,
        width: Abs,
        style: ParagraphStyle,
        caches: Caches<'_>,
    ) -> Arc<Self> {
        let slot = LineSlot {
            offset: self.slot.offset,
            width: (self.slot.width + (width - body)).max(Abs::zero()),
        };
        // Images are sized again in lines of the new width.
        let objects: EcoVec<InlineObject> = if self.objects.iter().any(InlineObject::follows_line) {
            self.objects
                .iter()
                .map(|o| o.resized(slot.width, self.indent, caches.cache))
                .collect()
        } else {
            self.objects.clone()
        };
        let input = ParagraphInput {
            shaped: &self.shaped,
            style,
            segments: self.metrics.clone(),
            objects: object_metrics(&objects),
            boxes: self.box_metrics(),
        };
        let layout = caches.cache.layout(
            &input,
            &[LineSlot {
                offset: Abs::zero(),
                width: slot.width,
            }],
            None,
        );
        let layout = on_grid(self.on_grid.as_ref(), layout);
        let segments = paints(caches.cache, &self.shaped, &layout, &self.segments);
        let info = Self {
            layout,
            slot,
            segments,
            objects,
            ..(**self).clone()
        };
        caches.shared.paragraph(info, caches.now)
    }

    /// What the paragraph builder reads of its boxes.
    pub(in crate::layout) fn box_metrics(&self) -> EcoVec<BoxMetrics> {
        crate::layout::inline::box_metrics(&self.boxes, &self.shaped)
    }

    /// The slot of line `index`, from the left of the body.
    pub(in crate::layout) fn line_slot(&self, index: usize) -> LineSlot {
        match self.line_slots.get(index).or(self.line_slots.last()) {
            Some(slot) => *slot,
            None => self.slot,
        }
    }

    /// The paragraph broken again with a slot per line, from the left of
    /// the body (SPEC §7.7), through the line-break cache, with the hyphens
    /// its new lines need.
    pub(in crate::layout) fn with_slots(
        self: &Arc<Self>,
        slots: &[LineSlot],
        caches: Caches<'_>,
    ) -> Arc<Self> {
        // Images are sized again in its narrowest line, so that they fit
        // whichever line they fall on.
        let narrowest = slots
            .iter()
            .map(|s| s.width)
            .fold(self.slot.width, Abs::min);
        let objects: EcoVec<InlineObject> = if self.objects.iter().any(InlineObject::follows_line) {
            self.objects
                .iter()
                .map(|o| o.resized(narrowest, self.indent, caches.cache))
                .collect()
        } else {
            self.objects.clone()
        };
        let input = ParagraphInput {
            shaped: &self.shaped,
            style: self.style,
            segments: self.metrics.clone(),
            objects: object_metrics(&objects),
            boxes: self.box_metrics(),
        };
        let relative: Vec<LineSlot> = slots
            .iter()
            .map(|s| LineSlot {
                offset: Abs::zero(),
                width: s.width,
            })
            .collect();
        let layout = caches.cache.layout(&input, &relative, None);
        let layout = on_grid(self.on_grid.as_ref(), layout);
        let segments = paints(caches.cache, &self.shaped, &layout, &self.segments);
        let info = Self {
            layout,
            segments,
            objects,
            line_slots: slots.iter().copied().collect(),
            ..(**self).clone()
        };
        caches.shared.paragraph(info, caches.now)
    }

    /// The source of the bytes `range` of the paragraph's text, as a glyph
    /// that shows them names it ([`folio_component::Glyph::source`]): the
    /// node the first byte comes from, with the bytes of its text that the
    /// range shows up to the node's end; or the whole of the paragraph's
    /// element where no node gave the text. An empty range, such as where a
    /// break inserts a hyphen, is a position in the node of the text before
    /// it.
    pub(in crate::layout) fn source(&self, range: Range<usize>) -> (SourceRef, Range<u32>) {
        let at = range.start;
        let probe = if range.is_empty() {
            at.saturating_sub(1)
        } else {
            at
        };
        let i = self.sources.partition_point(|s| s.range.end <= probe);
        // An empty range stays empty, even where the node's text is not
        // the paragraph's as it is: it is a position, and the PDF writer
        // tells a hyphen a break inserts by it.
        let (span, within) = match self.sources.get(i) {
            Some(source) if source.range.start <= probe => {
                (source.span, source.within(range.clone()))
            }
            _ => (self.span, TextSource::WHOLE),
        };
        let within = if range.is_empty() {
            within.end..within.end
        } else {
            within
        };
        (source_ref(span), offset(within.start)..offset(within.end))
    }
}

fn offset(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// Whether the first line of `leaf`, or its last where `last`, is a line
/// of a paragraph that holds no picture or drawing.
pub(super) fn plain_line(leaf: &Leaf, last: bool) -> bool {
    let Leaf::Paragraph(info) = leaf else {
        return false;
    };
    let lines = &info.layout.lines;
    let line = if last { lines.last() } else { lines.first() };
    line.is_some_and(|line| !info.has_picture(&line.range))
}

/// A paragraph's text with each inline formula's reading in place of the
/// object character of its first chunk, and its other chunks' left as
/// they are, for a running mark, which shows a formula's text (D-1031-1).
/// Of a run-in element, the bytes `range` of its paragraph (SPEC §7.2).
pub(super) fn with_formulas(
    paragraph: &TextParagraph,
    range: Option<Range<usize>>,
    maths: &[TextMath],
) -> String {
    let text = paragraph.shaped.text();
    let range = range.unwrap_or(0..text.len());
    let mut out = String::with_capacity(text.len());
    let mut objects = paragraph.objects.iter().peekable();
    for (at, c) in text.char_indices() {
        while objects.next_if(|o| o.at < at).is_some() {}
        let object = objects.next_if(|o| o.at == at);
        if !range.contains(&at) {
            continue;
        }
        match object.and_then(|o| o.math.as_ref()) {
            Some(chunk) if c == folio_text::OBJECT => {
                if chunk.chunk == 0
                    && let Some(math) = maths.get(chunk.formula)
                {
                    let reading = math.formula.reading(&math.settings.number).to_string();
                    out.push_str(&reading.replace(folio_text::OBJECT, ""));
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// The text of a running mark from its paragraph's text, formulas as
/// their readings ([`with_formulas`]): without the placeholders of other
/// inline objects (images, footnote anchors), and with runs of breakable
/// spaces made one, no-break spaces kept.
pub(super) fn mark_text(text: &str) -> EcoString {
    let breakable = |c: char| {
        c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{2060}')
    };
    let mut out = EcoString::new();
    let mut space = false;
    for c in text.chars().filter(|&c| c != folio_text::OBJECT) {
        if breakable(c) {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    out
}

/// The first paragraph of `block`, in document order, as an index into the
/// build's text.
pub(in crate::layout) fn first_paragraph(block: &TextBlock) -> Option<usize> {
    block.children.iter().find_map(|child| match child {
        TextFlow::Paragraph(i) => Some(*i),
        TextFlow::Block(b) => first_paragraph(b),
    })
}

/// The first text of `block`, in document order: its paragraph, as an index
/// into the build's text, and for a run-in element (SPEC §7.2), the bytes
/// of the paragraph's text that are the element's.
pub(in crate::layout) fn first_text(block: &TextBlock) -> Option<(usize, Option<Range<usize>>)> {
    if let Some(run_in) = &block.run_in {
        return Some((run_in.paragraph, Some(run_in.range.clone())));
    }
    block.children.iter().find_map(|child| match child {
        TextFlow::Paragraph(i) => Some((*i, None)),
        TextFlow::Block(b) => first_text(b),
    })
}

/// The paints of a paragraph's segments, `base`, with the hyphens that its
/// lines in `layout` need: an inserted one at a line's end, and the
/// explicit one a line repeats at its start, each in its segment's font.
pub(in crate::layout) fn paints(
    cache: &Cache,
    shaped: &Shaped,
    layout: &ParagraphLayout,
    base: &EcoVec<SegmentPaint>,
) -> EcoVec<SegmentPaint> {
    let segments = &shaped.paragraph.segments;
    let mut needs: Vec<Vec<char>> = vec![Vec::new(); segments.len()];
    let segment_at = |offset: usize| {
        segments
            .partition_point(|s| s.range.end < offset)
            .min(segments.len().saturating_sub(1))
    };
    let text = shaped.text();
    for line in &layout.lines {
        let mut need = |at: usize, c: char| {
            let list = &mut needs[segment_at(at)];
            if !list.contains(&c) {
                list.push(c);
            }
        };
        if line.hyphen {
            need(line.content_end, '-');
        }
        if line.repeated_hyphen {
            let end = shaped.paragraph.before_anchors(line.range.start);
            if let Some(c) = text[..end].chars().next_back() {
                need(end, c);
            }
        }
    }
    base.iter()
        .enumerate()
        .map(|(i, paint)| SegmentPaint {
            hyphens: needs
                .get(i)
                .into_iter()
                .flatten()
                .filter_map(|&c| {
                    let (glyphs, units) = cache.hyphen(segments.get(i)?, c)?;
                    Some((c, glyphs, units))
                })
                .collect(),
            ..paint.clone()
        })
        .collect()
}

/// The paint of text in a style: its `color`.
pub(in crate::layout) fn fill(style: &ComputedStyle, props: &Properties) -> Paint {
    match style.value(props, crate::layout::builtin(props, "color")) {
        Some(Value::Color(color)) => Paint::Solid(*color),
        _ => Paint::Solid(Color::BLACK),
    }
}

/// A length in font units of a face at a size, as ems.
pub(in crate::layout) fn em(units: i32, units_per_em: u16) -> Em {
    Em::new(f64::from(units) / f64::from(units_per_em.max(1)))
}

/// Whether an item of a shaped paragraph holds glyphs.
pub(in crate::layout) fn glyphs(kind: &ItemKind) -> Option<(&EcoVec<Glyph>, u16)> {
    match kind {
        ItemKind::Glyphs {
            glyphs,
            units_per_em,
        } => Some((glyphs, *units_per_em)),
        _ => None,
    }
}
