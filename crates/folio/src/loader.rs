//! Loading a project from disk into a [`World`], and keeping the world in
//! step with the disk (SPEC §12.1, §12.2).
//!
//! A [`Loader`] reads a project directory: `folio.toml` and `folio.lock`
//! into a world ([`Loader::world`]), and every other file of the project as
//! a source or a data file ([`Loader::load`]). Sources (`.fol` and `.fsty`)
//! are read at once; any other file is read the first time a build names
//! it, as an image, a data file or a bibliography, so a large file or a
//! folder of files that no build names costs only its directory entry
//! (SPEC §12.1). A host that watches the
//! project, such as `folio watch` or the language server, hands the paths
//! that file-system events name to [`Loader::update`], which reads them
//! again and changes the world to match; it does not watch itself. A file
//! that no build has read yet is not read on an event either, since no
//! build depends on what it holds.
//!
//! The files of a project are every file under its directory except
//! `folio.toml` and `folio.lock`, hidden files and directories (whose names
//! start with `.`), the font directory (read by [`World::load_fonts`]) and
//! the files its builds write. A symbolic link is followed only to a file or
//! directory inside the project, and not to a directory it is in; an output
//! is left out by the path it is written to, so a link that leads to it,
//! or a name in another letter case where the file system ignores case,
//! does not make it an input. Every path that names an output, these
//! among them, is marked as one no build can read ([`Unreadable::Output`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use folio_core::db::{FileContent, Unreadable};
use folio_core::project::ComponentSource;
use folio_fonts::{FontCache, PROJECT_FONT_DIR};
use folio_syntax::DiagSpan;

use crate::diag::TextFiles;
use crate::{Diagnostic, ProjectError, ProjectPath, World, WorldBuilder, WorldError};

/// The manifest's file name.
pub const MANIFEST: &str = "folio.toml";
/// The lockfile's file name.
pub const LOCKFILE: &str = "folio.lock";

/// The project directory: `root` if given, which must hold `folio.toml`,
/// or else the current directory or the nearest directory above it that
/// holds one.
pub fn find_root(root: Option<&Path>) -> Result<PathBuf, LoadError> {
    if let Some(root) = root {
        return if root.join(MANIFEST).is_file() {
            Ok(root.to_path_buf())
        } else {
            Err(LoadError::NoManifest {
                dir: root.to_path_buf(),
                above: false,
            })
        };
    }
    let cwd = std::env::current_dir().map_err(|error| LoadError::Io {
        what: "the current directory".into(),
        error,
    })?;
    cwd.ancestors()
        .find(|dir| dir.join(MANIFEST).is_file())
        .map(Path::to_path_buf)
        .ok_or(LoadError::NoManifest {
            dir: cwd,
            above: true,
        })
}

/// Why a project could not be loaded.
#[derive(Debug)]
#[non_exhaustive]
pub enum LoadError {
    /// The directory, or with `above` any directory above it, holds no
    /// `folio.toml`.
    NoManifest {
        /// The directory.
        dir: PathBuf,
        /// Whether the directories above it were searched too.
        above: bool,
    },
    /// A file or directory could not be read.
    Io {
        /// What could not be read, as a message names it.
        what: String,
        /// Why.
        error: io::Error,
    },
    /// `folio.toml` or `folio.lock` has errors.
    Project(ProjectErrors),
    /// The world could not take a file.
    World(WorldError),
}

impl Display for LoadError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            // `--root forces/folio.toml`: the manifest itself, where its
            // directory is meant (#600).
            Self::NoManifest { dir, above: false }
                if dir.file_name().is_some_and(|name| name == MANIFEST) && dir.is_file() =>
            {
                write!(
                    f,
                    "`{}` is the {MANIFEST} file; the project's root is the directory that holds it: `{}`",
                    dir.display(),
                    dir.parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .map_or_else(|| ".".into(), |p| p.display().to_string())
                )
            }
            Self::NoManifest { dir, above: false } => {
                write!(f, "`{}` holds no {MANIFEST}", dir.display())
            }
            Self::NoManifest { dir, above: true } => write!(
                f,
                "no {MANIFEST} in `{}` or any directory above it",
                dir.display()
            ),
            Self::Io { what, error } => write!(f, "cannot read {what}: {error}"),
            Self::Project(errors) => {
                let n = errors.diagnostics.len();
                write!(
                    f,
                    "{n} error{} in the project files",
                    if n == 1 { "" } else { "s" }
                )
            }
            Self::World(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<WorldError> for LoadError {
    fn from(error: WorldError) -> Self {
        Self::World(error)
    }
}

/// The errors of `folio.toml` or `folio.lock`, with the texts they point
/// into: the world keeps the last valid manifest and lockfile, not the
/// texts that failed, so resolve them against `files`.
#[derive(Debug, Clone)]
pub struct ProjectErrors {
    /// The texts of `folio.toml` and `folio.lock`, under [`World::MANIFEST`]
    /// and [`World::LOCKFILE`].
    pub files: TextFiles,
    /// The errors.
    pub diagnostics: Vec<Diagnostic>,
}

impl ProjectErrors {
    pub(crate) fn new(
        manifest: Option<&str>,
        lockfile: Option<&str>,
        errors: Vec<ProjectError>,
    ) -> Self {
        let mut files = TextFiles::new();
        if let Some(text) = manifest {
            files.insert(World::MANIFEST, MANIFEST, text);
        }
        if let Some(text) = lockfile {
            files.insert(World::LOCKFILE, LOCKFILE, text);
        }
        Self {
            files,
            diagnostics: errors.into_iter().map(Diagnostic::from).collect(),
        }
    }
}

/// A file of the project, by its path relative to the project directory.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ProjectFile {
    /// The path, with `/` as separator.
    pub path: String,
    /// Where the file is on disk: the file a link leads to, for a link.
    pub disk: PathBuf,
    /// The contents of a source (`.fol` or `.fsty`), read with the
    /// project; `None` for any other file, which is read when a build
    /// names it, and for a source that was not taken.
    pub bytes: Option<Vec<u8>>,
    /// Why a source was not taken: it could not be read, or it is a link
    /// that leads out of the project, whose target `disk` then names. A
    /// world records it ([`World::unreadable_sources`]), and a build that
    /// names it says why. Whether its bytes are UTF-8 is checked when it is
    /// set in a world.
    pub refused: Option<Unreadable>,
}

/// What [`Loader::update`] changed.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Update {
    /// The paths whose contents the world now has differently: sources and
    /// data files set or removed, `folio.toml`, `folio.lock`, and the font
    /// directory, or the path in it that an event named, when the fonts
    /// changed. Empty when nothing changed, so there is nothing
    /// to rebuild.
    pub changed: BTreeSet<String>,
    /// The errors of a new `folio.toml` or `folio.lock`, which the world did
    /// not take.
    pub errors: Option<ProjectErrors>,
}

/// Reads a project directory into a [`World`] and keeps it in step with the
/// disk. See the [module documentation](self) for which files are read.
#[derive(Debug, Clone)]
pub struct Loader {
    root: PathBuf,
    canonical: PathBuf,
    /// The project paths of the files the builds write.
    outputs: BTreeSet<String>,
    /// The build that writes each of them, as messages name it:
    /// `markscheme, pdf`.
    output_builds: BTreeMap<String, ecow::EcoString>,
    /// The links found by the last reads, by project path, with the
    /// canonical paths they lead to.
    links: BTreeMap<String, PathBuf>,
    /// The project paths the last reads found that reach an output's file
    /// although they are not its own path, through a link or in another
    /// letter case, with the output's project path.
    aliases: BTreeMap<String, String>,
    font_cache: Option<FontCache>,
    /// The roots in the world of the packages read from outside the
    /// project ([`Self::load_packages`]), with their directories, resolved.
    package_roots: BTreeMap<String, PathBuf>,
}

impl Loader {
    /// A loader for the project in `root`, the directory that holds
    /// `folio.toml`. Fails when the directory cannot be read.
    pub fn new(root: &Path) -> Result<Self, LoadError> {
        let canonical = root.canonicalize().map_err(|error| LoadError::Io {
            what: "the project directory".into(),
            error,
        })?;
        Ok(Self {
            root: root.to_path_buf(),
            canonical,
            outputs: BTreeSet::new(),
            output_builds: BTreeMap::new(),
            links: BTreeMap::new(),
            aliases: BTreeMap::new(),
            font_cache: None,
            package_roots: BTreeMap::new(),
        })
    }

    /// Takes the fonts that `folio.lock` locks from a font cache when it
    /// reads the project's fonts again.
    pub fn with_font_cache(mut self, cache: Option<FontCache>) -> Self {
        self.font_cache = cache;
        self
    }

    /// The project directory, as given.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Reads `folio.toml`.
    pub fn read_manifest(&self) -> Result<String, LoadError> {
        fs::read_to_string(self.root.join(MANIFEST)).map_err(|error| LoadError::Io {
            what: MANIFEST.into(),
            error,
        })
    }

