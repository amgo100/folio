//! Margin notes on the page for an editor (SPEC §7.6, §12.4; #150): the
//! margin column of each page, the note a click there adds, the anchor a
//! dragged note would take, and the move a drop makes
//! (`folio::margin_note`), each answered as operations the editor makes
//! as one transaction.

use folio::inspect::BodyShape;
use folio::margin_note::{self, NewNote, NoteError};
use folio_component::ElementKind;
use folio_component::{Abs, Point};
use serde_json::{Value, json};

use crate::drag::Drop;
use crate::host::{Host, HostError, HostResult};
use crate::pages::EditPages;

/// The built-in notes a click in the margin adds; a note a component or
/// the project declares is added by the name a call writes (#1614).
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

    /// The margin notes on the pages (sidenotes, margin figures and the
    /// notes a component or the project declares), each by its instance as
    /// an overlay's marks name it, `"node:instance"` in decimal, without
    /// the declared ones a stylesheet sets in the text (#1614).
    pub fn margin_notes(&self) -> Vec<String> {
        let handles = self.handles();
        handles
            .margin_notes()
            .map(|i| {
                let at = handles.location(i);
                format!("{}:{}", at.source.0, at.instance)
            })
            .collect()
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
        let caret = pages.caret_map(page)?;
        let point = Point::new(Abs::pt(x), Abs::pt(y));
        let stop = match element {
            Some(element) => {
                let world = self.world();
                margin_note::move_place(world, pages.handles(), caret, frame, element, page, point)
                    .ok()?
                    .stop
            }
            None => {
                margin_note::anchor(self.world(), pages.handles(), caret, frame, page, point)?.0
            }
        };
        let at = caret.caret(stop)?;
        Some(json!({
            "x": at.pos.x.to_pt(),
            "y": at.pos.y.to_pt(),
            "height": at.height.to_pt(),
        }))
    }

    /// The note a click at (`x`, `y`) points of page `page`'s margin
    /// column adds: an empty `kind` (`sidenote`, `marginfigure`, or a
    /// note a component or the project declares, by the name a call
    /// writes) anchored at the end of the body line beside the click, as
    /// `{ path, ops }` with one `insertElement`. `None` where the click is
    /// not in a margin column or no body text a call of the note can
    /// follow is on the page (a note the project declares is named only
    /// after its declaration or an import of it). Pages of an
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
        let in_project = if ADDED.contains(&kind) {
            false
        } else if let Some(in_project) = self.declares_margin_note(kind) {
            in_project
        } else {
            return Err(HostError(format!(
                "a margin note is a sidenote, a marginfigure or an element of kind `note` \
                 the project can insert empty, not `{kind}`"
            )));
        };
        let (Some(frame), Some(caret)) = (pages.frames().get(page), pages.caret_map(page)) else {
            return Ok(None);
        };
        let point = Point::new(Abs::pt(x), Abs::pt(y));
        match margin_note::add_place(
            self.world(),
            pages.handles(),
            caret,
            frame,
            page,
            point,
            NewNote {
                callee: kind,
                in_project,
            },
        ) {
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
    /// `editSource` operations, the last place of the file first, that take
    /// out its call (and a label after it), write it at the end of the body
    /// line nearest the point, and keep the markup beside both places what
    /// it was (`*bold*#sidenote[..]word` leaves `#strong[bold]word`). `None`
    /// where no body text is there; throws where the element is not a
    /// sidenote or margin figure written in a file, the anchor is in another
    /// file or inside the note, or the pages are of an earlier revision.
    pub fn move_note(
        &self,
        pages: &EditPages,
        element: usize,
        page: usize,
        x: f64,
        y: f64,
    ) -> HostResult<Option<Drop>> {
        self.current(pages)?;
        let (Some(frame), Some(caret)) = (pages.frames().get(page), pages.caret_map(page)) else {
            return Ok(None);
        };
        let point = Point::new(Abs::pt(x), Abs::pt(y));
        let found = margin_note::move_place(
            self.world(),
            pages.handles(),
            caret,
            frame,
            element,
            page,
            point,
        );
        let found = match found {
            Ok(found) => found,
            // Where it stands already, there is nothing to move.
            Err(NoteError::NoAnchor | NoteError::InsideItself) => return Ok(None),
            Err(other) => return Err(HostError(other.to_string())),
        };
        // From the last back, so that each names bytes of the pages' text.
        let ops: Vec<Value> = found
            .edits
            .iter()
            .rev()
            .map(|edit| {
                let range = json!({ "start": edit.range.start, "end": edit.range.end });
                json!({ "op": "editSource", "range": range, "text": edit.text })
            })
            .collect();
        Ok(Some(Drop {
            path: found.path.into(),
            ops: ops.into(),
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

impl Host {
    /// Whether `name`, as a call writes it, is a note other than the
    /// footnote that the project can insert empty: one a component or the
    /// project declares, with no field a call must give and a body
    /// (#1614); and if so, whether the project's own content files declare
    /// it.
    fn declares_margin_note(&self, name: &str) -> Option<bool> {
        // Written empty, as `#hint[]`: so with no field it must give and a
        // body of content.
        folio::inspect::insertable(self.world())
            .iter()
            .find(|e| {
                e.name == name
                    && e.kind == ElementKind::Note
                    && e.name != "footnote"
                    && e.required.is_empty()
                    && matches!(e.body, BodyShape::Inline | BodyShape::Blocks)
            })
            .map(|e| e.detail == "this project")
    }
}
