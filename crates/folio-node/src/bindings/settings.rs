//! Project settings (`folio::manifest_edit`, #160) as
//! `Project.settings()` and `Project.editSettings(change)`.

use napi::bindgen_prelude::{Error, Result};
use napi_derive::napi;

use super::{JsProject, json};

#[napi]
impl JsProject {
    /// What an editor shows of the project's `folio.toml`: `{ entry, lang,
    /// styles, switches: [{ name, values }], variants: [{ name, targets,
    /// styles, switches, office }], groups: [{ name, variants, counters }],
    /// output, embedFonts, office, targets }`: a switch's `values` the
    /// default first, a variant's `switches` the value of each switch in it
    /// by name, `office` how Word and PowerPoint files are written
    /// (`editable` or `match-pdf`; a variant's is null where it leaves it to
    /// the project), and `targets` every target a variant may name.
    #[napi]
    pub fn settings(&self) -> Result<serde_json::Value> {
        json(&folio::manifest_edit::settings(self.host.world()))
    }

    /// The text of `folio.toml` after one change, `{ op, .. }`: `setLang`
    /// `{ lang }`, `setStyles` `{ variant, styles }` (`variant` null for
    /// the project's), `setSwitch` `{ name, values }`, `removeSwitch`
    /// `{ name }`, `setSwitchValue` `{ variant, switch, value }`, `addVariant` `{ name, targets }`, `removeVariant`
    /// `{ name }`, `setTargets` `{ variant, targets }`, `setGroup` `{ name,
    /// variants, counters }`, `removeGroup` `{ name }`, `setOutput`
    /// `{ path }`, `setEmbedFonts` `{ on }`, `setOffice` `{ mode }`
    /// (`editable` or `match-pdf`) and `pinCompiler`, which pins
    /// the addon's compiler in place of an older pre-release
    /// (`Project.pin()`'s `movable`), as `{ text, label }`. The
    /// file's comments and layout are kept. The project is not changed:
    /// the host writes the text to its store. Throws why where the change
    /// would leave a manifest that does not read. `text`, where given, is
    /// the manifest's text to change: the file as the host's store holds
    /// it, which may differ from the last manifest the project read
    /// (one saved with an error is not read); else that last one.
    #[napi]
    pub fn edit_settings(
        &self,
        change: serde_json::Value,
        text: Option<String>,
    ) -> Result<serde_json::Value> {
        let change: folio::manifest_edit::Change = serde_json::from_value(change)
            .map_err(|e| Error::from_reason(format!("not a settings change: {e}")))?;
        let current = text.as_deref().unwrap_or(self.host.world().manifest_text());
        let text = folio::manifest_edit::edit(current, &change).map_err(Error::from_reason)?;
        Ok(serde_json::json!({ "text": text, "label": change.label() }))
    }
}
