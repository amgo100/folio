//! Editing a host's sources (SPEC §12.4, "Editable model"): buffers,
//! transactions, undo and redo through [`folio::edit::Editor`], in safe
//! Rust for the Node bindings (`bindings::edit`).
//!
//! An [`Editing`] holds the buffers a host opened on its [`Host`]'s
//! sources. A transaction is a list of [`Op`]s, made as one step of the
//! buffer's history, checked against the element schemas the project's
//! builds use, and made on the host's world at once, so the next compile
//! sees it. Undo restores the text byte for byte. Nodes are named by the
//! world's node ids, the ones span maps and the inspector give the host.
//!
//! Every call that changes text answers with an [`EditEvent`]: the edits
//! made, in order, and the buffer's state after them, which a host passes
//! to its views as the editing event.

use std::num::NonZeroU64;
use std::ops::Range;

use std::time::Duration;

use folio::NodeId;
use folio::edit::{BlockKind, EditError, Editor, Edits, Emphasis, Shown, StoreChange, Transaction};
use folio::store::SourceStore;
use serde::{Deserialize, Serialize};

use crate::host::{Host, HostError, HostResult};

pub(crate) fn error(message: impl ToString) -> HostError {
    HostError(message.to_string())
}

/// One operation of a transaction, as JSON gives it: `{"op":
/// "insertText", "at": 12, "text": "word"}`. Offsets are bytes of the
/// UTF-8 text as the operations before left it, a range `{"start": 0,
/// "end": 4}`; `node` is a node id of the world.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Op {
    /// Replaces a range of the source, unchecked, as the source pane types.
    EditSource {
        /// The bytes replaced.
        range: Range<usize>,
        /// What replaces them.
        text: String,
    },
    /// Inserts plain text in markup, escaped where markup would read it.
    InsertText {
        /// The offset.
        at: usize,
        /// The text, without line breaks.
        text: String,
    },
    /// Replaces a range of text with plain text, or deletes it with none,
    /// as the page does: the markup beside it stays what it is
    /// (`*bold* word` without its space is `#strong[bold]word`; API 0.2.61).
    ReplaceText {
        /// The bytes replaced.
        range: Range<usize>,
        /// The text, without line breaks.
        text: String,
    },
    /// Replaces a selection within one block with plain text, or deletes it
    /// with none, across the edges of bold, italic and linked text
    /// ([`Transaction::replace_selection`]; API 0.2.62).
    ReplaceSelection {
        /// The bytes selected.
        range: Range<usize>,
        /// The text, without line breaks.
        text: String,
        /// The ranges of the selection that the pages show; all of it
        /// where they are not given.
        #[serde(default)]
        shown: Option<Vec<Range<usize>>>,
        /// Whether formulas, references and calls it holds whole may go.
        #[serde(default)]
        objects: bool,
    },
    /// Puts copied markup ([`Editing::copy_markup`]) in place of a selection
    /// within one block, or at a caret, each line after the first in a block
    /// of its own ([`Transaction::insert_markup`]; API 0.2.70).
    InsertMarkup {
        /// The bytes selected, or none at the caret.
        range: Range<usize>,
        /// The markup of each block.
        lines: Vec<String>,
        /// The names it uses that the file must define.
        #[serde(default)]
        names: Vec<String>,
        /// The ranges of the selection that the pages show; all of it
        /// where they are not given.
        #[serde(default)]
        shown: Option<Vec<Range<usize>>>,
    },
    /// Splits the block at an offset.
    SplitBlock {
        /// The offset.
        at: usize,
    },
    /// Joins the block whose text starts at an offset to the block
    /// before it, as Backspace at a block's start does.
    JoinBlocks {
        /// The offset: the start of the block's text, after its marker.
        at: usize,
    },
    /// Deletes a range of markup across the elements it reaches into,
    /// keeping their syntax balanced, as deleting a selection does.
    DeleteRange {
        /// The bytes deleted.
        range: Range<usize>,
    },
    /// Replaces a range of markup text with a call written as source
    /// (`#qty(9.81, "m")`), checked to read as one call in markup (API
    /// 0.2.37).
    InsertCall {
        /// The bytes replaced: a selection, or none at the caret.
        range: Range<usize>,
        /// The call, starting with `#`.
        source: String,
    },
    /// Inserts a call of an element.
    InsertElement {
        /// The offset.
        at: usize,
        /// The element, as the file's scope names it.
        callee: String,
        /// Its fields as name and source text of the value.
        #[serde(default)]
        fields: Vec<(String, String)>,
        /// Markup of its body.
        #[serde(default)]
        body: Option<String>,
    },
    /// Sets a field of a call to source text.
    SetField {
        /// The call.
        node: NonZeroU64,
        /// The field.
        field: String,
        /// The value's source text.
        value: String,
    },
    /// Removes a field of a call.
    RemoveField {
        /// The call.
        node: NonZeroU64,
        /// The field.
        field: String,
    },
    /// Sets the classes of a call.
    SetClass {
        /// The call.
        node: NonZeroU64,
        /// The classes.
        classes: Vec<String>,
    },
    /// Sets the label of the element written at `range` (as the inspector
    /// gives an element's bytes), or removes it with no label (#160).
    SetLabel {
        /// The element's bytes.
        range: Range<usize>,
        /// The label, without angle brackets.
        #[serde(default)]
        label: Option<String>,
    },
    /// Sets a layout hint of a call, or removes it with no value.
    SetHint {
        /// The call.
        node: NonZeroU64,
        /// The hint.
        hint: String,
        /// The value's source text.
        #[serde(default)]
        value: Option<String>,
    },
    /// Wraps a range of markup in an element's body.
    WrapIn {
        /// The bytes wrapped.
        range: Range<usize>,
        /// The element.
        callee: String,
    },
    /// Deletes a node.
    DeleteNode {
        /// The node.
        node: NonZeroU64,
    },
    /// Moves a node to an offset.
    MoveNode {
        /// The node.
        node: NonZeroU64,
        /// The offset, in the text before the move.
        to: usize,
    },
    /// Moves blocks before or after another block, as a drop of a
    /// dragged handle does (`Project.dropBlock` answers one).
    MoveBlocks {
        /// Where the first block moved starts.
        first: usize,
        /// Where the last block moved starts; `first` for one block.
        last: usize,
        /// Where the block they go before or after starts.
        to: usize,
        /// Whether they go after it.
        #[serde(default)]
        after: bool,
    },
    /// Toggles strong or emphasised text over a range, or the word around
    /// an empty one, as Ctrl+B and Ctrl+I do.
    ToggleEmphasis {
        /// The bytes styled.
        range: Range<usize>,
        /// `strong` or `emph`.
        style: EmphasisStyle,
    },
    /// Makes the block at an offset a paragraph, a heading or an item.
    SetBlockKind {
        /// The offset, in the block's first paragraph.
        at: usize,
        /// `paragraph`, `heading`, `list` or `enum`.
        kind: BlockStyle,
        /// A heading's level, from 1; 1 where it is not given.
        #[serde(default)]
        level: Option<u8>,
    },
    /// Nests the list item at an offset under the item before it, or lifts
    /// it out of the item around it, as Tab and Shift+Tab do.
    IndentItem {
        /// The offset, in the item's first paragraph.
        at: usize,
        /// Whether it is lifted out rather than nested.
        #[serde(default)]
        outdent: bool,
    },
    /// Inserts an empty row above or below the pipe row of a grid at an
    /// offset (#150).
    InsertRow {
        /// The offset, in the row.
        at: usize,
        /// Whether it goes below the row rather than above.
        #[serde(default)]
        below: bool,
    },
    /// Deletes the pipe row of a grid at an offset, with its line.
    DeleteRow {
        /// The offset, in the row.
        at: usize,
    },
    /// Inserts an empty column left or right of the cell of a pipe row at
    /// an offset, in every row of its grid and its `column-tracks`.
    InsertColumn {
        /// The offset, in the cell.
        at: usize,
        /// Whether it goes right of the cell rather than left.
        #[serde(default)]
        right: bool,
    },
    /// Deletes the column of the cell of a pipe row at an offset.
    DeleteColumn {
        /// The offset, in the cell.
        at: usize,
    },
    /// Merges the cells of a table from the one at the range's start to
    /// the one at its end into one that spans them
    /// ([`Transaction::merge_cells`]).
    MergeCells {
        /// From a byte in the first cell to a byte in the last.
        range: Range<usize>,
    },
    /// Splits a table cell that spans columns or rows into one per place
    /// ([`Transaction::split_cell`]).
    SplitCell {
        /// The offset, in the cell.
        at: usize,
    },
}

