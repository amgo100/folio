//! Comments on documents (`crate::comments`, SPEC §12.5) as calls on a
//! `Project` with the store that keeps them: `comments`, `addComment`,
//! `replyComment`, `resolveComment`, `editComment`, `removeComment`,
//! `followComments`, `reanchorComments` and `exportComments`, and
//! `Pages.find`, the parts of pages that show a comment's bytes.
//!
//! The store is the one the project was opened from (`Project.open`), as
//! `Project.save` takes it; the comments are its hidden files
//! `.folio/comments/<path>.toml`, which no build reads.

use napi::bindgen_prelude::{Object, Result};
use napi_derive::napi;

use super::pages::JsPages;
use super::store::JsStore;
use super::{JsProject, js, json};
use crate::comments::{HostReplacement, NewNote};

fn parse<T: serde::de::DeserializeOwned>(value: serde_json::Value, what: &str) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|e| napi::Error::from_reason(format!("{what} is not valid: {e}")))
}

#[napi]
impl JsProject {
    /// The comments on a source, in the order of their anchors: `{ id,
    /// author, created, text, resolved, start, end, quote, placement,
    /// replies }`, `start` and `end` the bytes of the source they are on
    /// now and `placement` `exact`, `moved` or `detached` (found nowhere,
    /// shown apart).
    #[napi]
    pub fn comments(&self, store: Object<'_>, path: String) -> Result<serde_json::Value> {
        let store = JsStore { object: &store };
        json(&self.host.comments(&store, &path).map_err(js)?)
    }

    /// Adds a comment `{ id, author, created?, text }` on bytes
    /// `start..end` of a source (equal for a place), and answers it as
    /// `comments` lists it. Throws where the id is taken.
    #[napi]
    pub fn add_comment(
        &mut self,
        store: Object<'_>,
        path: String,
        start: u32,
        end: u32,
        comment: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let mut store = JsStore { object: &store };
        let new: NewNote = parse(comment, "the comment")?;
        let added = self
            .host
            .add_comment(&mut store, &path, start as usize, end as usize, new)
            .map_err(js)?;
        json(&added)
    }

    /// Adds a reply `{ id, author, created?, text }` to the comment `to`.
    #[napi]
    pub fn reply_comment(
        &mut self,
        store: Object<'_>,
        path: String,
        to: String,
        reply: serde_json::Value,
    ) -> Result<()> {
        let mut store = JsStore { object: &store };
        let new: NewNote = parse(reply, "the reply")?;
        self.host
            .reply_comment(&mut store, &path, &to, new)
            .map_err(js)
    }

    /// Marks a comment resolved, or open again.
    #[napi]
    pub fn resolve_comment(
        &mut self,
        store: Object<'_>,
        path: String,
        id: String,
        resolved: bool,
    ) -> Result<()> {
        let mut store = JsStore { object: &store };
        self.host
            .resolve_comment(&mut store, &path, &id, resolved)
            .map_err(js)
    }

    /// Replaces the text of a comment or reply.
    #[napi]
    pub fn edit_comment(
        &mut self,
        store: Object<'_>,
        path: String,
        id: String,
        text: String,
    ) -> Result<()> {
        let mut store = JsStore { object: &store };
        self.host
            .edit_comment(&mut store, &path, &id, &text)
            .map_err(js)
    }

    /// Removes a comment with its replies, or one reply; whether there was
    /// one.
    #[napi]
    pub fn remove_comment(&mut self, store: Object<'_>, path: String, id: String) -> Result<bool> {
        let mut store = JsStore { object: &store };
        self.host.remove_comment(&mut store, &path, &id).map_err(js)
    }

    /// Moves the anchors of a source's comments through an editing
    /// event's `changes` (`Editor.transact`, `undo`, `redo`), once the
    /// project has the text after them.
    #[napi]
    pub fn follow_comments(
        &mut self,
        store: Object<'_>,
        path: String,
        changes: serde_json::Value,
    ) -> Result<()> {
        let mut store = JsStore { object: &store };
        let changes: Vec<Vec<HostReplacement>> = parse(changes, "the changes")?;
        self.host
            .follow_comments(&mut store, &path, changes)
            .map_err(js)
    }

    /// Finds a source's comments again after it changed outside the
    /// editor (a reload, a merge): `[{ id, placement }]`, those that moved
    /// saved where they were found.
    #[napi]
    pub fn reanchor_comments(
        &mut self,
        store: Object<'_>,
        path: String,
    ) -> Result<serde_json::Value> {
        let mut store = JsStore { object: &store };
        json(&self.host.reanchor_comments(&mut store, &path).map_err(js)?)
    }

    /// Has DOCX builds write the store's comments as Word comments, or,
    /// with `null`, none (the default). Answers the comment files it could
    /// not read, each with why; their comments are left out.
    #[napi]
    pub fn export_comments(&mut self, store: Option<Object<'_>>) -> Result<Vec<String>> {
        match store {
            Some(store) => {
                let mut store = JsStore { object: &store };
                self.host.export_comments(Some(&mut store)).map_err(js)
            }
            None => self.host.export_comments(None).map_err(js),
        }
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
