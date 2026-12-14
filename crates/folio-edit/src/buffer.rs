//! The authoritative buffer of one open file, its history and its saving
//! rules (SPEC §12.4, "Editable model").

use std::time::Duration;

use ecow::EcoString;
use folio_syntax::fmt::Edits;
use folio_syntax::{FileId, NodeId, NodeIds, Source, Span};

use crate::EditError;
use crate::patch::{Patch, diff};
use crate::schema::Schemas;
use crate::transaction::Transaction;

/// How long a modified buffer stays idle before autosave writes it.
pub const AUTOSAVE_IDLE: Duration = Duration::from_secs(1);

/// What a file holds, which decides how its text is parsed.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum FileKind {
    /// Content markup, a `.fol` file.
    Content,
    /// A stylesheet, a `.fsty` file.
    Stylesheet,
}

/// The text of one open file, the only copy that views edit.
///
/// The page view and the source pane both change it through transactions
/// ([`Buffer::transact`]), so they cannot diverge, and both share its one
/// undo stack. Nodes keep their [`NodeId`]s across edits through the tree
/// diff of `folio-syntax`; undo does not rely on them, since it replays
/// inverse text patches.
#[derive(Clone)]
pub struct Buffer {
    pub(crate) source: Source,
    pub(crate) ids: NodeIds,
    kind: FileKind,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The revision the text is at. Each committed transaction, undo and
    /// redo moves to a revision; undo and redo return to earlier ones.
    revision: u64,
    /// The last revision handed out.
    last_revision: u64,
    /// The revision whose text is on disk, if any is.
    saved: Option<u64>,
    /// The text last read from or written to disk.
    disk: Option<EcoString>,
}

/// One entry of the history: the patches a transaction made, in order.
#[derive(Debug, Clone)]
struct Step {
    label: EcoString,
    patches: Vec<Patch>,
    /// The group of edits the step was made in, if any.
    group: Option<u64>,
    before: u64,
    after: u64,
}

/// What a change of a file on disk did to its buffer
/// ([`Buffer::disk_changed`]).
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum DiskChange {
    /// The file holds what the buffer last read or wrote, such as Folio's
    /// own write coming back through the watcher: nothing to do.
    Unchanged,
    /// The buffer was unmodified and now holds the file's text; the edits
    /// made it, so views can follow. The reload is a step of the history.
    Reloaded(Edits),
    /// The buffer has unsaved edits and was left as it is: the host asks
    /// the user, then calls [`Buffer::reload`] or saves over the file.
    Conflict,
}

impl Buffer {
    /// The buffer of a file opened with the text on disk.
    pub fn open(id: FileId, kind: FileKind, text: impl Into<String>) -> Self {
        let text = text.into();
        let disk = Some(EcoString::from(text.as_str()));
        Self {
            saved: Some(0),
            disk,
            ..Self::new(id, kind, text)
        }
    }

    /// The buffer of a file that is not on disk yet.
    pub fn new(id: FileId, kind: FileKind, text: impl Into<String>) -> Self {
        let source = match kind {
            FileKind::Content => Source::new(id, text.into()),
            FileKind::Stylesheet => Source::stylesheet(id, text.into()),
        };
        let mut ids = NodeIds::new();
        ids.insert(source.root());
        Self {
            source,
            ids,
            kind,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            last_revision: 0,
            saved: None,
            disk: None,
        }
    }

    /// The buffer of a file whose text and syntax tree a host already
    /// holds, as a compiler's world does, so that the buffer's spans are
    /// the host's: `on_disk` marks the text as the file's saved text.
    pub fn from_source(kind: FileKind, source: Source, on_disk: bool) -> Self {
        let mut ids = NodeIds::new();
        ids.insert(source.root());
        let disk = on_disk.then(|| EcoString::from(source.text()));
        Self {
            source,
            ids,
            kind,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            last_revision: 0,
            saved: on_disk.then_some(0),
            disk,
        }
    }

