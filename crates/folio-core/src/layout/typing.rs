//! The editor's typing fast path (SPEC §12.4, §7.2): a text edit inside one
//! paragraph set again on its page from the build's last layout, without
//! evaluation, styling or resolution, while the full incremental compile
//! follows.
//!
//! [`splice`] makes the edited paragraph from the one the last build set:
//! its text with a range replaced by the text of the source nodes that now
//! stand there, every range after it moved, and shaped again through the
//! text cache. [`retype`] breaks it into lines at the width its old lines
//! were broken at, with a deadline after which it is broken greedily
//! ([`super::TYPING_BUDGET`]), and sets them in place of its old lines on
//! the page that shows them:
//!
//! - The old lines are set again from the last build's paragraph, and the
//!   page must show exactly those runs and objects, in order and at one
//!   offset from where they are set, inside the box of the paragraph's
//!   element. Anything else (a paragraph broken across pages, in a layout
//!   container or a table cell, wrapped around a float, snapped to a grid
//!   line by line, or a page laid out from another pass) fails that check,
//!   and the edit takes the full path.
//! - Where the paragraph gains or loses lines, what follows it inside its
//!   box and each box around it moves by as much, and the boxes grow or
//!   shrink, up to the page's body. In the body, the blocks of the flow
//!   below move with it, while what the body places apart from the flow
//!   (floats at the foot, the footnotes' separator and notes, and notes
//!   nested below their anchor's box) keeps its place; where the flow
//!   would then reach into those or past the body's foot, the edit takes
//!   the full path, which breaks the page again. The pages below the edit
//!   re-flow only when the full compile's pages are taken, after a pause
//!   in typing (SPEC §12.4). A box whose shapes start above the
//!   paragraph's foot, such as a background, cannot be stretched, so such
//!   an edit takes the full path too.
//!
//! The result is provisional: once idle, the pages are the full compile's,
//! which are the export's.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Fragment, FragmentItem, Point};
use folio_syntax::Span;
use folio_text::{ItemKind, Paragraph, SegmentKind};

use super::cache::Cache;
use super::flow::{InlineObject, ParagraphInfo, SegmentPaint, fill, object_metrics, paints};
use super::linebreak::Deadline;
use super::paragraph::{LineSlot, ParagraphLayout};
use super::set::set_line;
use super::{FaceMetrics, Maths, Pages, input_with, paragraph_style};
use crate::fonts::Fonts;
use crate::style::Properties;
use crate::text::{Text, TextParagraph, TextSource};

/// A paragraph as the last layout shows it: what [`retype`] sets again.
#[derive(Debug, Copy, Clone)]
pub struct Shown<'a> {
    /// The paragraph.
    pub paragraph: &'a TextParagraph,
    /// Its lines.
    pub layout: &'a ParagraphLayout,
    /// The slot of its lines ([`super::Lines::slots`]).
    pub slot: LineSlot,
    /// The page that shows it.
    pub page: &'a Fragment,
    /// How far down the page its body's flow of text reaches
    /// ([`flow_end`]), as the page shows it now, or `None` where the
    /// paragraph may not gain or lose lines.
    pub flow_end: Option<Abs>,
}

/// How far down `page` its body's flow of text reaches: its lowest body
/// baseline above the footnotes' separator, from the page's top. What the
/// body holds below it, and from the separator down, is placed apart from
/// the flow (floats at the foot, notes) and stays where it is when a
/// paragraph above it gains or loses a line. `None` on a page with a margin
/// column, whose notes stand beside the lines they are anchored at: there
/// a paragraph may not gain or lose lines on the fast path.
pub fn flow_end(page: &super::Page) -> Option<Abs> {
    if page.master.margin_column.is_some() {
        return None;
    }
    let separator = page
        .fragment
        .items
        .iter()
        .find_map(|(at, item)| match item {
            // The body, at the master's body's place, which the backdrop of
            // the master may share, an artifact (SPEC §7.1).
            FragmentItem::Group(body)
                if !body.artifact
                    && near(at.x, page.master.body.origin.x)
                    && near(at.y, page.master.body.origin.y) =>
            {
                Some((*at, body))
            }
            _ => None,
        })
        .and_then(|(at, body)| {
            body.items
                .iter()
                .find(|(_, item)| super::footnote::is_separator(item, body.size.width))
                .map(|(p, _)| at.y + p.y)
        });
    page.baselines
        .iter()
        .copied()
        .filter(|b| separator.is_none_or(|s| b.to_pt() < s.to_pt()))
        .reduce(|a, b| if b.to_pt() > a.to_pt() { b } else { a })
        .or(Some(Abs::zero()))
}

