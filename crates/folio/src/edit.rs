//! Editing a world's sources through `folio-edit` (SPEC §12.4, "Editable
//! model").
//!
//! An [`Editor`] holds a [`Buffer`] for each source a host opened. A
//! transaction, undo or redo changes the buffer first and then makes the
//! same edits on the world's source, range by range, back to front as the
//! buffer makes them, so a recompile sees the new text and reparses only
//! what changed. The buffer then takes the world's syntax tree
//! ([`Buffer::adopt`]), so that spans in the world's pages and span maps
//! are the buffer's too.
//!
//! Transactions are checked against the element schemas the world's builds
//! use ([`WorldSchemas`]): the built-in elements, the project's own
//! `#element` declarations and the components in use, unqualified names
//! resolved as the file's scope resolves them.
//!
//! Node ids differ between the world and a buffer: the page view and the
//! inspector know nodes by the world's ids ([`World::node_id`]), and a
//! transaction by the buffer's. [`Editor::buffer_node`] and
//! [`Editor::world_node`] translate between them through the span both
//! trees share.

use std::collections::BTreeMap;
use std::fmt::{self, Display};

use ecow::EcoString;
use folio_component::ElementSchema;
use folio_syntax::NodeId;
pub use folio_syntax::fmt::{Edit, Edits};

use crate::{World, WorldError};

pub use folio_edit::{
    AUTOSAVE_IDLE, Buffer, DiskChange, EditError, FileKind as SourceKind, Patch, Transaction,
};

/// The element schemas of a world, as transactions check them.
#[derive(Clone, Copy)]
pub struct WorldSchemas<'a>(&'a World);

impl<'a> WorldSchemas<'a> {
    /// The schemas of a world's elements.
    pub fn new(world: &'a World) -> Self {
        Self(world)
    }
}

impl fmt::Debug for WorldSchemas<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WorldSchemas(..)")
    }
}

impl folio_edit::Schemas for WorldSchemas<'_> {
    fn element(&self, callee: &str) -> Option<&ElementSchema> {
        let (namespace, name) = match callee.rsplit_once('.') {
            Some((namespace, name)) => (Some(namespace), name),
            None => (None, callee),
        };
        let world = self.0;
        let element = crate::definition::resolve_element(world, namespace, name)?;
        folio_core::model::schema(world.db(), world.project(), &element)
    }
}

/// Why the editor refused a call. A refused call leaves the buffer and
/// the world as they were, with one exception that no buffer's own edits
/// give cause to: where the world cannot take the buffer's new text
/// ([`Self::World`], or [`Self::Diverged`] after the edit), the buffer
/// keeps the step, and the host closes it and opens it again.
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum EditorError {
    /// The world has no source at the path.
    NoSource(EcoString),
    /// No buffer is open for the path.
    NotOpen(EcoString),
    /// The world's text of the source is no longer the buffer's: the host
    /// set it another way, such as [`World::set_source`]. Close the buffer
    /// and open it again.
    Diverged(EcoString),
    /// The transaction refused an operation.
    Edit(EditError),
    /// The world refused an edit.
    World(EcoString),
}