/// The emphasis [`Op::ToggleEmphasis`] toggles.
#[derive(Debug, Copy, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EmphasisStyle {
    /// Strong text, `*..*`.
    Strong,
    /// Emphasised text, `_.._`.
    Emph,
}

/// The kind of block [`Op::SetBlockKind`] makes.
#[derive(Debug, Copy, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlockStyle {
    /// A paragraph.
    Paragraph,
    /// A heading of the op's level.
    Heading,
    /// A bullet list item.
    List,
    /// A numbered list item.
    Enum,
}

impl Op {
    /// The world's node the operation names, if any.
    fn node(&self) -> Option<NonZeroU64> {
        match self {
            Self::SetField { node, .. }
            | Self::RemoveField { node, .. }
            | Self::SetClass { node, .. }
            | Self::SetHint { node, .. }
            | Self::DeleteNode { node }
            | Self::MoveNode { node, .. } => Some(*node),
            _ => None,
        }
    }

    /// Makes the operation, with `node` the buffer's id of its node.
    fn apply(&self, tx: &mut Transaction<'_>, node: Option<NodeId>) -> Result<(), EditError> {
        let node = || node.expect("operations that name nodes have one");
        match self {
            Self::EditSource { range, text } => tx.edit_source(range.clone(), text),
            Self::InsertText { at, text } => tx.insert_text(*at, text),
            Self::ReplaceText { range, text } => tx.replace_text(range.clone(), text),
            Self::ReplaceSelection {
                range,
                text,
                shown,
                objects,
            } => {
                let shown = Shown {
                    ranges: shown.as_deref(),
                    objects: *objects,
                };
                tx.replace_selection(range.clone(), text, shown)
            }
            Self::InsertMarkup {
                range,
                lines,
                names,
                shown,
            } => {
                let shown = Shown {
                    ranges: shown.as_deref(),
                    objects: true,
                };
                tx.insert_markup(range.clone(), lines, names, shown)
            }
            Self::SplitBlock { at } => tx.split_block(*at),
            Self::JoinBlocks { at } => tx.join_blocks(*at),
            Self::DeleteRange { range } => tx.delete_range(range.clone()),
            Self::InsertCall { range, source } => tx.insert_call(range.clone(), source),
            Self::InsertElement {
                at,
                callee,
                fields,
                body,
            } => {
                let fields: Vec<(&str, &str)> = fields
                    .iter()
                    .map(|(n, v)| (n.as_str(), v.as_str()))
                    .collect();
                tx.insert_element(*at, callee, &fields, body.as_deref())
            }
            Self::SetField { field, value, .. } => tx.set_field(node(), field, value),
            Self::RemoveField { field, .. } => tx.remove_field(node(), field),
            Self::SetClass { classes, .. } => {
                let classes: Vec<&str> = classes.iter().map(String::as_str).collect();
                tx.set_class(node(), &classes)
            }
            Self::SetHint { hint, value, .. } => tx.set_hint(node(), hint, value.as_deref()),
            Self::SetLabel { range, label } => tx.set_label(range.clone(), label.as_deref()),
            Self::WrapIn { range, callee } => tx.wrap_in(range.clone(), callee),
            Self::DeleteNode { .. } => tx.delete_node(node()),
            Self::MoveNode { to, .. } => tx.move_node(node(), *to),
            Self::ToggleEmphasis { range, style } => tx.toggle_emphasis(
                range.clone(),
                match style {
                    EmphasisStyle::Strong => Emphasis::Strong,
                    EmphasisStyle::Emph => Emphasis::Emph,
                },
            ),
            Self::SetBlockKind { at, kind, level } => tx.set_block_kind(
                *at,
                match kind {
                    BlockStyle::Paragraph => BlockKind::Paragraph,
                    BlockStyle::Heading => BlockKind::Heading(level.unwrap_or(1)),
                    BlockStyle::List => BlockKind::List,
                    BlockStyle::Enum => BlockKind::Enum,
                },
            ),
            Self::IndentItem { at, outdent } => tx.indent_item(*at, *outdent),
            Self::InsertRow { at, below } => tx.insert_row(*at, *below),
            Self::DeleteRow { at } => tx.delete_row(*at),
            Self::InsertColumn { at, right } => tx.insert_column(*at, *right),
            Self::DeleteColumn { at } => tx.delete_column(*at),
            Self::MergeCells { range } => tx.merge_cells(range.start, range.end),
            Self::SplitCell { at } => tx.split_cell(*at),
            Self::MoveBlocks {
                first,
                last,
                to,
                after,
            } => tx.move_blocks(*first, *last, *to, *after),
        }
    }
}