/// The page that shows each paragraph whole, by the paragraph's index in
/// the text: on one page, outside any layout container, with as many lines
/// as [`super::Lines`] broke it into. Other paragraphs are left to the full path.
pub fn placed(pages: &Pages, lines: &super::Lines) -> HashMap<usize, usize> {
    let mut seen: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut split = HashSet::new();
    for (p, page) in pages.pages.iter().enumerate() {
        for line in &page.lines {
            let entry = seen.entry(line.paragraph).or_insert((p, 0));
            if entry.0 != p {
                split.insert(line.paragraph);
            }
            entry.1 += 1;
        }
        split.extend(page.contained.iter().copied());
        split.extend(page.rebroken.iter().copied());
        // Lines snapped to a baseline grid one by one are not where the
        // paragraph's breaks put them.
        if page.master.grid.is_some() {
            split.extend(page.lines.iter().map(|line| line.paragraph));
        }
    }
    seen.into_iter()
        .filter(|(i, (_, count))| {
            !split.contains(i)
                && lines
                    .paragraphs
                    .get(*i)
                    .is_some_and(|layout| layout.lines.len() == *count)
        })
        .map(|(i, (page, _))| (i, page))
        .collect()
}

/// Which paragraphs of a build's text the fast path may set again, by
/// index: those of the document's flow whose text nothing else reads, in
/// no block whose height its style sets (`min-height`, `rule-lines`) or
/// whose width its text sets (`width: fit-content`, D-1632-1). A
/// heading's text is read by outlines and running marks, and so is the
/// first paragraph of a block that sets a running mark (SPEC §7.8); where
/// the document holds an outline or a list (`listed`), an element's part
/// (a caption) and the first paragraph of any element but the paragraph's
/// own may be an entry's title (SPEC §4.5). Paragraphs in no
/// block of the flow, such as footnotes' and measured content's, are left
/// to the full path.
pub fn editable(text: &Text, props: &Properties, listed: bool) -> Vec<bool> {
    fn walk(
        block: &crate::text::TextBlock,
        props: &Properties,
        listed: bool,
        read: bool,
        out: &mut Vec<bool>,
    ) {
        let builtin =
            |name: &str| block.element.namespace.is_none() && block.element.name.as_str() == name;
        let heading = builtin("heading");
        let marks = block.part.is_none()
            && match block
                .style
                .value(props, super::builtin(props, "running-mark"))
            {
                Some(folio_component::Value::Bool(sets)) => *sets,
                _ => heading || builtin("section") && crate::model::section_sets_mark(block),
            };
        let titled = listed && !builtin("doc") && !builtin("paragraph");
        // A block whose height its style sets, not only its content: a
        // line more or less does not move what follows it.
        let value = |name: &str| block.style.value(props, super::builtin(props, name));
        let sized = match value("min-height") {
            None => false,
            Some(folio_component::Value::Length(l)) => l.to_pt() != 0.0,
            Some(_) => true,
        } || !matches!(
            value("rule-lines"),
            None | Some(folio_component::Value::None)
        ) || matches!(value("display"),
            Some(folio_component::Value::Keyword(k)) if k.as_str() == "overlay")
        // A line more or less moves aligned content, above it too, and a
        // whole slide's (SPEC §7.2).
        || super::master::AlignContent::of(&block.style, props).unwrap_or_default()
            != super::master::AlignContent::Start;
        // A block as wide as its widest line is as wide as its text makes
        // it (D-1632-1): a word more or less moves its edges.
        let fitted = matches!(value("width"),
            Some(folio_component::Value::Keyword(k)) if k.as_str() == "fit-content");
        // An element's part (a caption) is an entry's title in a list; the
        // parts a render template makes (its box, grid and cells) hold the
        // element's own content.
        let read = read || heading || sized || fitted || listed && block.part.is_some();
        let mut first = marks || titled;
        for child in &block.children {
            match child {
                crate::text::TextFlow::Paragraph(i) => {
                    if let Some(slot) = out.get_mut(*i) {
                        *slot = !read && !first;
                    }
                    first = false;
                }
                crate::text::TextFlow::Block(b) => {
                    walk(b, props, listed, read, out);
                    if first && super::flow::first_paragraph(b).is_some() {
                        // The first paragraph was in the child, which
                        // reads it as its own first; mark it read.
                        if let Some(i) = super::flow::first_paragraph(b)
                            && let Some(slot) = out.get_mut(i)
                        {
                            *slot = false;
                        }
                        first = false;
                    }
                }
            }
        }
    }
    let mut out = vec![false; text.paragraphs.len()];
    walk(&text.root, props, listed, false, &mut out);
    // A paragraph that a run-in heading starts holds the heading's text
    // (SPEC §7.2), which outlines and running marks read.
    for (slot, paragraph) in out.iter_mut().zip(&text.paragraphs) {
        *slot &= paragraph.run_ins.is_empty();
    }
    out
}

