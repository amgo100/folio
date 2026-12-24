//! Keeping markup what it is when an edit changes what stands beside it
//! (SPEC §12.4, D-2083-1).
//!
//! Some markup reads its neighbours: a `*` or `_` between two letters is a
//! character, not a delimiter, and a reference, a link or a variable goes on
//! into the letters written right after it. Deleting the space in
//! `*bold* word` therefore undid the emphasis and left an error. [`mend`]
//! adds to an edit what keeps the markup beside it as it was:
//!
//! - emphasis whose delimiter would stand inside a word is written as a
//!   call, `#strong[bold]word`;
//! - a `*` or `_` that was a character of a word and would become a
//!   delimiter is escaped, `\*b`;
//! - a reference, link or variable that would take in the letters after it
//!   is put in brackets, `#[@fig]shows`, and a bracket or dot that a call
//!   would take in is escaped, `#strong[bold]\(a)`;
//! - a slash that would open or close a comment is kept apart from the
//!   character that makes it one.

use std::ops::Range;

use ecow::eco_format;
use folio_syntax::fmt::Edits;
use folio_syntax::{
    LinkedNode, Side, SyntaxKind, SyntaxNode, is_id_continue, is_id_start, is_in_word, link_prefix,
};

use crate::transaction::ancestors;

/// The edits with what keeps the markup beside them as it was. Only markup
/// that an edit leaves alone and touches is looked at, not what it writes.
pub(crate) fn mend(text: &str, root: &SyntaxNode, edits: &Edits) -> Edits {
    let mut mender = Mender {
        text,
        root: LinkedNode::new(root),
        edits,
        mended: edits.clone(),
        done: Vec::new(),
    };
    for (i, edit) in edits.iter().enumerate() {
        if let Some((_, Some(at))) = mender.before_through(edit.range.start, i) {
            mender.character(at);
            let end = at + text[at..].chars().next().map_or(0, char::len_utf8);
            mender.tail(end);
        }
        if let Some((_, Some(at))) = mender.after_from(edit.range.end, i + 1) {
            mender.character(at);
        }
    }
    mender.mended
}

struct Mender<'a> {
    text: &'a str,
    root: LinkedNode<'a>,
    edits: &'a Edits,
    mended: Edits,
    /// Where something was mended already.
    done: Vec<usize>,
}

