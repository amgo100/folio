//! The body of an easy-to-edit document from its drafts: each paragraph in
//! its style, what it holds written as in any document, and its tables and
//! text boxes put together.

use std::collections::HashSet;
use std::ops::Range;

use folio_component::{Abs, Fragment, Location};
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, PosAlign, Position, Relative, Wrap, WrapText,
};
use folio_ooxml::docx::tables::Row;
use folio_ooxml::docx::{
    Block, Inline, Mark, Paragraph, ParagraphFormat, ParagraphStyle, TableStyle,
};
use folio_ooxml::provenance::ProvenanceId;

use super::super::body::{
    Boxes, Draft, Item, Within, in_effect, is_mark, merge_paragraph, push_text,
};
use super::super::drawing::{FloatKind, Side};
use super::super::tables::{Look, table_styles};
use super::super::{Cx, notes};
use super::table::Kept;
use super::{Container, Kind, lines_in, state};
use crate::office_shapes::emu;

/// The body, the pictures' boxes, the paragraph and character styles and
/// the table styles.
pub(in crate::docx) fn finish(
    cx: &mut Cx<'_>,
) -> (
    Vec<Block>,
    Vec<Fragment>,
    Vec<ParagraphStyle>,
    Vec<TableStyle>,
) {
    let mut drafts = std::mem::take(&mut cx.drafts);
    let floats = std::mem::take(&mut cx.render.floats);
    let uses = std::mem::take(&mut state(cx).uses);
    let mut containers = std::mem::take(&mut state(cx).containers);
    let plain = cx.styles.make_plain(uses, &mut drafts, &mut cx.defaults);
    // A total whose field would find another paragraph's number keeps its
    // number as text.
    let ids: Vec<String> = (drafts.iter())
        .map(|draft| plain.paragraph(&draft.style).id)
        .collect();
    for (total, question, number) in std::mem::take(&mut state(cx).totals) {
        let id = &ids[question];
        let style = plain.made.styles.iter().find(|s| s.id == *id);
        let named = style.is_some_and(|s| number.contains(&format!("\"{}\"", s.name)));
        if named && ids[question + 1..total].iter().all(|i| i != id) {
            continue;
        }
        let items = &mut drafts[total].items;
        let begin = items.iter().position(|item| {
            matches!(item, Item::Inline(Inline::Mark(Mark::FieldBegin { instruction, .. }))
                if *instruction == number)
        });
        // Its number is one run.
        if let Some(begin) = begin {
            items.remove(begin + 2);
            items.remove(begin);
        }
    }
    let boxes = Boxes::of(cx, &drafts, HashSet::new(), false);
    let marks: Vec<Option<usize>> = (drafts.iter())
        .map(|draft| match draft.items.as_slice() {
            [Item::Table(k)] => Some(*k),
            _ => None,
        })
        .collect();
    // What stands in a text box.
    let mut boxed: Vec<Range<usize>> = cx.notes.boxed(|_| false);
    boxed.extend(marks.iter().enumerate().filter_map(|(at, mark)| {
        let k = (*mark)?;
        let table = matches!(containers[k].kind, Kind::Table(_));
        (!table).then(|| super::content_of(cx, at, k))
    }));
    let footnoted = cx.notes.footnoted();
    let within = |index: usize| {
        let holds = |ranges: &[Range<usize>]| ranges.iter().any(|r| r.contains(&index));
        match (holds(&boxed), holds(&footnoted)) {
            (true, _) => Within::TextBox,
            (_, true) => Within::Footnote,
            _ => Within::Text,
        }
    };
    let whole = std::mem::take(&mut state(cx).whole);
    // The drafts of a note and of a float beside the text come after the
    // paragraph above them, which is what is kept, but for those in a table.
    let mut aside: Vec<Range<usize>> = (cx.notes.boxed(|_| false).into_iter())
        .chain(cx.notes.footnoted())
        .collect();
    let mut tables: Vec<Range<usize>> = Vec::new();
    for (at, mark) in marks.iter().enumerate() {
        let Some(k) = *mark else { continue };
        let end = super::content_of(cx, at, k).end.max(at + 1);
        match containers[k].kind {
            Kind::Wrapped { .. } => aside.push(at..end),
            _ => tables.push(at..end),
        }
    }
    let kept: HashSet<usize> = (std::mem::take(&mut state(cx).kept).into_iter())
        .map(|mut end| {
            while let Some(aside) = aside.iter().find(|a| a.start < end && end <= a.end)
                && !(tables.iter()).any(|t| t.end == end && t.start < aside.start)
            {
                end = aside.start;
            }
            end
        })
        .collect();
    for (at, mark) in marks.iter().enumerate() {
        if let Some(k) = *mark
            && kept.contains(&super::content_of(cx, at, k).end.max(at + 1))
            && let Container {
                kind: Kind::Table(grid),
                of,
                ..
            } = &mut containers[k]
        {
            grid.kept = match super::is_short(cx, *of) {
                true => Kept::All,
                false => Kept::End,
            };
        }
    }
    let mut made = Vec::with_capacity(drafts.len());
    for (index, draft) in drafts.into_iter().enumerate() {
        let wrapped =
            marks[index].is_some_and(|k| !matches!(containers[k].kind, Kind::Boxed { .. }));
        let blocks = match wrapped {
            // Its place in the body; nothing of its own.
            true => Vec::new(),
            false => {
                let whole = whole.get(&index).copied();
                paragraphs(cx, &plain, &boxes, draft, within(index), whole)
            }
        };
        made.push((marks[index], blocks));
    }
    let mut framing = std::mem::take(&mut state(cx).note_frames);
    let looks: Vec<(&str, &Look)> = (containers.iter())
        .filter_map(|container| match &container.kind {
            Kind::Table(grid) => Some((grid.name.as_str(), &grid.look)),
            _ => None,
        })
        .chain((framing.iter()).map(|(_, grid, _)| (grid.name.as_str(), &grid.look)))
        .collect();
    let (table_styles, mut ids) = match looks.is_empty() {
        true => Default::default(),
        false => table_styles(cx, &looks, &plain.made.styles),
    };
    ids.reverse();
    let container_ids: Vec<String> = (containers.iter())
        .map(|container| match container.kind {
            Kind::Table(_) => ids.pop().unwrap_or_default(),
            _ => String::new(),
        })
        .collect();
    for (_, _, id) in &mut framing {
        *id = ids.pop().unwrap_or_default();
    }
    state(cx).note_frames = framing;
    notes::take(cx, &mut made, &floats);
    let mut assembly = Assembly {
        block_of: vec![0; made.len()],
        made: made.into_iter().map(|(_, blocks)| blocks).collect(),
        contents: (marks.iter().enumerate())
            .map(|(at, mark)| mark.map(|k| (k, super::content_of(cx, at, k))))
            .collect(),
        containers: containers.into_iter().map(Some).collect(),
        ids: container_ids,
        styles: &plain.made.styles,
        body: floats.body.unwrap_or(marks.len()),
        sections: cx.sections.starts().collect(),
        kept,
        mirrored: notes::mirrored(cx),
        locations: cx
            .provenance
            .iter()
            .map(|(_, location)| *location)
            .collect(),
    };
    let all = 0..assembly.made.len();
    let mut body = assembly.blocks(all, None);
    cx.sections.block_of = assembly.block_of;
    // The marks of floats, which stand in the text here.
    folio_ooxml::docx::paragraphs_mut(&mut body, &mut |paragraph, _| {
        (paragraph.content).retain(|i| !matches!(i, Inline::Anchored(a) if is_mark(a)));
    });
    (
        body,
        std::mem::take(&mut cx.render.exporter.exported),
        plain.made.styles,
        table_styles,
    )
}