/// One replacement of an edit, in the text before it.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct Replacement {
    /// The first byte replaced.
    pub start: usize,
    /// The byte after the last replaced.
    pub end: usize,
    /// What replaces them.
    pub text: String,
}

/// What a call that changes a buffer did: the editing event a host passes
/// to its views.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditEvent {
    /// The source's path.
    pub path: String,
    /// The edits made, in order, each a list of replacements on the text
    /// the one before left; empty when nothing changed.
    pub changes: Vec<Vec<Replacement>>,
    /// The buffer's state after them.
    pub state: BufferState,
}

/// The state of a buffer that a host's interface shows.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferState {
    /// The revision; equal revisions have equal text.
    pub revision: u64,
    /// Whether the text differs from the saved text.
    pub modified: bool,
    /// The label of the step undo would take back.
    pub undo_label: Option<String>,
    /// The label of the step redo would make again.
    pub redo_label: Option<String>,
    /// Whether an input method's composition is in progress: its text is
    /// in the buffer, outside the history, until it ends.
    pub composing: bool,
}

/// Copied markup ([`Editing::copy_markup`]).
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct CopiedMarkup {
    /// The markup of each block the selection reaches into.
    pub lines: Vec<String>,
    /// The names it uses that the file it was copied from defines.
    pub names: Vec<String>,
}

