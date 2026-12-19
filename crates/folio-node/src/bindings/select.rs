//! Choosing what the step editor edits from the page view
//! (`crate::select`) as `Project.selectableAt`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::pages::JsPages;
use super::{JsProject, js};

#[napi]
impl JsProject {
    /// The input, dynamic element or (with `anywhere`, an Alt-click) live
    /// region a click at (`x`, `y`) points of page `page` of `pages`
    /// chooses: `{ element, name, path, range: { start, end } }`, the
    /// bytes its call is written at, or null. Throws where the pages are of
    /// an earlier revision.
    #[napi]
    pub fn selectable_at(
        &self,
        pages: &JsPages,
        page: u32,
        x: f64,
        y: f64,
        anywhere: bool,
    ) -> Result<serde_json::Value> {
        self.host
            .selectable_at(pages.pages(), page as usize, x, y, anywhere)
            .map_err(js)
    }
}
