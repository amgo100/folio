//! Project sources in a store of the host's (SPEC §12.4): a project kept
//! in a host's own storage, such as an application's database, rather than
//! in a folder.
//!
//! A [`SourceStore`] holds a project's files by their project paths:
//! `folio.toml`, `folio.lock`, the sources, data files, images and the
//! fonts under the font directory. [`world`] builds a world from a store,
//! [`load`] reads every file of it into a world, [`update`] reads the paths
//! a host says changed, and [`save`] writes a file through the store and
//! sets it in the world, so the store and the world never disagree.
//!
//! Which files are the project's follows [`crate::loader`]: hidden files
//! and directories are left out, `.fol` and `.fsty` files are sources and
//! every other file a data file, the font directory holds the project's
//! fonts, and the files the builds write are outputs, which no build reads
//! ([`Unreadable::Output`]) even when the host keeps them in the store. The
//! world sees the same files from a store as from a folder, so the same
//! builds give the same outputs, and a file set again with the same
//! contents changes nothing, so an edit reaches the same incremental
//! results.
//!
//! A package that the manifest declares by a path outside the project
//! (`path = "../house"`) has its files in the store under its root in the
//! world (`@school/house/lib.fol`, [`folio_core::package::package_root`]),
//! as in the world, so a store holds everything a project's builds read.
//! The files of a package the host serves ([`crate::served`]) are kept by a
//! [`load`] unless the store holds files under the package's root itself.
//!
//! [`MemoryStore`] keeps the files in memory; it is also how a host takes
//! a snapshot of any store ([`MemoryStore::snapshot`]). [`Loader`]
//! implements the trait over a project directory, so the folder that the
//! command line, `folio watch` and the language server read is one store
//! among others, and they keep the loader's own events and links.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;

use folio_core::db::{FileContent, Unreadable};
use folio_fonts::{FontFile, FontOrigin, PROJECT_FONT_DIR, is_font_path};

use crate::loader::{
    self, LOCKFILE, LoadError, Loader, MANIFEST, ProjectErrors, ProjectFile, Update,
};
use crate::{ProjectPath, World, WorldBuilder};

/// Where a host keeps a project's files, by project path (`/` as separator,
/// relative to the project): read by [`load`] and [`update`], written by
/// [`save`].
pub trait SourceStore {
    /// The paths of every file the store holds, `folio.toml` and
    /// `folio.lock` among them, in any order.
    fn paths(&mut self) -> io::Result<Vec<String>>;

    /// The bytes of the file at a path, or `None` when the store has none.
    fn read(&self, path: &str) -> io::Result<Option<Vec<u8>>>;

    /// Writes the file at a path, adding it if it is new.
    fn write(&mut self, path: &str, bytes: &[u8]) -> io::Result<()>;

    /// Removes the file at a path. Returns whether there was one.
    fn remove(&mut self, path: &str) -> io::Result<bool>;
}

/// A store that keeps the files in memory, in path order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryStore {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// A store of the given files, by project path.
    pub fn from_files(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Self {
        Self {
            files: files.into_iter().collect(),
        }
    }

    /// A copy of every file another store holds: a snapshot of the
    /// project, its sources, lockfile and the compiler version its manifest
    /// pins, which a host can keep and open later as a store of its own.
    pub fn snapshot(store: &mut dyn SourceStore) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        for path in store.paths()? {
            if let Some(bytes) = store.read(&path)? {
                files.insert(path, bytes);
            }
        }
        Ok(Self { files })
    }

    /// The files, in path order.
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }

    /// Sets a file, adding it if it is new.
    pub fn insert(&mut self, path: impl Into<String>, bytes: impl Into<Vec<u8>>) {
        self.files.insert(path.into(), bytes.into());
    }
}

impl SourceStore for MemoryStore {
    fn paths(&mut self) -> io::Result<Vec<String>> {
        Ok(self.files.keys().cloned().collect())
    }