/// What an autosave did ([`Editing::autosave`]).
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Autosave {
    /// The paths saved, in path order.
    pub saved: Vec<String>,
    /// The buffers due that could not be saved, in path order; they stay
    /// modified, so the next autosave tries again.
    pub failed: Vec<SaveFailure>,
}

/// A buffer an autosave could not save.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveFailure {
    /// The source's path.
    pub path: String,
    /// Why, as the error of a save would say it.
    pub message: String,
}

/// What a change in the host's store did ([`Editing::store_changed`]).
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreEvent {
    /// The project paths whose contents the project now has differently.
    pub changed: Vec<String>,
    /// What happened to each open buffer at or under the paths.
    pub buffers: Vec<BufferChange>,
    /// The errors of a `folio.toml` or `folio.lock` the project did not
    /// take, one per line; the project keeps the last valid one.
    pub errors: Option<String>,
}

/// What a change in the store did to one open buffer.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferChange {
    /// The source's path.
    pub path: String,
    /// `unchanged` (the store holds what the buffer saved, such as its own
    /// write), `reloaded` (an unmodified buffer took the store's text),
    /// `conflict` (a modified buffer kept its text, for the host to ask
    /// about) or `removed` (the file is gone and the unmodified buffer was
    /// closed).
    pub change: &'static str,
    /// The editing event of the buffer, with the reload's edits; `null`
    /// for a closed buffer.
    pub event: Option<EditEvent>,
}

/// The buffers a host opened on its project's sources.
#[derive(Debug, Default)]
pub struct Editing {
    pub(crate) editor: Editor,
}

