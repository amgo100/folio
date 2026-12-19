//! Operations on the text structure of markup, which the page view's
//! shortcuts make (SPEC §12.4, "Editing objects": text, emphasis and
//! lists): strong and emphasised text toggled over a range, a block made a
//! paragraph, a heading or an item, and a list item nested or lifted.
//!
//! Each writes markup as a person would: `*word*` and `_word_` where the
//! delimiters read as such, `#strong[..]` only where they would not (inside
//! a word), heading and item markers, and indentation. Each checks the
//! structure it made by reading the file again, and leaves the text as it
//! was where the result is not what it meant.

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, Side, SyntaxKind, SyntaxNode};

use crate::EditError;
use crate::patch::check_range;
use crate::transaction::{Transaction, ancestors, is_block_item, is_marker};

/// Inline emphasis that markup writes with delimiters.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Emphasis {
    /// Strong text: `*word*`, the element `strong`.
    Strong,
    /// Emphasised text: `_word_`, the element `emph`.
    Emph,
}

impl Emphasis {
    /// The element markup's delimiters make.
    pub fn element(self) -> &'static str {
        match self {
            Self::Strong => "strong",
            Self::Emph => "emph",
        }
    }

    fn delimiter(self) -> &'static str {
        match self {
            Self::Strong => "*",
            Self::Emph => "_",
        }
    }

    fn kind(self) -> SyntaxKind {
        match self {
            Self::Strong => SyntaxKind::Strong,
            Self::Emph => SyntaxKind::Emph,
        }
    }
}

/// The kind of a block of markup that [`Transaction::set_block_kind`]
/// makes.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum BlockKind {
    /// A paragraph: text without a marker.
    Paragraph,
    /// A heading of a level from 1 (`= `).
    Heading(u8),
    /// A bullet list item (`- `).
    List,
    /// A numbered list item (`+ `, or a number with a full stop).
    Enum,
}

/// One element of emphasis in the text: `*..*` or `#strong[..]` with
/// nothing but its body.
#[derive(Debug, Clone)]
struct Owner {
    /// Its opening syntax: the delimiter, or `#strong[`.
    open: Range<usize>,
    /// Its closing syntax: the delimiter, or `]`.
    close: Range<usize>,
    /// Whether it is a call.
    call: bool,
}

impl Owner {
    fn whole(&self) -> Range<usize> {
        self.open.start..self.close.end
    }

    fn inner(&self) -> Range<usize> {
        self.open.end..self.close.start
    }
}

/// A block found at an offset: its kind, the range of its marker with the
/// spaces after it (empty at the start of a paragraph), and the bytes of
/// its first paragraph.
#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub(crate) kind: BlockKind,
    /// The marker with the spaces after it.
    marker: Range<usize>,
    /// The marker's leaf alone, for an item.
    marker_leaf: Option<Range<usize>>,
    /// The whole heading or item, or the paragraph.
    pub(crate) range: Range<usize>,
}

