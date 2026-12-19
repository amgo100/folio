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
use folio_syntax::{FileId, Span, SyntaxKind};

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
    let others = || {
        handles
            .children(parent)
            .iter()
            .copied()
            .filter(|&c| c != dragged)
    };
    let section = |e: usize| is_section(files, handles, e);
    // A section written as a heading runs on to the next heading: a block
    // dropped where it would join a section, or a section dropped where a
    // block would join it, is no move of that block alone.
    let (to, after) = if handles.parent(target) == Some(parent) {
        let before = others().take_while(|&c| c != target).last();
        if section(dragged) && !section(target) || !section(dragged) && before.is_some_and(section)
        {
            return None;
        }
        (first_block(files, handles, target)?, false)
    } else if target == parent {
        let last_child = others().next_back()?;
        if !section(dragged) && section(last_child) {
            return None;
        }
        (extent(files, handles, last_child)?.1, true)
    } else {
        return None;
    };
    // Lists of one kind that come to stand next to each other, with only
    // blank lines between them, are one list in markup.
    if joins_lists(handles, parent, dragged, target, after) {
        return None;
    }
    if first.0 != to.0 || last.0 != to.0 {
        return None;
    }
    // Within one body: a block moved into or out of a variant's or a
    // condition's content would change which builds show it.
    let within = body(files, to)?;
    if body(files, first)? != within || body(files, last)? != within {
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

/// Whether moving `dragged` before `target`, or last with `after`, sets two
/// lists of one kind next to each other among `parent`'s blocks, where
/// they were not.
fn joins_lists(
    handles: &Handles,
    parent: usize,
    dragged: usize,
    target: usize,
    after: bool,
) -> bool {
    let kind = |e: usize| match handles.name(e) {
        name @ ("list" | "enum") => Some(name),
        _ => None,
    };
    let adjacent = |order: &[usize]| -> Vec<(usize, usize)> {
        order
            .windows(2)
            .filter(|w| kind(w[0]).is_some() && kind(w[0]) == kind(w[1]))
            .map(|w| (w[0], w[1]))
            .collect()
    };
    let children = handles.children(parent);
    let mut order: Vec<usize> = children.iter().copied().filter(|&c| c != dragged).collect();
    let at = if after {
        order.len()
    } else {
        order
            .iter()
            .position(|&c| c == target)
            .unwrap_or(order.len())
    };
    order.insert(at, dragged);
    let before = adjacent(children);
    adjacent(&order).iter().any(|pair| !before.contains(pair))
}

/// A place in a file: the file and a byte offset.
type Place = (FileId, usize);

/// Where an element's first and last blocks start: its own node's; a
/// list's first and last items'; or a section's heading and the last
/// block of its body, which runs on to the next heading of its level. A
/// term list or its items, which a move does not take, have none.
fn extent(files: &dyn Files, handles: &Handles, element: usize) -> Option<(Place, Place)> {
    let children = handles.children(element);
    let last = |files, handles| match children.last() {
        Some(&child) => Some(extent(files, handles, child)?.1),
        None => None,
    };
    match handles.name(element) {
        "terms" | "terms-item" => None,
        "list" | "enum" if !children.is_empty() => {
            let first = start(files, handles.span(children[0]))?;
            Some((first, last(files, handles)?))
        }
        _ if is_section(files, handles, element) && !children.is_empty() => {
            let first = start(files, handles.span(element))?;
            let last = last(files, handles)?;
            // Only where nothing the page leaves out, such as another
            // variant's content, stands after its last block shown.
            (section_end(files, handles.span(element))? == block_end(files, last)?)
                .then_some((first, last))
        }
        _ => {
            let at = start(files, handles.span(element))?;
            Some((at, at))
        }
    }
}

/// The markup body that holds the block starting at a place.
fn body(files: &dyn Files, (id, at): Place) -> Option<std::ops::Range<usize>> {
    let source = files.source(id)?;
    let root = folio_syntax::LinkedNode::new(source.root());
    let mut node = root.leaf_at(at, folio_syntax::Side::After)?;
    loop {
        node = node.parent()?.clone();
        if node.kind() == SyntaxKind::Markup {
            return Some(node.range());
        }
    }
}

/// Where an element's first block starts: its own node's, or a list's
/// first item's.
fn first_block(files: &dyn Files, handles: &Handles, element: usize) -> Option<Place> {
    match (handles.name(element), handles.children(element)) {
        ("terms" | "terms-item", _) => None,
        ("list" | "enum", [first, ..]) => start(files, handles.span(*first)),
        _ => start(files, handles.span(element)),
    }
}

/// Where the text of a section that a heading starts ends in source: before
/// the next heading of its level or above, or its body's end.
fn section_end(files: &dyn Files, span: Span) -> Option<usize> {
    let source = files.source(span.id()?)?;
    let heading = source.find(span)?;
    let level = |n: &folio_syntax::LinkedNode<'_>| n.children().next().map(|m| m.len());
    let own = level(&heading)?;
    let mut next = heading.next_sibling();
    let end = loop {
        match next {
            Some(n) if n.kind() == SyntaxKind::Heading && level(&n).is_some_and(|l| l <= own) => {
                break n.offset();
            }
            Some(n) => next = n.next_sibling(),
            None => break heading.parent()?.range().end,
        }
    };
    let text = source.text();
    Some(text[..end].trim_end().len())
}

/// Where the text of the block that starts at a place ends.
fn block_end(files: &dyn Files, (id, at): Place) -> Option<usize> {
    let source = files.source(id)?;
    folio_edit::block_span(source.root(), source.text(), at)
        .ok()
        .map(|r| r.end)
}

/// Whether an element is a section written as a heading, not as a
/// `#section(..)[..]` call, whose body its brackets close.
fn is_section(files: &dyn Files, handles: &Handles, element: usize) -> bool {
    handles.name(element) == "section"
        && node(files, handles.span(element)).is_some_and(|n| n == SyntaxKind::Heading)
}

/// The kind of the node a span names.
fn node(files: &dyn Files, span: Span) -> Option<SyntaxKind> {
    Some(files.source(span.id()?)?.find(span)?.kind())
}

/// Where the node a span names starts, in its file; `None` where it
/// stands in the body of a loop or a function, which may make it more than
/// once, or in content a binding holds, which may be shown
/// anywhere: moving its lines would move what every use shows.
fn start(files: &dyn Files, span: Span) -> Option<Place> {
    let id = span.id()?;
    let source = files.source(id)?;
    let node = source.find(span)?;
    let mut up = node.parent();
    while let Some(n) = up {
        if matches!(
            n.kind(),
            SyntaxKind::ForLoop
                | SyntaxKind::WhileLoop
                | SyntaxKind::Closure
                | SyntaxKind::LetBinding
        ) {
            return None;
        }
        up = n.parent();
    }
    Some((id, node.offset()))
}
