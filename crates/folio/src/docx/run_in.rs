//! Run-in elements in Word (`display: run-in`, SPEC §7.2, §11.2,
//! D-1643-2).
//!
//! The text stage sets a run-in element at the start of the paragraph
//! after it, and layout breaks the two into lines as one. Word shows them
//! so with its *style separator*: the element stays a paragraph of its
//! own, in its own style and level of the outline, so that the navigation
//! pane and the contents list it, and its paragraph mark is hidden
//! (`w:vanish` with `w:specVanish`), so that the next paragraph goes on
//! after it on the same line. [`split`] gives the element its paragraph
//! back before the document is walked, with the separator at the start of
//! the paragraph after it, in the element's style, and [`join`] gives the
//! joined paragraphs one paragraph formatting, whichever of them Word
//! reads it from. The separator takes a character style that follows the
//! element's style ([`State::separator_of`]), so that restyling the element
//! in Word restyles it too (D-1738-1).

use std::collections::HashMap;
use std::ops::Range;

use folio_component::Location;
use folio_core::text::{
    Collected, CollectedParagraph, SegmentStyle, TextAnchor, TextBlock, TextBox, TextFlow,
    TextObject, TextSource,
};
use folio_ooxml::docx::{Align, Block, Inline, LineHeight, Paragraph, ParagraphFormat};
use folio_ooxml::report::DirectReason;
use folio_text::Segment;

use super::Cx;
use super::styles::Mask;

/// The paragraph of the text stage each paragraph [`split`] made or cut is a
/// part of, where in its text it starts, and how many bytes of the
/// separator before it that text starts with.
type Parts = HashMap<usize, (usize, usize, usize)>;

/// What the walk keeps of paragraphs that run in.
#[derive(Debug, Default)]
pub(super) struct State<'a> {
    /// What [`split`] made.
    parts: Parts,
    /// The run-in elements whose paragraph is not written yet.
    pub(super) queue: Vec<&'a TextBlock>,
    /// What runs in to a paragraph is written now: its element, for the
    /// export report.
    open: Option<String>,
    /// [`Head::above`] of what is written now.
    above: Option<u32>,
    /// Whether what is written now runs in after another element.
    after: bool,
    /// Whether the paragraph written now goes on after a run-in element.
    pub(super) continues: bool,
    /// How many bytes at the start of the paragraph written now are the
    /// separator of the element it goes on after.
    pub(super) separator: usize,
    /// The provisional style id of the run-in element written last, and
    /// the fields content overrides around it set.
    last: Option<(String, Mask)>,
    /// The drafts that run in to the paragraph written next.
    pending: Vec<(usize, Head)>,
    /// The drafts that run in to the draft after them, once the paragraph
    /// at the end of their line is written.
    pub(super) heads: HashMap<usize, Head>,
    /// The elements' paragraphs whose notes wait for the paragraph they run
    /// in to, so that none stands between the two.
    waiting: Vec<&'a CollectedParagraph>,
}

/// A draft that runs in to the next.
#[derive(Debug, Clone)]
pub(super) struct Head {
    /// The name of its element, for the export report.
    element: String,
    /// The greatest space before of what stands on its line, in twentieths
    /// of a point, or `None` where the line starts a table's cell, at whose
    /// edge Folio sets none.
    pub(super) above: Option<u32>,
}

