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
//! - an `@` or `<` that was a character and would start a reference or a
//!   label is escaped;
//! - a slash that would open or close a comment is kept apart from the
//!   character that makes it one.

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_syntax::fmt::Edits;
use folio_syntax::{
    LinkedNode, Side, Source, SyntaxKind, SyntaxNode, is_id_continue, is_id_start, is_in_word,
    link_prefix,
};

use crate::selection::keep_text;
use crate::transaction::{ancestors, markup_around, written};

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

/// The edits that take the markup in `remove` out of a source and write
/// `piece` at `to`, a byte outside it, and where `piece` starts once they are
/// made: a margin note's call moved to another line. With `mended`, what the
/// markup beside both places needs to stay what it was is among them
/// (D-2083-1), as after every edit [`Transaction`](crate::Transaction) checks;
/// without, the source is left to read them as they stand.
pub fn move_markup(
    source: &Source,
    remove: Range<usize>,
    to: usize,
    piece: &str,
    mended: bool,
) -> (Edits, usize) {
    let (text, root) = (source.text(), source.root());
    let mut edits = Edits::new();
    edits.delete(remove.clone());
    if mended {
        let block = markup_around(root, remove.start);
        keep_text(text, root, &mut edits, &block, remove.start);
    }
    edits.insert(to, piece);
    if mended {
        edits = mend(text, root, &edits);
    }
    let at = written(&edits, to, piece);
    (edits, at)
}

/// Whether a call takes in what is written right after it: a bracket, or a
/// dot before a name.
fn call_takes(c: char, next: Option<char>) -> bool {
    matches!(c, '(' | '[') || (c == '.' && next.is_some_and(is_id_start))
}

/// Where a backslash keeps the start of a text from being read as the
/// marker of a heading, an item or a table row at the start of a line, as it
/// is read at the start of a content block.
pub(crate) fn block_marker(text: &str) -> Option<usize> {
    let start = text.len() - text.trim_start_matches([' ', '\t']).len();
    let rest = &text[start..];
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let marker = match rest.as_bytes().get(digits)? {
        b'.' if digits > 0 => 1,
        b'-' | b'+' | b'/' if digits == 0 => 1,
        b'=' if digits == 0 => rest.len() - rest.trim_start_matches('=').len(),
        b'|' if digits == 0 => return Some(start),
        _ => return None,
    };
    let after = rest[digits + marker..].chars().next();
    after
        .is_none_or(char::is_whitespace)
        .then_some(start + digits)
}

/// The parts of strong or emphasised text that has both its delimiters: the
/// element's name and the range between the delimiters.
pub(crate) fn emphasis(node: &LinkedNode<'_>) -> Option<(&'static str, Range<usize>)> {
    let (name, delimiter) = match node.kind() {
        SyntaxKind::Strong => ("strong", SyntaxKind::Star),
        SyntaxKind::Emph => ("emph", SyntaxKind::Underscore),
        _ => return None,
    };
    let range = node.range();
    let whole = node.children().next()?.kind() == delimiter
        && node.children().next_back()?.kind() == delimiter
        && range.len() >= 2;
    whole.then_some((name, range.start + 1..range.end - 1))
}

/// The `[` in the body of emphasis that nothing closes, which would take the
/// bracket that closes a content block.
fn open_brackets(emphasis: &LinkedNode<'_>) -> Vec<usize> {
    let mut open = Vec::new();
    for markup in emphasis.children() {
        for (at, bracket) in brackets(markup.children()) {
            match bracket {
                "[" => open.push(at),
                _ => _ = open.pop(),
            }
        }
    }
    open
}

/// The brackets that are characters among nodes of markup.
fn brackets<'a>(
    nodes: impl Iterator<Item = LinkedNode<'a>>,
) -> impl Iterator<Item = (usize, &'a str)> {
    nodes
        .filter(|n| n.kind() == SyntaxKind::Text)
        .map(|n| (n.offset(), n.get().leaf_text().as_str()))
        .filter(|(_, text)| matches!(*text, "[" | "]"))
}

/// What is escaped with the `[` at a place, so that it is a character by
/// itself: the `]` that closes it, and in a table's row each `|` between
/// them, which would end the cell. Nothing where no `]` closes it.
fn with_bracket(root: &LinkedNode<'_>, open: usize) -> Vec<usize> {
    let mut bars = Vec::new();
    let Some(leaf) = root.leaf_at(open, Side::After) else {
        return bars;
    };
    let Some(markup) = leaf.parent().cloned() else {
        return bars;
    };
    let in_row = ancestors(leaf).any(|n| n.kind() == SyntaxKind::TableRow);
    let mut depth = 0;
    for node in markup.children().filter(|n| n.offset() >= open) {
        if node.kind() != SyntaxKind::Text {
            continue;
        }
        let text = node.get().leaf_text();
        match text.as_str() {
            "[" => depth += 1,
            "]" => depth -= 1,
            _ if in_row => bars.extend(text.match_indices('|').map(|(at, _)| node.offset() + at)),
            _ => {}
        }
        if depth == 0 {
            if node.offset() > open {
                bars.push(node.offset());
            }
            return bars;
        }
    }
    Vec::new()
}

