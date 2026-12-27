//! The body (SPEC §11.2): the text stage's blocks walked in order, each
//! paragraph a paragraph of runs in its style, and the boxes of Folio's
//! layout drawn as pictures once the walk knows which it needs.

use std::collections::{HashMap, HashSet};

use folio_component::{Abs, Fragment, FragmentItem, Location, Mapping, Point, Value};
use folio_core::layout::{AlignContent, InRow, Room};
use folio_core::style::ComputedStyle;
use folio_core::text::SpaceKind;
use folio_core::text::{CollectedParagraph, TableRole, TextBlock, TextFlow};
use folio_ooxml::docx::drawing::Anchored;
use folio_ooxml::docx::{
    Align, Block, Border, Inline, Paragraph, ParagraphBorders, ParagraphFormat, Run, RunFormat,
    VertAlign,
};
use folio_ooxml::omml::PositionTab;
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::DirectReason;
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use crate::dynamic::{self, Dynamic};

use super::styles::{self, Mask, Signature, StyleSource, twips};
use super::{Cx, drawing};

/// What a paragraph holds before the pictures of layout's boxes are made.
#[derive(Debug, Clone)]
pub(super) enum Item {
    /// Content as it is written.
    Inline(Inline),
    /// A run of text in its paragraph's style, whose direct formatting
    /// is known once the styles are made ([`styles::Styles::make`]).
    Styled {
        /// The run, its format the text's complete formatting.
        run: Run,
        /// The inline formula that stands in the run's place, in its
        /// format (#1020); the run's text is then empty.
        math: Option<Box<folio_ooxml::omml::Math>>,
        /// The character style it takes, as [`styles::Styles`] noted it.
        character: Option<styles::CharacterRef>,
        /// The fields content overrides set.
        mask: Mask,
        /// Why the rest of its direct formatting is direct.
        otherwise: DirectReason,
        /// The element its formatting is reported at.
        element: String,
    },
    /// The box of an instance as Folio lays it out, as a picture with its
    /// description; its description in italics where layout has no box.
    Laid {
        location: Location,
        alt: String,
        provenance: ProvenanceId,
        /// Whether the box is cut to what it draws across, as a display
        /// formula's block is, which spans the line.
        cropped: bool,
    },
    /// A drawing with `export-as: native` (SPEC §9.4): its shapes as
    /// layout resolves it, its picture where they cannot express it.
    Native(Box<NativeDrawing>),
    /// The box of an image whose file does not exist (SPEC §7.2, #1341), by
    /// its location.
    Missing(Location, Box<crate::missing::Missing>),
    /// An element whose states follow a clock, such as a timer (SPEC
    /// §10.5): its start state as shapes, its picture where they cannot
    /// show it.
    Dynamic(Location, Box<Dynamic>),
    /// A slide of a handout (SPEC §10.4, §11.2): the picture layout sets
    /// in its line, with its description; its description in italics
    /// where layout has none.
    Slide {
        location: Location,
        alt: String,
        provenance: ProvenanceId,
    },
    /// The space `hidden` or `space` keeps without ruled lines:
    /// the height layout gives it.
    Space {
        location: Location,
        part: Option<folio_component::Name>,
    },
    /// Where a line of a paragraph over ruled lines starts, by its index
    /// ([`super::overlay`]), until the paragraph is written.
    Line(usize),
    /// Where a table stands, by its index in [`super::tables`]'s drafts:
    /// the drafts after it, to its end, are its cells'.
    Table(usize),
}

/// A drawing written as editable shapes, with what the walk knows of it
/// before layout resolves it.
#[derive(Debug, Clone)]
pub(super) struct NativeDrawing {
    pub(super) location: Location,
    /// Its element's name, which names the group.
    pub(super) name: String,
    pub(super) alt: String,
    pub(super) provenance: ProvenanceId,
    /// The provenance of each primitive, by its node and instance.
    pub(super) ids: HashMap<(Span, Location), ProvenanceId>,
    /// Its labels' text as runs and formulas, by paragraph; `None` for one
    /// the shapes writer cannot write.
    pub(super) labels: HashMap<usize, Option<Vec<folio_ooxml::shapes::Piece>>>,
}

/// A paragraph before the pictures of layout's boxes are made.
#[derive(Debug, Clone)]
pub(super) struct Draft {
    /// The style's id, or the provisional id of a noted paragraph
    /// ([`styles::Styles::paragraph`]).
    pub(super) style: String,
    pub(super) format: ParagraphFormat,
    pub(super) items: Vec<Item>,
}

/// What the lines of a paragraph hold ([`Cx::style_for`]).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Holds {
    /// Lines of text, which grow where one holds what an exact line would
    /// cut off ([`Cx::grows`]).
    Text { grows: bool },
    /// A display formula, as Office Math, with how far it reaches in Folio's
    /// layout and in Word, where that is known.
    Formula(Option<styles::Reach>),
    /// Another thing alone, such as a picture.
    Other,
}

/// Whether a trailer that hangs in the margin (`trailer-position: margin`,
/// SPEC §5.1) has room beside what is written now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hang {
    /// The page's margin beside the body.
    Page,
    /// A table's cell of content this wide, in twentieths of a point, at
    /// the end of a table whose last column grows by what hangs in it:
    /// a cell cuts off what reaches past it.
    Cell(u32),
    /// None: another cell, or a text box.
    Never,
}

/// The cell or text box around another, for [`Cx::leave_cell`].
pub(super) type Around = ((usize, usize, styles::CellEdges), Hang);

/// The greatest height Word gives a line exactly (1,584pt), in
/// twentieths of a point.
pub(super) const MAX_LINE: u32 = 31_680;

/// How far past the text of a paragraph Word draws its borders at each
/// side, in twentieths of a point (measured, #1884, #1924).
const PAST_TEXT: i32 = 30;

impl<'a> Cx<'a> {
    /// Writes a block and what it holds.
    pub(super) fn block(&mut self, block: &'a TextBlock) {
        if self.plain.is_some() {
            super::plain::block(self, block);
            return;
        }
        // A run-in element is written with the paragraph it runs in to
        // ([`super::run_in::write`]).
        if block.run_in.is_some() {
            self.run_ins.queue.push(block);
            return;
        }
        // An edit stops the writer between blocks (SPEC §2.3).
        self.db.unwind_if_revision_cancelled();
        let ends = super::notes::ends_parent(self, block);
        if super::notes::beside(self, block, ends) {
            return;
        }
        let entered = super::sections::enter(self, block);
        self.enclosing.push(block);
        // One aligned in the body's box leaves the indents of the lists
        // around it (D-1646-1).
        let place = self.place;
        let in_body = folio_core::layout::in_body(block, self.props);
        let aside = self.in_body.len();
        // A text box and a column set start anew: layout says where the box
        // stands, and a column is a section's.
        let floats = block.part.is_none()
            && self.render.floats.open == 0
            && !self.note_style
            && drawing::out_of_flow(self, block).is_some();
        if floats || entered.opened() {
            self.place = Default::default();
        }
        // The indents the block's box stands in already.
        let outer = match in_body {
            true => (0, 0),
            false => self.place.text(),
        };
        if !entered.opened() {
            self.place.enter(self.props, block);
        }
        super::numbering::enter(self, block);
        let start = self.drafts.len();
        let tables = (self.tables.count(), self.tables.item_count());
        // A block with rounded corners, which Word's frames cannot draw
        // ([`super::rounded`]): drawn behind its text as a backdrop is.
        // A dynamic element's shapes draw its own.
        let rounding = match self.shaped.contains(&block.location) {
            true => None,
            false => super::rounded::rounding(self, block),
        };
        match rounding {
            Some(super::rounded::Rounding::TextBox(boxed)) => {
                self.boxes.insert(block.location, boxed);
            }
            Some(super::rounded::Rounding::Flowing(flowing)) => {
                self.behind.insert(block.location);
                self.flowing.insert(block.location, flowing);
            }
            Some(super::rounded::Rounding::Behind) => {
                self.behind.insert(block.location);
            }
            Some(super::rounded::Rounding::Square) => super::rounded::square(self, block),
            // One that holds a display formula, whose own frame Word draws
            // past the text's, or ruled lines, which have none
            // ([`super::framing`]).
            None => {
                if super::framing::behind(self, block) || super::framing::ruled(self, block) {
                    (self.drawn).insert((block.location, block.part.clone()), start);
                }
            }
        }
        let placed = super::backdrop::placement(self, block);
        if placed == super::backdrop::Placement::Anchored {
            self.backgrounds.insert(block.location);
        }
        let room = match self.written_whole(block) {
            true => self.room_around(block),
            false => None,
        };
        if let Some((above, _)) = room {
            self.kept(above, true);
        }
        self.block_inner(block);
        self.place = place;
        if let Some((_, below)) = room {
            self.keep_room(block, below);
        }
        // A block written as a table, which Word sets as wide as its
        // column, keeps its width there: its cells' paragraphs are not the
        // block's to indent. The row of an item that is a formula takes it.
        // One that opens a column set keeps its columns' width: they are a
        // section's.
        // One whose frame shapes behind its text draw stands where layout
        // sets that frame, whatever its width.
        let drawn = super::framing::drawn(self, block);
        let written = self.tables.count() - tables.0;
        let items = self.tables.item_count() - tables.1;
        if (self.fits(block) || drawn) && written == items && !entered.opened() {
            let id = self.id(block.span, block.location);
            // In a table cell, Word's indents are from the cell's content
            // box: layout's box of the cell around the block, less its
            // border and padding at the start.
            let cell = (self.cell.1 != 0).then(|| {
                // The block the cell was entered in.
                let within = self
                    .cell
                    .0
                    .checked_sub(1)
                    .and_then(|k| self.enclosing.get(k))
                    .filter(|b| b.location != block.location || b.part != block.part);
                match within {
                    Some(cell) => {
                        let inset = folio_core::layout::BlockBox::of(
                            &cell.style,
                            self.props,
                            cell.span,
                            Abs::zero(),
                            Abs::zero(),
                        )
                        .inset();
                        (self.width, cell.location, inset.left)
                    }
                    None => (self.width, block.location, Abs::zero()),
                }
            });
            self.fitted.push(Fitted {
                location: block.location,
                drafts: start..self.drafts.len(),
                id,
                element: block.element.to_string(),
                property: match self.narrowed(block) {
                    true => "width",
                    false => "padding",
                },
                cell,
                line: {
                    let inset = block_box(self.props, block).inset();
                    let align = styles::paragraph_format(self.props, &block.style).align;
                    (inset.left + inset.right, super::tables::room_sides(align))
                },
                column: self.in_column(),
                outer,
                aside: self.in_body[aside..].to_vec(),
            });
        }
        if in_body {
            self.in_body.push(start..self.drafts.len());
        }
        // What leaves the flow is not narrowed with the blocks around it.
        if block.element.name.as_str() == "footnote"
            || super::notes::is_margin_note(block)
            || drawing::out_of_flow(self, block).is_some()
        {
            self.unfitted.push(start..self.drafts.len());
        }
        super::backdrop::note(self, block, start, placed);
        super::numbering::leave(self, block);
        // The body's walk ends with its root, before any furniture's.
        if self.enclosing.len() == 1 {
            self.render.floats.body.get_or_insert(self.drafts.len());
        }
        self.enclosing.pop();
        super::sections::leave(self, block, entered);
    }

    /// Whether a block sets a `width` of its own.
    fn narrowed(&self, block: &TextBlock) -> bool {
        !matches!(
            block.style.value(self.props, self.props.builtin("width")),
            None | Some(Value::Auto)
        )
    }

    /// Writes the paragraph of the text stage at `index`, in the flow of
    /// the block written now.
    fn indexed(&mut self, index: usize) {
        let (laid, _) = self.run_ins.laid(index);
        self.render.floats.next = Some(laid);
        self.text(index);
        self.render.floats.next = None;
    }

    /// Writes the paragraph of the text stage at `index`, after the
    /// elements that run in to it.
    pub(super) fn text(&mut self, index: usize) {
        if self.plain.is_some() {
            super::plain::text(self, index);
            return;
        }
        super::run_in::write(self, index);
        let (laid, from) = self.run_ins.laid(index);
        self.paragraph_at = Some(laid);
        self.run_ins.enter(index, from > 0);
        self.paragraph(&self.collected.paragraphs[index]);
        self.run_ins.leave();
    }

    /// Whether `width` sizes a block's box (D-1632-1) in the body's flow,
    /// or a column's, where Word's paragraph indents can narrow its
    /// paragraphs to it: not in a note, a float out of the flow or a rounded
    /// block's text box or table, which their own writers place from layout ([`super::rounded`]), nor a
    /// framed element's tab, whose cell is cut to it ([`super::tables::fit_tabs`]).
    fn fits(&self, block: &TextBlock) -> bool {
        self.narrowed(block) && self.in_text(block)
    }

    /// Whether a block stands in the body's own flow, not in a table's cell.
    pub(super) fn in_body(&self, block: &TextBlock) -> bool {
        self.in_flow(block) && self.cell.1 == 0
    }

    /// Whether a block stands in the body's flow or a cell in it, where
    /// Word's indents are from the sides layout measures from.
    fn in_flow(&self, block: &TextBlock) -> bool {
        // Word's indents are from a column's sides, not the body's.
        self.in_text(block) && super::sections::current_columns(self).is_none()
    }

    /// Whether a block stands in the body's flow, one of its columns or a
    /// cell in it.
    fn in_text(&self, block: &TextBlock) -> bool {
        !self.collected.pictures.contains(&block.location)
            && !self.note_style
            && !super::notes::is_margin_note(block)
            && !(block.part.as_ref().is_some_and(|p| p.as_str() == "header")
                && self.tabs.iter().any(|tab| tab.1 == block.location))
            && self.enclosing.iter().all(|b| {
                !self.boxes.contains_key(&b.location)
                    && !self.behind.contains(&b.location)
                    && drawing::out_of_flow(self, b).is_none()
            })
    }

    /// Whether the block written now stands in a block kept together
    /// (`keep-together`) before more of that block that the body writes:
    /// a figure's table before its caption, which Word must keep with it
    /// (#1065). Notes and floats, which leave the body, are no more of it.
    pub(super) fn kept_with_more(&self) -> bool {
        let keep = self.props.builtin("keep-together");
        let writes = |flow: &TextFlow| match flow {
            TextFlow::Paragraph(_) => true,
            TextFlow::Block(b) => {
                drawing::out_of_flow(self, b).is_none()
                    && !super::notes::is_margin_note(b)
                    && !matches!(b.element.name.as_str(), "footnote")
            }
        };
        self.enclosing.windows(2).any(|pair| {
            let [outer, inner] = pair else {
                return false;
            };
            let at = outer.children.iter().position(|c| {
                matches!(c, TextFlow::Block(b) if b.location == inner.location && b.part == inner.part)
            });
            matches!(outer.style.value(self.props, keep), Some(Value::Bool(true)))
                && at.is_some_and(|at| outer.children[at + 1..].iter().any(writes))
        })
    }

    /// Whether the block written now is kept with what follows it: it, or a
    /// block it ends, is (`keep-with-next`), up to the cell it is in.
    pub(super) fn kept_with_next(&self) -> bool {
        let keep = self.props.builtin("keep-with-next");
        let mut inner: Option<&TextBlock> = None;
        for i in (self.cell.0.min(self.enclosing.len())..self.enclosing.len()).rev() {
            let block = self.enclosing[i];
            if let Some(inner) = inner
                && !matches!(block.children.last(), Some(TextFlow::Block(b))
                    if b.location == inner.location && b.part == inner.part)
            {
                return false;
            }
            if matches!(block.style.value(self.props, keep), Some(Value::Bool(true)))
                && !styles::loose_term(&self.enclosing[..=i], self.cell.1 != 0)
            {
                return true;
            }
            inner = Some(block);
        }
        false
    }

    /// Whether Word draws a frame or a fill around the text of `style`
    /// written now.
    pub(super) fn framed_text(&mut self, style: &ComputedStyle) -> bool {
        let (noted, _) = self.style_for(style, Holds::Other);
        framed(noted.as_ref()).1
    }

    /// Whether layout clears a block below a `wrap` float that meets it,
    /// as the page builder decides (SPEC §7.7).
    fn clears_wraps(&self, block: &TextBlock) -> bool {
        let clearing = block.element.namespace.is_none()
            && matches!(
                block.element.name.as_str(),
                "heading" | "raw" | "grid" | "math"
            )
            || block.table.is_some();
        // The lines of what lies over a space are as wide as the space.
        let whole = clearing && !matches!(block.element.name.as_str(), "heading" | "raw");
        if !whole && block_box(self.props, block).overlay {
            return true;
        }
        clearing
            && !matches!(
                block
                    .style
                    .value(self.props, self.props.builtin("wrap-clear")),
                Some(Value::None)
            )
    }

    pub(super) fn block_inner(&mut self, block: &'a TextBlock) {
        let own = block.part.is_none();
        // A block layout clears below a `wrap` float, by the draft it
        // writes first; one inside another such block is cleared with it.
        if own
            && self.render.floats.open == 0
            && !self.note_style
            && !self.enclosing.iter().any(|b| {
                super::notes::is_margin_note(b)
                    || b.element.namespace.is_none() && b.element.name.as_str() == "footnote"
            })
            && self.clears_wraps(block)
            && !self.enclosing[..self.enclosing.len().saturating_sub(1)]
                .iter()
                .any(|outer| self.clears_wraps(outer))
        {
            let draft = self.drafts.len();
            self.render.floats.clearing.push((draft, block.location));
        }
        // The space `hidden` and `space` keep (SPEC §6.3).
        if let Some(space) = self
            .spaces
            .get(&(block.location, block.part.clone()))
            .copied()
        {
            if space.kind != SpaceKind::Measure {
                self.space(block, space.kind);
            }
            return;
        }
        if own && let Some(TableRole::Grid { .. }) = &block.table {
            // A table's corners are square in Word ([`super::rounded`]).
            let boxed =
                folio_core::layout::BlockBox::for_office(&block.style, self.props, block.span);
            if super::rounded::rounds(&boxed) {
                super::rounded::square(self, block);
            }
            if self.kept_with_more() {
                // The draft that marks the table, which it writes first.
                let index = self.drafts.len();
                self.render.floats.kept.insert(index, block.location);
            }
            // A float in a table's cell stays in the flow.
            self.render.floats.open += 1;
            super::tables::grid(self, block);
            self.render.floats.open -= 1;
            return;
        }
        // A render template's grids, rows and rules (SPEC §5.3).
        if !own && super::templates::part(self, block) {
            return;
        }
        // A component's own output for the instance, in place of its
        // content.
        if own && let Some(blocks) = self.exports.and_then(|e| e.get(&block.location)) {
            super::templates::export_blocks(self, blocks, block);
            return;
        }
        match self.mapping(&block.location) {
            Some(Mapping::Picture) if own => {
                super::templates::picture(self, block);
                return;
            }
            Some(Mapping::Placeholder) if own => {
                let provenance = self.id(block.span, block.location);
                let style = self.text_style(&block.style, &[]);
                self.drafts.push(Draft {
                    style,
                    format: ParagraphFormat::default(),
                    items: vec![Item::Inline(Inline::Run(Run::new(
                        &format!("[{}]", block.element),
                        provenance,
                    )))],
                });
                return;
            }
            _ => {}
        }
        // A float out of the flow, or beside it: its drafts become a text
        // box anchored where layout places it ([`finish`]). One inside a
        // float, a footnote or a margin note is part of what holds it.
        let float = match own && self.render.floats.open == 0 && !self.note_style {
            true => drawing::out_of_flow(self, block),
            false => None,
        };
        // A rounded block in a text box of its own, or, behind whose text
        // its corners are drawn, in a one-cell table that keeps its padding
        // ([`super::rounded`]); one with a template's header is that
        // template's table.
        if own && float.is_none() {
            if let Some(boxed) = self.boxes.remove(&block.location) {
                super::rounded::write(self, block, boxed);
                return;
            }
            if self.behind.contains(&block.location)
                && super::templates::template_header(block).is_none_or(|h| h.children.is_empty())
            {
                self.render.floats.open += 1;
                super::tables::framed(self, block, None);
                self.render.floats.open -= 1;
                return;
            }
            if !self.framing.contains(&block.location) && self.frames_apart(block) {
                self.framing.insert(block.location);
                let (outer, place) = (self.width, self.place);
                let table = self.tables.count();
                let indent = self.frame_box(block);
                // It is as wide as layout's box already.
                if indent.is_some() {
                    self.place = Default::default();
                }
                // What a table's cell keeps in it, a margin note too, whose
                // place Word would measure from the cell.
                self.render.floats.open += 1;
                super::tables::framed(self, block, None);
                self.render.floats.open -= 1;
                if let Some(indent) = indent {
                    super::tables::indent(self, table, indent);
                }
                (self.width, self.place) = (outer, place);
                return;
            }
        }
        let start = self.drafts.len();
        let hang = self.hang;
        let floor = self.frame_floor;
        if float.is_some() {
            self.render.floats.open += 1;
            self.frame_floor = self.enclosing.len().saturating_sub(1);
            // A text box cuts off what reaches past it.
            self.hang = Hang::Never;
        }
        // The generic export of a render template (SPEC §5.3), where it is
        // not the element's text, in place of what the block holds; a
        // float so written is anchored as any other. A dynamic element is its start
        // state, which shows all it holds.
        let exported = match own {
            true if self.shaped.contains(&block.location) => {
                self.dynamic(block);
                Some(super::templates::Exported::Picture)
            }
            true => super::templates::export(self, block),
            false => None,
        };
        let room = match exported {
            Some(_) => None,
            None => self.room_around(block),
        };
        if let Some((above, _)) = room {
            self.kept(above, true);
        }
        if own && super::framing::drawn(self, block) {
            super::framing::strut(self, block);
        }
        let content = self.drafts.len();
        // An outline or figure list as a `TOC` field (#108), where no
        // template, mapping or float writes it otherwise.
        // Its entries carry no comments: Word makes them again, and a
        // comment belongs on the heading or caption itself.
        if own && exported.is_none() && float.is_none() {
            let suspended = std::mem::replace(&mut self.comments.suspended, true);
            let contents = super::fields::contents(self, block);
            self.comments.suspended = suspended;
            if contents {
                if let Some((_, below)) = room {
                    self.keep_room(block, below);
                }
                return;
            }
        }
        let item = own && exported.is_none() && super::numbering::is_item(self, block);
        let place = self.place;
        // A list's items, and those whose markers hang, are placed by their
        // boxes.
        if item
            && block.element.namespace.is_some()
            && folio_core::layout::hanging(&block.style, self.props).is_none()
        {
            self.place.deeper();
        }
        let children = match exported {
            Some(_) => &[][..],
            None => &block.children[..],
        };
        // Content over the ruled lines of its space ([`super::overlay`]).
        let over = exported.is_none() && self.open_over(block, place);
        if over {
            self.answer(block);
        }
        // Where the child before began, and before it the block's content.
        let mut before = content;
        for (at, child) in children.iter().enumerate() {
            let first = self.drafts.len();
            match child {
                TextFlow::Paragraph(index) => self.indexed(*index),
                TextFlow::Block(child) => {
                    self.block(child);
                    if folio_core::layout::is_trailer(child, block.location, &children[..at])
                        && self.drafts.len() > first
                    {
                        let from = match child.location == block.location {
                            true => content,
                            false => before,
                        };
                        super::tables::keep_trailer(self, from, first);
                    }
                    if let Some(TextFlow::Block(above)) =
                        at.checked_sub(1).and_then(|b| children.get(b))
                    {
                        super::tables::take_closing(self, above, child, first);
                    }
                }
            }
            before = first;
        }
        self.place = place;
        // A display formula of the block, as Office Math (SPEC §8.3), or a
        // picture of its box where it is too large for Word's equations.
        // A picture of the element shows it already.
        if own
            && exported != Some(super::templates::Exported::Picture)
            && let Some(math) = self.formulas.display(block.location)
            && !super::tables::formula_item(self, math, block)
        {
            super::numbering::unmarked(self, math);
            self.display_gap(math.location);
            let first = self.drafts.len();
            self.display_math(math, block, false);
            self.display_over(math.location, first);
        }
        // A sized block's ruled lines after its content, or the box of one
        // with nothing to set (SPEC §6.3).
        // A picture of the element shows them already.
        if over {
            self.close_over(block, start);
        } else if match exported {
            None => true,
            Some(super::templates::Exported::Picture) => false,
            // In its table already ([`super::tables::framed`]).
            Some(super::templates::Exported::Table) => {
                !block_box(self.props, block).overlay || self.framing.contains(&block.location)
            }
        } {
            // What content over a space without lines leaves of it is the
            // room its `align-content` places around it.
            let boxed = block_box(self.props, block);
            match room {
                // Its lines stand below the room above them.
                Some(_) if boxed.overlay && boxed.rules.is_some() => {
                    self.sized(block, content, false);
                }
                Some(_) if boxed.overlay => {}
                _ => self.sized(block, start, false),
            }
        }
        if own && super::framing::drawn(self, block) {
            super::framing::foot(self, block);
        }
        if let Some((above, below)) = room {
            self.drop_edges(content, above > 0, below > 0);
            self.keep_room(block, below);
            self.join_room(block, start);
        }
        if let Some(kind) = float {
            self.render.floats.open -= 1;
            self.hang = hang;
            self.frame_floor = floor;
            let end = self.drafts.len();
            if end > start {
                let space =
                    |name: &str| match block.style.value(self.props, self.props.builtin(name)) {
                        Some(Value::Length(length)) => (*length).max(Abs::zero()),
                        _ => Abs::zero(),
                    };
                let space = (space("space-before"), space("space-after"));
                let provenance = self.id(block.span, block.location);
                self.render.floats.list.push(drawing::Float {
                    location: block.location,
                    provenance,
                    name: block.element.to_string(),
                    drafts: start..end,
                    kind,
                    space,
                    framed: drawing::has_frame(self.props, block),
                    look: None,
                });
            }
        }
    }