impl State<'_> {
    /// With what [`split`] says of the paragraphs it made.
    pub(super) fn new(parts: Parts) -> Self {
        Self {
            parts,
            ..Self::default()
        }
    }

    /// Whether the paragraph written now is the separator between two run-in
    /// elements.
    pub(super) fn separates(&self) -> bool {
        self.continues && self.open.is_some()
    }

    /// Whether the run-in element written now stands on its line after
    /// another, where Word shows no list number.
    pub(super) fn follows(&self) -> bool {
        self.after && self.open.is_some()
    }

    /// Whether a run-in element that waits for the paragraph written next
    /// is a heading or holds a note, which Word sets in no text box.
    pub(super) fn holds_unboxable(&self, collected: &Collected) -> bool {
        self.queue.iter().any(|block| {
            block.element.namespace.is_none() && block.element.name.as_str() == "heading"
                || block.children.iter().any(|child| {
                    matches!(child, TextFlow::Paragraph(i)
                        if !collected.paragraphs[*i].notes.is_empty())
                })
        })
    }

    /// Where paragraph `index` stands in the text layout sets: the
    /// paragraph of the text stage, and the byte of its text it starts at.
    pub(super) fn laid(&self, index: usize) -> (usize, usize) {
        self.parts
            .get(&index)
            .map_or((index, 0), |&(laid, from, _)| (laid, from))
    }

    /// The paragraphs that hold the text of paragraph `laid` of the text
    /// stage, each with the byte of that text it starts at.
    pub(super) fn parts_of(&self, laid: usize) -> Vec<(usize, usize)> {
        let mut parts: Vec<(usize, usize)> = (self.parts.iter())
            .filter(|(_, part)| part.0 == laid)
            .map(|(&at, &(_, from, _))| (at, from))
            .collect();
        parts.sort_unstable_by_key(|&(_, from)| from);
        if parts.is_empty() {
            parts.push((laid, 0));
        }
        parts
    }

    /// Notes that the paragraph at `index` is written now: whether it goes
    /// on after a run-in element, and what of it is that one's separator.
    pub(super) fn enter(&mut self, index: usize, continues: bool) {
        self.continues = continues;
        self.separator = self.parts.get(&index).map_or(0, |&(.., len)| len);
    }

    /// Notes that the paragraph [`Self::enter`] named is written.
    pub(super) fn leave(&mut self) {
        self.continues = false;
        self.separator = 0;
    }

    /// Notes the style of the paragraph written now, where it is a run-in
    /// element's own, for the separator after it.
    pub(super) fn styled(&mut self, id: &str, mask: Mask) {
        if self.open.is_some() && !self.continues {
            self.last = Some((id.to_owned(), mask));
        }
    }

    /// The style and override fields of the element whose separator the
    /// text of the paragraph written now is at `from`, if it is one's.
    pub(super) fn separator_of(&self, from: usize) -> Option<&(String, Mask)> {
        self.last.as_ref().filter(|_| from < self.separator)
    }
}

/// Writes the elements that run in to the paragraph at `index`, which is
/// written next, in the blocks around it: so what those blocks and its own
/// give their first paragraph (a page break, a section, the edge of a
/// table's cell) is the first element's, which starts the line.
pub(super) fn write(cx: &mut Cx<'_>, index: usize) {
    let (laid, _) = cx.run_ins.laid(index);
    let runs = |b: &&TextBlock| b.run_in.as_ref().is_some_and(|r| r.paragraph == laid);
    cx.run_ins.last = None;
    let mut blocks = std::mem::take(&mut cx.run_ins.queue);
    blocks.retain(runs);
    if blocks.is_empty() {
        return;
    }
    let edge = cx.cell.2 != super::styles::CellEdges::Kept
        && cx.render.cells.last() == Some(&cx.drafts.len());
    let around = cx.enclosing.last().copied();
    let above = blocks
        .iter()
        .copied()
        .chain(around)
        .filter_map(|b| super::styles::paragraph_format(cx.props, &b.style).space_before)
        .max();
    let above = above.filter(|_| !edge);
    for block in &blocks {
        super::sections::starts_line(cx, block);
    }
    for (i, block) in blocks.into_iter().enumerate() {
        cx.run_ins.after = i > 0;
        cx.run_ins.open = Some(block.element.to_string());
        let children = block.children.iter().filter_map(|child| match child {
            TextFlow::Paragraph(index) => Some(*index),
            TextFlow::Block(_) => None,
        });
        let children: Vec<usize> = children.collect();
        let Some((&own, between)) = children.split_last() else {
            continue;
        };
        for &index in between {
            part_at(cx, index, above, true);
        }
        let from = cx.drafts.len();
        cx.enclosing.push(block);
        super::numbering::enter(cx, block);
        part_at(cx, own, above, false);
        super::numbering::leave(cx, block);
        cx.enclosing.pop();
        super::sections::leave(cx, block, super::sections::Entered::at(from));
    }
    cx.run_ins.open = None;
}

/// The blocks that `enclosing`, the blocks around what is written now, give
/// its style: without those of the paragraph a run-in element, the last of
/// them, is written in, which stand beside it and not around it.
pub(super) fn around<'a>(enclosing: &[&'a TextBlock]) -> Vec<&'a TextBlock> {
    let mut out = enclosing.to_vec();
    if let Some((&own, before)) = enclosing.split_last()
        && own.run_in.is_some()
    {
        let holds = |b: &&TextBlock| {
            let held = |c: &TextFlow| matches!(c, TextFlow::Block(c) if std::ptr::eq(c, own));
            b.children.iter().any(held)
        };
        if let Some(parent) = before.iter().rposition(holds) {
            out.truncate(parent + 1);
            out.push(own);
        }
    }
    out
}