/// A paragraph set again on its page by [`retype`].
#[derive(Debug, Clone)]
pub struct Retyped {
    /// The page with the paragraph's new lines in place of its old ones.
    pub fragment: Fragment,
    /// The paragraph's new lines, in the slot its old lines were in.
    pub layout: Arc<ParagraphLayout>,
    /// How far down the page the body's flow of text reaches now
    /// ([`Shown::flow_end`]).
    pub flow_end: Option<Abs>,
}

/// The paragraph `paragraph` with the bytes `range` of its text replaced by
/// `pieces`: the text of the source nodes that stand there now, each with
/// its node, in order. `None` where the fast path does not apply: the range
/// is not text of one segment, the paragraph would lose all its text there,
/// or the segment's font has no glyph for a character of the new text,
/// which the full path sets in a fallback font.
///
/// The sources of `range` are replaced by those of the pieces, in the
/// innermost element instance of the first of them; every range of the
/// paragraph after `range` moves by as much as the text grew. The text is
/// shaped through `cache`, where the full compile finds it again.
pub fn splice(
    paragraph: &TextParagraph,
    range: Range<usize>,
    pieces: &[(EcoString, Span)],
    cache: &folio_text::Cache,
) -> Option<TextParagraph> {
    let old = &paragraph.shaped.paragraph;
    let text = &old.text;
    if range.is_empty() || range.end > text.len() || pieces.is_empty() {
        return None;
    }
    // The range lies in one segment of text.
    let segment = old
        .segments
        .iter()
        .position(|s| s.range.start <= range.start && range.end <= s.range.end)?;
    if !matches!(
        old.segments[segment].kind,
        SegmentKind::Text { font: Some(_), .. }
    ) {
        return None;
    }
    let inserted: String = pieces.iter().map(|(t, _)| t.as_str()).collect();
    if inserted.is_empty() || inserted.contains(['\u{2028}', folio_text::OBJECT]) {
        return None;
    }
    let grown = inserted.len() as isize - range.len() as isize;
    let moved = |at: usize| at.checked_add_signed(grown).expect("within the text");
    let mut new_text = EcoString::new();
    new_text.push_str(&text[..range.start]);
    new_text.push_str(&inserted);
    new_text.push_str(&text[range.end..]);

    let segments = old
        .segments
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut s = s.clone();
            s.range = if i == segment {
                s.range.start..moved(s.range.end)
            } else if s.range.start >= range.end {
                moved(s.range.start)..moved(s.range.end)
            } else {
                s.range
            };
            s
        })
        .collect();
    let edited = Paragraph {
        text: new_text,
        segments,
    };

    // A space beside a horizontal space is part of it, and the full
    // compile drops it (SPEC §4.2, D-1345-2).
    let beside_gap = edited
        .segments
        .iter()
        .zip(&paragraph.segments)
        .filter(|(_, style)| style.gap.is_some())
        .any(|(s, _)| {
            edited.text[..s.range.start].ends_with(' ')
                || edited.text[s.range.end..].starts_with(' ')
        });
    if beside_gap {
        return None;
    }

    // Spaces on both sides of an anchor that draws nothing, or of a
    // `#pause`, are one, as the full compile makes them (SPEC §7.2,
    // D-1833-1): typing or deleting one beside it is not for the fast path.
    let removed = &text[range.clone()];
    let starts = removed.starts_with(' ') != inserted.starts_with(' ');
    let ends = removed.ends_with(' ') != inserted.ends_with(' ');
    let anchors = old.segments.iter().filter(|s| s.is_hidden());
    if anchors
        .map(|s| s.range.clone())
        .chain(paragraph.pauses.iter().map(|&at| at..at))
        .any(|s| starts && s.end == range.start || ends && s.start == range.end)
    {
        return None;
    }

    // The sources: those before the range, the pieces, those after it.
    // The range is the text of whole sources, which run on without a gap.
    let first = paragraph
        .sources
        .partition_point(|s| s.range.start < range.start);
    let after = paragraph
        .sources
        .partition_point(|s| s.range.start < range.end);
    let replaced = paragraph.sources.get(first..after)?;
    let location = replaced.first()?.location;
    let whole = replaced.first()?.range.start == range.start
        && replaced.last()?.range.end == range.end
        && replaced
            .windows(2)
            .all(|w| w[0].range.end == w[1].range.start)
        && replaced.iter().all(|s| s.location == location);
    // Hanging markers are not typed into: an edit among them takes the
    // full path (SPEC §4.5).
    if !whole || paragraph.hang.is_some_and(|h| range.start < h.end) {
        return None;
    }
    let mut sources: EcoVec<TextSource> = paragraph.sources[..first].iter().cloned().collect();
    let mut at = range.start;
    for (piece, span) in pieces {
        sources.push(TextSource {
            range: at..at + piece.len(),
            span: *span,
            within: 0..piece.len(),
            location,
        });
        at += piece.len();
    }
    for source in &paragraph.sources[after..] {
        let mut source = source.clone();
        source.range = moved(source.range.start)..moved(source.range.end);
        sources.push(source);
    }

    let shaped = cache.shape(&edited);
    // Every character of the new text has a glyph in the segment's font.
    let new = range.start..range.start + inserted.len();
    for item in &shaped.items {
        if item.range.end <= new.start || item.range.start >= new.end {
            continue;
        }
        match &item.kind {
            ItemKind::Glyphs { glyphs, .. } => {
                if glyphs
                    .iter()
                    .any(|g| g.id == 0 && new.contains(&(g.cluster as usize)))
                {
                    return None;
                }
            }
            _ => return None,
        }
    }

    let mut objects = paragraph.objects.clone();
    for object in objects.make_mut() {
        if object.at >= range.end {
            object.at = moved(object.at);
        }
    }
    let mut notes = paragraph.notes.clone();
    for note in notes.make_mut() {
        if note.range.start >= range.end {
            note.range = moved(note.range.start)..moved(note.range.end);
        } else if note.range.end > range.start {
            return None;
        }
    }
    // A box keeps its ends where the edit leaves them, and takes in what is
    // typed inside it; an edit that one of its ends falls inside of is not
    // typing.
    let mut boxes = paragraph.boxes.clone();
    for b in boxes.make_mut() {
        let edge = |at: usize| {
            if at >= range.end {
                Some(moved(at))
            } else if at > range.start {
                None
            } else {
                Some(at)
            }
        };
        b.range = edge(b.range.start)?..edge(b.range.end)?;
    }
    let hung_from = paragraph
        .hung_from
        .map(|t| if t >= range.end { moved(t) } else { t })
        .filter(|&t| crate::text::hangs(&shaped, t));
    Some(TextParagraph {
        shaped,
        style: paragraph.style.clone(),
        span: paragraph.span,
        location: paragraph.location,
        segments: paragraph.segments.clone(),
        sources,
        objects,
        notes,
        trailer: paragraph
            .trailer
            .map(|t| if t >= range.end { moved(t) } else { t }),
        pauses: paragraph
            .pauses
            .iter()
            .map(|&at| if at >= range.end { moved(at) } else { at })
            .collect(),
        hung_from,
        boxes,
        run_ins: EcoVec::new(),
        // The markers come before any text typed: an edit leaves them.
        hang: paragraph.hang,
    })
}

