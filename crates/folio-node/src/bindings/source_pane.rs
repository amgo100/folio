//! What the source pane asks of the core (`crate::source_pane`; #157):
//! `Project.definition`, `Project.rename` and `Project.sourceAt`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, index, js};

#[napi]
impl JsProject {
    /// Where what is written at byte `byte` of the source at `path` is
    /// defined: places in the sources and schema pages
    /// (`host::Host::definition`).
    #[napi]
    pub fn definition(&self, path: String, byte: u32) -> serde_json::Value {
        self.host.definition(&path, index(byte))
    }

    /// The edits of each file that rename the label written at byte `byte`
    /// of the source at `path` to `to`; throws with why where it cannot be
    /// renamed. Changes nothing (`host::Host::rename`).
    #[napi]
    pub fn rename(&self, path: String, byte: u32, to: String) -> Result<serde_json::Value> {
        self.host.rename(&path, index(byte), &to).map_err(js)
    }

    /// What page `page` of a build shows at `x`, `y` (points), with its
    /// editability class and where *Edit source* jumps, or `null`
    /// (`host::Host::source_at`).
    #[napi]
    pub fn source_at(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        page: u32,
        x: f64,
        y: f64,
    ) -> Result<Option<serde_json::Value>> {
        self.host
            .source_at(
                &target,
                variant.as_deref(),
                version.as_deref(),
                index(page),
                x,
                y,
            )
            .map_err(js)
    }
}
