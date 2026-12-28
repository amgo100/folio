//! The editable model of Folio's editor (SPEC §12.4, "Editable model").
//!
//! The core holds one authoritative [`Buffer`] per open file. The page view
//! and the source pane change it only through transactions
//! ([`Buffer::transact`]): typed operations such as
//! [`insert_text`](Transaction::insert_text),
//! [`insert_element`](Transaction::insert_element),
//! [`split_block`](Transaction::split_block),
//! [`join_blocks`](Transaction::join_blocks),
//! [`delete_range`](Transaction::delete_range),
//! [`set_field`](Transaction::set_field) or
//! [`wrap_in`](Transaction::wrap_in) and the shortcuts' operations on
//! text structure ([`toggle_emphasis`](Transaction::toggle_emphasis),
//! [`set_block_kind`](Transaction::set_block_kind),
//! [`indent_item`](Transaction::indent_item)) and on tables' rows and
//! columns ([`insert_row`](Transaction::insert_row),
//! [`delete_row`](Transaction::delete_row),
//! [`insert_column`](Transaction::insert_column),
//! [`delete_column`](Transaction::delete_column)), checked against element schemas
//! ([`Schemas`]) and made as minimal text patches, so comments and
//! formatting elsewhere stay as they were and no editor metadata reaches
//! the file. Each transaction is one step of the buffer's history, kept as
//! [`Patch`]es with their inverses, so undo and redo restore the text byte
//! for byte; one stack serves both views. Transactions in a group the
//! host names ([`Buffer::transact_grouped`]), such as the letters of a
//! typed word, are undone together.
//!
//! Saving follows the rules of §12.4: [`Buffer::is_modified`],
//! [`Buffer::autosave_due`] after [`AUTOSAVE_IDLE`], and
//! [`Buffer::disk_changed`], which ignores Folio's own writes, reloads an
//! unmodified buffer and reports a conflict for a modified one. The host
//! reads and writes files and keeps the clock; this crate has no threads,
//! clock or file access, so a WebAssembly core can hold buffers too.
//!
//! Edits are [`folio_syntax::fmt::Edits`], the replacements the formatter
//! and `folio promote` make, so every rewriter of source text speaks the
//! same language.

#![forbid(unsafe_code)]

mod blocks;
mod buffer;
mod fragment;
pub mod graphic;
mod labels;
mod markup;
pub mod math;
mod mend;
mod patch;
mod schema;
mod selection;
mod table;
mod table_cells;
mod transaction;

use std::fmt::{self, Display};
use std::ops::Range;

use ecow::EcoString;
use folio_syntax::{LinkedNode, NodeId, SyntaxKind, ast};

pub use self::blocks::block_span;
pub use self::buffer::{AUTOSAVE_IDLE, Buffer, DiskChange, FileKind};
pub use self::fragment::{Fragment, copy_markup};
pub use self::labels::is_label;
pub use self::markup::{BlockKind, Emphasis};
pub use self::mend::move_markup;
pub use self::patch::Patch;
pub use self::schema::Schemas;
pub use self::selection::Shown;
pub use self::transaction::{Transaction, given_by_name, may_be_content};

/// Whether what is written in a node of the source may be shown more than
/// once: a loop, a function, a binding, or a list set for each instance of
/// an element, `#list-of(question)[..]` (SPEC §4.5), or for each entry of a
/// collection, `#collected("schemes")[..]` (§6.2). An edit there changes
/// everything it makes.
pub fn repeats(node: &LinkedNode<'_>) -> bool {
    match node.kind() {
        SyntaxKind::ForLoop
        | SyntaxKind::WhileLoop
        | SyntaxKind::Closure
        | SyntaxKind::LetBinding => true,
        SyntaxKind::FuncCall => node.cast::<ast::FuncCall<'_>>().is_some_and(
            |call| matches!(call.callee(), ast::Expr::Ident(name) if matches!(name.get().as_str(), "list-of" | "collected")),
        ),
        _ => false,
    }
}

