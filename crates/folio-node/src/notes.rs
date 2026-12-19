//! Margin notes on the page for an editor (SPEC §7.6, §12.4; #150): the
//! margin column of each page, the note a click there adds, the anchor a
//! dragged note would take, and the move a drop makes
//! (`folio::margin_note`), each answered as operations the editor makes
//! as one transaction.

use folio::margin_note::{self, NoteError};
use folio_component::{Abs, Point};
use serde_json::{Value, json};

use crate::drag::Drop;
use crate::host::{Host, HostError, HostResult};
use crate::pages::EditPages;

/// The kinds of note a click in the margin adds.
const ADDED: &[&str] = &["sidenote", "marginfigure"];

impl EditPages {
    /// The margin column of page `page`, `{ x, y, width, height }` in
    /// points from its top left, or `None` where its master has none.
    pub fn margin_column(&self, page: usize) -> Option<Value> {
        let rect = self.frames().get(page)?.margin?;
        Some(json!({
            "x": rect.origin.x.to_pt(),
            "y": rect.origin.y.to_pt(),
            "width": rect.size.width.to_pt(),
            "height": rect.size.height.to_pt(),
        }))
    }

    /// Where a note dropped at (`x`, `y`) points of page `page` would be
    /// anchored, as a caret there is drawn: `{ x, y, height }`, or `None`
    /// where the page shows no body text.
    pub fn note_anchor(&self, page: usize, x: f64, y: f64) -> Option<Value> {
        let frame = self.frames().get(page)?;
        let caret = self.caret_map();
        let point = Point::new(Abs::pt(x), Abs::pt(y));
        let stop = margin_note::anchor_near(caret, frame, page, point)?;
        let at = caret.caret(stop)?;
        Some(json!({
            "x": at.pos.x.to_pt(),
            "y": at.pos.y.to_pt(),
            "height": at.height.to_pt(),
        }))
    }
}

impl Host {
    /// The note a click at (`x`, `y`) points of page `page`'s margin
    /// column adds: an empty `kind` (`sidenote` or `marginfigure`)
    /// anchored at the end of the body line beside the click, as
    /// `{ path, ops }` with one `insertElement`. `None` where the click is
    /// not in a margin column or no body text is beside it. Pages of an
    /// earlier revision are refused.
    pub fn add_note(
        &self,
        pages: &EditPages,
        page: usize,
        x: f64,
        y: f64,
        kind: &str,
    ) -> HostResult<Option<Drop>> {
        self.current(pages)?;
        if !ADDED.contains(&kind) {
            return Err(HostError(format!(
                "a margin note is a sidenote or a marginfigure, not `{kind}`"
            )));
        }
        let Some(frame) = pages.frames().get(page) else {
            return Ok(None);
        };
        let point = Point::new(Abs::pt(x), Abs::pt(y));
        match margin_note::add_place(pages.caret_map(), frame, page, point) {
            Ok((path, at)) => Ok(Some(Drop {
                path: path.into(),
                ops: json!([{ "op": "insertElement", "at": at, "callee": kind, "body": "" }]),
            })),
            Err(NoteError::NotInMargin | NoteError::NoAnchor) => Ok(None),
            Err(other) => Err(HostError(other.to_string())),
        }
    }

    /// The move of the note `element` (by its index among the pages'
    /// elements) dropped at (`x`, `y`) points of page `page`: its call
    /// moved to the body text nearest the point, as `{ path, ops }` with
    /// one `moveNode`. `None` where no body text is there; throws where
    /// the element is not a sidenote or margin figure written in a file,
    /// the anchor is in another file or inside the note, or the pages are
    /// of an earlier revision.
    pub fn move_note(
        &self,
        pages: &EditPages,
        element: usize,
        page: usize,
        x: f64,
        y: f64,
    ) -> HostResult<Option<Drop>> {
        self.current(pages)?;
        let Some(frame) = pages.frames().get(page) else {
            return Ok(None);
        };
        let point = Point::new(Abs::pt(x), Abs::pt(y));
        let found = margin_note::move_place(
            self.world(),
            pages.handles(),
            pages.caret_map(),
            frame,
            element,
            page,
            point,
        );
        let (path, _, to) = match found {
            Ok(found) => found,
            Err(NoteError::NoAnchor) => return Ok(None),
            Err(other) => return Err(HostError(other.to_string())),
        };
        let node = self
            .world()
            .node_id(pages.handles().span(element))
            .ok_or_else(|| HostError("the note's call has no node".into()))?;
        Ok(Some(Drop {
            path: path.into(),
            ops: json!([{ "op": "moveNode", "node": node.into_raw().get(), "to": to }]),
        }))
    }

    fn current(&self, pages: &EditPages) -> HostResult<()> {
        if pages.revision != self.revision() {
            return Err(HostError(
                "the pages are of an earlier revision: lay them out again".into(),
            ));
        }
        Ok(())
    }
}
