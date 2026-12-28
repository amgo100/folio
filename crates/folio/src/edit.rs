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
//!
//! Saving follows §12.4 over a [`SourceStore`], so Studio on a folder (the
//! project's [`crate::loader::Loader`] is a store) and a host that keeps
//! its project in a store of its own save alike: [`Editor::save`] writes a
//! buffer through the store, [`Editor::autosave`] writes the buffers idle
//! for [`AUTOSAVE_IDLE`], and [`Editor::store_changed`] takes in the paths
//! the store says changed: Folio's own writes change nothing, an
//! unmodified buffer reloads and a modified one is a conflict that keeps
//! its text, in the buffer and in the world.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display};
use std::ops::Range;
use std::time::Duration;

use ecow::EcoString;
use folio_component::ElementSchema;
use folio_syntax::NodeId;
pub use folio_syntax::fmt::{Edit, Edits};

use crate::loader::{LoadError, Update};
use crate::store::{self, SourceStore};
use crate::{World, WorldError};

pub use folio_edit::{
    AUTOSAVE_IDLE, BlockKind, Buffer, DiskChange, EditError, Emphasis, FileKind as SourceKind,
    Fragment, Patch, Schemas, Shown, Transaction,
};
pub use folio_edit::{graphic, math};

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

impl Schemas for WorldSchemas<'_> {
    fn element(&self, callee: &str) -> Option<&ElementSchema> {
        let (namespace, name) = match callee.rsplit_once('.') {
            Some((namespace, name)) => (Some(namespace), name),
            None => (None, callee),
        };
        let world = self.0;
        let element = crate::definition::resolve_element(world, namespace, name)?;
        folio_core::model::editing_schema(world.db(), world.project(), &element)
    }

    /// A call whose name is the core's own is never a component's
    /// function. A script's binding of an unqualified name, which an
    /// equation also reads first, is not seen here, so a call of a closure
    /// named as a component's function is typed as the function's.
    fn math_function(&self, callee: &str) -> Option<folio_component::MathFunctionDecl> {
        if folio_core::eval::is_math_name(callee) {
            return None;
        }
        let world = self.0;
        let host = folio_core::db::component_host(world.db(), world.project()).as_ref()?;
        let name = folio_component::QualifiedName::new(callee)?;
        host.math_function(&name).ok().map(|f| f.item.clone())
    }

    /// The project's own elements are known only where they are imported.
    fn is_builtin(&self, name: &str, math: bool) -> bool {
        let world = self.0;
        folio_core::eval::is_global_name(world.db(), world.project(), name)
            || math && folio_core::eval::is_math_name(name)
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
    /// The store could not be read or written, or the file it holds has
    /// errors.
    Store(EcoString),
    /// The file changed in the store under the buffer's unsaved edits, so an
    /// autosave leaves both as they are.
    Conflict(EcoString),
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
            Self::Conflict(path) => write!(
                f,
                "`{path}` has unsaved edits and was changed outside the editor; \
                 save it to keep them, or reload it"
            ),
            Self::World(message) | Self::Store(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for EditorError {}

impl From<EditError> for EditorError {
    fn from(error: EditError) -> Self {
        Self::Edit(error)
    }
}

impl From<LoadError> for EditorError {
    fn from(error: LoadError) -> Self {
        Self::Store(error.to_string().into())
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
    /// The buffers whose file the store is known to have held: only such a
    /// file that is not there was removed, and another is new.
    stored: BTreeSet<EcoString>,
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
        self.stored.remove(path);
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

    /// The markup of the bytes `range` of the buffer at `path`, of which the
    /// pages show the ranges `shown`, to be pasted by
    /// [`Transaction::insert_markup`]; `None` where it is plain text.
    pub fn copy_markup(
        &self,
        world: &World,
        path: &str,
        range: Range<usize>,
        shown: &[Range<usize>],
    ) -> Option<Fragment> {
        let buffer = self.buffer(path)?;
        folio_edit::copy_markup(buffer.source(), &WorldSchemas::new(world), range, shown)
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

    /// Starts or updates a composition in the buffer at `path`
    /// ([`Buffer::compose`]): the text an input method is composing, put
    /// in the buffer and the world as a provisional transaction, outside
    /// the history. Returns the edits made.
    pub fn compose(
        &mut self,
        world: &mut World,
        path: &str,
        range: Range<usize>,
        text: &str,
    ) -> Result<Vec<Edits>, EditorError> {
        let buffer = self.checked(world, path)?;
        let changes = buffer.compose(range, text)?;
        follow(world, path, buffer, &changes)?;
        Ok(changes)
    }

    /// Ends the composition in the buffer at `path`, committing its text
    /// as one transaction (in `group`, if given) or taking it back
    /// ([`Buffer::end_composition`]), in the buffer and the world. Returns
    /// the edits made.
    pub fn end_composition(
        &mut self,
        world: &mut World,
        path: &str,
        label: &str,
        group: Option<u64>,
        commit: bool,
    ) -> Result<Vec<Edits>, EditorError> {
        let buffer = self.checked(world, path)?;
        let schemas = WorldSchemas::new(world);
        let changes = buffer.end_composition(&schemas, label, group, commit)?;
        follow(world, path, buffer, &changes)?;
        Ok(changes)
    }

    /// Saves the buffer at `path` through the store (SPEC §12.4): writes
    /// its text, brings the world in step, as [`store::save`] does, and
    /// marks the buffer saved, so its own write coming back through
    /// [`Self::store_changed`] changes nothing.
    ///
    /// A store that keeps other bytes than it was given, or none, leaves
    /// the world without the buffer's text: the save is then
    /// [`EditorError::Diverged`] or [`EditorError::NoSource`], and the
    /// buffer stays modified, so [`Self::store_changed`] on the path finds
    /// a conflict and puts its text back in the world. A buffer with a
    /// composition in progress is not saved ([`EditError::Composing`]):
    /// its provisional text is no text of the file.
    pub fn save(
        &mut self,
        store: &mut dyn SourceStore,
        world: &mut World,
        path: &str,
    ) -> Result<(), EditorError> {
        let buffer = self.checked(world, path)?;
        if buffer.is_composing() {
            return Err(EditError::Composing.into());
        }
        let text = buffer.text().to_owned();
        store::save(store, world, path, text.as_bytes())?;
        let source = world
            .source(path)
            .ok_or_else(|| EditorError::NoSource(path.into()))?;
        let buffer = self
            .buffers
            .get_mut(path)
            .ok_or_else(|| EditorError::NotOpen(path.into()))?;
        if !buffer.adopt(source) {
            return Err(EditorError::Diverged(path.into()));
        }
        buffer.saved();
        self.stored.insert(path.into());
        Ok(())
    }

    /// Saves every modified buffer through the store when the host's clock
    /// says the editor has been idle for `idle`, at least
    /// [`AUTOSAVE_IDLE`] ([`Buffer::autosave_due`]). Each buffer is saved
    /// as [`Self::save`] saves it, and one that fails does not stop the
    /// others: the answer has the paths saved and each failure, both in
    /// path order.
    ///
    /// A buffer is written only where the store still holds the text the
    /// buffer last read or wrote there, or the one it is to write, so an
    /// autosave never replaces a change made outside, even one the store has
    /// not told of yet, nor writes a file again that was removed: such a
    /// buffer fails with [`EditorError::Conflict`] and waits for a
    /// [`Self::save`] the user asks for or a reload. A source that the store
    /// is not known to have held is new, and is written.
    pub fn autosave(
        &mut self,
        store: &mut dyn SourceStore,
        world: &mut World,
        idle: Duration,
    ) -> Autosaved {
        let due: Vec<String> = self
            .buffers
            .iter()
            .filter(|(_, buffer)| buffer.autosave_due(idle))
            .map(|(path, _)| path.to_string())
            .collect();
        let mut autosaved = Autosaved::default();
        for path in due {
            let free = self.unchanged_in(store, &path);
            match free.and_then(|()| self.save(store, world, &path)) {
                Ok(()) => autosaved.saved.push(path),
                Err(error) => autosaved.failed.push((path, error)),
            }
        }
        autosaved
    }

    /// Whether the store's file at `path` is as the buffer there knows it: an
    /// [`EditorError::Conflict`] where it was changed or removed.
    fn unchanged_in(&mut self, store: &mut dyn SourceStore, path: &str) -> Result<(), EditorError> {
        let buffer = self
            .buffer(path)
            .ok_or_else(|| EditorError::NotOpen(path.into()))?;
        let bytes = store
            .read(path)
            .map_err(|e| EditorError::Store(e.to_string().into()))?;
        let same = match bytes {
            None => !self.stored.contains(path),
            Some(bytes) => {
                let same = source_text(bytes)
                    .is_some_and(|text| buffer.on_disk() == Some(&text) || text == buffer.text());
                self.stored.insert(path.into());
                same
            }
        };
        if same {
            Ok(())
        } else {
            Err(EditorError::Conflict(path.into()))
        }
    }

    /// Takes in the paths a store says changed outside the editor, as
    /// [`store::update`] does, and applies §12.4's rules to the open
    /// buffers at or under them ([`Buffer::disk_changed`]): a file that
    /// holds what the buffer last saved or read, such as the editor's own
    /// write, changes nothing; an unmodified buffer reloads the file's
    /// text as a step undo can take back; a modified one keeps its text,
    /// in the buffer and the world, and is a conflict for the host to ask
    /// about ([`Buffer::reload`] or another save). A file the store no
    /// longer has closes an unmodified buffer and is a conflict for a
    /// modified one, whose text the world keeps; so does a file that is not
    /// UTF-8, which the world cannot take. A byte order mark is left out,
    /// as the loader leaves it out. The world takes each file as the
    /// editor read it for its buffer, even where the store changes again
    /// meanwhile, and the buffers change only once the world has taken
    /// the update, all together: a store that fails leaves them as they
    /// were.
    pub fn store_changed(
        &mut self,
        store: &mut dyn SourceStore,
        world: &mut World,
        paths: &[&str],
    ) -> Result<StoreChanges, EditorError> {
        let affected: Vec<EcoString> = self
            .buffers
            .keys()
            .filter(|path| {
                paths.iter().any(|p| {
                    p.is_empty()
                        || path
                            .strip_prefix(*p)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                })
            })
            .cloned()
            .collect();
        // What each buffer does, and what the update reads at its path in
        // place of the store: the text of a buffer that keeps its own,
        // which the world keeps too, so the source stays as it is, with
        // its file id, and otherwise the bytes read here, so the world
        // takes what the buffer reloaded even where the store changes
        // again in between. The buffers change only once the update has
        // gone through.
        let mut decided = Vec::new();
        let mut kept = BTreeMap::new();
        for path in affected {
            let bytes = store
                .read(&path)
                .map_err(|e| EditorError::Store(e.to_string().into()))?;
            let on_disk = bytes.clone().and_then(source_text);
            let mut buffer = self.buffers[&path].clone();
            let change = match on_disk {
                None if !buffer.is_modified() => StoreChange::Removed,
                None => StoreChange::Conflict,
                Some(text) => match buffer.disk_changed(&text) {
                    DiskChange::Unchanged => StoreChange::Unchanged,
                    DiskChange::Reloaded(edits) => StoreChange::Reloaded(edits),
                    DiskChange::Conflict => StoreChange::Conflict,
                },
            };
            let read = match change {
                StoreChange::Unchanged | StoreChange::Conflict => {
                    Some(buffer.text().as_bytes().to_vec())
                }
                _ => bytes,
            };
            kept.insert(path.to_string(), read);
            decided.push((path, buffer, change));
        }
        let update = store::update(&mut Kept { store, kept }, world, paths)?;
        // Every reloaded buffer takes the world's tree before any buffer
        // changes, so that none changes where one cannot. The world took
        // the text each reloaded, so this holds unless the world refused
        // the path.
        for (path, buffer, change) in &mut decided {
            if let StoreChange::Reloaded(_) = change {
                let source = world
                    .source(path)
                    .ok_or_else(|| EditorError::NoSource(path.clone()))?;
                if !buffer.adopt(source) {
                    return Err(EditorError::Diverged(path.clone()));
                }
            }
        }
        let mut buffers = Vec::new();
        for (path, buffer, change) in decided {
            if let StoreChange::Removed = change {
                self.close(&path);
            } else {
                self.stored.insert(path.clone());
                self.buffers.insert(path.clone(), buffer);
            }
            buffers.push((path.to_string(), change));
        }
        Ok(StoreChanges { update, buffers })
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

/// A source's text as the world takes it from a file's bytes: without a
/// byte order mark; `None` for bytes that are not UTF-8, which the world
/// does not take as a source.
fn source_text(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(bytes).ok()?;
    Some(match text.strip_prefix('\u{FEFF}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// A store with the bytes [`Editor::store_changed`] chose for the open
/// buffers' paths in place of the store's files there: a buffer's own text,
/// or what it read, `None` for a file it found gone.
struct Kept<'a> {
    store: &'a mut dyn SourceStore,
    kept: BTreeMap<String, Option<Vec<u8>>>,
}

impl SourceStore for Kept<'_> {
    fn paths(&mut self) -> std::io::Result<Vec<String>> {
        let mut paths = self.store.paths()?;
        paths.retain(|path| !matches!(self.kept.get(path), Some(None)));
        for (path, bytes) in &self.kept {
            if bytes.is_some() && !paths.contains(path) {
                paths.push(path.clone());
            }
        }
        Ok(paths)
    }

    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        match self.kept.get(path) {
            Some(bytes) => Ok(bytes.clone()),
            None => self.store.read(path),
        }
    }

    fn write(&mut self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        self.store.write(path, bytes)
    }

    fn remove(&mut self, path: &str) -> std::io::Result<bool> {
        self.store.remove(path)
    }
}

/// What a change in the store did to an open buffer
/// ([`Editor::store_changed`]).
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum StoreChange {
    /// The store holds what the buffer last saved or read: nothing to do.
    Unchanged,
    /// The buffer was unmodified and now holds the store's text; the edits
    /// made it, so views can follow.
    Reloaded(Edits),
    /// The buffer has unsaved edits and kept them; the world keeps them
    /// too. The host asks the user, then reloads or saves over the file.
    Conflict,
    /// The store no longer has the file, and the unmodified buffer was
    /// closed.
    Removed,
}

/// What [`Editor::autosave`] did.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Autosaved {
    /// The paths saved, in path order.
    pub saved: Vec<String>,
    /// The buffers that were due and could not be saved, with why, in
    /// path order. They stay modified, so the next autosave tries again.
    pub failed: Vec<(String, EditorError)>,
}

/// What [`Editor::store_changed`] did.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct StoreChanges {
    /// What changed in the world, as [`store::update`] reports it: the
    /// sources whose buffers kept their text are not among them.
    pub update: Update,
    /// What happened to each open buffer at or under the paths, in path
    /// order.
    pub buffers: Vec<(String, StoreChange)>,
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