    /// Notes that the drafts written next are the answer space of `block`,
    /// which the text before it is kept with ([`keep_with_answers`]).
    fn answer(&mut self, block: &TextBlock) {
        let at = self.drafts.len();
        let floor = self.render.cells.last().copied().unwrap_or(0);
        let provenance = self.id(block.span, block.location);
        self.render.answers.push((at, floor, provenance));
    }

    /// The space a block keeps (SPEC §6.3): an answer space's ruled lines
    /// as paragraphs of their height with a rule below; else a space as
    /// tall as layout makes it, framed as an answer space's box is, and
    /// kept on one page unless `space-breakable` lets it break. A
    /// `hidden` block draws nothing.
    fn space(&mut self, block: &TextBlock, kind: SpaceKind) {
        match kind {
            SpaceKind::Sized => {
                self.answer(block);
            }
            SpaceKind::Hidden => {
                self.render.hidden.insert(self.drafts.len());
            }
            _ => {}
        }
        let provenance = self.id(block.span, block.location);
        if kind == SpaceKind::Sized && self.ruled_lines(block, true) {
            return;
        }
        let (borders, shading, frame) = match kind {
            SpaceKind::Sized => self.frame(block),
            _ => (None, None, 0),
        };
        super::templates::unframed(self, Some(block));
        let breakable = kind != SpaceKind::Sized || self.space_breakable(block);
        let mut flow = self.body_flow(self.framed_by(block, borders, shading));
        if kind == SpaceKind::Hidden
            && let Some(space) = self.space_under(block).map(|space| space.in_row)
        {
            // On a baseline grid, whole lines hold the leading too.
            let gridded = super::grid::gridded(self);
            let row = |of: Option<InRow>| {
                of.map(|of| InRow {
                    lead: if gridded { Abs::zero() } else { of.lead },
                    ..of
                })
            };
            flow = flow.map(|flow| flow.with_hidden((row(space.0), row(space.1))));
        }
        let framed = borders.is_some() || shading.is_some();
        let sides = self.place.sides(framed);
        // A box starts where layout sets it; what draws nothing, anywhere.
        let indent_start =
            (self.place.indent(borders.is_some(), shading.is_some())).filter(|_| framed);
        let style = self.styles.exact_paragraph(&self.defaults, flow, sides);
        // Its height is known once layout has laid the build out
        // ([`finish`]); the frame adds to it.
        super::grid::note(
            self,
            super::grid::Snap::new(
                super::grid::SnapKind::Block(folio_core::layout::GridAlign::Below),
                frame,
            ),
        );
        self.drafts.push(Draft {
            style,
            format: ParagraphFormat {
                keep_lines: (!breakable).then_some(true),
                borders,
                shading,
                indent_start,
                ..ParagraphFormat::default()
            },
            items: vec![Item::Space {
                location: block.location,
                part: block.part.clone(),
            }],
        });
        self.report_direct(
            "space-height",
            block,
            DirectReason::NoStyleEquivalent,
            provenance,
        );
    }

    /// Writes the ruled lines of a block with `rule-lines` (SPEC §6.3): a
    /// paragraph for each, `rule-spacing` high exactly, with its rule
    /// below, kept on one page unless `rule-breakable` lets a page break
    /// fall between them. Returns whether the block has any.
    /// An answer space's lines (`answer`) may also break with
    /// `space-breakable`, as layout lets them.
    fn ruled_lines(&mut self, block: &TextBlock, answer: bool) -> bool {
        let Some(rules) = block_box(self.props, block).rules else {
            return false;
        };
        let breakable = rules.breakable || answer && self.space_breakable(block);
        let first = self.drafts.len();
        self.empty_lines(block, rules.count as u32, breakable);
        // Their rules end where layout ends them. Over the lines of an
        // answer they stand under text, which has the same place as those
        // below it ([`super::overlay`]).
        if rules.stroke.is_some() {
            self.drawn_past.extend(first..self.drafts.len());
        }
        true
    }

    /// Whether the space of `block` may break across pages
    /// (`space-breakable`).
    pub(super) fn space_breakable(&self, block: &TextBlock) -> bool {
        let property = self.props.builtin("space-breakable");
        matches!(
            block.style.value(self.props, property),
            Some(Value::Bool(true))
        )
    }

    /// Writes `lines` empty ruled lines of `block`.
    pub(super) fn empty_lines(&mut self, block: &TextBlock, lines: u32, breakable: bool) {
        let Some(rules) = block_box(self.props, block).rules else {
            return;
        };
        let rule = rules.stroke.as_ref().map(stroke_border);
        // The frame shapes draw around the lines is their block's own, or
        // that of one around it.
        let drawn = super::framing::drawn(self, block);
        super::templates::unframed(self, drawn.then_some(block));
        let mut around = ParagraphFormat::default();
        let frame = match drawn {
            true => {
                around.borders = Some(super::framing::sides(self, block));
                self.framed_by(block, around.borders, None)
            }
            false => super::templates::frame(self, &mut around).filter(|f| f.borders.behind),
        };
        // They start where the text around them does (D-1924-1).
        let indent_start = self.place.indent(false, false);
        // Where nothing is above them, the first is taller by the border and
        // padding above it.
        let above = match drawn && super::framing::lines_alone(self, block) {
            true => twips(block_box(self.props, block).inset().top),
            false => 0,
        };
        if drawn {
            let first = self.drafts.len();
            (self.lined).insert(block.location, first..first + lines as usize);
        }
        let line = twips(rules.spacing).clamp(20, MAX_LINE);
        let provenance = self.id(block.span, block.location);
        for i in 0..lines {
            let last = i + 1 == lines;
            let line = match i {
                0 => (line + above).min(MAX_LINE),
                _ => line,
            };
            let flow = self.body_flow(frame.clone());
            // A footnote's are in none of the body's stories.
            let story = flow
                .as_ref()
                .map_or((usize::MAX, None), styles::Flow::story);
            let shifted = self.shifted.entry(story).or_insert(true);
            *shifted = !*shifted;
            let shifted = *shifted;
            let sides = self.place.sides(false);
            let style = self.styles.exact_paragraph(&self.defaults, flow, sides);
            super::grid::note(
                self,
                super::grid::Snap::new(
                    match last {
                        true => super::grid::SnapKind::Block(folio_core::layout::GridAlign::Below),
                        false => super::grid::SnapKind::Part,
                    },
                    line,
                ),
            );
            // Every other line ends a little earlier: Word joins paragraphs
            // of the same rule and indents, and draws the rule between two
            // of them above the lower one, at the top of the next page or
            // below the space between two blocks (measured, #1893).
            if shifted {
                self.apart.push(self.drafts.len());
            }
            self.drafts.push(Draft {
                style,
                format: ParagraphFormat {
                    keep_next: (!breakable && !last).then_some(true),
                    line_exact: Some(above_rule(line, 1, rule)),
                    border_bottom: rule.map(folio_ooxml::docx::Rule::new),
                    indent_start,
                    ..ParagraphFormat::default()
                },
                items: Vec::new(),
            });
        }
        self.report_direct(
            "rule-lines",
            block,
            DirectReason::NoStyleEquivalent,
            provenance,
        );
    }

    /// A block's frame ([`frame_of`]), without a fill Word would hide a
    /// backdrop's group with.
    fn frame(&self, block: &TextBlock) -> (Option<ParagraphBorders>, Option<Option<Rgb>>, u32) {
        // A table's cell draws its own borders, fill and padding (#1813).
        // One outside a table is a block like any other.
        if self.grid_cell.is_some_and(|cell| std::ptr::eq(cell, block)) {
            return (None, None, 0);
        }
        let (borders, shading, added) = frame_of(self.props, block);
        // An anchored background is at the back of its own group, which
        // Word draws below shading.
        let anchored = block.part.is_none() && self.backgrounds.contains(&block.location);
        (borders, shading.filter(|_| !anchored), added)
    }

    /// What a sized block (SPEC §6.3) adds after the drafts it wrote from
    /// `start`: its ruled lines; or, where it wrote nothing, an empty box
    /// of its `min-height`, framed as its box is, unless a `table` it stands
    /// in is its frame.
    pub(super) fn sized(&mut self, block: &TextBlock, start: usize, table: bool) {
        let props = self.props;
        let boxed = block_box(props, block);
        let content = self.drafts.len() > start;
        // What layout leaves empty of the space that content lies over.
        let space = match boxed.overlay && boxed.rules.is_none() {
            true => self.space_under(block).map(|s| s.height),
            false => None,
        };
        // What stands over ruled lines is set without them where layout
        // has no lines of its own for it.
        if boxed.overlay && boxed.rules.is_some() && content {
            let at = self.id(block.span, block.location);
            self.omitted.push(folio_ooxml::docx::Omitted {
                property: "rule-lines".into(),
                element: block.element.to_string(),
                at: Some(at),
            });
            return;
        }
        if boxed.overlay && !content && boxed.rules.is_some() {
            self.answer(block);
        }
        if self.ruled_lines(block, boxed.overlay) || content && space.is_none() {
            return;
        }
        // A rounded box, and one written as a table, is drawn around its
        // content.
        let drawn = table
            || self.framing.contains(&block.location)
            || self.behind.contains(&block.location);
        let height = match space {
            Some(left) if content => left + super::overlay::edge_space(props, block),
            Some(space) => space,
            None => boxed.min_height,
        };
        // What rounding leaves below content is no space.
        let rest = match content {
            true => height.to_pt() >= 1.0,
            false => height > Abs::zero(),
        };
        if !rest && !content {
            return;
        }
        if boxed.overlay && !content {
            self.answer(block);
        }
        let (mut borders, mut shading, frame) = match table || drawn && content {
            true => (None, None, 0),
            false => self.frame(block),
        };
        let provenance = self.id(block.span, block.location);
        // No taller than the page, as layout sets it, or, where it may
        // break, in slices of `rule-spacing` as layout divides it, of which
        // there are a thousand at most.
        let breakable = (space.is_some() || boxed.overlay) && self.space_breakable(block);
        // Not clamped as `twips` clamps, since it may take several pages.
        let mut left = (height.to_pt() * 20.0)
            .round()
            .clamp(20.0, f64::from(u32::MAX)) as u32;
        let page = self.page.text_height().saturating_sub(frame);
        let slice = match block.style.value(props, props.builtin("rule-spacing")) {
            Some(Value::Length(l)) if breakable => twips(*l).max(left / 1000).min(page),
            _ => page,
        }
        .clamp(20, MAX_LINE);
        if content {
            let body = self.body_drafts(start);
            let framed = super::overlay::join(&mut self.drafts, &body, rest, borders, shading);
            if !breakable {
                super::tables::keep_with_next(self, &body, rest);
            }
            if !framed {
                // The rest of the space is no box of its own.
                let missing = [
                    ("border", borders.take().is_some()),
                    ("background", shading.take().flatten().is_some()),
                ];
                for (property, _) in missing.into_iter().filter(|(_, m)| *m) {
                    self.omitted.push(folio_ooxml::docx::Omitted {
                        property: property.into(),
                        element: block.element.to_string(),
                        at: Some(provenance),
                    });
                }
            }
            if !rest {
                if framed && let Some(&last) = body.last() {
                    super::grid::grow(self, last, frame);
                }
                return;
            }
        }
        super::templates::unframed(self, Some(block));
        // What stands above an empty box that a table keeps apart from it
        // has no frame.
        let frame = if borders.is_some() || !content {
            frame
        } else {
            0
        };
        let indent_start = (self.place.indent(borders.is_some(), shading.is_some()))
            .filter(|_| borders.is_some() || shading.is_some());
        loop {
            let line = left.min(slice);
            left -= line;
            let last = !breakable || left < 20;
            let flow = self.body_flow(self.framed_by(block, borders, shading));
            let sides = self.place.sides(borders.is_some() || shading.is_some());
            let style = self.styles.exact_paragraph(&self.defaults, flow, sides);
            super::grid::note(
                self,
                super::grid::Snap::new(
                    match last {
                        true => super::grid::SnapKind::Block(folio_core::layout::GridAlign::Below),
                        false => super::grid::SnapKind::Part,
                    },
                    // Word draws one frame around them all.
                    if last { line + frame } else { line },
                ),
            );
            self.drafts.push(Draft {
                style,
                format: ParagraphFormat {
                    line_exact: Some(line),
                    borders,
                    shading,
                    indent_start,
                    ..ParagraphFormat::default()
                },
                items: Vec::new(),
            });
            if last {
                break;
            }
        }
        self.report_direct(
            match space.is_some() {
                true => "space-height",
                false => "min-height",
            },
            block,
            DirectReason::NoStyleEquivalent,
            provenance,
        );
    }

    /// The box layout gives a block on its page, with the room it keeps
    /// around its content, where its `align-content` moves that in a
    /// `min-height` (SPEC §7.2); `None` where it stays at the top or a page
    /// break divides the block.
    pub(super) fn aligned_box(&self, block: &TextBlock) -> Option<(&'a Fragment, &'a Room)> {
        // A cell's content stands in its row as Word's own setting says.
        if matches!(block.table, Some(TableRole::Cell(_))) {
            return None;
        }
        let boxed = block_box(self.props, block);
        // Content over a space has the space's height for one.
        if boxed.min_height <= Abs::zero() && !boxed.overlay
            || boxed.align_content == AlignContent::Start
        {
            return None;
        }
        // The last layout pass of the page-number fixpoint, which lays the
        // build out for measurement (SPEC §2.3).
        let settled = folio_core::pipeline::settle(self.db, self.build).clone();
        let pass = self.build.pass_of(self.db, settled);
        let pages = folio_core::layout::pages(self.db, pass).as_ref()?;
        let room = (pages.rooms.iter())
            .find(|room| room.location == block.location && room.part == block.part)?;
        let (laid, count) = super::rounded::laid(pages, block.location)?;
        (count <= 1).then_some((laid, room))
    }

    /// The space above and below the content of a block taller than it
    /// whose `align-content` moves it ([`Self::aligned_box`]), as Folio's
    /// layout sets it, in twentieths of a point.
    pub(super) fn room_around(&self, block: &TextBlock) -> Option<(u32, u32)> {
        let (_, room) = self.aligned_box(block)?;
        let (above, below) = (twips(room.above), twips(room.below));
        (above > 0 || below > 0).then_some((above, below))
    }

    /// Whether a block goes to Word as an object that layout's box is not
    /// written around: a table, a component's own output or a placeholder,
    /// whose room is kept outside it.
    fn written_whole(&self, block: &TextBlock) -> bool {
        block.part.is_none()
            && !self
                .spaces
                .contains_key(&(block.location, block.part.clone()))
            && (matches!(block.table, Some(TableRole::Grid { .. }))
                || self
                    .exports
                    .is_some_and(|e| e.get(&block.location).is_some())
                || matches!(self.mapping(&block.location), Some(Mapping::Placeholder)))
    }

    /// Writes an empty paragraph `height` tall, in the frame written now,
    /// kept with what follows it where `with_next`.
    fn kept(&mut self, height: u32, with_next: bool) {
        if height == 0 {
            return;
        }
        let line = height.clamp(20, MAX_LINE);
        let mut format = ParagraphFormat {
            line_exact: Some(line),
            keep_next: with_next.then_some(true),
            ..ParagraphFormat::default()
        };
        let frame = super::templates::frame(self, &mut format);
        let sides = self.place.sides(frame.is_some());
        let flow = self.body_flow(frame);
        let style = self.styles.exact_paragraph(&self.defaults, flow, sides);
        super::grid::note(
            self,
            super::grid::Snap::new(super::grid::SnapKind::Part, line),
        );
        self.drafts.push(Draft {
            style,
            format,
            items: Vec::new(),
        });
    }

    /// Drops the space before the first paragraph written from draft
    /// `first` on and after the last, as layout does at the edges of an
    /// aligned block's content; the last in the flow, not a note's or a
    /// float's.
    pub(super) fn drop_edges(&mut self, first: usize, before: bool, after: bool) {
        let floats = &self.render.floats.list;
        let last = (first..self.drafts.len()).rev().find(|draft| {
            !self.notes.holds(*draft) && !floats.iter().any(|f| f.drafts.contains(draft))
        });
        if before && let Some(draft) = self.drafts.get_mut(first) {
            draft.format.space_before = Some(0);
        }
        if after && let Some(last) = last {
            self.drafts[last].format.space_after = Some(0);
        }
    }

    /// Keeps the space `below` the content of an aligned block, after what
    /// it holds; that above is written before it. Both are exactly sized
    /// empty paragraphs, as Word would take the larger of a paragraph's
    /// space and the space beside it, and drop it at the top of a page.
    fn keep_room(&mut self, block: &TextBlock, below: u32) {
        let with_next = matches!(
            (block.style).value(self.props, self.props.builtin("keep-with-next")),
            Some(Value::Bool(true))
        );
        self.kept(below, with_next);
        let provenance = self.id(block.span, block.location);
        self.report_direct("align-content", block, DirectReason::FixedPlace, provenance);
    }

    /// Frames the content of `block` and the room around it, the drafts
    /// from `start` on, as one where it lies over a space without lines
    /// (`display: overlay`, SPEC §6.3), and keeps it whole unless the space
    /// may break.
    fn join_room(&mut self, block: &TextBlock, start: usize) {
        let boxed = block_box(self.props, block);
        if !boxed.overlay || boxed.rules.is_some() {
            return;
        }
        let body = self.body_drafts(start);
        let drawn = self.framing.contains(&block.location) || self.behind.contains(&block.location);
        if !drawn {
            let (borders, shading, _) = self.frame(block);
            super::overlay::join(&mut self.drafts, &body, false, borders, shading);
        }
        if !self.space_breakable(block) {
            super::tables::keep_with_next(self, &body, false);
        }
    }

    /// Notes direct formatting of a property on a block's element.
    pub(super) fn report_direct(
        &mut self,
        property: &str,
        block: &TextBlock,
        reason: DirectReason,
        at: ProvenanceId,
    ) {
        self.direct.push(folio_ooxml::docx::Direct {
            property: property.to_owned(),
            element: block.element.to_string(),
            reason,
            at,
        });
    }

    /// Has Word break no word of the paragraph of the text stage at
    /// `index`, written next as `noted` says, where it is in a cell of a
    /// grid and Folio's lines break none (D-1894-1): cells are narrow, and
    /// Word's lines in one, a little wider or shorter than Folio's, would
    /// often end inside a word. Where Word hangs a number that Folio's
    /// lines hold (`hung`), as a part's of an exam, they are not the lines
    /// of the PDF, and what they break says nothing.
    fn whole_words(
        &mut self,
        index: Option<usize>,
        hung: bool,
        mut noted: Option<Noted>,
    ) -> Option<Noted> {
        let cell = |b: &&TextBlock| matches!(b.table, Some(TableRole::Cell(_)));
        if let (Some(index), Some((_, _, _, styles::Within::Body(flow)))) = (index, &mut noted)
            && flow.hyphenate
            && self.enclosing.iter().any(cell)
            && let Some(layout) = super::grid::lines(self).and_then(|l| l.paragraphs.get(index))
        {
            flow.hyphenate = !hung && layout.lines.iter().any(|line| line.hyphen);
        }
        noted
    }

    /// The style of the paragraphs written now: the source of the nearest
    /// enclosing block that gives one, else `Normal` (D-988-1), with the
    /// paragraph's signature, the source of the nearest exported block
    /// around that one and, in the body, the blocks around it; and the
    /// fields content overrides around it set. `at` is the paragraph's index
    /// among those laid out, where it is one.
    fn style_of(
        &mut self,
        paragraph: &CollectedParagraph,
        at: Option<usize>,
    ) -> (Option<Noted>, Mask) {
        let grows = self.grows(paragraph, at);
        self.style_for(&paragraph.style, Holds::Text { grows })
    }

    /// Whether a paragraph, laid out as the `at`th, with what runs in to it,
    /// holds a
    /// formula, a picture or text larger than its own, whose top Word cuts
    /// off in an exact line and whose line grows in Folio (#2052).
    pub(super) fn grows(&self, paragraph: &CollectedParagraph, at: Option<usize>) -> bool {
        let own = styles::font_size(self.props, &paragraph.style);
        let line = folio_core::layout::text_line_box(self.faces, &paragraph.style, self.props);
        let above = line.height() * styles::EXACT_BASELINE;
        let below = line.height() - above;
        // Raised text counts by its capitals, as in Folio.
        let tall = |style: &ComputedStyle| {
            let (up, down) = folio_core::layout::shifted_reach(self.faces, style, self.props);
            styles::font_size(self.props, style) > own || up > above || down > below
        };
        let grows = |of: &CollectedParagraph| {
            let segments = of.paragraph.segments.iter().zip(&of.segments);
            let larger = segments.clone().any(|(s, style)| {
                matches!(s.kind, folio_text::SegmentKind::Text { .. }) && tall(&style.style)
            });
            let hidden =
                |at: usize| (segments.clone()).any(|(s, _)| s.range.contains(&at) && s.is_hidden());
            // A quantity alone is written as text.
            let text = |object: &folio_core::text::TextObject| {
                let mut style = segments.clone();
                if style.any(|(s, style)| s.range.contains(&object.at) && tall(&style.style)) {
                    return false;
                }
                let math = object
                    .math
                    .map(|m| &self.collected.maths[m.formula].formula);
                math.is_some_and(|formula| lone_quantity(formula).is_some())
            };
            larger || (of.objects.iter()).any(|object| !hidden(object.at) && !text(object))
        };
        let parts = at.map(|at| self.run_ins.parts_of(at));
        grows(paragraph)
            || (parts.into_iter().flatten()).any(|(at, _)| grows(&self.collected.paragraphs[at]))
    }

    /// The room a larger marker that starts a paragraph lacks in Word's line
    /// ([`styles::TextLine::marker_room`]); none on a baseline grid, whose
    /// lines are exact. `label` says whether Word draws the marker as the
    /// label of a list, not as text.
    fn marker_room(&self, paragraph: &CollectedParagraph, label: bool) -> Option<(u32, u32)> {
        let first = paragraph.segments.first()?;
        let size = |style: &ComputedStyle| styles::font_size(self.props, style);
        if size(&first.style) <= size(&paragraph.style) || super::grid::gridded(self) {
            return None;
        }
        let resolution = folio_core::pipeline::resolution(self.db, self.build)?;
        // A marker alone stands beside a display, in a row as high as that.
        let text = paragraph.paragraph.text.trim_end();
        let marked = self.enclosing.iter().any(|block| {
            let marker = resolution.marker(block.location);
            let after = marker.and_then(|m| text.strip_prefix(m.text.trim_end()));
            after.is_some_and(|after| !after.is_empty())
        });
        let line = |style| styles::line_height(self.props, style, self.faces);
        marked.then(|| line(&paragraph.style).marker_room(line(&first.style), label))
    }

