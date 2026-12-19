//! `Pages.mirror` (`crate::mirror`).

use napi_derive::napi;

use super::pages::JsPages;

#[napi]
impl JsPages {
    /// What a screen reader reads of page `page`: `[{ role, level, text,
    /// place }]` in the order the page draws them, or `null` past the
    /// last page (`EditPages::mirror`).
    #[napi]
    pub fn mirror(&self, page: u32) -> serde_json::Value {
        self.pages().mirror(page as usize)
    }
}
