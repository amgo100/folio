//! The structural editing of formulas of [`crate::math`] as methods of the
//! JavaScript class `Editor` (SPEC §12.4, #155): `mathFormula` reads a
//! formula's slots and caret stops, `mathEdit` makes one operation and
//! answers the editing event with the caret after it.

use napi::bindgen_prelude::{Error, Result};
use napi_derive::napi;

use super::edit::JsEditor;
use super::{JsProject, js, json};
use crate::math::MathOp;

#[napi]
impl JsEditor {
    /// The formula of an open buffer around byte `at`: its slots, caret
    /// stops and lines, or `null` where `at` is in none. Given the
    /// `project` the buffer is open on, each argument of a component's
    /// maths function is named by its parameter (`param`, API 0.2.49).
    #[napi]
    pub fn math_formula(
        &self,
        path: String,
        at: u32,
        project: Option<&JsProject>,
    ) -> Result<serde_json::Value> {
        self.editing
            .math_formula(project.map(|p| &p.host), &path, at as usize)
            .map_err(js)
    }

    /// Makes one structural operation on a formula (`{op: "insertText",
    /// caret, text}` and the rest) as a transaction, merged into the last
    /// step of the same `group` if one is given; answers `{event, caret}`.
    #[napi]
    pub fn math_edit(
        &mut self,
        project: &mut JsProject,
        path: String,
        label: String,
        op: serde_json::Value,
        group: Option<f64>,
    ) -> Result<serde_json::Value> {
        let op: MathOp =
            serde_json::from_value(op).map_err(|e| Error::from_reason(e.to_string()))?;
        let edit = self
            .editing
            .math_edit(
                &mut project.host,
                &path,
                &label,
                super::edit::group(group)?,
                &op,
            )
            .map_err(js)?;
        json(&edit)
    }
}
