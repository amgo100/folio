//! Packages a host serves (SPEC §3.2, #1387) as calls on a `Project`:
//! `serve`, `served`, `updateReport` and `lockComponents`.

use napi::bindgen_prelude::{Buffer, Result};
use napi_derive::napi;

use super::store::JsStoredFile;
use super::{JsProject, js, json};

fn files(files: Vec<JsStoredFile>) -> Vec<(String, Vec<u8>)> {
    files
        .into_iter()
        .map(|f| (f.path, f.bytes.to_vec()))
        .collect()
}

#[napi]
impl JsProject {
    /// Serves the files of the package `name` (`@school/house`), which the
    /// project declares by version, by their paths in the package
    /// (`folio-package.toml`, `lib.fol`, `house.fsty`), in place of those
    /// served before; the project paths that changed.
    #[napi]
    pub fn serve(&mut self, name: String, package: Vec<JsStoredFile>) -> Result<Vec<String>> {
        crate::served::serve(&mut self.host, &name, files(package)).map_err(js)
    }

    /// The files served for the package `name`, by their paths in it.
    #[napi]
    pub fn served(&self, name: String) -> Vec<JsStoredFile> {
        crate::served::served(&self.host, &name)
            .into_iter()
            .map(|(path, bytes)| JsStoredFile {
                path,
                bytes: Buffer::from(bytes),
            })
            .collect()
    }

    /// Which pages of which builds change if the package `name` is served
    /// as `package`, before the project moves to it: an array of `{
    /// variant, version, target, unit, changed, before, after, parts }`,
    /// `unit` being `page`, `slide` or `document`, for the builds that
    /// change. The project keeps serving what it served.
    #[napi]
    pub fn update_report(
        &mut self,
        name: String,
        package: Vec<JsStoredFile>,
    ) -> Result<serde_json::Value> {
        json(&crate::served::update_report(&mut self.host, &name, files(package)).map_err(js)?)
    }

    /// Locks the packages the project declares, served ones among them, in
    /// `folio.lock`, as `folio components update` does, with the bindings
    /// `bind` asks for (`["question=exam"]`), and sets the new lockfile:
    /// `{ lockfile, notes, warnings }`, `lockfile` the text to save to the
    /// store, or `null` when nothing changed.
    #[napi]
    pub fn lock_components(&mut self, bind: Option<Vec<String>>) -> Result<serde_json::Value> {
        let bind = bind.unwrap_or_default();
        let bind: Vec<&str> = bind.iter().map(String::as_str).collect();
        json(&crate::served::lock(&mut self.host, &bind).map_err(js)?)
    }
}
