//! A build's diagnostics without its output, and the figures of a build's
//! pages (`crate::check`; #140, #145): `Project.check`, `Pages.figure` and `Pages.fonts`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::pages::JsPages;
use super::{JsProject, js};

/// What `Project.check` found (`check::Checked`).
#[napi(object, js_name = "Checked")]
pub struct JsChecked {
    /// Whether any diagnostic is an error.
    pub has_errors: bool,
    /// The diagnostics as a JSON array (`docs/diagnostics-json.md`).
    pub diagnostics: String,
}

#[napi]
impl JsProject {
    /// Checks a build without emitting it: `{ hasErrors, diagnostics }`,
    /// as `folio check` shows them, also for a build that fails before
    /// layout and so has no pages.
    #[napi]
    pub fn check(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<JsChecked> {
        let checked = self
            .host
            .check(&target, variant.as_deref(), version.as_deref())
            .map_err(js)?;
        Ok(JsChecked {
            has_errors: checked.has_errors,
            diagnostics: checked.diagnostics,
        })
    }
}

#[napi]
impl JsPages {
    /// A vector figure the pages show, by the content hash
    /// `@folio/viewer`'s figure loader is given, as SVG text; `null` where
    /// no page shows it.
    #[napi]
    pub fn figure(&self, hash: String) -> Option<String> {
        self.pages().figure(&hash)
    }

    /// A key of the faces the lists' font ids name, which changes when an
    /// id may name another face: a viewer drops its glyphs and figures then.
    #[napi(getter)]
    pub fn fonts(&self) -> String {
        self.pages().fonts_key()
    }
}
