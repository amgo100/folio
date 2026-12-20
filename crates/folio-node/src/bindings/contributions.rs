//! What components add to an editor's window (`crate::contributions`;
//! #1563): `Project.contributions`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, js};

#[napi]
impl JsProject {
    /// What the components the project uses add to an editor's window for
    /// the build of `target`, `variant` and `version`, in language `lang`
    /// (English where `null`): status items with their values, summary
    /// panels with their rows, commands and variant roles
    /// (`host::Host::contributions`).
    #[napi]
    pub fn contributions(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        lang: Option<String>,
    ) -> Result<serde_json::Value> {
        self.host
            .contributions(
                &target,
                variant.as_deref(),
                version.as_deref(),
                lang.as_deref(),
            )
            .map_err(js)
    }
}