impl Editing {
    /// No buffers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a buffer on a source of the host's project, its text taken
    /// as saved, or keeps one open. Answers its state.
    pub fn open(&mut self, host: &Host, path: &str) -> HostResult<BufferState> {
        self.editor.open(host.world(), path).map_err(error)?;
        self.state(path)
    }

    /// Closes a buffer and its history; whether one was open.
    pub fn close(&mut self, path: &str) -> bool {
        self.editor.close(path)
    }

    /// The text of an open buffer.
    pub fn text(&self, path: &str) -> HostResult<String> {
        self.buffer(path).map(|b| b.text().to_owned())
    }

    /// The state of an open buffer.
    pub fn state(&self, path: &str) -> HostResult<BufferState> {
        let buffer = self.buffer(path)?;
        Ok(BufferState {
            revision: buffer.revision(),
            modified: buffer.is_modified(),
            undo_label: buffer.undo_label().map(str::to_owned),
            redo_label: buffer.redo_label().map(str::to_owned),
            composing: buffer.is_composing(),
        })
    }

    /// Records that the host saved the buffer's text to its file.
    pub fn saved(&mut self, path: &str) -> HostResult<BufferState> {
        self.editor
            .buffer_mut(path)
            .ok_or_else(|| error(format!("`{path}` is not open for editing")))?
            .saved();
        self.state(path)
    }

    /// Runs `ops` as one transaction named `label`; with a `group`, merged
    /// into the last step of the same group, as the letters of a typed
    /// word are. A refused operation leaves the buffer and the project as
    /// they were.
    pub fn transact(
        &mut self,
        host: &mut Host,
        path: &str,
        label: &str,
        group: Option<u64>,
        ops: &[Op],
    ) -> HostResult<EditEvent> {
        // Nodes by the buffer's ids, which last through the transaction.
        let nodes = ops
            .iter()
            .map(|op| {
                op.node()
                    .map(|raw| {
                        self.editor
                            .buffer_node(host.world(), path, NodeId::from_raw(raw))
                            .ok_or_else(|| error(format!("no node {raw} in `{path}`")))
                    })
                    .transpose()
            })
            .collect::<HostResult<Vec<_>>>()?;
        let changes = self
            .editor
            .transact(host.world_mut(), path, label, group, |tx| {
                ops.iter()
                    .zip(&nodes)
                    .try_for_each(|(op, node)| op.apply(tx, *node))
            })
            .map_err(error)?;
        self.event(path, changes)
    }

    /// The markup of a selection of an open buffer, of which the pages show
    /// the ranges `shown`, for [`Op::InsertMarkup`]; `None` where it is
    /// plain text alone.
    pub fn copy_markup(
        &self,
        host: &Host,
        path: &str,
        range: Range<usize>,
        shown: &[Range<usize>],
    ) -> HostResult<Option<CopiedMarkup>> {
        self.buffer(path)?;
        let copied = self.editor.copy_markup(host.world(), path, range, shown);
        Ok(copied.map(|f| CopiedMarkup {
            lines: f.lines.iter().map(ToString::to_string).collect(),
            names: f.names.iter().map(ToString::to_string).collect(),
        }))
    }

    /// Undoes the last step of a buffer.
    pub fn undo(&mut self, host: &mut Host, path: &str) -> HostResult<EditEvent> {
        let changes = self.editor.undo(host.world_mut(), path).map_err(error)?;
        self.event(path, changes.unwrap_or_default())
    }

    /// Redoes the last undone step of a buffer.
    pub fn redo(&mut self, host: &mut Host, path: &str) -> HostResult<EditEvent> {
        let changes = self.editor.redo(host.world_mut(), path).map_err(error)?;
        self.event(path, changes.unwrap_or_default())
    }

    /// Starts or updates an input method's composition in a buffer: `text`,
    /// all that is composed so far, in place of `range` of the text as it
    /// was before the composition began, as a provisional transaction
    /// outside the history (EditContext, SPEC §12.4).
    pub fn compose(
        &mut self,
        host: &mut Host,
        path: &str,
        range: Range<usize>,
        text: &str,
    ) -> HostResult<EditEvent> {
        let changes = self
            .editor
            .compose(host.world_mut(), path, range, text)
            .map_err(error)?;
        self.event(path, changes)
    }

