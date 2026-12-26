//! A project in portable form (SPEC §12.1, #1388): a copy of a project
//! that a host keeps in its own storage, as a folder or a zip file, for an
//! agent to work on with the command line, and the import that checks the
//! agent's result before the host takes it back.
//!
//! [`export`] copies everything the project's builds read: `folio.toml`,
//! `folio.lock`, the sources, data files and images, the project's fonts,
//! and the files of the packages it uses. A package the host serves
//! ([`crate::served`]) and a package declared by a path outside the
//! project have their files in the world under the package's root
//! (`@school/house/…`); the copy keeps them there and declares the package
//! by that path instead (`"@school/house" = { path = "@school/house" }`),
//! so `folio build` in the folder reads the same files at the same paths,
//! checks them against the same `folio.lock`, and writes the same outputs.
//! A hidden file, [`MARKER`], records what the copy rewrote, and which
//! compiler made it; the loader leaves hidden files out, so no build reads
//! it.
//!
//! [`import`] reads the copy back with the record the export gave the
//! host ([`Exported`]), which the host keeps, puts back the declarations the export
//! rewrote where the agent left them as written, hands the files of the
//! packages the host serves back apart from the project's own, and checks
//! the result as the host will hold it: every build in every version
//! compiled, the leak check run on each (SPEC §6.4), and the diagnostics
//! reported as JSON ([`Import::to_json`]). Whether to take it, and how to
//! settle it with the host's own copy if that changed meanwhile, is the
//! host's choice.
//!
//! A portable copy is untrusted input to an import: a zip is read within
//! [`MAX_FILES`] entries and [`MAX_BYTES`] bytes, and only paths a project
//! could hold are taken.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use ecow::EcoVec;
use folio_core::package::{leaves_project, served_root};
use folio_core::project::{ComponentName, ComponentSource, Manifest};
use folio_fonts::FontOrigin;
use folio_syntax::DiagSpanKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::loader::{self, LOCKFILE, LoadError, MANIFEST};
use crate::store::{self, MemoryStore};
use crate::{Diagnostic, Name, ProjectPath, Target, World, WorldBuilder};

/// The hidden file of a portable copy that records what the export
/// rewrote: JSON, at the top of the copy.
pub const MARKER: &str = ".folio-export.json";

/// The most files a portable zip may hold.
pub const MAX_FILES: usize = 65_536;

/// The most bytes a portable copy's files may hold together, unpacked.
pub const MAX_BYTES: u64 = 1 << 30;

/// The commit the compiler was built from, when the build named it in the
/// environment variable `FOLIO_COMMIT`, as a host's build of `folio-node`
/// does: an agent builds the command line from the same commit while no
/// releases are published (SPEC §2.4).
///
/// An empty variable names none: a PowerShell from 7.5 on sets one where it
/// is given `""`, which older ones take away.
pub const COMMIT: Option<&str> = match option_env!("FOLIO_COMMIT") {
    Some(commit) if !commit.is_empty() => Some(commit),
    _ => None,
};

/// A project in portable form: its files by project path, the
/// [`MARKER`] among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Portable {
    files: BTreeMap<String, Vec<u8>>,
}

/// What a portable copy's [`MARKER`] records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Exported {
    /// The version of the compiler that exported it ([`crate::VERSION`]).
    pub compiler: String,
    /// The commit that compiler was built from, when known ([`COMMIT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The version the project's `folio.toml` pins, which the command line
    /// builds with.
    pub pinned: String,
    /// The packages whose declarations the export rewrote.
    #[serde(default)]
    pub packages: Vec<MovedPackage>,
    /// The entry the export wrote, where the host builds another document
    /// than its `folio.toml` names ([`World::set_entry`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<MovedEntry>,
    /// The project's files the copy lacks, by path, where it holds one
    /// document of a project that holds several; empty for a copy of the
    /// whole project. The import refuses a copy with a file at one of
    /// these paths, which would replace another document's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// The `project.entry` an export rewrote to the document it copied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MovedEntry {
    /// The document the copy holds, which its `folio.toml` names.
    pub entry: String,
    /// The value the project's `folio.toml` has, quotes included, which the
    /// import puts back.
    pub written: String,
}

/// A package whose declaration the export rewrote to a path in the copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MovedPackage {
    /// The package's name, as `[components]` declares it.
    pub name: String,
    /// Its root in the copy, which the copy's declaration names as its
    /// path (`@school/house`).
    pub root: String,
    /// How the project declares it.
    pub source: PackageSource,
    /// What the declaration names: the version requirement of a served
    /// package (`1.2`), the path of one outside the project
    /// (`../house`).
    pub declared: String,
    /// The SHA-256 of its files at export, in hex ([`files_hash`]).
    pub hash: String,
    /// The declaration's value as `folio.toml` writes it, quotes and
    /// escapes included (`"1.2"`, `'./../house/'`), which the import puts
    /// back as it is.
    #[serde(default)]
    pub written: String,
    /// Whether the copy declares it by its root. A declaration the export
    /// could not rewrite stays as the project has it; the files are still
    /// the package's, which the import hands back.
    #[serde(default = "yes")]
    pub rewritten: bool,
}

fn yes() -> bool {
    true
}

/// How the host's project declares a package the export moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum PackageSource {
    /// By version, its files served by the host ([`crate::served`]).
    Served,
    /// By a path outside the project.
    Path,
}

