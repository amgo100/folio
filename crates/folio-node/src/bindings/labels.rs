//! The labels a build can refer to (`crate::labels`, #160) as
//! `Project.labels`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, js};

#[napi]
impl JsProject {
    /// The labels of the elements a build shows, in the order the build
    /// resolves them, then those written in the project that it does not
    /// show, for a reference picker: `[{ label, shown, element, number,
    /// path, line, byte, references }]` (`folio::labels::LabelEntry`).
    #[napi]
    pub fn labels(&self, target: String, variant: Option<String>) -> Result<serde_json::Value> {
        self.host.labels(&target, variant.as_deref()).map_err(js)
    }
}