/// A paragraph that the last layout shows, edited into `edited` (by
/// [`splice`]), broken into lines and set on its page in place of its old
/// lines; `None` where the fast path does not apply (see the module's
/// documentation). `maths`, `props` and `fonts` are the build's. Total fit
/// runs until `deadline`, past which the paragraph is broken greedily
/// ([`ParagraphLayout::optimal`] is then `false`).
pub fn retype(
    shown: Shown<'_>,
    maths: &Maths,
    props: &Properties,
    fonts: &Fonts,
    cache: &Cache,
    edited: &TextParagraph,
    deadline: Option<Deadline<'_>>,
) -> Option<Retyped> {
    let Shown {
        paragraph: old,
        layout: old_layout,
        slot,
        page,
        flow_end,
    } = shown;
    if old_layout.lines.is_empty() || edited.objects.len() != old.objects.len() {
        return None;
    }
    let mut metrics = FaceMetrics::new(fonts);
    let objects = inline_objects(old, maths);
    // The old lines as they were set, total fit's or, after a keystroke
    // past the budget, greedy ones: what the page shows is checked against
    // them below, so nothing is broken again here.
    let old_check = Arc::new(old_layout.clone());
    let old_info = info(
        old,
        &objects,
        props,
        &mut metrics,
        cache,
        slot,
        Lines::Given(old_check.clone()),
    );
    let edited_objects: EcoVec<InlineObject> = objects
        .iter()
        .zip(&edited.objects)
        .map(|(o, e)| InlineObject {
            at: e.at,
            ..o.clone()
        })
        .collect();
    let new_info = info(
        edited,
        &edited_objects,
        props,
        &mut metrics,
        cache,
        slot,
        Lines::Broken(deadline),
    );
    let layout = new_info.layout.clone();
    if layout.lines.is_empty() {
        return None;
    }

    let set = |info: &ParagraphInfo, layout: &ParagraphLayout| {
        let mut items = Vec::new();
        for (l, line) in layout.lines.iter().enumerate() {
            set_line(info, l, line.baseline, &mut items);
        }
        items
    };
    let old_items = set(&old_info, &old_check);
    let new_items = set(&new_info, &layout);

    let old_last = old_check.lines.last()?;
    let new_last = layout.lines.last()?;
    let old_foot = old_last.baseline + old_last.descent;
    let delta = (new_last.baseline + new_last.descent) - old_foot;
    let lines = Relined {
        location: old.location,
        old: &old_items,
        new: &new_items,
        old_first: old_check.lines[0].baseline,
        new_first: layout.lines[0].baseline,
        old_last: old_last.baseline,
        new_last: new_last.baseline,
        old_foot,
        delta,
    };
    if flow_end.is_none() && !near(delta, Abs::zero()) {
        return None;
    }
    let end = flow_end.unwrap_or(Abs::zero());
    let fragment = reset(page, &lines, 0, end)?;
    Some(Retyped {
        fragment,
        layout,
        flow_end: flow_end.map(|end| end + delta),
    })
}

