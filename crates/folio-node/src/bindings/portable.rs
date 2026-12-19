//! A project in portable form for agents (SPEC §12.1, #1388):
//! `Project.exportPortable()`, and `importPortable(zip)` and
//! `importPortableFiles(files)`, which check an agent's copy before the
//! host takes it.

// The free functions and the objects only they make are reached from
// JavaScript alone, which a test build of the library does not see.
#![cfg_attr(test, allow(dead_code))]

use napi::bindgen_prelude::{Buffer, Result};
use napi_derive::napi;

use super::store::JsStoredFile;
use super::{JsProject, js};

fn stored(files: Vec<(String, Vec<u8>)>) -> Vec<JsStoredFile> {
    files
        .into_iter()
        .map(|(path, bytes)| JsStoredFile {
            path,
            bytes: Buffer::from(bytes),
        })
        .collect()
}

/// A portable copy of a project (`portable::Exported`).
#[napi(object, js_name = "PortableExport")]
pub struct JsPortableExport {
    /// The copy as a zip file.
    pub zip: Buffer,
    /// The copy's files by project path, for a host that writes a folder.
    pub files: Vec<JsStoredFile>,
    /// What the copy lacks, one line each.
    pub notes: Vec<String>,
    /// The export's record as JSON, which the host keeps and passes to the
    /// import: the copy's own marker is the agent's to change.
    pub record: String,
}

/// A package the host serves, as an import hands it back.
#[napi(object, js_name = "PortablePackage")]
pub(crate) struct JsPortablePackage {
    /// The package's name.
    pub name: String,
    /// `served` or `path`.
    pub source: String,
    /// Whether its files differ from those exported.
    pub changed: bool,
    /// Whether the export copied it. One it did not is a package the agent
    /// put in the copy: look at it before serving it.
    pub exported: bool,
    /// A served package's files, by their paths in it, which the host
    /// serves again if it takes them.
    pub files: Vec<JsStoredFile>,
}

/// What an import found (`portable::Imported`).
#[napi(object, js_name = "PortableImport")]
pub(crate) struct JsPortableImport {
    /// Whether the host can take it: no build has an error, leaks
    /// included.
    pub ok: bool,
    /// The report as JSON: `ok`, `notes`, `packages`, the `project`'s
    /// errors and every build's diagnostics.
    pub report: String,
    /// The project's files as the host keeps them.
    pub files: Vec<JsStoredFile>,
    /// The packages the host serves.
    pub packages: Vec<JsPortablePackage>,
}

impl From<crate::portable::Imported> for JsPortableImport {
    fn from(i: crate::portable::Imported) -> Self {
        Self {
            ok: i.ok,
            report: i.report,
            files: stored(i.files),
            packages: i
                .packages
                .into_iter()
                .map(|p| JsPortablePackage {
                    name: p.name,
                    source: p.source.to_owned(),
                    changed: p.changed,
                    exported: p.exported,
                    files: stored(p.files),
                })
                .collect(),
        }
    }
}

#[napi]
impl JsProject {
    /// The project as a portable copy for an agent: a zip file and its
    /// files, the packages it uses among them, declared by their paths in
    /// the copy, so `folio build` builds it as it is.
    #[napi]
    pub fn export_portable(&self) -> JsPortableExport {
        let export = crate::portable::export(&self.host);
        JsPortableExport {
            zip: Buffer::from(export.zip),
            files: stored(export.files),
            notes: export.notes,
            record: export.record,
        }
    }
}

/// Checks an agent's copy from a zip file before the host takes it, with
/// the `record` its export gave (`null` for a project never exported):
/// every build compiled, the leak check run, the diagnostics in `report`.
#[napi(js_name = "importPortable")]
pub(crate) fn import_portable(zip: Buffer, record: Option<String>) -> Result<JsPortableImport> {
    crate::portable::import_zip(&zip, record.as_deref())
        .map(Into::into)
        .map_err(js)
}

/// Checks an agent's copy from its files, as `importPortable` does.
#[napi(js_name = "importPortableFiles")]
pub(crate) fn import_portable_files(
    files: Vec<JsStoredFile>,
    record: Option<String>,
) -> Result<JsPortableImport> {
    let files = files
        .into_iter()
        .map(|f| (f.path, f.bytes.to_vec()))
        .collect();
    crate::portable::import_files(files, record.as_deref())
        .map(Into::into)
        .map_err(js)
}
