//! The accessible mirror and output paths (`crate::mirror`) as
//! `Project.pageMirror`, `Project.formulaSpeech` and `Project.outputPath`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, JsReadFile, js};

#[napi]
impl JsProject {
    /// The accessible mirror of page `page` (from 0) of a build: the nodes
    /// of the document's semantic tree that hold what it shows, in reading
    /// order, `[{ role, level, kind, text, children }]`, or `null` where
    /// the page does not exist or the build lays out no pages.
    #[napi]
    pub fn page_mirror(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        page: u32,
    ) -> Result<serde_json::Value> {
        self.host
            .page_mirror(&target, variant.as_deref(), version.as_deref(), page)
            .map_err(js)
    }

    /// What a screen reader says of the formula written around byte `at`
    /// of the file `path` (a maths editor's open formula, #155), as the
    /// build shows it: its speech in words, or `null` where it shows none
    /// there (API 0.2.26).
    #[napi]
    pub fn formula_speech(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        path: String,
        at: u32,
    ) -> Result<Option<String>> {
        self.host
            .formula_speech(&target, variant.as_deref(), version.as_deref(), &path, at)
            .map_err(js)
    }

    /// The path, relative to the project, of the file a declared build
    /// writes, as `[output] path` names it; `null` where it writes none.
    #[napi]
    pub fn output_path(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<Option<String>> {
        self.host
            .output_path(&target, variant.as_deref(), version.as_deref())
            .map_err(js)
    }

    /// Whether every build of the project runs the leak check when it is
    /// compiled, so that a compiled build without `leak` errors was checked
    /// and found none (API 0.2.41, #1571).
    #[napi]
    pub fn checks_leaks(&self) -> bool {
        self.host.checks_leaks()
    }

    /// The files that evaluating any build of the project reads, or tries
    /// to read, each once: its sources, and the data files and images its
    /// content names. No output may be written over one (API 0.2.52,
    /// #1826). A build's own `Built.files` also has what its stylesheets
    /// name.
    #[napi]
    pub fn files_read(&self) -> Result<Vec<JsReadFile>> {
        let files = self.host.files_read().map_err(js)?;
        Ok(files.into_iter().map(JsReadFile::from).collect())
    }
}