/// Why an operation was refused. A refused operation leaves the text as it
/// was; a transaction that returns the error leaves the buffer as it was.
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum EditError {
    /// A range reaches past the end of the text or is reversed.
    OutOfBounds(Range<usize>),
    /// A range does not start or end at a character boundary.
    NotCharBoundary(Range<usize>),
    /// No node of the current tree has the id.
    NoNode(NodeId),
    /// The node is not a call of an element.
    NotACall(NodeId),
    /// No element of the schemas has the name.
    UnknownElement(EcoString),
    /// The element has no field of the name, and it is no field every
    /// element accepts.
    UnknownField {
        /// The element.
        element: EcoString,
        /// The field.
        field: EcoString,
    },
    /// The field has no default, so a call must give it.
    RequiredField(EcoString),
    /// The name is not a layout hint.
    NotAHint(EcoString),
    /// The value does not fit the field.
    InvalidValue {
        /// The field.
        field: EcoString,
        /// What is wrong.
        message: EcoString,
    },
    /// The element has no body to wrap content in.
    NoBody(EcoString),
    /// The offset is not in the text of markup.
    NotInMarkup(usize),
    /// The offset is in a cell of a table's pipe row, one line of the
    /// source, where no block can start.
    InPipeRow(usize),
    /// Typed text holds a line break.
    LineBreakInText,
    /// No call of a graphic primitive is at or around the offset.
    NotAPrimitive(usize),
    /// The bytes at the offset are not a point a drag can write: a
    /// primitive's point written as a literal of two numbers.
    NotAPoint(usize),
    /// No `#draw` call with a body is at or around the offset.
    NotADrawing(usize),
    /// The operation would have broken the file's syntax.
    Unbalanced,
    /// A node cannot move to an offset inside itself.
    MoveInsideItself,
    /// The offset is not at the start of a block's text.
    NotAtBlockStart(usize),
    /// The block at the offset has no block before it in the same body to
    /// join.
    NothingToJoin(usize),
    /// A composition is in progress: end it before another transaction
    /// ([`Buffer::end_composition`]).
    Composing,
    /// No letters of markup's text stand in the range or around the
    /// offset to style.
    NoText(usize),
    /// The range reaches across a paragraph break or into another heading
    /// or item.
    AcrossBlocks(Range<usize>),
    /// The selection holds something other than text that the pages show:
    /// a comment, a label, the body of an element, or part of a formula, a
    /// reference or a call.
    NotShown(Range<usize>),
    /// The offset is not in a paragraph, heading or list item of markup.
    NotABlock(usize),
    /// The offset is not in a list or enum item's first paragraph.
    NotAnItem(usize),
    /// The item has no item before it to nest under, or none around it to
    /// lift out of.
    CannotNest(usize),
    /// The offset is not in a formula written in native math, or the
    /// caret names no slot of it.
    NotInMath(usize),
    /// No item ends at the offset for a script to attach to.
    NoBase(usize),
    /// The offset is in no pipe row of a grid the operation can change: in
    /// none, in one a loop or a function writes, or in its `|---|` line.
    NotInTable(usize),
    /// The grid's columns cannot be told from its pipe rows: a cell spans
    /// columns or rows, a cell is written outside the rows, the rows or the
    /// tracks are computed, or the rows have different numbers of cells.
    TableSpans(usize),
    /// The cells around the offset cannot be merged or split there: the
    /// selection is one cell, or not in one run of pipe rows, a cell's
    /// span is computed, or the change would move other cells.
    TableCells(usize),
}

impl Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds(r) => write!(f, "the range {r:?} lies outside the text"),
            Self::NotCharBoundary(r) => write!(f, "the range {r:?} splits a character"),
            Self::NoNode(_) => f.write_str("the node is no longer in the file"),
            Self::NotACall(_) => f.write_str("the node is not a call of an element"),
            Self::UnknownElement(e) => write!(f, "there is no element `{e}`"),
            Self::UnknownField { element, field } => {
                write!(f, "the element `{element}` has no field `{field}`")
            }
            Self::RequiredField(field) => write!(f, "the field `{field}` is required"),
            Self::NotAHint(h) => write!(f, "`{h}` is not a layout hint"),
            Self::InvalidValue { field, message } => {
                write!(f, "invalid value for `{field}`: {message}")
            }
            Self::NoBody(e) => write!(f, "the element `{e}` has no body"),
            Self::NotInMarkup(at) => write!(f, "byte {at} is not in the text of markup"),
            Self::InPipeRow(at) => {
                write!(
                    f,
                    "byte {at} is in a pipe row of a table, which is one line"
                )
            }
            Self::LineBreakInText => f.write_str("typed text cannot hold a line break"),
            Self::Unbalanced => f.write_str("the edit would break the file's syntax"),
            Self::MoveInsideItself => f.write_str("a node cannot move inside itself"),
            Self::NotAtBlockStart(at) => write!(f, "byte {at} is not at the start of a block"),
            Self::NothingToJoin(at) => {
                write!(f, "the block at byte {at} has no block before it to join")
            }
            Self::Composing => f.write_str("text is being composed; end the composition first"),
            Self::NoText(at) => write!(f, "there is no text to style at byte {at}"),
            Self::AcrossBlocks(r) => write!(f, "the range {r:?} reaches across blocks"),
            Self::NotShown(r) => {
                write!(f, "the range {r:?} holds more than text the pages show")
            }
            Self::NotABlock(at) => {
                write!(f, "byte {at} is not in a paragraph, heading or list item")
            }
            Self::NotAnItem(at) => write!(f, "byte {at} is not in a list item"),
            Self::CannotNest(at) => write!(f, "the item at byte {at} cannot move a level"),
            Self::NotInMath(at) => write!(f, "byte {at} is not in a slot of a formula"),
            Self::NoBase(at) => write!(f, "nothing ends at byte {at} to take a script"),
            Self::NotInTable(at) => write!(f, "byte {at} is not in a row of a table"),
            Self::TableCells(at) => {
                write!(
                    f,
                    "the cells of the table at byte {at} cannot be merged or split there"
                )
            }
            Self::TableSpans(at) => {
                write!(
                    f,
                    "the columns of the table at byte {at} cannot be told from its rows"
                )
            }
            Self::NotAPrimitive(at) => {
                write!(f, "no call of a graphic primitive is at byte {at}")
            }
            Self::NotAPoint(at) => write!(
                f,
                "the point at byte {at} is not written as two numbers, so it cannot be dragged"
            ),
            Self::NotADrawing(at) => {
                write!(f, "no drawing (`#draw[..]`) is at byte {at}")
            }
        }
    }
}

impl std::error::Error for EditError {}