/// Writes one paragraph that runs in to the next, which `continues` the
/// line as the separator between two elements does.
fn part_at(cx: &mut Cx<'_>, index: usize, above: Option<u32>, continues: bool) {
    let paragraph = &cx.collected.paragraphs[index];
    let (next, at) = (cx.render.floats.next, cx.paragraph_at.take());
    cx.run_ins.enter(index, continues);
    if !continues {
        cx.run_ins.last = None;
    }
    cx.run_ins.above = above;
    cx.paragraph(paragraph);
    cx.run_ins.leave();
    cx.render.floats.next = next;
    cx.paragraph_at = at;
}

/// Notes that the draft pushed next is written: it runs in to the one after
/// it, or it ends the line of those that ran in to it.
pub(super) fn written(cx: &mut Cx<'_>) {
    let State {
        open,
        above,
        pending,
        heads,
        ..
    } = &mut cx.run_ins;
    match open {
        Some(element) => pending.push((
            cx.drafts.len(),
            Head {
                element: element.clone(),
                above: *above,
            },
        )),
        None => heads.extend(pending.drain(..)),
    }
}

/// Keeps `paragraph`'s notes until its line is written, and gives those of
/// the whole line at its end.
pub(super) fn notes<'a>(
    cx: &mut Cx<'a>,
    paragraph: &'a CollectedParagraph,
) -> Vec<&'a CollectedParagraph> {
    cx.run_ins.waiting.push(paragraph);
    match cx.run_ins.open {
        Some(_) => Vec::new(),
        None => {
            // Those whose paragraph is not written stand on their own.
            cx.run_ins.pending.clear();
            std::mem::take(&mut cx.run_ins.waiting)
        }
    }
}

/// The text of a build with each run-in element in a paragraph of its own
/// again, in its block, and the paragraph it runs in to without it, from
/// its separator on; with what [`State::laid`] reads. `None` where no
/// element runs in. Where `editable`, the elements stand on lines of their own
/// and what separated them from the text is left out.
pub(super) fn split(collected: &Collected, editable: bool) -> Option<(Collected, Parts)> {
    if collected.paragraphs.iter().all(|p| p.run_ins.is_empty()) {
        return None;
    }
    let mut out = collected.clone();
    let mut parts = HashMap::new();
    let mut heads = HashMap::new();
    for (index, paragraph) in collected.paragraphs.iter().enumerate() {
        // Where the part written next starts: the first with the markers
        // before the elements, the last with the last one's separator.
        let (mut from, mut separator) = (0, 0);
        for (i, run_in) in paragraph.run_ins.iter().enumerate() {
            let mut add = |range: Range<usize>, location: Location, separator| {
                let at = out.paragraphs.len();
                parts.insert(at, (index, range.start, separator));
                out.paragraphs.push(CollectedParagraph {
                    location,
                    ..part(paragraph, range)
                });
                at
            };
            // The separator between two elements is neither's.
            let between = (i > 0 && from < run_in.range.start && !editable)
                .then(|| add(from..run_in.range.start, Location::DETACHED, separator));
            let start = if i == 0 { 0 } else { run_in.range.start };
            let head = add(start..run_in.separator, run_in.location, 0);
            heads.insert(run_in.location, (between, head));
            from = match editable {
                true => run_in.range.end,
                false => run_in.separator,
            };
            separator = run_in.range.end.saturating_sub(from);
        }
        if from > 0 {
            let whole = 0..paragraph.paragraph.text.len();
            out.paragraphs.make_mut()[index] = part(paragraph, from..whole.end);
            parts.insert(index, (index, from, separator));
        }
    }
    give(&mut out.root, &heads, &mut out.paragraphs);
    for note in out.notes.make_mut() {
        give(note, &heads, &mut out.paragraphs);
    }
    Some((out, parts))
}

/// Puts each run-in element's paragraph in its block below `block`, in the
/// element's style, after the separator before it, if one stands there.
fn give(
    block: &mut TextBlock,
    heads: &HashMap<Location, (Option<usize>, usize)>,
    paragraphs: &mut ecow::EcoVec<CollectedParagraph>,
) {
    if block.run_in.is_some()
        && let Some(&(between, at)) = heads.get(&block.location)
    {
        let paragraph = &mut paragraphs.make_mut()[at];
        paragraph.style = block.style.clone();
        paragraph.span = block.span;
        paragraph.location = block.location;
        let written = between.into_iter().chain([at]);
        block.children.extend(written.map(TextFlow::Paragraph));
        return;
    }
    if !holds(block) {
        return;
    }
    for child in block.children.make_mut() {
        if let TextFlow::Block(child) = child {
            give(child, heads, paragraphs);
        }
    }
}