/// The paragraphs of a draft: one, but for a space, whose lines are kept on
/// one page or not (`whole`).
fn paragraphs(
    cx: &mut Cx<'_>,
    plain: &super::super::styles::plain::Plain,
    boxes: &Boxes<'_>,
    draft: Draft,
    within: Within,
    whole: Option<bool>,
) -> Vec<Block> {
    let taken = plain.paragraph(&draft.style);
    let mut format = draft.format;
    merge_paragraph(&mut format, &taken.direct);
    let direct = taken.direct;
    format.contextual = format.contextual.or(direct.contextual);
    format.hyphenate = format.hyphenate.or(direct.hyphenate);
    format.outline_level = format.outline_level.or(direct.outline_level);
    format.hanging = format.hanging.or(direct.hanging);
    format.end_tab = format.end_tab.or(direct.end_tab);
    format.end_tab_dots |= direct.end_tab_dots;
    format.header_stops = format.header_stops.or(direct.header_stops);
    format.border_bottom = format.border_bottom.or(direct.border_bottom);
    format.line_exact = format.line_exact.or(direct.line_exact);
    let styled = draft.items.iter().find_map(|item| match item {
        Item::Styled { element, run, .. } => Some((element.clone(), run.provenance)),
        _ => None,
    });
    if let Some((element, at)) = styled {
        cx.direct
            .extend(taken.reasons.into_iter().map(|(property, reason)| {
                folio_ooxml::docx::Direct {
                    property: property.to_owned(),
                    element: element.clone(),
                    reason,
                    at,
                }
            }));
    }
    let mut paragraph = Paragraph {
        format,
        ..Paragraph::new(taken.id)
    };
    let mut count = 1;
    for item in draft.items {
        match item {
            Item::Inline(inline) => paragraph.content.push(inline),
            Item::Table(_) | Item::Line(_) => {}
            item @ Item::Styled { .. } => {
                push_text(
                    cx,
                    &plain.made,
                    Some(&taken.run),
                    item,
                    &mut paragraph.content,
                );
            }
            item @ (Item::Laid { .. }
            | Item::Slide { .. }
            | Item::Native(_)
            | Item::Missing(..)
            | Item::Dynamic(..)) => {
                paragraph.content.extend(boxes.inline(cx, item, within));
            }
            Item::Space { location, part } => {
                let height = boxes.space(location, part.as_ref());
                count = match height > Abs::zero() {
                    true => lines_in(cx, height),
                    // The page it starts is still started.
                    false => usize::from(paragraph.format.page_break_before == Some(true)),
                };
            }
        }
    }
    format_fields(&mut paragraph.content);
    let mut rest = paragraph.clone();
    rest.content.clear();
    rest.format.page_break_before = None;
    (0..count)
        .map(|n| {
            let mut line = match n {
                0 => paragraph.clone(),
                _ => rest.clone(),
            };
            if whole.is_some() {
                keep(
                    &mut line,
                    super::keeps_line(whole, n, count),
                    &plain.made.styles,
                );
            }
            Block::Paragraph(line)
        })
        .collect()
}

