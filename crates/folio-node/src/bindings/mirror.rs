//! The accessible mirror and output paths (`crate::mirror`) as
//! `Project.pageMirror` and `Project.outputPath`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, js};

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
}