/// Why a project could not be exported or a copy read.
#[derive(Debug)]
#[non_exhaustive]
pub enum PortableError {
    /// A file could not be read or written.
    Io(io::Error),
    /// The copy is not a zip file, or a broken one.
    Zip(String),
    /// The copy holds more than [`MAX_FILES`] files or [`MAX_BYTES`] bytes.
    TooLarge,
    /// The copy holds a path no project can hold, or a link.
    Path(String),
    /// The copy has no `folio.toml`.
    NoManifest,
    /// The [`MARKER`] cannot be read.
    Marker(String),
}

impl Display for PortableError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Zip(e) => write!(f, "the copy is not a zip file that can be read: {e}"),
            Self::TooLarge => write!(
                f,
                "the copy holds more than {MAX_FILES} files or {MAX_BYTES} bytes"
            ),
            Self::Path(path) => write!(f, "`{path}` is not a path a project can hold"),
            Self::NoManifest => write!(f, "the copy has no `{MANIFEST}`"),
            Self::Marker(e) => write!(f, "`{MARKER}` cannot be read: {e}"),
        }
    }
}

impl std::error::Error for PortableError {}

impl From<io::Error> for PortableError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Whether a path may stand in a portable copy: `folio.toml`,
/// `folio.lock`, the [`MARKER`] or a path the world could hold.
fn allowed(path: &str) -> bool {
    path == MANIFEST
        || path == LOCKFILE
        || path == MARKER
        || (ProjectPath::new(path).is_some_and(|p| p.as_str() == path)
            && path.split('/').all(portable_name))
}

/// Whether a file or directory name means the same on every system a copy
/// may be written on. Windows reads a `:` as a drive or a stream, a
/// device's name (`con`, `nul.txt`) as the device, and drops a final dot
/// or space.
fn portable_name(name: &str) -> bool {
    const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];
    let stem = name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    let numbered = ["com", "lpt"].iter().any(|d| {
        stem.strip_prefix(d)
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    });
    !name.contains(':')
        && !name.ends_with(['.', ' '])
        && !DEVICES.contains(&stem.as_str())
        && !numbered
}

impl Portable {
    /// A copy of the given files, by project path. Fails at a path a
    /// project cannot hold, and at a path given twice.
    pub fn from_files(
        files: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<Self, PortableError> {
        let mut out = BTreeMap::new();
        let mut total = 0u64;
        for (path, bytes) in files {
            if !allowed(&path) {
                return Err(PortableError::Path(path));
            }
            total += bytes.len() as u64;
            if out.len() >= MAX_FILES || total > MAX_BYTES {
                return Err(PortableError::TooLarge);
            }
            // Two files at one path, as a zip can hold, would let what one
            // tool shows differ from what the import builds.
            if out.contains_key(&path) {
                return Err(PortableError::Path(path));
            }
            out.insert(path, bytes);
        }
        if !out.contains_key(MANIFEST) {
            return Err(PortableError::NoManifest);
        }
        Ok(Self { files: out })
    }

    /// The files, in path order.
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }

    /// What the [`MARKER`] records, or `None` for a copy without one, such
    /// as a project folder that was never exported.
    pub fn exported(&self) -> Result<Option<Exported>, PortableError> {
        self.files
            .get(MARKER)
            .map(|bytes| {
                serde_json::from_slice(bytes).map_err(|e| PortableError::Marker(e.to_string()))
            })
            .transpose()
    }