/// The drafts' blocks being put together.
struct Assembly<'s> {
    made: Vec<Vec<Block>>,
    /// The container each draft marks and the drafts it holds.
    contents: Vec<Option<(usize, Range<usize>)>>,
    containers: Vec<Option<Container>>,
    /// The table style of each container that is a table.
    ids: Vec<String>,
    /// The body's block each draft is in or before.
    block_of: Vec<usize>,
    styles: &'s [ParagraphStyle],
    /// The first draft after the body's: page furniture.
    body: usize,
    /// The drafts that sections start at.
    sections: HashSet<usize>,
    /// The drafts right after what is kept with what follows it.
    kept: HashSet<usize>,
    mirrored: bool,
    /// The instance each provenance id names.
    locations: Vec<Location>,
}

impl Assembly<'_> {
    /// The blocks of the drafts `range`, which are in the body's block
    /// `top` unless they are the body's own.
    fn blocks(&mut self, range: Range<usize>, top: Option<usize>) -> Vec<Block> {
        let mut out: Vec<Block> = Vec::new();
        // What waits for the next paragraph: a text box beside the text.
        let mut waiting: Vec<Inline> = Vec::new();
        let mut at = range.start;
        while at < range.end {
            // A float that ends the body stays in it.
            if top.is_none() && at == self.body && !waiting.is_empty() {
                out.push(host(&mut waiting));
            }
            let here = top.unwrap_or(out.len());
            self.block_of[at] = here;
            let marked = (self.contents[at].take())
                .and_then(|(k, content)| Some((k, content, self.containers[k].take()?)));
            let Some((k, content, container)) = marked else {
                let mut blocks = std::mem::take(&mut self.made[at]);
                if top.is_none()
                    && self.kept.contains(&(at + 1))
                    && let Some(Block::Paragraph(last)) = blocks.last_mut()
                {
                    keep(last, true, self.styles);
                }
                self.part(&mut out, &blocks);
                self.block_of[at] = top.unwrap_or(out.len());
                let first = out.len();
                out.extend(blocks);
                if let Some(Block::Paragraph(paragraph)) = out.get_mut(first) {
                    paragraph.content.splice(0..0, waiting.drain(..));
                }
                at += 1;
                continue;
            };
            let next = content.end.max(at + 1);
            for slot in &mut self.block_of[at..next] {
                *slot = here;
            }
            match container.kind {
                Kind::Table(grid) => {
                    if !waiting.is_empty() {
                        out.push(host(&mut waiting));
                    }
                    let id = std::mem::take(&mut self.ids[k]);
                    let kept = match top {
                        None => grid.kept,
                        Some(_) => Kept::Nothing,
                    };
                    // Tables alike with nothing between them are one, such as
                    // the points of a mark scheme.
                    let apart = at == self.body || self.sections.contains(&at);
                    let joins = !apart
                        && matches!(out.last(), Some(Block::Table(above)) if grid.continues(above, &id));
                    if !joins && matches!(out.last(), Some(Block::Table(_))) {
                        out.push(Block::Paragraph(self.below(&out)));
                    }
                    let here = top.unwrap_or(out.len() - usize::from(joins));
                    let mut table = grid.table(id, |cell| self.blocks(cell, Some(here)));
                    for slot in &mut self.block_of[at..next] {
                        *slot = here;
                    }
                    let rows = table.rows.len();
                    let from = match kept {
                        Kept::Nothing => rows,
                        Kept::End => rows.saturating_sub(1),
                        Kept::All => 0,
                    };
                    for row in &mut table.rows[from..] {
                        if kept == Kept::All || row.cant_split {
                            keep_row(row, self.styles);
                        }
                    }
                    match out.last_mut() {
                        Some(Block::Table(above)) if joins => above.rows.append(&mut table.rows),
                        _ => out.push(Block::Table(table)),
                    }
                }
                Kind::Boxed { look, width } => {
                    let blocks = self.blocks(content, Some(here));
                    let mut host = std::mem::take(&mut self.made[at]);
                    self.part(&mut out, &host);
                    let here = top.unwrap_or(out.len());
                    for slot in &mut self.block_of[at..next] {
                        *slot = here;
                    }
                    if let Some(Block::Paragraph(paragraph)) = host.first_mut() {
                        if top.is_none() && self.kept.contains(&next) {
                            keep(paragraph, true, self.styles);
                        }
                        paragraph.content.append(&mut waiting);
                        paragraph.content.push(Inline::Anchored(Box::new(Anchored {
                            look: Some(Box::new(look)),
                            ..drawing(
                                blocks,
                                (width, Abs::pt(24.0)),
                                container.name,
                                container.provenance,
                            )
                        })));
                    }
                    out.extend(host);
                }
                Kind::Wrapped {
                    kind,
                    width,
                    height,
                } => {
                    let blocks = self.blocks(content, Some(here));
                    let (horizontal, wrap, gap) = beside(&kind, self.mirrored);
                    let float = Inline::Anchored(Box::new(Anchored {
                        horizontal,
                        wrap,
                        vertical: Position::Offset(Relative::Paragraph, 0),
                        distance: Distance {
                            top: 0,
                            bottom: emu(gap),
                            left: emu(gap),
                            right: emu(gap),
                        },
                        ..drawing(
                            blocks,
                            (width, height),
                            container.name,
                            container.provenance,
                        )
                    }));
                    // Where it is written, or else before what follows it.
                    let text = written_in(&mut out, &self.locations, container.provenance);
                    match text {
                        Some((text, at)) => {
                            text.content.remove(at);
                            if let Some(float) = join(&mut text.content, float) {
                                text.content.insert(at, float);
                            }
                        }
                        None => {
                            let float = join(&mut waiting, float);
                            waiting.extend(float);
                        }
                    }
                }
            }
            at = next;
        }
        if !waiting.is_empty() {
            out.push(host(&mut waiting));
        }
        out
    }

    /// The empty line below the table that `out` ends with, kept with what
    /// follows it where the table is.
    fn below(&self, out: &[Block]) -> Paragraph {
        let kept = matches!(out.last(), Some(Block::Table(table))
            if table.rows.last().is_some_and(|row| is_kept(row, self.styles)));
        let mut spacer = spacer();
        spacer.format.keep_next = kept.then_some(true);
        spacer
    }

    /// Sets a table apart from what follows it: Word gives a table no space
    /// of its own, so an empty paragraph does where the text below has
    /// none above it.
    fn part(&self, out: &mut Vec<Block>, next: &[Block]) {
        if !matches!(out.last(), Some(Block::Table(_))) {
            return;
        }
        let Some(Block::Paragraph(next)) = next.first() else {
            return;
        };
        let above = in_effect(next, self.styles, |f| f.space_before).unwrap_or(0);
        if above < 60 && in_effect(next, self.styles, |f| f.page_break_before) != Some(true) {
            out.push(Block::Paragraph(self.below(out)));
        }
    }
}

