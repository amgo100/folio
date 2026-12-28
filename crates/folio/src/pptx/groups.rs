//! Elements whose template has a header, written as grouped shapes.

use std::collections::HashSet;
use std::rc::Rc;

use folio_component::{Abs, Location, Mapping};
use folio_core::text::{SpaceKind, TableRole, TextBlock, TextFlow};
use folio_ooxml::deck::{Color, Paragraph, TextBody, TextStyle};
use folio_ooxml::theme::{ColorSlot, Rgb};

use super::boxed::{BlockId, BoxedText, InnerBox, RowCell, Step, block_id, divided};
use super::cx::Cx;
use super::lines::SINGLE;
use super::looks::{Backdrop, Look};
use super::measured::{Measured, natural_spaces, rounded_space};
use super::place::{Free, FreeKind};
use super::ruled;
use super::seat::anchor;
use super::steps::Shown;
use super::styles::ThemeFonts;
use super::table::{holds_grid, is_row};

impl Grouped {
    /// Gives the paragraphs of its body the space layout keeps above their
    /// blocks, and finds where its text and its header's start.
    pub(super) fn space(&mut self, element: Location, measured: Measured<'_>, scale: (f64, f64)) {
        let (extents, leadings) = (measured.extents, measured.leadings);
        // Its lines keep PowerPoint's spacing where their blocks are not
        // known, and those of its header do.
        let known = self.text.body.paragraphs.len() == self.text.owners.len();
        let single = Measured {
            natural: true,
            ..measured
        };
        let measured = if known { measured } else { single };
        // On the page its box starts on, which is the shape's.
        let starts = extents.get(&element).and_then(|e| e.first());
        let top = |owner: Location, measured: Measured<'_>| {
            let (page, top, _) = measured.on_first_line(owner)?;
            starts.is_none_or(|(p, _)| *p == page).then_some(())?;
            Some((top as f64 * scale.1).round() as i64)
        };
        // Text that `align-content` moves in its box PowerPoint moves too,
        // and text the element's template writes in both its header and its
        // body has only the header's line measured.
        let shared = self.header.as_ref().and_then(GroupHeader::owner);
        if self.text.body.anchor.is_none() {
            let owner = self.text.owners.first().copied();
            let owner = owner.filter(|o| shared != Some(*o));
            self.top = owner.and_then(|owner| top(owner, measured));
        }
        // Text with boxes in it, piece by piece (#2061).
        let page = starts.map(|(page, _)| *page);
        let mut seen = HashSet::new();
        if let Some(header) = &mut self.header {
            header.top = header.owner().and_then(|owner| top(owner, single));
            if !header.inner.is_empty() {
                (header.text).settle(&mut header.cells, single, page, scale, &mut seen);
            }
        }
        if !self.inner.is_empty() {
            seen.extend(shared);
            (self.text).settle(&mut self.cells, measured, page, scale, &mut seen);
            return;
        }
        if !known {
            return;
        }
        let sets = measured.line_sets;
        let spaces = natural_spaces(&self.text.owners, &[], extents, leadings, sets);
        for (i, paragraph) in self.text.body.paragraphs.iter_mut().enumerate() {
            let owner = self.text.owners[i];
            paragraph.line_percent = measured.line_percent(owner).filter(|p| *p != SINGLE);
            if let Some((_, space)) = spaces.iter().find(|(l, _)| *l == owner)
                && !self.text.owners[..i].contains(&owner)
                && *space > 0
            {
                paragraph.own_space = Some(rounded_space(*space, scale));
            }
        }
    }
}

/// The header of a [`Grouped`] element.
pub(super) struct GroupHeader {
    /// Its text and look.
    pub text: BoxedText,
    pub look: Look,
    /// The boxes its blocks draw.
    pub inner: Vec<InnerBox>,
    /// The cells of its rows, where it draws boxes.
    pub cells: Vec<RowCell>,
    /// Whether it, or a block in it, keeps a space in place of its content
    /// (SPEC §6.3), so that it takes room without text.
    pub keeps_space: bool,
    /// Where its text starts down the slide for its first line to stand
    /// where layout sets it.
    pub top: Option<i64>,
}