    /// The copy as a zip file: the files in path order, deflated, each with
    /// the zip format's earliest time, so the same copy gives the same
    /// bytes.
    pub fn to_zip(&self) -> Vec<u8> {
        use zip::write::SimpleFileOptions;
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644);
        for (path, bytes) in &self.files {
            zip.start_file(path.as_str(), options)
                .and_then(|()| zip.write_all(bytes).map_err(Into::into))
                .expect("writing to memory does not fail");
        }
        zip.finish()
            .expect("writing to memory does not fail")
            .into_inner()
    }

    /// Reads a copy from a zip file. Directories are left out; every other
    /// entry must have a path a project can hold.
    pub fn from_zip(bytes: &[u8]) -> Result<Self, PortableError> {
        let zip_error = |e: zip::result::ZipError| PortableError::Zip(e.to_string());
        let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes)).map_err(zip_error)?;
        let mut files = Vec::new();
        let mut total = 0u64;
        for i in 0..archive.len() {
            let entry = archive.by_index(i).map_err(zip_error)?;
            if entry.is_dir() {
                continue;
            }
            if entry.is_symlink() {
                return Err(PortableError::Path(
                    String::from_utf8_lossy(entry.name_raw()).into_owned(),
                ));
            }
            let name = entry.name().map_err(zip_error)?.into_owned();
            // Hidden files and directories, such as `.git`, are left out,
            // as a folder's are.
            if loader::is_hidden(&name) && name != MARKER {
                continue;
            }
            if files.len() >= MAX_FILES {
                return Err(PortableError::TooLarge);
            }
            if !allowed(&name) {
                return Err(PortableError::Path(name));
            }
            // The size the entry declares is not trusted: what is read is
            // counted.
            let mut data = Vec::new();
            entry.take(MAX_BYTES - total + 1).read_to_end(&mut data)?;
            total += data.len() as u64;
            if total > MAX_BYTES {
                return Err(PortableError::TooLarge);
            }
            files.push((name, data));
        }
        Self::from_files(files)
    }

    /// Writes the copy into a new or empty directory, creating it and the
    /// directories its paths need. A directory that holds anything is
    /// refused: links an agent left in a folder it worked in could lead a
    /// write out of it.
    pub fn write_dir(&self, dir: &Path) -> io::Result<()> {
        match fs::read_dir(dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("`{}` is not empty", dir.display()),
                    ));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir_all(dir)?,
            Err(e) => return Err(e),
        }
        for (path, bytes) in &self.files {
            let disk = dir.join(path);
            if let Some(parent) = disk.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(disk, bytes)?;
        }
        Ok(())
    }

    /// Reads a copy from a project directory: every file, other than those
    /// in hidden files and directories (`.git`), the [`MARKER`] excepted.
    /// A link, a pipe or a device is refused, so nothing outside the
    /// directory is read and no read blocks.
    pub fn read_dir(dir: &Path) -> Result<Self, PortableError> {
        let mut files = Vec::new();
        let mut total = 0u64;
        let mut todo = vec![(dir.to_path_buf(), String::new(), None)];
        while let Some((disk, prefix, seen)) = todo.pop() {
            // A directory replaced since it was listed, by a link perhaps,
            // is refused, as a file is.
            if let Some(seen) = seen
                && !same_dir(&seen, &fs::symlink_metadata(&disk)?)
            {
                return Err(PortableError::Path(prefix.trim_end_matches('/').to_owned()));
            }
            let mut entries: Vec<_> = fs::read_dir(&disk)?.collect::<Result<_, _>>()?;
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    return Err(PortableError::Path(name.to_string_lossy().into_owned()));
                };
                let path = format!("{prefix}{name}");
                if name.starts_with('.') && path != MARKER {
                    continue;
                }
                let kind = entry.file_type()?;
                if kind.is_symlink() {
                    return Err(PortableError::Path(path));
                }
                if kind.is_dir() {
                    todo.push((entry.path(), format!("{path}/"), Some(entry.metadata()?)));
                    continue;
                }
                if !allowed(&path) {
                    return Err(PortableError::Path(path));
                }
                if !kind.is_file() {
                    // A pipe or a device, which reading could block on.
                    return Err(PortableError::Path(path));
                }
                // The size the file system gives may change while it is
                // read: what is read is counted.
                let before = entry.metadata()?;
                let file = fs::File::open(entry.path())?;
                if !same_file(&before, &file.metadata()?) {
                    // Replaced, by a link perhaps, since it was looked at.
                    return Err(PortableError::Path(path));
                }
                let mut bytes = Vec::new();
                file.take(MAX_BYTES - total + 1).read_to_end(&mut bytes)?;
                total += bytes.len() as u64;
                if files.len() >= MAX_FILES || total > MAX_BYTES {
                    return Err(PortableError::TooLarge);
                }
                files.push((path, bytes));
            }
        }
        Self::from_files(files)
    }
}

/// Whether a file opened is the one a directory entry named when it was
/// looked at, which a link put in its place since is not: the same device
/// and inode on Unix. Elsewhere, where a link needs privileges to make,
/// whether it is still a file.
fn same_file(before: &fs::Metadata, opened: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        before.dev() == opened.dev() && before.ino() == opened.ino() && opened.is_file()
    }
    #[cfg(not(unix))]
    {
        let _ = before;
        opened.is_file()
    }
}

/// Whether a directory is still the one a directory entry named when it
/// was listed: the same device and inode on Unix, and not a link.
fn same_dir(before: &fs::Metadata, now: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        before.dev() == now.dev() && before.ino() == now.ino() && now.is_dir()
    }
    #[cfg(not(unix))]
    {
        let _ = before;
        now.is_dir()
    }
}

/// The SHA-256 of a package's files, in hex: each file's path, length and
/// bytes in path order, so that a package's files hash the same wherever
/// they are held.
pub fn files_hash<'a>(files: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> String {
    let mut files: Vec<_> = files.into_iter().collect();
    files.sort();
    let mut hash = Sha256::new();
    for (path, bytes) in files {
        hash.update((path.len() as u64).to_le_bytes());
        hash.update(path.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The byte range a manifest span covers.
fn range<T>(span: &folio_core::project::Spanned<T>) -> Option<std::ops::Range<usize>> {
    match span.span.get() {
        DiagSpanKind::Range { range, .. } => Some(range),
        _ => None,
    }
}

/// A TOML basic string.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A TOML string's text as written, without its quotes.
fn unquoted(text: &str) -> String {
    let text = text.trim();
    for q in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(q).and_then(|t| t.strip_suffix(q)) {
            return inner.to_owned();
        }
    }
    text.to_owned()
}

/// Where the key of the value at `value` starts: the text before it ends
/// with `key =`, the key bare or quoted. `None` when it does not.
fn key_start(text: &str, value: usize, key: &str) -> Option<usize> {
    let before = text[..value].trim_end().strip_suffix('=')?.trim_end();
    for form in [key.to_owned(), format!("\"{key}\""), format!("'{key}'")] {
        if let Some(rest) = before.strip_suffix(form.as_str()) {
            let start = rest.len();
            // The key starts a line, follows `{`, `,` or the `.` of a
            // dotted key (`"@school/house".version`), not another key's
            // letters (`xversion`).
            let prev = rest.chars().next_back();
            if prev.is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_'))) {
                return Some(start);
            }
        }
    }
    None
}

