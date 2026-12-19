//! Dragging floats and resizing objects (`crate::float`) as
//! `Pages.floatTargets`, `Project.formatFloat` and `Project.resizeObject`.

use napi::bindgen_prelude::{Error, Result};
use napi_derive::napi;

use super::pages::JsPages;
use super::{JsProject, js};

#[napi]
impl JsPages {
    /// The places on page `page` where the float `element` (by its index
    /// among the pages' elements) may be dropped: `[{ set, x, y, width,
    /// height }]`, `set` the properties a drop there sets
    /// (`[["placement", "wrap"], ["side", "left"]]`), the rest its area in
    /// points. Empty for an element that is not a float.
    #[napi]
    pub fn float_targets(&self, page: u32, element: u32) -> serde_json::Value {
        serde_json::Value::Array(self.pages().float_targets(page as usize, element as usize))
    }
}

#[napi]
impl JsProject {
    /// The change that sets properties of the float `element` of `pages`
    /// (`set`, as `floatTargets` gives it: `[[property, value]]`, a null
    /// value taking its own declaration away), as `formatElement` makes
    /// one: `{ files: [{ path, range, text }], label }`, one replacement
    /// per file. Throws where the pages are of an earlier revision.
    #[napi]
    pub fn format_float(
        &self,
        pages: &JsPages,
        element: u32,
        set: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let set = settings(&set)?;
        self.host
            .format_float(pages.pages(), element as usize, &set)
            .map_err(js)
    }

    /// The change that makes the image or drawing `element` of `pages`
    /// `width` points wide on page `page`, as a whole percentage of the box
    /// around it.
    #[napi]
    pub fn resize_object(
        &self,
        pages: &JsPages,
        element: u32,
        page: u32,
        width: f64,
    ) -> Result<serde_json::Value> {
        self.host
            .resize_object(pages.pages(), element as usize, page as usize, width)
            .map_err(js)
    }
}

fn settings(set: &serde_json::Value) -> Result<Vec<(String, Option<String>)>> {
    let invalid = || Error::from_reason("set is a list of [property, value] pairs");
    set.as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|pair| match pair.as_array().map(Vec::as_slice) {
            Some([serde_json::Value::String(p), serde_json::Value::String(v)]) => {
                Ok((p.clone(), Some(v.clone())))
            }
            Some([serde_json::Value::String(p), serde_json::Value::Null]) => Ok((p.clone(), None)),
            _ => Err(invalid()),
        })
        .collect()
}
