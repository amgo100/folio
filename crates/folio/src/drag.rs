//! Dropping a dragged block (SPEC §12.4, "Page view"; #150): the snap
//! target a block's handle was dropped on ([`Handles::snap_targets`]) as
//! the place in source the block's lines move to, which
//! `folio_edit::Transaction::move_blocks` makes.
//!
//! A snap target names the block the dragged one goes before, a sibling
//! of it, or their parent, after whose last block it goes. A list's
//! element (`list`, `enum`) moves with all its items and a section with
//! its heading's body; a block is found in source by the node it was made
//! from.

use ecow::EcoString;
use folio_syntax::{FileId, Span};

use crate::diag::Files;
use crate::handles::Handles;

/// Where a drop moves a block in source: the blocks from the one at
/// `first` through the one at `last` go before the block at `to`, or
/// after it with `after`. All are byte offsets of the file at `path`,
/// where each block's text starts.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct DropPlace {
    /// The project path of the file.
    pub path: EcoString,
    /// The start of the first block moved.
    pub first: usize,
    /// The start of the last block moved.
    pub last: usize,
    /// The start of the block they go before or after.
    pub to: usize,
    /// Whether they go after it.
    pub after: bool,
}

/// The place in source a drop of `dragged` on the snap target naming
/// `target` moves it to; `None` where the target is no sibling or parent
/// of it, where either is not written in source (made by a loop or a
/// function, say) or where they are in different files.
pub fn drop_place(
    files: &dyn Files,
    handles: &Handles,
    dragged: usize,
    target: usize,
) -> Option<DropPlace> {
    if dragged >= handles.len() || target >= handles.len() || dragged == target {
        return None;
    }
    let parent = handles.parent(dragged)?;
    let (first, last) = extent(files, handles, dragged)?;
    let (to, after) = if handles.parent(target) == Some(parent) {
        (extent(files, handles, target)?.0, false)
    } else if target == parent {
        let last_child = *handles
            .children(parent)
            .iter()
            .rev()
            .find(|&&c| c != dragged)?;
        (extent(files, handles, last_child)?.1, true)
    } else {
        return None;
    };
    if first.0 != to.0 || last.0 != to.0 {
        return None;
    }
    Some(DropPlace {
        path: files.path(to.0)?,
        first: first.1,
        last: last.1,
        to: to.1,
        after,
    })
}

/// A place in a file: the file and a byte offset.
type Place = (FileId, usize);

/// Where an element's first and last blocks start: its own node's; a
/// list's first and last items'; or a section's heading and the last
/// block of its body, which runs on to the next heading of its level.
fn extent(files: &dyn Files, handles: &Handles, element: usize) -> Option<(Place, Place)> {
    let children = handles.children(element);
    let last = |files, handles| match children.last() {
        Some(&child) => Some(extent(files, handles, child)?.1),
        None => None,
    };
    match handles.name(element) {
        "list" | "enum" | "terms" if !children.is_empty() => {
            let first = start(files, handles.span(children[0]))?;
            Some((first, last(files, handles)?))
        }
        "section" if !children.is_empty() => {
            let first = start(files, handles.span(element))?;
            Some((first, last(files, handles)?))
        }
        _ => {
            let at = start(files, handles.span(element))?;
            Some((at, at))
        }
    }
}

/// Where the node a span names starts, in its file; `None` where it
/// stands in the body of a loop or a function, which may make it more than
/// once, so that moving its lines would move every element it makes.
fn start(files: &dyn Files, span: Span) -> Option<Place> {
    let id = span.id()?;
    let source = files.source(id)?;
    let node = source.find(span)?;
    if crate::promote::is_repeated(&node) {
        return None;
    }
    Some((id, node.offset()))
}