    /// The style of a paragraph in the computed style `style`, written now,
    /// as [`Self::style_of`] gives a paragraph's; `holds` says what its
    /// lines are of.
    fn style_for(&mut self, style: &ComputedStyle, holds: Holds) -> (Option<Noted>, Mask) {
        let around = super::run_in::around(&self.enclosing);
        let mut mask = around
            .iter()
            .filter_map(|b| self.masks.get(&b.location))
            .fold(0, |m, f| m | f);
        let (props, refs) = (self.props, &self.refs);
        let mut run = styles::run_format(props, style, refs);
        // Its lines as high as Folio sets them, or at least so.
        let mut height = styles::line_height(props, style, self.faces);
        let mut alone = None;
        if holds != (Holds::Text { grows: false }) {
            alone = height.exact().then_some(height.lines());
            height = height.growing();
        }
        let line = Some(height.lines());
        let first_line = match holds {
            Holds::Text { .. } => styles::first_line(props, style),
            Holds::Formula(_) | Holds::Other => None,
        };
        if self.note_style {
            let source = StyleSource::Builtin(folio_ooxml::docx::BuiltinStyle::FootnoteText);
            let (start, end) = self.place.sides(false);
            let (within, line) = self.in_note(style, holds, height);
            let format = ParagraphFormat {
                line,
                first_line,
                indent_start: Some(start),
                indent_end: Some(end),
                ..ParagraphFormat::default()
            };
            let signature = Signature::new(&run, &format, &self.defaults);
            return (Some((source, signature, None, within)), mask);
        }
        // A trailer below a heading is no heading, for Word's outline to
        // list (D-2054-1).
        let trailed = |heading: &TextBlock| {
            heading.part.is_none()
                && self.headings.contains_key(&heading.location)
                && around.iter().any(|b| {
                    b.location == heading.location
                        && (b.part.as_ref())
                            .is_some_and(|p| p.as_str() == folio_core::style::TRAILER_PART)
                })
        };
        let found = around.iter().enumerate().rev().find_map(|(i, block)| {
            if trailed(block) {
                return None;
            }
            styles::block_style(props, block, &self.headings).map(|s| (s, *block, i))
        });
        // Alignment is inherited: the innermost block's is the paragraph's.
        let mut format = ParagraphFormat {
            align: self
                .enclosing
                .last()
                .and_then(|b| styles::paragraph_format(props, &b.style).align),
            line,
            first_line,
            ..ParagraphFormat::default()
        };
        // The frame and fill of a template of block properties only
        // (SPEC §5.3).
        let frame = super::templates::frame(self, &mut format);
        // The padding around it (D-1752-1), up to its frame.
        let (start, end) = self.place.sides(frame.is_some());
        format.indent_start = Some(start);
        format.indent_end = Some(end);
        if frame.is_some()
            && self.place.end_in_frame().to_pt() > 0.5
            && let Some(block) = self.enclosing.last().copied()
            && self.reported_boxes.insert((block.span, block.location))
        {
            let at = self.id(block.span, block.location);
            self.omitted.push(folio_ooxml::docx::Omitted {
                property: "padding-end".into(),
                element: block.element.to_string(),
                at: Some(at),
            });
        }
        // Word leaves what a frame's first line has beyond its text out of
        // the frame, unless the lines are a multiple of the font's single
        // spacing (D-1763-1). Lines over ruled ones and on a baseline grid
        // are exact.
        let free = self.over.is_empty() && !super::grid::gridded(self);
        if free && height.exact() && format.shading.flatten().is_some() {
            let tails = styles::tails(props, style, self.faces);
            (height, run.position) = height.shaded(tails);
        }
        let (lines, extra) = match holds {
            Holds::Text { .. } if free => (styles::Lines::Text(height.multiple()), height.extra()),
            Holds::Formula(reach) if free => {
                // At least as high as Folio's text, Word would leave what
                // the line has beyond a low formula above it (D-1780-1).
                format.line = Some(folio_ooxml::docx::LineHeight::Multiple(240));
                let formula = styles::FormulaLine::new(props, style, height, reach);
                (styles::Lines::Formula(formula), 0)
            }
            _ => (styles::Lines::Other, 0),
        };
        if extra > 0
            && frame.is_some()
            && let Some(multiple) = height.multiple()
        {
            format.line = Some(multiple);
            // Of a frame an override makes, the lines are direct too.
            mask = styles::with_frame_lines(mask);
        }
        let Some((source, block, above)) = found else {
            let flow = self
                .flow(None, frame)
                .with_lines(lines, matches!(holds, Holds::Text { .. }), extra)
                .with_least(line)
                .with_dropped(height.dropped().filter(|_| free))
                .with_alone(alone);
            let normal = StyleSource::Builtin(folio_ooxml::docx::BuiltinStyle::Normal);
            let signature = Signature::new(&run, &format, &self.defaults);
            let within = styles::Within::Body(Box::new(flow));
            return (Some((normal, signature, None, within)), mask);
        };
        let ancestor = around[..above].iter().rev().find_map(|outer| {
            styles::block_style(props, outer, &self.headings).filter(|s| *s != source)
        });
        // A heading is a level of the outline whatever its style is named,
        // so that Word's navigation pane and contents read it.
        let heading = block.part.is_none()
            && block.element.namespace.is_none()
            && block.element.name.as_str() == "heading";
        match &source {
            StyleSource::Builtin(folio_ooxml::docx::BuiltinStyle::Heading(level)) => {
                format.outline_level = Some((*level).clamp(1, 9) - 1);
            }
            _ if heading => {
                let level = self.headings.get(&block.location).copied().unwrap_or(1);
                format.outline_level = Some(level.clamp(1, 9) - 1);
            }
            _ => {}
        }
        // What a `TOC \o` field would collect (#108).
        super::fields::note_outline(self, block.location, format.outline_level);
        let signature = Signature::new(&run, &format, &self.defaults);
        let at = self.enclosing.iter().rposition(|b| std::ptr::eq(*b, block));
        let flow = self
            .flow(at, frame)
            .with_lines(lines, matches!(holds, Holds::Text { .. }), extra)
            .with_least(line)
            .with_dropped(height.dropped().filter(|_| free))
            .with_alone(alone);
        let within = styles::Within::Body(Box::new(flow));
        (Some((source, signature, ancestor, within)), mask)
    }

    /// Where a paragraph written now in a footnote, whose lines are of what
    /// `holds` says in the computed style `style` and as high as `height`
    /// where of text, stands among those around it, and its lines: a display
    /// formula's as in the body, but where it starts the note, whose mark
    /// makes it one of the line.
    fn in_note(
        &self,
        style: &ComputedStyle,
        holds: Holds,
        height: styles::TextLine,
    ) -> (styles::Within, Option<folio_ooxml::docx::LineHeight>) {
        let text = Some(height.lines());
        let note = self
            .enclosing
            .iter()
            .rfind(|b| super::notes::is_footnote(b) || super::notes::is_margin_note(b));
        let (Some(note), Some(block)) = (note, self.enclosing.last()) else {
            return (styles::Within::Note(None), text);
        };
        let place = (note.location, self.cell.1);
        let starts = !self.styles.goes_on(place);
        let free = self.over.is_empty() && !super::grid::gridded(self);
        let lines = match holds {
            Holds::Text { .. } if free => styles::Lines::Text(None),
            Holds::Formula(reach) if free && !starts => {
                styles::Lines::Formula(styles::FormulaLine::new(self.props, style, height, reach))
            }
            _ => styles::Lines::Other,
        };
        // What starts the note is beside another display all the same.
        let under = match holds {
            Holds::Formula(reach) if free => {
                styles::FormulaLine::new(self.props, style, height, reach).under()
            }
            _ => None,
        };
        let line = match lines {
            styles::Lines::Formula(_) => Some(folio_ooxml::docx::LineHeight::Multiple(240)),
            _ => text,
        };
        let within = styles::InNote {
            place,
            block: (block.location, block.part.clone()),
            lines,
            under,
            half: height.extra() / 2,
        };
        (styles::Within::Note(Some(within)), line)
    }

    /// The blocks around what is written now, of which the one at
    /// `source` in [`Cx::enclosing`] gives its style.
    fn flow(&self, source: Option<usize>, frame: Option<styles::Framed>) -> styles::Flow {
        let mut flow = styles::flow(self.props, &self.enclosing, source, self.cell, frame);
        flow.boxed = self.notes.boxing();
        let float = (self.frame_floor > 0).then(|| self.enclosing.get(self.frame_floor));
        flow.out_of_flow(float.flatten().copied())
    }

    /// The frame of `block`, written now, as its `borders` and `shading`
    /// give it directly.
    fn framed_by(
        &self,
        block: &TextBlock,
        borders: Option<ParagraphBorders>,
        shading: Option<Option<Rgb>>,
    ) -> Option<styles::Framed> {
        let at = (self.enclosing.iter()).rposition(|b| std::ptr::eq(*b, block))?;
        super::templates::framed(self, at, borders.unwrap_or_default(), shading.flatten())
    }

    /// The blocks around what is written now in the body, or none in a
    /// footnote, whose paragraphs are outside the body's flow.
    pub(super) fn body_flow(&self, frame: Option<styles::Framed>) -> Option<styles::Flow> {
        (!self.note_style).then(|| self.flow(None, frame))
    }

    /// Starts a Word table cell, whose blocks are those `enclosing` gets
    /// from now on and the spaces at whose edges meet what is around them
    /// as `edges` says, and returns the cell it is in, for
    /// [`Self::leave_cell`].
    pub(super) fn enter_cell(&mut self, edges: styles::CellEdges) -> Around {
        self.cells += 1;
        self.render.cells.push(self.drafts.len());
        let cell = (self.enclosing.len(), self.cells, edges);
        (
            std::mem::replace(&mut self.cell, cell),
            std::mem::replace(&mut self.hang, Hang::Never),
        )
    }

    /// Ends a Word table cell, back in the cell `around`.
    pub(super) fn leave_cell(&mut self, around: Around) {
        self.render.cells.pop();
        (self.cell, self.hang) = around;
    }

    /// Notes where a table starts, and returns the id of its mark's
    /// draft: the table takes the page break and spaces of the blocks
    /// around it by its place in them.
    pub(super) fn table_mark(&mut self) -> String {
        let flow = self.body_flow(None);
        self.styles.table_mark(&self.defaults, flow)
    }

    /// [`Self::table_mark`] for the table of a display that starts a list
    /// item, in the block `block`.
    pub(super) fn item_mark(&mut self, block: &TextBlock) -> String {
        // Its marker reaches as far as its text.
        let row = self.in_row(block, (Abs::pt(f64::MAX), Abs::pt(f64::MAX)));
        let flow = self.body_flow(None).map(|flow| flow.with_display(row));
        self.styles.table_mark(&self.defaults, flow)
    }

    /// What Folio sets above and below the display of `block` beside another,
    /// where it reaches as far as `reach` says.
    fn in_row(&self, block: &TextBlock, reach: (Abs, Abs)) -> (InRow, InRow) {
        let fonts = folio_core::fonts::fonts(self.db, self.build.project(self.db));
        folio_core::layout::in_row(fonts, &block.style, self.props, reach)
    }

    /// Notes a paragraph that is written in the style `style_for` gave,
    /// and returns the id its draft takes.
    fn note_paragraph(&mut self, noted: Option<Noted>, mask: Mask) -> String {
        match noted {
            Some((source, signature, ancestor, within)) => self
                .styles
                .written(source, signature, mask, ancestor, within),
            None => "Normal".into(),
        }
    }

    /// The id of the style a paragraph written now in text of the computed
    /// style `style` takes, as a paragraph of the text stage would: for
    /// content that is not the text stage's, such as a picture of an
    /// element (#983).
    pub(super) fn paragraph_style(&mut self, style: &ComputedStyle) -> String {
        if self.plain.is_some() {
            return super::plain::style(self, style, &[]);
        }
        let (noted, mask) = self.style_for(style, Holds::Other);
        self.note_paragraph(noted, mask)
    }

    /// The style of a paragraph that shows the whole box of the block
    /// written now, whose own padding is in the picture.
    pub(super) fn box_style(&mut self, style: &ComputedStyle) -> String {
        let place = self.place;
        self.place = place.around();
        let style = match self.plain.is_some() {
            true => super::plain::style(self, style, &[]),
            false => self.paragraph_style(style),
        };
        self.place = place;
        style
    }

    /// The same for a paragraph with lines of text that holds `items`, such
    /// as those of a component's output.
    pub(super) fn text_style(&mut self, style: &ComputedStyle, items: &[Item]) -> String {
        if self.plain.is_some() {
            return super::plain::style(self, style, items);
        }
        let grows = grows_lines(items);
        let (noted, mask) = self.style_for(style, Holds::Text { grows });
        self.note_paragraph(noted, mask)
    }

    /// The indent of such a paragraph where it is written now, in twentieths
    /// of a point, from its frame where its style has one.
    pub(super) fn text_indent(&mut self, style: &ComputedStyle) -> i32 {
        let (noted, _) = self.style_for(style, Holds::Text { grows: false });
        let (bordered, framed) = framed(noted.as_ref());
        self.place.indent(bordered, framed).unwrap_or(0)
    }

    /// Writes a paragraph of the text stage, then the footnotes anchored
    /// in it.
    pub(super) fn paragraph(&mut self, paragraph: &'a CollectedParagraph) {
        let at = self.paragraph_at.take();
        let (mut noted, mask) = self.style_of(paragraph, at);
        let place = self.place;
        let (bordered, framed) = framed(noted.as_ref());
        let mut format = ParagraphFormat {
            indent_start: place.indent(bordered, framed),
            ..ParagraphFormat::default()
        };
        // Answer lines are borders too, which Word draws as frames.
        let mut pieces = self.pieces(paragraph);
        let framed = framed || pieces.is_some();
        // A list item's marker is its numbering, a figure's number a field.
        let start = super::numbering::start(self, paragraph, &mut format, framed);
        let label = start.skip > 0 && start.field.is_none();
        if let Some((_, _, _, styles::Within::Body(flow))) = &mut noted
            && let Some(room) = self.marker_room(paragraph, label)
        {
            flow.with_marker(room);
        }
        // Markers that hang (SPEC §4.5): the text starts where Folio's
        // layout starts it in its list, and the first line the gutter
        // before it, where Word sets the label and the tab after it.
        if let Some(hang) = paragraph.hang
            && !self.note_style
        {
            let gutter = twips(hang.gutter) as i32;
            format.indent_start = Some(format.indent_start.unwrap_or(0).max(gutter));
            format.hanging = Some(gutter);
        }
        // A number wider than its gutter has gone past the text's place,
        // where Word would take the tab after it to the next default stop:
        // one where the number and its space end (D-1751-1). One whose space
        // alone is past it ends before the text's place, where Word goes:
        // a stop after that would hold the tab to an item's marks.
        if let Some(gutter) = format.hanging.filter(|_| start.numbered)
            && let Some((index, end)) = (match start.lead {
                Some(lead) => Some((lead, self.collected.paragraphs[lead].paragraph.text.len())),
                None => at.filter(|_| start.skip > 0).map(|at| (at, start.skip)),
            })
            && let number = self.collected.paragraphs[index].paragraph.text[..end].trim_end()
            && (self.marker_width(index, number.len())).is_some_and(|width| width >= gutter)
            && let Some(width) = self.marker_width(index, end)
            && width > gutter
        {
            format.text_tab = Some(format.indent_start.unwrap_or(0) - gutter + width);
        }
        // Before the tab that only brings a label in from a frame's edge.
        let hung = start.skip > 0 && paragraph.hang.is_none() && format.hanging.is_some();
        if start.tabbed {
            place.hang(&mut format);
        }
        let first = match format.hanging {
            Some(gutter) => -gutter,
            None => (noted.as_ref())
                .and_then(|(_, signature, ..)| signature.paragraph.first_line)
                .unwrap_or(0),
        };
        // Of a paragraph for each of its lines, only the first is set so.
        if pieces.is_some() && first != 0 && format.hanging.is_none() {
            format.first_line = Some(first);
        }
        // Text further in than its frame, such as the second paragraph of
        // a list item, starts at the frame's edge too; what goes on after a
        // run-in element does not start the line.
        let tabs = match framed && !start.numbered && !self.note_style && !self.run_ins.continues {
            true => place.lead(&mut format, first),
            false => 0,
        };
        if let (Some(pieces), Some((_, signature, _, _))) = (&mut pieces, &noted) {
            pieces.whole = signature.paragraph.outline_level.is_some();
        }
        let context = RunContext {
            paragraph,
            mask,
            exported: noted.is_some(),
            start: &start,
            pieces: pieces.as_ref(),
        };
        let mut items = self.runs(&context, &mut format);
        if paragraph.hung_from.is_some()
            && let Some(tab) = format.end_tab
        {
            // Word's right indent moves a frame, and lines set by their
            // end, with it; a narrowed block's ends where its box does.
            let plain = noted.as_ref().is_none_or(|(_, signature, ..)| {
                signature.paragraph.borders.unwrap_or_default() == ParagraphBorders::default()
                    && signature.paragraph.shading.flatten().is_none()
                    && !matches!(signature.paragraph.align, Some(Align::Center | Align::End))
            });
            let mut inside = self.enclosing.iter().skip(self.cell.0);
            let place = match plain && !inside.any(|b| self.narrowed(b)) {
                true => self.hanging(),
                false => Hang::Never,
            };
            self.hang(at, tab, place, &mut format);
        }
        // A list item's paragraph is written, its label all it shows.
        let written = !items.is_empty() || start.numbered;
        // References as fields, and the bookmarks they name (#108).
        if written {
            super::fields::paragraph(self, paragraph, &start, &mut items);
            if tabs > 0 {
                let at = self.id(paragraph.span, paragraph.location);
                let tabs = Run::new(&"\t".repeat(tabs), at);
                items.insert(0, Item::Inline(Inline::Run(tabs)));
            }
        }
        // Only a paragraph that is written counts towards its styles.
        // A heading's numbering stays its own: an unnumbered heading among
        // numbered ones keeps their style.
        let item = noted
            .as_ref()
            .is_some_and(|(_, signature, _, _)| signature.paragraph.outline_level.is_none());
        let noted = self.whole_words(at, hung, noted);
        let style = match !written {
            false => self.note_paragraph(noted, mask),
            true => "Normal".into(),
        };
        if written
            && item
            && let Some(reference) = format.numbering
        {
            self.styles.numbered_last(reference.level);
        }
        if written {
            self.run_ins.styled(&style, mask);
        }
        let provenance = self.id(paragraph.span, paragraph.location);
        // Only what is written is reported.
        if written && let Some(block) = self.enclosing.last().copied() {
            if format.indent_start.is_some() {
                self.report_direct(
                    "padding-start",
                    block,
                    DirectReason::NoStyleEquivalent,
                    provenance,
                );
            }
            if format.overhang.is_some() {
                self.report_direct(
                    "trailer-position",
                    block,
                    DirectReason::NoStyleEquivalent,
                    provenance,
                );
            }
            if format.end_tab.is_some() {
                self.report_direct(
                    "align-end",
                    block,
                    DirectReason::NoStyleEquivalent,
                    provenance,
                );
            }
        }
        // The paragraph of the body a float may be anchored at.
        let next = self.render.floats.next.take();
        if written {
            if let Some(index) = next.filter(|_| !self.note_style) {
                self.render
                    .floats
                    .paragraphs
                    .insert(self.drafts.len(), index);
            }
            if let Some(index) = at.filter(|_| self.render.floats.open > 0) {
                (self.render.floats.inside).insert(self.drafts.len(), index);
            }
            // A picture centred by its own centre (SPEC §7.1).
            for object in &paragraph.objects {
                drawing::note_aside(self, object.location, framed, provenance);
            }
            // Its lines over those of its block's space (SPEC §6.3).
            if let Some(pieces) = &pieces {
                // Word sets the last line of a paragraph as it falls, which
                // each is.
                if pieces.starts().next().is_some()
                    && styles::paragraph_format(self.props, &paragraph.style).align
                        == Some(Align::Justify)
                    && let Some(block) = self.enclosing.last()
                {
                    self.omitted.push(folio_ooxml::docx::Omitted {
                        property: "justify".into(),
                        element: block.element.to_string(),
                        at: Some(provenance),
                    });
                }
                let size = styles::font_size(self.props, &paragraph.style);
                self.write_lines(pieces, &style, &format, items, size, provenance);
                super::notes::after_paragraph(self, paragraph);
                return;
            }
            // Its lines on the page's baseline grid (SPEC §7.3).
            if let Some(index) = at
                && super::grid::paragraph(self, index, &mut format)
                && let Some(block) = self.enclosing.last().copied()
            {
                self.report_direct(
                    "baseline-grid",
                    block,
                    DirectReason::NoStyleEquivalent,
                    provenance,
                );
            }
            super::run_in::written(self);
            self.drafts.push(Draft {
                style,
                format,
                items,
            });
        }
        // Nothing stands between a run-in element and its paragraph.
        for paragraph in super::run_in::notes(self, paragraph) {
            super::notes::after_paragraph(self, paragraph);
        }
    }

    /// Writes an element whose states follow a clock as it starts (SPEC
    /// §10.5), in a paragraph of its own.
    pub(super) fn dynamic(&mut self, block: &'a TextBlock) {
        let (props, collected) = (self.props, self.collected);
        let dynamic = Dynamic::of(props, collected, block, &HashSet::new(), self);
        let style = self.box_style(&block.style);
        self.drafts.push(Draft {
            style,
            format: ParagraphFormat::default(),
            items: vec![Item::Dynamic(block.location, Box::new(dynamic))],
        });
        super::templates::notes(self, block);
    }

    /// A drawing with `export-as: native`: the provenance of its
    /// primitives and its labels' text, which layout places.
    fn native(
        &mut self,
        object: &folio_core::text::TextObject,
        drawing: &folio_core::text::TextDrawing,
        provenance: ProvenanceId,
        alt: String,
    ) -> NativeDrawing {
        let mut ids = HashMap::new();
        let mut paragraphs = Vec::new();
        for item in &drawing.items {
            ids.insert(
                (item.span, item.location),
                self.id(item.span, item.location),
            );
            paragraphs.extend(item.label.as_ref().map(|l| l.paragraph));
            if let folio_core::text::DrawKind::Axis { ticks, .. } = &item.kind {
                paragraphs.extend(ticks.iter().filter_map(|(_, p)| *p));
            }
        }
        let labels = paragraphs
            .into_iter()
            .map(|p| (p, self.label_pieces(p)))
            .collect();
        NativeDrawing {
            location: object.location,
            name: object.element.name.to_string(),
            alt,
            provenance,
            ids,
            labels,
        }
    }

    /// The box that stands for an object's image, where its file does not
    /// exist.
    fn missing(
        &mut self,
        object: &folio_core::text::TextObject,
    ) -> Option<crate::missing::Missing> {
        let (image, placeholder) = (object.image.as_ref()?, object.placeholder.as_ref()?);
        let id = self.id(object.span, object.location);
        let pieces = self.label_pieces(placeholder.paragraph).unwrap_or_default();
        let text = folio_core::layout::BoxText::new(
            self.render.db,
            self.render.build,
            self.props,
            placeholder.paragraph,
        );
        Some(crate::missing::Missing::new(
            self.props,
            image,
            &placeholder.style,
            object.span,
            (pieces, text),
            id,
        ))
    }

