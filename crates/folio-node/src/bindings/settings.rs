//! Project settings (`folio::manifest_edit`, #160) as
//! `Project.settings()` and `Project.editSettings(change)`.

use napi::bindgen_prelude::{Error, Result};
use napi_derive::napi;

use super::{JsProject, json};

#[napi]
impl JsProject {
    /// What an editor shows of the project's `folio.toml`: `{ entry, lang,
    /// styles, variants: [{ name, targets, styles }], groups: [{ name,
    /// variants, counters }], output, embedFonts, targets }`, `targets`
    /// every target a variant may name.
    #[napi]
    pub fn settings(&self) -> Result<serde_json::Value> {
        json(&folio::manifest_edit::settings(self.host.world()))
    }

    /// The text of `folio.toml` after one change, `{ op, .. }`: `setLang`
    /// `{ lang }`, `setStyles` `{ variant, styles }` (`variant` null for
    /// the project's), `addVariant` `{ name, targets }`, `removeVariant`
    /// `{ name }`, `setTargets` `{ variant, targets }`, `setGroup` `{ name,
    /// variants, counters }`, `removeGroup` `{ name }`, `setOutput`
    /// `{ path }` and `setEmbedFonts` `{ on }`, as `{ text, label }`. The
    /// file's comments and layout are kept. The project is not changed:
    /// the host writes the text to its store. Throws why where the change
    /// would leave a manifest that does not read.
    #[napi]
    pub fn edit_settings(&self, change: serde_json::Value) -> Result<serde_json::Value> {
        let change: folio::manifest_edit::Change = serde_json::from_value(change)
            .map_err(|e| Error::from_reason(format!("not a settings change: {e}")))?;
        let text = folio::manifest_edit::edit(self.host.world().manifest_text(), &change)
            .map_err(Error::from_reason)?;
        Ok(serde_json::json!({ "text": text, "label": change.label() }))
    }
}