impl GroupHeader {
    /// The block of its first paragraph.
    fn owner(&self) -> Option<Location> {
        let first = |cell: &&RowCell| cell.before == 0;
        let mut above = self.cells.iter().take_while(first);
        above
            .find_map(|cell| cell.text.owners.first())
            .or(self.text.owners.first())
            .or_else(|| self.cells.iter().find_map(|c| c.text.owners.first()))
            .copied()
    }
}

/// What [`FreeKind::Group`] holds.
pub(super) struct Grouped {
    /// What the element is, which names the group.
    pub name: String,
    /// The header; `None` for a block in the margin without one.
    pub header: Option<GroupHeader>,
    /// The body's text and the element's look.
    pub text: BoxedText,
    pub look: Look,
    /// The boxes that blocks of the body draw, and the cells of its rows
    /// where it has some (#2061).
    pub inner: Vec<InnerBox>,
    pub cells: Vec<RowCell>,
    /// Where its text starts down the slide for its first line to stand
    /// where layout sets it.
    pub top: Option<i64>,
    /// The element's backdrop, behind its panels.
    pub backdrop: Option<Backdrop>,
    /// The blocks in it whose ruled lines it draws, behind its text.
    pub ruled: Vec<ruled::Ruled>,
    /// The slots `@export theme` maps, as which they are written.
    pub slots: Rc<[(ColorSlot, Rgb)]>,
}

impl Grouped {
    /// The blocks that hold its text, its header's too.
    pub(super) fn owners(&self) -> impl Iterator<Item = Location> + '_ {
        let head = self.header.iter().flat_map(|header| {
            // One without boxes stands by its first line.
            let first = header.owner().filter(|_| header.inner.is_empty());
            let boxed = !header.inner.is_empty();
            let all = header.text.all_owners(&header.cells);
            first.into_iter().chain(all.filter(move |_| boxed))
        });
        self.text.all_owners(&self.cells).chain(head)
    }
}

impl<'a> Cx<'a> {
    /// The header of an element's block that its template gives a header
    /// and a body, which goes to PowerPoint as grouped shapes; `None`
    /// where it has no header, the header is the slide's title, or the
    /// template places a grid, which goes as a table.
    pub(super) fn grouped_header(&self, block: &'a TextBlock) -> Option<&'a TextBlock> {
        let header = block.children.iter().find_map(|c| match c {
            TextFlow::Block(b)
                if b.location == block.location
                    && b.part.as_ref().map(|p| p.as_str())
                        == Some(folio_core::style::HEADER_PART) =>
            {
                Some(b)
            }
            _ => None,
        })?;
        // The slide's title, the header or a part inside it, stays the
        // title, and the element is not grouped.
        (!self.holds_title(header) && !holds_grid(block)).then_some(header)
    }

    /// Whether an element goes to PowerPoint as grouped shapes, and then the
    /// header it has: one shown with a template of a header and a body, or
    /// with one that draws boxes around its text.
    pub(super) fn grouped_as(&self, block: &'a TextBlock) -> Option<Option<&'a TextBlock>> {
        use folio_component::ExportClass;
        let mapping = self.mapping(&block.location);
        if matches!(
            mapping,
            None | Some(Mapping::Template(ExportClass::HeaderBody))
        ) && let Some(header) = self.grouped_header(block)
        {
            return Some(Some(header));
        }
        let own = matches!(mapping, None | Some(Mapping::Template(_)));
        (own && !self.box_of(block).is_slide() && self.boxes_text(block)).then_some(None)
    }

    /// Whether the slide's title is `block` or a part inside it.
    fn holds_title(&self, block: &TextBlock) -> bool {
        fn holds(block: &TextBlock, part: &TextBlock) -> bool {
            std::ptr::eq(block, part)
                || block.children.iter().any(|c| match c {
                    TextFlow::Block(b) => holds(b, part),
                    TextFlow::Paragraph(_) => false,
                })
        }
        self.title.part.is_some_and(|title| holds(block, title))
    }

    /// Whether an element's template draws a box around part of its text
    /// (`box(..)` with a background or a border), without a header or a
    /// grid: grouped shapes too, the box behind the text (#2061).
    fn boxes_text(&self, block: &TextBlock) -> bool {
        self.part_box(block).is_some() && !holds_grid(block) && !self.holds_title(block)
    }

    /// The first of the parts inside `block` that the template it comes
    /// from draws a box for, whichever step is shown.
    pub(super) fn part_box<'b>(&self, block: &'b TextBlock) -> Option<&'b TextBlock> {
        block.children.iter().find_map(|child| match child {
            TextFlow::Block(b) if b.part.is_some() && b.run_in.is_none() => {
                let draws = b.table.is_none() && self.boxed_in_style(b, &b.style).is_some();
                match draws {
                    true => Some(b),
                    false => self.part_box(b),
                }
            }
            _ => None,
        })
    }