    /// Takes the host's syntax tree of the buffer's current text, so that
    /// the spans of both agree after the host made the same edits; node
    /// ids carry over by the tree diff. Returns `false`, changing nothing,
    /// where the source is another file's or holds other text.
    pub fn adopt(&mut self, source: Source) -> bool {
        if source.id() != self.source.id() || source.text() != self.source.text() {
            return false;
        }
        let old = self.source.root().clone();
        self.source = source;
        self.ids.update(&old, self.source.root());
        true
    }

    /// The file's id.
    pub fn id(&self) -> FileId {
        self.source.id()
    }

    /// What the file holds.
    pub fn kind(&self) -> FileKind {
        self.kind
    }

    /// The text.
    pub fn text(&self) -> &str {
        self.source.text()
    }

    /// The text with its syntax tree.
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// The id of the node with a span in the current tree.
    pub fn node_id(&self, span: Span) -> Option<NodeId> {
        self.ids.id(span)
    }

    /// The span of a node in the current tree, if it still lives.
    pub fn node_span(&self, id: NodeId) -> Option<Span> {
        self.ids.span(id)
    }

    /// The revision the text is at. Equal revisions have equal text.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Runs a transaction: the operations `f` makes on the buffer are one
    /// step of the history, undone and redone together. If `f` fails, the
    /// buffer is left as it was and the error returned.
    ///
    /// Returns the edits the transaction made, in the order made, each on
    /// the text the one before left, so views can follow; none if it
    /// changed nothing, which adds no step.
    pub fn transact(
        &mut self,
        schemas: &dyn Schemas,
        label: impl Into<EcoString>,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>,
    ) -> Result<Vec<Edits>, EditError> {
        self.transact_in(schemas, label, None, f)
    }

    /// Runs a transaction as [`transact`](Self::transact) does, merged into
    /// the last step of the history where that step was made in the same
    /// `group`, so that undo takes them back together: the characters of a
    /// word typed one by one, say. The host chooses groups; it starts a new
    /// one where the caret moves, typing pauses or another kind of edit
    /// comes between. A step is not merged into once the buffer was saved after
    /// it, or while an undone step could be redone.
    pub fn transact_grouped(
        &mut self,
        schemas: &dyn Schemas,
        label: impl Into<EcoString>,
        group: u64,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>,
    ) -> Result<Vec<Edits>, EditError> {
        self.transact_in(schemas, label, Some(group), f)
    }

    fn transact_in(
        &mut self,
        schemas: &dyn Schemas,
        label: impl Into<EcoString>,
        group: Option<u64>,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>,
    ) -> Result<Vec<Edits>, EditError> {
        let before = (self.source.clone(), self.ids.clone());
        let mut tx = Transaction::new(self, schemas);
        let result = f(&mut tx);
        let patches = tx.finish();
        if let Err(error) = result {
            (self.source, self.ids) = before;
            return Err(error);
        }
        let patches: Vec<Patch> = patches.into_iter().filter(|p| !p.is_empty()).collect();
        if patches.is_empty() {
            return Ok(Vec::new());
        }
        let changes = patches.iter().map(|p| p.forward().clone()).collect();
        self.push(label.into(), patches, group);
        Ok(changes)
    }

    /// Whether there is a step to undo.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether there is a step to redo.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The label of the step [`undo`](Self::undo) would undo.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    /// The label of the step [`redo`](Self::redo) would redo.
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    /// Undoes the last step, returning the edits made, in order; `None` if
    /// there is nothing to undo. The text is byte for byte what it was
    /// before the step.
    pub fn undo(&mut self) -> Option<Vec<Edits>> {
        let step = self.undo.pop()?;
        let mut changes = Vec::with_capacity(step.patches.len());
        for patch in step.patches.iter().rev() {
            self.apply(patch.inverse());
            changes.push(patch.inverse().clone());
        }
        self.revision = step.before;
        self.redo.push(step);
        Some(changes)
    }

