//! Reading a project from disk, through the library's loader
//! ([`folio::loader`]).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use folio::loader::{self, Loader};
use folio::{Diagnostic, ProjectPath, World};

pub(crate) use folio::loader::{LOCKFILE, MANIFEST};

/// The project directory: `root` if given, which must hold `folio.toml`,
/// or else the current directory or the nearest directory above it that
/// holds one.
pub(crate) fn find_root(root: Option<&Path>) -> Result<PathBuf, String> {
    loader::find_root(root).map_err(|e| e.to_string())
}

/// Reads the lockfile, if the project has one.
pub(crate) fn read_lockfile(root: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(root.join(LOCKFILE)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Reads the files of the project in `root` into a world, leaving out the
/// files that the builds of its manifest write. Warns of files that cannot
/// be read.
pub(crate) fn load(
    root: &Path,
    world: &mut World,
    warnings: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    let mut loader = Loader::new(root).map_err(|e| e.to_string())?;
    loader.set_outputs(world);
    loader
        .load(world, warnings)
        .map(drop)
        .map_err(|e| e.to_string())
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