/// The inline objects of a paragraph as the page builder sizes them in the
/// body (`Builder::paragraph_info`), or none where none has a size.
fn inline_objects(paragraph: &TextParagraph, maths: &Maths) -> EcoVec<InlineObject> {
    if !paragraph.objects.iter().any(super::math::sized) {
        return EcoVec::new();
    }
    paragraph
        .objects
        .iter()
        .map(|o| {
            let math = maths.object(o);
            InlineObject {
                at: o.at,
                location: o.location,
                metrics: math.as_ref().map(|(m, _)| *m),
                content: math.map(|(_, items)| items.clone()),
                image: o.image.clone(),
                placeholder: maths.placeholder(o),
                drawing: o.drawing.is_some(),
                decorative: o.drawing.as_ref().is_some_and(|d| d.decorative),
            }
        })
        .collect()
}

/// Where [`info`] takes a paragraph's lines from.
enum Lines<'a> {
    /// The lines it was set in.
    Given(Arc<ParagraphLayout>),
    /// Broken now through the cache, by total fit until the deadline.
    Broken(Option<Deadline<'a>>),
}

/// A paragraph as the page builder sets it in `slot`, with its lines.
fn info(
    paragraph: &TextParagraph,
    objects: &EcoVec<InlineObject>,
    props: &Properties,
    metrics: &mut FaceMetrics<'_>,
    cache: &Cache,
    slot: LineSlot,
    lines: Lines<'_>,
) -> ParagraphInfo {
    let mut input = input_with(paragraph, props, metrics);
    input.objects = object_metrics(objects);
    let style = paragraph_style(paragraph, props);
    let layout = match lines {
        Lines::Given(layout) => layout,
        Lines::Broken(deadline) => cache.layout(
            &input,
            &[LineSlot {
                offset: Abs::zero(),
                width: slot.width,
            }],
            deadline,
        ),
    };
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
    ParagraphInfo {
        shaped: paragraph.shaped.clone(),
        layout,
        slot,
        style,
        metrics: input.segments.clone(),
        leading: style.leading,
        indent: style.indent,
        widows: 0,
        orphans: 0,
        segments,
        sources: paragraph.sources.clone(),
        span: paragraph.span,
        objects: objects.clone(),
        hooked: false,
        notes: EcoVec::new(),
        trailer: paragraph.trailer,
        line_slots: EcoVec::new(),
        boxes: super::inline::boxes(paragraph, props),
        // No paragraph over the lines of a space is set again ([`editable`]).
        on_grid: None,
        run_ins: EcoVec::new(),
    }
}