    /// Redoes the last undone step, returning the edits made, in order;
    /// `None` if there is nothing to redo.
    pub fn redo(&mut self) -> Option<Vec<Edits>> {
        let step = self.redo.pop()?;
        let mut changes = Vec::with_capacity(step.patches.len());
        for patch in &step.patches {
            self.apply(patch.forward());
            changes.push(patch.forward().clone());
        }
        self.revision = step.after;
        self.undo.push(step);
        Some(changes)
    }

    /// Whether the text differs from what is on disk: a file never saved,
    /// or one edited since it was opened, saved or reloaded. Undoing back
    /// to the saved text makes it unmodified again.
    pub fn is_modified(&self) -> bool {
        self.saved != Some(self.revision)
    }

    /// Records that the host wrote the buffer's current text to its file.
    pub fn saved(&mut self) {
        self.saved = Some(self.revision);
        self.disk = Some(self.text().into());
    }

    /// Whether autosave should write the buffer now, after `idle` without
    /// edits: when it is modified and has been idle for
    /// [`AUTOSAVE_IDLE`]. The host keeps the clock, so the buffer reads no
    /// time of its own.
    pub fn autosave_due(&self, idle: Duration) -> bool {
        self.is_modified() && idle >= AUTOSAVE_IDLE
    }

    /// Takes in what the watcher read from the buffer's file. Folio's own
    /// writes, which hold the text last written, change nothing; another
    /// change reloads an unmodified buffer and leaves a modified one as it
    /// is, for the host to ask about.
    pub fn disk_changed(&mut self, on_disk: &str) -> DiskChange {
        if self.disk.as_deref() == Some(on_disk) {
            return DiskChange::Unchanged;
        }
        if self.is_modified() {
            return DiskChange::Conflict;
        }
        DiskChange::Reloaded(self.reload(on_disk))
    }

    /// Replaces the text with what is on disk, as one step of the history
    /// that undo can take back, and marks it saved. Returns the edit made:
    /// the bytes between the common prefix and suffix of the two texts.
    pub fn reload(&mut self, on_disk: &str) -> Edits {
        let edits = diff(self.text(), on_disk);
        if !edits.is_empty() {
            let patch = Patch::new(self.text(), edits.clone())
                .expect("a diff lies on character boundaries");
            self.apply(patch.forward());
            self.push("Reload from disk".into(), vec![patch], None);
        }
        self.disk = Some(on_disk.into());
        self.saved = Some(self.revision);
        edits
    }

    /// Adds a step to the history, or merges the patches into the last
    /// step where both are of the same group (see
    /// [`transact_grouped`](Self::transact_grouped)).
    fn push(&mut self, label: EcoString, mut patches: Vec<Patch>, group: Option<u64>) {
        self.last_revision += 1;
        let saved_at_last = self.saved == Some(self.revision);
        if let Some(last) = self.undo.last_mut()
            && group.is_some()
            && last.group == group
            && last.after == self.revision
            && self.redo.is_empty()
            && !saved_at_last
        {
            last.patches.append(&mut patches);
            last.after = self.last_revision;
            self.revision = last.after;
            return;
        }
        let step = Step {
            label,
            patches,
            group,
            before: self.revision,
            after: self.last_revision,
        };
        self.revision = step.after;
        self.redo.clear();
        self.undo.push(step);
    }

    /// Makes edits on the text, reparsing it and carrying node ids over.
    pub(crate) fn apply(&mut self, edits: &Edits) {
        let old = self.source.root().clone();
        // Back to front, so each range is still a range of the text.
        for edit in edits.iter().rev() {
            self.source.edit(edit.range.clone(), &edit.text);
        }
        self.ids.update(&old, self.source.root());
    }
}

impl std::fmt::Debug for Buffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Buffer")
            .field("id", &self.id())
            .field("kind", &self.kind)
            .field("revision", &self.revision)
            .field("modified", &self.is_modified())
            .field("undo", &self.undo.len())
            .field("redo", &self.redo.len())
            .finish_non_exhaustive()
    }
}