/// Applies replacements of byte ranges to a text, the ranges disjoint.
fn replace(text: &str, mut edits: Vec<(std::ops::Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut out = text.to_owned();
    for (range, with) in edits {
        out.replace_range(range, &with);
    }
    out
}

/// The text of `folio.toml` with a package's declaration by `version` (the
/// span of its requirement) turned into one by `path`, or a path replaced:
/// the edit, or `None` where the text is not as the manifest read it.
fn redeclare(
    text: &str,
    source: &ComponentSource,
    to: &Declaration,
) -> Option<(std::ops::Range<usize>, String)> {
    let (value, key) = match source {
        ComponentSource::Path(path) => (range(path)?, "path"),
        ComponentSource::Version(version) => (range(version)?, "version"),
    };
    text.get(value.clone())?;
    let start = key_start(text, value.start, key)?;
    let with = match to {
        Declaration::Path(literal) => format!("path = {literal}"),
        Declaration::Version(literal) => format!("version = {literal}"),
    };
    Some((start..value.end, with))
}

/// A declaration to write, by the TOML literal of its value.
enum Declaration {
    Path(String),
    Version(String),
}

/// What [`export`] made: the copy, and the files it left out.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Export {
    /// The copy.
    pub portable: Portable,
    /// What the [`MARKER`] records.
    pub exported: Exported,
    /// What the copy lacks, one line each: files the world could not read,
    /// packages declared by version that the host does not serve.
    pub notes: Vec<String>,
}

/// Copies a project into portable form: `folio.toml` and `folio.lock` as
/// the world holds them, every source, data file and image of the world,
/// its project fonts, and the files of the packages it uses, the
/// declarations of served packages and packages outside the project
/// rewritten to their roots in the copy. The outputs of its builds are left
/// out.
///
/// Where a document was chosen for the world to build
/// ([`World::set_entry`]), the copy is of that document alone: its
/// `folio.toml` names it as the entry, and of the project's sources, data
/// files and images it holds those that the document's builds read. Every
/// build is checked to find them; when one has errors, what it would read
/// is not known, and the copy holds every file. [`Exported::left_out`]
/// names the files the copy lacks.
pub fn export(world: &World) -> Export {
    let mut notes = Vec::new();
    let manifest = world.manifest();
    let text = world.manifest_text();
    let outputs = loader::output_builds(world);
    let mut files = BTreeMap::new();
    let read = world.entry().and_then(|entry| {
        let read = document_files(world);
        if read.is_none() {
            notes.push(format!(
                "a build of `{}` has errors, so the files it reads are not known: the copy \
                 holds every file of the project",
                entry.as_str()
            ));
        }
        read
    });
    let mut left_out = Vec::new();
    for path in world.paths_under("") {
        // A first-party component's files come with the compiler that
        // imports the copy (D-1588-1).
        if outputs.contains_key(&path) || world.is_bundled(&path) {
            continue;
        }
        if read.as_ref().is_some_and(|read| !read.holds(&path)) {
            left_out.push(path);
            continue;
        }
        if let Some(source) = world.source(&path) {
            // The byte order mark the loader left out of the text.
            let mut bytes = Vec::new();
            if crate::diag::Files::text_start(world, source.id()) > 0 {
                bytes.extend_from_slice("\u{FEFF}".as_bytes());
            }
            bytes.extend_from_slice(source.text().as_bytes());
            files.insert(path, bytes);
        } else if let Some(bytes) = world.file(&path) {
            files.insert(path, bytes.to_vec());
        } else {
            notes.push(format!("`{path}` cannot be read and is left out"));
        }
    }
    if let Some(entry) = world.entry()
        && !left_out.is_empty()
    {
        notes.push(format!(
            "the copy holds the document `{}` alone: {} file(s) it does not read are left out",
            entry.as_str(),
            left_out.len()
        ));
    }
    for font in world.font_files().iter() {
        if let FontOrigin::Project(path) = font.origin() {
            files.insert(path.to_string(), font.data().to_vec());
        }
    }

    // Fonts locked from the system are kept in the font cache, never in a
    // project, whose files may be shared where a font's licence does not
    // allow it (SPEC §12.1): the agent's machine needs them in its own.
    for font in &world.lockfile().fonts {
        notes.push(format!(
            "the copy holds no file of the locked font `{}` ({}); the agent's font cache needs \
             it",
            font.family.v, font.postscript_name.v
        ));
    }
    let mut edits = Vec::new();
    let mut entry = None;
    if let Some(chosen) = world.entry()
        && let Ok(own) = Manifest::parse(text, World::MANIFEST)
        && own.project.entry.v != *chosen
        && let Some(at) = range(&own.project.entry)
        && let Some(written) = text.get(at.clone())
    {
        entry = Some(MovedEntry {
            entry: chosen.as_str().to_owned(),
            written: written.to_owned(),
        });
        edits.push((at, quoted(chosen.as_str())));
    }
    left_out.sort();
    let mut packages = Vec::new();
    for decl in &manifest.components.declared {
        let name = decl.name.v.as_str();
        let (source, declared) = match &decl.source {
            ComponentSource::Version(version) => {
                let written = range(version)
                    .and_then(|r| text.get(r))
                    .map(unquoted)
                    .unwrap_or_else(|| version.v.to_string());
                (PackageSource::Served, written)
            }
            ComponentSource::Path(path) if leaves_project(&path.v) => {
                (PackageSource::Path, path.v.as_str().to_owned())
            }
            ComponentSource::Path(_) => continue,
        };
        let Some(root) = served_root(&decl.name.v) else {
            continue;
        };
        let value = match &decl.source {
            ComponentSource::Version(version) => range(version),
            ComponentSource::Path(path) => range(path),
        };
        let written = value
            .and_then(|r| text.get(r))
            .unwrap_or_default()
            .to_owned();
        let root = root.as_str().to_owned();
        let prefix = format!("{root}/");
        let held: Vec<(&str, &[u8])> = files
            .range(prefix.clone()..)
            .take_while(|(path, _)| path.starts_with(&prefix))
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
            .collect();
        if held.is_empty() {
            notes.push(match source {
                PackageSource::Served => format!(
                    "the host serves no files for `{name}`, so the copy cannot build with it"
                ),
                PackageSource::Path => format!(
                    "the world holds no files of `{name}`, so the copy cannot build with it"
                ),
            });
            continue;
        }
        let hash = files_hash(
            held.iter()
                .map(|(path, bytes)| (&path[prefix.len()..], *bytes)),
        );
        let rewritten = match redeclare(text, &decl.source, &Declaration::Path(quoted(&root))) {
            Some(edit) => {
                edits.push(edit);
                true
            }
            None => {
                notes.push(format!(
                    "the declaration of `{name}` could not be rewritten; the copy declares it \
                     as the project does"
                ));
                false
            }
        };
        packages.push(MovedPackage {
            name: name.to_owned(),
            root,
            source,
            declared,
            hash,
            written,
            rewritten,
        });
    }
    files.insert(MANIFEST.to_owned(), replace(text, edits).into_bytes());
    if let Some(lockfile) = world.lockfile_text() {
        files.insert(LOCKFILE.to_owned(), lockfile.as_bytes().to_vec());
    }
    let exported = Exported {
        compiler: crate::VERSION.to_owned(),
        commit: COMMIT.map(str::to_owned),
        pinned: manifest.project.compiler.v.to_string(),
        packages,
        entry,
        left_out,
    };
    files.insert(
        MARKER.to_owned(),
        serde_json::to_vec_pretty(&exported).expect("the marker serialises"),
    );
    Export {
        portable: Portable { files },
        exported,
        notes,
    }
}

