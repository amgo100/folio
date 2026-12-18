//! A project kept in the host's own storage (SPEC §12.4, #1386): a
//! [`StoredProject`] opens a project from its files in memory, as
//! [`folio::store`] reads a store, and saves through the store, so the
//! host's copy and the compiler's world never disagree. A snapshot is the
//! store's files, which the host keeps and opens later.
//!
//! [`open`], [`load`], [`update`] and [`save`] do the same over any
//! [`SourceStore`], such as one the host implements over its own database
//! (in JavaScript, through the bindings), so the host's store is the
//! project's only copy.

use folio::World;
use folio::loader::LoadError;
use folio::store::{self, MemoryStore, SourceStore};

use crate::host::{Host, HostError, HostResult};

pub(crate) fn load_error(error: LoadError) -> HostError {
    match error {
        LoadError::Project(errors) => HostError(
            errors
                .diagnostics
                .iter()
                .map(|d| d.message.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        other => HostError(other.to_string()),
    }
}

/// A host on a project read from a store: its `folio.toml`, `folio.lock`
/// and every other file of it. Fails with the errors of `folio.toml` or
/// `folio.lock`, one per line.
pub fn open(store: &mut dyn SourceStore) -> HostResult<Host> {
    let world = store::world(store, World::builder().long_lived(true)).map_err(load_error)?;
    Ok(Host::from_world(world))
}

/// Reads every file of the store into the host's project again, removing
/// those the store no longer has; the paths that changed.
pub fn load(host: &mut Host, store: &mut dyn SourceStore) -> HostResult<Vec<String>> {
    let changed = store::load(store, host.world_mut()).map_err(load_error)?;
    Ok(changed.into_iter().collect())
}

/// What [`update`] or [`save`] changed.
#[derive(Debug, Clone, Default, Eq, PartialEq, serde::Serialize)]
pub struct Changed {
    /// The project paths whose contents the project now has differently.
    pub changed: Vec<String>,
    /// The errors of a `folio.toml` or `folio.lock` the project did not
    /// take, one per line, or `None`: the other files were still taken,
    /// and the project keeps the last valid one.
    pub errors: Option<String>,
}

fn changed(update: folio::loader::Update) -> Changed {
    Changed {
        changed: update.changed.into_iter().collect(),
        errors: update
            .errors
            .map(|errors| load_error(LoadError::Project(errors)).0),
    }
}

/// Brings the host's project in step with the store at the paths the host
/// says changed, as [`store::update`] does: the empty path is every file.
pub fn update(host: &mut Host, store: &mut dyn SourceStore, paths: &[&str]) -> HostResult<Changed> {
    let update = store::update(store, host.world_mut(), paths).map_err(load_error)?;
    Ok(changed(update))
}

/// Saves a file through the store, as [`StoredProject::save`] does, with
/// the errors of a `folio.toml` or `folio.lock` beside what changed.
pub fn save(
    host: &mut Host,
    store: &mut dyn SourceStore,
    path: &str,
    bytes: &[u8],
) -> HostResult<Changed> {
    let update = store::save(store, host.world_mut(), path, bytes).map_err(load_error)?;
    Ok(changed(update))
}

/// A [`Host`] on a project read from a store of files in memory, which
/// its saves go through.
#[derive(Debug)]
pub struct StoredProject {
    host: Host,
    store: MemoryStore,
}

impl StoredProject {
    /// Opens a project from its files by project path: `folio.toml`,
    /// `folio.lock` if it has one, its sources, data files, images and
    /// fonts under `fonts/`. The files are sorted as a folder's would be:
    /// hidden ones and the outputs of its builds are not read. Fails with
    /// the errors of `folio.toml` or `folio.lock`, one per line.
    pub fn open(files: Vec<(String, Vec<u8>)>) -> HostResult<Self> {
        let mut store = MemoryStore::from_files(files);
        let world =
            store::world(&mut store, World::builder().long_lived(true)).map_err(load_error)?;
        Ok(Self {
            host: Host::from_world(world),
            store,
        })
    }

    /// The host, to compile and present.
    pub fn host(&mut self) -> &mut Host {
        &mut self.host
    }

    /// Saves a file, adding it if it is new, and returns the paths whose
    /// contents the world now has differently: none for a save that
    /// changes nothing. A `folio.toml` or `folio.lock` with errors is kept
    /// in the store and fails with its errors, the world keeping the last
    /// valid one.
    pub fn save(&mut self, path: &str, bytes: &[u8]) -> HostResult<Vec<String>> {
        let update =
            store::save(&mut self.store, self.host.world_mut(), path, bytes).map_err(load_error)?;
        if let Some(errors) = update.errors {
            return Err(load_error(LoadError::Project(errors)));
        }
        Ok(update.changed.into_iter().collect())
    }

    /// Removes a file; the paths the world no longer has.
    pub fn remove(&mut self, path: &str) -> HostResult<Vec<String>> {
        self.store
            .remove(path)
            .map_err(|e| HostError(e.to_string()))?;
        let update =
            store::update(&mut self.store, self.host.world_mut(), &[path]).map_err(load_error)?;
        Ok(update.changed.into_iter().collect())
    }

    /// Every file of the project, by path, as saved: the snapshot a host
    /// keeps, which [`Self::open`] opens again.
    pub fn snapshot(&self) -> Vec<(String, Vec<u8>)> {
        self.store
            .files()
            .iter()
            .map(|(path, bytes)| (path.clone(), bytes.clone()))
            .collect()
    }
}
