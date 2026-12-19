//! Dropping a dragged block (`crate::drag`) as `Project.dropBlock`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::pages::JsPages;
use super::{JsProject, js};

/// What a drop does: a transaction's operations on one file.
#[napi(object, js_name = "Drop")]
pub struct JsDrop {
    /// The project path of the file.
    pub path: String,
    /// The operations, as `Editor.transact` takes them.
    pub ops: serde_json::Value,
}

#[napi]
impl JsProject {
    /// The drop of the element `dragged` on the snap target that names
    /// `target`, both indices among the pages' elements
    /// (`Pages.overlay`'s marks with `dragged` set): `{ path, ops }`, a
    /// `moveBlocks` operation that moves its lines in source, or null where
    /// no such move is written in source. Throws where the pages are of an
    /// earlier revision than the project's sources.
    #[napi]
    pub fn drop_block(&self, pages: &JsPages, dragged: u32, target: u32) -> Result<Option<JsDrop>> {
        self.host
            .drop_block(pages.pages(), dragged as usize, target as usize)
            .map(|drop| {
                drop.map(|d| JsDrop {
                    path: d.path,
                    ops: d.ops,
                })
            })
            .map_err(js)
    }
}

#[napi]
impl JsPages {
    /// The element of an instance, as an overlay mark's `span` names it,
    /// `"node:instance"` in decimal as `element().span` writes it, by its
    /// index among the pages' elements; null where the pages have none.
    #[napi]
    pub fn element_of(&self, span: String) -> Option<u32> {
        let (node, instance) = span.split_once(':')?;
        let found = self
            .pages()
            .element_of(node.parse().ok()?, instance.parse().ok()?)?;
        u32::try_from(found).ok()
    }
}
