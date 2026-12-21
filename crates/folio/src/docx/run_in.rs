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
//! reads it from.

use std::collections::HashMap;
use std::ops::Range;

use folio_core::text::{
    Collected, CollectedParagraph, SegmentStyle, TextAnchor, TextBlock, TextBox, TextFlow,
    TextObject, TextSource,
};
use folio_ooxml::docx::{Align, Block, Inline, Paragraph, ParagraphFormat};
use folio_ooxml::report::DirectReason;
use folio_text::Segment;

use super::Cx;

/// What the walk keeps of paragraphs that run in.
#[derive(Debug, Default)]
pub(super) struct State<'a> {
    /// The paragraph of the text stage each paragraph [`split`] made or cut
    /// is a part of, and where in its text it starts.
    parts: HashMap<usize, (usize, usize)>,
    /// Whether the paragraph written now is a run-in element's.
    pub(super) open: bool,
    /// Whether the paragraph written now goes on after a run-in element.
    pub(super) continues: bool,
    /// The drafts of run-in elements, each before the draft it runs in to,
    /// with their elements' names.
    pub(super) heads: HashMap<usize, String>,
    /// The elements' paragraphs whose notes wait for the paragraph they run
    /// in to, so that none stands between the two.
    pub(super) waiting: Vec<&'a CollectedParagraph>,
}

impl State<'_> {
    /// With what [`split`] says of the paragraphs it made.
    pub(super) fn new(parts: HashMap<usize, (usize, usize)>) -> Self {
        Self {
            parts,
            ..Self::default()
        }
    }

    /// Where paragraph `index` stands in the text layout sets: the
    /// paragraph of the text stage, and the byte of its text it starts at.
    pub(super) fn laid(&self, index: usize) -> (usize, usize) {
        self.parts.get(&index).copied().unwrap_or((index, 0))
    }
}

/// The text of a build with each run-in element in a paragraph of its own
/// again, in its block, and the paragraph it runs in to without it, from
/// its separator on; with what [`State::laid`] reads. `None` where no
/// element runs in.
pub(super) fn split(collected: &Collected) -> Option<(Collected, HashMap<usize, (usize, usize)>)> {
    if collected.paragraphs.iter().all(|p| p.run_ins.is_empty()) {
        return None;
    }
    let mut out = collected.clone();
    let mut parts = HashMap::new();
    let mut heads: HashMap<_, usize> = HashMap::new();
    for (index, paragraph) in collected.paragraphs.iter().enumerate() {
        let mut from = 0;
        for run_in in &paragraph.run_ins {
            let at = out.paragraphs.len();
            out.paragraphs.push(part(paragraph, from..run_in.separator));
            parts.insert(at, (index, from));
            heads.insert(run_in.location, at);
            from = run_in.separator;
        }
        if from > 0 {
            let whole = 0..paragraph.paragraph.text.len();
            out.paragraphs.make_mut()[index] = part(paragraph, from..whole.end);
            parts.insert(index, (index, from));
        }
    }
    give(&mut out.root, &heads, &mut out.paragraphs);
    for note in out.notes.make_mut() {
        give(note, &heads, &mut out.paragraphs);
    }
    Some((out, parts))
}

/// Puts each run-in element's paragraph in its block below `block`, in the
/// element's style.
fn give(
    block: &mut TextBlock,
    heads: &HashMap<folio_component::Location, usize>,
    paragraphs: &mut ecow::EcoVec<CollectedParagraph>,
) {
    if block.run_in.is_some()
        && let Some(&at) = heads.get(&block.location)
    {
        let paragraph = &mut paragraphs.make_mut()[at];
        paragraph.style = block.style.clone();
        paragraph.span = block.span;
        paragraph.location = block.location;
        block.children.push(TextFlow::Paragraph(at));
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

/// A run-in element's paragraph waiting for the one it runs in to.
#[derive(Debug)]
pub(super) struct Head {
    /// The draft it was made from.
    pub(super) draft: usize,
    /// The style id of that draft.
    pub(super) style: String,
    /// The name of its element, for the export report.
    pub(super) element: String,
    /// What its style gives it.
    pub(super) own: ParagraphFormat,
}

/// What a paragraph's own formatting, else its style's, says.
fn value<T>(
    paragraph: &ParagraphFormat,
    own: Option<&ParagraphFormat>,
    field: fn(&ParagraphFormat) -> Option<T>,
) -> Option<T> {
    field(paragraph).or_else(|| own.and_then(field))
}

/// Gives the paragraph `next`, whose style gives it `own`, what stands
/// above and before the line it shares with `first`, the first paragraph
/// that runs in to it: the greater space before, as Folio collapses them,
/// and the indents, where the markers of a list item are.
pub(super) fn before(
    next: &mut Paragraph,
    own: Option<&ParagraphFormat>,
    first: &ParagraphFormat,
    first_own: &ParagraphFormat,
) {
    let above = |f: &ParagraphFormat, own| value(f, own, |f| f.space_before).unwrap_or(0);
    let space = above(first, Some(first_own)).max(above(&next.format, own));
    if above(&next.format, own) != space {
        next.format.space_before = Some(space);
    }
    if first.indent_start.is_some() {
        next.format.indent_start = first.indent_start;
        next.format.hanging = first.hanging;
    }
}

/// Hides the mark of the paragraph `head` made among `blocks`, and gives it
/// the paragraph formatting of `next`, whose style gives it `next_own`, as
/// far as it differs: the two are one paragraph on the page. The export
/// report lists what it changes.
pub(super) fn join(
    cx: &mut Cx<'_>,
    blocks: &mut [(Option<usize>, Vec<Block>)],
    head: &Head,
    next: &ParagraphFormat,
    next_own: Option<&ParagraphFormat>,
) {
    let Some(Block::Paragraph(paragraph)) =
        blocks.get_mut(head.draft).and_then(|(_, b)| b.first_mut())
    else {
        return;
    };
    paragraph.run_in = true;
    let mut changed = ParagraphFormat::default();
    macro_rules! same {
        ($field:ident, $default:expr) => {
            let want = value(next, next_own, |f| f.$field).unwrap_or($default);
            if value(&paragraph.format, Some(&head.own), |f| f.$field).unwrap_or($default) != want {
                paragraph.format.$field = Some(want);
                changed.$field = Some(want);
            }
        };
    }
    same!(space_before, 0);
    same!(space_after, 0);
    same!(keep_next, false);
    same!(keep_lines, false);
    same!(align, Align::Start);
    if let Some(line) = value(next, next_own, |f| f.line_exact) {
        paragraph.format.line_exact = Some(line);
    }
    let at = paragraph.content.iter().find_map(|inline| match inline {
        Inline::Run(run) => Some(run.provenance),
        _ => None,
    });
    let Some(at) = at else {
        return;
    };
    let element = head.element.clone();
    for property in changed.properties() {
        cx.direct.push(folio_ooxml::docx::Direct {
            property: property.to_owned(),
            element: element.clone(),
            reason: DirectReason::NoStyleEquivalent,
            at,
        });
    }
}