/// Keeps a paragraph with the next or not, by its style where that says so.
fn keep(paragraph: &mut Paragraph, kept: bool, styles: &[ParagraphStyle]) {
    paragraph.format.keep_next = None;
    if in_effect(paragraph, styles, |f| f.keep_next).unwrap_or(false) != kept {
        paragraph.format.keep_next = Some(kept);
    }
}

/// Keeps a table's row with the next, or with what follows the table.
fn keep_row(row: &mut Row, styles: &[ParagraphStyle]) {
    for block in row.cells.iter_mut().flat_map(|cell| &mut cell.content) {
        match block {
            Block::Paragraph(paragraph) => keep(paragraph, true, styles),
            Block::Table(table) => table.rows.iter_mut().for_each(|row| keep_row(row, styles)),
        }
    }
}

/// Whether a table's row is kept with what follows it.
fn is_kept(row: &Row, styles: &[ParagraphStyle]) -> bool {
    (row.cells.iter().flat_map(|cell| &cell.content)).any(|block| match block {
        Block::Paragraph(p) => in_effect(p, styles, |f| f.keep_next) == Some(true),
        Block::Table(table) => table.rows.last().is_some_and(|row| is_kept(row, styles)),
    })
}

/// An empty line of the document's text, without space around it.
pub(in crate::docx) fn spacer() -> Paragraph {
    Paragraph {
        format: ParagraphFormat {
            space_after: Some(0),
            ..ParagraphFormat::default()
        },
        ..Paragraph::new("Normal")
    }
}

