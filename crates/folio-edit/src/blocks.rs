//! Moving blocks, as dragging a block's handle on the page does (SPEC
//! §12.4, "Page view"; #150): whole lines of markup taken from one place
//! and set before or after another block of the same body, at its
//! indentation, with the blank line or line break between blocks that
//! markup needs there.

use std::ops::Range;

use ecow::EcoString;
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, Side, SyntaxKind, SyntaxNode};

use crate::EditError;
use crate::markup::{BlockKind, block_at};
use crate::patch::check_range;
use crate::transaction::{Transaction, ancestors};

/// The lines a block stands on.
#[derive(Debug, Clone)]
struct Lines {
    /// The start of its first line.
    start: usize,
    /// Where its text starts, after the first line's indentation.
    first: usize,
    /// The end of its last line, before the line break.
    end: usize,
    /// Whether it is a list or enum item, which items follow with a line
    /// break alone.
    item: bool,
}

impl Transaction<'_> {
    /// Moves the blocks from the one that starts at `first` through the
    /// one that starts at `last` (the same offset for one block) before
    /// the block that starts at `to`, or after it with `after`, as a drop
    /// of a dragged block's handle does. A block is a paragraph, a heading,
    /// a list or enum item with the items nested in it, or a call of an
    /// element (`#question[..]`), a display equation or a raw block written
    /// on lines of its own; each offset is where its text starts, its
    /// marker, its call's `#` or name, or its opening `$` or backticks.
    ///
    /// The lines move whole, indented as the target's first line is; a
    /// blank line separates them from the target, or a line break alone
    /// between items. The blank lines that followed them where they were
    /// go too. Fails with [`EditError::NotABlock`] where an offset is not
    /// at a block that stands on lines of its own, and
    /// [`EditError::MoveInsideItself`] where the target is among the
    /// blocks moved or inside them.
    pub fn move_blocks(
        &mut self,
        first: usize,
        last: usize,
        to: usize,
        after: bool,
    ) -> Result<(), EditError> {
        for at in [first, last, to] {
            check_range(self.text(), &(at..at))?;
        }
        let text = self.text();
        let root = LinkedNode::new(self.source().root());
        let from = lines(&root, text, first)?;
        let till = if last == first {
            from.clone()
        } else {
            lines(&root, text, last)?
        };
        let target = lines(&root, text, to)?;
        // The last block is the first or a later one of the same body,
        // not one nested in another (a list item's child, say).
        if last != first
            && (till.start < from.end || till.first - till.start != from.first - from.start)
        {
            return Err(EditError::NotABlock(last));
        }
        let moved = from.start..till.end;
        if target.start < moved.end && moved.start < target.end {
            return Err(EditError::MoveInsideItself);
        }
        let indent = |l: &Lines| l.first - l.start;
        let (from_indent, to_indent) = (indent(&from), indent(&target));
        // The lines moved, indented as the target is.
        let mut body = String::new();
        for (i, line) in text[moved.clone()].split('\n').enumerate() {
            if i > 0 {
                body.push('\n');
            }
            let spaces = line.len() - line.trim_start_matches(' ').len();
            if line.trim().is_empty() {
                continue;
            }
            if spaces < from_indent && i > 0 {
                return Err(EditError::Unbalanced);
            }
            body.push_str(&" ".repeat(to_indent));
            body.push_str(&line[from_indent.min(spaces)..]);
        }
        let separator = if from.item && till.item && target.item {
            "\n"
        } else {
            "\n\n"
        };
        // What goes from where they were: their lines and the blank lines
        // after them, or, where nothing follows them in their body, the
        // line break and blank lines before them.
        let rest = &text[moved.end..];
        let gap = rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r']).len();
        let follows = moved.end + gap;
        let at_end = follows == text.len()
            || text[follows..].starts_with(']')
            || !continues(&root, text, follows)
            // The last item of a list: the blank line after it parts the
            // list from the next block, so the line break before it goes.
            // (unless the list opens its body: then what follows moves up).
            || (till.item
                && !opens_body(text, moved.start)
                && !lines(&root, text, follows).is_ok_and(|l| l.item));
        let removed = if at_end {
            let before = text[..moved.start]
                .trim_end_matches([' ', '\t', '\n', '\r'])
                .len();
            before..moved.end
        } else {
            moved.start..follows - indent_before(text, follows)
        };
        let mut edits = Edits::new();
        let inserted: EcoString;
        let place;
        if after {
            place = target.end;
            inserted = format!("{separator}{body}").into();
        } else {
            place = target.start;
            inserted = format!("{body}{separator}").into();
        }
        if removed.start < place && place < removed.end {
            return Err(EditError::MoveInsideItself);
        }
        edits.delete(removed);
        edits.insert(place, inserted);
        self.edit_checked(edits).map(|_| ())
    }
}