impl Transaction<'_> {
    /// Toggles strong or emphasised text over a range of markup, as Ctrl+B
    /// and Ctrl+I do: where every letter of the range is already so, it is
    /// no longer (the delimiters around it go, or close before it and open
    /// again after it); otherwise the range becomes so, taking in emphasis
    /// of the kind that it cuts. An empty range toggles the word around it.
    /// Spaces at the ends of the range are left out.
    ///
    /// The range must lie in the text of one block: [`EditError::NoText`]
    /// where it holds no letters, [`EditError::AcrossBlocks`] where it
    /// reaches into another paragraph, heading or item, and
    /// [`EditError::Unbalanced`] where no markup makes the change.
    pub fn toggle_emphasis(
        &mut self,
        range: Range<usize>,
        emphasis: Emphasis,
    ) -> Result<(), EditError> {
        check_range(self.text(), &range)?;
        let text = self.text();
        let range = if range.is_empty() {
            word_at(text, range.start).ok_or(EditError::NoText(range.start))?
        } else {
            trim(text, range)
        };
        if range.is_empty() {
            return Err(EditError::NoText(range.start));
        }
        let root = LinkedNode::new(self.source().root());
        let mut leaves = Vec::new();
        collect_leaves(&root, &range, &mut leaves);
        if leaves
            .iter()
            .any(|l| l.kind() == SyntaxKind::Parbreak || is_marker(l.kind()))
        {
            return Err(EditError::AcrossBlocks(range));
        }
        let letters: Vec<_> = leaves.iter().filter(|l| is_letters(l.kind())).collect();
        if letters.iter().all(|l| !has_letters(l, &range)) {
            return Err(EditError::NoText(range.start));
        }
        let owned = letters
            .iter()
            .filter(|l| has_letters(l, &range))
            .all(|l| owner(l, emphasis).is_some());
        let mut owners: Vec<Owner> = Vec::new();
        for leaf in &letters {
            if let Some(o) = owner(leaf, emphasis)
                && !owners.iter().any(|p| p.open == o.open)
            {
                owners.push(o);
            }
        }
        // The bytes the change reads and writes, and what each letter there
        // should be afterwards.
        let mut region = range.clone();
        for o in &owners {
            region.start = region.start.min(o.whole().start);
            region.end = region.end.max(o.whole().end);
        }
        let before = flags(self.source().root(), &region, emphasis);
        let target = if owned { range.clone() } else { region.clone() };
        let expected: Vec<(char, bool)> = before
            .iter()
            .map(|&(at, c, on)| {
                let inside = target.contains(&at);
                (c, if inside { !owned } else { on })
            })
            .collect();
        let candidates = if owned {
            unwrap_candidates(text, &range, &owners, emphasis)
        } else {
            wrap_candidates(&region, &owners, emphasis)
        };
        let length = self.text().len();
        for edits in candidates {
            if self.edit_checked(edits).is_err() {
                continue;
            }
            let grown = self.text().len() as isize - length as isize;
            let end = region.end.wrapping_add_signed(grown);
            let after: Vec<(char, bool)> =
                flags(self.source().root(), &(region.start..end), emphasis)
                    .into_iter()
                    .map(|(_, c, on)| (c, on))
                    .collect();
            if after == expected {
                return Ok(());
            }
            self.revert();
        }
        Err(EditError::Unbalanced)
    }

    /// Makes the block at an offset a paragraph, a heading of a level or a
    /// list or enum item, as a toolbar's block menu or a shortcut does: its
    /// marker is written, replaced or removed, a paragraph's later lines
    /// are indented under a new item's marker, and the lines of a paragraph
    /// that becomes a heading are joined. A block that is already of the
    /// kind is left as it is, so the transaction makes no step.
    ///
    /// The block is the paragraph, heading or item whose first paragraph
    /// holds the offset ([`EditError::NotABlock`] for a term item, or where
    /// the offset is not in markup); an item that spans several lines does
    /// not become a heading ([`EditError::Unbalanced`]).
    pub fn set_block_kind(&mut self, at: usize, kind: BlockKind) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        if kind == BlockKind::Heading(0) {
            return Err(EditError::NotABlock(at));
        }
        let text = self.text();
        let block = block_at(&LinkedNode::new(self.source().root()), text, at)?;
        if block.kind == kind {
            return Ok(());
        }
        let mut edits = Edits::new();
        let marker = block.marker.clone();
        // The new marker's text, and where its first letter ends up.
        let written: EcoString = match kind {
            BlockKind::Paragraph => EcoString::new(),
            BlockKind::Heading(level) => {
                eco_format!("{} ", "=".repeat(usize::from(level)))
            }
            BlockKind::List => "- ".into(),
            BlockKind::Enum => "+ ".into(),
        };
        match (block.kind, kind) {
            // Between items, only the marker's own leaf changes.
            (BlockKind::List | BlockKind::Enum, BlockKind::List | BlockKind::Enum) => {
                let leaf = block.marker_leaf.clone().expect("an item's marker");
                edits.replace(leaf, written.trim_end());
            }
            (_, BlockKind::Heading(_)) => {
                let body = &text[marker.end..block.range.end];
                if block.kind != BlockKind::Paragraph && body.contains('\n') {
                    return Err(EditError::Unbalanced);
                }
                // A line comment before a joined break would take in the
                // lines after it.
                let mut leaves = Vec::new();
                collect_leaves(
                    &LinkedNode::new(self.source().root()),
                    &(marker.end..block.range.end),
                    &mut leaves,
                );
                if leaves.iter().any(|l| {
                    l.kind() == SyntaxKind::LineComment
                        && l.range().end < block.range.end
                        && text[l.range().end..block.range.end].contains('\n')
                }) {
                    return Err(EditError::Unbalanced);
                }
                edits.replace(marker.clone(), written.clone());
                // A paragraph's lines join into the heading's one line.
                for line in line_breaks(text, marker.end..block.range.end) {
                    edits.replace(line, " ");
                }
            }
            (BlockKind::Paragraph, BlockKind::List | BlockKind::Enum) => {
                edits.insert(marker.start, written.clone());
                for line in line_breaks(text, marker.end..block.range.end) {
                    edits.insert(line.end, " ".repeat(written.len()));
                }
            }
            _ => edits.replace(marker.clone(), written.clone()),
        }
        let length = self.text().len();
        self.edit_checked(edits)?;
        // The letters of the block now start where its marker ends.
        let grown = self.text().len() as isize - length as isize;
        let first = match (block.kind, kind) {
            (BlockKind::List | BlockKind::Enum, BlockKind::List | BlockKind::Enum) => {
                marker.end.wrapping_add_signed(grown)
            }
            _ => marker.start + written.len(),
        };
        let made = block_at(&LinkedNode::new(self.source().root()), self.text(), first);
        if made.is_ok_and(|b| b.kind == kind) {
            return Ok(());
        }
        self.revert();
        Err(EditError::Unbalanced)
    }

    /// Nests the list or enum item at an offset under the item before it,
    /// as Tab does, or lifts it out of the item around it with `outdent`,
    /// as Shift+Tab does: its lines, with the items nested in it, are
    /// indented to the content of the item before it or back to the
    /// marker of the item around it.
    ///
    /// Fails with [`EditError::NotAnItem`] where the offset is not in an
    /// item's first paragraph, and [`EditError::CannotNest`] where no item
    /// comes before it in its list, or no item is around it.
    pub fn indent_item(&mut self, at: usize, outdent: bool) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        let text = self.text();
        let root = LinkedNode::new(self.source().root());
        let block = block_at(&root, text, at)?;
        if !matches!(block.kind, BlockKind::List | BlockKind::Enum) {
            return Err(EditError::NotAnItem(at));
        }
        let item = root
            .leaf_at(block.marker.start, Side::After)
            .and_then(|leaf| ancestors(leaf).find(|n| is_item(n.kind())))
            .filter(|n| n.offset() == block.marker.start)
            .ok_or(EditError::NotAnItem(at))?;
        let column = column_of(text, item.offset())?;
        let target = if outdent {
            let parent = ancestors(item.clone())
                .skip(1)
                .find(|n| is_item(n.kind()))
                .ok_or(EditError::CannotNest(at))?;
            width(text, parent.offset())?
        } else {
            let parent = item.parent().ok_or(EditError::CannotNest(at))?;
            let before = parent
                .children()
                .take_while(|c| c.offset() < item.offset())
                .filter(|c| !matches!(c.kind(), SyntaxKind::Space | SyntaxKind::Parbreak))
                .last()
                .filter(|c| is_item(c.kind()))
                .ok_or(EditError::CannotNest(at))?;
            let content = before
                .children()
                .find(|c| c.kind() == SyntaxKind::Markup)
                .map_or(before.range().end, |m| m.offset());
            width(text, content)?
        };
        if target == column {
            return Err(EditError::CannotNest(at));
        }
        let depth = item_depth(&root, block.marker.end);
        let mut edits = Edits::new();
        let start = item.offset() - column;
        let mut lines = vec![start];
        lines.extend(
            text[start..item.range().end]
                .match_indices('\n')
                .map(|(i, _)| start + i + 1),
        );
        for line in lines {
            let rest = &text[line..];
            let blank = rest
                .trim_start_matches([' ', '\t'])
                .starts_with(['\n', '\r'])
                || rest.trim_start_matches([' ', '\t']).is_empty();
            if blank {
                continue;
            }
            if target > column {
                edits.insert(line, " ".repeat(target - column));
            } else {
                let cut = column - target;
                if !rest.as_bytes().iter().take(cut).all(|&b| b == b' ') || rest.len() < cut {
                    return Err(EditError::Unbalanced);
                }
                edits.delete(line..line + cut);
            }
        }
        self.edit_checked(edits)?;
        let moved = (block.marker.end + target).wrapping_sub(column);
        let now = item_depth(&LinkedNode::new(self.source().root()), moved);
        let wanted = if outdent {
            depth.checked_sub(1)
        } else {
            Some(depth + 1)
        };
        if Some(now) == wanted {
            return Ok(());
        }
        self.revert();
        Err(EditError::Unbalanced)
    }
}

