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
//!   shrink, up to the page's body: the page below the edit re-flows only
//!   when the full compile's pages are taken, after a pause in typing
//!   (SPEC §12.4). A box whose shapes start above the paragraph's foot,
//!   such as a background, cannot be stretched, so such an edit takes the
//!   full path too.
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
use super::{FaceMetrics, Lines, Maths, Pages, input_with, paragraph_style};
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
    /// The slot of its lines ([`Lines::slots`]).
    pub slot: LineSlot,
    /// The page that shows it.
    pub page: &'a Fragment,
}

/// The page that shows each paragraph whole, by the paragraph's index in
/// the text: on one page, outside any layout container, with as many lines
/// as [`Lines`] broke it into. Other paragraphs are left to the full path.
pub fn placed(pages: &Pages, lines: &Lines) -> HashMap<usize, usize> {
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
/// index: those of the document's flow whose text nothing else reads. A
/// heading's text and an element's part (a caption) are read by outlines,
/// lists and running marks, and so is the first paragraph of a block that
/// sets a running mark (SPEC §7.8); where the document holds an outline or
/// a list (`listed`), the first paragraph of any element but the
/// paragraph's own may be an entry's title (SPEC §4.5). Paragraphs in no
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
        let read = read || heading || block.part.is_some();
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
    out
}

/// A paragraph set again on its page by [`retype`].
#[derive(Debug, Clone)]
pub struct Retyped {
    /// The page with the paragraph's new lines in place of its old ones.
    pub fragment: Fragment,
    /// The paragraph's new lines, in the slot its old lines were in.
    pub layout: Arc<ParagraphLayout>,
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
    if !whole {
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
    } = shown;
    if old_layout.lines.is_empty() || edited.objects.len() != old.objects.len() {
        return None;
    }
    let mut metrics = FaceMetrics::new(fonts);
    let objects = inline_objects(old, maths);
    let (old_info, old_check) = info(old, &objects, props, &mut metrics, cache, slot, None);
    // The lines the page builder set are the lines this sets.
    if old_check.lines != old_layout.lines {
        return None;
    }
    let edited_objects: EcoVec<InlineObject> = objects
        .iter()
        .zip(&edited.objects)
        .map(|(o, e)| InlineObject {
            at: e.at,
            ..o.clone()
        })
        .collect();
    let (new_info, layout) = info(
        edited,
        &edited_objects,
        props,
        &mut metrics,
        cache,
        slot,
        deadline,
    );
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
    let fragment = reset(page, &lines, 0)?;
    Some(Retyped { fragment, layout })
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
                drawing: o.drawing.is_some(),
                decorative: o.drawing.as_ref().is_some_and(|d| d.decorative),
            }
        })
        .collect()
}

/// A paragraph as the page builder sets it in `slot`, with its lines
/// broken through `cache` until `deadline`.
fn info(
    paragraph: &TextParagraph,
    objects: &EcoVec<InlineObject>,
    props: &Properties,
    metrics: &mut FaceMetrics<'_>,
    cache: &Cache,
    slot: LineSlot,
    deadline: Option<Deadline<'_>>,
) -> (ParagraphInfo, Arc<ParagraphLayout>) {
    let mut input = input_with(paragraph, props, metrics);
    input.objects = object_metrics(objects);
    let style = paragraph_style(&paragraph.style, props);
    let layout = cache.layout(
        &input,
        &[LineSlot {
            offset: Abs::zero(),
            width: slot.width,
        }],
        deadline,
    );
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
            hyphens: EcoVec::new(),
        })
        .collect();
    let segments = paints(cache, &paragraph.shaped, &layout, &base);
    let info = ParagraphInfo {
        shaped: paragraph.shaped.clone(),
        layout: layout.clone(),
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
    };
    (info, layout)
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
fn reset(fragment: &Fragment, lines: &Relined<'_>, depth: usize) -> Option<Fragment> {
    if fragment.location() == lines.location
        && let Some(found) = relined(fragment, lines)
    {
        return found;
    }
    for (i, (pos, item)) in fragment.items.iter().enumerate() {
        let FragmentItem::Group(child) = item else {
            continue;
        };
        let Some(new_child) = reset(child, lines, depth + 1) else {
            continue;
        };
        let mut out = fragment.clone();
        let grown = new_child.size.height - child.size.height;
        if depth == 0 || near(grown, Abs::zero()) {
            out.items.make_mut()[i].1 = FragmentItem::Group(new_child);
            return Some(out);
        }
        // What follows the child inside this box moves with its foot; a
        // shape that starts above it may reach across it.
        let foot = pos.y + child.size.height;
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
            let at = if below {
                Point::new(p.x, p.y + grown)
            } else {
                *p
            };
            items.push((at, it.clone()));
        }
        if out.last_baseline.to_pt() >= foot.to_pt() - EPSILON {
            out.last_baseline += grown;
        }
        out.items = items;
        out.size.height += grown;
        return Some(out);
    }
    None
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
        let at = if moves && below {
            Point::new(pos.x, pos.y + delta)
        } else {
            *pos
        };
        items.push((at, item.clone()));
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
