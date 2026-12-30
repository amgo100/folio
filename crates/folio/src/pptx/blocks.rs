//! The paragraphs of blocks, and the room they keep.

use std::rc::Rc;

use ecow::EcoString;
use folio_component::{Abs, ExportBlock, Location, Mapping, Value};
use folio_core::text::{CollectedParagraph, SpaceKind, TableRole, TextBlock, TextFlow};
use folio_ooxml::deck::{
    BULLET, Bullet, DeckRun, MarkerLook, Paragraph, Table, TableCell, TextBody, TextStyle,
};
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::boxed::{BoxedText, Mark, RowCell, block_id};
use super::cx::{Cx, DynamicHost};
use super::looks::{Backdrop, Look};
use super::place::{Free, FreeKind};
use super::runs::{export_runs, tab_after_marker};
use super::seat::anchor;
use super::steps::Shown;
use super::styles::{ThemeFonts, run_style};
use super::table::is_row;
use super::{grid, ruled};
use crate::dynamic::Dynamic;
use crate::office_shapes::emu;

/// How the blocks being written are set.
#[derive(Clone, Copy)]
pub(super) struct Setting<'t> {
    /// The style their text is formatted as it differs from.
    pub base: &'t TextStyle,
    pub fonts: &'t ThemeFonts,
    /// The depth of the lists around them.
    pub depth: u8,
    /// Whether their list items take PowerPoint's bullets and numbers.
    pub lists: bool,
}