    /// A label's paragraph as the shapes writer's runs and formulas, each
    /// in its look; `None` for one that holds what a text box cannot, such
    /// as an image or a picture of a box.
    fn label_pieces(&mut self, index: usize) -> Option<Vec<folio_ooxml::shapes::Piece>> {
        use folio_ooxml::docx::{Color, FontRef};
        use folio_ooxml::shapes::{Look, Piece};
        let paragraph = self.collected.paragraphs.get(index)?;
        // A note's anchor is the body's: a label with one is a picture.
        if !paragraph.notes.is_empty() {
            return None;
        }
        let start = super::numbering::Start {
            lead: None,
            skip: 0,
            field: None,
            numbered: false,
            tabbed: false,
        };
        let context = RunContext {
            paragraph,
            mask: 0,
            exported: false,
            start: &start,
            pieces: None,
        };
        let mut format = ParagraphFormat::default();
        // A label's runs carry no comments: Word gets the drawing's shapes.
        let suspended = std::mem::replace(&mut self.comments.suspended, true);
        let items = self.runs(&context, &mut format);
        self.comments.suspended = suspended;
        let defaults = self.defaults.run.clone();
        // The theme's fonts by name, which a text box does not take from
        // the theme.
        let (major, minor) = (self.refs.major.clone(), self.refs.minor.clone());
        let family = |font: &FontRef| match font {
            FontRef::Major => major.clone(),
            FontRef::Minor => minor.clone(),
            FontRef::Family(family) => family.clone(),
        };
        let fallback_font = defaults.font.as_ref().map_or_else(|| minor.clone(), family);
        let look = |run: &RunFormat| Look {
            font: run
                .font
                .as_ref()
                .map_or_else(|| fallback_font.clone(), family),
            // From half-points, the document's default where the run says
            // nothing, as its colour.
            size: run.size.or(defaults.size).map_or(1100, |s| s * 50),
            color: match run.color.or(defaults.color) {
                Some(Color::Rgb(rgb) | Color::Scheme(_, rgb)) => rgb,
                None => Rgb(0, 0, 0),
            },
            bold: run.bold.unwrap_or(false),
            italic: run.italic.unwrap_or(false),
            caps: run.caps.unwrap_or(false),
            baseline: match run.vert {
                Some(VertAlign::Superscript) => 30_000,
                Some(VertAlign::Subscript) => -25_000,
                _ => 0,
            },
            // From twentieths of a point.
            spacing: run.tracking.unwrap_or(0) * 5,
            hidden: false,
        };
        let mut pieces = Vec::new();
        for item in items {
            match item {
                Item::Styled {
                    run,
                    math: Some(math),
                    ..
                } => {
                    let fallback = folio_ooxml::omml::text(&math).unwrap_or_default();
                    pieces.push(Piece::Math {
                        look: look(&run.format),
                        math: *math,
                        fallback,
                    });
                }
                Item::Styled { run, .. } | Item::Inline(Inline::Run(run)) => {
                    pieces.push(Piece::Run {
                        look: look(&run.format),
                        text: run.text,
                        provenance: run.provenance,
                    })
                }
                Item::Inline(Inline::Math(math)) => {
                    let fallback = folio_ooxml::omml::text(&math.math).unwrap_or_default();
                    pieces.push(Piece::Math {
                        look: look(&math.format),
                        math: math.math,
                        fallback,
                    });
                }
                _ => return None,
            }
        }
        Some(pieces)
    }

    /// Where a trailer may hang now: nowhere in a cell of another
    /// table, a text box or a footnote.
    pub(super) fn hanging(&self) -> Hang {
        match self.note_style {
            true => Hang::Never,
            false => self.hang,
        }
    }

    /// How wide the first `end` bytes of the paragraph of the text stage at
    /// `index` are in Folio's layout, in twentieths of a point.
    pub(super) fn marker_width(&self, index: usize, end: usize) -> Option<i32> {
        let settled = folio_core::pipeline::settle(self.db, self.build).clone();
        let pass = self.build.pass_of(self.db, settled);
        let width = folio_core::layout::marker_width(self.db, pass, index, end)?;
        Some(twips(width) as i32)
    }

    /// Hangs the trailer of the paragraph of the text stage at `index`
    /// past the end of its lines, at `tab` from the margin (`trailer-position:
    /// margin`, D-1343-1): a tab stop as far in the margin as the trailer
    /// ends in Folio's layout, and a right indent that reaches it. Where
    /// `place` is [`Hang::Never`], as in a cell inside a table, a text box,
    /// or a paragraph with a frame or a `width`, or centred or set at the
    /// end, the trailer stands at the end of the line, and the report says
    /// so.
    fn hang(&mut self, index: Option<usize>, tab: u32, place: Hang, format: &mut ParagraphFormat) {
        let room = match place {
            // A page's or a column's width, which the tab is set from.
            Hang::Page => Some(twips(self.width).min(self.page.text_width())),
            Hang::Cell(width) => Some(width),
            Hang::Never => None,
        };
        match index.zip(room) {
            Some((index, room)) => {
                let settled = folio_core::pipeline::settle(self.db, self.build).clone();
                let pass = self.build.pass_of(self.db, settled);
                // Right-to-left text hangs nothing in Folio's layout either.
                if let Some(hung) = folio_core::layout::hung_width(self.db, pass, index) {
                    let end = tab + twips(hung);
                    format.end_tab = Some(end);
                    format.overhang = Some(end.saturating_sub(room));
                    // One that ends in the padding of the blocks around it
                    // reaches as far in it, no farther.
                    if let Some(short) = room.checked_sub(end).filter(|short| *short > 0) {
                        format.indent_end = i32::try_from(short).ok();
                    }
                }
            }
            None => {
                let Some(block) = self.enclosing.last().copied() else {
                    return;
                };
                let at = self.id(block.span, block.location);
                self.omitted.push(folio_ooxml::docx::Omitted {
                    property: "trailer-position".into(),
                    element: block.element.to_string(),
                    at: Some(at),
                });
            }
        }
    }

    /// The runs of a paragraph, each with its complete formatting, which
    /// the styles made later turn into direct formatting; images are
    /// pictures, inline formulas Office Math.
    pub(super) fn runs(
        &mut self,
        context: &RunContext<'_>,
        format: &mut ParagraphFormat,
    ) -> Vec<Item> {
        let paragraph = context.paragraph;
        let text = paragraph.paragraph.text.as_str();
        let mut items: Vec<Item> = Vec::new();
        let mut seen_math: Vec<usize> = Vec::new();
        // Where its lines start, of a paragraph written line by line, that
        // are still to come; and whether the next one starts with a hyphen.
        let mut starts = context.pieces.into_iter().flat_map(|p| p.starts());
        let mut starts = (1..).zip(&mut starts).peekable();
        let lines: Vec<usize> = context
            .pieces
            .into_iter()
            .flat_map(|p| p.starts().map(|(at, ..)| at))
            .collect();
        let mut repeated = false;
        // Footnote anchors, raised.
        let anchors: Vec<std::ops::Range<usize>> =
            paragraph.notes.iter().map(|a| a.range.clone()).collect();
        for (segment, style) in paragraph
            .paragraph
            .segments
            .iter()
            .zip(paragraph.segments.iter())
        {
            let range = segment.range.clone();
            match &segment.kind {
                folio_text::SegmentKind::Object => {
                    for object in paragraph
                        .objects
                        .iter()
                        .filter(|o| o.at >= range.start && o.at < range.end)
                    {
                        while let Some((line, (_, hyphen, _))) =
                            starts.next_if(|(_, (at, ..))| *at <= object.at)
                        {
                            if hyphen {
                                super::overlay::hyphenate(&mut items);
                            }
                            items.push(Item::Line(line));
                        }
                        // A note's anchor without a marker (#110).
                        if let Some(anchor) =
                            paragraph.notes.iter().find(|a| a.range.start == object.at)
                        {
                            super::notes::at_anchor(self, paragraph, anchor, object.at, &mut items);
                            continue;
                        }
                        if object.spacer.is_some() {
                            // The space a dynamic element keeps after what
                            // it shows: Word sets the text as it is.
                            continue;
                        }
                        if let Some(missing) = self.missing(object) {
                            items.push(Item::Missing(object.location, Box::new(missing)));
                        } else if let Some(image) = &object.image {
                            let provenance = self.id(object.span, object.location);
                            let (start, end) = self.place.sides(false);
                            let indent = format.indent_start.unwrap_or(start) + end;
                            let indent = styles::points(indent.max(0) as u32);
                            let line = (self.width - indent).max(Abs::zero());
                            let first = styles::first_line(self.props, &paragraph.style)
                                .filter(|_| paragraph.hang.is_none())
                                .and_then(|first| u32::try_from(first).ok())
                                .map_or(Abs::zero(), styles::points);
                            // In an inline box, the box's shading and border
                            // behind the picture too, as an icon on a tag has
                            // them (SPEC §7.2, #1642).
                            let mut boxed = RunFormat::default();
                            let at = object.at..object.at + folio_text::OBJECT.len_utf8();
                            self.inline_boxes(paragraph, at, &mut boxed);
                            match self.render.picture(image, line, first, provenance) {
                                Some(picture) => {
                                    // A picture `contain` makes smaller than its
                                    // box: Word keeps no room around it (#1633).
                                    let size = folio_core::layout::image_size(image, line, first);
                                    let clip = crate::office_shapes::picture_clip(image, size);
                                    // How far its foot is above its box's.
                                    let above = clip.offset.map_or(Abs::zero(), |at| {
                                        size.height - at.y - clip.size.height
                                    });
                                    if clip.offset.is_some() {
                                        self.report_fitted(provenance);
                                    }
                                    drawing::resize(self, object.location, size, line);
                                    boxed.position = drawing::position(
                                        self,
                                        object.location,
                                        picture.height,
                                        above,
                                        provenance,
                                    );
                                    items.push(Item::Inline(if boxed != RunFormat::default() {
                                        Inline::FormattedPicture(picture, boxed)
                                    } else {
                                        Inline::Picture(picture)
                                    }));
                                }
                                None => self.warn_once(
                                    "image-format",
                                    object.span,
                                    "an image cannot be converted for Word, so it is left out",
                                ),
                            }
                        } else if let Some(slide) = &object.slide {
                            let provenance = self.id(object.span, object.location);
                            let laid = folio_core::layout::handout_slides(self.db, self.build)
                                .as_ref()
                                .is_some_and(|p| p.get(object.location).is_some());
                            if laid {
                                items.push(Item::Slide {
                                    location: object.location,
                                    alt: slide.alt.to_string(),
                                    provenance,
                                });
                            } else {
                                // Its description, as for a picture
                                // layout has no box for.
                                self.warn_once(
                                    "handout-slide",
                                    object.span,
                                    "this slide could not be laid out for the handout, so its \
                                     description stands in its place",
                                );
                                items.push(Item::Inline(Inline::Run(Run {
                                    text: slide.alt.to_string(),
                                    format: RunFormat {
                                        italic: Some(true),
                                        ..RunFormat::default()
                                    },
                                    provenance,
                                })));
                            }
                        } else if let Some(chunk) = object.math
                            && !seen_math.contains(&chunk.formula)
                        {
                            seen_math.push(chunk.formula);
                            // A formula is written whole, though it may
                            // take several lines.
                            let last = paragraph
                                .objects
                                .iter()
                                .rfind(|o| o.math.is_some_and(|m| m.formula == chunk.formula))
                                .map_or(object.at, |o| o.at);
                            while starts.next_if(|(_, (at, ..))| *at <= last).is_some() {}
                            // The comments on the formula or inside it.
                            let covering = self.comments.covering_node(object.span);
                            let provenance = self.id(object.span, object.location);
                            for &comment in &covering {
                                for mark in self.comments.start(comment, provenance) {
                                    items.push(Item::Inline(mark));
                                }
                            }
                            self.inline_math(
                                chunk.formula,
                                object.at,
                                &style.style,
                                context,
                                &mut items,
                            );
                            for &comment in &covering {
                                for mark in self.comments.end(comment) {
                                    items.push(Item::Inline(mark));
                                }
                            }
                        } else if let Some(drawing) = &object.drawing {
                            // A picture of the drawing as layout sets it,
                            // or with `export-as: native` its shapes
                            // (SPEC §9.4).
                            let provenance = self.id(object.span, object.location);
                            let alt = drawing.alt.as_deref().unwrap_or("").to_owned();
                            // A native drawing in a text box is its
                            // picture, which [`finish`] decides: only there
                            // is it known which floats layout places out
                            // of the flow (#1242).
                            items.push(match drawing.native {
                                true => Item::Native(Box::new(
                                    self.native(object, drawing, provenance, alt),
                                )),
                                false => Item::Laid {
                                    location: object.location,
                                    alt,
                                    provenance,
                                    cropped: false,
                                },
                            });
                        } else if object.math.is_none() {
                            // A `wrap` float level with the line it is
                            // written in (SPEC §7.7, D-1778-2).
                            let mark = drawing::line_mark(self, object.location, object.span);
                            items.extend(mark.map(Item::Inline));
                        }
                    }
                }
                folio_text::SegmentKind::Text { case, .. } => {
                    // The pieces of the segment by the source each is
                    // from, by footnote anchor and by the trailer.
                    let mut cuts: Vec<usize> = vec![range.start, range.end];
                    let inside = |at: usize| at > range.start && at < range.end;
                    for source in &paragraph.sources {
                        cuts.extend(
                            [source.range.start, source.range.end]
                                .into_iter()
                                .filter(|a| inside(*a)),
                        );
                    }
                    for anchor in &anchors {
                        cuts.extend(
                            [anchor.start, anchor.end]
                                .into_iter()
                                .filter(|a| inside(*a)),
                        );
                    }
                    if let Some(at) = paragraph.trailer.filter(|a| inside(*a)) {
                        cuts.push(at);
                    }
                    // Where a run-in element's separator ends.
                    cuts.extend(Some(self.run_ins.separator).filter(|a| inside(*a)));
                    // Where inline boxes start and end (SPEC §7.2).
                    for inline in &paragraph.boxes {
                        cuts.extend(
                            [inline.range.start, inline.range.end]
                                .into_iter()
                                .filter(|a| inside(*a)),
                        );
                    }
                    // Where comments' anchors start and end (SPEC §12.5).
                    let mut anchored = Vec::new();
                    for source in &paragraph.sources {
                        self.comments.cuts(source, text, &mut anchored);
                    }
                    cuts.extend(anchored.into_iter().filter(|a| inside(*a)));
                    // The marker Word draws, and the number a field shows.
                    let start = context.start;
                    cuts.extend([start.skip].into_iter().filter(|a| inside(*a)));
                    if let Some((field, _)) = &start.field {
                        cuts.extend([field.start, field.end].into_iter().filter(|a| inside(*a)));
                    }
                    cuts.extend(lines.iter().copied().filter(|a| inside(*a)));
                    cuts.sort_unstable();
                    cuts.dedup();
                    for cut in cuts.windows(2) {
                        let (from, to) = (cut[0], cut[1]);
                        // A line that ends at a horizontal space drops it
                        // (SPEC §4.2).
                        if crate::office_shapes::dropped_gap(text, from..to, style) {
                            continue;
                        }
                        while let Some((line, (_, hyphen, repeats))) =
                            starts.next_if(|(_, (at, ..))| *at <= from)
                        {
                            if hyphen {
                                super::overlay::hyphenate(&mut items);
                            }
                            items.push(Item::Line(line));
                            repeated = repeats;
                        }
                        if to <= start.skip {
                            continue;
                        }
                        if let Some((field, inline)) = &start.field
                            && from >= field.start
                            && to <= field.end
                        {
                            if from == field.start {
                                items.push(Item::Inline(inline.clone()));
                            }
                            continue;
                        }
                        // Word sets capitals itself (`w:caps`), but has no
                        // small letters of its own: they are written so
                        // (D-1339-1), with
                        // the paragraph's text deciding where words end.
                        let lowered = *case == folio_text::Case::Lower;
                        let written = if lowered {
                            std::borrow::Cow::Owned(folio_text::case::transform_range(
                                text,
                                from..to,
                                *case,
                                segment.lang.as_ref(),
                            ))
                        } else {
                            std::borrow::Cow::Borrowed(&text[from..to])
                        };
                        let mut piece: String = written
                            .chars()
                            .filter(|c| *c != folio_text::OBJECT)
                            .map(|c| if c == '\u{2028}' { '\n' } else { c })
                            .collect();
                        // The trailer is set flush with the end of the
                        // line, after a tab to a stop there.
                        if paragraph.trailer == Some(from) {
                            // In a table's cell, the cell's width. Word
                            // measures tab stops from the margin, whatever
                            // the paragraph's indent.
                            let text = self.page.text_width().min(twips(self.width));
                            let padded = u32::try_from(self.place.sides(true).1).unwrap_or(0);
                            let text = text.saturating_sub(padded);
                            format.end_tab = Some(text.max(1));
                            piece = format!("\t{}", piece.trim_start());
                        }
                        // The em space before a trailer (SPEC §5.1) is the
                        // tab's in Word: a run of a space-only text, a tab
                        // and the trailer does not survive Word's own Save
                        // As (#1059).
                        if paragraph.trailer == Some(to)
                            && let Some(before) = piece.strip_suffix('\u{2003}')
                        {
                            piece = before.to_owned();
                        }
                        // The line's end is its paragraph's.
                        if context.pieces.is_some_and(|p| !p.whole) {
                            piece.retain(|c| c != '\n');
                        }
                        if piece.is_empty() {
                            continue;
                        }
                        if std::mem::take(&mut repeated) {
                            piece.insert(0, '-');
                        }
                        let source = paragraph
                            .sources
                            .iter()
                            .find(|s| s.range.start <= from && from < s.range.end);
                        let location = source
                            .map(|s| s.location)
                            .filter(|l| *l != Location::DETACHED)
                            .unwrap_or(paragraph.location);
                        let provenance = self.id(paragraph.span, location);
                        if lowered {
                            let element = self
                                .inline
                                .get(&location)
                                .map(|n| n.name.clone())
                                .or_else(|| self.enclosing.last().map(|b| b.element.to_string()))
                                .unwrap_or_default();
                            self.direct.push(folio_ooxml::docx::Direct {
                                property: "text-transform".to_owned(),
                                element,
                                reason: DirectReason::FixedText,
                                at: provenance,
                            });
                        }
                        let mut run = styles::run_format(self.props, &style.style, &self.refs);
                        self.inline_boxes(paragraph, from..to, &mut run);
                        // A horizontal space is one space, as wide as it
                        // is by its character spacing (D-1345-4).
                        let size = f64::from(run.size.unwrap_or(22)) / 2.0;
                        match style.gap.filter(|_| self.plain.is_some()) {
                            // In an easy-to-edit document, as many spaces.
                            Some(gap) => {
                                let count = (gap.to_pt() / (size * 0.25)).round().clamp(1.0, 200.0);
                                piece = piece.repeat(count as usize);
                            }
                            None => {
                                run.tracking = crate::office_shapes::gap_spacing(
                                    style,
                                    piece.chars().next(),
                                    size,
                                    self.faces,
                                )
                                .map(styles::tracking);
                            }
                        }
                        // A note's anchor: Word's mark, or raised text
                        // (#110).
                        if let Some(anchor) = paragraph
                            .notes
                            .iter()
                            .find(|a| a.range.start <= from && to <= a.range.end)
                        {
                            if super::notes::at_anchor(self, paragraph, anchor, from, &mut items) {
                                continue;
                            }
                            run.vert = Some(VertAlign::Superscript);
                        }
                        // The comments the run shows the text of; a blank
                        // run, which a paragraph of blanks drops, none.
                        let covering = match piece.trim().is_empty() {
                            true => Vec::new(),
                            false => source
                                .map(|s| self.comments.covering(s, from..to))
                                .unwrap_or_default(),
                        };
                        for &comment in &covering {
                            for mark in self.comments.start(comment, provenance) {
                                items.push(Item::Inline(mark));
                            }
                        }
                        let styled = items.len();
                        self.styled_run(&mut items, piece, &run, location, context, provenance);
                        // In the look of the run-in element it separates
                        // from the text (D-1738-1).
                        if let Some((id, overridden)) = self.run_ins.separator_of(from)
                            && let Some(Item::Styled {
                                character, mask, ..
                            }) = items.get_mut(styled)
                        {
                            *character = self.styles.separator(id);
                            *mask |= overridden;
                        }
                        for &comment in &covering {
                            for mark in self.comments.end(comment) {
                                items.push(Item::Inline(mark));
                            }
                        }
                    }
                }
            }
        }
        // The separator of a run-in element starts what goes on after it,
        // and may be all there is.
        if !self.run_ins.separates() {
            trim(&mut items, self.run_ins.continues);
        }
        items
    }

    /// The fill and border of the inline boxes around a run's text (SPEC
    /// §7.2) as Word's run shading and run border, the innermost box's
    /// where boxes nest. A run has no padding and one border for all its
    /// sides, so a box's padding, its rounded corners, and a border whose
    /// sides differ or are dashed, are left out and reported once per box
    /// (D-1631-2).
    fn inline_boxes(
        &mut self,
        paragraph: &CollectedParagraph,
        range: std::ops::Range<usize>,
        run: &mut RunFormat,
    ) {
        // Outer boxes come first, so the innermost one's look stays.
        for inline in paragraph
            .boxes
            .iter()
            .filter(|b| b.range.start <= range.start && range.end <= b.range.end)
        {
            let (shading, border) = styles::box_format(self.props, &inline.style);
            if shading.is_some() {
                run.shading = shading;
            }
            if border.is_some() {
                run.border = border;
            }
            if !self.reported_boxes.insert((inline.span, inline.location)) {
                continue;
            }
            let laid =
                folio_core::layout::BlockBox::for_office(&inline.style, self.props, inline.span);
            let padding = laid.padding;
            let padded = [padding.top, padding.right, padding.bottom, padding.left]
                .into_iter()
                .any(|p| p > Abs::zero());
            let sides = [
                &laid.border.top,
                &laid.border.right,
                &laid.border.bottom,
                &laid.border.left,
            ];
            let uneven = sides.iter().any(|s| *s != sides[0])
                || sides
                    .iter()
                    .filter_map(|s| s.as_ref())
                    .any(|s| s.dash.is_some());
            let element = self
                .inline
                .get(&inline.location)
                .map(|n| n.name.clone())
                .unwrap_or_default();
            let at = self.id(inline.span, inline.location);
            let round = laid.radius.iter().any(|r| !r.is_zero());
            for (dropped, property) in [
                (padded, "padding"),
                (uneven, "border"),
                (round, "border-radius"),
            ] {
                if dropped {
                    self.omitted.push(folio_ooxml::docx::Omitted {
                        property: property.into(),
                        element: element.clone(),
                        at: Some(at),
                    });
                }
            }
        }
    }

    /// An inline formula: a quantity alone as its text (D-969-1), any
    /// other as Office Math (SPEC §8.3), or its reading in italics, with a
    /// warning once a build, where it is too large for Word's equations.
    fn inline_math(
        &mut self,
        formula: usize,
        at: usize,
        style: &ComputedStyle,
        context: &RunContext<'_>,
        items: &mut Vec<Item>,
    ) {
        let math = &self.collected.maths[formula];
        let provenance = self.id(math.span, math.location);
        let location = math.location;
        let mut run = styles::run_format(self.props, style, &self.refs);
        // Formulas and quantities are set as written (D-1339-1): `mm` in
        // capitals would be another unit.
        run.caps = run.caps.and(Some(false));
        // The boxes around it: its runs, of a quantity's text or of
        // Office Math, take their shading and border as text does (SPEC
        // §7.2, D-1631-2).
        self.inline_boxes(context.paragraph, at..at + 1, &mut run);
        if let Some(quantity) = lone_quantity(&math.formula) {
            // Bold by its `math-weight` in light text too (D-2056-1).
            if math.settings.bold {
                run.bold = Some(true);
            }
            let set = styles::complete_run(&run, &self.defaults);
            let narrow = self.narrow_space(&set);
            for piece in quantity
                .plain_pieces(&math.settings.number)
                .unwrap_or_default()
            {
                let text = match narrow {
                    true => piece.text.to_string(),
                    false => piece.text.replace("\u{202F}", "\u{a0}").to_string(),
                };
                let mut run = run.clone();
                if piece.raised {
                    run.vert = Some(VertAlign::Superscript);
                }
                self.styled_run(items, text, &run, location, context, provenance);
            }
            return;
        }
        if folio_ooxml::omml::fits(&math.formula) {
            // In the format of the text around it, as its runs are, but
            // for a weight of its own (D-2056-1).
            let set = styles::complete_run(&run, &self.defaults);
            if (set.bold == Some(true)) != math.settings.bold {
                run.bold = Some(math.settings.bold);
            }
            let omml = Box::new(omml(math, None, false, provenance));
            self.styled(
                items,
                String::new(),
                Some(omml),
                &run,
                location,
                context,
                provenance,
            );
            return;
        }
        self.warn_once(
            "math-too-large",
            math.span,
            "a formula too large for Word's equations is its reading",
        );
        run.italic = Some(true);
        let reading = math.formula.reading(&math.settings.number).to_string();
        self.styled_run(items, reading, &run, location, context, provenance);
    }