    /// Ends a buffer's composition: committed as one transaction named
    /// `label` (merged into `group`'s last step, if given), or taken back.
    pub fn end_composition(
        &mut self,
        host: &mut Host,
        path: &str,
        label: &str,
        group: Option<u64>,
        commit: bool,
    ) -> HostResult<EditEvent> {
        let changes = self
            .editor
            .end_composition(host.world_mut(), path, label, group, commit)
            .map_err(error)?;
        self.event(path, changes)
    }

    /// Saves a buffer through the store (SPEC §12.4): its text written,
    /// the project in step and the buffer marked saved. Answers its state.
    pub fn save(
        &mut self,
        host: &mut Host,
        store: &mut dyn SourceStore,
        path: &str,
    ) -> HostResult<BufferState> {
        self.editor
            .save(store, host.world_mut(), path)
            .map_err(error)?;
        self.state(path)
    }

    /// Saves every modified buffer through the store when the editor has
    /// been idle for `idle` by the host's clock, at least
    /// [`folio::edit::AUTOSAVE_IDLE`]: the paths saved, and those that
    /// could not be, with why. One that fails does not stop the others.
    pub fn autosave(
        &mut self,
        host: &mut Host,
        store: &mut dyn SourceStore,
        idle: Duration,
    ) -> Autosave {
        let autosaved = self.editor.autosave(store, host.world_mut(), idle);
        Autosave {
            saved: autosaved.saved,
            failed: autosaved
                .failed
                .into_iter()
                .map(|(path, error)| SaveFailure {
                    path,
                    message: error.to_string(),
                })
                .collect(),
        }
    }

    /// Takes in the paths the store says changed outside the editor
    /// ([`folio::edit::Editor::store_changed`]): the project is brought in
    /// step, and each open buffer at or under them is unchanged, reloaded,
    /// in conflict or closed.
    pub fn store_changed(
        &mut self,
        host: &mut Host,
        store: &mut dyn SourceStore,
        paths: &[&str],
    ) -> HostResult<StoreEvent> {
        let changes = self
            .editor
            .store_changed(store, host.world_mut(), paths)
            .map_err(error)?;
        // The buffers changed whether or not the project took a new
        // manifest, so the host hears of both.
        let errors = changes
            .update
            .errors
            .map(|errors| crate::store::load_error(folio::loader::LoadError::Project(errors)).0);
        let mut buffers = Vec::new();
        for (path, change) in changes.buffers {
            let (kind, edits) = match change {
                StoreChange::Reloaded(edits) => ("reloaded", vec![edits]),
                StoreChange::Conflict => ("conflict", Vec::new()),
                StoreChange::Removed => ("removed", Vec::new()),
                _ => ("unchanged", Vec::new()),
            };
            let event = if kind == "removed" {
                None
            } else {
                Some(self.event(&path, edits)?)
            };
            buffers.push(BufferChange {
                path,
                change: kind,
                event,
            });
        }
        Ok(StoreEvent {
            changed: changes.update.changed.into_iter().collect(),
            buffers,
            errors,
        })
    }

    pub(crate) fn buffer(&self, path: &str) -> HostResult<&folio::edit::Buffer> {
        self.editor
            .buffer(path)
            .ok_or_else(|| error(format!("`{path}` is not open for editing")))
    }

    pub(crate) fn event(&self, path: &str, changes: Vec<Edits>) -> HostResult<EditEvent> {
        let changes = changes
            .iter()
            .map(|edits| {
                edits
                    .iter()
                    .map(|e| Replacement {
                        start: e.range.start,
                        end: e.range.end,
                        text: e.text.to_string(),
                    })
                    .collect()
            })
            .collect();
        Ok(EditEvent {
            path: path.to_owned(),
            changes,
            state: self.state(path)?,
        })
    }
}