/// Whether a run-in element stands below a block.
fn holds(block: &TextBlock) -> bool {
    block.children.iter().any(|child| match child {
        TextFlow::Block(child) => child.run_in.is_some() || holds(child),
        TextFlow::Paragraph(_) => false,
    })
}

/// The bytes `range` of a paragraph's text as a paragraph of its own.
fn part(whole: &CollectedParagraph, range: Range<usize>) -> CollectedParagraph {
    // A range of the whole text in the part, where they meet.
    let cut = |r: &Range<usize>| {
        let (start, end) = (r.start.max(range.start), r.end.min(range.end));
        (start < end).then(|| start - range.start..end - range.start)
    };
    let (segments, styles): (Vec<Segment>, Vec<SegmentStyle>) = whole
        .paragraph
        .segments
        .iter()
        .zip(&whole.segments)
        .filter_map(|(segment, style)| {
            let segment = Segment {
                range: cut(&segment.range)?,
                ..segment.clone()
            };
            Some((segment, style.clone()))
        })
        .unzip();
    let inside = |at: usize| range.contains(&at).then(|| at - range.start);
    CollectedParagraph {
        paragraph: folio_text::Paragraph {
            text: whole.paragraph.text[range.clone()].into(),
            segments: segments.into_iter().collect(),
        },
        style: whole.style.clone(),
        span: whole.span,
        location: whole.location,
        segments: styles.into_iter().collect(),
        sources: whole
            .sources
            .iter()
            .filter_map(|source| {
                let kept = cut(&source.range)?;
                Some(TextSource {
                    within: source.within(kept.start + range.start..kept.end + range.start),
                    range: kept,
                    ..source.clone()
                })
            })
            .collect(),
        objects: whole
            .objects
            .iter()
            .filter_map(|object| {
                Some(TextObject {
                    at: inside(object.at)?,
                    ..object.clone()
                })
            })
            .collect(),
        notes: whole
            .notes
            .iter()
            .filter_map(|anchor| {
                Some(TextAnchor {
                    range: cut(&anchor.range)?,
                    ..anchor.clone()
                })
            })
            .collect(),
        trailer: whole.trailer.and_then(inside),
        hung_from: whole.hung_from.and_then(inside),
        boxes: whole
            .boxes
            .iter()
            .filter_map(|inline| {
                Some(TextBox {
                    range: cut(&inline.range)?,
                    ..inline.clone()
                })
            })
            .collect(),
        run_ins: ecow::EcoVec::new(),
        // The markers that hang are at the start of the first part.
        hang: whole.hang.filter(|_| range.start == 0),
        pauses: whole
            .pauses
            .iter()
            .filter(|(at, _)| {
                range.contains(at) || (*at == range.end && range.end == whole.paragraph.text.len())
            })
            .map(|(at, location)| (at - range.start, *location))
            .collect(),
    }
}

/// What a paragraph's own formatting, else its style's, says.
fn value<T>(
    paragraph: &ParagraphFormat,
    own: Option<&ParagraphFormat>,
    field: fn(&ParagraphFormat) -> Option<T>,
) -> Option<T> {
    field(paragraph).or_else(|| own.and_then(field))
}

/// The paragraph the draft at `index` made.
fn made(blocks: &mut [(Option<usize>, Vec<Block>)], index: usize) -> Option<&mut Paragraph> {
    match blocks.get_mut(index)?.1.first_mut()? {
        Block::Paragraph(paragraph) => Some(paragraph),
        _ => None,
    }
}