/// The candidate edits that make a region strong or emphasised: delimiters
/// around it, else a call around it, with the emphasis it held inside
/// taken out.
fn wrap_candidates(region: &Range<usize>, owners: &[Owner], emphasis: Emphasis) -> Vec<Edits> {
    let forms = [
        (
            EcoString::from(emphasis.delimiter()),
            EcoString::from(emphasis.delimiter()),
        ),
        (
            eco_format!("#{}[", emphasis.element()),
            EcoString::from("]"),
        ),
    ];
    forms
        .into_iter()
        .map(|(open, close)| {
            let mut edits = Edits::new();
            edits.insert(region.start, open);
            for o in owners {
                edits.delete(o.open.clone());
                edits.delete(o.close.clone());
            }
            edits.insert(region.end, close);
            edits
        })
        .collect()
}

/// The candidate edits that take emphasis off a range: each element of it
/// the range reaches into loses its delimiters where the range holds that
/// end of its body, and is closed before the range and opened again after
/// it where it does not.
fn unwrap_candidates(
    text: &str,
    range: &Range<usize>,
    owners: &[Owner],
    emphasis: Emphasis,
) -> Vec<Edits> {
    let mut edits = Edits::new();
    for o in owners {
        let inner = o.inner();
        let (open, close): (EcoString, EcoString) = if o.call {
            (eco_format!("#{}[", emphasis.element()), "]".into())
        } else {
            (emphasis.delimiter().into(), emphasis.delimiter().into())
        };
        let from_start = range.start <= inner.start;
        let to_end = range.end >= inner.end;
        if from_start {
            edits.delete(o.open.clone());
        } else {
            // Closed before the range, ahead of the spaces before it.
            let at = inner.start + text[inner.start..range.start].trim_end().len();
            edits.insert(at, close.clone());
        }
        if to_end {
            edits.delete(o.close.clone());
        } else {
            // Opened again after the range, past the spaces after it.
            let rest = &text[range.end..inner.end];
            let at = range.end + (rest.len() - rest.trim_start().len());
            edits.insert(at, open.clone());
        }
    }
    // Inside a word, delimiters are letters: the parts that stay are
    // written as calls instead.
    let mut calls = Edits::new();
    for o in owners {
        let inner = o.inner();
        let open = eco_format!("#{}[", emphasis.element());
        calls.delete(o.open.clone());
        if range.start > inner.start {
            let at = inner.start + text[inner.start..range.start].trim_end().len();
            calls.insert(inner.start, open.clone());
            calls.insert(at, "]");
        }
        if range.end < inner.end {
            let rest = &text[range.end..inner.end];
            let at = range.end + (rest.len() - rest.trim_start().len());
            calls.insert(at, open.clone());
            calls.insert(inner.end, "]");
        }
        calls.delete(o.close.clone());
    }
    vec![edits, calls]
}