    /// Reads `folio.lock`, if the project has one.
    pub fn read_lockfile(&self) -> Result<Option<String>, LoadError> {
        match fs::read_to_string(self.root.join(LOCKFILE)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(LoadError::Io {
                what: LOCKFILE.into(),
                error,
            }),
        }
    }

    /// Builds a world from the project's `folio.toml` and `folio.lock`, and
    /// leaves out the files its builds write from what it reads from then
    /// on.
    ///
    /// A builder given [font settings](WorldBuilder::font_settings) sets
    /// the loader's font cache to theirs, as [`Self::with_font_cache`]
    /// does.
    pub fn world(&mut self, builder: WorldBuilder) -> Result<World, LoadError> {
        if let Some(settings) = builder.font_settings_given() {
            self.font_cache = settings.cache().cloned();
        }
        let manifest = self.read_manifest()?;
        let lockfile = self.read_lockfile()?;
        let world = builder
            .build(&manifest, lockfile.as_deref())
            .map_err(|errors| {
                LoadError::Project(ProjectErrors::new(
                    Some(&manifest),
                    lockfile.as_deref(),
                    errors,
                ))
            })?;
        self.set_outputs(&world);
        Ok(world)
    }

    /// Leaves out the files that the builds of the world's manifest write,
    /// each shuffled version among them
    /// ([`World::versioned_builds`]). [`Self::world`] and [`Self::update`]
    /// do this for their worlds' manifests.
    pub fn set_outputs(&mut self, world: &World) {
        self.output_builds = output_builds(world);
        self.outputs = self.output_builds.keys().cloned().collect();
    }

    /// Marks every output path in the world as one no build can read
    /// ([`Unreadable::Output`], SPEC §12.1), so that a build that names it
    /// says it is an output rather than that it is missing, and drops the
    /// mark of a path that is no longer an output. The paths that reach an
    /// output through a link or in another letter case are marked too
    /// ([`Self::output_paths`]). Returns the paths whose mark changed.
    fn mark_outputs(&self, world: &mut World) -> Vec<String> {
        let marks = self.output_paths();
        let mut changed = Vec::new();
        let stale: Vec<String> = world
            .unreadable_sources()
            .filter(|(path, why)| {
                matches!(why, Unreadable::Output(_)) && !marks.contains_key(path.as_str())
            })
            .map(|(path, _)| path.as_str().to_owned())
            .collect();
        for path in stale {
            if world.set_unreadable(&path, None) {
                changed.push(path);
            }
        }
        for (path, build) in marks {
            if world.set_unreadable(&path, Some(Unreadable::Output(build))) {
                changed.push(path);
            }
        }
        changed
    }

    /// The project paths that name an output, with the build that writes
    /// it: each output's own path; the paths the reads found that reach an
    /// output's file in another letter case or through a link to it; and
    /// the paths under a link to a directory that leads to an output's
    /// path, whether or not the file is there yet.
    fn output_paths(&self) -> BTreeMap<String, ecow::EcoString> {
        let mut marks = self.output_builds.clone();
        for (alias, output) in &self.aliases {
            if let Some(build) = self.output_builds.get(output) {
                marks.insert(alias.clone(), build.clone());
            }
        }
        let outputs = self.canonical_outputs();
        for (link, target) in &self.links {
            for (canonical, output) in &outputs {
                let Ok(rest) = canonical.strip_prefix(target) else {
                    continue;
                };
                let path = if rest.as_os_str().is_empty() {
                    link.clone()
                } else if let Some(rest) = relative(rest) {
                    join(link, &rest)
                } else {
                    continue;
                };
                if let Some(build) = self.output_builds.get(output) {
                    marks.insert(path, build.clone());
                }
            }
        }
        marks
    }