    /// How far a display formula reaches, `split` where its
    /// lines are paragraphs of their own.
    fn reach(
        &mut self,
        math: &folio_core::text::TextMath,
        block: &TextBlock,
        split: bool,
    ) -> Option<styles::Reach> {
        let (at, _) = (self.formulas.at(math.location)).find(|(_, m)| std::ptr::eq(*m, math))?;
        // The width of its block's content, in which its numbers stand.
        let inset = |b: &TextBlock| {
            let inset = block_box(self.props, b).inset();
            inset.left + inset.right
        };
        let around = self.enclosing.iter().skip(self.cell.0);
        let around = around.filter(|b| b.location != block.location || b.part != block.part);
        let width = around.fold(self.width - inset(block), |width, b| width - inset(b));
        let size = styles::font_size(self.props, &block.style);
        let display = super::grid::lines(self)?.maths.display(at)?;
        let (above, below) = display.reach(width, size);
        let laid = &display.math;
        let (first, last) = (*laid.baselines.first()?, *laid.baselines.last()?);
        let formula = &math.formula;
        let lines = laid.baselines.len();
        let past = folio_ooxml::omml::past(formula);
        Some(styles::Reach {
            above,
            below,
            past: past.unwrap_or_default(),
            lift: folio_ooxml::omml::lift(formula, split),
            array: !split && lines > 1,
            aligned: folio_ooxml::omml::aligned(formula),
            // Only lines of text alone are known to stand as far apart in
            // Word as its text's do.
            span: (past.is_none() && !split).then(|| (last - first, lines.saturating_sub(1))),
            in_row: self.in_row(block, (above, below)),
            in_cell: self.cell.1 != 0,
        })
    }

    /// A display formula, in the style of its block (SPEC §8.3, §11.2): a
    /// paragraph of Office Math; a numbered one centred by a tab with its
    /// number flush right after another, a line numbered on its own in a
    /// paragraph of its own, or, where its lines align, the lines one
    /// equation array with their numbers after `#`; and one too large for
    /// Word's equations a
    /// picture of its box with its reading as its description. In the `row` of
    /// an item, which sets its lines itself, its style says nothing of them.
    pub(super) fn display_math(
        &mut self,
        math: &'a folio_core::text::TextMath,
        block: &TextBlock,
        row: bool,
    ) {
        let provenance = self.id(math.span, math.location);
        let fits = folio_ooxml::omml::fits(&math.formula);
        let lines = self.line_numbers(math);
        let aligned = folio_ooxml::omml::aligned(&math.formula);
        let split = fits && !aligned && lines.iter().any(Option::is_some);
        let reach = match row {
            true => None,
            false => self.reach(math, block, split),
        };
        let holds = match fits && !row {
            true => Holds::Formula(reach),
            false => Holds::Other,
        };
        let (mut noted, mask) = self.style_for(&block.style, holds);
        // Its picture, and its lines on a baseline grid, are as high as
        // Folio's; whole grid lines hold the leading too.
        if let Some(reach) = reach
            && let Some((.., styles::Within::Body(flow))) = &mut noted
        {
            let (mut over, mut under) = reach.in_row;
            if super::grid::gridded(self) {
                (over.lead, under.lead) = (Abs::zero(), Abs::zero());
            }
            **flow = flow.clone().with_display((over, under));
        }
        // Further in than its frame, it starts at the frame's edge as text
        // does (D-1759-1), but without a tab, which would make it inline.
        let mut format = ParagraphFormat::default();
        let (bordered, framed) = framed(noted.as_ref());
        if (bordered || framed) && !self.note_style {
            format.indent_start = self.place.indent(bordered, framed);
            if framed {
                self.place.lead(&mut format, 0);
            }
        } else {
            format.indent_start = self.place.display_indent();
        }
        self.displays.insert(self.drafts.len(), math.location);
        if !fits {
            let style = self.note_paragraph(noted, mask);
            self.warn_once(
                "math-too-large-display",
                math.span,
                "a formula too large for Word's equations is a picture",
            );
            let alt = math.formula.reading(&math.settings.number).to_string();
            self.drafts.push(Draft {
                style,
                format: ParagraphFormat {
                    align: Some(Align::Center),
                    ..format
                },
                items: vec![Item::Laid {
                    location: math.location,
                    alt,
                    provenance,
                    cropped: true,
                }],
            });
            self.report_direct("align", block, DirectReason::NoStyleEquivalent, provenance);
            return;
        }
        let paragraphs = self.display_paragraphs(math, block, &lines);
        let first = self.drafts.len();
        let count = u32::try_from(paragraphs.len()).unwrap_or(u32::MAX);
        for items in paragraphs {
            // Its height on the baseline grid is its box's in Folio's
            // layout ([`finish`]).
            super::grid::note(
                self,
                super::grid::Snap {
                    display: Some((math.location, count)),
                    ..super::grid::Snap::new(
                        super::grid::SnapKind::Block(folio_core::layout::GridAlign::Below),
                        0,
                    )
                },
            );
            // Each of its lines in a paragraph of its own has the spaces of
            // its place.
            let style = self.note_paragraph(noted.clone(), mask);
            self.drafts.push(Draft {
                style,
                format: format.clone(),
                items,
            });
        }
        if format.indent_start.is_some() {
            self.report_direct(
                "padding-start",
                block,
                DirectReason::NoStyleEquivalent,
                provenance,
            );
        }
        // The bookmarks of the equation and its lines (#108).
        super::fields::display(self, math.location, first..self.drafts.len());
    }

    /// The number of each line of a display formula, where it has one.
    pub(super) fn line_numbers(
        &self,
        math: &folio_core::text::TextMath,
    ) -> Vec<Option<ecow::EcoString>> {
        let resolution = folio_core::pipeline::resolution(self.db, self.build);
        (0..math.formula.lines().len())
            .map(|i| {
                let target = folio_core::resolve::Target {
                    location: math.location,
                    line: u32::try_from(i).ok(),
                };
                resolution?.number(target)?.number.clone()
            })
            .collect()
    }

    /// The paragraphs of a display formula that fits Word's equations, the
    /// numbers of its lines `lines`: one, or one for each of its lines where
    /// those are numbered on their own and do not align.
    pub(super) fn display_paragraphs(
        &mut self,
        math: &'a folio_core::text::TextMath,
        block: &TextBlock,
        lines: &[Option<ecow::EcoString>],
    ) -> Vec<Vec<Item>> {
        let provenance = self.id(math.span, math.location);
        let aligned = folio_ooxml::omml::aligned(&math.formula);
        let whole_number = folio_core::pipeline::resolution(self.db, self.build)
            .and_then(|r| r.number(folio_core::resolve::Target::element(math.location)))
            .and_then(|n| n.number.clone());
        let bold = styles::run_format(self.props, &block.style, &self.refs).bold == Some(true);
        let numbered = |line: Option<usize>, text: &ecow::EcoString, this: &mut Self| {
            let mut items = vec![
                Item::Inline(Inline::PositionTab(PositionTab::Center)),
                Item::Inline(Inline::Math(math_run(
                    omml(math, line, true, provenance),
                    bold,
                ))),
                Item::Inline(Inline::PositionTab(PositionTab::End)),
            ];
            let target = folio_core::resolve::Target {
                location: math.location,
                line: line.and_then(|l| u32::try_from(l).ok()),
            };
            items.extend(this.equation_number(target, text, provenance));
            items
        };
        let mut paragraphs: Vec<Vec<Item>> = Vec::new();
        if aligned && lines.iter().any(Option::is_some) {
            // Lines that align, numbered on their own: one equation array
            // that keeps their alignment, each number after a `#` in its
            // line's row, as Word numbers equations (#1025). The numbers
            // are text there, so that a later `SEQ` field restarts at its
            // value.
            let mut whole = omml(math, None, true, provenance);
            whole.paragraph = true;
            let mut run = math_run(whole, bold);
            run.numbers = lines
                .iter()
                .map(|n| {
                    n.as_ref()
                        .map(|n| folio_ooxml::omml::LineNumber::new(n.as_str()))
                })
                .collect();
            paragraphs.push(vec![Item::Inline(Inline::Math(run))]);
        } else if lines.iter().any(Option::is_some) {
            for (i, text) in lines.iter().enumerate() {
                paragraphs.push(match text {
                    Some(text) => numbered(Some(i), text, self),
                    None => {
                        let mut line = omml(math, Some(i), true, provenance);
                        line.paragraph = true;
                        vec![Item::Inline(Inline::Math(math_run(line, bold)))]
                    }
                });
            }
        } else if let Some(text) = whole_number {
            paragraphs.push(numbered(None, &text, self));
        } else {
            let mut whole = omml(math, None, true, provenance);
            whole.paragraph = true;
            paragraphs.push(vec![Item::Inline(Inline::Math(math_run(whole, bold)))]);
        }
        // The comments on the formula or inside it (SPEC §12.5): around
        // all its paragraphs.
        let covering = self.comments.covering_node(math.span);
        if !covering.is_empty() {
            let mut starts = Vec::new();
            let mut ends = Vec::new();
            for &comment in &covering {
                starts.extend(self.comments.start(comment, provenance));
                ends.extend(self.comments.end(comment));
            }
            if let Some(first) = paragraphs.first_mut() {
                first.splice(0..0, starts.into_iter().map(Item::Inline));
            }
            if let Some(last) = paragraphs.last_mut() {
                last.extend(ends.into_iter().map(Item::Inline));
            }
        }
        paragraphs
    }

    /// A display's equation number, after the tab that sets it flush
    /// right: its value a `SEQ` field (SPEC §11.2) between the text of its
    /// pattern, or the text Folio resolved where it has no field.
    pub(super) fn equation_number(
        &mut self,
        target: folio_core::resolve::Target,
        text: &str,
        provenance: ProvenanceId,
    ) -> Vec<Item> {
        let run = |text: &str| Item::Inline(Inline::Run(Run::new(text, provenance)));
        match super::numbering::seq_field(self, target, provenance) {
            // Its text is the number Folio resolved, as `text` is.
            Some((shown, field)) => {
                let full = shown.full.as_str();
                let end = shown.prefix + shown.value.len();
                let mut items = Vec::new();
                if shown.prefix > 0 {
                    items.push(run(&full[..shown.prefix]));
                }
                items.push(Item::Inline(field));
                if end < full.len() {
                    items.push(run(&full[end..]));
                }
                items
            }
            None => vec![run(text)],
        }
    }

    /// Adds a run of a paragraph's text with its formatting `run`, in the
    /// character style of its innermost inline element with an export
    /// name, if any, noted with what that element changes of the text
    /// around it; joined to the last where they are alike.
    fn styled_run(
        &mut self,
        items: &mut Vec<Item>,
        text: String,
        run: &RunFormat,
        location: Location,
        context: &RunContext<'_>,
        provenance: ProvenanceId,
    ) {
        self.styled(items, text, None, run, location, context, provenance);
    }

    /// Adds a run of text, or a formula in its place, as
    /// [`Self::styled_run`] does.
    #[allow(clippy::too_many_arguments)]
    fn styled(
        &mut self,
        items: &mut Vec<Item>,
        text: String,
        math: Option<Box<folio_ooxml::omml::Math>>,
        run: &RunFormat,
        location: Location,
        context: &RunContext<'_>,
        provenance: ProvenanceId,
    ) {
        let paragraph = context.paragraph;
        let full = styles::complete_run(run, &self.defaults);
        // The inline elements the text is in, innermost first, up to the
        // paragraph or a block around it.
        let is_block = |at: Location| {
            at == paragraph.location || self.enclosing.iter().any(|b| b.location == at)
        };
        let mut chain: Vec<Location> = Vec::new();
        let mut at = match location {
            Location::DETACHED => paragraph.location,
            at => at,
        };
        while !is_block(at) && chain.len() < 256 {
            let Some(node) = self.inline.get(&at) else {
                break;
            };
            chain.push(at);
            match node.parent {
                Some(parent) => at = parent,
                None => break,
            }
        }
        let mask = chain
            .iter()
            .filter_map(|l| self.masks.get(l))
            .fold(context.mask, |m, f| m | f);
        let exported_at = chain.iter().position(|l| self.inline[l].export.is_some());
        // A formula names no character style: a Word template remaps the
        // styles of text runs only, so it takes the style's look directly.
        let character = exported_at.filter(|_| math.is_none()).map(|i| {
            let node = &self.inline[&chain[i]];
            let outer = node
                .parent
                .and_then(|p| self.inline.get(&p))
                .map_or(&paragraph.style, |n| &n.style);
            // An inline element's box is its own, and its text's run
            // shading and border (SPEC §7.2): the style holds them, as it
            // holds the box of an inline element around it.
            let boxed = |style: &ComputedStyle| {
                let mut run = styles::run_format(self.props, style, &self.refs);
                if folio_core::layout::draws_box(style, self.props) {
                    (run.shading, run.border) = styles::box_format(self.props, style);
                }
                run
            };
            let own = styles::complete_run(&boxed(&node.style), &self.defaults);
            let outer_run = match node.parent.and_then(|p| self.inline.get(&p)) {
                Some(parent) => boxed(&parent.style),
                None => styles::run_format(self.props, outer, &self.refs),
            };
            let around = styles::complete_run(&outer_run, &self.defaults);
            let mut signature = styles::run_diff(&own, &around);
            signature.vert = None;
            let ancestor = chain[i + 1..]
                .iter()
                .find_map(|l| self.inline[l].export.clone());
            let name = node.export.clone().unwrap_or_default();
            let own_mask = self.masks.get(&chain[i]).copied().unwrap_or(0);
            self.styles
                .character(chain[i], &name, signature, own_mask, ancestor)
        });
        // Elements without an export name between the text and its style.
        let unexported = match exported_at {
            Some(i) => i > 0,
            None => !chain.is_empty(),
        };
        let otherwise =
            match (!context.exported || unexported) && !(math.is_some() && exported_at.is_some()) {
                true => DirectReason::NoExportName,
                false => DirectReason::NoStyleEquivalent,
            };
        let element = chain
            .first()
            .map(|l| self.inline[l].name.clone())
            .or_else(|| self.enclosing.last().map(|b| b.element.to_string()))
            .unwrap_or_default();
        if let Some(Item::Styled {
            run: last,
            math: None,
            character: c,
            mask: m,
            otherwise: o,
            element: e,
        }) = items.last_mut()
            && math.is_none()
            && last.format == full
            && last.provenance == provenance
            && *c == character
            && *m == mask
            && *o == otherwise
            && *e == element
        {
            last.text.push_str(&text);
            return;
        }
        items.push(Item::Styled {
            run: Run {
                text,
                format: full,
                provenance,
            },
            math,
            character,
            mask,
            otherwise,
            element,
        });
    }

    /// Whether the face Word sets text of `format` in has narrow no-break
    /// spaces: only a face the project pins decides, so that the output
    /// does not depend on the machine's fonts (SPEC §2.4).
    fn narrow_space(&self, format: &RunFormat) -> bool {
        let family = match &format.font {
            Some(folio_ooxml::docx::FontRef::Family(family)) => family.as_str(),
            Some(folio_ooxml::docx::FontRef::Major) => self.refs.major.as_str(),
            Some(folio_ooxml::docx::FontRef::Minor) => self.refs.minor.as_str(),
            None => return false,
        };
        if family.is_empty() {
            return false;
        }
        let variant = folio_fonts::FontVariant {
            weight: if format.bold == Some(true) { 700 } else { 400 },
            style: if format.italic == Some(true) {
                folio_fonts::FontStyle::Italic
            } else {
                folio_fonts::FontStyle::Normal
            },
            ..folio_fonts::FontVariant::NORMAL
        };
        self.faces
            .select(family, variant)
            .map(|i| &self.faces.faces()[i])
            .filter(|face| face.pin != folio_core::fonts::Pin::Unpinned)
            .and_then(|face| face.font())
            .is_some_and(|font| font.has_char('\u{202F}'))
    }

    /// Adds a run, joined to the last where it is formatted alike and
    /// from the same source; direct formatting goes in the export report.
    pub(super) fn push_run(
        &mut self,
        items: &mut Vec<Item>,
        text: String,
        format: RunFormat,
        provenance: ProvenanceId,
    ) {
        if !format.is_empty() {
            let element = self
                .enclosing
                .last()
                .map(|b| b.element.to_string())
                .unwrap_or_default();
            for property in format.properties() {
                self.direct.push(folio_ooxml::docx::Direct {
                    property: property.to_owned(),
                    element: element.clone(),
                    reason: DirectReason::NoStyleEquivalent,
                    at: provenance,
                });
            }
        }
        if let Some(Item::Inline(Inline::Run(last))) = items.last_mut()
            && last.format == format
            && last.provenance == provenance
        {
            last.text.push_str(&text);
            return;
        }
        items.push(Item::Inline(Inline::Run(Run {
            text,
            format,
            provenance,
        })));
    }
}

/// A paragraph does not start or end with spaces, and one that only
/// spaces are left of is no paragraph. One that `continues` the line of a
/// run-in element starts with the element's separator.
pub(super) fn trim(items: &mut Vec<Item>, continues: bool) {
    // A horizontal space that no line breaks at stays, as one that starts
    // its line is there on purpose (SPEC §4.2).
    let kept = |run: &Run| run.format.tracking.is_some() && run.text.contains('\u{a0}');
    let blank = |item: &Item| matches!(item, Item::Inline(Inline::Run(run)) | Item::Styled { run, math: None, .. } if run.text.trim().is_empty() && !run.text.contains('\t') && !kept(run));
    // A comment's marks hold no text: what is at the edges is looked for
    // past them (SPEC §12.5).
    let mark = |item: &Item| {
        matches!(
            item,
            Item::Inline(Inline::Mark(
                folio_ooxml::docx::Mark::CommentStart { .. }
                    | folio_ooxml::docx::Mark::CommentEnd { .. }
            ))
        )
    };
    if items.iter().all(|i| blank(i) || mark(i)) {
        if !continues {
            items.clear();
        }
        return;
    }
    if !continues {
        loop {
            let first = items.iter().position(|i| !mark(i));
            match first {
                Some(at) if blank(&items[at]) => {
                    items.remove(at);
                }
                _ => break,
            }
        }
        if let Some(Item::Inline(Inline::Run(first)) | Item::Styled { run: first, .. }) =
            items.iter_mut().find(|i| !mark(i))
        {
            let trimmed = first.text.trim_start_matches(' ').to_owned();
            first.text = trimmed;
        }
    }
    loop {
        let last = items.iter().rposition(|i| !mark(i));
        match last {
            Some(at) if blank(&items[at]) => {
                items.remove(at);
            }
            _ => break,
        }
    }
    if let Some(Item::Inline(Inline::Run(last)) | Item::Styled { run: last, .. }) =
        items.iter_mut().rev().find(|i| !mark(i))
    {
        let trimmed = last.text.trim_end_matches(' ').len();
        last.text.truncate(trimmed);
    }
}

/// The frame of a block's box as paragraph borders, its fill as shading,
/// how much the frame adds to its paragraph's height in Word, in
/// twentieths of a point (the padding and borders at its top and foot).
pub(super) fn frame_of(
    props: &folio_core::style::Properties,
    block: &TextBlock,
) -> (Option<ParagraphBorders>, Option<Option<Rgb>>, u32) {
    frame_in(frame_box(props, block))
}

/// The borders, shading and added height of the paragraphs that `boxed`
/// frames ([`frame_box`]).
pub(super) fn frame_in(
    boxed: folio_core::layout::BlockBox,
) -> (Option<ParagraphBorders>, Option<Option<Rgb>>, u32) {
    let fill = boxed.background.as_ref().map(|paint| {
        let folio_component::Paint::Solid(color) = paint;
        Rgb(color.r, color.g, color.b)
    });
    // A filled side without a border keeps its padding as a hairline of
    // the fill, as a template's frame does (#1085).
    let side = |stroke: &Option<folio_component::Stroke>, padding: Abs| match stroke {
        Some(stroke) => Some(folio_ooxml::docx::FrameSide {
            border: stroke_border(stroke),
            space: padding.to_pt().round().clamp(0.0, 31.0) as u32,
        }),
        None => super::templates::padding_side(fill, padding, super::templates::MOST_SPACE),
    };
    let borders = ParagraphBorders {
        top: side(&boxed.border.top, boxed.padding.top),
        left: side(&boxed.border.left, boxed.padding.left),
        bottom: side(&boxed.border.bottom, boxed.padding.bottom),
        right: side(&boxed.border.right, boxed.padding.right),
        ..ParagraphBorders::default()
    };
    // Word sets a side's border `space` points from the text, and the
    // border's width beyond it.
    let height = |side: &Option<folio_ooxml::docx::FrameSide>| {
        side.map_or(0, |s| s.space * 20 + s.border.width * 20 / 8)
    };
    let added = height(&borders.top) + height(&borders.bottom);
    let borders = (borders != ParagraphBorders::default()).then_some(borders);
    (borders, fill.map(Some), added)
}

impl dynamic::Host for Cx<'_> {
    fn id(&mut self, span: Span, location: Location) -> ProvenanceId {
        Cx::id(self, span, location)
    }

    fn drawing(
        &mut self,
        object: &folio_core::text::TextObject,
        drawing: &folio_core::text::TextDrawing,
    ) -> dynamic::DrawingParts {
        let id = self.id(object.span, object.location);
        let native = self.native(object, drawing, id, String::new());
        (native.ids, native.labels)
    }

    fn pieces(&mut self, paragraph: usize) -> Option<Vec<folio_ooxml::shapes::Piece>> {
        self.label_pieces(paragraph)
    }
}

/// A block's box as layout reads it from its computed style.
pub(super) fn block_box(
    props: &folio_core::style::Properties,
    block: &TextBlock,
) -> folio_core::layout::BlockBox {
    folio_core::layout::BlockBox::for_office(&block.style, props, block.span)
}

/// The box of `block` as the frame of its paragraphs: without the gutter its
/// marker hangs in, which is their indent, so that a number in it starts at
/// the padding (SPEC §4.5).
pub(super) fn frame_box(
    props: &folio_core::style::Properties,
    block: &TextBlock,
) -> folio_core::layout::BlockBox {
    framing_box(props, block, block_box(props, block))
}

/// `boxed`, a block's box, as the frame of its paragraphs ([`frame_box`]).
pub(super) fn framing_box(
    props: &folio_core::style::Properties,
    block: &TextBlock,
    mut boxed: folio_core::layout::BlockBox,
) -> folio_core::layout::BlockBox {
    if let Some(gutter) = folio_core::layout::hanging(&block.style, props) {
        boxed.padding.left -= gutter;
    }
    boxed
}

/// How tall each of the `lines` of a paragraph is that takes `height` with
/// the rule below it, in twentieths of a point: Word adds the rule's width
/// to its lines, whose height is exact or the least (#1730).
pub(super) fn above_rule(height: u32, lines: u32, rule: Option<Border>) -> u32 {
    let width = rule.map_or(0, |r| (r.width.clamp(2, 96) * 5).div_ceil(2));
    (height.saturating_sub(width) / lines.max(1)).clamp(20, MAX_LINE)
}

/// A stroke as a paragraph border.
pub(super) fn stroke_border(stroke: &folio_component::Stroke) -> Border {
    let folio_component::Paint::Solid(color) = &stroke.paint;
    Border {
        width: (stroke.thickness.to_pt() * 8.0).round().clamp(2.0, 96.0) as u32,
        color: Rgb(color.r, color.g, color.b),
        style: super::tables::line_style(stroke),
    }
}

/// A formula of the build as Office Math: only its line `line`, or all of
/// it, set as a display or in the line.
pub(super) fn omml(
    math: &folio_core::text::TextMath,
    line: Option<usize>,
    display: bool,
    provenance: ProvenanceId,
) -> folio_ooxml::omml::Math {
    folio_ooxml::omml::Math {
        formula: math.formula.clone(),
        number: math.settings.number,
        vector: math.settings.vector,
        bold: math.settings.bold,
        line,
        display,
        enlarge: enlarge(math),
        upright_text: false,
        paragraph: false,
        provenance,
    }
}

/// A formula in a paragraph whose style is `bold` or not: a light one in a
/// bold paragraph says so, as its runs would take the weight of the style
/// (D-2056-1).
pub(super) fn math_run(
    math: folio_ooxml::omml::Math,
    bold: bool,
) -> folio_ooxml::docx::body::MathRun {
    let light = bold && !math.bold;
    let mut run = folio_ooxml::docx::body::MathRun::new(math);
    run.format.bold = light.then_some(false);
    run
}

/// How an inline formula in display style is enlarged in Word (SPEC §8.3,
/// D-1333-3), against its text's size.
pub(super) fn enlarge(math: &folio_core::text::TextMath) -> Option<folio_ooxml::omml::Enlarge> {
    let size = (math.settings.size.to_pt() * 2.0)
        .round()
        .clamp(2.0, 3276.0) as u32;
    math.display_style()
        .then_some(folio_ooxml::omml::Enlarge::Word(size))
}