/// The leaves that overlap a range, in order.
fn collect_leaves<'n>(node: &LinkedNode<'n>, range: &Range<usize>, out: &mut Vec<LinkedNode<'n>>) {
    let r = node.range();
    if r.end <= range.start || r.start >= range.end {
        return;
    }
    if node.get().children().len() == 0 {
        out.push(node.clone());
        return;
    }
    for child in node.children() {
        collect_leaves(&child, range, out);
    }
}

/// The kinds of leaves whose letters emphasis styles.
fn is_letters(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Text | SyntaxKind::Escape | SyntaxKind::SmartQuote | SyntaxKind::Shorthand
    )
}

/// Whether a leaf has a letter (anything but whitespace) inside a range.
fn has_letters(leaf: &LinkedNode<'_>, range: &Range<usize>) -> bool {
    let r = leaf.range();
    let start = r.start.max(range.start);
    let end = r.end.min(range.end);
    start < end
        && leaf
            .get()
            .leaf_text()
            .get(start - r.start..end - r.start)
            .is_some_and(|t| t.chars().any(|c| !c.is_whitespace()))
}

/// The nearest emphasis of a kind around a leaf, where it is written as
/// delimiters or as a call with nothing but a body.
fn owner(leaf: &LinkedNode<'_>, emphasis: Emphasis) -> Option<Owner> {
    for node in ancestors(leaf.clone()).skip(1) {
        if node.kind() == emphasis.kind() {
            let children: Vec<_> = node.children().collect();
            let first = children.first()?;
            let last = children.last()?;
            if children.len() < 2 || last.kind() != first.kind() {
                return None;
            }
            return Some(Owner {
                open: first.range(),
                close: last.range(),
                call: false,
            });
        }
        if node.kind() == SyntaxKind::FuncCall {
            let callee = node.children().next()?;
            if callee.kind() != SyntaxKind::Ident || callee.get().leaf_text() != emphasis.element()
            {
                continue;
            }
            let args = node.children().next_back()?;
            let parts: Vec<_> = args.children().filter(|c| !c.kind().is_trivia()).collect();
            let [block] = parts.as_slice() else {
                return None;
            };
            if block.kind() != SyntaxKind::ContentBlock {
                return None;
            }
            let markup = block.children().find(|c| c.kind() == SyntaxKind::Markup)?;
            let close = block.children().next_back()?;
            if close.kind() != SyntaxKind::RightBracket {
                return None;
            }
            let hash = node
                .prev_sibling_kind()
                .filter(|k| *k == SyntaxKind::Hash)
                .map(|_| node.offset() - 1)?;
            return Some(Owner {
                open: hash..markup.offset(),
                close: close.range(),
                call: true,
            });
        }
    }
    None
}