    fn read(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.files.get(path).cloned())
    }

    fn write(&mut self, path: &str, bytes: &[u8]) -> io::Result<()> {
        self.files.insert(path.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn remove(&mut self, path: &str) -> io::Result<bool> {
        Ok(self.files.remove(path).is_some())
    }
}

/// The project directory as a store: the files [`Loader::read_files`]
/// finds, `folio.toml`, `folio.lock`, the fonts, and the files of the
/// packages outside the project that the loader last read, under their
/// roots in the world ([`Loader::package_dirs`]), which it reads and
/// writes in the package's directory. Writing creates the directories a
/// path needs.
impl SourceStore for Loader {
    fn paths(&mut self) -> io::Result<Vec<String>> {
        let mut warnings = Vec::new();
        let files = self.read_files(&mut warnings).map_err(|e| match e {
            LoadError::Io { error, .. } => error,
            other => io::Error::other(other.to_string()),
        })?;
        let mut paths: Vec<String> = files
            .into_iter()
            .filter(|file| file.refused.is_none())
            .map(|file| file.path)
            .collect();
        for name in [MANIFEST, LOCKFILE] {
            if self.root().join(name).is_file() {
                paths.push(name.to_owned());
            }
        }
        for font in folio_fonts::project_fonts(self.root())? {
            if let FontOrigin::Project(path) = font.origin() {
                paths.push(path.to_string());
            }
        }
        // The packages outside the project that the last load read, under
        // their roots in the world (`@school/house/lib.fol`).
        paths.extend(self.package_files(&mut warnings));
        Ok(paths)
    }

    fn read(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        let Some(path) = checked(path) else {
            return Ok(None);
        };
        match fs::read(self.disk_path(path.as_str())) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write(&mut self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let Some(path) = checked(path) else {
            return Err(invalid(path));
        };
        let disk = self.disk_path(path.as_str());
        if let Some(dir) = disk.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(disk, bytes)
    }

    fn remove(&mut self, path: &str) -> io::Result<bool> {
        let Some(path) = checked(path) else {
            return Ok(false);
        };
        match fs::remove_file(self.disk_path(path.as_str())) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// Whether a path is `dir` or under it.
fn under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A path the world could hold, or `folio.toml` and `folio.lock`.
fn checked(path: &str) -> Option<ProjectPath> {
    ProjectPath::new(path)
}

fn invalid(path: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("`{path}` is not a path in the project"),
    )
}

fn io_error(what: &str, error: io::Error) -> LoadError {
    LoadError::Io {
        what: what.into(),
        error,
    }
}

fn text(store: &dyn SourceStore, path: &str) -> Result<Option<String>, LoadError> {
    let Some(bytes) = store.read(path).map_err(|e| io_error(path, e))? else {
        return Ok(None);
    };
    String::from_utf8(bytes).map(Some).map_err(|_| {
        io_error(
            path,
            io::Error::new(io::ErrorKind::InvalidData, "it is not UTF-8"),
        )
    })
}

/// Builds a world from the store's `folio.toml` and `folio.lock` and reads
/// every other file of the store into it ([`load`]). Fails when the store
/// has no `folio.toml` or either file has errors.
pub fn world(store: &mut dyn SourceStore, builder: WorldBuilder) -> Result<World, LoadError> {
    let manifest = text(store, MANIFEST)?.ok_or_else(|| {
        io_error(
            MANIFEST,
            io::Error::new(io::ErrorKind::NotFound, "the store has none"),
        )
    })?;
    let lockfile = text(store, LOCKFILE)?;
    let mut world = builder
        .build(&manifest, lockfile.as_deref())
        .map_err(|errors| {
            LoadError::Project(ProjectErrors::new(
                Some(&manifest),
                lockfile.as_deref(),
                errors,
            ))
        })?;
    load(store, &mut world)?;
    Ok(world)
}

/// What kind of file of the project a path names.
enum Kind {
    /// `folio.toml` or `folio.lock`.
    Project,
    /// A file under the font directory.
    Font,
    /// A source or data file.
    File,
    /// A hidden file, an output or a path no document can name.
    Ignored,
}

fn kind(path: &str, outputs: &BTreeMap<String, ecow::EcoString>) -> Kind {
    if path == MANIFEST || path == LOCKFILE {
        Kind::Project
    } else if loader::is_hidden(path) || outputs.contains_key(path) || checked(path).is_none() {
        Kind::Ignored
    } else if path
        .strip_prefix(PROJECT_FONT_DIR)
        .is_some_and(|rest| rest.starts_with('/'))
    {
        if is_font_path(path) {
            Kind::Font
        } else {
            Kind::Ignored
        }
    } else {
        Kind::File
    }
}

/// Reads every file of the store into a world, other than `folio.toml` and
/// `folio.lock`, which [`world`] and [`update`] read: sources, data files
/// and fonts. Removes the sources and data files the store no longer has,
/// including those a host set itself, and marks the outputs of the world's
/// builds as files no build reads. Returns the paths it changed.
pub fn load(store: &mut dyn SourceStore, world: &mut World) -> Result<BTreeSet<String>, LoadError> {
    let outputs = loader::output_builds(world);
    let mut paths = store
        .paths()
        .map_err(|e| io_error("the store's files", e))?;
    paths.sort();
    paths.dedup();
    let mut changed = BTreeSet::new();
    let found: BTreeSet<&str> = paths
        .iter()
        .filter(|path| matches!(kind(path, &outputs), Kind::File))
        .map(String::as_str)
        .collect();
    // What the host serves through `served::serve` stays, unless the store
    // holds the package's files itself.
    let served = loader::host_served(world, found.iter().copied());
    for path in world.paths_under("") {
        if !found.contains(path.as_str())
            && !served.iter().any(|root| under(&path, root))
            && loader::remove(world, &path)
        {
            changed.insert(path);
        }
    }
    set_files(store, world, found.iter().copied(), &mut changed)?;
    if set_fonts(store, world, &paths, &outputs)? {
        changed.insert(PROJECT_FONT_DIR.to_owned());
    }
    changed.extend(mark_outputs(world, &outputs));
    Ok(changed)
}

/// Brings the world in step with the store at the paths a host says
/// changed: files written, added or removed, `folio.toml` and
/// `folio.lock` read again (a valid one replaces the world's, the errors of
/// one that is not are in [`Update::errors`]), and the fonts read again when
/// a path in the font directory or the lockfile changed. A path that names
/// a directory updates every file under it, and the empty path every file
/// of the store.
pub fn update(
    store: &mut dyn SourceStore,
    world: &mut World,
    paths: &[&str],
) -> Result<Update, LoadError> {
    let mut update = Update::default();
    let mut fonts = false;
    let mut outputs = loader::output_builds(world);
    // The empty path is every file, the manifest and lockfile among them.
    let all_files = paths.contains(&"");
    for name in [MANIFEST, LOCKFILE] {
        if !all_files && !paths.contains(&name) {
            continue;
        }
        fonts |= name == LOCKFILE;
        let new = text(store, name)?;
        let before = (world.manifest().clone(), world.lockfile().clone());
        let result = if name == MANIFEST {
            match &new {
                Some(text) => world.set_manifest(text),
                None => Ok(()),
            }
        } else {
            world.set_lockfile(new.as_deref())
        };
        match result {
            // The same file saved again changes nothing.
            Ok(()) if before == (world.manifest().clone(), world.lockfile().clone()) => {}
            Ok(()) => {
                update.changed.insert(name.to_owned());
            }
            Err(errors) => {
                let (manifest, lockfile) = if name == MANIFEST {
                    (new.as_deref(), None)
                } else {
                    (None, new.as_deref())
                };
                let new = ProjectErrors::new(manifest, lockfile, errors);
                match &mut update.errors {
                    Some(old) => old.diagnostics.extend(new.diagnostics),
                    None => update.errors = Some(new),
                }
            }
        }
    }
    if update.changed.contains(MANIFEST) {
        outputs = loader::output_builds(world);
        update.changed.extend(mark_outputs(world, &outputs));
    }
    let all = store
        .paths()
        .map_err(|e| io_error("the store's files", e))?;
    // What the host serves stays, unless the store holds the package's
    // files itself, as in `load`.
    let served = loader::host_served(world, all.iter().map(String::as_str));
    let kept = |path: &str| served.iter().any(|root| under(path, root));
    let mut files = BTreeSet::new();
    for &path in paths {
        let inside: BTreeSet<&str> = all
            .iter()
            .map(String::as_str)
            .filter(|p| path.is_empty() || under(p, path))
            .collect();
        // A path the store no longer has, with everything under it.
        for gone in world.paths_under(path) {
            if !inside.contains(&gone.as_str())
                && !matches!(kind(&gone, &outputs), Kind::Font)
                && !kept(&gone)
                && loader::remove(world, &gone)
            {
                update.changed.insert(gone);
            }
        }
        if !inside.contains(&path)
            && world.paths_under(path).is_empty()
            && !kept(path)
            && loader::remove(world, path)
        {
            update.changed.insert(path.to_owned());
        }
        for p in inside {
            match kind(p, &outputs) {
                Kind::File => {
                    files.insert(p);
                }
                Kind::Font => fonts = true,
                Kind::Project | Kind::Ignored => {}
            }
        }
        fonts |= path.is_empty()
            || path == PROJECT_FONT_DIR
            || matches!(kind(path, &outputs), Kind::Font);
    }
    set_files(store, world, files.into_iter(), &mut update.changed)?;
    if fonts && set_fonts(store, world, &all, &outputs)? {
        update.changed.insert(PROJECT_FONT_DIR.to_owned());
    }
    Ok(update)
}

/// Writes a file through the store and brings the world in step with it,
/// as [`update`] does for one path: the host's save (SPEC §12.4).
pub fn save(
    store: &mut dyn SourceStore,
    world: &mut World,
    path: &str,
    bytes: &[u8],
) -> Result<Update, LoadError> {
    if path != MANIFEST && path != LOCKFILE && checked(path).is_none() {
        return Err(io_error(path, invalid(path)));
    }
    store.write(path, bytes).map_err(|e| io_error(path, e))?;
    update(store, world, &[path])
}

/// Sets sources and data files from the store in a world, each only when
/// the world has it differently.
fn set_files<'a>(
    store: &dyn SourceStore,
    world: &mut World,
    paths: impl Iterator<Item = &'a str>,
    changed: &mut BTreeSet<String>,
) -> Result<(), LoadError> {
    let mut contents = Vec::new();
    for path in paths {
        let read = store.read(path);
        if loader::is_source(path) {
            let (bytes, refused) = match read {
                Ok(Some(bytes)) => (Some(bytes), None),
                Ok(None) => continue,
                Err(e) => (None, Some(Unreadable::Io(e.to_string().into()))),
            };
            let file = ProjectFile {
                path: path.to_owned(),
                disk: Path::new(path).to_path_buf(),
                bytes,
                refused,
            };
            loader::set(world, file, changed)?;
            continue;
        }
        let Some(project_path) = checked(path) else {
            continue;
        };
        let bytes = match read {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(e) => {
                // An image or data file that cannot be read now is reported
                // by the builds that name it.
                if loader::remove(world, path) {
                    changed.insert(path.to_owned());
                }
                let _ = world.set_unreadable(path, Some(Unreadable::Io(e.to_string().into())));
                continue;
            }
        };
        let bytes = folio_core::db::Bytes::from(bytes);
        if let Some(old) = world.file_content(path)
            && old.loaded() == Some(Ok(&bytes))
        {
            continue;
        }
        contents.push((project_path, FileContent::new(bytes)));
        changed.insert(path.to_owned());
    }
    world.set_contents(contents);
    Ok(())
}

/// Sets the project's fonts from the font directory of the store. Returns
/// whether they changed.
fn set_fonts(
    store: &dyn SourceStore,
    world: &mut World,
    paths: &[String],
    outputs: &BTreeMap<String, ecow::EcoString>,
) -> Result<bool, LoadError> {
    let mut fonts = Vec::new();
    let mut sorted: Vec<&String> = paths
        .iter()
        .filter(|p| matches!(kind(p, outputs), Kind::Font))
        .collect();
    sorted.sort();
    for path in sorted {
        if let Some(bytes) = store.read(path).map_err(|e| io_error(path, e))? {
            fonts.push(FontFile::new(
                FontOrigin::Project(path.as_str().into()),
                bytes,
            ));
        }
    }
    let before = world.font_files().clone();
    world.set_fonts(fonts);
    Ok(*world.font_files() != before)
}

/// Marks the outputs of the world's builds as files no build reads, and
/// drops the mark of a path that is no longer one. Returns the paths whose
/// mark changed.
pub(crate) fn mark_outputs(
    world: &mut World,
    outputs: &BTreeMap<String, ecow::EcoString>,
) -> Vec<String> {
    let mut changed = Vec::new();
    let stale: Vec<String> = world
        .unreadable_sources()
        .filter(|(path, why)| {
            matches!(why, Unreadable::Output(_)) && !outputs.contains_key(path.as_str())
        })
        .map(|(path, _)| path.as_str().to_owned())
        .collect();
    for path in stale {
        if world.set_unreadable(&path, None) {
            changed.push(path);
        }
    }
    for (path, build) in outputs {
        if world.set_unreadable(path, Some(Unreadable::Output(build.clone()))) {
            changed.push(path.clone());
        }
    }
    changed
}