/// The files a copy of one document holds.
struct DocumentFiles {
    /// Those its builds read.
    read: BTreeSet<String>,
    /// The directories of the packages the project declares, each held
    /// whole, since `folio.lock` has the hash of its files.
    packages: Vec<String>,
}

impl DocumentFiles {
    fn holds(&self, path: &str) -> bool {
        self.read.contains(path)
            || self.packages.iter().any(|root| {
                path.strip_prefix(root.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
    }
}

/// The files the builds of the world's document read, or `None` when a
/// build has errors, which can hide files it would read.
fn document_files(world: &World) -> Option<DocumentFiles> {
    let manifest = world.manifest();
    let mut read = BTreeSet::new();
    // The cascade reads it without listing it among a build's files.
    if let Some(sheet) = &manifest.formatting.overrides_sheet {
        read.insert(sheet.v.as_str().to_owned());
    }
    for checked in crate::check_versioned_builds(world, world.versioned_builds()) {
        let checked = checked.result.ok().filter(|c| !c.has_errors())?;
        read.extend(checked.files.iter().map(|f| f.path.as_str().to_owned()));
    }
    let packages = manifest
        .components
        .declared
        .iter()
        .filter_map(|decl| match &decl.source {
            ComponentSource::Path(path) if !leaves_project(&path.v) => {
                Some(path.v.as_str().to_owned())
            }
            _ => served_root(&decl.name.v).map(|root| root.as_str().to_owned()),
        })
        .collect();
    Some(DocumentFiles { read, packages })
}

/// The files of a package the host serves, as an [`Import`] hands them
/// back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ImportedPackage {
    /// The package's name.
    pub name: String,
    /// How the host's project declares it.
    pub source: PackageSource,
    /// Whether its files differ from those exported; true for one the
    /// export did not copy.
    pub changed: bool,
    /// Whether the export copied it. One it did not, whose files the copy
    /// holds all the same, is not served in the import's world.
    pub exported: bool,
    /// Its files by their paths in the package; empty, and left out of the
    /// JSON, for a package by path, whose files stay among the project's
    /// under its root.
    #[serde(skip)]
    pub files: Vec<(String, Vec<u8>)>,
}

/// One build of an [`Import`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ImportedBuild {
    /// The variant, or `None` for a project without variants.
    pub variant: Option<Name>,
    /// The shuffled version, or `None`.
    pub version: Option<Name>,
    /// The target.
    pub target: Target,
    /// What the build wrote, or `None`.
    pub output: Option<crate::Bytes>,
    /// Its diagnostics, the leak check's among them.
    pub diagnostics: EcoVec<Diagnostic>,
}

impl ImportedBuild {
    /// Whether any diagnostic is an error.
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

/// What [`import`] found: the project as the host would hold it, the
/// packages it serves, and every build's result.
#[non_exhaustive]
pub struct Import {
    /// The project's files as the host keeps them: `folio.toml` with the
    /// declarations the export rewrote put back, `folio.lock`, the sources,
    /// data files, fonts and the files of packages by path outside the
    /// project under their roots; without the [`MARKER`], the outputs and
    /// the served packages' files. Of a copy that holds one document,
    /// that document's files alone: those of [`Exported::left_out`] are
    /// still the project's.
    pub files: MemoryStore,
    /// The packages the host serves, with their files.
    pub packages: Vec<ImportedPackage>,
    /// Every build in every version, in the order of
    /// [`World::versioned_builds`]; empty when the project cannot be read.
    pub builds: Vec<ImportedBuild>,
    /// The errors of `folio.toml` or `folio.lock`, or of a file the world
    /// could not take, which stop every build.
    pub project_errors: Vec<Diagnostic>,
    /// What the import noticed, one line each: declarations the agent
    /// changed, which stay as the agent wrote them, packages it changed.
    pub notes: Vec<String>,
    /// The export's record the import was given, or `None`.
    pub exported: Option<Exported>,
    /// The world the builds were made in, which the diagnostics resolve
    /// against.
    pub world: Option<World>,
    /// The texts of `folio.toml` and `folio.lock` that `project_errors`
    /// point into.
    project_files: crate::diag::TextFiles,
}

impl fmt::Debug for Import {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Import")
            .field("files", &self.files.files().keys().collect::<Vec<_>>())
            .field("packages", &self.packages)
            .field("builds", &self.builds)
            .field("project_errors", &self.project_errors)
            .field("notes", &self.notes)
            .finish_non_exhaustive()
    }
}

/// The JSON form of an [`Import`].
#[derive(Serialize)]
struct ImportJson<'a> {
    version: u32,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    exported: Option<&'a Exported>,
    compiler: &'static str,
    notes: &'a [String],
    packages: &'a [ImportedPackage],
    project: Vec<crate::diag::Resolved>,
    builds: Vec<BuildJson<'a>>,
}