/// Whether a leaf is inside emphasis of a kind, written either way.
fn styled(leaf: &LinkedNode<'_>, emphasis: Emphasis) -> bool {
    ancestors(leaf.clone()).skip(1).any(|n| {
        n.kind() == emphasis.kind()
            || (n.kind() == SyntaxKind::FuncCall
                && n.children().next().is_some_and(|c| {
                    c.kind() == SyntaxKind::Ident && c.get().leaf_text() == emphasis.element()
                }))
    })
}

/// The letters in a region, each with its offset and whether emphasis of
/// a kind styles it. Whitespace is left out: where a delimiter stands among
/// spaces does not change what a reader sees.
fn flags(root: &SyntaxNode, region: &Range<usize>, emphasis: Emphasis) -> Vec<(usize, char, bool)> {
    let mut leaves = Vec::new();
    collect_leaves(&LinkedNode::new(root), region, &mut leaves);
    let mut out = Vec::new();
    for leaf in leaves.iter().filter(|l| is_letters(l.kind())) {
        let on = styled(leaf, emphasis);
        let start = leaf.offset();
        for (i, c) in leaf.get().leaf_text().char_indices() {
            let at = start + i;
            if region.contains(&at) && !c.is_whitespace() {
                out.push((at, c, on));
            }
        }
    }
    out
}

/// The word around an offset: the letters and digits on each side of it.
fn word_at(text: &str, at: usize) -> Option<Range<usize>> {
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric())
        .last()
        .map_or(at, |(i, _)| i);
    let end = at
        + text[at..]
            .char_indices()
            .find(|(_, c)| !c.is_alphanumeric())
            .map_or(text.len() - at, |(i, _)| i);
    (start < end).then_some(start..end)
}