/// Gives each field the formatting of its result, which Word gives the text
/// it puts there when it updates the field.
fn format_fields(content: &mut [Inline]) {
    for at in 1..content.len() {
        let (before, rest) = content.split_at_mut(at);
        let Some((Inline::Run(run), after)) = rest.split_first_mut() else {
            continue;
        };
        if let Some(Inline::Mark(Mark::FieldBegin { format, .. })) = before.last_mut() {
            format.clone_from(&run.format);
            if let Some(Inline::Mark(Mark::FieldEnd { format })) = after.first_mut() {
                format.clone_from(&run.format);
            }
        }
    }
}

/// The paragraph the float `provenance` is written in, and where its mark
/// stands there.
fn written_in<'b>(
    blocks: &'b mut [Block],
    locations: &[Location],
    provenance: ProvenanceId,
) -> Option<(&'b mut Paragraph, usize)> {
    let of = |provenance: ProvenanceId| locations.get(provenance.0 as usize);
    blocks.iter_mut().rev().find_map(|block| {
        let Block::Paragraph(paragraph) = block else {
            return None;
        };
        let at = (paragraph.content.iter())
            .position(|i| matches!(i, Inline::Anchored(a) if is_mark(a) && of(a.provenance) == of(provenance)))?;
        Some((paragraph, at))
    })
}

