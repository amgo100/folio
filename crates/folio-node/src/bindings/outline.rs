//! The navigator's outline of a build's pages (`folio::outline`) as
//! `Project.outline`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::pages::JsPages;
use super::{JsProject, js};

#[napi]
impl JsProject {
    /// The outline of the pages' build: its sections, slides and the
    /// elements a component declares slides with their numbered parts, in
    /// document order, each `{ kind: "section" | "slide" | "item",
    /// element, name, depth, number, title, parent, at }`, where `element`
    /// and `parent` name it and what holds it among the pages' elements as
    /// `dropBlock` takes them, and `at` is `{ page, x, y }`, its first box's
    /// top left in points, or null. Throws where the pages are of an
    /// earlier revision than the project's sources (API 0.2.43).
    #[napi]
    pub fn outline(&self, pages: &JsPages) -> Result<serde_json::Value> {
        self.host.outline(pages.pages()).map_err(js)
    }
}