/// A range without the whitespace at its ends.
fn trim(text: &str, range: Range<usize>) -> Range<usize> {
    let inner = &text[range.clone()];
    let start = range.start + (inner.len() - inner.trim_start().len());
    let end = start + inner.trim().len();
    start..end
}

/// Whether a kind is a list or enum item.
pub(crate) fn is_item(kind: SyntaxKind) -> bool {
    matches!(kind, SyntaxKind::ListItem | SyntaxKind::EnumItem)
}

/// The column of an item's marker: the spaces before it on its line, in
/// bytes. An item that does not start its line, or that tabs indent, is
/// refused, as its lines cannot move by whole spaces.
fn column_of(text: &str, at: usize) -> Result<usize, EditError> {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    if !text[start..at].bytes().all(|b| b == b' ') {
        return Err(EditError::Unbalanced);
    }
    Ok(at - start)
}

/// The column of an offset that an item moves to, where only ASCII
/// characters other than tabs come before it on its line (spaces and other
/// items' markers), so that bytes count columns.
fn width(text: &str, at: usize) -> Result<usize, EditError> {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    if !text[start..at].bytes().all(|b| b.is_ascii() && b != b'\t') {
        return Err(EditError::Unbalanced);
    }
    Ok(at - start)
}

/// The line breaks of a range with the indentation after each: what joins
/// a paragraph's lines, or where its later lines start.
fn line_breaks(text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for (i, _) in text[range.clone()].match_indices('\n') {
        let start = range.start + i;
        // A `\r` before the break goes with it.
        let start = if text[..start].ends_with('\r') {
            start - 1
        } else {
            start
        };
        let after = &text[range.start + i + 1..];
        let end = range.start + i + 1 + (after.len() - after.trim_start_matches([' ', '\t']).len());
        out.push(start..end);
    }
    out
}

/// How many list and enum items hold the leaf at an offset.
fn item_depth(root: &LinkedNode<'_>, at: usize) -> usize {
    root.leaf_at(at, Side::After)
        .or_else(|| root.leaf_at(at, Side::Before))
        .map_or(0, |leaf| {
            ancestors(leaf).filter(|n| is_item(n.kind())).count()
        })
}

