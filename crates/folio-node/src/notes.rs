//! Margin notes on the page for an editor (SPEC §7.6, §12.4; #150): the
//! margin column of each page, the note a click there adds, the anchor a
//! dragged note would take, and the move a drop makes
//! (`folio::margin_note`), each answered as operations the editor makes
//! as one transaction.

use folio::diag::Files;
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
}

impl Host {
    /// Where a note dropped at (`x`, `y`) points of page `page` would be
    /// anchored, as a caret there is drawn: `{ x, y, height }` at the end
    /// of the body line it would follow, or `None` where no body line can
    /// take it or the pages are of an earlier revision. With the note
    /// dragged (`element`, an index among the pages' elements), only
    /// where its drop would move it: `None` where it already stands.
    pub fn note_anchor(
        &self,
        pages: &EditPages,
        element: Option<usize>,
        page: usize,
        x: f64,
        y: f64,
    ) -> Option<Value> {
        self.current(pages).ok()?;
        let frame = pages.frames().get(page)?;
        let caret = pages.caret_map();
        let point = Point::new(Abs::pt(x), Abs::pt(y));
        let stop = match element {
            Some(element) => {
                let world = self.world();
                margin_note::move_place(world, pages.handles(), caret, frame, element, page, point)
                    .ok()?
                    .3
            }
            None => margin_note::anchor(self.world(), caret, frame, page, point)?.0,
        };
        let at = caret.caret(stop)?;
        Some(json!({
            "x": at.pos.x.to_pt(),
            "y": at.pos.y.to_pt(),
            "height": at.height.to_pt(),
        }))
    }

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
        match margin_note::add_place(self.world(), pages.caret_map(), frame, page, point) {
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
    /// an `editSource` that takes out its call (and a label after
    /// it) and one that writes it at the end of the body line nearest
    /// the point. `None` where no body text is there; throws where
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
        let (path, moved, to, _) = match found {
            Ok(found) => found,
            // Where it stands already, or where it would read otherwise,
            // there is nothing to move.
            Err(NoteError::NoAnchor | NoteError::InsideItself | NoteError::ReadsOtherwise) => {
                return Ok(None);
            }
            Err(other) => return Err(HostError(other.to_string())),
        };
        // The call and its label move as one piece: taken out, then put in
        // at the anchor, whose offset the removal shifts where it is after.
        let text = pages
            .handles()
            .span(element)
            .id()
            .and_then(|id| Files::source(self.world(), id))
            .and_then(|s| s.text().get(moved.clone()).map(str::to_owned))
            .ok_or_else(|| HostError("the note's file is not a source".into()))?;
        let at = if to > moved.end { to - moved.len() } else { to };
        Ok(Some(Drop {
            path: path.into(),
            ops: json!([
                { "op": "editSource", "range": { "start": moved.start, "end": moved.end }, "text": "" },
                { "op": "editSource", "range": { "start": at, "end": at }, "text": text },
            ]),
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
