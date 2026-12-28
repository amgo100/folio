//! The editing calls of [`crate::edit`] as the JavaScript class `Editor`,
//! whose calls take the `Project` they edit.
//!
//! Operations cross as an array of plain objects (`{op: "insertText",
//! at: 12, text: "word"}`, [`crate::edit::Op`]); every call that changes
//! text answers with the editing event ([`crate::edit::EditEvent`]) as a
//! plain object.

use napi::bindgen_prelude::{Error, Result};
use napi_derive::napi;

use super::{JsProject, js, json};
use crate::edit::{Editing, Op};

/// The buffers a host opened on a project's sources (`edit::Editing`).
#[napi(js_name = "Editor")]
pub struct JsEditor {
    pub(super) editing: Editing,
}

/// A group number from JavaScript: a whole number from 0 up.
pub(super) fn group(group: Option<f64>) -> Result<Option<u64>> {
    group
        .map(|g| {
            if g.fract() == 0.0 && (0.0..9_007_199_254_740_992.0).contains(&g) {
                Ok(g as u64)
            } else {
                Err(Error::from_reason(format!("`{g}` is not a group number")))
            }
        })
        .transpose()
}

#[napi]
impl JsEditor {
    /// An editor with no buffers.
    #[napi(constructor)]
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            editing: Editing::new(),
        }
    }

    /// Opens a buffer on a source of the project; answers its state.
    #[napi]
    pub fn open(&mut self, project: &JsProject, path: String) -> Result<serde_json::Value> {
        json(&self.editing.open(&project.host, &path).map_err(js)?)
    }

    /// Closes a buffer and its history; whether one was open.
    #[napi]
    pub fn close(&mut self, path: String) -> bool {
        self.editing.close(&path)
    }

    /// The text of an open buffer.
    #[napi]
    pub fn text(&self, path: String) -> Result<String> {
        self.editing.text(&path).map_err(js)
    }

    /// The state of an open buffer.
    #[napi]
    pub fn state(&self, path: String) -> Result<serde_json::Value> {
        json(&self.editing.state(&path).map_err(js)?)
    }

    /// Records that the host saved the buffer to its file.
    #[napi]
    pub fn saved(&mut self, path: String) -> Result<serde_json::Value> {
        json(&self.editing.saved(&path).map_err(js)?)
    }

    /// Runs operations as one transaction, merged into the last step of
    /// the same `group` if one is given; answers the editing event.
    #[napi]
    pub fn transact(
        &mut self,
        project: &mut JsProject,
        path: String,
        label: String,
        ops: serde_json::Value,
        group: Option<f64>,
    ) -> Result<serde_json::Value> {
        let ops: Vec<Op> =
            serde_json::from_value(ops).map_err(|e| Error::from_reason(e.to_string()))?;
        let event = self
            .editing
            .transact(&mut project.host, &path, &label, self::group(group)?, &ops)
            .map_err(js)?;
        json(&event)
    }

    /// The markup of the bytes `start`..`end` of a buffer, of which the
    /// pages show the ranges `shown` (`{start, end}` each): `{lines, names}`
    /// for the operation `insertMarkup`, or null where it is plain text.
    #[napi]
    pub fn copy_markup(
        &self,
        project: &JsProject,
        path: String,
        start: u32,
        end: u32,
        shown: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let shown: Vec<std::ops::Range<usize>> =
            serde_json::from_value(shown).map_err(|e| Error::from_reason(e.to_string()))?;
        let range = start as usize..end as usize;
        json(
            &self
                .editing
                .copy_markup(&project.host, &path, range, &shown)
                .map_err(js)?,
        )
    }

    /// Undoes the last step of a buffer; answers the editing event.
    #[napi]
    pub fn undo(&mut self, project: &mut JsProject, path: String) -> Result<serde_json::Value> {
        json(&self.editing.undo(&mut project.host, &path).map_err(js)?)
    }

    /// Starts or updates an input method's composition: `text` in place of
    /// the bytes `start`..`end` of the text before the composition began,
    /// outside the history; answers the editing event.
    #[napi]
    pub fn compose(
        &mut self,
        project: &mut JsProject,
        path: String,
        start: u32,
        end: u32,
        text: String,
    ) -> Result<serde_json::Value> {
        let range = start as usize..end as usize;
        json(
            &self
                .editing
                .compose(&mut project.host, &path, range, &text)
                .map_err(js)?,
        )
    }

    /// Ends the composition: committed as one transaction (merged into the
    /// last step of `group`, if given) or, without `commit`, taken back;
    /// answers the editing event.
    #[napi]
    pub fn end_composition(
        &mut self,
        project: &mut JsProject,
        path: String,
        label: String,
        commit: bool,
        group: Option<f64>,
    ) -> Result<serde_json::Value> {
        let event = self
            .editing
            .end_composition(
                &mut project.host,
                &path,
                &label,
                self::group(group)?,
                commit,
            )
            .map_err(js)?;
        json(&event)
    }

    /// Redoes the last undone step of a buffer; answers the editing event.
    #[napi]
    pub fn redo(&mut self, project: &mut JsProject, path: String) -> Result<serde_json::Value> {
        json(&self.editing.redo(&mut project.host, &path).map_err(js)?)
    }
}