/// Gives the paragraph `next`, whose style gives it `own`, what stands
/// above and before the line that `heads`, each with its style's
/// formatting, start: the greatest space before, as Folio collapses them,
/// their page break and the indents, where the markers of a list item are.
/// [`join`] leaves the page break to the first of them.
pub(super) fn above(
    next: &mut Paragraph,
    own: Option<&ParagraphFormat>,
    heads: &[(usize, Head, ParagraphFormat)],
    blocks: &mut [(Option<usize>, Vec<Block>)],
) {
    let breaks = |f: &ParagraphFormat, own| value(f, own, |f| f.page_break_before) == Some(true);
    let mut page = breaks(&next.format, own);
    for (draft, _, own) in heads {
        page |= made(blocks, *draft).is_some_and(|p| breaks(&p.format, Some(own)));
    }
    if page {
        next.format.page_break_before = Some(true);
    }
    let Some((draft, head, head_own)) = heads.first() else {
        return;
    };
    let Some(first) = made(blocks, *draft) else {
        return;
    };
    let space = value(&first.format, Some(head_own), |f| f.space_before).unwrap_or(0);
    let space = space.max(head.above.unwrap_or(0));
    if value(&next.format, own, |f| f.space_before).unwrap_or(0) != space {
        next.format.space_before = Some(space);
    }
    // The line that holds the text off the top of a frame shapes draw.
    let held = value(&first.format, Some(head_own), |f| f.borders);
    if held.is_some_and(|b| b.behind) {
        next.format.borders = held;
    }
    if first.format.indent_start.is_some() {
        next.format.indent_start = first.format.indent_start;
        next.format.hanging = first.format.hanging;
        next.format.label_tab = first.format.label_tab;
        next.format.text_tab = first.format.text_tab;
    }
}

/// Hides the mark of each of `heads` and gives it the paragraph formatting
/// of `next`, the paragraph that ends their line, whose style gives it
/// `next_own`, as far as it differs: they are one paragraph on the page.
/// Its page break stays on the first alone. The export report lists what
/// changes.
pub(super) fn join(
    cx: &mut Cx<'_>,
    blocks: &mut [(Option<usize>, Vec<Block>)],
    heads: &[(usize, Head, ParagraphFormat)],
    next: &mut ParagraphFormat,
    next_own: Option<&ParagraphFormat>,
) {
    let page = value(next, next_own, |f| f.page_break_before) == Some(true);
    for (i, (draft, head, own)) in heads.iter().enumerate() {
        let Some(paragraph) = made(blocks, *draft) else {
            continue;
        };
        paragraph.run_in = true;
        let mut changed = ParagraphFormat::default();
        let format = &mut paragraph.format;
        let mut set = |field: fn(&mut ParagraphFormat)| field(&mut changed);
        macro_rules! same {
            ($field:ident, $want:expr, $default:expr) => {
                let want = $want;
                if value(format, Some(own), |f| f.$field).unwrap_or($default) != want {
                    format.$field = Some(want);
                    set(|f| f.$field = Some($default));
                }
            };
            ($field:ident, $default:expr) => {
                same!(
                    $field,
                    value(next, next_own, |f| f.$field).unwrap_or($default),
                    $default
                );
            };
        }
        same!(page_break_before, page && i == 0, false);
        same!(space_before, 0);
        same!(space_after, 0);
        same!(keep_next, false);
        same!(keep_lines, false);
        same!(align, Align::Start);
        same!(first_line, 0);
        same!(hyphenate, true);
        same!(line, LineHeight::AtLeast(0));
        if let Some(line) = value(next, next_own, |f| f.line_exact) {
            format.line_exact = Some(line);
        }
        // The stop of a trailer at the end of the line, or past it.
        if next.end_tab.is_some() {
            format.end_tab = next.end_tab;
            format.overhang = next.overhang;
            format.end_tab_dots = next.end_tab_dots;
            if next.overhang.is_some() {
                format.indent_end = next.indent_end;
            }
        }
        if i > 0 && next.indent_start.is_some() && format.numbering.is_none() {
            format.indent_start = next.indent_start;
            format.hanging = next.hanging;
            format.label_tab = next.label_tab;
            format.text_tab = next.text_tab;
        }
        let at = paragraph.content.iter().find_map(|inline| match inline {
            Inline::Run(run) => Some(run.provenance),
            _ => None,
        });
        let Some(at) = at else {
            continue;
        };
        for property in changed.properties() {
            cx.direct.push(folio_ooxml::docx::Direct {
                property: property.to_owned(),
                element: head.element.clone(),
                reason: DirectReason::NoStyleEquivalent,
                at,
            });
        }
    }
    if page {
        next.page_break_before = next_own
            .is_some_and(|o| o.page_break_before == Some(true))
            .then_some(false);
    }
}

/// Keeps the drafts at the end of `blocks` that run in to the one after
/// them on its page too, which is kept with what follows it.
pub(super) fn keep(blocks: &mut [(Option<usize>, Vec<Block>)]) {
    for (_, written) in blocks.iter_mut().rev() {
        match written.last_mut() {
            Some(Block::Paragraph(p)) if p.run_in => p.format.keep_next = Some(true),
            _ => break,
        }
    }
}
