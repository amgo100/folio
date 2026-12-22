//! Margin notes on the page (`crate::notes`) as `Pages.marginColumn`,
//! `Pages.marginNotes`, `Project.noteAnchor`, `addNote` and
//! `Project.moveNote`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::drag::JsDrop;
use super::pages::JsPages;
use super::{JsProject, js};

#[napi]
impl JsPages {
    /// The margin column of page `page`, `{ x, y, width, height }` in
    /// points from its top left, or null where its master has none.
    #[napi]
    pub fn margin_column(&self, page: u32) -> Option<serde_json::Value> {
        self.pages().margin_column(page as usize)
    }

    /// The margin notes on the pages, each by its instance as an overlay
    /// mark's `span` names it, `"node:instance"` in decimal: the elements
    /// whose handle drags them to another anchor. A declared note a stylesheet sets
    /// in the text (`placement: here`) is not among them (#1614).
    #[napi]
    pub fn margin_notes(&self) -> Vec<String> {
        self.pages().margin_notes()
    }
}

#[napi]
impl JsProject {
    /// Where a margin note dropped at (`x`, `y`) points of page `page`
    /// would be anchored, as a caret there is drawn: `{ x, y, height }`
    /// at the end of the body line it would follow, or null where none
    /// can take it or the pages are of an earlier revision. With the note
    /// dragged (`element`, an index among the pages' elements), only where
    /// a drop would move it.
    #[napi]
    pub fn note_anchor(
        &self,
        pages: &JsPages,
        page: u32,
        x: f64,
        y: f64,
        element: Option<u32>,
    ) -> Option<serde_json::Value> {
        self.host.note_anchor(
            pages.pages(),
            element.map(|e| e as usize),
            page as usize,
            x,
            y,
        )
    }

    /// The note a click at (`x`, `y`) points of page `page`'s margin
    /// column adds, an empty `kind` (`"sidenote"`, `"marginfigure"`, or a
    /// note a component or the project declares, by the name a call
    /// writes)
    /// anchored at the end of the body line beside it: `{ path, ops }`,
    /// one `insertElement`, or null where the click is not in a margin
    /// column. Throws where the pages are of an earlier revision.
    #[napi]
    pub fn add_note(
        &self,
        pages: &JsPages,
        page: u32,
        x: f64,
        y: f64,
        kind: String,
    ) -> Result<Option<JsDrop>> {
        self.host
            .add_note(pages.pages(), page as usize, x, y, &kind)
            .map(|d| {
                d.map(|d| JsDrop {
                    path: d.path,
                    ops: d.ops,
                })
            })
            .map_err(js)
    }

    /// The move of the margin note `element` (an index among the pages'
    /// elements) dropped at (`x`, `y`) points of page `page`: `{ path,
    /// ops }`, its call (and a label after it) taken out and written at
    /// the end of the body line nearest the point, or null
    /// where no body line can take it or the note stands there already. Throws where the element is not a
    /// sidenote or margin figure written once in markup, or the pages are
    /// of an earlier revision.
    #[napi]
    pub fn move_note(
        &self,
        pages: &JsPages,
        element: u32,
        page: u32,
        x: f64,
        y: f64,
    ) -> Result<Option<JsDrop>> {
        self.host
            .move_note(pages.pages(), element as usize, page as usize, x, y)
            .map(|d| {
                d.map(|d| JsDrop {
                    path: d.path,
                    ops: d.ops,
                })
            })
            .map_err(js)
    }
}
