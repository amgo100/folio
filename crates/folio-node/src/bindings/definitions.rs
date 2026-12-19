//! Definitions (`crate::definitions`, SPEC §12.4, #160) as calls on a
//! `Project`: `definitions` and `definitionEdit`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, js, json};
use crate::definitions::HostDefinitionChange;

#[napi]
impl JsProject {
    /// The top-level `#let` definitions of the project's content files,
    /// the entry file's first: `[{ path, name, params, expr, start, end,
    /// exprStart, exprEnd, value, uses }]`, `params` a function's
    /// parameters as written (`null` for a value), `value` what a value
    /// evaluates to in the build of `variant` and `version`, `uses` how
    /// often the content files read the name.
    #[napi]
    pub fn definitions(
        &self,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<serde_json::Value> {
        json(
            &self
                .host
                .definitions(variant.as_deref(), version.as_deref())
                .map_err(js)?,
        )
    }

    /// The change `{ files: [{ path, range: { start, end }, text }], label
    /// }` that makes a change to the definitions: `{ kind: "set", path,
    /// start, params?, expr }`, `{ kind: "add", path, name, params?, expr
    /// }` or `{ kind: "remove", path, start }`, `start` a definition's
    /// first byte. Changes nothing: the host makes it as an `editSource`
    /// operation of its editor.
    #[napi]
    pub fn definition_edit(&self, change: serde_json::Value) -> Result<serde_json::Value> {
        let change: HostDefinitionChange = serde_json::from_value(change)
            .map_err(|e| napi::Error::from_reason(format!("the change is not valid: {e}")))?;
        self.host.definition_edit(change).map_err(js)
    }
}