impl Mender<'_> {
    /// The character that stands before a place once the edits are made,
    /// with where it was unless an edit writes it.
    fn before(&self, at: usize) -> Option<(char, Option<usize>)> {
        self.before_through(at, self.edits.len())
    }

    /// [`before`](Self::before) by the first `count` edits alone: what
    /// stands before the next edit.
    fn before_through(&self, mut at: usize, count: usize) -> Option<(char, Option<usize>)> {
        for edit in self.edits.iter().take(count).rev() {
            if edit.range.end == at {
                if let Some(c) = edit.text.chars().next_back() {
                    return Some((c, None));
                }
                at = edit.range.start;
            }
        }
        let c = self.text[..at].chars().next_back()?;
        Some((c, Some(at - c.len_utf8())))
    }

    /// The character that stands after a place once the edits are made.
    fn after(&self, at: usize) -> Option<(char, Option<usize>)> {
        self.after_from(at, 0)
    }

    /// [`after`](Self::after) by the edits from the one at `first` alone:
    /// what stands after the edit before it.
    fn after_from(&self, mut at: usize, first: usize) -> Option<(char, Option<usize>)> {
        for edit in self.edits.iter().skip(first) {
            if edit.range.start == at {
                if let Some(c) = edit.text.chars().next() {
                    return Some((c, None));
                }
                at = edit.range.end;
            }
        }
        let c = self.text[at..].chars().next()?;
        Some((c, Some(at)))
    }

    /// Whether an edit replaces or deletes any byte of a range.
    fn edited(&self, range: &Range<usize>) -> bool {
        self.edits
            .iter()
            .any(|e| e.range.start < range.end && range.start < e.range.end)
    }

    /// Whether something at a place is still to be mended.
    fn first(&mut self, at: usize) -> bool {
        let first = !self.done.contains(&at);
        if first {
            self.done.push(at);
        }
        first
    }

    /// Keeps the `*`, `_` or `/` at a place what it was.
    fn character(&mut self, at: usize) {
        let c = self.text[at..].chars().next();
        if !matches!(c, Some('*' | '_' | '/')) {
            return;
        }
        let Some(leaf) = self.root.leaf_at(at, Side::After) else {
            return;
        };
        let (before, after) = (
            self.before(at).map(|(c, _)| c),
            self.after(at + 1).map(|(c, _)| c),
        );
        let in_word = is_in_word(before, after);
        let comment = before == Some('/') || (c == Some('*') && after == Some('/'));
        match leaf.kind() {
            SyntaxKind::Star | SyntaxKind::Underscore if in_word || comment => {
                self.as_call(&leaf);
            }
            SyntaxKind::Text if leaf.parent_kind() == Some(SyntaxKind::Markup) => {
                let changed = if c == Some('/') { comment } else { !in_word };
                if changed && self.first(at) {
                    self.mended.insert(at, "\\");
                }
            }
            _ => {}
        }
    }

    /// Writes the emphasis a delimiter belongs to as a call.
    fn as_call(&mut self, delimiter: &LinkedNode<'_>) {
        let Some(node) = delimiter.parent() else {
            return;
        };
        let name = match node.kind() {
            SyntaxKind::Strong => "strong",
            SyntaxKind::Emph => "emph",
            _ => return,
        };
        let range = node.range();
        let (open, close) = (range.start..range.start + 1, range.end - 1..range.end);
        // An edit that takes a delimiter away means to change the emphasis.
        if self.edited(&open) || self.edited(&close) || !self.first(range.start) {
            return;
        }
        self.mended.replace(open, eco_format!("#{name}["));
        self.mended.replace(close, "]");
        self.apart(range.end);
    }

    /// Escapes what follows a call that ends at a place where the call would
    /// take it in: a bracket, or a dot before a name.
    fn apart(&mut self, end: usize) {
        let Some((c, Some(at))) = self.after(end) else {
            return;
        };
        let field = || {
            self.after(at + 1)
                .is_some_and(|(next, _)| is_id_start(next))
        };
        if (matches!(c, '(' | '[') || (c == '.' && field())) && self.first(at) {
            self.mended.insert(at, "\\");
        }
    }

    /// Keeps a reference, link or embedded expression that ends before `at`,
    /// or before the punctuation that ends there, from taking in what
    /// follows now: `@fig shows`, `#speed. The`.
    fn tail(&mut self, at: usize) {
        let Some((next, _)) = self.after(at) else {
            return;
        };
        let word = self.text[..at].trim_end_matches(['!', ',', '.', ':', ';', '?', '\'', '-']);
        // Where a name ends with a hyphen, the hyphen is the name's.
        for end in [at, word.len()] {
            let Some(leaf) = self.root.leaf_at(end, Side::Before) else {
                return;
            };
            let found = ancestors(leaf)
                .take_while(|n| n.range().end == end)
                .find(|n| n.parent_kind() == Some(SyntaxKind::Markup));
            if let Some(node) = found {
                self.ends(&node, at, next);
            }
        }
    }

    /// Keeps `node` what it is where `next` now follows the text up to `at`,
    /// which holds no more than punctuation after the node.
    fn ends(&mut self, node: &LinkedNode<'_>, at: usize, next: char) {
        let range = node.range();
        let between = &self.text[range.end..at];
        let embedded = node.prev_sibling_kind() == Some(SyntaxKind::Hash);
        let named = self.text[..range.end].ends_with(is_id_continue);
        let takes = match node.kind() {
            // A reference with a supplement ends with its bracket.
            SyntaxKind::Ref => {
                named
                    && ((is_id_continue(next) && between.trim_matches([':', '-']).is_empty())
                        || (next == '[' && between.is_empty()))
            }
            SyntaxKind::Link => {
                let follows = eco_format!("{between}{next}");
                matches!(next, '(' | '[') || link_prefix(&follows).0.len() > between.len()
            }
            SyntaxKind::Ident | SyntaxKind::FieldAccess if embedded => {
                between.is_empty() && is_id_continue(next)
            }
            SyntaxKind::FuncCall if embedded => false,
            _ => return,
        };
        if takes {
            let start = range.start - usize::from(embedded);
            if self.edited(&(start..range.end)) || !self.first(start) {
                return;
            }
            self.mended.insert(start, "#[");
            self.mended.insert(range.end, "]");
        } else if !embedded {
            return;
        }
        self.apart(range.end);
    }
}
