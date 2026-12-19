//! Table column widths on the page (`crate::tables`) as
//! `Project.tableColumns` and `Project.resizeColumn`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::pages::JsPages;
use super::{JsProject, js};

#[napi]
impl JsProject {
    /// The columns of the innermost grid around (`x`, `y`) points of page
    /// `page`: `{ element, span, x, y, width, height, edges }`, the grid's index
    /// among the pages' elements and its instance (`"node:instance"`), its box on the page and its columns'
    /// edges from the page's left, or null where no grid is there or the
    /// pages are of an earlier revision.
    #[napi]
    pub fn table_columns(
        &self,
        pages: &JsPages,
        page: u32,
        x: f64,
        y: f64,
    ) -> Option<serde_json::Value> {
        self.host.table_columns(pages.pages(), page as usize, x, y)
    }

    /// The change that drags edge `edge` (between columns `edge - 1` and
    /// `edge`) of the grid `element` on page `page` to `x` points: its
    /// `column-tracks` as shares of its width, `{ files, label }` as
    /// `formatFloat` answers. Throws where the element is not a grid on the
    /// page, the edge is its first or last, or the pages are stale.
    #[napi]
    pub fn resize_column(
        &self,
        pages: &JsPages,
        element: u32,
        page: u32,
        edge: u32,
        x: f64,
    ) -> Result<serde_json::Value> {
        self.host
            .resize_column(
                pages.pages(),
                element as usize,
                page as usize,
                edge as usize,
                x,
            )
            .map_err(js)
    }
}