impl Display for EditorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSource(path) => write!(f, "the project has no source `{path}`"),
            Self::NotOpen(path) => write!(f, "`{path}` is not open for editing"),
            Self::Diverged(path) => {
                write!(f, "`{path}` was changed outside the editor; open it again")
            }
            Self::Edit(error) => error.fmt(f),
            Self::World(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for EditorError {}

impl From<EditError> for EditorError {
    fn from(error: EditError) -> Self {
        Self::Edit(error)
    }
}

impl From<WorldError> for EditorError {
    fn from(error: WorldError) -> Self {
        Self::World(error.to_string().into())
    }
}

/// The open buffers of a world's sources, by path.
#[derive(Debug, Default, Clone)]
pub struct Editor {
    buffers: BTreeMap<EcoString, Buffer>,
}

impl Editor {
    /// An editor with no open buffers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a buffer on a source of the world, its text marked as saved,
    /// or leaves one open as it is. A `.fsty` path is a stylesheet.
    pub fn open(&mut self, world: &World, path: &str) -> Result<&Buffer, EditorError> {
        let source = world
            .source(path)
            .ok_or_else(|| EditorError::NoSource(path.into()))?;
        let kind = if path.ends_with(".fsty") {
            SourceKind::Stylesheet
        } else {
            SourceKind::Content
        };
        Ok(self
            .buffers
            .entry(path.into())
            .or_insert_with(|| Buffer::from_source(kind, source, true)))
    }

    /// Closes a buffer, with its history. Returns whether one was open.
    pub fn close(&mut self, path: &str) -> bool {
        self.buffers.remove(path).is_some()
    }

    /// The buffer open for a path.
    pub fn buffer(&self, path: &str) -> Option<&Buffer> {
        self.buffers.get(path)
    }

    /// The buffer open for a path, for the saving calls of
    /// [`Buffer`] ([`Buffer::saved`], [`Buffer::disk_changed`]). Edits
    /// that change its text go through [`Self::transact`], so that the
    /// world follows.
    pub fn buffer_mut(&mut self, path: &str) -> Option<&mut Buffer> {
        self.buffers.get_mut(path)
    }

    /// The paths of the open buffers, in path order.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.buffers.keys().map(EcoString::as_str)
    }

    /// The buffer's id of the node the world knows by `id`, in the source
    /// at `path`.
    pub fn buffer_node(&self, world: &World, path: &str, id: NodeId) -> Option<NodeId> {
        let buffer = self.buffers.get(path)?;
        buffer.node_id(world.node_span(id)?)
    }

    /// The world's id of the node the buffer at `path` knows by `id`.
    pub fn world_node(&self, world: &World, path: &str, id: NodeId) -> Option<NodeId> {
        let buffer = self.buffers.get(path)?;
        world.node_id(buffer.node_span(id)?)
    }

    /// Runs a transaction on the buffer at `path` (see
    /// [`Buffer::transact`]), checked against the world's schemas, then
    /// makes its edits on the world's source. With a `group`, it merges
    /// into the last step of the same group ([`Buffer::transact_grouped`]).
    ///
    /// Returns the edits made, in order, each on the text the one before
    /// left, so views can follow.
    pub fn transact(
        &mut self,
        world: &mut World,
        path: &str,
        label: &str,
        group: Option<u64>,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>,
    ) -> Result<Vec<Edits>, EditorError> {
        let buffer = self.checked(world, path)?;
        let schemas = WorldSchemas::new(world);
        let changes = match group {
            Some(group) => buffer.transact_grouped(&schemas, label, group, f)?,
            None => buffer.transact(&schemas, label, f)?,
        };
        follow(world, path, buffer, &changes)?;
        Ok(changes)
    }

    /// Undoes the last step of the buffer at `path` in the buffer and the
    /// world; the text is byte for byte what it was before the step.
    /// Returns the edits made, or `None` with nothing to undo.
    pub fn undo(
        &mut self,
        world: &mut World,
        path: &str,
    ) -> Result<Option<Vec<Edits>>, EditorError> {
        let buffer = self.checked(world, path)?;
        let Some(changes) = buffer.undo() else {
            return Ok(None);
        };
        follow(world, path, buffer, &changes)?;
        Ok(Some(changes))
    }

    /// Redoes the last undone step of the buffer at `path` in the buffer
    /// and the world. Returns the edits made, or `None` with nothing to
    /// redo.
    pub fn redo(
        &mut self,
        world: &mut World,
        path: &str,
    ) -> Result<Option<Vec<Edits>>, EditorError> {
        let buffer = self.checked(world, path)?;
        let Some(changes) = buffer.redo() else {
            return Ok(None);
        };
        follow(world, path, buffer, &changes)?;
        Ok(Some(changes))
    }

    /// The open buffer at `path`, checked to hold the world's text.
    fn checked(&mut self, world: &World, path: &str) -> Result<&mut Buffer, EditorError> {
        let buffer = self
            .buffers
            .get_mut(path)
            .ok_or_else(|| EditorError::NotOpen(path.into()))?;
        match world.source(path) {
            Some(source) if source.text() == buffer.text() => Ok(buffer),
            Some(_) => Err(EditorError::Diverged(path.into())),
            None => Err(EditorError::NoSource(path.into())),
        }
    }
}

/// Makes a buffer's edits on the world's source, as the buffer made them,
/// then hands the buffer the world's tree. Should the world refuse an
/// edit, which a buffer's own edits never give it cause to, the world
/// takes the buffer's text whole.
fn follow(
    world: &mut World,
    path: &str,
    buffer: &mut Buffer,
    changes: &[Edits],
) -> Result<(), EditorError> {
    let mut refused = false;
    'edits: for edits in changes {
        // Back to front, so each range is still a range of the text.
        for edit in edits.iter().rev() {
            if world
                .edit_source(path, edit.range.clone(), &edit.text)
                .is_err()
            {
                refused = true;
                break 'edits;
            }
        }
    }
    if refused {
        world.set_source(path, buffer.text())?;
    }
    let source = world
        .source(path)
        .ok_or_else(|| EditorError::NoSource(path.into()))?;
    if !buffer.adopt(source) {
        return Err(EditorError::Diverged(path.into()));
    }
    Ok(())
}
