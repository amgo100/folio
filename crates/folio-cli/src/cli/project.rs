//! Opening a project from disk, through the library's loader
//! ([`folio::loader`]), in one way for every command.

use std::path::{Path, PathBuf};

use folio::diag::TextFiles;
use folio::loader::{self, LoadError, Loader, ProjectErrors};
use folio::{Diagnostic, FontCache, Manifest, ProjectPath, World, WorldBuilder};
use semver::Version;

use super::build::{declares, error};
use super::toolchain;

pub(crate) use folio::loader::{LOCKFILE, MANIFEST};

/// The project directory: `root` if given, which must hold `folio.toml`,
/// or else the current directory or the nearest directory above it that
/// holds one.
pub(crate) fn find_root(root: Option<&Path>) -> Result<PathBuf, String> {
    loader::find_root(root).map_err(|e| e.to_string())
}

/// A project a command opened: the world of its manifest and lockfile,
/// which holds its files once [`Self::load`] has read them.
pub(crate) struct Opened {
    /// The project directory, as [`find_root`] gives it.
    pub(crate) root: PathBuf,
    pub(crate) world: World,
    pub(crate) loader: Loader,
}

/// Finds the project of `--root` ([`find_root`]) and makes a world of its
/// `folio.toml` and `folio.lock` with `builder`, for the content file that
/// `--entry` names ([`entry`]) or else the manifest's. The project's other
/// files are not read yet, so that a command can check what the manifest
/// says first. An error is what the command reports before it fails.
pub(crate) fn open(
    root: Option<&Path>,
    entry: Option<&str>,
    builder: WorldBuilder,
) -> Result<Opened, ProjectErrors> {
    let root = find_root(root).map_err(refused)?;
    let entry = self::entry(&root, entry).map_err(refused)?;
    let mut loader = Loader::new(&root).map_err(load_error)?;
    let world = loader.world(builder.entry(entry)).map_err(load_error)?;
    Ok(Opened {
        root,
        world,
        loader,
    })
}

impl Opened {
    /// Reads the project's files into the world, leaving out those that
    /// its builds write. Warns of files that cannot be read.
    pub(crate) fn load(&mut self, warnings: &mut Vec<Diagnostic>) -> Result<(), ProjectErrors> {
        self.loader
            .load(&mut self.world, warnings)
            .map(drop)
            .map_err(load_error)
    }

    /// Gives the world the project's fonts, those `folio.lock` locks from
    /// `cache`, and the system's.
    pub(crate) fn load_fonts(&mut self, cache: Option<&FontCache>) -> Result<(), ProjectErrors> {
        self.world
            .load_fonts(&self.root, cache)
            .map_err(|e| refused(format!("cannot read the project's fonts: {e}")))?;
        self.world.set_system_fonts(folio::system_fonts());
        Ok(())
    }
}

/// An error of the command itself, which points at no file.
fn refused(message: String) -> ProjectErrors {
    ProjectErrors {
        files: TextFiles::new(),
        diagnostics: vec![error(message)],
    }
}

fn load_error(error: LoadError) -> ProjectErrors {
    match error {
        LoadError::Project(errors) => errors,
        other => refused(other.to_string()),
    }
}

/// A project found for a command that serves it (`folio watch`, `folio
/// present`), which opens the project itself and reads it again after each
/// edit.
pub(crate) struct Served {
    pub(crate) root: PathBuf,
    /// The content file `--entry` names.
    pub(crate) entry: Option<ProjectPath>,
    /// The compiler version the manifest pins, or `None` without a valid
    /// pin, which the server reports.
    pub(crate) pin: Option<Version>,
}

/// Finds the project of `--root` for a command that serves it, and checks
/// what its manifest says of the command line. The compiler version it pins
/// is checked as `folio build` checks it when it runs the build itself
/// (`toolchain::check`): another pin without `--compiler current`
/// (`current`) is an error, since `folio` hands the command to the pinned
/// version when it is installed, and `show` is given what is only a warning.
/// A variant or version the manifest does not declare is an error, as for
/// `folio build`. A manifest with errors is the server's to report.
pub(crate) fn serve(
    root: Option<&Path>,
    entry: Option<&str>,
    current: bool,
    variants: &[String],
    versions: &[String],
    show: impl FnOnce(&ProjectErrors),
) -> Result<Served, ProjectErrors> {
    let root = find_root(root).map_err(refused)?;
    let entry = self::entry(&root, entry).map_err(refused)?;
    let mut pinned = None;
    if let Ok(text) = std::fs::read_to_string(root.join(MANIFEST)) {
        if let Some(pin) = Manifest::compiler_pin(&text, World::MANIFEST) {
            if let Some(diagnostic) = toolchain::check_version(&pin, current) {
                let failed = diagnostic.is_error();
                let mut files = TextFiles::new();
                files.insert(World::MANIFEST, MANIFEST, text.as_str());
                let found = ProjectErrors {
                    files,
                    diagnostics: vec![diagnostic],
                };
                if failed {
                    return Err(found);
                }
                show(&found);
            }
            pinned = Some(pin.v);
        }
        if let Ok(manifest) = Manifest::parse_for(&text, World::MANIFEST, entry.as_ref()) {
            declares(&manifest, variants, versions).map_err(|error| ProjectErrors {
                files: TextFiles::new(),
                diagnostics: vec![error],
            })?;
        }
    }
    Ok(Served {
        root,
        entry,
        pin: pinned,
    })
}

/// The content file `--entry` names, as the project names it: a file
/// relative to the current directory, where that is one of the project's,
/// else a path in the project. Whether the project has the file is for the
/// builds to say.
pub(crate) fn entry(root: &Path, given: Option<&str>) -> Result<Option<ProjectPath>, String> {
    given
        .map(|given| {
            // Typed in a lesson's directory, `slides.fol` is that lesson's,
            // though the project has one at its top too.
            let here = Path::new(given).canonicalize().ok().and_then(|path| {
                let root = root.canonicalize().ok()?;
                path.strip_prefix(root).ok().map(slashes)
            });
            let path = here.unwrap_or_else(|| project_path(root, given));
            ProjectPath::content_file(&path).map_err(|e| format!("--entry: {e}"))
        })
        .transpose()
}

/// A path given on the command line as the project names it: relative to
/// the project directory, with `/` between directories.
pub(crate) fn project_path(root: &Path, given: &str) -> String {
    // Compared as written and resolved, so a relative `--root` works too.
    // A path that names a file of the project as given is that file.
    if Path::new(given).is_relative() && root.join(given).is_file() {
        return slashes(Path::new(given));
    }
    let root = &root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let path = &Path::new(given)
        .canonicalize()
        .unwrap_or_else(|_| Path::new(given).to_path_buf());
    let relative = if path.is_absolute() {
        path.strip_prefix(root).unwrap_or(path)
    } else {
        // Relative to the current directory, which may be inside the
        // project.
        match std::env::current_dir().ok().and_then(|cwd| {
            cwd.join(path)
                .strip_prefix(root)
                .ok()
                .map(Path::to_path_buf)
        }) {
            Some(inside) => return slashes(&inside),
            None => path,
        }
    };
    slashes(relative)
}

fn slashes(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}
