//! Graphic editing (`crate::graphic`, SPEC §9.6, #156) as
//! `Project.graphic`, `Project.graphicLabel` and `Editor.graphicEdit`.

use napi::bindgen_prelude::{Error, Result};
use napi_derive::napi;

use super::edit::JsEditor;
use super::{JsProject, js, json};
use crate::graphic::GraphicOp;

#[napi]
impl JsProject {
    /// The drawing written around byte `at` of a content file, as a build
    /// lays it out: its frame on its page, origin, unit, snapping grid and
    /// parts, each with its outline, label box, points and the rule that
    /// styles it; or `null`. With `version`, on the pages of that version
    /// of a shuffled paper (API 0.2.28).
    #[napi]
    pub fn graphic(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        at: u32,
        version: Option<String>,
    ) -> Result<serde_json::Value> {
        self.host
            .graphic_in(
                &target,
                variant.as_deref(),
                version.as_deref(),
                &path,
                at as usize,
            )
            .map_err(js)
    }

    /// The change that sets `label-position` for part `part` of the
    /// drawing around byte `at` to where its label was dragged, `(x, y)`
    /// on the page: `{ files: [{ path, range, text }], label }`, to make
    /// as `editSource` operations. With `version`, for a drawing on the
    /// pages of that version of a shuffled paper (API 0.2.28).
    #[napi]
    #[allow(clippy::too_many_arguments)]
    pub fn graphic_label(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        at: u32,
        part: u32,
        x: f64,
        y: f64,
        version: Option<String>,
    ) -> Result<serde_json::Value> {
        self.host
            .graphic_label_in(
                &target,
                variant.as_deref(),
                version.as_deref(),
                &path,
                at as usize,
                part as usize,
                x,
                y,
            )
            .map_err(js)
    }
}

#[napi]
impl JsEditor {
    /// Makes one drag of a drawing (`{op: "setPoint", point, x, y}` or
    /// `{op: "move", call, dx, dy}`) as a transaction, merged into the
    /// last step of the same `group` if one is given; answers the editing
    /// event.
    #[napi]
    pub fn graphic_edit(
        &mut self,
        project: &mut JsProject,
        path: String,
        label: String,
        op: serde_json::Value,
        group: Option<f64>,
    ) -> Result<serde_json::Value> {
        let op: GraphicOp =
            serde_json::from_value(op).map_err(|e| Error::from_reason(e.to_string()))?;
        let event = self
            .editing
            .graphic_edit(
                &mut project.host,
                &path,
                &label,
                super::edit::group(group)?,
                &op,
            )
            .map_err(js)?;
        json(&event)
    }
}
