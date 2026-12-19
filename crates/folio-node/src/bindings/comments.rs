//! Comments on documents (`crate::comments`, SPEC §12.5) as calls on a
//! `Project`: `comments`, `commentEdits` and `exportComments`, and
//! `Pages.find`, the parts of pages that show a comment's bytes.
//!
//! Comments are remarks in the sources (`/*? … */`); a host changes them
//! by applying `commentEdits`' edits through its `Editor`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::pages::JsPages;
use super::{JsProject, js, json};
use crate::comments::HostChange;

#[napi]
impl JsProject {
    /// The comments in a source, in the order of their remarks: `{ id,
    /// author, created, text, resolved, start, end, quote, replies }`,
    /// `start` and `end` the bytes of the source they are on. Ids last
    /// until the next edit of the source.
    #[napi]
    pub fn comments(&self, path: String) -> Result<serde_json::Value> {
        json(&self.host.comments(&path).map_err(js)?)
    }

    /// The text edits `{ start, end, text }[]`, latest first, that make a
    /// change to a source's comments: `{ kind: "add", start, end, author,
    /// created?, text }`, `{ kind: "reply", to, author, created?, text }`,
    /// `{ kind: "resolve", id, resolved }`, `{ kind: "edit", id, text }`
    /// or `{ kind: "remove", id }`. Changes nothing: the host applies them
    /// through its editor.
    #[napi]
    pub fn comment_edits(
        &self,
        path: String,
        change: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let change: HostChange = serde_json::from_value(change)
            .map_err(|e| napi::Error::from_reason(format!("the change is not valid: {e}")))?;
        json(&self.host.comment_edits(&path, change).map_err(js)?)
    }

    /// Whether DOCX builds write the remarks in the sources as Word
    /// comments; none do until a host asks.
    #[napi]
    pub fn export_comments(&mut self, on: bool) {
        self.host.export_comments(on);
    }
}

#[napi]
impl JsPages {
    /// The parts of the pages that show bytes `start..end` of the source
    /// at `path`, in page order: `[{ page, x, y, width, height, glyphs }]`
    /// in points from the page's top-left corner, `glyphs` false for the
    /// box of an element that holds them. Where a viewer draws a comment.
    #[napi]
    pub fn find(&self, path: String, start: u32, end: u32) -> Result<serde_json::Value> {
        json(&self.pages().find(&path, start as usize, end as usize))
    }
}