    /// Finds the files of the project, in path order, and reads its
    /// sources. A source that cannot be read, or is a link that leads out
    /// of the project, comes with why ([`ProjectFile::refused`]). Warns of
    /// directories that cannot be read; fails only when the project
    /// directory cannot.
    pub fn read_files(
        &mut self,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<Vec<ProjectFile>, LoadError> {
        let mut files = Vec::new();
        let mut found = Found::default();
        self.scan(
            "",
            vec![self.canonical.clone()],
            &mut files,
            &mut found,
            warnings,
        )
        .map_err(|error| LoadError::Io {
            what: "the project directory".into(),
            error,
        })?;
        self.links = found.links;
        self.aliases = found.aliases;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// Reads the files of the project into a world: `.fol` and `.fsty` files
    /// as sources, the others as data files, which are read when a build
    /// names them, and removes the sources and
    /// data files the project no longer has, including those a host set
    /// itself, such as unsaved editor buffers, which it sets again after.
    /// Records sources that cannot be read, are not UTF-8 or are links out
    /// of the project, so that a build that names one says why; leaves out
    /// files whose paths a document cannot name. Returns the paths it
    /// changed.
    pub fn load(
        &mut self,
        world: &mut World,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<BTreeSet<String>, LoadError> {
        let mut files = self.read_files(warnings)?;
        let packages = self.read_packages(world, warnings);
        // A package outside the project has its files under a root that
        // starts with `@`; the project's own files there are left out.
        for package in &packages {
            if files.iter().any(|file| is_under(&file.path, &package.root)) {
                warnings.push(
                    warning(format!(
                        "the project's files under `{}` are left out: that path holds the files \
                         of the package of the same name",
                        package.root
                    ))
                    .with_hint("rename the directory in the project"),
                );
            }
        }
        files.retain(|file| !packages.iter().any(|p| is_under(&file.path, &p.root)));
        // As are those under the root of a first-party component the
        // compiler carries as a package (D-1588-1).
        if let Some(file) = files.iter().find(|file| world.is_bundled(&file.path)) {
            let root = file.path.split('/').next().unwrap_or_default();
            warnings.push(
                warning(format!(
                    "the project's files under `{root}` are left out: that path holds the files \
                     of the first-party component of the same name"
                ))
                .with_hint("rename the directory in the project"),
            );
        }
        files.retain(|file| !world.is_bundled(&file.path));
        let mut changed = BTreeSet::new();
        let found: BTreeSet<String> = files
            .iter()
            .chain(packages.iter().flat_map(|p| &p.files))
            .map(|f| f.path.clone())
            .collect();
        let served = host_served(world, found.iter().map(String::as_str));
        for path in world.paths_under("") {
            if !found.contains(&path)
                && !served.iter().any(|root| is_under(&path, root))
                && remove(world, &path)
            {
                changed.insert(path);
            }
        }
        set_all(world, files, &mut changed, &self.canonical)?;
        self.set_packages(world, packages, &mut changed)?;
        changed.extend(self.mark_outputs(world));
        Ok(changed)
    }

    /// Reads the packages that the world's manifest declares by a path
    /// outside the project (SPEC §3.4, D-1148-1) into the world, under
    /// their roots ([`folio_core::package::package_root`]), and removes the
    /// files of those it no longer declares. A package in the project is
    /// read with the project's files. Returns the paths it changed.
    pub fn load_packages(
        &mut self,
        world: &mut World,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<BTreeSet<String>, LoadError> {
        let packages = self.read_packages(world, warnings);
        let mut changed = BTreeSet::new();
        let found: BTreeSet<&str> = packages
            .iter()
            .flat_map(|p| &p.files)
            .map(|f| f.path.as_str())
            .collect();
        for root in self.package_roots.keys() {
            for path in world.paths_under(root) {
                if !found.contains(path.as_str()) && remove(world, &path) {
                    changed.insert(path);
                }
            }
        }
        self.set_packages(world, packages, &mut changed)?;
        Ok(changed)
    }

    /// Sets the files of packages read from outside the project in a
    /// world, and remembers their roots.
    fn set_packages(
        &mut self,
        world: &mut World,
        packages: Vec<OutsidePackage>,
        changed: &mut BTreeSet<String>,
    ) -> Result<(), WorldError> {
        self.package_roots = packages
            .iter()
            .map(|p| (p.root.clone(), p.dir.clone()))
            .collect();
        for package in packages {
            set_all(world, package.files, changed, &package.dir)?;
        }
        Ok(())
    }

    /// The files of the packages that the world's manifest declares by a
    /// path that leaves the project: every file under each package's
    /// directory but hidden ones, sources read at once and the others when
    /// a build names them, as a project's. A link is followed only to a file
    /// or directory inside the package. A package whose directory cannot be
    /// read is left out, and a build reports that it has no manifest.
    fn read_packages(&self, world: &World, warnings: &mut Vec<Diagnostic>) -> Vec<OutsidePackage> {
        let mut out = Vec::new();
        for decl in &world.manifest().components.declared {
            let ComponentSource::Path(path) = &decl.source else {
                continue;
            };
            if !folio_core::package::leaves_project(&path.v) {
                continue;
            }
            let Some(root) = folio_core::package::package_root(&decl.name.v, &path.v) else {
                continue;
            };
            let Ok(dir) = self.root.join(path.v.as_str()).canonicalize() else {
                continue;
            };
            // A directory that holds the project would read it again, and
            // whatever else is around it.
            if self.canonical.starts_with(&dir) {
                warnings.push(
                    warning(format!(
                        "package `{}` is not read: its directory `{}` holds the project",
                        decl.name.v,
                        path.v.as_str()
                    ))
                    .with_hint("a package is a directory of its own, beside the project"),
                );
                continue;
            }
            let files = scan_package(root.as_str(), &dir, warnings);
            out.push(OutsidePackage {
                root: root.as_str().to_owned(),
                dir,
                files,
            });
        }
        out
    }

    /// Brings the world in step with the disk at the given paths: those
    /// that file-system events name, whether a file or directory was
    /// created, changed, removed or renamed. A path that no longer exists
    /// is removed from the world with everything under it; a directory is
    /// read again with everything under it; `folio.toml` and `folio.lock`
    /// are parsed again, and a valid one replaces the world's; a change in
    /// the font directory, or of the lockfile, reads the project's fonts
    /// again. Paths outside the project, hidden ones and outputs are
    /// ignored. A path that a link inside the project leads to is updated
    /// under the link's path too. A host that keeps sources of its own on
    /// top of the disk, such as unsaved editor buffers, sets them again
    /// after an update that changed their paths.
    pub fn update<P: AsRef<Path>>(
        &mut self,
        world: &mut World,
        paths: impl IntoIterator<Item = P>,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<Update, LoadError> {
        let mut update = Update::default();
        let mut relative = BTreeSet::new();
        // A path in the directory of a package outside the project reads
        // the packages again (#1178).
        let mut packages = false;
        for path in paths {
            let path = path.as_ref();
            if let Some(rel) = self.package_path(path) {
                // A hidden file there is no file of the package.
                packages |= !is_hidden(&rel);
                continue;
            }
            relative.extend(self.project_paths(path));
        }
        // The project directory stands for every path in it.
        if relative.contains("") {
            relative = [MANIFEST, LOCKFILE, PROJECT_FONT_DIR, ""]
                .map(String::from)
                .into();
        }
        // The manifest first, which decides the outputs and which the
        // lockfile is checked against; then the lockfile; then the fonts,
        // which the lockfile locks and a read of the files leaves out.
        for special in [MANIFEST, LOCKFILE] {
            if relative.remove(special) {
                self.refresh(world, special, &mut update, warnings)?;
            }
        }
        // The fonts are read as a whole, once, and not again if the new
        // lockfile had them read.
        let fonts = relative
            .iter()
            .any(|rel| is_under(rel, PROJECT_FONT_DIR) && !is_hidden(rel));
        relative.retain(|rel| !is_under(rel, PROJECT_FONT_DIR));
        if fonts && !update.changed.contains(LOCKFILE) {
            self.refresh(world, PROJECT_FONT_DIR, &mut update, warnings)?;
        }
        // A directory read again covers the paths under it.
        let mut done: Vec<String> = Vec::new();
        for rel in relative {
            if done.iter().any(|d| d.is_empty() || is_under(&rel, d)) {
                continue;
            }
            self.refresh(world, &rel, &mut update, warnings)?;
            done.push(rel);
        }
        // Read again even after the manifest, which reads them again only
        // where it declares others.
        if packages {
            update.changed.extend(self.load_packages(world, warnings)?);
        }
        update.changed.extend(self.mark_outputs(world));
        Ok(update)
    }

    /// The paths in the world of the files of the packages read from
    /// outside the project at the last load: what the loader as a store
    /// ([`crate::store`]) lists beside the project's own.
    pub(crate) fn package_files(&self, warnings: &mut Vec<Diagnostic>) -> Vec<String> {
        self.package_roots
            .iter()
            .flat_map(|(root, dir)| scan_package(root, dir, warnings))
            .map(|file| file.path)
            .collect()
    }

    /// The directories of the packages read from outside the project, with
    /// their roots in the world: what a front end watches beside the
    /// project directory (#1178).
    pub fn package_dirs(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.package_roots
            .iter()
            .map(|(root, dir)| (root.as_str(), dir.as_path()))
    }

    /// The path in the world of a file in the directory of a package read
    /// from outside the project: `@school/house/lib.fol` for
    /// `../house/lib.fol`. `None` for any other path.
    pub fn package_path(&self, path: &Path) -> Option<String> {
        if self.package_roots.is_empty() {
            return None;
        }
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        let resolved = path.canonicalize().ok().or_else(|| {
            // A file that is gone: its directory resolved.
            let dir = path.parent()?.canonicalize().ok()?;
            Some(dir.join(path.file_name()?))
        });
        for path in [Some(path), resolved].into_iter().flatten() {
            for (root, dir) in &self.package_roots {
                if let Ok(rest) = path.strip_prefix(dir) {
                    if rest.as_os_str().is_empty() {
                        return Some(root.clone());
                    }
                    // A name that is not UTF-8 has no path in the world.
                    return relative(rest).map(|rest| join(root, &rest));
                }
            }
        }
        None
    }

    /// Where a file of the world is on disk: under the project directory,
    /// or, for a file of a package read from outside the project, under
    /// the package's directory (#1178).
    pub fn disk_path(&self, path: &str) -> PathBuf {
        for (root, dir) in &self.package_roots {
            if let Some(rest) = path.strip_prefix(root.as_str())
                && (rest.is_empty() || rest.starts_with('/'))
            {
                return rest
                    .split('/')
                    .filter(|part| !part.is_empty())
                    .fold(dir.clone(), |dir, part| dir.join(part));
            }
        }
        path.split('/')
            .fold(self.root.clone(), |dir, part| dir.join(part))
    }

    /// The project paths that an event's path stands for: its own, and
    /// those of the links that lead to it.
    fn project_paths(&self, path: &Path) -> Vec<String> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        let mut out = Vec::new();
        for base in [&self.root, &self.canonical] {
            if let Some(rel) = path.strip_prefix(base).ok().and_then(relative) {
                out.push(rel);
            }
        }
        // The path resolved, and, since it may be gone or now be a link to
        // somewhere else, the path in its resolved directory.
        let in_dir = path
            .parent()
            .and_then(|dir| dir.canonicalize().ok())
            .zip(path.file_name())
            .map(|(dir, name)| dir.join(name));
        let resolved = path.canonicalize().ok();
        for resolved in resolved.iter().chain(&in_dir) {
            if let Some(rel) = resolved
                .strip_prefix(&self.canonical)
                .ok()
                .and_then(relative)
            {
                out.push(rel);
            }
            for (link, target) in &self.links {
                if let Ok(rest) = resolved.strip_prefix(target)
                    && let Some(rest) = relative(rest)
                {
                    out.push(join(link, &rest));
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Brings the world in step with the disk at one project path.
    fn refresh(
        &mut self,
        world: &mut World,
        rel: &str,
        update: &mut Update,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<(), LoadError> {
        if is_hidden(rel) {
            return Ok(());
        }
        // The files of a package outside the project hold these paths.
        if self.package_roots.keys().any(|root| is_under(rel, root)) {
            return Ok(());
        }
        if rel.is_empty() {
            update.changed.extend(self.load(world, warnings)?);
            return Ok(());
        }
        if rel == MANIFEST {
            return self.refresh_manifest(world, update, warnings);
        }
        if rel == LOCKFILE {
            return self.refresh_lockfile(world, update, warnings);
        }
        if is_under(rel, PROJECT_FONT_DIR) {
            let before = world.font_files().clone();
            self.load_fonts(world, warnings);
            if *world.font_files() != before {
                update.changed.insert(rel.to_owned());
            }
            return Ok(());
        }
        let full = self.root.join(rel);
        self.links.retain(|link, _| !is_under(link, rel));
        self.aliases.retain(|alias, _| !is_under(alias, rel));
        // A source that a link outside the project stands for, in a
        // directory a read of the project follows, is recorded as a read
        // would record it.
        let dir = rel.rsplit_once('/').map_or("", |(dir, _)| dir);
        if is_source(rel)
            && !self.outputs.contains(rel)
            && self.is_link(&full)
            && let Ok(target) = full.canonicalize()
            && !target.starts_with(&self.canonical)
            && target.is_file()
            && self.chain(dir).is_some()
        {
            for path in world.paths_under(rel) {
                if remove(world, &path) {
                    update.changed.insert(path);
                }
            }
            let file = ProjectFile::not_taken(rel.to_owned(), target, Unreadable::LinkOutOfProject);
            set(world, file, &mut update.changed)?;
            return Ok(());
        }
        // Reads are limited to the project, and leave out outputs, which
        // a path may reach through a link or in another letter case.
        let canonical = full
            .canonicalize()
            .ok()
            .filter(|c| c.starts_with(&self.canonical));
        let output = output_at(&full, &self.canonical_outputs());
        if let Some(output) = &output
            && output != rel
            && !self.outputs.contains(rel)
            && self.chain(dir).is_some()
        {
            self.aliases.insert(rel.to_owned(), output.clone());
        }
        let canonical = canonical.filter(|_| output.is_none());
        let metadata = canonical
            .as_ref()
            .filter(|_| !self.outputs.contains(rel))
            .and_then(|c| fs::metadata(c).ok());
        // Gone, or an output: the world no longer has it.
        let Some(metadata) = metadata else {
            for path in world.paths_under(rel) {
                if remove(world, &path) {
                    update.changed.insert(path);
                }
            }
            return Ok(());
        };
        let canonical = canonical.expect("there is metadata");
        // The directories it is in must be ones a read of the project
        // follows, and so must it if it is a directory.
        let chain = if metadata.is_dir() {
            self.chain(rel)
        } else {
            self.chain(dir)
        };
        // A read of the project would not reach it: the world no longer
        // has what is under it.
        let Some(chain) = chain else {
            for path in world.paths_under(rel) {
                if remove(world, &path) {
                    update.changed.insert(path);
                }
            }
            return Ok(());
        };
        if self.is_link(&full) {
            self.links.insert(rel.to_owned(), canonical.clone());
        }

        if metadata.is_dir() {
            let mut files = Vec::new();
            let mut found = Found::default();
            if let Err(e) = self.scan(rel, chain, &mut files, &mut found, warnings) {
                // As a read of the project leaves it out.
                warnings.push(unreadable(rel, &e.to_string()));
                self.links.remove(rel);
                for path in world.paths_under(rel) {
                    if remove(world, &path) {
                        update.changed.insert(path);
                    }
                }
                return Ok(());
            }
            self.links.extend(found.links);
            self.aliases.extend(found.aliases);
            let found: BTreeSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
            // The files of packages outside the project and of those the
            // host serves are not the directory's.
            let mut kept = host_served(world, found.iter().copied());
            kept.extend(self.package_roots.keys().cloned());
            for path in world.paths_under(rel) {
                if !found.contains(path.as_str())
                    && !kept.iter().any(|root| is_under(&path, root))
                    && remove(world, &path)
                {
                    update.changed.insert(path);
                }
            }
            files.sort_by(|a, b| a.path.cmp(&b.path));
            set_all(world, files, &mut update.changed, &self.canonical)?;
        } else if metadata.is_file() {
            // A directory that is now a file.
            for path in world.paths_under(rel) {
                if path != rel && remove(world, &path) {
                    update.changed.insert(path);
                }
            }
            if !is_source(rel) {
                let file = ProjectFile {
                    path: rel.to_owned(),
                    disk: canonical,
                    bytes: None,
                    refused: None,
                };
                set_data(world, vec![file], &mut update.changed, &self.canonical);
                return Ok(());
            }
            let file = match fs::read(&canonical) {
                Ok(bytes) => ProjectFile {
                    path: rel.to_owned(),
                    disk: canonical,
                    bytes: Some(bytes),
                    refused: None,
                },
                Err(e) => ProjectFile::not_taken(
                    rel.to_owned(),
                    canonical,
                    Unreadable::Io(e.to_string().into()),
                ),
            };
            set(world, file, &mut update.changed)?;
        } else {
            // Neither a file nor a directory, which a read leaves out.
            for path in world.paths_under(rel) {
                if remove(world, &path) {
                    update.changed.insert(path);
                }
            }
        }
        Ok(())
    }

    fn refresh_manifest(
        &mut self,
        world: &mut World,
        update: &mut Update,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<(), LoadError> {
        let text = match self.read_manifest() {
            Ok(text) => text,
            Err(e) => {
                // The world keeps the manifest it has.
                warnings.push(warning(e.to_string()));
                return Ok(());
            }
        };
        let before = world.manifest().clone();
        match world.set_manifest(&text) {
            Ok(()) => {
                if *world.manifest() != before {
                    update.changed.insert(MANIFEST.into());
                    if world.manifest().components != before.components {
                        update.changed.extend(self.load_packages(world, warnings)?);
                    }
                    let outputs = self.outputs.clone();
                    self.set_outputs(world);
                    // At once, so that the marks follow the outputs even if
                    // a later step of the update fails.
                    update.changed.extend(self.mark_outputs(world));
                    // A file that was an output may be an input now, and
                    // the other way round, under any path that reaches it:
                    // the project is read again.
                    if outputs != self.outputs {
                        update.changed.extend(self.load(world, warnings)?);
                    }
                }
            }
            Err(errors) => {
                let errors = ProjectErrors::new(Some(&text), None, errors);
                merge(&mut update.errors, errors);
            }
        }
        Ok(())
    }

    fn refresh_lockfile(
        &mut self,
        world: &mut World,
        update: &mut Update,
        warnings: &mut Vec<Diagnostic>,
    ) -> Result<(), LoadError> {
        let text = match self.read_lockfile() {
            Ok(text) => text,
            Err(e) => {
                warnings.push(warning(e.to_string()));
                return Ok(());
            }
        };
        let before = world.lockfile().clone();
        match world.set_lockfile(text.as_deref()) {
            Ok(()) => {
                if *world.lockfile() != before {
                    update.changed.insert(LOCKFILE.into());
                    // The locked fonts come from the font cache.
                    self.load_fonts(world, warnings);
                }
            }
            Err(errors) => {
                let errors = ProjectErrors::new(None, text.as_deref(), errors);
                merge(&mut update.errors, errors);
            }
        }
        Ok(())
    }

    /// Reads the project's fonts again, warning when they cannot be read.
    fn load_fonts(&self, world: &mut World, warnings: &mut Vec<Diagnostic>) {
        if let Err(e) = world.load_fonts(&self.root, self.font_cache.as_ref()) {
            warnings.push(warning(format!("cannot read the project's fonts: {e}")));
        }
    }

    /// Whether a path is a symbolic link.
    fn is_link(&self, path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
    }

    /// The canonical paths of the directories a project directory is in,
    /// itself included, which a link under it must not lead back to; `None`
    /// when a read of the project would not reach it: one of them is the
    /// font directory, leaves the project, is a link to a directory it is
    /// in, or cannot be resolved.
    fn chain(&self, rel: &str) -> Option<Vec<PathBuf>> {
        let mut chain = vec![self.canonical.clone()];
        let mut prefix = String::new();
        for name in rel.split('/').filter(|name| !name.is_empty()) {
            prefix = join(&prefix, name);
            if prefix == PROJECT_FONT_DIR {
                return None;
            }
            let canonical = self.root.join(&prefix).canonicalize().ok()?;
            if !canonical.starts_with(&self.canonical) || chain.contains(&canonical) {
                return None;
            }
            chain.push(canonical);
        }
        Some(chain)
    }

    /// The canonical paths the builds write to, where their directories
    /// exist, with the outputs' project paths.
    fn canonical_outputs(&self) -> BTreeMap<PathBuf, String> {
        self.outputs
            .iter()
            .filter_map(|output| {
                let path = self.root.join(output);
                let dir = path.parent()?.canonicalize().ok()?;
                Some((dir.join(path.file_name()?), output.clone()))
            })
            .collect()
    }

    /// Reads the files under the project directory `start`, whose own
    /// directories, from the project's on, have the canonical paths in
    /// `chain`. Fails only when `start` cannot be read.
    fn scan(
        &self,
        start: &str,
        chain: Vec<PathBuf>,
        files: &mut Vec<ProjectFile>,
        found: &mut Found,
        warnings: &mut Vec<Diagnostic>,
    ) -> io::Result<()> {
        let outputs = self.canonical_outputs();
        let mut dirs = vec![(start.to_owned(), chain)];
        while let Some((dir, chain)) = dirs.pop() {
            let entries = fs::read_dir(self.root.join(&dir)).and_then(|entries| {
                entries
                    .map(|entry| entry.and_then(|e| Ok((e.file_type()?, e))))
                    .collect::<io::Result<Vec<_>>>()
            });
            let mut entries = match entries {
                Ok(entries) => entries,
                Err(e) if dir == start => return Err(e),
                Err(e) => {
                    warnings.push(unreadable(&dir, &e.to_string()));
                    continue;
                }
            };
            entries.sort_by_key(|(_, entry)| entry.file_name());
            let here = chain.last().expect("a chain holds the project").clone();
            for (file_type, entry) in entries {
                // A name that is not Unicode cannot be named in a document.
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let path = join(&dir, &name);
                let target = if file_type.is_symlink() {
                    // Reads are limited to the project. A source that a
                    // link outside stands for is recorded, so that a build
                    // that names it says why it is not read.
                    match entry.path().canonicalize() {
                        Ok(target) if target.starts_with(&self.canonical) => Some(target),
                        Ok(target) if is_source(&path) && target.is_file() => {
                            files.push(ProjectFile::not_taken(
                                path,
                                target,
                                Unreadable::LinkOutOfProject,
                            ));
                            continue;
                        }
                        Ok(_) => continue,
                        // A link to an output the build has not written yet.
                        Err(_) => {
                            if let Some(output) = output_at(&entry.path(), &outputs) {
                                found.aliases.insert(path, output);
                            }
                            continue;
                        }
                    }
                } else {
                    None
                };
                let is_dir = match &target {
                    Some(target) => target.is_dir(),
                    None => file_type.is_dir(),
                };
                if is_dir {
                    if path == PROJECT_FONT_DIR {
                        continue;
                    }
                    let link = target.is_some();
                    let target = match target {
                        Some(target) => target,
                        None => here.join(&name),
                    };
                    // A link to a directory it is in would never end.
                    if chain.contains(&target) {
                        continue;
                    }
                    if link {
                        found.links.insert(path.clone(), target.clone());
                    }
                    let mut chain = chain.clone();
                    chain.push(target);
                    dirs.push((path, chain));
                    continue;
                }
                let is_file = match &target {
                    Some(target) => target.is_file(),
                    None => file_type.is_file(),
                };
                if !is_file || path == MANIFEST || path == LOCKFILE || self.outputs.contains(&path)
                {
                    continue;
                }
                // An output reached through a link, or in another letter
                // case where the file system ignores case, is still an
                // output.
                let canonical = target.clone().unwrap_or_else(|| here.join(&name));
                if let Some(output) = output_of(&canonical, &outputs) {
                    found.aliases.insert(path, output);
                    continue;
                }
                if let Some(target) = target {
                    found.links.insert(path.clone(), target);
                }
                // Only sources are read now; any other file when a build
                // names it.
                if !is_source(&path) {
                    files.push(ProjectFile {
                        path,
                        disk: canonical,
                        bytes: None,
                        refused: None,
                    });
                    continue;
                }
                files.push(match fs::read(entry.path()) {
                    Ok(bytes) => ProjectFile {
                        path,
                        disk: canonical,
                        bytes: Some(bytes),
                        refused: None,
                    },
                    Err(e) => ProjectFile::not_taken(
                        path,
                        canonical,
                        Unreadable::Io(e.to_string().into()),
                    ),
                });
            }
        }
        Ok(())
    }
}

/// What a scan of the project finds besides its files.
#[derive(Default)]
struct Found {
    /// The links, by project path, with the canonical paths they lead to.
    links: BTreeMap<String, PathBuf>,
    /// The paths that reach an output's file although they are not its own
    /// path, with the output's project path.
    aliases: BTreeMap<String, String>,
}

/// The output whose file a canonical path is, given the canonical paths of
/// the outputs ([`Loader::canonical_outputs`]): the same path, or the same
/// path in another letter case where the file system takes it for the
/// same file.
fn output_of(canonical: &Path, outputs: &BTreeMap<PathBuf, String>) -> Option<String> {
    if let Some(output) = outputs.get(canonical) {
        return Some(output.clone());
    }
    let folded = canonical.to_str()?.to_lowercase();
    outputs
        .iter()
        .find(|(path, _)| {
            path.to_str().is_some_and(|p| p.to_lowercase() == folded) && same_file(path, canonical)
        })
        .map(|(_, output)| output.clone())
}

/// The output whose file a path names: through [`output_of`] once
/// resolved, or, for a link whose file does not exist (yet), by where the
/// link leads.
fn output_at(path: &Path, outputs: &BTreeMap<PathBuf, String>) -> Option<String> {
    if let Ok(canonical) = path.canonicalize() {
        return output_of(&canonical, outputs);
    }
    let target = path.parent()?.join(fs::read_link(path).ok()?);
    let dir = target.parent()?.canonicalize().ok()?;
    outputs.get(&dir.join(target.file_name()?)).cloned()
}

/// Whether two paths that differ only in letter case name the same file,
/// as they do where the file system ignores case.
fn same_file(a_path: &Path, b_path: &Path) -> bool {
    let (Ok(a), Ok(b)) = (fs::metadata(a_path), fs::metadata(b_path)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    // Elsewhere a canonical path has the letter case of the file on disk.
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        a_path.canonicalize().ok() == b_path.canonicalize().ok()
    }
}

/// The project paths of the files that the builds of the world's manifest
/// write, each shuffled version among them
/// ([`World::versioned_builds`]), with the build that writes each, as
/// messages name it: `markscheme, pdf`.
pub(crate) fn output_builds(world: &World) -> BTreeMap<String, ecow::EcoString> {
    world
        .versioned_builds()
        .iter()
        .filter_map(|build| {
            let path = world.manifest().versioned_output_path(
                build.variant.as_ref(),
                build.version.as_ref(),
                build.target,
            )?;
            let path = ProjectPath::new(&path)?;
            let mut name: Vec<String> = Vec::new();
            name.extend(build.variant.as_ref().map(|v| v.as_str().to_owned()));
            name.extend(build.version.as_ref().map(|v| format!("version {v}")));
            name.push(build.target.as_str().to_owned());
            Some((path.as_str().to_owned(), name.join(", ").into()))
        })
        .collect()
}

/// The roots of the packages the world's manifest declares, by version or
/// by a path, under which the world holds the files the host served
/// ([`crate::served::serve`]) and none of `found`, the files a folder or
/// store holds, lie: a read of every file keeps the files there, which the
/// host sets again only when it serves another set. A root under which the
/// folder or store holds files is theirs from then on, also once they no
/// longer hold any, until the host serves the package again (#1466).
pub(crate) fn host_served<'a>(
    world: &mut World,
    found: impl IntoIterator<Item = &'a str> + Clone,
) -> Vec<String> {
    let taken: Vec<String> = world
        .served_root_list()
        .filter(|root| found.clone().into_iter().any(|path| is_under(path, root)))
        .collect();
    for root in taken {
        world.set_served_root(&root, false);
    }
    world
        .manifest()
        .components
        .declared
        .iter()
        .filter_map(|decl| folio_core::package::served_root(&decl.name.v))
        .map(|root| root.as_str().to_owned())
        .filter(|root| world.is_served_root(root))
        .collect()
}

/// The byte order mark, which the loader leaves out of a source's text.
const BOM: &str = "\u{FEFF}";

/// Whether a project path names a source: a `.fol` or `.fsty` file.
pub(crate) fn is_source(path: &str) -> bool {
    matches!(
        Path::new(path).extension().and_then(|e| e.to_str()),
        Some("fol" | "fsty")
    )
}

/// Sets files in a world, as [`set`] does sources and [`set_data`] the
/// other files, which it sets together.
fn set_all(
    world: &mut World,
    files: Vec<ProjectFile>,
    changed: &mut BTreeSet<String>,
    root: &Path,
) -> Result<(), WorldError> {
    let mut data = Vec::new();
    for file in files {
        if is_source(&file.path) {
            set(world, file, changed)?;
        } else {
            data.push(file);
        }
    }
    set_data(world, data, changed, root);
    Ok(())
}

/// Sets a source in a world. Records its path in `changed` if the world
/// had it differently. A source that was not taken, or is not UTF-8, is
/// recorded as unreadable with why, which a build that names it reports;
/// leaves out files whose paths a document cannot name.
pub(crate) fn set(
    world: &mut World,
    file: ProjectFile,
    changed: &mut BTreeSet<String>,
) -> Result<(), WorldError> {
    // The files of a first-party component the compiler carries as a
    // package are its own (D-1588-1).
    if world.is_bundled(&file.path) {
        return Ok(());
    }
    let text = match (file.bytes, file.refused) {
        (Some(bytes), None) => String::from_utf8(bytes).map_err(|_| Unreadable::NotUtf8),
        (_, Some(why)) => Err(why),
        (None, None) => Err(Unreadable::Io("it was not read".into())),
    };
    let text = match text {
        Ok(text) => text,
        Err(why) => {
            let removed = world.remove_source(&file.path);
            if world.set_unreadable(&file.path, Some(why)) || removed {
                changed.insert(file.path);
            }
            return Ok(());
        }
    };
    // Some editors start UTF-8 files with a byte-order mark, which is not
    // part of the text. Diagnostics count bytes in the file, so the world
    // records its length.
    let (text, start) = match text.strip_prefix(BOM) {
        Some(rest) => (rest, BOM.len()),
        None => (&text[..], 0),
    };
    if let Some(source) = world.source(&file.path)
        && source.text() == text
    {
        let id = source.id();
        world.set_text_start(id, start);
        return Ok(());
    }
    match world.set_source(&file.path, text) {
        Ok(id) => {
            world.set_text_start(id, start);
            changed.insert(file.path);
            Ok(())
        }
        Err(WorldError::InvalidPath(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Sets image and data files in a world, all new ones at once, as files
/// read when a build names them, and only while they are inside the
/// project, the canonical path `root`. A file the world has and a build has
/// read is read again now, and recorded in `changed` if it reads
/// differently; a file that no build has read is set afresh, unread, and
/// not recorded, since no build depends on it. Leaves out files whose
/// paths a document cannot name.
fn set_data(
    world: &mut World,
    files: Vec<ProjectFile>,
    changed: &mut BTreeSet<String>,
    root: &Path,
) {
    let mut contents = Vec::new();
    for file in files {
        let Some(path) = ProjectPath::new(&file.path) else {
            continue;
        };
        if world.is_bundled(&file.path) {
            continue;
        }
        let content = FileContent::in_project(file.disk, root);
        let Some(old) = world.file_content(&file.path) else {
            contents.push((path, content));
            changed.insert(file.path);
            continue;
        };
        match old.loaded() {
            // Nothing read it: set afresh, unread.
            None => contents.push((path, content)),
            Some(before) => {
                let _ = content.load();
                if content.loaded() != Some(before) {
                    contents.push((path, content));
                    changed.insert(file.path);
                }
            }
        }
    }
    world.set_contents(contents);
}

/// Removes a source, data file or unreadable source from a world. Returns
/// whether there was one.
pub(crate) fn remove(world: &mut World, path: &str) -> bool {
    let source = world.remove_source(path);
    let file = world.remove_file(path);
    // An output's mark is the loader's to keep ([`Loader::mark_outputs`]),
    // whatever happens on disk at its path.
    let output = world
        .unreadable_sources()
        .any(|(p, why)| p.as_str() == path && matches!(why, Unreadable::Output(_)));
    let unreadable = !output && world.set_unreadable(path, None);
    source || file || unreadable
}

/// Whether a project path names a hidden file or directory, or one in a
/// hidden directory.
pub(crate) fn is_hidden(path: &str) -> bool {
    path.split('/').any(|name| name.starts_with('.'))
}

/// Whether a project path is `dir` or under it.
fn is_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Joins two project paths, either of which may be empty.
fn join(dir: &str, name: &str) -> String {
    match (dir.is_empty(), name.is_empty()) {
        (true, _) => name.to_owned(),
        (_, true) => dir.to_owned(),
        _ => format!("{dir}/{name}"),
    }
}

/// A path relative to the project as a project path, with `/` as
/// separator; `None` if it leaves the project or a name is not Unicode.
fn relative(path: &Path) -> Option<String> {
    let mut out = String::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => out = join(&out, name.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

/// Adds the errors of one project file to those of the other.
fn merge(errors: &mut Option<ProjectErrors>, new: ProjectErrors) {
    match errors {
        None => *errors = Some(new),
        Some(errors) => {
            for id in [World::MANIFEST, World::LOCKFILE] {
                use crate::diag::Files;
                if let (Some(path), Some(lines)) = (new.files.path(id), new.files.lines(id)) {
                    errors.files.insert(id, path, lines.text());
                }
            }
            errors.diagnostics.extend(new.diagnostics);
        }
    }
}

/// A warning about the project without a place in a file.
fn warning(message: String) -> Diagnostic {
    Diagnostic::warning(DiagSpan::detached(), message)
}

/// The warning that a directory cannot be read.
fn unreadable(path: &str, why: &str) -> Diagnostic {
    warning(format!("cannot read `{path}`: {why}"))
        .with_hint("a document that uses a file in it reports it as not found")
}

/// A package as `folio components update` locks it in `folio.lock` (SPEC
/// §3.6, §4.1).
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PackagePin {
    /// The package's name, as the project declares it.
    pub name: folio_core::project::ComponentName,
    /// Its version, from its manifest.
    pub version: semver::Version,
    /// The SHA-256 hash of its files
    /// ([`folio_core::package::package_hash`]).
    pub hash: [u8; 32],
}

/// The pins of the packages a world's project declares by path that can be
/// hosted, in declaration order, and the problems reading the packages
/// found, other than those about their pins ([`folio_core::package::PIN_CODE`]):
/// a package with problems that keep it from being hosted has no pin.
pub fn package_pins(world: &World) -> (Vec<PackagePin>, Vec<Diagnostic>) {
    let db = world.db();
    let project = world.project();
    let pins = folio_core::package::pins(db, project)
        .into_iter()
        .map(|(name, version, hash)| PackagePin {
            name,
            version,
            hash,
        })
        .collect();
    let mut seen = std::collections::HashSet::new();
    let problems =
        folio_core::package::packages::accumulated::<folio_core::diag::Reported>(db, project)
            .into_iter()
            .map(|reported| reported.0.clone())
            .filter(|d| d.code.as_deref() != Some(folio_core::package::PIN_CODE))
            .filter(|d| seen.insert(d.clone()))
            .collect();
    (pins, problems)
}

/// The bindings of unqualified names that `folio components update`
/// records in `folio.lock` (SPEC §3.6,
/// [`folio_core::package::bindings`]).
pub fn package_bindings(world: &World) -> Vec<NameBinding> {
    folio_core::package::bindings(world.db(), world.project())
}

pub use folio_core::package::NameBinding;

/// What [`lock_components`] locks: the new `folio.lock`, what changed in
/// it, and the warnings reading the packages found.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Locked {
    /// The lockfile with every package locked and every name bound.
    pub lockfile: crate::Lockfile,
    /// What changed, one line each (`locked `@school/house` at version
    /// 1.2.0`); empty when the lockfile already locked everything as it is.
    pub notes: Vec<String>,
    /// Problems reading the packages that keep none from being locked.
    pub warnings: Vec<Diagnostic>,
    /// Whether the project declares any package to lock.
    pub declares_packages: bool,
}

/// Why [`lock_components`] locked nothing.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum LockError {
    /// A package has errors that keep it from being hosted; with every
    /// problem found.
    Problems(Vec<Diagnostic>),
    /// A requested binding is not `NAME=COMPONENT` or names nothing: the
    /// message.
    Bind(String),
}

impl Display for LockError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Problems(problems) => {
                let errors: Vec<&str> = problems
                    .iter()
                    .filter(|d| d.severity == crate::Severity::Error)
                    .map(|d| d.message.as_str())
                    .collect();
                write!(f, "nothing was locked: {}", errors.join("; "))
            }
            Self::Bind(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for LockError {}

/// Locks the packages a world's project declares in its `folio.lock`, as
/// `folio components update` does (SPEC §3.6, §4.1), packages declared by
/// a path and those a host serves ([`crate::served`]) alike: each at its
/// version and the hash of its files, the locks of components the project
/// no longer declares removed, the bindings of unqualified names the
/// compiler records and then those `bind` asks for (`NAME=COMPONENT`,
/// such as `question=exam`), every other entry kept. Returns the new
/// lockfile, which the caller writes; the world is not changed.
pub fn lock_components(world: &World, bind: &[&str]) -> Result<Locked, LockError> {
    let (pins, problems) = package_pins(world);
    if problems
        .iter()
        .any(|d| d.severity == crate::Severity::Error)
    {
        return Err(LockError::Problems(problems));
    }
    let mut lock = world.lockfile().clone();
    let mut notes: Vec<String> = Vec::new();
    for pin in &pins {
        let name = pin.name.as_str();
        match lock.component(name) {
            None => notes.push(format!("locked `{name}` at version {}", pin.version)),
            Some(old) if old.version.v != pin.version => notes.push(format!(
                "locked `{name}` again, at version {} (it was {})",
                pin.version, old.version.v
            )),
            Some(old) if old.hash.v.0 != pin.hash => notes.push(format!(
                "locked `{name}` again, at version {}: its files changed",
                pin.version
            )),
            Some(_) => {}
        }
        lock.set_component(pin.name.clone(), pin.version.clone(), pin.hash);
    }
    // The locks of components the project no longer declares.
    let declared: Vec<String> = world
        .manifest()
        .components
        .declared
        .iter()
        .map(|d| d.name.v.as_str().to_owned())
        .collect();
    let stale: Vec<String> = lock
        .components
        .iter()
        .map(|c| c.name.v.as_str().to_owned())
        .filter(|name| !declared.contains(name))
        .collect();
    for name in stale {
        lock.remove_component(&name);
        notes.push(format!(
            "removed the lock of `{name}`, which the project no longer declares"
        ));
    }

    // The bindings of unqualified names (SPEC §3.6): those the compiler
    // records, then those asked for.
    let mut bindings = package_bindings(world);
    for request in bind {
        let Some((name, component)) = request.split_once('=') else {
            return Err(LockError::Bind(format!(
                "`--bind {request}` is not `NAME=COMPONENT`, such as `question=exam`"
            )));
        };
        match requested_bindings(world, name.trim(), component.trim()) {
            Ok(found) => {
                for wanted in found {
                    bindings.retain(|b| !(b.property == wanted.property && b.name == wanted.name));
                    bindings.push(wanted);
                }
            }
            Err(message) => return Err(LockError::Bind(format!("`--bind {request}`: {message}"))),
        }
    }
    let old = lock.bindings.clone();
    for property in [false, true] {
        let before = match property {
            false => &old.elements,
            true => &old.properties,
        };
        for binding in before {
            if !bindings
                .iter()
                .any(|b| b.property == property && b.name == binding.name.v)
            {
                lock.remove_binding(property, binding.name.v.as_str());
                notes.push(format!(
                    "removed the binding of `{}`, as `{}` no longer has it",
                    binding.name.v, binding.component.v
                ));
            }
        }
    }
    let mut bound = 0;
    for binding in &bindings {
        let before = match binding.property {
            false => old.element(binding.name.as_str()),
            true => old.property(binding.name.as_str()),
        };
        match before {
            Some(component) if component == &binding.component => continue,
            Some(component) => notes.push(format!(
                "bound `{}` to `{}` (it was bound to `{component}`)",
                binding.name, binding.component
            )),
            None => bound += 1,
        }
        lock.set_binding(
            binding.property,
            binding.name.clone(),
            binding.component.clone(),
        );
    }
    if bound > 0 {
        notes.push(format!(
            "bound {bound} unqualified {} to the components that have {}",
            if bound == 1 { "name" } else { "names" },
            if bound == 1 { "it" } else { "them" }
        ));
    }
    Ok(Locked {
        lockfile: lock,
        notes,
        warnings: problems,
        declares_packages: !pins.is_empty(),
    })
}

/// The problems found hosting the components of a world's project (its
/// packages among them), other than those about package pins
/// ([`folio_core::package::PIN_CODE`]): a declared component the compiler
/// cannot host, a package with errors, a namespace two components share.
pub fn component_problems(world: &World) -> Vec<Diagnostic> {
    let db = world.db();
    let project = world.project();
    folio_core::db::component_host(db, project);
    let mut seen = std::collections::HashSet::new();
    folio_core::db::component_host::accumulated::<folio_core::diag::Reported>(db, project)
        .into_iter()
        .map(|reported| reported.0.clone())
        .filter(|d| d.code.as_deref() != Some(folio_core::package::PIN_CODE))
        .filter(|d| seen.insert(d.clone()))
        .collect()
}

/// A component available to a project, as `folio components` lists it
/// (SPEC §12.1): a first-party component, declared or not, another
/// registered component the project declares, or a package.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ComponentInfo {
    /// Its name: `exam`, `@school/house`.
    pub name: String,
    /// The namespace of its elements and properties.
    pub namespace: String,
    /// `"first-party"`, `"package"` or `"native"` (a registered component
    /// the project declares by version).
    pub kind: &'static str,
    /// Its own version.
    pub version: String,
    /// The interface version it targets (SPEC §3.5).
    pub interface: u32,
    /// The targets it maps its elements to (SPEC §3.2): its manifest's and
    /// those its elements' mappings name, in the order `pdf`, `docx`,
    /// `pptx`, `live`.
    pub targets: Vec<&'static str>,
    /// Whether the project declares it in `[components]`. A first-party
    /// component it does not declare is listed but not used (D-1557-1).
    pub declared: bool,
    /// `"strict"` or `"local"` (SPEC §5.5).
    pub formatting: &'static str,
    /// For a package, the path the project declares it by.
    pub path: Option<String>,
    /// The version and `sha256:` hash `folio.lock` locks it at, if it
    /// does, and whether the lock is current: whether the package still
    /// has that version and the hash of its files (always for a component
    /// that is not a package).
    pub locked: Option<(String, String, bool)>,
    /// How many elements it declares.
    pub elements: usize,
    /// How many stylesheet properties it declares.
    pub properties: usize,
    /// How many faces for dynamic elements it declares.
    pub faces: usize,
}

/// The components available to a world's project, in the order they are
/// hosted: first-party and other registered components in registration
/// order, then the packages in declaration order. A package with errors
/// that keep it from being hosted is not listed; [`package_pins`] reports
/// why.
pub fn components(world: &World) -> Vec<ComponentInfo> {
    use folio_component::{Formatting, Registered, Target};
    use folio_core::project::{ComponentSource, is_first_party};
    let db = world.db();
    let project = world.project();
    let manifest = world.manifest();
    let lockfile = world.lockfile();
    let info = |c: &Registered, kind: &'static str, path: Option<String>, current: bool| {
        let mapped = |t: &Target| {
            c.manifest.targets.contains(t)
                || c.declarations
                    .mappings
                    .iter()
                    .any(|m| m.targets.contains(t))
        };
        let targets = [Target::Pdf, Target::Docx, Target::Pptx, Target::Live]
            .into_iter()
            .filter(mapped)
            .map(Target::as_str)
            .collect();
        ComponentInfo {
            name: c.name().as_str().to_owned(),
            namespace: c.manifest.namespace().as_str().to_owned(),
            kind,
            version: c.manifest.version.to_string(),
            interface: c.manifest.interface,
            targets,
            declared: manifest.components.is_enabled(c.name().as_str()),
            formatting: match c.manifest.formatting {
                Formatting::Local => "local",
                _ => "strict",
            },
            path,
            locked: lockfile
                .component(c.name().as_str())
                .map(|l| (l.version.v.to_string(), l.hash.v.to_string(), current)),
            elements: c.elements().count(),
            properties: c.declarations.properties.len(),
            faces: c.declarations.faces.len(),
        }
    };
    let mut out = Vec::new();
    for c in project.components(db).components() {
        if is_first_party(c.name()) {
            out.push(info(c, "first-party", None, true));
        } else if manifest
            .components
            .declared
            .iter()
            .any(|d| &d.name.v == c.name())
        {
            out.push(info(c, "native", None, true));
        }
    }
    // The first-party components the compiler carries as packages
    // (D-1588-1), declared or not.
    for package in folio_core::package::bundled(db, project) {
        out.push(info(&package.registered, "first-party", None, true));
    }
    for package in folio_core::package::packages(db, project)
        .iter()
        .filter(|p| !p.bundled)
    {
        let path = manifest
            .components
            .declared
            .iter()
            .find(|d| d.name.v == package.manifest.name.v)
            .and_then(|d| match &d.source {
                ComponentSource::Path(path) => Some(path.v.as_str().to_owned()),
                ComponentSource::Version(_) => None,
            });
        let current = lockfile
            .component(package.manifest.name.v.as_str())
            .is_some_and(|l| {
                l.version.v == package.manifest.version.v
                    && l.hash.v.0
                        == folio_core::package::package_hash(db, project, package.root.clone())
            });
        out.push(info(&package.registered, "package", path, current));
    }
    out
}

/// The bindings that `--bind NAME=COMPONENT` of `folio components update`
/// asks for (SPEC §3.6): the element, the property or both named `name` of
/// the component in use named `component`. Fails, saying why, when the
/// project uses no such component or it has no such name.
pub fn requested_bindings(
    world: &World,
    name: &str,
    component: &str,
) -> Result<Vec<NameBinding>, String> {
    let Some(name) = folio_core::project::Name::new(name) else {
        return Err(format!("`{name}` is not a name"));
    };
    let db = world.db();
    let project = world.project();
    // A binding names a first-party component or a package that is locked
    // with it (SPEC §4.1).
    let packages = folio_core::package::packages(db, project);
    let first_party = project
        .components(db)
        .components()
        .filter(|c| world.manifest().components.is_enabled(c.name().as_str()))
        .filter(|c| folio_core::project::is_first_party(c.name()));
    let Some(registered) = first_party
        .chain(packages.iter().map(|p| &p.registered))
        .find(|c| c.name().as_str() == component)
    else {
        return Err(format!(
            "the project uses no first-party component or package `{component}`"
        ));
    };
    let mut out = Vec::new();
    for property in [false, true] {
        let has = match property {
            false => registered.element(name.as_str()).is_some(),
            true => registered.property(name.as_str()).is_some(),
        };
        if has {
            out.push(NameBinding {
                property,
                name: name.clone(),
                component: registered.name().clone(),
            });
        }
    }
    if out.is_empty() {
        return Err(format!(
            "component `{component}` has no element or property `{name}`"
        ));
    }
    Ok(out)
}

/// A package read from outside the project.
struct OutsidePackage {
    /// Its root in the world: `@school/house`.
    root: String,
    /// Its directory, resolved.
    dir: PathBuf,
    /// Its files, under its root.
    files: Vec<ProjectFile>,
}

/// The files under a package's resolved directory `dir`, under the root
/// `root` in the world, in path order. Hidden files and directories, and
/// links that lead out of the package, are left out; a directory that
/// cannot be read is warned of.
fn scan_package(root: &str, dir: &Path, warnings: &mut Vec<Diagnostic>) -> Vec<ProjectFile> {
    let mut files = Vec::new();
    let mut seen = BTreeSet::from([dir.to_path_buf()]);
    let mut dirs = vec![(String::new(), dir.to_path_buf())];
    while let Some((rel, here)) = dirs.pop() {
        let entries = match fs::read_dir(&here).and_then(|e| e.collect::<io::Result<Vec<_>>>()) {
            Ok(entries) => entries,
            Err(e) => {
                warnings.push(unreadable(&join(root, &rel), &e.to_string()));
                continue;
            }
        };
        for entry in entries {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let Ok(target) = entry.path().canonicalize() else {
                continue;
            };
            if !target.starts_with(dir) {
                continue;
            }
            let rel = join(&rel, &name);
            if target.is_dir() {
                if seen.insert(target.clone()) {
                    dirs.push((rel, target));
                }
                continue;
            }
            let path = join(root, &rel);
            if ProjectPath::new(&path).is_none() {
                continue;
            }
            files.push(if is_source(&path) {
                match fs::read(&target) {
                    Ok(bytes) => ProjectFile {
                        path,
                        disk: target,
                        bytes: Some(bytes),
                        refused: None,
                    },
                    Err(e) => {
                        ProjectFile::not_taken(path, target, Unreadable::Io(e.to_string().into()))
                    }
                }
            } else {
                ProjectFile {
                    path,
                    disk: target,
                    bytes: None,
                    refused: None,
                }
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

impl ProjectFile {
    /// A source that was not taken, and why.
    fn not_taken(path: String, disk: PathBuf, why: Unreadable) -> Self {
        Self {
            path,
            disk,
            bytes: None,
            refused: Some(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(root: &Path, outputs: &[&str]) -> (Vec<String>, Vec<Diagnostic>) {
        let mut loader = Loader::new(root).unwrap();
        loader.outputs = outputs.iter().map(|&o| o.to_owned()).collect();
        let mut warnings = Vec::new();
        let files = loader.read_files(&mut warnings).unwrap();
        (files.into_iter().map(|f| f.path).collect(), warnings)
    }

    #[test]
    fn reads_the_project_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |path: &str, bytes: &[u8]| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        };
        write(MANIFEST, b"");
        write(LOCKFILE, b"");
        write("main.fol", b"= Forces");
        write("styles/exam.fsty", b"");
        write("data/points.csv", b"x,y\n");
        write(".git/config", b"");
        write("styles/.hidden.fsty", b"");
        write("fonts/serif.ttf", b"");
        write("out/main-exam.pdf", b"");
        write("out/figure.png", b"");
        write("outline/notes.fol", b"");

        let (paths, warnings) = read(root, &["out/main-exam.pdf"]);
        assert_eq!(
            paths,
            [
                "data/points.csv",
                "main.fol",
                "out/figure.png",
                "outline/notes.fol",
                "styles/exam.fsty"
            ]
        );
        assert!(warnings.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn follows_links_only_inside_the_project() {
        use std::os::unix::fs::symlink;

        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.csv"), b"x").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("main.fol"), b"").unwrap();
        fs::create_dir_all(root.join("shared/questions")).unwrap();
        fs::write(root.join("shared/questions/q1.fol"), b"").unwrap();
        symlink(root.join("main.fol"), root.join("alias.fol")).unwrap();
        symlink(outside.path().join("secret.csv"), root.join("secret.csv")).unwrap();
        symlink(outside.path(), root.join("elsewhere")).unwrap();
        symlink(root.join("shared/questions"), root.join("questions")).unwrap();
        symlink(root, root.join("loop")).unwrap();
        symlink(root.join("shared"), root.join("shared/questions/up")).unwrap();

        let (paths, _) = read(root, &[]);
        assert_eq!(
            paths,
            [
                "alias.fol",
                "main.fol",
                "questions/q1.fol",
                "shared/questions/q1.fol",
            ]
        );
    }

    /// An output written through a link to a directory inside the project
    /// is not read as an input (#230).
    #[cfg(unix)]
    #[test]
    fn leaves_out_outputs_written_through_links() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("main.fol"), b"").unwrap();
        fs::create_dir(root.join("build")).unwrap();
        symlink(root.join("build"), root.join("pdfs")).unwrap();
        // What a build with the output `pdfs/main.pdf` wrote.
        fs::write(root.join("build/main.pdf"), b"%PDF-").unwrap();
        fs::write(root.join("build/notes.csv"), b"").unwrap();

        let (paths, _) = read(root, &["pdfs/main.pdf"]);
        assert_eq!(paths, ["build/notes.csv", "main.fol", "pdfs/notes.csv"]);
    }

    #[cfg(unix)]
    #[test]
    fn warns_of_unreadable_directories() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("main.fol"), b"").unwrap();
        fs::create_dir(root.join("locked")).unwrap();
        fs::write(root.join("locked/x.csv"), b"").unwrap();
        fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
        // Permissions do not stop a privileged user.
        let readable = fs::read_dir(root.join("locked")).is_ok();

        let mut loader = Loader::new(root).unwrap();
        let mut warnings = Vec::new();
        let files = loader.read_files(&mut warnings);
        fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
        let files = files.unwrap();
        if !readable {
            assert_eq!(files.len(), 1);
            assert!(warnings[0].message.contains("`locked`"));
        }
    }

    /// A source that is not UTF-8, or a link out of the project, is
    /// recorded as unreadable on an update too, and forgotten once it is
    /// readable or gone (#343).
    #[cfg(unix)]
    #[test]
    fn records_unreadable_sources_on_updates() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("q.fol"), b"= Q\n").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join(MANIFEST),
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
        )
        .unwrap();
        fs::write(root.join("main.fol"), b"= A\n").unwrap();
        let mut loader = Loader::new(root).unwrap();
        let mut world = loader.world(World::builder()).unwrap();
        let mut warnings = Vec::new();
        loader.load(&mut world, &mut warnings).unwrap();
        let unreadable = |world: &World| {
            world.source("main.fol").is_none() && world.paths_under("main.fol") == ["main.fol"]
        };
        assert!(!unreadable(&world));

        fs::write(root.join("main.fol"), b"= \xb3\n").unwrap();
        let update = loader
            .update(&mut world, [root.join("main.fol")], &mut warnings)
            .unwrap();
        assert!(update.changed.contains("main.fol"));
        assert!(unreadable(&world));

        fs::write(root.join("main.fol"), b"= B\n").unwrap();
        loader
            .update(&mut world, [root.join("main.fol")], &mut warnings)
            .unwrap();
        assert_eq!(world.source("main.fol").unwrap().text(), "= B\n");
        assert!(!unreadable(&world));

        fs::remove_file(root.join("main.fol")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("q.fol"), root.join("main.fol")).unwrap();
        let update = loader
            .update(&mut world, [root.join("main.fol")], &mut warnings)
            .unwrap();
        assert!(update.changed.contains("main.fol"));
        assert!(unreadable(&world));

        fs::remove_file(root.join("main.fol")).unwrap();
        let update = loader
            .update(&mut world, [root.join("main.fol")], &mut warnings)
            .unwrap();
        assert!(update.changed.contains("main.fol"));
        assert!(world.paths_under("main.fol").is_empty());
        assert!(warnings.is_empty());
    }

    #[test]
    fn sets_sources_and_data() {
        let mut world = World::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = |path: &str, bytes: &[u8]| {
            let disk = root.join(path.replace(['/', '\\'], "_"));
            fs::write(&disk, bytes).unwrap();
            ProjectFile {
                path: path.into(),
                disk,
                bytes: is_source(path).then(|| bytes.to_vec()),
                refused: None,
            }
        };
        let mut changed = BTreeSet::new();
        let files = vec![
            file("bad.fol", &[0xff, 0xfe]),
            file("data/points.csv", b"x,y\n"),
            file("main.fol", b"= Forces\n"),
            file("bom.fol", "\u{FEFF}= Forces\n".as_bytes()),
            file("weird\\name.csv", b""),
        ];
        set_all(&mut world, files, &mut changed, &root).unwrap();
        assert_eq!(world.source("main.fol").unwrap().text(), "= Forces\n");
        assert_eq!(world.source("bom.fol").unwrap().text(), "= Forces\n");
        assert!(world.source("bad.fol").is_none());
        assert_eq!(world.paths_under("bad.fol"), ["bad.fol"]);
        assert_eq!(
            changed.iter().map(String::as_str).collect::<Vec<_>>(),
            ["bad.fol", "bom.fol", "data/points.csv", "main.fol"]
        );

        // The data file is not read until something asks for it.
        let content = world.file_content("data/points.csv").unwrap();
        assert!(content.loaded().is_none());

        // Setting what the world has changes nothing, and a data file no
        // build has read is not read for it.
        let mut again = BTreeSet::new();
        let files = vec![
            file("main.fol", b"= Forces\n"),
            file("data/points.csv", b"x,y\n"),
        ];
        set_all(&mut world, files, &mut again, &root).unwrap();
        assert!(again.is_empty());
        assert!(
            world
                .file_content("data/points.csv")
                .unwrap()
                .loaded()
                .is_none()
        );

        // Once read, a data file is compared with the disk.
        assert_eq!(&*world.file("data/points.csv").unwrap(), b"x,y\n");
        let files = vec![file("data/points.csv", b"x,y\n")];
        set_all(&mut world, files, &mut again, &root).unwrap();
        assert!(again.is_empty());
        let files = vec![file("data/points.csv", b"x,y\n1,2\n")];
        set_all(&mut world, files, &mut again, &root).unwrap();
        assert_eq!(again.iter().collect::<Vec<_>>(), ["data/points.csv"]);
        assert_eq!(&*world.file("data/points.csv").unwrap(), b"x,y\n1,2\n");
    }

    #[test]
    fn relative_paths() {
        assert_eq!(relative(Path::new("a/./b")).as_deref(), Some("a/b"));
        assert_eq!(relative(Path::new("../a")), None);
        assert_eq!(relative(Path::new("")).as_deref(), Some(""));
        assert!(is_under("a/b", "a"));
        assert!(is_under("a", "a"));
        assert!(!is_under("ab", "a"));
    }
}
