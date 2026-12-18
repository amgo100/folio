//! Packages a host serves (SPEC §3.2, #1387), in safe Rust for the Node
//! bindings: a package component, such as a course's house style, kept
//! in the host's own storage and served to a project that declares it by
//! version, the report of what a new version of it changes, and the
//! `folio.lock` that pins it.

use folio::loader::{self, LockError};
use folio::served::{self, PageChanges, Unit};
use serde::Serialize;

use crate::host::{Host, HostError, HostResult};

fn error(e: impl ToString) -> HostError {
    HostError(e.to_string())
}

/// Serves the files of the package `name` (`@school/house`), by their
/// paths in the package, in place of those served before; the project
/// paths whose contents changed.
pub fn serve(
    host: &mut Host,
    name: &str,
    files: Vec<(String, Vec<u8>)>,
) -> HostResult<Vec<String>> {
    served::serve(host.world_mut(), name, files)
        .map(|changed| changed.into_iter().collect())
        .map_err(error)
}

/// The files the host serves for the package `name`, by their paths in the
/// package.
pub fn served(host: &Host, name: &str) -> Vec<(String, Vec<u8>)> {
    served::served(host.world(), name)
}

/// The pages of one build that a package update changes
/// ([`folio::served::PageChanges`]).
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildChanges {
    /// The variant, or `null`.
    pub variant: Option<String>,
    /// The version, or `null`.
    pub version: Option<String>,
    /// The target: `pdf`, `docx` or `pptx`.
    pub target: &'static str,
    /// What the numbers count: `page`, `slide` or `document`.
    pub unit: &'static str,
    /// The pages, slides or the document that change, by number from 1.
    pub changed: Vec<usize>,
    /// How many the build has before the update.
    pub before: usize,
    /// How many after.
    pub after: usize,
    /// The parts of a Word or PowerPoint package that differ.
    pub parts: Vec<String>,
}

impl From<PageChanges> for BuildChanges {
    fn from(c: PageChanges) -> Self {
        Self {
            variant: c.variant.map(|v| v.as_str().to_owned()),
            version: c.version.map(|v| v.as_str().to_owned()),
            target: c.target.as_str(),
            unit: match c.unit {
                Unit::Slide => "slide",
                Unit::Document => "document",
                _ => "page",
            },
            changed: c.changed,
            before: c.before,
            after: c.after,
            parts: c.parts,
        }
    }
}

/// Which pages of which builds change if the host serves `files` for the
/// package `name` in place of what it serves now
/// ([`folio::served::update_report`]), made in a world of their own: the
/// project and its decks are left as they were.
pub fn update_report(
    host: &Host,
    name: &str,
    files: Vec<(String, Vec<u8>)>,
) -> HostResult<Vec<BuildChanges>> {
    served::update_report(host.world(), name, files)
        .map(|report| report.into_iter().map(BuildChanges::from).collect())
        .map_err(error)
}

/// The lockfile [`lock`] made.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Locked {
    /// The new `folio.lock`, or `null` when the project's already locks
    /// every package and name as it is.
    pub lockfile: Option<String>,
    /// What changed, one line each.
    pub notes: Vec<String>,
    /// The warnings reading the packages found, as a JSON array of
    /// diagnostics as `docs/diagnostics-json.md` writes them.
    pub warnings: String,
}

/// Locks the packages the project declares, served ones among them, in
/// its `folio.lock`, as `folio components update` does, with the bindings
/// `bind` asks for (`NAME=COMPONENT`), and sets the new lockfile in the
/// project. The host writes `lockfile` to its store. Fails, changing
/// nothing, when a package has errors.
pub fn lock(host: &mut Host, bind: &[&str]) -> HostResult<Locked> {
    let locked = loader::lock_components(host.world(), bind).map_err(|e| match e {
        LockError::Problems(problems) => HostError(
            problems
                .iter()
                .map(|d| d.message.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        other => error(other),
    })?;
    let warnings = folio::diag::to_json(host.world(), &locked.warnings);
    let lockfile = if locked.notes.is_empty() {
        None
    } else {
        let text = locked.lockfile.to_text();
        host.set_lockfile(Some(&text))?;
        Some(text)
    };
    Ok(Locked {
        lockfile,
        notes: locked.notes,
        warnings,
    })
}