/// Emphasis written as a call, to stand at `to` in `text`, with where a
/// characters after it are to be escaped as well.
pub(crate) fn emphasis_call(
    text: &str,
    root: &LinkedNode<'_>,
    node: &LinkedNode<'_>,
    to: usize,
) -> Option<(EcoString, Vec<usize>)> {
    let (name, body) = emphasis(node)?;
    let mut escapes = Edits::new();
    let marker = block_marker(&text[body.clone()]).map(|at| at + body.start);
    for at in marker.into_iter().chain(open_brackets(node)) {
        escapes.insert(at - body.start, "\\");
    }
    let body = escapes.apply(&text[body]);
    let mut chars = text[to..].chars();
    let (next, second) = (chars.next(), chars.next());
    let taken = next.is_some_and(|c| call_takes(c, second));
    let apart = if taken { "\\" } else { "" };
    let others = if next == Some('[') {
        with_bracket(root, to)
    } else {
        Vec::new()
    };
    Some((eco_format!("#{name}[{body}]{apart}"), others))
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

    /// Escapes the character at a place, unless an edit takes it away.
    fn escape(&mut self, at: usize) {
        if !self.edited(&(at..at + 1)) && self.first(at) {
            self.mended.insert(at, "\\");
        }
    }

    /// Keeps the `*`, `_`, `/`, `@` or `<` at a place what it was.
    fn character(&mut self, at: usize) {
        let c = self.text[at..].chars().next();
        if !matches!(c, Some('*' | '_' | '/' | '@' | '<')) {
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
                let changed = match c {
                    Some('/') => comment,
                    Some('@' | '<') => after.is_some_and(is_id_continue),
                    _ => !in_word,
                };
                if changed {
                    self.escape(at);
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
        let Some((name, inside)) = emphasis(node) else {
            return;
        };
        let range = node.range();
        let (open, close) = (range.start..inside.start, inside.end..range.end);
        // An edit that takes a delimiter away means to change the emphasis.
        if self.edited(&open) || self.edited(&close) || !self.first(range.start) {
            return;
        }
        // What the body starts with once the edits are made.
        let body = self.after(inside.start).and_then(|(_, at)| at);
        let marker = body
            .filter(|&at| at < inside.end)
            .and_then(|at| Some(at + block_marker(&self.text[at..inside.end])?));
        for at in marker.into_iter().chain(open_brackets(node)) {
            self.escape(at);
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
        let next = self.after(at + c.len_utf8()).map(|(c, _)| c);
        if call_takes(c, next) {
            self.escape(at);
            // The bracket that closed it would be left over.
            if c == '[' {
                for other in with_bracket(&self.root, at) {
                    self.escape(other);
                }
            }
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

    /// Whether the name of a reference would go on with what follows `at`
    /// now: it holds `:` and `-` but does not end with them.
    fn names_on(&self, mut at: usize) -> bool {
        while let Some((c, place)) = self.after(at) {
            match (c, place) {
                (':' | '-', Some(place)) => at = place + 1,
                _ => return is_id_continue(c) && c != '-',
            }
        }
        false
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
                    && ((between.trim_matches([':', '-']).is_empty() && self.names_on(at))
                        || (next == '[' && between.is_empty()))
            }
            SyntaxKind::Link => {
                let follows = eco_format!("{between}{next}");
                matches!(next, '(' | '[') || link_prefix(&follows).0.len() > between.len()
            }
            SyntaxKind::Ident
            | SyntaxKind::FieldAccess
            | SyntaxKind::Int
            | SyntaxKind::Float
            | SyntaxKind::Numeric
            | SyntaxKind::Bool
            | SyntaxKind::None
            | SyntaxKind::Auto
                if embedded =>
            {
                between.is_empty() && is_id_continue(next)
            }
            _ if embedded => false,
            _ => return,
        };
        if takes {
            let start = range.start - usize::from(embedded);
            if self.edited(&(start..range.end)) || !self.first(start) {
                return;
            }
            self.mended.insert(start, "#[");
            if self.edits.iter().any(|e| e.range == (range.end..range.end)) {
                // Before what an edit inserts there.
                let last = self.text[..range.end].chars().next_back();
                let last = last.expect("a node with text");
                let start = range.end - last.len_utf8();
                self.mended
                    .replace(start..range.end, eco_format!("{last}]"));
            } else {
                self.mended.insert(range.end, "]");
            }
        } else if !embedded {
            return;
        }
        self.apart(range.end);
    }
}
