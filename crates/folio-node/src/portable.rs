//! A project in portable form for agents (SPEC §12.1, #1388), in safe Rust
//! for the Node bindings: the host exports a copy of a project as a zip
//! file, an agent builds and edits it with the command line, and the host
//! imports the result after every build and the leak check pass
//! ([`folio::portable`]).

use folio::World;
use folio::portable::{self, Exported as Record, PackageSource, Portable};
use serde::Serialize;

use crate::host::{Host, HostError, HostResult};

fn error(e: impl ToString) -> HostError {
    HostError(e.to_string())
}

/// What [`export`] made.
#[derive(Debug, Clone)]
pub struct Exported {
    /// The copy as a zip file, the same bytes for the same project.
    pub zip: Vec<u8>,
    /// The copy's files by project path, for a host that writes a folder.
    pub files: Vec<(String, Vec<u8>)>,
    /// What the copy lacks, one line each.
    pub notes: Vec<String>,
    /// The export's record as JSON ([`folio::portable::Exported`]), which
    /// the host keeps and gives the import: the copy's own marker is the
    /// agent's to change.
    pub record: String,
}

/// Exports the host's project as a portable copy
/// ([`folio::portable::export`]): its files, the packages it uses, the
/// served ones and those outside the project declared by their paths in
/// the copy, and the marker that records what was rewritten.
pub fn export(host: &Host) -> Exported {
    let export = portable::export(host.world());
    Exported {
        zip: export.portable.to_zip(),
        files: export
            .portable
            .files()
            .iter()
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect(),
        notes: export.notes,
        record: serde_json::to_string(&export.exported).expect("the record serialises"),
    }
}

fn record(record: Option<&str>) -> HostResult<Option<Record>> {
    record
        .map(|text| serde_json::from_str(text).map_err(|e| error(format!("the record: {e}"))))
        .transpose()
}

/// A package the host serves, as an import hands it back.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct ImportedPackage {
    /// The package's name.
    pub name: String,
    /// `served` or `path`: how the host's project declares it.
    pub source: &'static str,
    /// Whether its files differ from those exported.
    pub changed: bool,
    /// Whether the export copied it: one it did not, whose files the agent
    /// put in the copy, is for the host to look at before it serves them.
    pub exported: bool,
    /// The files of a served package, by their paths in it; empty for one
    /// by path, whose files are among the project's.
    #[serde(skip)]
    pub files: Vec<(String, Vec<u8>)>,
}

/// What [`import_zip`] or [`import_files`] found.
#[derive(Debug, Clone)]
pub struct Imported {
    /// Whether the host can take it: the project reads and no build has an
    /// error, leaks included.
    pub ok: bool,
    /// The whole report as JSON ([`folio::portable::Import::to_json`]).
    pub report: String,
    /// The project's files as the host keeps them, its declarations put
    /// back, without the served packages' files.
    pub files: Vec<(String, Vec<u8>)>,
    /// The packages the host serves, with their files.
    pub packages: Vec<ImportedPackage>,
}

/// Reads a copy from a zip file and checks it ([`import_files`]).
pub fn import_zip(zip: &[u8], record: Option<&str>) -> HostResult<Imported> {
    import(&Portable::from_zip(zip).map_err(error)?, record)
}

/// Reads a copy from its files by project path and checks it, with the
/// record [`export`] gave (`None` for a project that was never exported,
/// which is taken as it is): every build
/// in every version compiled with the addon's compiler, the leak check run
/// on each, in a world of its own, so the host's projects are left as they
/// were ([`folio::portable::import`]). Fails only when the copy cannot be
/// read at all; a project with errors answers with `ok` false.
pub fn import_files(files: Vec<(String, Vec<u8>)>, record: Option<&str>) -> HostResult<Imported> {
    import(&Portable::from_files(files).map_err(error)?, record)
}

fn import(copy: &Portable, record_json: Option<&str>) -> HostResult<Imported> {
    let record = record(record_json)?;
    let import = portable::import(copy, record.as_ref(), World::builder().long_lived(true))
        .map_err(error)?;
    Ok(Imported {
        ok: import.ok(),
        report: import.to_json(),
        files: import
            .files
            .files()
            .iter()
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect(),
        packages: import
            .packages
            .iter()
            .map(|p| ImportedPackage {
                name: p.name.clone(),
                source: match p.source {
                    PackageSource::Path => "path",
                    _ => "served",
                },
                changed: p.changed,
                exported: p.exported,
                files: p.files.clone(),
            })
            .collect(),
    })
}