    /// The grouped shapes of an element shown with a template of a header
    /// and a body: the header's text, and everything else the element
    /// holds as the body's, each formatted directly as a table cell's is.
    pub(super) fn group(
        &mut self,
        block: &'a TextBlock,
        header: Option<&'a TextBlock>,
        fonts: &ThemeFonts,
        free: &mut Vec<Free>,
    ) -> FreeKind {
        // The element's box over the slide's background; its header over
        // the element's box.
        let grouping = std::mem::replace(&mut self.grouping.on, true);
        let own_lines = self.ruled(block);
        self.grouping.on = grouping;
        if self.walk.hiding == 0 {
            self.draws_lines(&own_lines);
        }
        let group_lines = self.grouping.lines.replace(own_lines);
        let body_look = self.look_of(block, self.slide.under);
        let under = match body_look.fill {
            Some(Color::Rgb(rgb)) => rgb,
            _ => self.slide.under,
        };
        let header_look = header.map(|header| self.look_of(header, under));
        // The boxes of the header's own blocks that show (a template's
        // `box(..)` with its background, a badge's border), which its one
        // text box would leave out (#1689).
        let mut inner = Vec::new();
        if let Some((header, look)) = header.zip(header_look.as_ref()) {
            let header_under = match look.fill {
                Some(Color::Rgb(rgb)) => rgb,
                _ => under,
            };
            let mut path = vec![(header.location, 0)];
            // With those in the cells of a table there.
            let over = (header_under, true);
            self.inner_looks(header, None, &mut path, over, true, &mut inner);
            divided(&mut inner);
        }
        // And those of the blocks of its body (#2061), but where it is
        // written as something else.
        let export = self.doc.exports.and_then(|e| e.get(&block.location));
        let named = matches!(self.mapping(&block.location), Some(Mapping::Placeholder));
        let mut body_inner = Vec::new();
        if export.is_none() && !named {
            let over = (under, true);
            self.inner_looks(block, header, &mut Vec::new(), over, false, &mut body_inner);
            divided(&mut body_inner);
        }
        let boxes = inner.iter().chain(&body_inner).map(|inner| inner.block);
        let own = header.into_iter().chain([block]).map(block_id);
        let drawn: HashSet<BlockId> = boxes.chain(own).collect();
        let drawn = std::mem::replace(&mut self.grouping.inner_drawn, drawn);
        let base = TextStyle::default();
        // The group's paragraphs are not the slide body's, and a list
        // item's marker waits for a paragraph of the body.
        let owners = self.gathered.owners.take();
        let pending = self.walk.pending.take();
        let grouping = std::mem::replace(&mut self.grouping.on, true);
        let grouped = self.grouping.owners.replace(Vec::new());
        // A row's cells are set apart where the text draws boxes inside it,
        // else its text is on one line.
        let apart = !body_inner.is_empty();
        let marks_in = std::mem::replace(&mut self.grouping.marks_in, apart.then(Vec::new));
        let row_cells = std::mem::replace(&mut self.grouping.row_cells, apart.then(Vec::new));
        let mut head = BoxedText::default();
        let mut body = TextBody::default();
        let mut head_cells = Vec::new();
        let placed = free.len();
        // Its component's own output (D-92-1), or its name where it has a
        // placeholder, in place of its content.
        if let Some(blocks) = export {
            self.export_blocks(blocks, block, &base, fonts, 0, &mut body, free, true);
        } else if named {
            self.named(block, &mut body);
        }
        for child in block.children.iter().filter(|_| export.is_none() && !named) {
            match child {
                TextFlow::Block(b) if header.is_some_and(|h| std::ptr::eq(b, h)) => {
                    let apart = !inner.is_empty();
                    let marks =
                        std::mem::replace(&mut self.grouping.marks_in, apart.then(Vec::new));
                    let cells =
                        std::mem::replace(&mut self.grouping.row_cells, apart.then(Vec::new));
                    let before = self.grouping.owners.as_ref().map_or(0, Vec::len);
                    self.block(b, &base, fonts, 0, &mut head.body, free, true);
                    head.marks =
                        std::mem::replace(&mut self.grouping.marks_in, marks).unwrap_or_default();
                    head_cells =
                        std::mem::replace(&mut self.grouping.row_cells, cells).unwrap_or_default();
                    if let Some(grouped) = &mut self.grouping.owners {
                        head.owners = grouped.split_off(before);
                    }
                }
                TextFlow::Block(b) => self.block(b, &base, fonts, 0, &mut body, free, true),
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    let runs = self.runs(paragraph, &base, fonts, None, free);
                    let math = std::mem::take(&mut self.walk.inline_math);
                    if !runs.is_empty() || !math.is_empty() {
                        let hidden = runs.iter().all(|r| r.style.hidden)
                            && math.iter().all(|m| m.style.hidden);
                        let paragraph = Paragraph {
                            hidden,
                            math,
                            ..Paragraph::new(runs)
                        };
                        self.push(&mut body, paragraph, block.location);
                    }
                }
            }
        }
        self.gathered.owners = owners;
        self.walk.pending = pending;
        self.grouping.on = grouping;
        let ruled = std::mem::replace(&mut self.grouping.lines, group_lines).unwrap_or_default();
        let owners = std::mem::replace(&mut self.grouping.owners, grouped).unwrap_or_default();
        self.grouping.inner_drawn = drawn;
        let marks = std::mem::replace(&mut self.grouping.marks_in, marks_in).unwrap_or_default();
        let mut cells =
            std::mem::replace(&mut self.grouping.row_cells, row_cells).unwrap_or_default();
        self.find_cells(block, Vec::new(), &mut cells);
        let header = header
            .filter(|_| export.is_none() && !named)
            .zip(header_look)
            .map(|(header, look)| {
                self.find_cells(header, vec![(header.location, 0)], &mut head_cells);
                GroupHeader {
                    text: head,
                    look,
                    inner,
                    cells: head_cells,
                    keeps_space: self.keeps_space(header),
                    top: None,
                }
            });
        // Its text stands in a box taller than it as `align-content` says.
        let boxed = self.box_of(block);
        // Not where it holds what layout places, which would not move with
        // its text.
        // Text with boxes in it stands where layout has it, piece by piece.
        if boxed.min_height > Abs::zero()
            && anchor(boxed.align_content).is_some()
            && body_inner.is_empty()
        {
            if free.len() == placed {
                body.anchor = anchor(boxed.align_content);
            } else {
                self.room_left_out(block);
            }
        }
        FreeKind::Group(Box::new(Grouped {
            name: block.element.name.to_string(),
            header,
            text: BoxedText {
                body,
                marks,
                owners,
                ..BoxedText::default()
            },
            look: body_look,
            inner: body_inner,
            cells,
            top: None,
            backdrop: self.backdrop(block).map(|mut b| {
                b.boxed.border = Default::default();
                b
            }),
            ruled,
            slots: self.doc.slots.clone(),
        }))
    }

    /// The blocks inside `block`, but for the `header`, that stand by
    /// themselves in its text: those that draw a box, the parts of a
    /// template that pad their text, and rows, with the way down to each by
    /// which its box is found in the element's ([`super::extents::nested_box`]). Those in the
    /// cells of a table only where `tables` says so.
    fn inner_looks(
        &self,
        block: &TextBlock,
        header: Option<&TextBlock>,
        path: &mut Vec<Step>,
        (under, seen): (Rgb, bool),
        tables: bool,
        out: &mut Vec<InnerBox>,
    ) {
        for (i, child) in block.children.iter().enumerate() {
            let TextFlow::Block(b) = child else {
                continue;
            };
            if header.is_some_and(|header| std::ptr::eq(header, b)) {
                continue;
            }
            // What is no text of the group's: a table, a run-in element,
            // whose text is its paragraph's, and what goes as a picture, by
            // its component's own output or by name.
            let row = is_row(b);
            let own = b.part.is_none();
            let table = matches!(b.table, Some(TableRole::Grid { .. })) && !row;
            let other = (table && !tables)
                || b.run_in.is_some()
                || own
                    && self
                        .doc
                        .exports
                        .is_some_and(|e| e.get(&b.location).is_some())
                || own
                    && matches!(
                        self.mapping(&b.location),
                        Some(Mapping::Picture | Mapping::Placeholder)
                    );
            if other {
                continue;
            }
            // Not what the step or variant leaves out, nor what is written
            // as a picture, which shows its own box. A block that `space`
            // keeps shows its box without its content (#1813).
            let space = self.space_of(b);
            let shown = match b.part {
                None => self.shown(b.location),
                Some(_) => Shown::Visible(None),
            };
            let away = matches!(shown, Shown::Absent)
                || (b.part.is_none() && self.slide.skip.contains(&b.location))
                || space == Some(SpaceKind::Measure);
            if away {
                continue;
            }
            // One that is hidden with its space kept divides the text as it
            // does where it is shown, and draws nothing.
            let seen = seen && !matches!(shown, Shown::Hidden) && space != Some(SpaceKind::Hidden);
            let look = self.look_of(b, under);
            path.push(self.step(block, i, b));
            // A list item's box would part its text from its marker.
            let name = b.element.name.as_str();
            let item = own && matches!(name, "list-item" | "enum-item" | "term-item");
            let pads = !own && b.table.is_none() && look.padding.iter().any(|p| *p != 0);
            let divides = (look.draws() || pads) && !item;
            if divides || row {
                out.push(InnerBox {
                    path: path.clone(),
                    look: match seen {
                        true => look.clone(),
                        false => look.bare(),
                    },
                    block: block_id(b),
                    divides,
                });
            }
            let under = match look.fill {
                Some(Color::Rgb(rgb)) => rgb,
                _ => under,
            };
            self.inner_looks(b, None, path, (under, seen), tables, out);
            path.pop();
        }
    }

    /// The step from `block` to its child `b`, the `i`th.
    pub(super) fn step(&self, block: &TextBlock, i: usize, b: &TextBlock) -> Step {
        let before = block.children.iter().take(i).map(|child| match child {
            TextFlow::Block(earlier) => self.boxes_at(earlier, b.location),
            _ => 0,
        });
        (b.location, before.sum())
    }

    /// How many boxes of `location` layout sets for `block`, outermost ones
    /// only.
    fn boxes_at(&self, block: &TextBlock, location: Location) -> usize {
        if block.part.is_none()
            && (matches!(self.shown(block.location), Shown::Absent)
                || self.slide.skip.contains(&block.location))
        {
            return 0;
        }
        if block.location == location {
            let empty = block.children.is_empty()
                && !self.keeps_space(block)
                && self.box_of(block).min_height == Abs::zero();
            return usize::from(!empty);
        }
        let inside = block.children.iter().map(|child| match child {
            TextFlow::Block(b) => self.boxes_at(b, location),
            _ => 0,
        });
        inside.sum()
    }

    /// Finds the ways down to the `cells` inside `block`, which `path` leads
    /// to.
    fn find_cells(&self, block: &TextBlock, mut path: Vec<Step>, cells: &mut [RowCell]) {
        for cell in cells {
            let from = path.len();
            self.path_to(block, cell.block, &mut path);
            cell.path = path.clone();
            path.truncate(from);
        }
    }

    /// The way from `block` down to the block `target` inside it, added to
    /// `path`; whether there is one.
    fn path_to(&self, block: &TextBlock, target: BlockId, path: &mut Vec<Step>) -> bool {
        for (i, child) in block.children.iter().enumerate() {
            let TextFlow::Block(b) = child else {
                continue;
            };
            path.push(self.step(block, i, b));
            if block_id(b) == target || self.path_to(b, target, path) {
                return true;
            }
            path.pop();
        }
        false
    }
}