/// A paragraph's old and new lines as set from the top of the paragraph,
/// and what [`reset`] needs to put the new in place of the old.
struct Relined<'a> {
    /// The paragraph's element instance, whose box shows its lines.
    location: folio_component::Location,
    /// What the old lines set.
    old: &'a [(Point, FragmentItem)],
    /// What the new lines set.
    new: &'a [(Point, FragmentItem)],
    /// The old first baseline, from the paragraph's top.
    old_first: Abs,
    /// The new one.
    new_first: Abs,
    /// The old last baseline.
    old_last: Abs,
    /// The new one.
    new_last: Abs,
    /// The foot of the old last line.
    old_foot: Abs,
    /// How much lower the new last line's foot is.
    delta: Abs,
}

/// How far two positions may differ and still be one.
const EPSILON: f64 = 1e-6;

fn near(a: Abs, b: Abs) -> bool {
    (a - b).to_pt().abs() <= EPSILON
}

/// `fragment` (at `depth` below the page) with the paragraph's new lines
/// in place of its old ones, in the box of its element or in one inside
/// it; `None` where no box shows the old lines exactly or the new ones
/// cannot be fitted in (see the module's documentation). The page itself
/// keeps its size and furniture.
fn reset(
    fragment: &Fragment,
    lines: &Relined<'_>,
    depth: usize,
    flow_end: Abs,
) -> Option<Fragment> {
    if fragment.location() == lines.location
        && let Some(found) = relined(fragment, lines)
    {
        return found;
    }
    for (i, (pos, item)) in fragment.items.iter().enumerate() {
        let FragmentItem::Group(child) = item else {
            continue;
        };
        let Some(new_child) = reset(child, lines, depth + 1, flow_end - pos.y) else {
            continue;
        };
        let mut out = fragment.clone();
        let grown = new_child.size.height - child.size.height;
        if depth > 0 && near(out.first_baseline, pos.y + child.first_baseline) {
            out.first_baseline = pos.y + new_child.first_baseline;
        }
        if depth == 0 || near(grown, Abs::zero()) {
            if depth > 0 && near(out.last_baseline, pos.y + child.last_baseline) {
                out.last_baseline = pos.y + new_child.last_baseline;
            }
            out.items.make_mut()[i].1 = FragmentItem::Group(new_child);
            return Some(out);
        }
        let foot = pos.y + child.size.height;
        if depth == 1 {
            let first = out.first_baseline;
            let mut body = rebody(fragment, i, new_child, foot, grown, flow_end)?;
            body.first_baseline = first;
            return Some(body);
        }
        // What follows the child inside this box moves with its foot; a
        // shape that starts above it may reach across it.
        let mut items = EcoVec::with_capacity(fragment.items.len());
        for (j, (p, it)) in fragment.items.iter().enumerate() {
            if j == i {
                items.push((*p, FragmentItem::Group(new_child.clone())));
                continue;
            }
            let below = p.y.to_pt() >= foot.to_pt() - EPSILON
                && p.y.to_pt() <= fragment.size.height.to_pt() + EPSILON;
            if !below && matches!(it, FragmentItem::Shape { .. }) {
                return None;
            }
            if below {
                items.push((Point::new(p.x, p.y + grown), moved(it, grown)));
            } else {
                items.push((*p, it.clone()));
            }
        }
        out.last_baseline =
            last_baseline(fragment, pos.y, child, &new_child, foot, grown, Abs::inf());
        out.items = items;
        out.size.height += grown;
        return Some(out);
    }
    None
}