#[derive(Serialize)]
struct BuildJson<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    variant: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<&'a str>,
    target: &'a str,
    has_errors: bool,
    output: bool,
    diagnostics: Vec<crate::diag::Resolved>,
}

impl Import {
    /// Whether the host can take the result as it is: the project reads,
    /// and no build has an error, leaks included. Warnings do not count.
    pub fn ok(&self) -> bool {
        self.project_errors.is_empty()
            && self.world.is_some()
            && self.builds.iter().all(|b| !b.has_errors())
    }

    /// The import as one JSON document: `version` (1), `ok`, what the
    /// marker recorded (`exported`), the compiler that checked it, the
    /// `notes`, the served `packages` with whether each `changed`, the
    /// `project`'s errors, and `builds`, each with its variant, version,
    /// target, `has_errors`, whether it wrote an `output`, and its
    /// `diagnostics`, each as `docs/diagnostics-json.md` writes one.
    pub fn to_json(&self) -> String {
        let resolve = |diagnostics: &[Diagnostic], files: &dyn crate::diag::Files| {
            diagnostics
                .iter()
                .map(|d| crate::diag::resolve_in_file(files, d))
                .collect::<Vec<_>>()
        };
        let builds = self
            .builds
            .iter()
            .map(|b| BuildJson {
                variant: b.variant.as_ref().map(Name::as_str),
                version: b.version.as_ref().map(Name::as_str),
                target: b.target.as_str(),
                has_errors: b.has_errors(),
                output: b.output.is_some(),
                diagnostics: match &self.world {
                    Some(world) => resolve(&b.diagnostics, world),
                    None => Vec::new(),
                },
            })
            .collect();
        let json = ImportJson {
            version: 1,
            ok: self.ok(),
            exported: self.exported.as_ref(),
            compiler: crate::VERSION,
            notes: &self.notes,
            packages: &self.packages,
            project: resolve(&self.project_errors, &self.project_files),
            builds,
        };
        serde_json::to_string_pretty(&json).expect("the import serialises")
    }
}

/// An error for a build the import could not check, so that the import
/// is not `ok`.
fn unchecked(message: &str) -> Diagnostic {
    Diagnostic::error(folio_syntax::DiagSpan::detached(), message.to_owned())
}

