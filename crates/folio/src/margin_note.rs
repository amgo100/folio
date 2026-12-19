//! Margin notes on the page (SPEC §7.6, §12.4, "Editing objects"; #150):
//! a click in a page's margin column adds a sidenote anchored at the end
//! of the body line beside it, and a sidenote or margin figure dragged
//! onto the body is anchored again where its handle is dropped.
//!
//! Both answer places in source: [`add_place`] the byte a new note's call
//! is inserted at, [`move_place`] the byte a note's call moves to. The
//! anchor is the caret stop nearest the pointer among the body's lines
//! ([`CaretMap::hit_within`]), so a note is only ever anchored in text
//! written as it is shown.

use std::ops::Range;

use ecow::EcoString;
use folio_component::{Point, Rect};

use crate::caret::CaretMap;
use crate::diag::Files;
use crate::float_drag::{self, Frame};
use crate::handles::Handles;

/// The elements a margin note's handle drags: sidenotes and margin
/// figures (SPEC §7.6).
pub const NOTES: &[&str] = &["sidenote", "marginfigure"];

/// Why a note cannot be added or anchored where asked.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoteError {
    /// The point is not in the page's margin column, or the page has none.
    NotInMargin,
    /// The page shows no body text to anchor a note at.
    NoAnchor,
    /// The element is not a sidenote or margin figure written in a file.
    NotANote,
    /// The anchor is in another file than the note's call.
    OtherFile,
    /// The anchor is inside the note itself.
    InsideItself,
}

impl std::fmt::Display for NoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotInMargin => "the point is not in a margin column",
            Self::NoAnchor => "no body text there to anchor a note at",
            Self::NotANote => "the element is not a sidenote or margin figure written in a file",
            Self::OtherFile => "a note is anchored in the file its call is written in",
            Self::InsideItself => "a note cannot be anchored inside itself",
        })
    }
}

impl std::error::Error for NoteError {}

/// Where a click at `point` of page `page` in its margin column adds a
/// note: the file and byte at the end of the body line nearest the point
/// down the page, where the note's call is inserted.
pub fn add_place(
    caret: &CaretMap,
    frame: &Frame,
    page: usize,
    point: Point,
) -> Result<(EcoString, usize), NoteError> {
    let margin = frame.margin.ok_or(NoteError::NotInMargin)?;
    if !contains(margin, point) {
        return Err(NoteError::NotInMargin);
    }
    let end = Point::new(frame.body.origin.x + frame.body.size.width, point.y);
    let stop = caret
        .hit_within(page, end, frame.body)
        .ok_or(NoteError::NoAnchor)?;
    let found = caret.stop(stop).ok_or(NoteError::NoAnchor)?;
    let path = caret.path(found).ok_or(NoteError::NoAnchor)?;
    Ok((path.into(), found.offset))
}

/// The caret stop a note dropped at `point` of page `page` is anchored
/// at: the nearest among the body's lines.
pub fn anchor_near(caret: &CaretMap, frame: &Frame, page: usize, point: Point) -> Option<usize> {
    caret.hit_within(page, point, frame.body)
}

/// Where the note `element` (by its index among `handles`' elements)
/// moves when dropped at `point` of page `page`: the file its call is
/// written in, the call's bytes, and the byte it moves to.
pub fn move_place(
    files: &dyn Files,
    handles: &Handles,
    caret: &CaretMap,
    frame: &Frame,
    element: usize,
    page: usize,
    point: Point,
) -> Result<(EcoString, Range<usize>, usize), NoteError> {
    if element >= handles.len() || !NOTES.contains(&handles.name(element)) {
        return Err(NoteError::NotANote);
    }
    let (path, range) = float_drag::written(files, handles, element).ok_or(NoteError::NotANote)?;
    let stop = anchor_near(caret, frame, page, point).ok_or(NoteError::NoAnchor)?;
    let found = caret.stop(stop).ok_or(NoteError::NoAnchor)?;
    if caret.path(found) != Some(path.as_str()) {
        return Err(NoteError::OtherFile);
    }
    let to = found.offset;
    // The call's range leaves out the `#` before it.
    let call = range.start.saturating_sub(1)..range.end;
    if call.start < to && to < call.end {
        return Err(NoteError::InsideItself);
    }
    Ok((path, range, to))
}

fn contains(rect: Rect, point: Point) -> bool {
    rect.origin.x <= point.x
        && point.x <= rect.origin.x + rect.size.width
        && rect.origin.y <= point.y
        && point.y <= rect.origin.y + rect.size.height
}