/// The page's body with its item `i` replaced by `new_child`, which is
/// `grown` taller than the old one, whose foot was at `foot`: the blocks of
/// the flow below it move with its foot, and what the body places apart
/// from the flow (floats at the foot, the footnotes' separator and notes)
/// stays. `None` where the flow would then reach into what stays or past
/// the body's foot, which only the full path can break again.
fn rebody(
    body: &Fragment,
    i: usize,
    new_child: Fragment,
    foot: Abs,
    grown: Abs,
    flow_end: Abs,
) -> Option<Fragment> {
    let at = |p: Abs| p.to_pt();
    // The separator, or the body's foot.
    let separator = body
        .items
        .iter()
        .find(|(_, item)| super::footnote::is_separator(item, body.size.width))
        .map_or(at(body.size.height), |(p, _)| at(p.y));
    let flows = |p: &Point| {
        at(p.y) >= at(foot) - EPSILON && at(p.y) <= at(flow_end) + EPSILON && at(p.y) < separator
    };
    let mut items = EcoVec::with_capacity(body.items.len());
    // The lowest foot of what moves, and the highest top of what stays
    // below the old foot.
    let mut reach = at(body.items[i].0.y + new_child.size.height);
    let mut limit = at(body.size.height);
    for (j, (p, it)) in body.items.iter().enumerate() {
        if j == i {
            items.push((*p, FragmentItem::Group(new_child.clone())));
            continue;
        }
        if flows(p) {
            let FragmentItem::Group(block) = it else {
                return None;
            };
            reach = reach.max(at(p.y + grown + block.size.height));
            items.push((Point::new(p.x, p.y + grown), moved(it, grown)));
        } else {
            if at(p.y) >= at(foot) - EPSILON {
                // A block below the flow's last line of text may be one of
                // the flow (a table, a display) that should move up with
                // it, or a float at the foot that should not.
                if at(grown) < 0.0 && at(p.y) < separator {
                    return None;
                }
                limit = limit.min(at(p.y));
            } else {
                match it {
                    // A shape that starts above the foot may reach across it.
                    FragmentItem::Shape { .. } => return None,
                    // As may a float beside the flow, which the lines below
                    // it were broken around.
                    FragmentItem::Group(block)
                        if at(p.y + block.size.height) > at(foot) + EPSILON =>
                    {
                        return None;
                    }
                    _ => {}
                }
            }
            items.push((*p, it.clone()));
        }
    }
    if reach > limit + EPSILON {
        return None;
    }
    let mut out = body.clone();
    let top = body.items[i].0.y;
    let FragmentItem::Group(child) = &body.items[i].1 else {
        return None;
    };
    out.last_baseline = last_baseline(body, top, child, &new_child, foot, grown, flow_end);
    out.items = items;
    Some(out)
}