/// Reads a portable copy back and checks it as the host will hold it.
///
/// `record` is what [`export`] answered in [`Export::exported`], which the
/// host keeps beside the copy: the copy's own [`MARKER`] is the agent's to
/// change, so it is not trusted, and a copy whose marker differs from the
/// record has a note. Without a record, as for a project that was never
/// exported, nothing is put back and no package is handed back. The
/// declarations the export rewrote are put back where the copy still
/// declares the package by the root the export wrote; one the agent
/// changed stays as it is, with a note. The files of packages the host
/// serves leave the project's files and are handed back in
/// [`Import::packages`], with whether they changed; the host serves them
/// again ([`crate::served::serve`]) if it takes them. Then a world is built
/// with `builder` from the project's files with those packages served, and
/// every build in every version is compiled and checked for leaks
/// ([`crate::check_leaks`]), whatever `[leaks] check` says.
///
/// A copy of one document of the project is built for that document, with
/// the project's own `project.entry` put back in its `folio.toml` where the
/// agent left the export's ([`Exported::entry`]). A file in it at the path
/// of one the export left out ([`Exported::left_out`]) is an error, since
/// taking it would replace a file of another document that nobody was
/// shown.
pub fn import(
    portable: &Portable,
    record: Option<&Exported>,
    mut builder: WorldBuilder,
) -> Result<Import, PortableError> {
    let mut notes = Vec::new();
    // The copy's marker is the agent's to change: what the export did is
    // read from the host's own record.
    let in_copy = portable.exported().ok().flatten();
    if record.is_some() && in_copy.as_ref() != record {
        notes.push(format!(
            "the copy's `{MARKER}` differs from the export's record; the record is used"
        ));
    }
    let exported = record.cloned();
    let mut files: BTreeMap<String, Vec<u8>> = portable
        .files
        .iter()
        .filter(|(path, _)| path.as_str() != MARKER)
        .map(|(p, b)| (p.clone(), b.clone()))
        .collect();
    let manifest_text = String::from_utf8(files[MANIFEST].clone()).ok();
    let mut packages = Vec::new();

    // The packages the record names, each by its own root and no other
    // path. A served package's files leave the project's whatever becomes
    // of its declaration, even in a copy whose `folio.toml` does not read,
    // so that the host never takes a copy of it among the project's files,
    // which would stand in for what it serves.
    let mut moved_packages = Vec::new();
    for moved in exported.iter().flat_map(|e| &e.packages) {
        let root = ComponentName::new(&moved.name).and_then(|name| served_root(&name));
        if root.is_none_or(|root| root.as_str() != moved.root) {
            notes.push(format!(
                "the record names `{}` for `{}`, which is not its root; it is left as the \
                 copy has it",
                moved.root, moved.name
            ));
            continue;
        }
        let prefix = format!("{}/", moved.root);
        let held: Vec<String> = files
            .range(prefix.clone()..)
            .take_while(|(path, _)| path.starts_with(&prefix))
            .map(|(path, _)| path.clone())
            .collect();
        let hash = files_hash(
            held.iter()
                .map(|p| (&p[prefix.len()..], files[p].as_slice())),
        );
        let changed = hash != moved.hash;
        if changed {
            notes.push(format!("the copy changes the files of `{}`", moved.name));
        }
        let mut package = ImportedPackage {
            name: moved.name.clone(),
            source: moved.source,
            changed,
            files: Vec::new(),
            exported: true,
        };
        if moved.source == PackageSource::Served {
            for path in held {
                let bytes = files.remove(&path).expect("held above");
                package.files.push((path[prefix.len()..].to_owned(), bytes));
            }
        }
        packages.push(package);
        moved_packages.push(moved);
    }

    // Put back the declarations the export rewrote.
    if let Some(text) = &manifest_text
        && let Ok(manifest) = Manifest::parse(text, World::MANIFEST)
    {
        let mut edits = Vec::new();
        for moved in moved_packages.into_iter().filter(|m| m.rewritten) {
            let decl = manifest
                .components
                .declared
                .iter()
                .find(|d| d.name.v.as_str() == moved.name);
            let as_written = decl.filter(
                |d| matches!(&d.source, ComponentSource::Path(p) if p.v.as_str() == moved.root),
            );
            let literal = if moved.written.is_empty() {
                quoted(&moved.declared)
            } else {
                moved.written.clone()
            };
            let to = match moved.source {
                PackageSource::Served => Declaration::Version(literal),
                PackageSource::Path => Declaration::Path(literal),
            };
            match as_written.map(|d| redeclare(text, &d.source, &to)) {
                Some(Some(edit)) => edits.push(edit),
                Some(None) => notes.push(format!(
                    "the declaration of `{}` could not be put back",
                    moved.name
                )),
                None => notes.push(format!(
                    "the copy declares `{}` otherwise than the export wrote it; its declaration \
                     stays as the copy has it",
                    moved.name
                )),
            }
        }
        if let Some(moved) = exported.as_ref().and_then(|e| e.entry.as_ref()) {
            let entry = &manifest.project.entry;
            match range(entry).filter(|_| entry.v.as_str() == moved.entry) {
                Some(at) => {
                    edits.push((at, moved.written.clone()));
                    builder = builder.entry(Some(entry.v.clone()));
                }
                None => notes.push(format!(
                    "the copy's entry is no longer `{}`; it stays as the copy has it",
                    moved.entry
                )),
            }
        }
        files.insert(MANIFEST.to_owned(), replace(text, edits).into_bytes());
    }

    // Files under the root of any other package the copy declares by
    // version, one the export did not move or one the agent added, are
    // a served package's too: they leave the project's, and are handed
    // back, but not served, since the host serves what it chooses.
    if let Some(text) = files
        .get(MANIFEST)
        .and_then(|b| String::from_utf8(b.clone()).ok())
        && let Ok(manifest) = Manifest::parse(&text, World::MANIFEST)
    {
        for decl in &manifest.components.declared {
            let name = decl.name.v.as_str();
            if !matches!(decl.source, ComponentSource::Version(_))
                || packages.iter().any(|p| p.name == name)
            {
                continue;
            }
            let Some(root) = served_root(&decl.name.v) else {
                continue;
            };
            let prefix = format!("{}/", root.as_str());
            let held: Vec<String> = files
                .range(prefix.clone()..)
                .take_while(|(path, _)| path.starts_with(&prefix))
                .map(|(path, _)| path.clone())
                .collect();
            if held.is_empty() {
                continue;
            }
            notes.push(format!(
                "the copy holds files of `{name}`, which the host serves and the export did not \
                 copy; they are handed back and not served"
            ));
            let files = held
                .into_iter()
                .map(|path| {
                    let bytes = files.remove(&path).expect("held above");
                    (path[prefix.len()..].to_owned(), bytes)
                })
                .collect();
            packages.push(ImportedPackage {
                name: name.to_owned(),
                source: PackageSource::Served,
                changed: true,
                files,
                exported: false,
            });
        }
    }

    // A declaration by a path outside the project that the record did not
    // put back reads, on the host, a directory nobody checked here.
    if let Some(text) = files
        .get(MANIFEST)
        .and_then(|b| std::str::from_utf8(b).ok())
        && let Ok(manifest) = Manifest::parse(text, World::MANIFEST)
    {
        for decl in &manifest.components.declared {
            let name = decl.name.v.as_str();
            if let ComponentSource::Path(path) = &decl.source
                && leaves_project(&path.v)
                && !exported.iter().flat_map(|e| &e.packages).any(|m| {
                    m.name == name
                        && m.source == PackageSource::Path
                        && m.declared == path.v.as_str()
                })
            {
                notes.push(format!(
                    "the copy declares `{name}` by a path outside the project, `{}`, which the \
                     import could not read: check that directory before building it",
                    path.v.as_str()
                ));
            }
        }
    }

    let replaced = exported
        .iter()
        .flat_map(|e| &e.left_out)
        .filter(|path| files.contains_key(*path))
        .map(|path| {
            unchecked(&format!(
                "`{path}` is another file of the project, which the export left out: give the \
                 copy's file another name"
            ))
        })
        .collect();

    let mut store = MemoryStore::from_files(files);
    let mut import = Import {
        files: MemoryStore::new(),
        packages,
        builds: Vec::new(),
        project_errors: replaced,
        notes,
        exported,
        world: None,
        project_files: crate::diag::TextFiles::new(),
    };
    let mut world = match store::world(&mut store, builder) {
        Ok(world) => world,
        Err(LoadError::Project(errors)) => {
            import.project_errors.extend(errors.diagnostics);
            import.project_files = errors.files;
            import.files = store;
            return Ok(import);
        }
        Err(e) => {
            import.notes.push(e.to_string());
            import.project_errors.push(Diagnostic::error(
                folio_syntax::DiagSpan::detached(),
                e.to_string(),
            ));
            import.files = store;
            return Ok(import);
        }
    };
    // A served package is served as the host serves it: to a project that
    // declares it by version. One the copy still declares by its root has
    // no files there, as in the host's store.
    let by_version: BTreeSet<String> = world
        .manifest()
        .components
        .declared
        .iter()
        .filter(|d| matches!(d.source, ComponentSource::Version(_)))
        .map(|d| d.name.v.as_str().to_owned())
        .collect();
    for package in &import.packages {
        if package.source == PackageSource::Served
            && package.exported
            && by_version.contains(&package.name)
            && let Err(e) = crate::served::serve(&mut world, &package.name, package.files.clone())
        {
            import.project_errors.push(Diagnostic::error(
                folio_syntax::DiagSpan::detached(),
                e.to_string(),
            ));
        }
    }

    // The project's files as the host keeps them: no outputs.
    let outputs = loader::output_builds(&world);
    let kept: BTreeSet<String> = store
        .files()
        .keys()
        .filter(|path| !outputs.contains_key(*path) && !loader::is_hidden(path))
        .cloned()
        .collect();
    import.files = MemoryStore::from_files(
        store
            .files()
            .iter()
            .filter(|(path, _)| kept.contains(*path))
            .map(|(p, b)| (p.clone(), b.clone())),
    );

    let builds = world.versioned_builds();
    let leaks_too = !crate::checks_leaks_by_default(&world);
    let compiled = crate::compile_versioned_builds(&world, builds.clone());
    let leaks = if leaks_too {
        crate::check_leaks_builds(&world, builds)
            .into_iter()
            .map(|o| Some(o.result.ok()))
            .collect()
    } else {
        vec![None; compiled.len()]
    };
    let leaks: Vec<Option<Option<EcoVec<Diagnostic>>>> = leaks;
    for (output, leaks) in compiled.into_iter().zip(leaks) {
        let (out, mut diagnostics) = match output.result {
            Ok(compiled) => (compiled.output, compiled.diagnostics),
            Err(_) => (
                None,
                EcoVec::from([unchecked("the build was cancelled before it finished")]),
            ),
        };
        match leaks {
            Some(Some(leaks)) => {
                for d in leaks {
                    if !diagnostics.contains(&d) {
                        diagnostics.push(d);
                    }
                }
            }
            Some(None) => {
                diagnostics.push(unchecked("the leak check was cancelled before it finished"))
            }
            None => {}
        }
        import.builds.push(ImportedBuild {
            variant: output.build.variant,
            version: output.build.version,
            target: output.build.target,
            output: out,
            diagnostics,
        });
    }
    import.world = Some(world);
    Ok(import)
}