impl<'a> Cx<'a> {
    /// The paragraphs of a block, at a list depth, into a text body;
    /// tables and images into `free`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn block(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        depth: u8,
        body: &mut TextBody,
        free: &mut Vec<Free>,
        lists: bool,
    ) {
        if let Some(marks) = &mut self.grouping.marks_in {
            marks.push((body.paragraphs.len(), Mark::Start(block_id(block))));
        }
        self.block_content(block, base, fonts, depth, body, free, lists);
        if let Some(marks) = &mut self.grouping.marks_in {
            marks.push((body.paragraphs.len(), Mark::End(block_id(block))));
        }
    }

    /// [`Self::block`], but for its marks in a header.
    #[allow(clippy::too_many_arguments)]
    fn block_content(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        depth: u8,
        body: &mut TextBody,
        free: &mut Vec<Free>,
        lists: bool,
    ) {
        // What the step being written shows of the block (SPEC §10.1):
        // nothing, or its space without its content.
        let hides = block.part.is_none()
            && match self.shown(block.location) {
                Shown::Absent => {
                    self.gathered.away.push(block.location);
                    return;
                }
                Shown::Hidden => true,
                Shown::Visible(_) => false,
            };
        if hides {
            self.walk.hiding += 1;
        }
        // A column set of the slide's body, or a block that spans one
        // (SPEC §13.2): PowerPoint sets a text body in columns, all of it
        // or none.
        let columns = self.walk.columns;
        if self.gathered.owners.is_some() && !self.grouping.on {
            // One column where layout sets it as one (D-1344-3).
            let own = crate::docx::columns_of(self.props, &block.style)
                .filter(|_| !self.doc.one_column.set(block));
            if let Some(own) = own {
                if columns.is_none() {
                    self.walk.columns = Some(own);
                    self.gathered.set_span.get_or_insert(block.span);
                    self.gathered.in_order |= crate::docx::fills_in_order(self.props, &block.style);
                }
            } else if columns.is_some()
                // A float takes no `column-span` (D-1127-1 = C).
                && !block.float
                && crate::docx::spans_columns(self.props, &block.style)
                // In a set of one column there are none to span.
                && !(self.walk.enclosing_blocks.iter().rev())
                    .find(|b| crate::docx::columns_of(self.props, &b.style).is_some())
                    .is_some_and(|b| self.doc.one_column.set(b))
            {
                self.walk.columns = None;
            }
        }
        self.walk.enclosing.push(block.location);
        self.walk.enclosing_blocks.push(block);
        self.walk.enclosing_names.push(block.element.to_string());
        self.plain_enters(block);
        let set = Setting {
            base,
            fonts,
            depth,
            lists,
        };
        self.block_inner(block, set, body, free);
        self.plain_leaves(block, body, free);
        self.walk.enclosing_names.pop();
        self.walk.enclosing_blocks.pop();
        self.walk.enclosing.pop();
        self.walk.columns = columns;
        if hides {
            self.walk.hiding -= 1;
        }
    }

    /// Writes a block as what it is on a slide: nothing, a table, shapes, a
    /// picture, or text with what stands behind it.
    pub(super) fn block_inner(
        &mut self,
        block: &'a TextBlock,
        set: Setting<'_>,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        let Setting {
            base,
            fonts,
            depth,
            lists,
        } = set;
        // A part's own grid: a slide sets the text of an element's parts
        // together, and no shape stands behind one alone.
        if block.part.is_some()
            && block.backdrop.is_some()
            && self.walk.hiding == 0
            && !self.is_plain()
        {
            self.backdrop_left_out(block);
        }
        // The template part that is the slide's title.
        if self
            .title
            .part
            .is_some_and(|title| std::ptr::eq(title, block))
        {
            return;
        }
        if self.plain.is_some() && self.plain_block(block, base, fonts, (depth, lists), body, free)
        {
            return;
        }
        if self.grouping.on && is_row(block) {
            match self.grouping.row_cells.is_some() {
                true => self.row_by_cells(block, set, body, free),
                false => self.row_as_line(block, set, body, free),
            }
            return;
        }
        if block.part.is_none() && self.slide.skip.contains(&block.location) {
            if self.slide.pictures.contains(&block.location) {
                self.parts_of(block, set, body, free);
            }
            return;
        }
        // In the margin (SPEC §7.6), where nothing holds it: beside the
        // text, whatever it is written as.
        let in_margin = block.part.is_none()
            && block.margin
            && self.gathered.owners.is_some()
            && !self.walk.in_cell
            // An easy-to-edit slide has it as text at its foot.
            && self.plain.is_none();
        if in_margin {
            self.matched.beside.insert(block.location);
        }
        if let Some(TableRole::Grid { header_rows, .. }) = &block.table {
            self.grid(block, *header_rows, in_margin, fonts, free);
            return;
        }
        // A run-in element is text of the paragraph it starts (SPEC §7.2),
        // whatever its component's own output is.
        if block.run_in.is_some() {
            return;
        }
        if self.as_component_writes(block, set, in_margin, body, free)
            || self.as_fallback(block, set, in_margin, body, free)
        {
            return;
        }
        if in_margin {
            self.margin_block(block, fonts, free);
            return;
        }
        if self.as_dynamic(block, set, body, free) || self.as_group(block, fonts, free) {
            return;
        }
        // What it holds shows over its colour.
        let under = self.slide.under;
        self.behind_text(block, free);
        self.rules_left_out(block);
        // One aligned in the body's box leaves the levels of the lists
        // around it (D-1646-1).
        // So does one whose box holds a text of its own (#2061).
        let apart = self.grouping.inner_drawn.contains(&block_id(block));
        let depth = match apart || folio_core::layout::in_body(block, self.props) {
            true => 0,
            false => depth,
        };
        let item = lists && is_item(block);
        if item {
            self.starts_item(block, depth);
        }
        let set = Setting { depth, ..set };
        let child_depth = if item { depth + 1 } else { depth };
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => self.paragraph(block, *index, set, body, free),
                TextFlow::Block(child) => {
                    self.block(child, base, fonts, child_depth, body, free, lists);
                }
            }
        }
        self.slide.under = under;
        if item {
            // An item without a paragraph leaves no marker waiting.
            self.walk.pending = None;
        }
        self.display_formula(block, fonts, body, free);
    }

    /// Writes a row beside boxes: each cell's text by itself, set in its
    /// cell.
    fn row_by_cells(
        &mut self,
        block: &'a TextBlock,
        set: Setting<'_>,
        body: &TextBody,
        free: &mut Vec<Free>,
    ) {
        let Setting {
            base,
            fonts,
            depth,
            lists,
        } = set;
        let paragraphs = body.paragraphs.len();
        for child in &block.children {
            let TextFlow::Block(cell) = child else {
                continue;
            };
            let mut body = TextBody::default();
            let outer = self.grouping.marks_in.replace(Vec::new());
            let before = self.grouping.owners.as_ref().map_or(0, Vec::len);
            self.block(cell, base, fonts, depth, &mut body, free, lists);
            let marks = std::mem::replace(&mut self.grouping.marks_in, outer).unwrap_or_default();
            let owners = self.grouping.owners.as_mut().map(|g| g.split_off(before));
            if let Some(cells) = &mut self.grouping.row_cells {
                cells.push(RowCell {
                    block: block_id(cell),
                    path: Vec::new(),
                    text: BoxedText {
                        body,
                        marks,
                        owners: owners.unwrap_or_default(),
                        ..BoxedText::default()
                    },
                    before: paragraphs,
                });
            }
        }
    }

    /// Writes a template's row in grouped shapes: its cells' text on one
    /// line, a space between them.
    fn row_as_line(
        &mut self,
        block: &'a TextBlock,
        set: Setting<'_>,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        let Setting {
            base,
            fonts,
            depth,
            lists,
        } = set;
        let mut line: Option<Paragraph> = None;
        let before = self.grouping.owners.as_ref().map_or(0, Vec::len);
        for child in &block.children {
            let TextFlow::Block(cell) = child else {
                continue;
            };
            let mut cell_body = TextBody::default();
            self.block(cell, base, fonts, depth, &mut cell_body, free, lists);
            for paragraph in cell_body.paragraphs {
                match &mut line {
                    None => line = Some(paragraph),
                    Some(line) => {
                        if let Some(last) = line.runs.last().cloned() {
                            // A space between cells, hidden where both
                            // sides are, that names no node.
                            let next = paragraph.runs.first();
                            let hidden = last.style.hidden && next.is_none_or(|r| r.style.hidden);
                            let provenance = self.id(Span::detached(), Location::DETACHED);
                            line.runs.push(DeckRun {
                                text: " ".into(),
                                style: TextStyle {
                                    hidden,
                                    baseline: None,
                                    spacing: None,
                                    ..last.style
                                },
                                provenance,
                            });
                        }
                        line.hidden &= paragraph.hidden;
                        line.runs.extend(paragraph.runs);
                    }
                }
            }
        }
        // The line stands where layout sets the first cell's text.
        let mut owner = block.location;
        if let Some(grouped) = &mut self.grouping.owners {
            owner = grouped.get(before).copied().unwrap_or(owner);
            grouped.truncate(before);
        }
        if let Some(line) = line {
            self.push(body, line, owner);
        }
    }

    /// Writes the parts of a picture that has a place of its own, such as its
    /// caption.
    fn parts_of(
        &mut self,
        block: &'a TextBlock,
        set: Setting<'_>,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        let Setting {
            base,
            fonts,
            depth,
            lists,
        } = set;
        for child in &block.children {
            if let TextFlow::Block(part) = child
                && part.part.is_some()
            {
                self.block(part, base, fonts, depth, body, free, lists);
            }
        }
    }

    /// Writes a grid: as shapes, where a table cannot hold it (SPEC §11.3),
    /// else as a table.
    fn grid(
        &mut self,
        block: &'a TextBlock,
        header_rows: usize,
        in_margin: bool,
        fonts: &ThemeFonts,
        free: &mut Vec<Free>,
    ) {
        let placed = free.len();
        // Its cells are no text of the header it stands in.
        let header = (
            self.grouping.marks_in.take(),
            self.grouping.row_cells.take(),
        );
        if self.walk.hiding == 0
            && let Some(holds) = self.as_shapes(block)
        {
            self.grid_shapes(block, header_rows, holds, fonts, free);
            (self.grouping.marks_in, self.grouping.row_cells) = header;
            if in_margin {
                self.matched
                    .beside
                    .extend(free[placed..].iter().map(|f| f.location));
            }
            return;
        }
        if block.part.is_none() && block.backdrop.is_some() && self.walk.hiding == 0 {
            self.backdrop_left_out(block);
        }
        self.room_left_out(block);
        self.rules_left_out(block);
        // A hidden table keeps its place by being left off the slide.
        if self.walk.hiding > 0 {
            self.gathered.away.push(block.location);
        } else {
            let (table, cells) = self.table(block, header_rows, fonts);
            free.push(Free {
                location: block.location,
                kind: FreeKind::Table(table, cells),
            });
        }
        (self.grouping.marks_in, self.grouping.row_cells) = header;
    }

    /// Writes a component's own output for the instance, in place of its
    /// content (D-92-1), where it gives some.
    fn as_component_writes(
        &mut self,
        block: &'a TextBlock,
        set: Setting<'_>,
        in_margin: bool,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) -> bool {
        let Setting {
            base,
            fonts,
            depth,
            lists,
        } = set;
        let exports = self
            .doc
            .exports
            .filter(|_| block.part.is_none() && !in_margin);
        let Some(blocks) = exports.and_then(|e| e.get(&block.location)) else {
            return false;
        };
        self.room_left_out(block);
        self.export_blocks(blocks, block, base, fonts, depth, body, free, lists);
        // The trailer below what the element holds is no part of what
        // its component writes (SPEC §5.1, D-2054-1).
        if let Some(TextFlow::Block(last)) = block.children.last()
            && last.location == block.location
            && (last.part.as_ref())
                .is_some_and(|part| part.as_str() == folio_core::style::TRAILER_PART)
        {
            self.block(last, base, fonts, depth, body, free, lists);
        }
        true
    }

    /// Writes the fallback the target mappings chose for an element (SPEC
    /// §3.5): a picture of it as Folio lays it out, or a placeholder that
    /// names it. Not where that is its text or its template's export, which
    /// are its blocks.
    fn as_fallback(
        &mut self,
        block: &'a TextBlock,
        set: Setting<'_>,
        in_margin: bool,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) -> bool {
        match self.mapping(&block.location) {
            Some(Mapping::Picture) if block.part.is_none() => {
                if self.walk.hiding > 0 {
                    self.gathered.away.push(block.location);
                    return true;
                }
                if self.slide.step.as_ref().is_some_and(|step| step.moment) {
                    self.slide.changes |= self.step_changes_block(block);
                }
                let provenance = self.id(block.span, block.location);
                free.push(Free {
                    location: block.location,
                    kind: FreeKind::Laid {
                        alt: block.element.to_string(),
                        provenance,
                        math: None,
                    },
                });
                // What stands in the margin beside it is outside the
                // picture.
                if !in_margin {
                    self.beside_picture(block, set.base, set.fonts, body, free);
                }
                true
            }
            Some(Mapping::Placeholder) if block.part.is_none() && !in_margin => {
                self.named(block, body);
                true
            }
            _ => false,
        }
    }

    /// Writes a note or block in the margin: a shape where layout sets it
    /// (SPEC §7.6, #966), with a header where its template gives it one. In a
    /// table's cell, inside a grouped element or in the title it is text, as
    /// what holds it is.
    fn margin_block(&mut self, block: &'a TextBlock, fonts: &ThemeFonts, free: &mut Vec<Free>) {
        if self.walk.hiding > 0 {
            self.gathered.away.push(block.location);
            return;
        }
        let at = free.len();
        let header = self.grouped_header(block);
        let kind = self.group(block, header, fonts, free);
        free.insert(
            at,
            Free {
                location: block.location,
                kind,
            },
        );
        self.matched
            .beside
            .extend(free[at..].iter().map(|f| f.location));
    }

    /// Writes an element its package draws: shapes of its first state, which
    /// its other states play over (SPEC §10.5). Only on the slide, as a group
    /// is.
    fn as_dynamic(
        &mut self,
        block: &'a TextBlock,
        set: Setting<'_>,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) -> bool {
        if block.part.is_some()
            || self.gathered.owners.is_none()
            || self.grouping.on
            || !self.doc.shaped.contains(&block.location)
        {
            return false;
        }
        let Setting { base, fonts, .. } = set;
        if self.walk.hiding > 0 {
            self.gathered.away.push(block.location);
            return true;
        }
        self.slide.changes |= self.step_changes_block(block);
        let (props, collected) = (self.props, self.collected);
        let hidden = self.doc.hidden_at_start.clone();
        let mut host = DynamicHost { cx: self, fonts };
        let dynamic = Rc::new(Dynamic::of(props, collected, block, &hidden, &mut host));
        // As the slide's own steps have it: its moments keep it so.
        if !self.slide.step.as_ref().is_some_and(|step| step.moment) {
            self.log.dynamics.insert(block.location, dynamic.clone());
        }
        free.push(Free {
            location: block.location,
            kind: FreeKind::Dynamic(dynamic),
        });
        // What stands in the margin beside it is no part of it.
        self.beside_picture(block, base, fonts, body, free);
        true
    }

    /// Writes an element shown with a template of a header and a body as
    /// grouped shapes (SPEC §5.3). Only on the slide: in a table cell, which
    /// holds text only, and inside another group, it is its text.
    fn as_group(&mut self, block: &'a TextBlock, fonts: &ThemeFonts, free: &mut Vec<Free>) -> bool {
        if block.part.is_some() || self.is_plain() || self.gathered.owners.is_none() {
            return false;
        }
        let Some(header) = self.grouped_as(block) else {
            return false;
        };
        if self.walk.hiding > 0 {
            self.gathered.away.push(block.location);
        } else {
            // The group is drawn below what it holds that is placed
            // on its own (a picture, a table, another group).
            let at = free.len();
            let kind = self.group(block, header, fonts, free);
            free.insert(
                at,
                Free {
                    location: block.location,
                    kind,
                },
            );
        }
        true
    }

    /// Writes what stands behind the text of any other element, or notes what
    /// is left out of it: its backdrop and the box it draws itself, as shapes
    /// behind the placeholder or text box that holds its text (SPEC §11.3),
    /// and the ruled lines of its answer space (SPEC §6.3), its parts' with
    /// them.
    fn behind_text(&mut self, block: &'a TextBlock, free: &mut Vec<Free>) {
        let on_slide = block.part.is_none() && self.gathered.owners.is_some() && !self.is_plain();
        // And the ruled lines of its answer space (SPEC §6.3), its parts'
        // with them.
        let ruled = match block.part {
            None if !self.is_plain() => self.ruled(block),
            _ => Vec::new(),
        };
        let draws_lines = on_slide && !ruled.is_empty();
        let held = match on_slide {
            true => Vec::new(),
            false => ruled.clone(),
        };
        let own_box = on_slide
            && !matches!(block.table, Some(TableRole::Cell(_)))
            && !self.box_of(block).is_slide()
            && self.boxed_ever(block)
            || on_slide && (draws_lines || self.ruled_ever(block));
        if own_box || (on_slide && block.backdrop.is_some()) {
            // On a step that hides it too, so that its text stands in the
            // same place on every step.
            self.matched.behind += 1;
            self.matched.around.insert(block.location);
        }
        let backdrop = match &block.backdrop {
            _ if self.walk.hiding > 0 => None,
            Some(_) if on_slide => self.backdrop(block),
            _ if draws_lines || own_box && self.boxed(block).is_some() => {
                let nothing = folio_core::text::TextBackdrop {
                    items: Default::default(),
                    slice: true,
                };
                Some(self.backdrop_of(block, std::sync::Arc::new(nothing)))
            }
            _ => None,
        };
        if let Some(backdrop) = backdrop {
            self.put_behind(block, backdrop, ruled, free);
        } else if block.part.is_none()
            && self.gathered.owners.is_none()
            && self.walk.hiding == 0
            && block.backdrop.is_some()
            && !self.is_plain()
        {
            // In a table's cell, inside a grouped element or in the
            // title, where its text is the cell's, the group's or the
            // title placeholder's.
            self.backdrop_left_out(block);
        } else {
            self.box_left_out(block);
        }
        if !self.is_plain() {
            self.room_waits(block);
        }
        // A grouped element draws the lines of what it holds behind its
        // text.
        if block.part.is_none()
            && !on_slide
            && self.walk.hiding == 0
            && let Some(lines) = &mut self.grouping.lines
        {
            lines.extend(held.iter().cloned());
            self.draws_lines(&held);
        }
    }

    /// Puts shapes behind an element's text, its ruled lines with them.
    fn put_behind(
        &mut self,
        block: &TextBlock,
        mut backdrop: Backdrop,
        ruled: Vec<ruled::Ruled>,
        free: &mut Vec<Free>,
    ) {
        self.draws_lines(&ruled);
        if !ruled.is_empty() {
            let ids = self.matched.ruled_boxes.entry(block.location).or_default();
            ids.extend(ruled.iter().map(ruled::Ruled::id));
        }
        backdrop.ruled = ruled;
        if matches!(
            block.style.value(self.props, self.props.builtin("width")),
            Some(Value::Keyword(k)) if k.as_str() == "fit-content"
        ) {
            self.measuring.fitted.insert(block.location);
        }
        // What it holds shows over its colour.
        if let Some(fill) = backdrop.fill {
            self.slide.under = fill;
        }
        free.push(Free {
            location: block.location,
            kind: FreeKind::Backdrop(Box::new(backdrop)),
        });
    }

    /// Starts a list item: its first paragraph, wherever it is in the item,
    /// takes its marker as PowerPoint's bullet or number.
    fn starts_item(&mut self, block: &TextBlock, depth: u8) {
        let bullet = match block.element.name.as_str() {
            "enum-item" => self.number(block),
            "list-item" => self.bullet(block),
            _ => Bullet::None,
        };
        // The marker leaves the text where PowerPoint sets one itself.
        let marker = self
            .doc
            .resolution
            .marker(block.location)
            .filter(|m| m.part.is_none() && bullet != Bullet::None)
            .map(|m| m.text.clone());
        self.walk.pending = Some((bullet, depth, marker));
    }

    /// Writes a paragraph of a block's own.
    fn paragraph(
        &mut self,
        block: &'a TextBlock,
        index: usize,
        set: Setting<'_>,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        let Setting {
            base, fonts, depth, ..
        } = set;
        let paragraph = &self.collected.paragraphs[index];
        let (inside, outside) = self.own_box();
        // The first paragraph of a list item without a bullet, which has no
        // indent of its level where that isn't of the deck's own master.
        let bare = matches!(self.walk.pending, Some((Bullet::None, ..)))
            && paragraph.hang.is_none()
            && !outside
            && (!self.is_plain() || self.on_template);
        let marked = self.takes_marker(depth, outside, paragraph.hang.is_some());
        let (bullet, level, strip) = marked;
        self.matched
            .first_paragraphs
            .entry(block.location)
            .or_insert((index, block));
        if let Some(marker) = &strip {
            self.measuring
                .markers
                .insert(block.location, marker.as_str().into());
        }
        let before = free.len();
        let mut runs = self.runs(paragraph, base, fonts, strip.as_deref(), free);
        let first = runs.first().map(|run| run.style.over(base));
        let mut look = self.item_look(paragraph, strip.as_deref(), first.as_ref(), fonts);
        look.sign = sign_of(bullet, strip.as_deref());
        self.opens(block, paragraph, &free[before..]);
        let math = std::mem::take(&mut self.walk.inline_math);
        // The margin notes anchored in it, each a shape of its
        // own.
        self.margin_notes(paragraph, base, fonts, body, free);
        let hang = paragraph.hang.map(|h| {
            let blocks = self.walk.enclosing_blocks[inside..].iter().copied();
            let start = crate::docx::hanging_start(self.props, blocks);
            // Out of its box, which takes it in ([`Look::panel`]).
            let least = if outside { Abs::zero() } else { h.gutter };
            (emu(start.max(least)), emu(h.gutter))
        });
        let hang = hang.or_else(|| {
            let mut blocks = self.walk.enclosing_blocks[inside..].iter().rev();
            let item = blocks.find(|b| is_item(b)).filter(|_| bare)?;
            let blocks = self.walk.enclosing_blocks[inside..].iter().copied();
            (item.element.name.as_str() == "list-item")
                .then(|| (emu(crate::docx::hanging_start(self.props, blocks)), 0))
        });
        // PowerPoint's own list indents, in an easy-to-edit file.
        let hang = hang.filter(|_| self.plain.is_none() || bullet == Bullet::None);
        if hang.is_some() {
            let inset = self.list_inset(block.location);
            self.matched
                .list_insets
                .entry(block.location)
                .or_insert(inset);
        }
        // A marker that stays text hangs with the tab that
        // takes its text to where the lines after it start,
        // in place of the no-break space that ends it.
        if let Some(h) = paragraph.hang
            && bullet == Bullet::None
        {
            tab_after_marker(&mut runs, h.end);
        }
        // A paragraph whose text a step hides hides its marker.
        let hidden = self.walk.hiding > 0
            || ((!runs.is_empty() || !math.is_empty())
                && runs.iter().all(|r| r.style.hidden)
                && math.iter().all(|m| m.style.hidden));
        if !runs.is_empty() || !math.is_empty() || bullet != Bullet::None {
            let paragraph = Paragraph {
                runs,
                level,
                bullet,
                marker: look,
                align: None,
                hidden,
                math,
                tabs: Vec::new(),
                space_before: None,
                own_space: self.trailer_space(block, index),
                inset: (0, 0),
                line_spacing: None,
                line_percent: None,
                // Prose is at no level of an easy-to-edit file's lists.
                level_hang: self
                    .level_hang(block, base.size, level)
                    .filter(|_| self.plain.is_none() || depth > 0),
                // A hanging marker (SPEC §4.5): the text where
                // Folio starts it in its list, the first line
                // its gutter before.
                hang,
            };
            self.push(body, paragraph, block.location);
        }
    }

    /// Which of the blocks being written ([`Walk::enclosing_blocks`]) is the
    /// first inside the innermost box with a text of its own (#2061), where
    /// only what is in there with a text moves it in; and whether there is
    /// such a box and none of them is a list item.
    ///
    /// [`Walk::enclosing_blocks`]: super::cx::Walk::enclosing_blocks
    fn own_box(&self) -> (usize, bool) {
        let enclosing = &self.walk.enclosing_blocks;
        let boxed = |b: &&TextBlock| self.grouping.inner_drawn.contains(&block_id(b));
        let inside = enclosing.iter().rposition(boxed).map_or(0, |at| at + 1);
        let outside = inside > 0 && !enclosing[inside..].iter().any(|b| is_item(b));
        (inside, outside)
    }

    /// The bullet, the level and the marker's text of a paragraph, taken from
    /// the list item that waits for its first one. The marker of an item
    /// around the paragraph's own box (`outside`) hangs from the box, and one
    /// in the line stays in the text.
    fn takes_marker(
        &mut self,
        depth: u8,
        outside: bool,
        hangs: bool,
    ) -> (Bullet, u8, Option<EcoString>) {
        let Some((bullet, level, marker)) = self.walk.pending.take() else {
            // Prose, or a later paragraph of an item: unmarked, at the item's
            // level.
            return (Bullet::None, depth.saturating_sub(1), None);
        };
        match outside && bullet != Bullet::None {
            true if !hangs => (Bullet::None, 0, None),
            true => (bullet, 0, marker),
            false => (bullet, level, marker),
        }
    }

    /// The look of the marker that a paragraph starts with, `first` that of
    /// its first run.
    fn item_look(
        &mut self,
        paragraph: &CollectedParagraph,
        marker: Option<&str>,
        first: Option<&TextStyle>,
        fonts: &ThemeFonts,
    ) -> MarkerLook {
        let item = self.walk.enclosing_blocks.iter().rev().copied().find(|b| {
            b.part.is_none() && matches!(b.element.name.as_str(), "list-item" | "enum-item")
        });
        match (item, paragraph.segments.first(), marker) {
            (Some(item), Some(segment), Some(marker))
                if paragraph.paragraph.text.starts_with(marker) =>
            {
                self.marker_look(item, &segment.style, first, fonts)
            }
            _ => MarkerLook::default(),
        }
    }

    /// Notes the block that what a paragraph holds is in, and the one around
    /// that: what it has added to the free content, and its images already on
    /// the slide.
    fn opens(&mut self, block: &TextBlock, paragraph: &CollectedParagraph, free: &[Free]) {
        let around = self.walk.enclosing.iter().rev().nth(1).copied();
        let drawn = (paragraph.objects.iter())
            .map(|o| o.location)
            .filter(|l| self.matched.drawn.contains(l));
        for location in free.iter().map(|f| f.location).chain(drawn) {
            self.measuring
                .opened
                .insert(location, [Some(block.location), around]);
        }
    }

    /// How far a list level hangs its text by itself, for text of a size
    /// Folio knows.
    fn level_hang(&self, block: &TextBlock, size: Option<u32>, level: u8) -> Option<(i64, i64)> {
        let size = match self.on_template {
            // Its master's levels are its own.
            true => run_style(self.props, &block.style).size,
            // The text of a box on an easy-to-edit slide says its size.
            false if self.is_plain() => size.or(Some(1_800)),
            false => size,
        };
        size.map(|size| folio_ooxml::deck::level_hang(level, size))
    }

    /// Writes the display formula of a block: as Office Math, with a picture
    /// of its box, or as that alone.
    fn display_formula(
        &mut self,
        block: &TextBlock,
        fonts: &ThemeFonts,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        if block.part.is_some() || (self.walk.hiding > 0 && self.plain.is_none()) {
            return;
        }
        let Some(math) = self.doc.formulas.display(block.location) else {
            return;
        };
        let provenance = self.id(math.span, math.location);
        let style = self.step_style(block.location, &block.style);
        let style = fonts.refer(&run_style(self.props, style));
        let text = folio_ooxml::omml::fits(&math.formula)
            .then(|| self.display_math(math, &style, provenance));
        let body = match text {
            Some(text) if self.plain.is_some() => {
                self.plain_math(text, math, body);
                return;
            }
            body => body,
        };
        if self.walk.hiding > 0 {
            self.gathered.away.push(math.location);
            return;
        }
        if body.is_none() {
            self.warn_once(
                "math-too-large-display",
                math.span,
                "a formula too large for PowerPoint's equations is a picture".into(),
            );
        }
        free.push(Free {
            location: math.location,
            kind: FreeKind::Laid {
                alt: math.formula.reading(&math.settings.number),
                provenance,
                math: body.map(Box::new),
            },
        });
    }

    /// Whether an item is a box behind the slide's text, which the text
    /// need not stand clear of. A drawing with a box of its own is none.
    pub(super) fn holds_text(&self, item: &Free) -> bool {
        matches!(item.kind, FreeKind::Backdrop(_))
            || self
                .measuring
                .boxed_in
                .values()
                .any(|around| *around == item.location)
    }

    /// Writes an element's placeholder: its name (SPEC §3.5).
    pub(super) fn named(&mut self, block: &TextBlock, body: &mut TextBody) {
        let provenance = self.id(block.span, block.location);
        let text = format!("[{}]", block.element);
        self.piece(block.span, block.location, &text);
        self.piece(Span::detached(), Location::DETACHED, "");
        let paragraph = Paragraph::new(vec![DeckRun {
            text,
            style: TextStyle::default(),
            provenance,
        }]);
        self.push(body, paragraph, block.location);
    }

    /// What keeps the space of a block whose content is left out (SPEC
    /// §6.3); `None` where it shows its content.
    pub(super) fn space_of(&self, block: &TextBlock) -> Option<SpaceKind> {
        self.collected
            .spaces
            .iter()
            .find(|s| s.location == block.location && s.part == block.part)
            .map(|s| s.kind)
    }

    /// Whether `block`, or a block in it, keeps a space in place of its
    /// content on the step.
    pub(super) fn keeps_space(&self, block: &TextBlock) -> bool {
        if block.part.is_none()
            && (matches!(self.shown(block.location), Shown::Absent)
                || self.slide.skip.contains(&block.location))
        {
            return false;
        }
        self.space_of(block)
            .is_some_and(|kind| kind != SpaceKind::Measure)
            || block
                .children
                .iter()
                .any(|child| matches!(child, TextFlow::Block(b) if self.keeps_space(b)))
    }

    /// Notes for the export report, once, that `property` of a block is not
    /// written.
    pub(super) fn leaves_out(&mut self, property: &'static str, block: &TextBlock) {
        let at = self.id(block.span, block.location);
        let entry = (property, block.element.to_string(), at);
        if !self.render.unsupported.contains(&entry) {
            self.render.unsupported.push(entry);
        }
    }

    /// Notes for the export report that a block's `align-content` is left
    /// out (SPEC §11.3, D-1634-2): text a placeholder or a cell holds, a
    /// table and a component's own output stand in no box of the block's,
    /// so nothing holds the room its content is placed in.
    pub(super) fn room_left_out(&mut self, block: &TextBlock) {
        if self.has_room(block) && self.report.left_out.insert(block.location) {
            let at = self.id(block.span, block.location);
            let element = block.element.to_string();
            self.render.unsupported.push(("align-content", element, at));
        }
    }

    /// Notes for the export report that a block's ruled lines (SPEC §6.3)
    /// are left out, whose room the slide keeps: those of a table, of a
    /// table's cell and of the slide's title.
    pub(super) fn rules_left_out(&mut self, block: &TextBlock) {
        if self.walk.hiding == 0
            && !(self.report.lines_drawn).contains_key(&(block.location, block.part.clone()))
            && self.is_ruled(block)
            && (self.report.lines_left_out).insert((block.location, block.part.clone()))
        {
            let at = self.id(block.span, block.location);
            let element = block.element.to_string();
            self.render.unsupported.push(("rule-lines", element, at));
        }
    }

    /// Whether a block is taller than its content and places it by
    /// `align-content`.
    fn has_room(&self, block: &TextBlock) -> bool {
        let boxed = self.box_of(block);
        self.walk.hiding == 0
            && !matches!(block.table, Some(TableRole::Cell(_)))
            && !boxed.is_slide()
            && boxed.min_height > Abs::zero()
            && anchor(boxed.align_content).is_some()
    }

    /// As [`Self::room_left_out`], but for a block of the slide's text once
    /// it is known whether the text is set where layout sets it, which
    /// keeps the room ([`Self::report_rooms`]).
    fn room_waits(&mut self, block: &TextBlock) {
        if self.gathered.owners.is_none() || self.walk.in_cell {
            self.room_left_out(block);
        } else if self.has_room(block) {
            let element = block.element.to_string();
            self.gathered
                .rooms
                .push((block.location, block.span, element));
        }
    }

    /// Notes the aligned blocks of the text just written: as set in place
    /// where the text is (`lined`), else as left out.
    pub(super) fn report_rooms(&mut self, lined: bool) {
        for (location, span, element) in std::mem::take(&mut self.gathered.rooms) {
            if !self.report.left_out.insert(location) {
                continue;
            }
            let at = self.id(span, location);
            match lined {
                true => self.report.direct.push(folio_ooxml::docx::Direct {
                    property: "align-content".to_owned(),
                    element,
                    reason: folio_ooxml::report::DirectReason::FixedPlace,
                    at,
                }),
                false => self.render.unsupported.push(("align-content", element, at)),
            }
        }
    }

    /// The box of a block, its margins left out.
    pub(super) fn box_of(&self, block: &TextBlock) -> folio_core::layout::BlockBox {
        folio_core::layout::BlockBox::of(
            &block.style,
            self.props,
            block.span,
            Abs::zero(),
            Abs::zero(),
        )
    }

    /// A component's output for the instance whose block is `owner`: its
    /// paragraphs and lists into the body, its tables and images placed
    /// where the instance's box is, and its parts as the instance's own.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn export_blocks(
        &mut self,
        blocks: &[ExportBlock],
        owner: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        depth: u8,
        body: &mut TextBody,
        free: &mut Vec<Free>,
        lists: bool,
    ) {
        for block in blocks {
            match block {
                ExportBlock::Paragraph(inlines) => {
                    let mut runs = Vec::new();
                    let id = self.id(owner.span, owner.location);
                    export_runs(inlines, &TextStyle::default(), id, &mut runs);
                    for run in &runs {
                        self.piece(owner.span, owner.location, &run.text);
                    }
                    self.piece(Span::detached(), Location::DETACHED, "");
                    let (bullet, level, marker) = self.waiting(depth);
                    let paragraph = Paragraph {
                        runs,
                        level,
                        bullet,
                        marker,
                        ..Paragraph::new(Vec::new())
                    };
                    self.push(body, paragraph, owner.location);
                }
                ExportBlock::List { numbered, items } => {
                    for (i, item) in items.iter().enumerate() {
                        // PowerPoint numbers from 1 to 32,767; items past
                        // that are unmarked.
                        let bullet = match (*numbered, u32::try_from(i + 1)) {
                            (true, Ok(n)) if n <= 32_767 => Bullet::Number(n),
                            (true, _) => Bullet::None,
                            (false, _) => Bullet::Inherit,
                        };
                        self.walk.pending = Some((bullet, depth, None));
                        self.export_blocks(item, owner, base, fonts, depth + 1, body, free, lists);
                        self.walk.pending = None;
                    }
                }
                ExportBlock::Table { header_rows, rows } => {
                    // A list item's marker waits for a paragraph, not a cell,
                    // and the cells' paragraphs are not the body's.
                    let pending = self.walk.pending.take();
                    let owners = self.gathered.owners.take();
                    let grouped = self.grouping.owners.take();
                    let header = (
                        self.grouping.marks_in.take(),
                        self.grouping.row_cells.take(),
                    );
                    let columns = rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
                    let mut table_rows = Vec::with_capacity(rows.len());
                    for row in rows {
                        let mut cells = Vec::with_capacity(columns);
                        for i in 0..columns {
                            let mut cell = TextBody::default();
                            if let Some(blocks) = row.get(i) {
                                // A table or image in a cell is placed with
                                // the instance's other boxes.
                                self.export_blocks(
                                    blocks,
                                    owner,
                                    &TextStyle::default(),
                                    fonts,
                                    0,
                                    &mut cell,
                                    free,
                                    lists,
                                );
                            }
                            cells.push(TableCell::Cell {
                                body: cell,
                                colspan: 1,
                                rowspan: 1,
                                top: None,
                                bottom: None,
                                left: None,
                                right: None,
                                fill: None,
                            });
                        }
                        table_rows.push((370_840, cells));
                    }
                    let mut table = Table {
                        columns: vec![0; columns],
                        rows: table_rows,
                        header: *header_rows > 0,
                        ruled: false,
                    };
                    grid::own_weight(&mut table);
                    free.push(Free {
                        location: owner.location,
                        kind: FreeKind::Table(table, grid::TableCells::default()),
                    });
                    self.walk.pending = pending;
                    self.gathered.owners = owners;
                    self.grouping.owners = grouped;
                    (self.grouping.marks_in, self.grouping.row_cells) = header;
                }
                ExportBlock::Image { image, alt } => {
                    // Read and checked as a document's own image is.
                    let Ok(loaded) = folio_core::image::read_image(image.bytes().clone()) else {
                        self.warn_once(
                            "export-image",
                            owner.span,
                            "an image a component gives for PowerPoint cannot be read, so it is \
                             left out"
                                .into(),
                        );
                        continue;
                    };
                    let text_image = folio_core::text::TextImage {
                        loaded,
                        width: Value::Auto,
                        alt: Some(alt.clone()),
                        fit: std::array::from_fn(|_| Value::Auto),
                        camera: false,
                    };
                    if let Some(picture) = self.picture(owner.span, owner.location, &text_image) {
                        free.push(Free {
                            location: owner.location,
                            kind: FreeKind::Picture(picture, None),
                        });
                    }
                }
                ExportBlock::Part(name) => {
                    let own = name.as_str() == folio_component::BODY;
                    for child in &owner.children {
                        match child {
                            TextFlow::Block(part)
                                if part.part.as_ref() == Some(name)
                                    || (own && part.part.is_none()) =>
                            {
                                self.block(part, base, fonts, depth, body, free, lists);
                            }
                            TextFlow::Paragraph(index) if own => {
                                self.matched
                                    .first_paragraphs
                                    .entry(owner.location)
                                    .or_insert((*index, owner));
                                let paragraph = &self.collected.paragraphs[*index];
                                let runs = self.runs(paragraph, base, fonts, None, free);
                                let math = std::mem::take(&mut self.walk.inline_math);
                                let (bullet, level, marker) = self.waiting(depth);
                                if !runs.is_empty() || !math.is_empty() || bullet != Bullet::None {
                                    let paragraph = Paragraph {
                                        runs,
                                        level,
                                        bullet,
                                        marker,
                                        math,
                                        ..Paragraph::new(Vec::new())
                                    };
                                    self.push(body, paragraph, owner.location);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Adds a paragraph to a text body, noting, in the slide's body, the
    /// block whose box measures it.
    pub(super) fn push(&mut self, body: &mut TextBody, paragraph: Paragraph, owner: Location) {
        let paragraph = self.plain_paragraph(paragraph, body.paragraphs.is_empty());
        body.paragraphs.push(Paragraph {
            align: paragraph.align.or_else(|| self.aligned()),
            ..paragraph
        });
        if let Some(owners) = &mut self.gathered.owners {
            owners.push(owner);
            self.gathered.owner_columns.push(self.walk.columns);
            if let Some(around) = self
                .walk
                .enclosing
                .iter()
                .rev()
                .find(|l| self.matched.around.contains(l))
            {
                self.measuring.boxed_in.insert(owner, *around);
            }
        } else if let Some(grouped) = &mut self.grouping.owners {
            grouped.push(owner);
            if self.title.insets.is_some() {
                let inset = self.block_insets();
                let insets = self.title.insets.iter_mut();
                insets.for_each(|insets| {
                    insets.entry(owner).or_insert(inset);
                });
            }
        }
    }

    /// How the paragraphs of the block being written are aligned, where not
    /// as the placeholder's text is. Folio does not know how a template
    /// aligns its text, so there only what differs from the document's says
    /// so.
    fn aligned(&self) -> Option<folio_ooxml::deck::Align> {
        let own = grid::alignment(self.props, &self.walk.enclosing_blocks.last()?.style);
        let document = || grid::alignment(self.props, &self.doc.styled_root.style);
        own.filter(|_| !self.on_template || own != document())
    }

    /// How far in the box of the element at `location`, the innermost being
    /// written, starts from the outermost list around it in its column, in
    /// EMU: a list that is a column set has its own padding outside its
    /// columns.
    fn list_inset(&self, location: Location) -> i64 {
        let blocks = &self.walk.enclosing_blocks;
        let set = |b: &&TextBlock| crate::docx::columns_of(self.props, &b.style).is_some();
        let within = &blocks[blocks.iter().rposition(set).map_or(0, |at| at + 1)..];
        let start = crate::docx::hanging_start(self.props, within.iter().copied());
        // The element's own box holds its padding, and that of its
        // template's parts, which share its location.
        let own = within
            .iter()
            .filter(|b| b.location == location && b.run_in.is_none())
            .map(|b| crate::docx::content_start(self.props, b))
            .fold(Abs::zero(), |a, b| a + b);
        emu((start - own).max(Abs::zero()))
    }

    /// How far in from the sides of the outermost block being written the text
    /// of the innermost stands, in EMU, by the padding and borders of the
    /// blocks between: at its start, but for the indents of a list, which its
    /// items have of their own. A block aligned in the body's box leaves the
    /// blocks around it (D-1646-1).
    fn block_insets(&self) -> (i64, i64) {
        let body = |b: &&TextBlock| folio_core::layout::in_body(b, self.props);
        let from = self
            .walk
            .enclosing_blocks
            .iter()
            .rposition(body)
            .unwrap_or(0);
        let blocks = self.walk.enclosing_blocks[from..].iter().copied();
        let list = crate::docx::hanging_start(self.props, blocks.clone());
        let (mut start, mut end) = (Abs::zero(), 0);
        for block in blocks.filter(|b| b.run_in.is_none()) {
            start += crate::docx::content_start(self.props, block);
            let [.., right, _] = Look::of(self.props, block, Rgb(0xff, 0xff, 0xff)).padding;
            end += right;
        }
        (emu((start - list).max(Abs::zero())), end)
    }

    /// The columns of a slide's body (SPEC §13.2): those of the column set
    /// all its paragraphs stand in, else one, with a warning where a set
    /// holds only some of them.
    pub(super) fn body_columns(&mut self) -> Option<folio_ooxml::deck::TextColumns> {
        let columns = std::mem::take(&mut self.gathered.owner_columns);
        let span = self.gathered.set_span.take();
        let first = *columns.first()?;
        if columns.iter().all(|c| *c == first) {
            return first.map(|c| folio_ooxml::deck::TextColumns {
                count: c.count,
                // Twentieths of a point to EMU.
                space: i64::from(c.space) * 635,
            });
        }
        if let Some(span) = span.filter(|_| columns.iter().any(Option::is_some)) {
            self.warn_once(
                "pptx-columns",
                span,
                "PowerPoint sets this slide's body in one column, as a column set holds only \
                 part of it: it sets a text body in columns whole or not at all"
                    .into(),
            );
        }
        None
    }

    /// The text of `blocks`, elements of a slide that stand in one area, in
    /// a text body, and the block of each of its paragraphs. What stands in
    /// other areas of the slide, and its `title`, are left out of it
    /// ([`OnSlide::skip`](super::cx::OnSlide::skip)).
    pub(super) fn text(
        &mut self,
        blocks: &[Location],
        title: Option<Location>,
        (base, fonts): (&TextStyle, &ThemeFonts),
        text: &mut TextBody,
        free: &mut Vec<Free>,
    ) -> Vec<Location> {
        self.gathered.owners = Some(Vec::new());
        self.gathered.owner_columns.clear();
        self.gathered.set_span = None;
        self.gathered.in_order = false;
        self.gathered.away.clear();
        for location in blocks {
            let Some(block) = self.blocks.get(location).copied() else {
                continue;
            };
            // Itself is not left out, but for the title and the parts of a
            // picture's block.
            let own = title != Some(*location)
                && !self.slide.pictures.contains(location)
                && self.slide.skip.remove(location);
            self.block(block, base, fonts, 0, text, free, true);
            if own {
                self.slide.skip.insert(*location);
            }
        }
        text.columns = self.body_columns();
        text.grows = text.columns.is_some() && !std::mem::take(&mut self.gathered.in_order);
        self.gathered.owners.take().unwrap_or_default()
    }

    /// The marker of the list item that waits for its first paragraph, and
    /// the level of the paragraph.
    fn waiting(&mut self, depth: u8) -> (Bullet, u8, MarkerLook) {
        match self.walk.pending.take() {
            Some((bullet, level, marker)) => {
                let look = MarkerLook {
                    sign: sign_of(bullet, marker.as_deref()),
                    ..MarkerLook::default()
                };
                (bullet, level, look)
            }
            None => (Bullet::None, depth.saturating_sub(1), MarkerLook::default()),
        }
    }

    /// The bullet of a list item: PowerPoint's, which is one character; none
    /// where the item has no marker, or one of more, which stays in the text.
    fn bullet(&self, block: &TextBlock) -> Bullet {
        let marker = self.doc.resolution.marker(block.location);
        match marker.map(|m| m.text.trim().chars().count()) {
            Some(1) => Bullet::Inherit,
            _ => Bullet::None,
        }
    }

    /// The bullet of an enum item: PowerPoint's arabic numbers where the
    /// item's marker is one (`3.`), else none, and the marker stays in the
    /// text (`(a)`, `iv.`, `1.2.`), as Folio numbers it.
    fn number(&self, block: &TextBlock) -> Bullet {
        self.doc
            .resolution
            .marker(block.location)
            .and_then(|m| {
                let number = m.text.trim().strip_suffix('.')?;
                if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                // PowerPoint numbers from 1 to 32,767; others stay text.
                number
                    .parse()
                    .ok()
                    .filter(|n| (1..=32_767).contains(n))
                    .map(Bullet::Number)
            })
            .unwrap_or(Bullet::None)
    }
}

/// The character of a list item's bullet, whose marker is `text`, where it is
/// not PowerPoint's usual one.
fn sign_of(bullet: Bullet, text: Option<&str>) -> Option<String> {
    let text = text.filter(|_| bullet == Bullet::Inherit)?.trim();
    (!text.is_empty() && text != BULLET).then(|| text.to_owned())
}

/// Whether a block is a list item, whose text has a marker.
fn is_item(block: &TextBlock) -> bool {
    block.part.is_none()
        && matches!(
            block.element.name.as_str(),
            "list-item" | "enum-item" | "term-item"
        )
}