/// Whether a paragraph of `items` holds a formula or a picture, which Word
/// cuts off in a line of an exact height.
pub(super) fn grows_lines(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Styled { math, .. } => math.is_some(),
        Item::Inline(inline) => matches!(
            inline,
            Inline::Math(_)
                | Inline::Picture(_)
                | Inline::FormattedPicture(..)
                | Inline::Drawing(_)
        ),
        Item::Laid { .. }
        | Item::Native(_)
        | Item::Missing(..)
        | Item::Dynamic(..)
        | Item::Slide { .. } => true,
        Item::Space { .. } | Item::Line(_) | Item::Table(_) => false,
    })
}

/// The quantity a formula is, when it is one quantity alone and nothing
/// else (D-969-1).
fn lone_quantity(formula: &folio_math::Formula) -> Option<&folio_math::MathCall> {
    formula.lone_text_call()
}

/// Why shapes in a text box (a float out of the flow or a note in the
/// margin) are their picture.
fn in_text_box(element: String, provenance: ProvenanceId) -> folio_ooxml::shapes::Fallback {
    folio_ooxml::shapes::Fallback {
        element,
        uncovered: folio_ooxml::shapes::Uncovered {
            reason: "it stands in a text box (a float out of the flow or a note in the margin), \
                     and Word nests no text box in another"
                .into(),
            provenance,
        },
    }
}

/// Why a shape with text in a footnote is its picture.
fn in_footnote(element: String, provenance: ProvenanceId) -> folio_ooxml::shapes::Fallback {
    folio_ooxml::shapes::Fallback {
        element,
        uncovered: folio_ooxml::shapes::Uncovered {
            reason: "it stands in a footnote, where Word has no text boxes".into(),
            provenance,
        },
    }
}

/// Raises the text of a paragraph by `up` half points
/// ([`styles::TextLine::shaded`]), but for scripts and what has a place of
/// its own.
fn raise_text(content: &mut [Inline], up: i32) {
    for inline in content {
        let format = match inline {
            Inline::Run(run) => &mut run.format,
            Inline::Field(field) => &mut field.format,
            _ => continue,
        };
        if format.vert.is_none() {
            format.position.get_or_insert(up);
        }
    }
}

/// A picture in the line, raised by `position` ([`RunFormat::position`]).
fn raised(picture: folio_ooxml::content::Picture, position: Option<i32>) -> Inline {
    match position {
        None => Inline::Picture(picture),
        position => Inline::FormattedPicture(
            picture,
            RunFormat {
                position,
                ..RunFormat::default()
            },
        ),
    }
}

/// Shapes in the line with their picture as fallback; their picture alone,
/// reported, where shapes cannot show it; their description in italics
/// where there is no picture, or nothing.
fn shapes_or_picture(
    cx: &mut Cx<'_>,
    shapes: Option<Result<folio_ooxml::shapes::Drawing, folio_ooxml::shapes::Fallback>>,
    picture: Option<folio_ooxml::content::Picture>,
    alt: String,
    provenance: ProvenanceId,
    location: Location,
) -> Option<Inline> {
    let position = (picture.as_ref())
        .map(|p| p.height)
        .and_then(|height| drawing::position(cx, location, height, Abs::zero(), provenance));
    match (shapes, picture) {
        (Some(Ok(shapes)), Some(picture)) => Some(Inline::Drawing(Box::new(
            folio_ooxml::docx::drawing::InlineDrawing {
                drawing: shapes,
                fallback: picture,
                position,
            },
        ))),
        (shapes, picture) => {
            if let Some(Err(fallback)) = shapes {
                cx.pictures.push(fallback);
            }
            match picture {
                Some(picture) => Some(raised(picture, position)),
                None if !alt.is_empty() => Some(Inline::Run(Run {
                    text: alt,
                    format: RunFormat {
                        italic: Some(true),
                        ..RunFormat::default()
                    },
                    provenance,
                })),
                None => None,
            }
        }
    }
}

/// Makes the body from the drafts: the boxes of layout the drafts name,
/// laid out once, as pictures, and the spaces as tall as layout makes
/// them, and tables of their cells' drafts; the floats anchored where
/// layout places them; the styles made, and each
/// paragraph and run in them with what it says beyond them, reported.
/// Returns the body, the boxes exported, the styles and the table styles.
pub(super) fn finish(
    cx: &mut Cx<'_>,
    template: Option<&folio_ooxml::docx::dotx::Dotx>,
) -> (
    Vec<Block>,
    Vec<Fragment>,
    Vec<folio_ooxml::docx::ParagraphStyle>,
    Vec<folio_ooxml::docx::TableStyle>,
) {
    let mut drafts = std::mem::take(&mut cx.drafts);
    let floats = std::mem::take(&mut cx.render.floats);
    super::backdrop::anchors(cx, &drafts);
    super::tables::share_leading(cx, &drafts);
    super::framing::high_lines(cx, &drafts, &floats.paragraphs);
    let mut made = cx.styles.make(&cx.defaults);
    cx.shifts = std::mem::take(&mut made.shifts);
    // The space inside a frame that Word cannot set there.
    for styles::Unheld { top, frame } in &made.frames.unheld {
        let at = cx.id(frame.span, frame.location);
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: match top {
                true => "padding-top".into(),
                false => "padding-bottom".into(),
            },
            element: frame.element.clone(),
            at: Some(at),
        });
    }
    // The boxes of display formulas on the baseline grid, whose height
    // their paragraphs take there ([`super::grid`]).
    let measured = !(cx.fitted.is_empty()
        && cx.tabs.is_empty()
        && floats.list.is_empty()
        && floats.kept.is_empty()
        && cx.backdrops.is_empty());
    let boxes = Boxes::of(cx, &drafts, cx.grid.displays().collect(), measured);
    let pages = boxes.pages;
    // Blocks narrower than their column, indented to their boxes.
    if let Some(pages) = pages {
        fit(cx, &mut drafts, pages);
    }
    for draft in std::mem::take(&mut cx.drawn_past) {
        let draft = &mut drafts[draft];
        let (start, end) = cx.styles.sides(&draft.style);
        let format = &mut draft.format;
        format.indent_start = Some(format.indent_start.unwrap_or(start) + PAST_TEXT);
        format.indent_end = Some(format.indent_end.unwrap_or(end) + PAST_TEXT);
    }
    for draft in std::mem::take(&mut cx.apart) {
        let draft = &mut drafts[draft];
        let end = (draft.format.indent_end).unwrap_or_else(|| cx.styles.sides(&draft.style).1);
        draft.format.indent_end = Some(end + styles::SHIFT);
    }
    if let Some(pages) = pages {
        super::tables::fit_tabs(cx, pages);
    }
    drawing::set_aside(cx, &mut drafts);
    // The frames that a paragraph set further in, such as the second of a
    // list item, breaks up.
    let sides = (drafts.iter())
        .map(|draft| {
            let format = &draft.format;
            let (start, end) = cx.styles.sides(&draft.style);
            let start = format.indent_start.unwrap_or(start);
            let end = format.indent_end.unwrap_or(end);
            let display =
                |item: &Item| matches!(item, Item::Inline(Inline::Math(m)) if m.math.display);
            let formula = draft.items.iter().any(display);
            let stands = match formula {
                true => styles::Stands::Formula(start, end),
                false => styles::Stands::Text(start - format.hanging.unwrap_or(0), end),
            };
            (draft.style.as_str(), stands)
        })
        .collect();
    for frame in made.in_pieces(&sides) {
        let at = cx.id(frame.span, frame.location);
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: match frame.borders == ParagraphBorders::default() {
                true => "background".into(),
                false => "border".into(),
            },
            element: frame.element.clone(),
            at: Some(at),
        });
    }
    // Backdrops behind their elements' text (SPEC §5.3).
    if let Some(pages) = pages {
        super::backdrop::anchor(cx, &mut drafts, pages, &floats, &made);
    }
    let mut blocks = Vec::with_capacity(drafts.len());
    // The page break of a space of no height, which is not written: the
    // next paragraph or table starts the page instead.
    let mut carried = false;
    // The baseline grid (SPEC §7.3): the body's paragraphs padded to it,
    // in order, but for a table's cells, floats and furniture.
    let grid = std::mem::take(&mut cx.grid);
    let mut padder = super::grid::Padder::default();
    let mut in_table = 0;
    // The floats anchored out of the flow, as [`anchor_floats`] anchors
    // them: those [`drawing::out_of_flow`] took, which layout places.
    let floated: Vec<std::ops::Range<usize>> = match pages {
        Some(pages) if !floats.list.is_empty() => {
            let locations: HashSet<Location> = floats.list.iter().map(|f| f.location).collect();
            let places = drawing::places(pages, &locations);
            floats
                .list
                .iter()
                .filter(|f| places.contains_key(&f.location))
                .map(|f| f.drafts.clone())
                .collect()
        }
        _ => Vec::new(),
    };
    // The drafts of notes in text boxes in the margin.
    let boxed_notes = cx.notes.boxed(|index| {
        drafts
            .get(index)
            .is_some_and(|d| d.items.iter().any(|i| matches!(i, Item::Table(_))))
    });
    let footnoted = cx.notes.footnoted();
    let off_flow = |index: usize| {
        floats.body.is_some_and(|body| index >= body)
            || floated.iter().any(|drafts| drafts.contains(&index))
    };
    // Whether a draft is written in a text box.
    let in_box = |index: usize| {
        floated.iter().any(|drafts| drafts.contains(&index))
            || boxed_notes.iter().any(|drafts| drafts.contains(&index))
    };
    // The drafts of the cells of tables kept with what follows them, and
    // whether each is kept whole: where layout sets it on one page. One
    // layout breaks is kept by its last cell alone, as Word keeps a table
    // whole by its rows and would move a long one to a page of its own.
    let mut kept: Option<(usize, bool)> = None;
    // The run-in elements before the draft, whose lines it goes on.
    let mut heads: Vec<(usize, super::run_in::Head, ParagraphFormat)> = Vec::new();
    for (index, draft) in drafts.into_iter().enumerate() {
        // Not into the furniture after the body.
        if floats.body == Some(index) {
            carried = false;
        }
        let mut body = Vec::new();
        let mark = match draft.items.as_slice() {
            [Item::Table(k)] => Some(*k),
            _ => None,
        };
        let gridded = index >= in_table && !off_flow(index);
        // The cells of a table in the flow kept with what follows it
        // (#1065).
        if let Some(k) = mark
            && let Some(location) = floats.kept.get(&index)
            && !off_flow(index)
            && kept.is_none_or(|(end, _)| index >= end)
        {
            let end = cx.tables.end(k).unwrap_or(index + 1);
            let whole = pages.is_none_or(|p| drawing::pages_holding(p, *location) <= 1);
            kept = Some((end, whole));
        }
        if let Some(k) = mark
            && gridded
        {
            in_table = cx.tables.end(k).unwrap_or(index + 1);
            padder.table();
        }
        // A display formula's share of its box's height.
        let mut space_height = grid
            .display(index)
            .and_then(|(location, count)| {
                let height = boxes.boxes.get(&location)?.size.height;
                Some(twips(height / f64::from(count.max(1))))
            })
            .unwrap_or(0);
        let draft_style = draft.style.clone();
        let (style, para_run, direct, reasons) = made.paragraph(&draft.style);
        let mut format = draft.format;
        let (edges, held) = made.frame(&draft_style);
        // A frame of its own is written with its indents, its style's among
        // them.
        if format.borders.is_some() || format.shading.flatten().is_some() {
            let (start, end) = cx.styles.sides(&draft_style);
            let given = |side: i32| Some(side).filter(|side| *side != 0);
            format.indent_start = format.indent_start.or(given(start));
            format.indent_end = format.indent_end.or(given(end));
        }
        edges.direct(&mut format);
        // A narrowed paragraph whose frame is formatted directly has an
        // indent of its own already.
        if direct.borders.is_some()
            && let Some(end) = &mut format.indent_end
        {
            edges.shift(end);
        }
        merge_paragraph(&mut format, &direct);
        if let Some((element, at)) = draft.items.iter().find_map(|item| match item {
            Item::Styled { element, run, .. } => Some((element.clone(), run.provenance)),
            _ => None,
        }) {
            for (property, reason) in reasons {
                cx.direct.push(folio_ooxml::docx::Direct {
                    property: property.to_owned(),
                    element: element.clone(),
                    reason,
                    at,
                });
            }
        }
        let mut paragraph = Paragraph {
            format,
            ..Paragraph::new(style)
        };
        let mut empty_space = false;
        // For a space split into pieces, the space before and page break
        // its draft says, which its first piece takes.
        let mut split = None;
        // Of a grid anchored at it too: without its room, none is drawn.
        let only_space = draft
            .items
            .iter()
            .filter(|i| !matches!(i, Item::Inline(Inline::Anchored(_))))
            .count()
            == 1;
        for item in draft.items {
            match item {
                Item::Inline(inline) => paragraph.content.push(inline),
                Item::Table(_) | Item::Line(_) => {}
                item @ Item::Styled { .. } => {
                    push_text(cx, &made, para_run.as_ref(), item, &mut paragraph.content);
                }
                item @ (Item::Laid { .. }
                | Item::Slide { .. }
                | Item::Native(_)
                | Item::Missing(..)
                | Item::Dynamic(..)) => {
                    let at = match in_box(index) {
                        true => Within::TextBox,
                        false if footnoted.iter().any(|drafts| drafts.contains(&index)) => {
                            Within::Footnote
                        }
                        false => Within::Text,
                    };
                    paragraph.content.extend(boxes.inline(cx, item, at));
                }
                Item::Space { location, part } => {
                    let height = boxes.space(location, part.as_ref());
                    // An empty paragraph of the space's height, in lines
                    // no taller than Word sets exactly.
                    // Not clamped as `twips` clamps, so that a tall space is
                    // split into lines.
                    let mut left = (height.to_pt() * 20.0)
                        .round()
                        .clamp(0.0, f64::from(u32::MAX)) as u32;
                    space_height = left;
                    if left == 0 {
                        // No space: no paragraph either, where the space
                        // is all it holds.
                        empty_space = true;
                        continue;
                    }
                    if left > MAX_LINE {
                        split = Some((
                            paragraph.format.space_before,
                            paragraph.format.page_break_before,
                        ));
                    }
                    while left > MAX_LINE {
                        // A line of the space alone: what the paragraph
                        // holds besides is on its last line, but what is
                        // anchored at the space's top on its first.
                        let mut line = paragraph.clone();
                        let anchored = |i: &Inline| matches!(i, Inline::Anchored(_));
                        line.content.retain(anchored);
                        paragraph.content.retain(|i| !anchored(i));
                        line.format.line_exact = Some(MAX_LINE);
                        // Kept with the rest where the space is kept.
                        line.format.keep_next = line.format.keep_lines;
                        // The space's own space after on its last line.
                        line.format.space_after = Some(0);
                        body.push(Block::Paragraph(line));
                        left -= MAX_LINE;
                        // Its space before and page break on its first.
                        paragraph.format.space_before = Some(0);
                        paragraph.format.page_break_before = Some(false);
                    }
                    paragraph.format.line_exact = Some(left.max(20));
                }
            }
        }
        if let Some(up) = para_run.as_ref().and_then(|run| run.position) {
            raise_text(&mut paragraph.content, up);
        }
        if empty_space && only_space {
            carried |= made.starts_page(&draft_style);
        } else if mark.is_none() {
            // The page break carried to it; a split space's on its first
            // piece, with the space before its draft says. A note's text
            // starts no page, so the paragraph after it does.
            let carried = !cx.notes.holds(index) && std::mem::take(&mut carried);
            let mut first = paragraph.clone();
            if let Some((before, page)) = split {
                first.format.space_before = before;
                first.format.page_break_before = page;
            }
            if carried {
                first.format.page_break_before = Some(true);
            }
            // Reported with the paragraph's text ([`Cx::paragraph`]), or as
            // the ruled lines and kept space it is. A run-in element's
            // lines are the paragraph's it runs in to.
            let own = made.own_paragraph(&draft_style);
            let running = cx.run_ins.heads.remove(&index);
            if running.is_none() && !heads.is_empty() {
                super::run_in::above(&mut first, own, &heads, &mut blocks);
            }
            if gridded && running.is_none() {
                // The line that holds its text off the top of shapes, too.
                let top = (paragraph.format.borders.or(own.and_then(|o| o.borders)))
                    .filter(|b| b.behind && b.held_top)
                    .map_or(0, |b| b.height().0.unsigned_abs());
                let inside = (held.above + top, held.below);
                padder.pad(&grid, index, &mut first, own, space_height, inside);
            }
            if let Some(mut head) = running {
                // The frame it starts holds the spaces inside it.
                let cut = made.cut(&draft_style);
                head.above = (head.above.filter(|_| !held.top)).map(|a| a.saturating_sub(cut));
                heads.push((index, head, own.cloned().unwrap_or_default()));
            } else if !heads.is_empty() {
                super::run_in::join(cx, &mut blocks, &heads, &mut first.format, own);
                heads.clear();
            }
            match (split, body.first_mut()) {
                (Some(_), Some(Block::Paragraph(piece))) => {
                    piece.format.space_before = first.format.space_before;
                    piece.format.page_break_before = first.format.page_break_before;
                    paragraph.format.space_after = first.format.space_after;
                }
                _ => paragraph = first,
            }
            body.push(Block::Paragraph(paragraph));
        }
        // Only the draft right after them goes on their line.
        if mark.is_some() {
            heads.clear();
        }
        if mark.is_some()
            && let Some(gap) = made.table_gap(&draft_style)
        {
            cx.tables.gaps.insert(index, gap);
        }
        // A table that starts a page: an empty paragraph as low as Word
        // sets one breaks the page before it, as Word may not break before
        // a paragraph in a table (#997).
        if mark.is_some() && (made.starts_page(&draft_style) | std::mem::take(&mut carried)) {
            body.push(Block::Paragraph(low(true)));
        }
        if let Some((end, whole)) = kept
            && index < end
            && mark.is_none()
            && (whole || index + 1 == end)
        {
            for block in &mut body {
                if let Block::Paragraph(paragraph) = block {
                    paragraph.format.keep_next = Some(true);
                }
            }
            super::run_in::keep(&mut blocks);
        }
        blocks.push((mark, body));
    }
    // Footnotes and margin notes out of the body (#110).
    super::notes::take(cx, &mut blocks, &floats);
    keep_with_answers(cx, &mut blocks, &off_flow);
    let (mut body, table_styles) = super::tables::assemble(cx, blocks, &made.styles);
    keep_spacers(&mut body);
    if let Some(pages) = pages {
        clear_wraps(cx, &floats, pages, &mut body);
        anchor_floats(cx, &floats, pages, &made.styles, template, &mut body);
    }
    // The mark of a float written in the flow, as its component's own
    // output, a picture or a placeholder.
    for block in &mut body {
        if let Block::Paragraph(paragraph) = block {
            (paragraph.content).retain(|i| !matches!(i, Inline::Anchored(a) if is_mark(a)));
        }
    }
    if pages.is_some() {
        super::backdrop::settle(cx, &grid, &made.styles, template, &mut body);
    }
    (
        body,
        std::mem::take(&mut cx.render.exported),
        made.styles,
        table_styles,
    )
}

/// Where a paragraph is written, as far as what Word can hold there goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Within {
    Text,
    TextBox,
    Footnote,
}

/// The boxes of Folio's layout that drafts name, laid out once: those of
/// the last layout pass of the page-number fixpoint, which lays the build
/// out for measurement and reports nothing (SPEC §2.3).
pub(super) struct Boxes<'a> {
    /// The pages, where anything is read from them.
    pub(super) pages: Option<&'a folio_core::layout::Pages>,
    boxes: HashMap<Location, Fragment>,
    /// The drawings written as shapes, and those without a box of their own
    /// on the page, as the same layout pass resolved them (SPEC §9.4).
    resolved: HashMap<Location, std::sync::Arc<folio_core::layout::resolved::ResolvedDrawing>>,
}

impl<'a> Boxes<'a> {
    /// The boxes of `drafts` and of the instances `wanted`; the pages also
    /// where only something else is `measured` on them.
    pub(super) fn of(
        cx: &Cx<'a>,
        drafts: &[Draft],
        mut wanted: HashSet<Location>,
        measured: bool,
    ) -> Self {
        let mut natives = Vec::new();
        let mut laid = Vec::new();
        let mut spaces = false;
        for item in drafts.iter().flat_map(|d| &d.items) {
            match item {
                Item::Laid { location, .. } => {
                    wanted.insert(*location);
                    laid.push(*location);
                }
                Item::Native(native) => {
                    wanted.insert(native.location);
                    natives.push(native.location);
                }
                Item::Missing(location, _) => {
                    wanted.insert(*location);
                }
                Item::Dynamic(location, dynamic) => {
                    wanted.insert(*location);
                    natives.extend(&dynamic.drawings);
                }
                Item::Space { .. } => spaces = true,
                Item::Slide { .. }
                | Item::Inline(_)
                | Item::Styled { .. }
                | Item::Table(_)
                | Item::Line(_) => {}
            }
        }
        let pages = match wanted.is_empty() && !spaces && !measured {
            true => None,
            false => folio_core::layout::pages(cx.db, settled(cx)).as_ref(),
        };
        let boxes = pages
            .map(|p| drawing::boxes(p, &wanted))
            .unwrap_or_default();
        // A drawing that a template sets in a line has no box of its own on
        // the page: its picture is of the drawing itself.
        natives.extend(laid.into_iter().filter(|l| !boxes.contains_key(l)));
        let resolved = natives
            .iter()
            .filter_map(|l| {
                let drawing = folio_core::layout::placed_drawing(cx.db, settled(cx), *l)?;
                Some((*l, drawing.clone()))
            })
            .collect();
        Self {
            pages,
            boxes,
            resolved,
        }
    }

    /// The height layout keeps for a space ([`Item::Space`]).
    pub(super) fn space(&self, location: Location, part: Option<&folio_component::Name>) -> Abs {
        (self.pages)
            .and_then(|p| {
                (p.spaces.iter()).find(|s| s.location == location && s.part.as_ref() == part)
            })
            .map_or(Abs::zero(), |s| s.height)
    }

    /// The picture or shapes of an item that is a box of Folio's layout;
    /// its description in italics where layout has none, or nothing.
    pub(super) fn inline(&self, cx: &mut Cx<'_>, item: Item, at: Within) -> Option<Inline> {
        let described = |alt: String, provenance| {
            Inline::Run(Run {
                text: alt,
                format: RunFormat {
                    italic: Some(true),
                    ..RunFormat::default()
                },
                provenance,
            })
        };
        let shown =
            |location: Location| (self.boxes.get(&location)).filter(|f| drawing::shown(f.size));
        match item {
            Item::Laid {
                location,
                alt,
                provenance,
                cropped,
            } => {
                let own = self.resolved.get(&location).map(|r| drawn(r));
                let picture = (self.boxes)
                    .get(&location)
                    .or(own.as_ref())
                    .map(|f| match cropped {
                        true => drawing::crop_width(f),
                        false => f.clone(),
                    })
                    .filter(|f| drawing::shown(f.size))
                    .and_then(|f| cx.render.export(&f, &alt, provenance));
                match picture {
                    Some(picture) => {
                        let height = picture.height;
                        let position =
                            drawing::position(cx, location, height, Abs::zero(), provenance);
                        Some(raised(picture, position))
                    }
                    None if !alt.is_empty() => Some(described(alt, provenance)),
                    None => None,
                }
            }
            Item::Slide {
                location,
                alt,
                provenance,
            } => {
                // As the same layout pass set it in its lines (SPEC §10.4).
                let picture = folio_core::layout::placed_slide(cx.db, settled(cx), location)
                    .filter(|f| drawing::shown(f.size))
                    .and_then(|f| cx.render.export(f, &alt, provenance));
                Some(match picture {
                    Some(picture) => Inline::Picture(picture),
                    None => described(alt, provenance),
                })
            }
            Item::Native(native) => {
                let NativeDrawing {
                    location,
                    name,
                    alt,
                    provenance,
                    ids,
                    labels,
                } = *native;
                // Its picture, of its box as layout laid the page out, or of
                // the drawing itself where the page holds no box of its own,
                // such as a template's drawing.
                let own = self.resolved.get(&location).map(|r| drawn(r));
                let picture = (self.boxes)
                    .get(&location)
                    .or(own.as_ref())
                    .filter(|f| drawing::shown(f.size))
                    .and_then(|f| cx.render.export(f, &alt, provenance));
                // In a text box (a float layout places out of the flow, or a
                // note's in the margin) it is its picture, as Word nests no
                // text box in another, and the export report says so (#1242).
                let shapes = match at {
                    Within::TextBox => Some(Err(in_text_box(name, provenance))),
                    _ => self
                        .resolved
                        .get(&location)
                        .map(|r| crate::office_shapes::native(r, &name, provenance, &ids, &labels)),
                };
                shapes_or_picture(cx, shapes, picture, alt, provenance, location)
            }
            Item::Missing(location, missing) => {
                let fragment = shown(location);
                let picture = fragment.and_then(|f| cx.render.export(f, &missing.alt, missing.id));
                let shapes = match at {
                    Within::TextBox => Some(Err(in_text_box("image".into(), missing.id))),
                    Within::Footnote => Some(Err(in_footnote("image".into(), missing.id))),
                    Within::Text => fragment.map(|f| missing.drawing(f.size, cx.db.layout_cache())),
                };
                shapes_or_picture(cx, shapes, picture, missing.alt, missing.id, location)
            }
            Item::Dynamic(location, dynamic) => {
                let fragment = shown(location);
                let picture = fragment.and_then(|f| cx.render.export(f, &dynamic.alt, dynamic.id));
                let shapes = match at {
                    Within::TextBox => Some(Err(in_text_box(dynamic.name.clone(), dynamic.id))),
                    _ => fragment.map(|f| dynamic.framed(f, &self.resolved)),
                };
                shapes_or_picture(cx, shapes, picture, dynamic.alt, dynamic.id, location)
            }
            _ => None,
        }
    }
}