/// The last baseline of `fragment` once its child at `top`, `child`, is
/// `new_child`, `grown` taller, and what follows the child's old foot
/// `foot` down to `end` moved with it.
fn last_baseline(
    fragment: &Fragment,
    top: Abs,
    child: &Fragment,
    new_child: &Fragment,
    foot: Abs,
    grown: Abs,
    end: Abs,
) -> Abs {
    let last = fragment.last_baseline;
    if near(last, top + child.last_baseline) {
        top + new_child.last_baseline
    } else if last.to_pt() >= foot.to_pt() - EPSILON && last.to_pt() <= end.to_pt() + EPSILON {
        last + grown
    } else {
        last
    }
}

/// `item` moved down by `by`: a box's content placed outside it (notes,
/// which nest in their anchor's box below its foot) keeps its place on the
/// page.
fn moved(item: &FragmentItem, by: Abs) -> FragmentItem {
    let FragmentItem::Group(group) = item else {
        return item.clone();
    };
    if !group
        .items
        .iter()
        .any(|(_, it)| matches!(it, FragmentItem::Group(_)))
    {
        return item.clone();
    }
    FragmentItem::Group(kept(group, by))
}

/// `group` with each box inside it that lies outside it moved up by `by`.
fn kept(group: &Fragment, by: Abs) -> Fragment {
    let mut out = group.clone();
    let height = group.size.height.to_pt();
    for (p, it) in out.items.make_mut().iter_mut() {
        let FragmentItem::Group(inner) = it else {
            continue;
        };
        if p.y.to_pt() > height + EPSILON || p.y.to_pt() < -EPSILON {
            p.y -= by;
        } else {
            *inner = kept(inner, by);
        }
    }
    out
}

/// The box `fragment` with the paragraph's new lines in place of its old
/// ones, if it shows the old ones: `None` where it does not, `Some(None)`
/// where it does but the new lines cannot be fitted in.
fn relined(fragment: &Fragment, lines: &Relined<'_>) -> Option<Option<Fragment>> {
    let (first_old, first_item) = lines.old.first()?;
    // Where the box shows the old lines: at one offset from where they are
    // set, each of them, in order.
    let start = fragment
        .items
        .iter()
        .position(|(_, item)| item == first_item)?;
    let offset = Point::new(
        fragment.items[start].0.x - first_old.x,
        fragment.items[start].0.y - first_old.y,
    );
    let mut ours = Vec::with_capacity(lines.old.len());
    let mut next = 0;
    for (j, (pos, item)) in fragment.items.iter().enumerate().skip(start) {
        let Some((want_pos, want)) = lines.old.get(next) else {
            break;
        };
        if item == want && near(pos.x, want_pos.x + offset.x) && near(pos.y, want_pos.y + offset.y)
        {
            ours.push(j);
            next += 1;
        }
    }
    if next != lines.old.len() {
        return None;
    }
    let foot = offset.y + lines.old_foot;
    let delta = lines.delta;
    let moves = !near(delta, Abs::zero());
    let mut items = EcoVec::with_capacity(fragment.items.len() + lines.new.len());
    let mut taken = ours.iter().peekable();
    for (j, (pos, item)) in fragment.items.iter().enumerate() {
        if taken.peek() == Some(&&j) {
            if j == ours[0] {
                for (p, it) in lines.new {
                    items.push((Point::new(p.x + offset.x, p.y + offset.y), it.clone()));
                }
            }
            taken.next();
            continue;
        }
        let below = pos.y.to_pt() >= foot.to_pt() - EPSILON
            && pos.y.to_pt() <= fragment.size.height.to_pt() + EPSILON;
        if moves && !below && matches!(item, FragmentItem::Shape { .. }) {
            return Some(None);
        }
        if moves && below {
            items.push((Point::new(pos.x, pos.y + delta), moved(item, delta)));
        } else {
            items.push((*pos, item.clone()));
        }
    }
    let mut out = fragment.clone();
    out.items = items;
    if near(out.first_baseline, offset.y + lines.old_first) {
        out.first_baseline = offset.y + lines.new_first;
    }
    if near(out.last_baseline, offset.y + lines.old_last) {
        out.last_baseline = offset.y + lines.new_last;
    } else if moves && out.last_baseline.to_pt() >= foot.to_pt() - EPSILON {
        out.last_baseline += delta;
    }
    out.size.height += delta;
    Some(Some(out))
}
