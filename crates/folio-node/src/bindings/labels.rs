//! The labels a build can refer to (`crate::labels`, #160) as
//! `Project.labels`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, js};

#[napi]
impl JsProject {
    /// The labels of the elements a build shows, in the order the build resolves them, for a
    /// reference picker: `[{ label, element, number, path, line }]`,
    /// `number` as the build shows it or `null`, `path` and `line` where
    /// the label is written once. Labels on content the variant replaces
    /// are left out.
    #[napi]
    pub fn labels(&self, target: String, variant: Option<String>) -> Result<serde_json::Value> {
        self.host.labels(&target, variant.as_deref()).map_err(js)
    }
}