/// Puts a float in the text box of another on its side of the same
/// paragraph, below it, so that neither stands over the other. Returns it
/// where there is none.
fn join(content: &mut [Inline], float: Inline) -> Option<Inline> {
    let Inline::Anchored(mut below) = float else {
        return Some(float);
    };
    let above = content.iter_mut().find_map(|inline| match inline {
        Inline::Anchored(above) if !is_mark(above) && above.horizontal == below.horizontal => {
            Some(above)
        }
        _ => None,
    });
    let Some(above) = above else {
        return Some(Inline::Anchored(below));
    };
    if let (Floated::TextBox(above), Floated::TextBox(below)) =
        (&mut above.content, &mut below.content)
    {
        above.append(below);
    }
    above.width = above.width.max(below.width);
    above.height += below.height;
    None
}

/// A paragraph of the text boxes that no other anchors.
fn host(waiting: &mut Vec<Inline>) -> Block {
    let mut paragraph = spacer();
    paragraph.content.append(waiting);
    Block::Paragraph(paragraph)
}

/// A text box in the line, `size` wide and at first high.
fn drawing(
    mut blocks: Vec<Block>,
    size: (Abs, Abs),
    name: String,
    provenance: ProvenanceId,
) -> Anchored {
    if !matches!(blocks.last(), Some(Block::Paragraph(_))) {
        // Word's text boxes end with a paragraph.
        blocks.push(Block::Paragraph(spacer()));
    }
    Anchored {
        content: Floated::TextBox(blocks),
        width: emu(size.0).max(1),
        height: emu(size.1).max(1),
        horizontal: Position::Offset(Relative::Margin, 0),
        vertical: Position::Offset(Relative::Line, 0),
        wrap: Wrap::Inline,
        distance: Distance::default(),
        name,
        alt: String::new(),
        overlap: false,
        look: None,
        provenance,
    }
}

/// Where a float beside the text stands, the text around it and the gap.
fn beside(kind: &FloatKind, mirrored: bool) -> (Position, Wrap, Abs) {
    let (align, text, gap) = match kind {
        FloatKind::Wrap {
            side, both, gap, ..
        } => {
            let (align, text) = match side {
                Side::Inner if !mirrored => (PosAlign::Left, WrapText::Right),
                Side::Outer if !mirrored => (PosAlign::Right, WrapText::Left),
                Side::Left => (PosAlign::Left, WrapText::Right),
                Side::Right => (PosAlign::Right, WrapText::Left),
                Side::Inner => (PosAlign::Inside, WrapText::Largest),
                Side::Outer => (PosAlign::Outside, WrapText::Largest),
            };
            let text = if *both { WrapText::Both } else { text };
            (align, text, *gap)
        }
        _ => (PosAlign::Right, WrapText::Left, Abs::pt(10.0)),
    };
    (
        Position::Align(Relative::Margin, align),
        Wrap::Square(text),
        gap,
    )
}