/// The build as the last layout pass of the page-number fixpoint has it.
pub(super) fn settled<'a>(cx: &Cx<'a>) -> folio_core::db::Build<'a> {
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    cx.build.pass_of(cx.db, settled)
}

/// Adds a run of text, or a formula in its place ([`Item::Styled`]), to a
/// paragraph whose style gives its text `para_run`, with what it says
/// beyond its styles, reported.
pub(super) fn push_text(
    cx: &mut Cx<'_>,
    made: &styles::Made,
    para_run: Option<&RunFormat>,
    item: Item,
    content: &mut Vec<Inline>,
) {
    let Item::Styled {
        run,
        math,
        character,
        mask,
        otherwise,
        element,
    } = item
    else {
        return;
    };
    let (mut format, reasons) = made.run(&run.format, para_run, character, mask, otherwise);
    // A formula's font, letter slant and position are the math's own
    // (Cambria Math, OMML's styles and scripts): it neither writes nor
    // reports the text's.
    let math_own = ["font", "font-style", "baseline-shift"];
    if math.is_some() {
        format.font = None;
        format.italic = None;
        format.vert = None;
    }
    for (property, reason) in reasons
        .into_iter()
        .filter(|(p, _)| math.is_none() || !math_own.contains(p))
    {
        cx.direct.push(folio_ooxml::docx::Direct {
            property: property.to_owned(),
            element: element.clone(),
            reason,
            at: run.provenance,
        });
    }
    if let Some(math) = math {
        // A formula in the format of the text it stands in (#1020).
        content.push(Inline::Math(folio_ooxml::docx::body::MathRun {
            math: *math,
            format,
            numbers: Vec::new(),
        }));
        return;
    }
    match content.last_mut() {
        Some(Inline::Run(last)) if last.format == format && last.provenance == run.provenance => {
            last.text.push_str(&run.text);
        }
        _ => content.push(Inline::Run(Run { format, ..run })),
    }
}

/// A drawing as layout resolved it, in a box of its own.
fn drawn(drawing: &folio_core::layout::resolved::ResolvedDrawing) -> Fragment {
    let mut fragment = Fragment::new(drawing.size);
    let items = folio_core::layout::drawing_items(drawing);
    fragment.items.extend(items);
    fragment
}

/// Keeps the text before each answer space of the body with it (#1072):
/// the last paragraph of text the body has before the space keeps with the
/// next (`w:keepNext`), so that Word sets a part's text on the page of its
/// answer lines, as Folio's pages do. Back from the space, it passes what
/// leaves the body (notes taken out, floats set out of the flow, which
/// `off_flow` names), the entries of a table of contents and the spaces
/// `hidden` keeps; it stops at anything else that is not text, such as
/// another answer's lines or a table, which the space then follows alone,
/// and at the start of the Word table cell or text box the space is in.
/// So the paragraph kept is never a cell's last, which would keep its row
/// with the next.
fn keep_with_answers(
    cx: &mut Cx<'_>,
    blocks: &mut [(Option<usize>, Vec<Block>)],
    off_flow: &dyn Fn(usize) -> bool,
) {
    let answers = std::mem::take(&mut cx.render.answers);
    if answers.is_empty() {
        return;
    }
    let entries = super::fields::entries(cx);
    // The drafts of tables' cells.
    let tables: Vec<std::ops::Range<usize>> = blocks
        .iter()
        .enumerate()
        .filter_map(|(at, (mark, _))| Some(at..cx.tables.end((*mark)?)?))
        .collect();
    // Not what is anchored at it: an answer space's grid.
    let is_text = |b: &Block| {
        matches!(b, Block::Paragraph(p)
            if p.content.iter().any(|i| !matches!(i, Inline::Anchored(_))))
    };
    for (answer, floor, provenance) in answers {
        // One in a float is kept with nothing in the body.
        if off_flow(answer) {
            continue;
        }
        let mut kept = None;
        for draft in (floor..answer).rev() {
            let Some((mark, written)) = blocks.get(draft) else {
                break;
            };
            if written.is_empty()
                || off_flow(draft)
                || entries.contains(&draft)
                || cx.render.hidden.contains(&draft)
            {
                continue;
            }
            if mark.is_none()
                && !tables
                    .iter()
                    .any(|t| t.start >= floor && t.contains(&draft))
                && written.last().is_some_and(is_text)
            {
                kept = Some(draft);
            }
            break;
        }
        let Some(draft) = kept else {
            continue;
        };
        if let Some(Block::Paragraph(paragraph)) = blocks[draft].1.last_mut() {
            paragraph.format.keep_next = Some(true);
        }
        super::run_in::keep(&mut blocks[..draft]);
        cx.direct.push(folio_ooxml::docx::Direct {
            property: "keep-with-next".to_owned(),
            element: "answer".to_owned(),
            reason: DirectReason::NoStyleEquivalent,
            at: provenance,
        });
    }
}

/// Puts a paragraph of a break that clears anchored drawings before each
/// block layout clears below a `wrap` float (#1066), so Word sets the block
/// below the float too. Where layout sets the block on a `wrap` float's
/// page, below the float's top, it may have met the float. The paragraph
/// is a point high: its empty first line stands beside the float, and its
/// second, after the break, below it, where Word sets the block after it.
/// Where no float stands beside it, it adds two points. It keeps with the
/// block and takes the block's page break, so that it starts the page the
/// block starts. A paragraph of its own, not a break in the block's first
/// paragraph: a heading's list number, a display's `m:oMathPara` and a
/// table take none before them.
fn clear_wraps(
    cx: &mut Cx<'_>,
    floats: &drawing::Floats,
    pages: &folio_core::layout::Pages,
    body: &mut Vec<Block>,
) {
    if floats.clearing.is_empty() {
        return;
    }
    let wraps: Vec<Location> = floats
        .list
        .iter()
        .filter(|f| matches!(f.kind, drawing::FloatKind::Wrap { .. }))
        .map(|f| f.location)
        .collect();
    if wraps.is_empty() {
        return;
    }
    let mut wanted: HashSet<Location> = wraps.iter().copied().collect();
    wanted.extend(floats.clearing.iter().map(|(_, l)| *l));
    let places = drawing::places(pages, &wanted);
    for (draft, location) in &floats.clearing {
        let Some(block) = places.get(location) else {
            continue;
        };
        let met = wraps
            .iter()
            .filter_map(|w| places.get(w))
            .any(|float| float.page == block.page && block.at.y >= float.at.y);
        if !met {
            continue;
        }
        let Some(&at) = cx.sections.block_of.get(*draft) else {
            continue;
        };
        let Some(first) = body.get_mut(at) else {
            continue;
        };
        let mut clear = low(false);
        clear.format.keep_next = Some(true);
        clear.content.push(Inline::ClearBreak);
        // The page break the block starts with, a table's paragraph of its
        // own for it included, is the paragraph's.
        if let Block::Paragraph(paragraph) = first
            && paragraph.format.page_break_before == Some(true)
        {
            paragraph.format.page_break_before = Some(false);
            clear.format.page_break_before = Some(true);
        }
        body.insert(at, Block::Paragraph(clear));
        // The draft's blocks start with it, and those of later drafts
        // move down one: a range of drafts before it ends before it.
        for (index, of) in cx.sections.block_of.iter_mut().enumerate().skip(*draft) {
            if index != *draft && *of >= at {
                *of += 1;
            }
        }
    }
}

/// Keeps the empty paragraph between two tables that meet with the second
/// where the first is kept with what follows it (#1065): the last paragraph
/// of a cell of its last row keeps with the next.
fn keep_spacers(body: &mut [Block]) {
    fn kept(block: &Block) -> bool {
        match block {
            Block::Paragraph(p) => p.format.keep_next == Some(true),
            Block::Table(table) => (table.rows.last())
                .is_some_and(|row| row.cells.iter().filter_map(|c| c.content.last()).any(kept)),
        }
    }
    for at in 1..body.len().saturating_sub(1) {
        let around = matches!(body[at - 1], Block::Table(_))
            && kept(&body[at - 1])
            && matches!(body[at + 1], Block::Table(_));
        if let Block::Paragraph(spacer) = &mut body[at]
            && around
            && spacer.content.is_empty()
            && spacer.format.keep_next == Some(false)
        {
            spacer.format.keep_next = Some(true);
        }
    }
}

/// A float anchored where layout places it.
struct Anchor {
    /// The blocks of the body it holds.
    blocks: std::ops::Range<usize>,
    /// The block of the body whose paragraph anchors it, or, where it has
    /// a paragraph of its own, the block before which that paragraph
    /// stands.
    at: usize,
    own: Option<Own>,
    /// The space its paragraph keeps after it, where it is a rounded block's
    /// own, in twentieths of a point.
    after: u32,
    drawing: Anchored,
}

/// Why a float is anchored in a paragraph of its own.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Own {
    /// It is on a page of floats, this one, which starts a page.
    Page(usize),
    /// No paragraph of the body can anchor it: the float whose blocks
    /// start at this one.
    Alone(usize),
}

/// What `get` reads of a paragraph's formatting: its own, or else its
/// style's or that of the styles it is based on; `None` where none says it.
pub(super) fn in_effect<T>(
    paragraph: &Paragraph,
    styles: &[folio_ooxml::docx::ParagraphStyle],
    get: impl Fn(&ParagraphFormat) -> Option<T>,
) -> Option<T> {
    let mut found = get(&paragraph.format);
    let mut id = Some(paragraph.style.as_str());
    let mut depth = 0;
    while found.is_none()
        && let Some(at) = id
        && depth < 16
    {
        let style = styles.iter().find(|s| s.id == at);
        found = style.and_then(|s| get(&s.paragraph));
        // A style based on none is based on `Normal`, as written.
        id = match style.and_then(|s| s.based_on.as_deref()) {
            None if at != "Normal" => Some("Normal"),
            based => based,
        };
        depth += 1;
    }
    found
}

/// Anchors the floats Word gets as anchored text boxes (SPEC §11.2):
/// those that layout places out of the flow, and `wrap` floats. Each is
/// anchored at the paragraph after it, or, where that paragraph starts on
/// another page than the float is placed on, at the first paragraph that
/// starts on its page or after it, so that Word sets it on the page Folio
/// does where Word breaks pages as Folio does. A `wrap` float that layout
/// sets beside the paragraph it is written in or before is anchored in that
/// paragraph, at its start or, level with the line it is written in, at its
/// place in the text ([`drawing::line_mark`]), as far from that line as
/// layout sets it (D-1778-2). A float out of the flow
/// stands where layout sets it from the top-left corner of the margins, a
/// float on a page of floats at the top of a page of its own; a `wrap`
/// float stands against its side, the text beside it. The blocks of the body each draft starts at
/// ([`super::sections`]) are moved with the blocks.
fn anchor_floats(
    cx: &mut Cx<'_>,
    floats: &drawing::Floats,
    pages: &folio_core::layout::Pages,
    styles: &[folio_ooxml::docx::ParagraphStyle],
    template: Option<&folio_ooxml::docx::Dotx>,
    body: &mut Vec<Block>,
) {
    use drawing::{FloatKind, Side};
    let breaks =
        |p: &Paragraph| in_effect(p, styles, |format| format.page_break_before) == Some(true);
    use folio_ooxml::docx::drawing::{
        Distance, Floated, PosAlign, Position, Relative, Wrap, WrapText,
    };
    if floats.list.is_empty() {
        return;
    }
    let emu = |abs: Abs| (abs.to_pt() * folio_ooxml::content::EMU_PER_PT as f64).round() as i64;
    let block_of = &cx.sections.block_of;
    // The body's own drafts: a float is never anchored in furniture.
    let count = floats.body.unwrap_or(block_of.len()).min(block_of.len());
    // The blocks of the body that drafts `range` made.
    let blocks_of = |range: std::ops::Range<usize>| {
        let start = block_of.get(range.start).copied().unwrap_or(body.len());
        let end = block_of.get(range.end).copied().unwrap_or(body.len());
        start..end.max(start)
    };
    let sets = floats.list.iter().filter_map(|f| match f.kind {
        FloatKind::Framed { column, .. } => column?.set.map(|(set, _)| set),
        _ => None,
    });
    let locations: HashSet<Location> = (floats.list.iter().map(|f| f.location))
        .chain(sets)
        .collect();
    let places = drawing::places(pages, &locations);
    let chosen: Vec<(&drawing::Float, drawing::Place)> = floats
        .list
        .iter()
        .filter_map(|float| {
            // Out of the flow by [`drawing::out_of_flow`], where layout
            // places it and it writes something.
            let place = *places.get(&float.location)?;
            match blocks_of(float.drafts.clone()).is_empty() {
                true => None,
                false => Some((float, place)),
            }
        })
        .collect();
    let starts = drawing::starts(pages);
    // The first draft of each paragraph of the text stage, as written.
    let mut written: Vec<(usize, usize)> =
        floats.paragraphs.iter().map(|(d, p)| (*d, *p)).collect();
    written.sort_unstable();
    let mut draft_of: HashMap<usize, usize> = HashMap::new();
    for (draft, paragraph) in written {
        draft_of.entry(paragraph).or_insert(draft);
    }
    let floated = |draft: usize| chosen.iter().any(|(f, _)| f.drafts.contains(&draft));
    // The entries of a table of contents, which Word writes again (#108).
    let entries = super::fields::entries(cx);
    // A draft that can anchor a float: one that starts a paragraph of the
    // body, not a table's cell.
    let candidate = |draft: usize| {
        !floated(draft)
            && !blocks_of(draft..draft + 1).is_empty()
            && !entries.contains(&draft)
            && matches!(body.get(block_of[draft]), Some(Block::Paragraph(_)))
    };
    // The page a draft starts on: its paragraph's, or, for one that no
    // paragraph made (a display formula, a space, a table), that of the
    // nearest after it that one made, else before it.
    let page_of = |draft: usize| {
        let known = |d: usize| {
            floats
                .paragraphs
                .get(&d)
                .filter(|_| !floated(d))
                .and_then(|p| starts.get(p))
                .copied()
        };
        (draft..count)
            .find_map(known)
            .or_else(|| (0..draft).rev().find_map(known))
    };
    // The top of the floats on each page of floats.
    let mut tops: HashMap<usize, Abs> = HashMap::new();
    for (_, place) in &chosen {
        if pages.pages[place.page].lines.is_empty() {
            let top = tops.entry(place.page).or_insert(place.at.y);
            *top = (*top).min(place.at.y);
        }
    }
    // Where each rounded block's boxes stand in the body: the first block
    // its header's or its own drafts made ([`super::rounded`]).
    let mut framed_at: HashMap<Location, usize> = HashMap::new();
    for (float, _) in &chosen {
        if matches!(float.kind, FloatKind::Framed { .. } | FloatKind::Tab { .. }) {
            let start = blocks_of(float.drafts.clone()).start;
            let clears = matches!(
                body.get(start),
                Some(Block::Paragraph(p)) if matches!(p.content.as_slice(), [Inline::ClearBreak])
            );
            let start = start + usize::from(clears);
            let at = framed_at.entry(float.location).or_insert(start);
            *at = (*at).min(start);
        }
    }
    // The space the paragraph of a rounded block's boxes keeps after them,
    // less the point it is high, and the space above the box: what its own
    // space before has more than the block before keeps after it, the larger
    // of the two between them, as Folio collapses them (#1727). Nothing at
    // the top of a page, where Folio drops it.
    // The floats out of the flow, whose own distances Word keeps.
    let outside: HashSet<Location> = (chosen.iter())
        .filter(|(f, _)| !matches!(f.kind, FloatKind::Framed { .. } | FloatKind::Tab { .. }))
        .map(|(f, _)| f.location)
        .collect();
    let after_box = |space: Abs| twips(space).saturating_sub(LOW);
    let above_box = |float: &drawing::Float, place: &drawing::Place, start: usize| {
        if place.at.y <= Abs::pt(0.01) {
            return 0;
        }
        let mut at = start;
        // Word's distance from what stands above, by which Folio's layout
        // sets the box: a table's space after it, that of the blocks around
        // the box and the room a baseline grid adds count in it.
        let mut laid = drawing::above(&pages.pages[place.page], float.location, place, &outside);
        let before = loop {
            let Some(index) = at.checked_sub(1) else {
                break 0;
            };
            // Its own first block may be the break above it.
            let mut others = chosen.iter().filter(|(f, _)| f.location != float.location);
            let inside = others.find_map(|(f, _)| {
                let blocks = blocks_of(f.drafts.clone());
                blocks.contains(&index).then_some((f, blocks.start))
            });
            match inside {
                Some((f, _)) if matches!(f.kind, FloatKind::Framed { .. }) => {
                    // As its own paragraph keeps it.
                    break LOW + after_box(f.space.1);
                }
                // One that left the flow, before what stands before it.
                Some((_, first)) => {
                    at = first;
                    laid = None;
                }
                None => {
                    break match &body[index] {
                        Block::Paragraph(paragraph) => space_after(paragraph, styles),
                        Block::Table(_) => 0,
                    };
                }
            }
        };
        let gap = laid.unwrap_or(float.space.0).max(Abs::zero());
        twips(gap).saturating_sub(before)
    };
    // The instance a drawing shows.
    let provenance = &cx.provenance;
    let whose = |drawing: &Anchored| provenance[drawing.provenance.0 as usize].1;
    // The block of the body with the mark of a float in its text.
    let marked = |float: &drawing::Float| {
        body.iter().position(|block| {
            matches!(block, Block::Paragraph(p) if p.content.iter().any(|i| {
                matches!(i, Inline::Anchored(a) if is_mark(a) && whose(a) == float.location)
            }))
        })
    };
    // How far below the top of one of its lines in Word the baseline of a
    // paragraph is, whose line has that ascent and descent, and how tall the
    // line is: by the template's own defaults, or else Folio's.
    let word_line = |paragraph: &Paragraph, ascent: Abs, descent: Abs| {
        // What says a line's height says it whole.
        let spacing = |f: &ParagraphFormat| {
            (f.line_exact.is_some() || f.line.is_some()).then_some((f.line_exact, f.line))
        };
        let defaults = (template.is_none()).then_some(&cx.defaults.paragraph);
        let (exact, least) = super::backdrop::in_word(paragraph, styles, template, spacing)
            .or_else(|| defaults.and_then(spacing))
            .unwrap_or_default();
        drawing::word_line((ascent, descent), exact, least)
    };
    // Word swaps its outside and inside on every second page, whether the
    // margins mirror or not; Folio's are the right and the left where they
    // do not.
    let mirrored = super::notes::mirrored(cx);
    let mut anchors = Vec::new();
    for &(float, place) in &chosen {
        // The line of its own paragraph it is level with, the block of that
        // paragraph and how far it stands below the top of the line Word
        // sets it from, and below that of the line it is level with.
        let own_line = (cx.render.beside(float.location))
            .filter(|_| matches!(float.kind, FloatKind::Wrap { .. }))
            .and_then(|line| {
                let mark = marked(float);
                let draft = || draft_of.get(&line.paragraph).filter(|&&d| candidate(d));
                let at = mark.or_else(|| draft().map(|&d| block_of[d]))?;
                let Block::Paragraph(paragraph) = &body[at] else {
                    return None;
                };
                // Tight lines that grow in Word are as high as their font.
                let of = cx.collected.paragraphs.get(line.paragraph);
                let (ascent, descent) = of.map_or((line.ascent, line.descent), |of| {
                    let own = styles::line_height(cx.props, &of.style, cx.faces);
                    own.whole((line.ascent, line.descent))
                });
                let (baseline, height) = word_line(paragraph, ascent, descent);
                // Word sets it from where the line that anchors it stands
                // before the text wraps around it, and leaves it there when
                // that moves the line: from its own line, or, where that
                // anchors it, its paragraph's first.
                let lines = if mark.is_some() {
                    line.pushed
                } else {
                    line.line
                };
                let above = height * lines as f64;
                // Where the paragraph found no room beside its floats and
                // moved below them, Word moves its lines too: the float
                // stands at the paragraph's top.
                let below = line.below < -Abs::pt(1.0);
                Some((
                    line,
                    at,
                    (!below).then(|| (above + baseline + line.top, baseline + line.top)),
                ))
            });
        let after = (float.drafts.end..count).find(|&d| candidate(d));
        let default = after.or_else(|| (0..float.drafts.start).rev().find(|&d| candidate(d)));
        let mut anchor = default;
        // A page of floats is a page of its own in Word too, which the
        // floats' paragraph starts before the first paragraph after it.
        let alone = pages.pages[place.page].lines.is_empty();
        // Whether no paragraph starts on its page or after it, while its
        // nearest stands on another page: it is anchored after the body.
        let mut last = false;
        if alone || default.and_then(page_of) != Some(place.page) {
            let found = pages.pages[place.page..]
                .iter()
                .flat_map(|page| page.lines.iter())
                .filter(|line| line.line == 0)
                .filter_map(|line| draft_of.get(&line.paragraph).copied())
                .find(|&d| candidate(d));
            // Where its nearest paragraph goes on past the float's page, that
            // paragraph stays its anchor: Word sets the float where it
            // starts, the nearest it can.
            let nearest = default.and_then(|d| floats.paragraphs.get(&d)).copied();
            let text_after = pages.pages[place.page + 1..]
                .iter()
                .flat_map(|page| page.lines.iter())
                .any(|line| Some(line.paragraph) == nearest);
            last = !alone && found.is_none() && default.is_some() && !text_after;
            anchor = match alone || last {
                true => Some(found.unwrap_or(count)),
                false => found.or(default),
            };
        }
        // Not at the paragraph after it, or not on its page: where layout
        // sets it on the page.
        let moved = anchor != after
            || anchor.and_then(page_of) != Some(place.page)
            // Beside the end of the paragraph before that one.
            || own_line.is_none()
                && matches!(float.kind, FloatKind::Wrap { .. })
                && anchor
                    // A block cleared below it has a paragraph level with it.
                    .filter(|&d| {
                        !matches!(body.get(block_of[d]), Some(Block::Paragraph(p))
                            if matches!(p.content.as_slice(), [Inline::ClearBreak]))
                    })
                    .and_then(|d| floats.paragraphs.get(&d))
                    .and_then(|p| cx.collected.paragraphs.get(*p))
                    .and_then(|p| {
                        drawing::places(pages, &HashSet::from([p.location])).remove(&p.location)
                    })
                    .is_some_and(|p| p.page == place.page && place.at.y < p.at.y - Abs::pt(1.0));
        let mut blocks = blocks_of(float.drafts.clone());
        // The break that clears it below a `wrap` float stays in the body,
        // above its box ([`clear_wraps`]).
        if framed_at.get(&float.location) == Some(&(blocks.start + 1)) {
            blocks.start += 1;
        }
        // A rounded block's box `above` its own paragraph's top, where it
        // stands in the flow, its tab `at` in it ([`super::rounded`]): what
        // follows it moves down as Word grows it, and it moves with what
        // stands before it (#1727). The paragraph's one line goes below the
        // box, whose distance above leaves it no room there: the distance is
        // the offset, as one larger would move the text above the box.
        let above = framed_at
            .get(&float.location)
            .and_then(|&start| {
                let (block, _) = chosen.iter().find(|(f, _)| {
                    f.location == float.location && matches!(f.kind, FloatKind::Framed { .. })
                })?;
                Some(i64::from(above_box(block, &place, start)) * TWIP)
            })
            .unwrap_or(0);
        // The width it lacks for its one line, from the body beside it, or
        // from the column it stands in.
        let widened = match float.kind {
            FloatKind::Framed {
                lacking,
                open,
                column,
            } => {
                let stands = match column {
                    Some(column) => column.laid(place.at.x, &places),
                    None => Some((pages.pages[place.page].master.body.size.width, place.at.x)),
                };
                stands.map_or((Abs::zero(), Abs::zero()), |(width, x)| {
                    let (before, after) = super::tables::take_beside(
                        twips(lacking),
                        open,
                        twips(x.max(Abs::zero())),
                        twips((width - x - place.size.width).max(Abs::zero())),
                    );
                    (styles::points(before), styles::points(after))
                })
            }
            _ => (Abs::zero(), Abs::zero()),
        };
        let framed = |at: Point| {
            (
                Position::Offset(Relative::Margin, emu(place.at.x + at.x)),
                Position::Offset(Relative::Paragraph, above + emu(at.y)),
            )
        };
        // Its blocks in its text box, and how far above its top that starts.
        let mut content = body[blocks.clone()].to_vec();
        let lifted = match float.kind {
            FloatKind::Wrap { .. } if float.framed => {
                let spaces = |paragraph: &Paragraph| {
                    let read = |get: fn(&ParagraphFormat) -> Option<u32>| {
                        super::backdrop::in_word(paragraph, styles, template, get).unwrap_or(0)
                    };
                    (read(|f| f.space_before), read(|f| f.space_after))
                };
                drawing::unspace_framed(float, &mut content, &spaces);
                Abs::zero()
            }
            FloatKind::Wrap { .. } => {
                let float = (float, &place);
                let start = blocks.start;
                drawing::space_box(cx, pages, floats, float, start, &mut content, &word_line)
            }
            _ => Abs::zero(),
        };
        let (horizontal, vertical, wrap, distance) = match float.kind {
            FloatKind::Framed { .. } => {
                let (horizontal, vertical) = framed(Point::new(-widened.0, Abs::zero()));
                (
                    horizontal,
                    vertical,
                    Wrap::TopAndBottom,
                    Distance {
                        top: above,
                        ..Distance::default()
                    },
                )
            }
            FloatKind::Tab { at, .. } => {
                let (horizontal, vertical) = framed(at);
                (horizontal, vertical, Wrap::Front, Distance::default())
            }
            FloatKind::Placed => {
                let top = tops.get(&place.page).copied().unwrap_or(Abs::zero());
                (
                    Position::Offset(Relative::Margin, emu(place.at.x)),
                    Position::Offset(Relative::Margin, emu((place.at.y - top).max(Abs::zero()))),
                    Wrap::TopAndBottom,
                    Distance {
                        top: emu(float.space.0),
                        bottom: emu(float.space.1),
                        ..Distance::default()
                    },
                )
            }
            FloatKind::Wrap {
                side,
                both,
                gap,
                line,
            } => {
                let (align, text) = match side {
                    Side::Inner if !mirrored => (PosAlign::Left, WrapText::Right),
                    Side::Outer if !mirrored => (PosAlign::Right, WrapText::Left),
                    Side::Left => (PosAlign::Left, WrapText::Right),
                    Side::Right => (PosAlign::Right, WrapText::Left),
                    Side::Inner => (PosAlign::Inside, WrapText::Largest),
                    Side::Outer => (PosAlign::Outside, WrapText::Largest),
                };
                let vertical = match (own_line, moved, line) {
                    (Some((_, _, Some((offset, _)))), ..) => {
                        Position::Offset(Relative::Line, emu(offset - lifted))
                    }
                    (Some((_, _, None)), ..) => Position::Offset(Relative::Paragraph, emu(-lifted)),
                    (None, true, _) => Position::Offset(
                        Relative::Margin,
                        emu(place.at.y.max(Abs::zero()) - lifted),
                    ),
                    (None, false, true) => Position::Offset(Relative::Line, emu(-lifted)),
                    (None, false, false) => Position::Offset(Relative::Paragraph, emu(-lifted)),
                };
                // The lines of its paragraph above it keep the gap too, not
                // the text above the paragraph.
                let above = own_line
                    .filter(|(.., offset)| offset.is_some_and(|(_, own)| own < Abs::zero()))
                    .map_or(Abs::zero(), |(line, ..)| {
                        line.below.max(Abs::zero()).min(gap)
                    });
                (
                    Position::Align(Relative::Margin, align),
                    vertical,
                    Wrap::Square(if both { WrapText::Both } else { text }),
                    Distance {
                        top: emu(above),
                        bottom: emu(gap),
                        left: emu(gap),
                        right: emu(gap),
                    },
                )
            }
        };
        let size = match float.kind {
            FloatKind::Tab { size, .. } => size,
            _ => folio_component::Size::new(
                place.size.width + widened.0 + widened.1,
                place.size.height,
            ),
        };
        let block = |draft: usize| block_of.get(draft).copied().unwrap_or(body.len());
        // A rounded block's boxes in their own paragraph where it stands.
        if let Some(&start) = framed_at.get(&float.location)
            && matches!(float.kind, FloatKind::Framed { .. } | FloatKind::Tab { .. })
        {
            anchors.push(Anchor {
                at: start,
                own: Some(Own::Alone(start)),
                after: match float.kind {
                    FloatKind::Framed { .. } => after_box(float.space.1),
                    _ => 0,
                },
                drawing: Anchored {
                    content: Floated::TextBox(body[blocks.clone()].to_vec()),
                    width: emu(size.width),
                    height: emu(size.height),
                    horizontal,
                    vertical,
                    wrap,
                    distance,
                    name: float.name.clone(),
                    alt: String::new(),
                    // Its tab stands over its box.
                    overlap: true,
                    look: float.look.clone(),
                    provenance: float.provenance,
                },
                blocks,
            });
            continue;
        }
        anchors.push(Anchor {
            at: own_line.map_or_else(
                || block(anchor.unwrap_or(float.drafts.start)),
                |(_, at, _)| at,
            ),
            own: match (alone, anchor) {
                _ if own_line.is_some() => None,
                (true, _) => Some(Own::Page(place.page)),
                (false, None) => Some(Own::Alone(blocks.start)),
                (false, Some(_)) if last => Some(Own::Alone(blocks.start)),
                (false, Some(_)) => None,
            },
            after: 0,
            drawing: Anchored {
                content: Floated::TextBox(content),
                width: emu(size.width),
                height: emu(size.height),
                horizontal,
                vertical,
                wrap,
                distance,
                name: float.name.clone(),
                alt: String::new(),
                overlap: false,
                look: None,
                provenance: float.provenance,
            },
            blocks,
        });
    }
    // The body again, the floats' blocks in their text boxes, and where
    // each block went.
    // Where the body ends and its furniture starts: no page of floats
    // passes its page break on to a header or footer.
    let furniture = block_of.get(count).copied().unwrap_or(body.len());
    let old = std::mem::take(body);
    let mut moved = Vec::with_capacity(old.len() + 1);
    // A page break of a paragraph moved into a text box, where Word
    // ignores it, which the body's next block takes.
    let mut carried = false;
    for (index, block) in old.into_iter().map(Some).chain([None]).enumerate() {
        // After a page of floats, the text starts a page again; a carried
        // break goes to the first paragraph of floats' own, if any.
        let (own_page, took) = own_paragraphs(&anchors, index, carried, body);
        let page = (own_page || (carried && !took)) && index < furniture;
        if took {
            carried = false;
        }
        let Some(block) = block else {
            moved.push(body.len());
            break;
        };
        if anchors.iter().any(|a| a.blocks.contains(&index)) {
            moved.push(body.len());
            // Only a float's first block can carry its block's page break:
            // a break inside the float is the float's own.
            if anchors.iter().any(|a| a.blocks.start == index) {
                carried |= starts_page(&block, &breaks);
            }
            continue;
        }
        carried = false;
        match block {
            Block::Paragraph(mut paragraph) => {
                moved.push(body.len());
                let mut anchored: Vec<&Anchor> = anchors
                    .iter()
                    .filter(|a| a.own.is_none() && a.at == index)
                    .collect();
                // Those with a mark in its text there, the others at its
                // start.
                paragraph.content.retain_mut(|inline| {
                    let Inline::Anchored(mark) = inline else {
                        return true;
                    };
                    if !is_mark(mark) {
                        return true;
                    }
                    let own = (anchored.iter()).position(|a| whose(&a.drawing) == whose(mark));
                    if let Some(own) = own {
                        **mark = anchored.remove(own).drawing.clone();
                    }
                    own.is_some()
                });
                let anchored =
                    (anchored.into_iter()).map(|a| Inline::Anchored(Box::new(a.drawing.clone())));
                paragraph.content.splice(0..0, anchored);
                if page {
                    paragraph.format.page_break_before = Some(true);
                }
                body.push(Block::Paragraph(paragraph));
            }
            table => {
                // Word joins two tables that nothing parts, as a float
                // moved out from between them did: a paragraph as low as
                // Word sets one parts them. One that starts a page is
                // where the table's blocks start.
                if page {
                    moved.push(body.len());
                }
                if matches!(body.last(), Some(Block::Table(_))) || page {
                    body.push(Block::Paragraph(low(page)));
                }
                if !page {
                    moved.push(body.len());
                }
                body.push(table);
            }
        }
    }
    for block in &mut cx.sections.block_of {
        *block = moved.get(*block).copied().unwrap_or(body.len());
    }
}