/// The block whose first paragraph holds an offset.
pub(crate) fn block_at(root: &LinkedNode<'_>, text: &str, at: usize) -> Result<Block, EditError> {
    let leaf = root
        .leaf_at(at, Side::After)
        .filter(|l| l.kind() != SyntaxKind::Space || !l.get().leaf_text().contains('\n'))
        .or_else(|| root.leaf_at(at, Side::Before))
        .ok_or(EditError::NotABlock(at))?;
    // The markup that holds the offset's paragraph, and a heading or item
    // whose first paragraph it is.
    let mut markup = None;
    for node in ancestors(leaf.clone()) {
        match node.kind() {
            SyntaxKind::Markup if markup.is_none() => markup = Some(node.clone()),
            SyntaxKind::Heading | SyntaxKind::ListItem | SyntaxKind::EnumItem => {
                let body = node.children().find(|c| c.kind() == SyntaxKind::Markup);
                let first = body.as_ref().is_none_or(|body| {
                    !body.children().any(|c| {
                        c.offset() < at
                            && (c.kind() == SyntaxKind::Parbreak || is_block_item(c.kind()))
                    })
                });
                if !first {
                    break;
                }
                let marker = node.children().next().expect("a marker");
                let content = body.as_ref().map_or(node.range().end, |b| b.offset());
                let kind = match node.kind() {
                    SyntaxKind::Heading => {
                        BlockKind::Heading(u8::try_from(marker.range().len()).unwrap_or(u8::MAX))
                    }
                    SyntaxKind::ListItem => BlockKind::List,
                    _ => BlockKind::Enum,
                };
                return Ok(Block {
                    kind,
                    marker: marker.offset()..content,
                    marker_leaf: Some(marker.range()),
                    range: node.range(),
                });
            }
            SyntaxKind::TermItem => return Err(EditError::NotABlock(at)),
            SyntaxKind::ContentBlock | SyntaxKind::Code | SyntaxKind::CodeBlock => break,
            // An equation or raw text that opens a paragraph's line, from
            // its first delimiter; inside one, no block.
            SyntaxKind::Equation | SyntaxKind::TexEquation | SyntaxKind::Raw
                if node.offset() == at && leaf.offset() == at =>
            {
                continue;
            }
            SyntaxKind::Equation | SyntaxKind::TexEquation | SyntaxKind::Raw | SyntaxKind::Str => {
                return Err(EditError::NotABlock(at));
            }
            _ => {}
        }
    }
    let markup = markup.ok_or(EditError::NotABlock(at))?;
    // A paragraph: the lines of text in that markup around the offset,
    // back to a blank line, a block or the markup's start.
    let bounds = markup.range();
    let starts = |line: usize| {
        let first =
            line + (text[line..].len() - text[line..].trim_start_matches([' ', '\t']).len());
        let leaf = root.leaf_at(first, Side::After);
        let ok = leaf.as_ref().is_some_and(|l| {
            matches!(
                l.kind(),
                SyntaxKind::Text
                    | SyntaxKind::Escape
                    | SyntaxKind::SmartQuote
                    | SyntaxKind::Shorthand
                    | SyntaxKind::Star
                    | SyntaxKind::Underscore
                    | SyntaxKind::Link
                    | SyntaxKind::RefMarker
            ) && ancestors(l.clone())
                .find(|n| n.kind() == SyntaxKind::Markup)
                .is_some_and(|m| m.range() == bounds)
        }) || leaf
            .as_ref()
            .is_some_and(|l| inline_start(l, text, bounds.clone()));
        (first, ok)
    };
    let line_of = |p: usize| text[..p].rfind('\n').map_or(0, |i| i + 1).max(bounds.start);
    let mut start = line_of(at);
    let (mut first, ok) = starts(start);
    if !ok || first > at {
        // The offset is in markup that starts mid-line, or before text.
        let (f, ok) = starts(bounds.start.max(line_of(at)));
        if !ok {
            return Err(EditError::NotABlock(at));
        }
        first = f;
    }
    while start > bounds.start {
        let prev = line_of(start - 1);
        let line = &text[prev..start];
        if line.trim().is_empty() {
            break;
        }
        let (f, ok) = starts(prev);
        if !ok || (prev == bounds.start && f >= start) {
            break;
        }
        start = prev;
        first = f;
    }
    // Forward to the end of its last line.
    let mut end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    while end < bounds.end {
        let next = end + 1;
        if next > bounds.end || text[next..].starts_with(['\n', '\r']) {
            break;
        }
        let (_, ok) = starts(next);
        let line_end = text[next..].find('\n').map_or(text.len(), |i| next + i);
        if !ok || text[next..line_end].trim().is_empty() {
            break;
        }
        end = line_end;
    }
    let end = end.min(bounds.end);
    let end = start + text[start..end].trim_end().len();
    Ok(Block {
        kind: BlockKind::Paragraph,
        marker: first..first,
        marker_leaf: None,
        range: first..end.max(first),
    })
}

/// Whether a leaf opens an inline equation, raw text or call written
/// directly in the markup `bounds` with text after it on its line, so that
/// it starts a paragraph's line; one alone on its lines is a block of its
/// own.
fn inline_start(leaf: &LinkedNode<'_>, text: &str, bounds: Range<usize>) -> bool {
    let node = match leaf.kind() {
        SyntaxKind::Hash => leaf
            .next_sibling()
            .filter(|n| n.kind() == SyntaxKind::FuncCall),
        SyntaxKind::Dollar | SyntaxKind::RawDelim => leaf.parent().cloned().filter(|n| {
            matches!(
                n.kind(),
                SyntaxKind::Equation | SyntaxKind::TexEquation | SyntaxKind::Raw
            ) && n.offset() == leaf.offset()
        }),
        _ => None,
    };
    let Some(node) = node else {
        return false;
    };
    if node
        .parent()
        .is_none_or(|m| m.kind() != SyntaxKind::Markup || m.range() != bounds)
    {
        return false;
    }
    let end = node.range().end;
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    !text[end..line_end].trim().is_empty()
}