/// The source a block that `move_blocks` would move spans, from where its
/// text starts at `at` to the end of its last line's text: what a host
/// checks a drop against before it offers one.
pub fn block_span(root: &SyntaxNode, text: &str, at: usize) -> Result<Range<usize>, EditError> {
    check_range(text, &(at..at))?;
    let lines = lines(&LinkedNode::new(root), text, at)?;
    Ok(lines.first..lines.end)
}

/// Whether what starts at an offset is another block of the same body,
/// not the closing bracket or code that ends it.
fn continues(root: &LinkedNode<'_>, text: &str, at: usize) -> bool {
    lines(root, text, at).is_ok()
}

/// The spaces before an offset on its line.
fn indent_before(text: &str, at: usize) -> usize {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[start..at];
    if before.bytes().all(|b| b == b' ' || b == b'\t') {
        before.len()
    } else {
        0
    }
}

/// The lines of the block whose text starts at an offset.
fn lines(root: &LinkedNode<'_>, text: &str, at: usize) -> Result<Lines, EditError> {
    let line_start = |p: usize| text[..p].rfind('\n').map_or(0, |i| i + 1);
    let only_spaces = |r: Range<usize>| text[r].bytes().all(|b| b == b' ');
    // A call, a display equation or a raw block written on lines of its
    // own; one that text follows on its line starts a paragraph.
    let mut from = at;
    if let Some((first, node)) = standalone(root, at) {
        // A paragraph that opens with it starts at its `#`.
        from = first;
        let start = line_start(first);
        let mut end = node.range().end;
        let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
        // A label written after the call on its line is the call's, and
        // moves with it (`] <q:ball>`).
        let rest = &text[end..line_end];
        let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        if let Some(label) = root
            .leaf_at(end + spaces, Side::After)
            .filter(|leaf| leaf.kind() == SyntaxKind::Label && leaf.offset() == end + spaces)
        {
            end = label.range().end;
        }
        if !only_spaces(start..first) {
            return Err(EditError::NotABlock(at));
        }
        if text[end..line_end].trim().is_empty() {
            return Ok(Lines {
                start,
                first,
                end,
                item: false,
            });
        }
    }
    let block = block_at(root, text, from).map_err(|_| EditError::NotABlock(at))?;
    if block.range.start != from {
        return Err(EditError::NotABlock(at));
    }
    let start = line_start(block.range.start);
    if !only_spaces(start..block.range.start) {
        return Err(EditError::NotABlock(at));
    }
    // A paragraph's range ends with its text; a heading's or an item's
    // with its node, its nested items included.
    let end = block.range.end;
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    if !text[end..line_end].trim().is_empty() {
        return Err(EditError::NotABlock(at));
    }
    Ok(Lines {
        start,
        first: block.range.start,
        end,
        item: matches!(block.kind, BlockKind::List | BlockKind::Enum),
    })
}

/// The call (from its `#`), display equation or raw block that starts at
/// an offset directly in markup, with where its text starts.
fn standalone<'a>(root: &LinkedNode<'a>, at: usize) -> Option<(usize, LinkedNode<'a>)> {
    let leaf = root.leaf_at(at, Side::After)?;
    let call = if leaf.kind() == SyntaxKind::Hash {
        leaf.next_sibling()
            .filter(|n| n.kind() == SyntaxKind::FuncCall)
    } else {
        ancestors(leaf.clone())
            .find(|n| n.kind() == SyntaxKind::FuncCall)
            .filter(|n| n.offset() == at)
    };
    if let Some(call) = call {
        let in_markup = call.prev_sibling_kind() == Some(SyntaxKind::Hash)
            && call.parent_kind() == Some(SyntaxKind::Markup);
        return in_markup.then(|| (call.offset() - 1, call));
    }
    ancestors(leaf)
        .find(|n| {
            matches!(
                n.kind(),
                SyntaxKind::Equation | SyntaxKind::TexEquation | SyntaxKind::Raw
            ) && n.offset() == at
                && n.parent_kind() == Some(SyntaxKind::Markup)
        })
        .map(|n| (at, n))
}

/// Whether nothing but spaces stands before an offset in its body: the
/// file's start, or an opening bracket.
fn opens_body(text: &str, at: usize) -> bool {
    let before = text[..at].trim_end_matches([' ', '\t', '\n', '\r']);
    before.is_empty() || before.ends_with('[')
}