/// The height of the line of a [`low`] paragraph, in twentieths of a point.
const LOW: u32 = 20;

/// EMU of a twentieth of a point.
const TWIP: i64 = folio_ooxml::content::EMU_PER_PT / 20;

/// The space a paragraph keeps after it, by its own format or its style's
/// and the styles that style is based on, in twentieths of a point.
pub(super) fn space_after(
    paragraph: &Paragraph,
    styles: &[folio_ooxml::docx::ParagraphStyle],
) -> u32 {
    in_effect(paragraph, styles, |format| format.space_after).unwrap_or(0)
}

/// An empty paragraph as low as Word sets one, without spacing, keeps or
/// a page break but where `page` says, whatever `Normal` gives: one that
/// anchors floats or parts tables without moving the text.
pub(super) fn low(page: bool) -> Paragraph {
    let mut paragraph = Paragraph::default();
    paragraph.format.page_break_before = Some(page);
    paragraph.format.keep_next = Some(false);
    paragraph.format.keep_lines = Some(false);
    paragraph.format.line_exact = Some(LOW);
    paragraph.format.space_before = Some(0);
    paragraph.format.space_after = Some(0);
    paragraph
}

/// Whether a drawing is the mark of a `wrap` float in its paragraph's text
/// ([`drawing::line_mark`]), not one that is placed.
pub(super) fn is_mark(drawing: &Anchored) -> bool {
    drawing.name.is_empty() && drawing.width == 0
}

/// Writes the paragraphs of their own that anchor floats before block
/// `index`: one for the floats of each page of floats, on a new page, and
/// one for each other float with no paragraph to anchor it, the first of
/// them starting a page where a break is `carried`. Returns whether it
/// wrote a page of floats, and whether it wrote any paragraph.
fn own_paragraphs(
    anchors: &[Anchor],
    index: usize,
    carried: bool,
    body: &mut Vec<Block>,
) -> (bool, bool) {
    let mut done: Vec<Own> = Vec::new();
    // A page of floats here starts the page a carried break would.
    let paged = anchors
        .iter()
        .any(|a| a.at == index && matches!(a.own, Some(Own::Page(_))));
    for anchor in anchors.iter().filter(|a| a.at == index) {
        let Some(own) = anchor.own else { continue };
        if done.contains(&own) {
            continue;
        }
        done.push(own);
        let content = anchors
            .iter()
            .filter(|a| a.at == index && a.own == Some(own))
            .map(|a| Inline::Anchored(Box::new(a.drawing.clone())))
            .collect();
        let page = matches!(own, Own::Page(_)) || (carried && !paged && done.len() == 1);
        let mut paragraph = Paragraph {
            content,
            ..low(page)
        };
        let after = anchors
            .iter()
            .filter(|a| a.at == index && a.own == Some(own))
            .map(|a| a.after)
            .max();
        paragraph.format.space_after = after;
        body.push(Block::Paragraph(paragraph));
    }
    (
        done.iter().any(|own| matches!(own, Own::Page(_))),
        !done.is_empty(),
    )
}

/// Whether a block starts a page: a paragraph that does, or a table whose
/// first cell's first paragraph does. A table's own page break is a
/// paragraph before it (#997), a block of its own.
fn starts_page(block: &Block, breaks: &dyn Fn(&Paragraph) -> bool) -> bool {
    match block {
        Block::Paragraph(paragraph) => breaks(paragraph),
        Block::Table(table) => table
            .rows
            .first()
            .and_then(|row| row.cells.first())
            .and_then(|cell| cell.content.first())
            .is_some_and(|block| starts_page(block, breaks)),
    }
}

/// Where layout's first box of `location` stands inside the first box
/// of `within`, from its left side, and how wide it is: a block in a table
/// cell, measured in the cell's box, where a template part, which shares
/// its element's location, is found inside its cell.
fn inner_box(
    pages: &folio_core::layout::Pages,
    within: Location,
    location: Location,
) -> Option<(Abs, Abs)> {
    fn find(fragment: &Fragment, location: Location, x: Abs) -> Option<(Abs, &Fragment)> {
        fragment.items.iter().find_map(|(at, item)| match item {
            FragmentItem::Group(group) if group.location() == location => Some((x + at.x, group)),
            FragmentItem::Group(group) => find(group, location, x + at.x),
            _ => None,
        })
    }
    pages.pages.iter().find_map(|page| {
        let (_, outer) = find(&page.fragment, within, Abs::zero())?;
        let (x, inner) = if within == location {
            (Abs::zero(), outer)
        } else {
            find(outer, location, Abs::zero())?
        };
        Some((x, inner.size.width))
    })
}

/// A block that `width` makes narrower than its column (D-1632-1), with
/// the drafts of its paragraphs.
#[derive(Debug)]
pub(super) struct Fitted {
    location: Location,
    pub(super) drafts: std::ops::Range<usize>,
    id: ProvenanceId,
    element: String,
    /// What its indents are formatted for, for the export report.
    property: &'static str,
    /// In a table cell: the cell's content width, the block around it
    /// whose box layout's is measured in, and that block's border and
    /// padding at the start.
    cell: Option<(Abs, Location, Abs)>,
    /// Its border and padding across it, and the sides its text leaves
    /// open ([`super::tables::room_sides`]).
    line: (Abs, (bool, bool)),
    /// The columns it stands in, if any.
    column: Option<InColumn>,
    /// The indents from the start and the end that its box stands in
    /// already, a list's and padding's, which its paragraphs' count too.
    outer: (i32, i32),
    /// The drafts of the blocks in it that stand in the body's box
    /// (D-1646-1), which its box does not narrow.
    aside: Vec<std::ops::Range<usize>>,
}

/// The columns a fitted block stands in, as Word sets them: across the
/// margins, whatever holds them.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(super) struct InColumn {
    width: Abs,
    gap: Abs,
    count: u32,
    /// The block that opened the set, with its border and padding at each
    /// side; none
    /// for a page's columns.
    pub(super) set: Option<(Location, [Abs; 2])>,
    /// That block's own columns and gap, which a set in a set has in
    /// layout but not in Word.
    own: Option<(u32, Abs)>,
}

impl Cx<'_> {
    /// The columns the block being written stands in, if any.
    pub(super) fn in_column(&self) -> Option<InColumn> {
        super::sections::current_columns(self).map(|c| InColumn {
            width: self.width,
            gap: styles::points(c.space),
            count: c.count,
            set: super::sections::set_block(self).map(|b| {
                let inset = block_box(self.props, b).inset();
                (b.location, [inset.left, inset.right])
            }),
            own: super::sections::set_block(self)
                .and_then(|b| super::sections::opens(self, b))
                .map(|(c, _)| (c.count, styles::points(c.space))),
        })
    }
}

impl InColumn {
    /// The width of the column layout sets a box at `x`, from the body's
    /// side, in, and how far the box is from that column's side.
    fn laid(&self, x: Abs, places: &HashMap<Location, drawing::Place>) -> Option<(Abs, Abs)> {
        let (Some((set, inset)), Some((count, gap))) = (&self.set, self.own) else {
            return Some((self.width, self.offset(x, places)?));
        };
        let set = places.get(set)?;
        let count = f64::from(count.max(1));
        let inner = set.size.width - inset[0] - inset[1];
        let width = (inner - gap * (count - 1.0)) * (1.0 / count);
        let x = x - set.at.x - inset[0];
        let step = (width + gap).to_pt().max(1.0);
        let before = ((x.to_pt() + 0.5) / step).floor().max(0.0);
        Some((width, x - Abs::pt(before * step)))
    }

    /// How far `x`, from the body's side, is from the side of the column it
    /// is in; none where layout's columns are not Word's, as in a set with
    /// padding.
    pub(super) fn offset(&self, x: Abs, places: &HashMap<Location, drawing::Place>) -> Option<Abs> {
        if let Some((set, inset)) = &self.set {
            let set = places.get(set)?;
            let across = self.width * f64::from(self.count)
                + self.gap * f64::from(self.count.saturating_sub(1));
            let inner = set.size.width - inset[0] - inset[1];
            let near = |a: Abs| a.to_pt().abs() < 0.5;
            if !near(set.at.x + inset[0]) || !near(inner - across) {
                return None;
            }
        }
        let step = (self.width + self.gap).to_pt().max(1.0);
        let before = ((x.to_pt() + 0.5) / step).floor().max(0.0);
        Some(x - Abs::pt(before * step))
    }
}

/// Indents the paragraphs of each block that `width` makes narrower than
/// its column to the box layout gives it on the page where it starts
/// (D-1632-1): from the start by the box's offset in the body, from the
/// end by what the body has beside it, so that Word sets its lines and
/// draws its frame and shading where Folio does. A list's indent adds to
/// the start; an inner fitted block's indents replace its outer one's,
/// as both are measured from the margins.
pub(super) fn fit(cx: &mut Cx<'_>, drafts: &mut [Draft], pages: &folio_core::layout::Pages) {
    if cx.fitted.is_empty() {
        return;
    }
    let sets = (cx.fitted.iter())
        .filter_map(|f| f.column.as_ref()?.set.as_ref())
        .map(|(set, _)| *set);
    let wanted: HashSet<Location> = cx.fitted.iter().map(|f| f.location).chain(sets).collect();
    let places = drawing::places(pages, &wanted);
    let base: Vec<(i32, i32)> = drafts
        .iter()
        .map(|d| {
            let (start, end) = cx.styles.sides(&d.style);
            (d.format.indent_start.unwrap_or(start), end)
        })
        .collect();
    let twips = |a: Abs| (a.to_pt() * 20.0).round() as i32;
    let fitted = std::mem::take(&mut cx.fitted);
    let unfitted = std::mem::take(&mut cx.unfitted);
    // Outer blocks first, so that an inner block's indents win.
    for Fitted {
        location,
        drafts: range,
        id,
        element,
        property,
        cell,
        line: (inset, open),
        column,
        outer,
        aside,
    } in fitted.iter().rev()
    {
        let Some(place) = places.get(location) else {
            continue;
        };
        let (start, end) = match cell {
            // From the body's sides, where layout sets the box, which
            // stands inside any list item's indent already.
            None => {
                // In a column, from the sides of the one it stands in.
                let (width, x) = match column {
                    Some(column) => match column.offset(place.at.x, &places) {
                        Some(x) => (column.width, x),
                        None => continue,
                    },
                    None => (pages.pages[place.page].master.body.size.width, place.at.x),
                };
                (twips(x).max(0), twips(width - x - place.size.width).max(0))
            }
            // From the cell's content box.
            Some((width, within, inset)) => {
                let Some((offset, size)) = inner_box(pages, *within, *location) else {
                    continue;
                };
                let start = twips(offset - *inset).max(0);
                (start, (twips(*width - size) - start).max(0))
            }
        };
        if start == 0 && end == 0 {
            continue;
        }
        // One line of text keeps it in Word, from the room beside the box
        // (#1727).
        let room = super::rounded::laid(pages, *location)
            .and_then(|(laid, _)| Some((laid.size.width, super::tables::line_room(laid)?)));
        let (start, end) = match room {
            Some((width, room)) => {
                let spare = styles::twips(width - room.text - *inset);
                let lacking = room.wanted.saturating_sub(spare);
                let beside = |side: i32| u32::try_from(side).unwrap_or(0);
                let (before, after) =
                    super::tables::take_beside(lacking, *open, beside(start), beside(end));
                (start - before as i32, end - after as i32)
            }
            None => (start, end),
        };
        for index in range.clone() {
            if unfitted.iter().chain(aside).any(|r| r.contains(&index)) {
                continue;
            }
            let Some(draft) = drafts.get_mut(index) else {
                continue;
            };
            if let Some((table, row)) = super::tables::item_row(cx, draft) {
                // Before the box by its gutter, where the item is around it.
                let indent = (start + row.indent - outer.0).max(0);
                let right = end + (row.right - outer.1).max(0);
                super::tables::fit_item(cx, table, indent, right);
                continue;
            }
            // A list or padding inside the box indents its paragraphs from
            // the box's sides.
            let moved = start + (base[index].0 - outer.0).max(0);
            let from = draft.format.indent_start.replace(moved);
            let from = from.unwrap_or(base[index].0);
            if let Some(at) = &mut draft.format.text_tab {
                *at += moved - from;
            }
            draft.format.indent_end = Some(end + (base[index].1 - outer.1).max(0));
        }
        cx.direct.push(folio_ooxml::docx::Direct {
            property: (*property).to_owned(),
            element: element.clone(),
            reason: DirectReason::NoStyleEquivalent,
            at: *id,
        });
    }
}

/// A paragraph's style source, signature, nearest exported ancestor's
/// source and what it is written in, before it is noted.
type Noted = (StyleSource, Signature, Option<StyleSource>, styles::Within);

/// Whether the style a paragraph takes gives it borders, and whether Word
/// draws a frame or a fill around it: not where shapes draw them
/// ([`super::framing`]).
fn framed(noted: Option<&Noted>) -> (bool, bool) {
    noted.map_or((false, false), |(_, signature, ..)| {
        let paragraph = &signature.paragraph;
        let borders = paragraph.borders.unwrap_or_default();
        let bordered = borders != ParagraphBorders::default();
        let filled = paragraph.shading.flatten().is_some();
        (bordered, bordered && !borders.behind || filled)
    })
}

/// What a paragraph's own text is in: the paragraph, the fields content
/// overrides around it set, and whether its style is of an export name
/// or a built-in one.
pub(super) struct RunContext<'p> {
    pub(super) paragraph: &'p CollectedParagraph,
    pub(super) mask: Mask,
    pub(super) exported: bool,
    /// What the paragraph's start becomes ([`super::numbering::start`]).
    pub(super) start: &'p super::numbering::Start,
    /// The lines it is written in, over ruled lines ([`super::overlay`]).
    pub(super) pieces: Option<&'p super::overlay::Pieces<'p>>,
}

/// Adds to a paragraph's direct formatting what its style lacks, where
/// the paragraph says nothing of its own.
pub(super) fn merge_paragraph(format: &mut ParagraphFormat, direct: &ParagraphFormat) {
    format.keep_next = format.keep_next.or(direct.keep_next);
    format.keep_lines = format.keep_lines.or(direct.keep_lines);
    format.page_break_before = format.page_break_before.or(direct.page_break_before);
    format.space_before = format.space_before.or(direct.space_before);
    format.space_after = format.space_after.or(direct.space_after);
    format.align = format.align.or(direct.align);
    if format.hanging.is_none() {
        format.first_line = format.first_line.or(direct.first_line);
    }
    if format.borders.is_none() {
        format.borders = direct.borders;
        format.borders_base = direct.borders_base.clone();
    }
    format.indent_start = format.indent_start.or(direct.indent_start);
    format.indent_end = format.indent_end.or(direct.indent_end);
    format.shading = format.shading.or(direct.shading);
    format.line = format.line.or(direct.line);
}
