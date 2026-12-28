//! Deleting and typing over a selection made on the page (SPEC §12.4,
//! D-2098-1).
//!
//! A selection within one block may cross the edges of bold, italic, linked
//! or locally formatted text and code marks, or hold such text whole. Its
//! text goes, what is left keeps its look, and markup whose whole text goes
//! goes with it, so that no empty `**` stays behind. Formulas, references
//! and calls go only whole, and only where the pages show them. Anything
//! else, such as a comment, a label or an element's body, refuses the
//! selection, so that nothing is deleted unseen.

use std::ops::Range;
use std::rc::Rc;

use ecow::{EcoString, eco_format};
use folio_component::ElementKind;
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, Side, SyntaxKind, SyntaxNode, ast};

use crate::EditError;
use crate::mend::{block_marker, emphasis};
use crate::patch::check_range;
use crate::schema::Schemas;
use crate::transaction::{Escape, Transaction, is_block_item, typed_raw, typed_text};

/// The calls whose body is text of the line, beside `*..*` and `_.._`.
const INLINE: [&str; 4] = ["strong", "emph", "link", "styled"];

/// What the pages show of a selection, for
/// [`Transaction::replace_selection`].
#[derive(Debug, Copy, Clone)]
pub struct Shown<'a> {
    /// The ranges of the source that the pages show glyphs of, each within
    /// the selection; `None` where the pages cannot tell, and all is taken
    /// as shown.
    pub ranges: Option<&'a [Range<usize>]>,
    /// Whether formulas, references and calls the selection holds whole may
    /// go: not for a cut, whose clipboard keeps only text.
    pub objects: bool,
}

impl Transaction<'_> {
    /// Replaces a selection within one block with plain text, or deletes it
    /// with none, as Backspace, a cut, typing and pasting do on the page.
    ///
    /// The selection may cross the edges of strong, emphasised, linked and
    /// locally formatted text and of raw text. The text typed takes the look
    /// of the first character selected, and markup whose whole text goes is
    /// deleted with it.
    ///
    /// Fails with [`EditError::AcrossBlocks`] where the selection reaches
    /// into another block, and with [`EditError::NotShown`] where it holds
    /// something other than text that the pages show, or part of a formula,
    /// a reference or a call.
    pub fn replace_selection(
        &mut self,
        range: Range<usize>,
        text: &str,
        shown: Shown<'_>,
    ) -> Result<(), EditError> {
        check_range(self.text(), &range)?;
        if text.contains(['\n', '\r']) {
            return Err(EditError::LineBreakInText);
        }
        if range.is_empty() {
            return self.insert_text(range.start, text);
        }
        let source = self.text();
        let root = LinkedNode::new(self.source().root());
        let mut selection = Selection {
            text: source,
            range: &range,
            shown,
            // Blanks have no look to keep the markup for.
            typed: !text.trim().is_empty(),
            backtick: text.contains('`'),
            schemas: self.schemas(),
            cuts: Vec::new(),
            after: None,
            in_raw: false,
            link: false,
        };
        let Some(outer) = outer(&root, source, &range, text.is_empty()) else {
            // Within one string, formula or piece of raw text.
            if !selection.shows(&range) {
                return Err(EditError::NotShown(range));
            }
            return self.replace_plain(range, text);
        };
        selection.markup(&outer)?;
        let Selection {
            mut cuts,
            after,
            in_raw,
            link,
            ..
        } = selection;
        // Plain text goes in one edit, which the typing fast path reads.
        cuts.dedup_by(|next, cut| {
            let touch = cut.end == next.start;
            if touch {
                cut.end = next.end;
            }
            touch
        });
        let Some(first) = cuts.first().map(|c| c.start) else {
            return Err(EditError::NotShown(range));
        };

        // The part of the block that is compared before and after.
        let region = region(&outer, &range);
        let rest = source.len() - region.end;
        let start = region.start;
        let before: Vec<Letter> = letters(source, &root, &region)
            .into_iter()
            .filter(|l| !cuts.iter().any(|c| c.contains(&l.at)))
            .collect();
        let breaks = parbreaks(&root, &region);
        let line = whole_line(source, &cuts);
        let block = outer.range();

        // Raw text takes what is typed as it is.
        let forms = if in_raw {
            vec![EcoString::from(text)]
        } else {
            [Escape::Backslash, Escape::Syntax, Escape::Punctuation]
                .map(|level| level.escape(text))
                .to_vec()
        };
        for typed in forms {
            let mut edits = Edits::new();
            if let Some(at) = after {
                edits.insert(at, typed.clone());
            }
            for (i, cut) in cuts.iter().enumerate() {
                let with = if i == 0 && after.is_none() {
                    typed.clone()
                } else {
                    EcoString::new()
                };
                edits.replace(cut.clone(), with);
            }
            let place = after.unwrap_or(first);
            keep_text(
                self.text(),
                self.source().root(),
                &mut edits,
                &block,
                first.min(place),
            );
            // The blanks left at a line's start would put what follows into
            // the list item before it.
            let indent = indent_left(self.text(), &cuts);
            let outdented = (text.is_empty() && !indent.is_empty()).then(|| {
                let mut edits = edits.clone();
                edits.delete(indent);
                edits
            });
            let mut candidates = vec![edits];
            candidates.extend(outdented);
            if text.is_empty()
                && let Some(line) = &line
            {
                // A line left empty would end the paragraph.
                let mut whole = Edits::new();
                whole.delete(line.clone());
                candidates.push(whole);
            }
            if text.is_empty() {
                // Hyphens or dots that would join to a dash or an ellipsis.
                let last = cuts.last().map_or(first, |c| c.end);
                for at in std::iter::once(last).chain(first.checked_sub(1)) {
                    let bytes = self.text().as_bytes();
                    if bytes.get(at).is_some_and(|b| b"-.?".contains(b)) {
                        let mut escaped = candidates[0].clone();
                        escaped.insert(at, "\\");
                        candidates.push(escaped);
                    }
                }
            }
            // The markup of a file with errors is a guess, which mending
            // follows only where the edit alone changes what is left.
            let mended = self.has_errors();
            for (edits, mended) in candidates
                .into_iter()
                .flat_map(|e| [(e.clone(), false), (e, true)])
                .filter(|(_, m)| mended || !m)
            {
                let made = if mended {
                    self.edit_mended(&edits)
                } else {
                    self.edit_checked(edits)
                };
                let Ok(made) = made else {
                    continue;
                };
                let gap = made
                    .iter()
                    .scan(0isize, |shift, e| {
                        let at = e.range.start.wrapping_add_signed(*shift);
                        *shift += e.text.len() as isize - e.range.len() as isize;
                        Some((e, at))
                    })
                    .find(|(e, _)| e.range.start == place && e.text == typed)
                    .map_or(0..0, |(_, at)| at..at + typed.len());
                let now = start..self.text().len() - rest;
                let root = LinkedNode::new(self.source().root());
                let after: Vec<Letter> = letters(self.text(), &root, &now)
                    .into_iter()
                    .filter(|l| !gap.contains(&l.at))
                    .collect();
                let same = before.len() == after.len()
                    && before.iter().zip(&after).all(|(a, b)| {
                        a.letter == b.letter && a.look == b.look && (!link || a.link || !b.link)
                    });
                if same
                    && parbreaks(&root, &now) <= breaks
                    && (text.is_empty()
                        || if in_raw {
                            typed_raw(self.source().root(), gap)
                        } else {
                            typed_text(self.source().root(), gap)
                        })
                {
                    return Ok(());
                }
                self.revert();
            }
            if text.is_empty() {
                return Err(EditError::Unbalanced);
            }
        }
        Err(EditError::NotInMarkup(first))
    }
}

/// `range` without `blanks`, which lie in it in order.
fn without(range: Range<usize>, blanks: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = range.start;
    for blank in blanks {
        out.push(at..blank.start);
        at = blank.end;
    }
    out.push(at..range.end);
    out.retain(|r| !r.is_empty());
    out
}

/// The content block that is the body of a call of an [`INLINE`] element.
pub(crate) fn inline_call<'a>(node: &LinkedNode<'a>) -> Option<LinkedNode<'a>> {
    if node.kind() != SyntaxKind::FuncCall {
        return None;
    }
    let callee = node.children().next()?;
    let hash = node.prev_sibling_kind() == Some(SyntaxKind::Hash);
    if !hash
        || callee.kind() != SyntaxKind::Ident
        || !INLINE.contains(&callee.get().leaf_text().as_str())
    {
        return None;
    }
    let args = node.children().find(|c| c.kind() == SyntaxKind::Args)?;
    let mut blocks = args
        .children()
        .filter(|c| c.kind() == SyntaxKind::ContentBlock);
    let block = blocks.next()?;
    blocks.next().is_none().then_some(block)
}

/// Where the text of an element of the line is written, between its
/// delimiters.
pub(crate) fn body(node: &LinkedNode<'_>) -> Option<Range<usize>> {
    if let Some((_, body)) = emphasis(node) {
        return Some(body);
    }
    if node.kind() == SyntaxKind::Raw {
        let raw = node.get().cast::<ast::Raw<'_>>()?;
        // In code it is a value, such as a call's argument.
        if raw.block() || node.parent_kind() != Some(SyntaxKind::Markup) {
            return None;
        }
        let open = node.children().next()?.range();
        let close = node.children().next_back()?.range();
        return (open.end <= close.start).then_some(open.end..close.start);
    }
    let block = inline_call(node)?;
    let range = block.range();
    (range.len() >= 2).then_some(range.start + 1..range.end - 1)
}

/// An element with the `#` before it and the semicolon that ends it.
pub(crate) fn unit(node: &LinkedNode<'_>) -> Range<usize> {
    let mut range = node.range();
    if node.prev_sibling_kind() == Some(SyntaxKind::Hash) {
        range.start -= 1;
        if let Some(next) = next(node)
            && next.kind() == SyntaxKind::Semicolon
        {
            range.end = next.range().end;
        }
    }
    range
}

/// The node after one among its siblings, spaces too.
fn next<'a>(node: &LinkedNode<'a>) -> Option<LinkedNode<'a>> {
    let end = node.range().end;
    node.parent()?
        .children()
        .find(|c| c.offset() >= end && c.offset() > node.offset())
}

/// Whether a label follows an element, which would go to what stands before
/// it once the element is gone.
fn labelled(node: &LinkedNode<'_>) -> bool {
    let mut after = next(node);
    while let Some(n) = after {
        match n.kind() {
            SyntaxKind::Space | SyntaxKind::Semicolon => after = next(&n),
            kind => return kind == SyntaxKind::Label,
        }
    }
    false
}

/// The markup of the block that holds a selection, outside the elements of
/// the line it stands in; none where the selection lies inside a string, a
/// formula or other code.
fn outer<'a>(
    root: &LinkedNode<'a>,
    text: &str,
    range: &Range<usize>,
    deleted: bool,
) -> Option<LinkedNode<'a>> {
    let mut path = vec![root.clone()];
    while let Some(child) = path.last()?.children().find(|c| {
        let r = c.range();
        r.start <= range.start && range.end <= r.end
    }) {
        path.push(child);
    }
    let mut below = path.len();
    let mut found = None;
    for (i, node) in path.iter().enumerate().rev() {
        if node.kind() == SyntaxKind::Markup {
            let inline = path[..i]
                .iter()
                .rev()
                .find(|n| !matches!(n.kind(), SyntaxKind::Args | SyntaxKind::ContentBlock))
                .is_some_and(|n| {
                    body(n).is_some_and(|b| b.start <= range.start && range.end <= b.end)
                });
            if found.is_none() {
                below = i + 1;
            }
            found = Some(node.clone());
            if !inline {
                break;
            }
        }
    }
    // What the selection lies strictly inside, of the innermost markup.
    let inside = path.get(below).is_some_and(|n| {
        n.range() != *range
            && n.get().children().len() > 0
            && n.kind() != SyntaxKind::Markup
            && body(n).is_none()
            && !is_block_item(n.kind())
            && n.kind() != SyntaxKind::TableRow
    });
    // Part of raw text alone is replaced as it stands.
    let raw = path.get(below).is_some_and(|n| {
        n.kind() == SyntaxKind::Raw
            && body(n).is_some_and(|b| {
                let blank = |r: Range<usize>| text[r].trim().is_empty();
                b.start <= range.start
                    && range.end <= b.end
                    && b != *range
                    && !(deleted && blank(b.start..range.start) && blank(range.end..b.end))
            })
    });
    if inside || raw { None } else { found }
}

struct Selection<'a> {
    text: &'a str,
    range: &'a Range<usize>,
    shown: Shown<'a>,
    /// Whether letters are typed in its place.
    typed: bool,
    /// Whether a backtick is among them, which raw text cannot take.
    backtick: bool,
    schemas: &'a dyn Schemas,
    /// What goes, in order.
    cuts: Vec<Range<usize>>,
    /// Where typed text goes if not in place of the first cut: beside raw
    /// text that cannot take it.
    after: Option<usize>,
    /// Whether typed text goes inside raw text, in place of the first cut.
    in_raw: bool,
    /// Whether the end of an address is among what goes.
    link: bool,
}

impl Selection<'_> {
    /// Whether every letter of `range` is shown.
    fn shows(&self, range: &Range<usize>) -> bool {
        let Some(ranges) = self.shown.ranges else {
            return true;
        };
        self.text[range.clone()]
            .char_indices()
            .filter(|(_, c)| !c.is_whitespace())
            .all(|(i, _)| ranges.iter().any(|r| r.contains(&(range.start + i))))
    }

    /// Takes the text of a leaf, whole or the part selected.
    fn letters(&mut self, range: Range<usize>) -> Result<(), EditError> {
        if !self.shows(&range) {
            return Err(EditError::NotShown(self.range.clone()));
        }
        self.cuts.push(range);
        Ok(())
    }

    /// Takes a formula, a reference or a call, which must go whole.
    fn object(&mut self, node: &LinkedNode<'_>) -> Result<(), EditError> {
        let unit = unit(node);
        let r = node.range();
        let call = unit.start < r.start;
        // The caret beside a call may stand behind its `#`.
        let whole = self.range.start <= r.start && r.end <= self.range.end;
        let shown = self.shown.ranges.is_none_or(|ranges| {
            ranges.iter().any(|s| {
                if call {
                    s.start <= r.start && r.end <= s.end
                } else {
                    s.start < r.end && r.start < s.end
                }
            })
        });
        if !whole || !shown || !self.shown.objects || labelled(node) {
            return Err(EditError::NotShown(self.range.clone()));
        }
        self.cuts.push(unit);
        Ok(())
    }

    /// Takes what the selection holds of markup; whether anything but
    /// blanks is left of it.
    fn markup(&mut self, markup: &LinkedNode<'_>) -> Result<bool, EditError> {
        let mut left = false;
        for node in markup.children() {
            let r = node.range();
            let kind = node.kind();
            if r.end <= self.range.start || r.start >= self.range.end {
                left |= !matches!(kind, SyntaxKind::Space | SyntaxKind::Parbreak);
                continue;
            }
            let part = r.start.max(self.range.start)..r.end.min(self.range.end);
            match kind {
                SyntaxKind::Text | SyntaxKind::Link => {
                    self.link |= kind == SyntaxKind::Link;
                    left |= !self.text[r.start..part.start].trim().is_empty()
                        || !self.text[part.end..r.end].trim().is_empty();
                    self.letters(part)?;
                }
                // One character written as several goes whole.
                SyntaxKind::Escape | SyntaxKind::Shorthand | SyntaxKind::SmartQuote => {
                    self.letters(r)?;
                }
                SyntaxKind::Linebreak => self.cuts.push(r),
                SyntaxKind::Space => {
                    if self.text[part.clone()].contains('\n')
                        && ends_block(self.text, self.schemas, &node)
                    {
                        return Err(EditError::AcrossBlocks(self.range.clone()));
                    }
                    self.cuts.push(part);
                }
                SyntaxKind::Strong | SyntaxKind::Emph | SyntaxKind::Raw => {
                    left |= self.element(&node)?;
                }
                SyntaxKind::Equation | SyntaxKind::TexEquation => {
                    let block = node
                        .get()
                        .cast::<ast::Equation<'_>>()
                        .is_some_and(ast::Equation::block)
                        || node
                            .get()
                            .cast::<ast::TexEquation<'_>>()
                            .is_some_and(ast::TexEquation::block);
                    if block {
                        return Err(EditError::AcrossBlocks(self.range.clone()));
                    }
                    self.object(&node)?;
                }
                SyntaxKind::Ref => self.object(&node)?,
                // With what stands behind and before them.
                SyntaxKind::Hash => {
                    if self.range.end <= r.end {
                        return Err(EditError::NotShown(self.range.clone()));
                    }
                }
                // It goes with the call it ends, or stays with it.
                SyntaxKind::Semicolon => {}
                SyntaxKind::FuncCall if inline_call(&node).is_some() => {
                    left |= self.element(&node)?;
                }
                SyntaxKind::FuncCall if !has_content(&node) => self.object(&node)?,
                SyntaxKind::Parbreak | SyntaxKind::TableRow => {
                    return Err(EditError::AcrossBlocks(self.range.clone()));
                }
                _ if is_block_item(kind) => {
                    return Err(EditError::AcrossBlocks(self.range.clone()));
                }
                _ => return Err(EditError::NotShown(self.range.clone())),
            }
        }
        Ok(left)
    }

    /// Takes what the selection holds of an element of the line, the whole
    /// element where that is all its text; whether anything of it is left.
    fn element(&mut self, node: &LinkedNode<'_>) -> Result<bool, EditError> {
        let Some(body) = body(node) else {
            return Err(EditError::NotShown(self.range.clone()));
        };
        let from = self.cuts.len();
        let raw = node.kind() == SyntaxKind::Raw;
        let mut left = false;
        if raw {
            let part = body.start.max(self.range.start)..body.end.min(self.range.end);
            if part.start < part.end {
                left = !self.text[body.start..part.start].trim().is_empty()
                    || !self.text[part.end..body.end].trim().is_empty();
                self.letters(part)?;
            }
        } else {
            let markup = match inline_call(node) {
                Some(block) => block.children().find(|c| c.kind() == SyntaxKind::Markup),
                None => node.children().find(|c| c.kind() == SyntaxKind::Markup),
            };
            if let Some(markup) = markup {
                left = self.markup(&markup)?;
            }
        }
        // Only its delimiters are selected.
        if self.cuts.len() == from {
            return Ok(true);
        }
        let first = from == 0 && self.typed;
        if left {
            if first && raw && !self.backtick {
                self.in_raw = true;
            } else if first && raw {
                // Behind what is left of it, or before it.
                let head = &self.text[body.start..body.start.max(self.range.start)];
                self.after = Some(if head.trim().is_empty() {
                    node.offset()
                } else {
                    node.range().end
                });
            }
            return Ok(true);
        }
        // What is typed takes the look of the first letter selected.
        if first && !raw {
            return Ok(true);
        }
        if labelled(node) {
            return Err(EditError::NotShown(self.range.clone()));
        }
        let mut blanks = Vec::new();
        let mut at = body.start;
        for cut in self.cuts.drain(from..) {
            blanks.extend((at < cut.start).then_some(at..cut.start));
            at = cut.end;
        }
        blanks.extend((at < body.end).then_some(at..body.end));
        // Of the markup inside that stays, as that of emphasis whose
        // delimiters alone were selected, only the blanks.
        blanks.retain(|b| self.text[b.clone()].trim().is_empty());
        self.cuts.extend(without(unit(node), &blanks));
        Ok(false)
    }
}

/// Whether the line break in a space ends a block: a heading, an item, a
/// table row or a call that makes a block stands beside it.
pub(crate) fn ends_block(text: &str, schemas: &dyn Schemas, space: &LinkedNode<'_>) -> bool {
    let Some(parent) = space.parent() else {
        return true;
    };
    let siblings: Vec<_> = parent.children().collect();
    let Some(i) = siblings.iter().position(|s| s.offset() == space.offset()) else {
        return true;
    };
    let at = |i: Option<usize>| i.and_then(|i| siblings.get(i));
    let is_item = |n: &LinkedNode<'_>| is_block_item(n.kind()) || n.kind() == SyntaxKind::TableRow;
    if at(i.checked_sub(1)).is_some_and(is_item) || at(Some(i + 1)).is_some_and(is_item) {
        return true;
    }
    let ends = |n: Option<&LinkedNode<'_>>| {
        n.is_none_or(|n| {
            n.kind() == SyntaxKind::Parbreak
                || n.kind() == SyntaxKind::Space && text[n.range()].contains('\n')
        })
    };
    let hash = |i: Option<usize>| at(i).is_some_and(|n| n.kind() == SyntaxKind::Hash);
    // Past the semicolon of a call.
    let semicolon =
        |i: usize| usize::from(at(Some(i)).is_some_and(|n| n.kind() == SyntaxKind::Semicolon));
    let end = i - usize::from(i > 0 && semicolon(i - 1) == 1);
    let before = end >= 2
        && hash(Some(end - 2))
        && is_block(
            text,
            schemas,
            &siblings[end - 1],
            ends(at((end - 2).checked_sub(1))),
        );
    let after = hash(Some(i + 1))
        && at(Some(i + 2))
            .is_none_or(|n| is_block(text, schemas, n, ends(at(Some(i + 3 + semicolon(i + 3))))));
    before || after
}

/// Whether what a `#` embeds stands alone on its lines.
pub(crate) fn stands_alone(text: &str, node: &LinkedNode<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    let ends = |n: Option<&LinkedNode<'_>>| {
        n.is_none_or(|n| {
            n.kind() == SyntaxKind::Parbreak
                || n.kind() == SyntaxKind::Space && text[n.range()].contains('\n')
        })
    };
    let unit = unit(node);
    let siblings: Vec<_> = parent.children().collect();
    ends(siblings.iter().rfind(|s| s.range().end <= unit.start))
        && ends(siblings.iter().find(|s| s.offset() >= unit.end))
}

/// Whether what a `#` embeds makes a block: a call by its element's
/// kind, anything else where it stands alone on its lines.
pub(crate) fn is_block(
    text: &str,
    schemas: &dyn Schemas,
    node: &LinkedNode<'_>,
    alone: bool,
) -> bool {
    if inline_call(node).is_some() {
        return false;
    }
    let schema = (node.kind() == SyntaxKind::FuncCall)
        .then(|| node.children().next())
        .flatten()
        .and_then(|callee| schemas.element(&text[callee.range()]));
    schema.map_or(alone, |s| {
        !matches!(s.kind, ElementKind::Inline | ElementKind::Note)
    })
}

/// Whether a call has content among its arguments, which the pages may show
/// elsewhere or not at all, as a footnote's.
pub(crate) fn has_content(node: &LinkedNode<'_>) -> bool {
    node.children()
        .any(|c| c.kind() == SyntaxKind::ContentBlock || has_content(&c))
}

/// The part of the markup around a selection up to the paragraph breaks and
/// blocks beside it.
pub(crate) fn region(outer: &LinkedNode<'_>, range: &Range<usize>) -> Range<usize> {
    let mut region = outer.range();
    for node in outer.children() {
        if node.kind() == SyntaxKind::Parbreak {
            if node.range().end <= range.start {
                region.start = node.range().end;
            } else if node.offset() >= range.end {
                region.end = node.offset();
                break;
            }
        }
    }
    region
}

/// The lines the cuts leave nothing on but blanks, with the break after
/// them.
fn whole_line(text: &str, cuts: &[Range<usize>]) -> Option<Range<usize>> {
    let (first, last) = (cuts.first()?.start, cuts.last()?.end);
    let start = text[..first].rfind('\n').map_or(0, |i| i + 1);
    let end = last + text[last..].find('\n')? + 1;
    let mut at = start;
    for cut in cuts {
        if !text[at..cut.start].trim().is_empty() {
            return None;
        }
        at = cut.end;
    }
    text[at..end].trim().is_empty().then_some(start..end)
}

/// The blanks behind the cuts where they leave nothing before them on their
/// line.
fn indent_left(text: &str, cuts: &[Range<usize>]) -> Range<usize> {
    let (Some(first), Some(last)) = (cuts.first(), cuts.last()) else {
        return 0..0;
    };
    let line = text[..first.start].rfind('\n').map_or(0, |i| i + 1);
    if !text[line..first.start].trim().is_empty() {
        return 0..0;
    }
    let rest = &text[last.end..];
    last.end..last.end + (rest.len() - rest.trim_start_matches([' ', '\t']).len())
}

/// Escapes what would become the marker of a heading, an item or a table
/// row once it starts a line or the markup `block`: the hyphen
/// of `Speed - fast` without its first word. A marker that is one already
/// stays. The edits start at `first`.
pub(crate) fn keep_text(
    text: &str,
    root: &SyntaxNode,
    edits: &mut Edits,
    block: &Range<usize>,
    first: usize,
) {
    // Of what goes past the block, nothing is known.
    if edits.iter().any(|e| e.range.end > block.end) {
        return;
    }
    // A table's cell ends where its markup does, not with the line.
    let text = &text[..block.end];
    let line = text[..first].rfind('\n').map_or(0, |i| i + 1);
    let line = line.max(block.start);
    let end = text[first..].find('\n').map_or(text.len(), |i| first + i);
    // One that stood there as text before is none in this place: `1.` in a
    // heading, `-` in a table's cell.
    let was = block_marker(&text[line..end]).map(|i| line + i);
    // The line as it will be, each character with where it stands now.
    let mut now = String::new();
    let mut places = Vec::new();
    let mut at = line;
    for edit in edits.iter() {
        if edit.range.start > end {
            break;
        }
        now.push_str(&text[at..edit.range.start]);
        places.extend((at..edit.range.start).map(Some));
        now.push_str(&edit.text);
        places.extend(edit.text.bytes().map(|_| None));
        at = edit.range.end;
    }
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    now.push_str(&text[at..end]);
    places.extend((at..end).map(Some));
    let marker = block_marker(&now).and_then(|i| places.get(i).copied()?);
    if let Some(place) = marker
        && was != marker
        && LinkedNode::new(root)
            .leaf_at(place, Side::After)
            .is_some_and(|leaf| {
                leaf.kind() == SyntaxKind::Text && leaf.parent_kind() == Some(SyntaxKind::Markup)
            })
    {
        edits.insert(place, "\\");
    }
}

/// A letter of a text with the markup it stands in.
pub(crate) struct Letter {
    pub(crate) at: usize,
    pub(crate) letter: char,
    /// The elements around it, outermost first, and its kind unless it is
    /// text.
    pub(crate) look: Rc<[EcoString]>,
    /// Whether it is part of an address.
    link: bool,
}

/// The letters of `range`, delimiters of the elements of the line left out.
pub(crate) fn letters(text: &str, root: &LinkedNode<'_>, range: &Range<usize>) -> Vec<Letter> {
    fn walk(
        text: &str,
        node: &LinkedNode<'_>,
        range: &Range<usize>,
        look: &mut Vec<EcoString>,
        out: &mut Vec<Letter>,
    ) {
        let r = node.range();
        if r.end <= range.start || r.start >= range.end {
            return;
        }
        let kind = node.kind();
        if node.get().children().len() == 0 {
            let link = kind == SyntaxKind::Link;
            let mut skip = 0;
            let leaf = node.get().leaf_text();
            let plain = match kind {
                SyntaxKind::Space
                | SyntaxKind::Parbreak
                | SyntaxKind::Hash
                | SyntaxKind::LeftBracket
                | SyntaxKind::RightBracket => return,
                SyntaxKind::Star | SyntaxKind::Underscore
                    if matches!(
                        node.parent_kind(),
                        Some(SyntaxKind::Strong | SyntaxKind::Emph)
                    ) =>
                {
                    return;
                }
                SyntaxKind::Escape => {
                    skip = usize::from(leaf.chars().count() == 2);
                    true
                }
                SyntaxKind::Text | SyntaxKind::Link | SyntaxKind::SmartQuote => true,
                _ => false,
            };
            if !plain {
                look.push(eco_format!("{kind:?}"));
            }
            let around: Rc<[EcoString]> = look.as_slice().into();
            if !plain {
                look.pop();
            }
            for (i, letter) in leaf.char_indices().filter(|(i, _)| *i >= skip) {
                if !letter.is_whitespace() {
                    out.push(Letter {
                        at: r.start + i,
                        letter,
                        look: around.clone(),
                        link,
                    });
                }
            }
            return;
        }
        let call = inline_call(node);
        let name = match kind {
            SyntaxKind::Markup | SyntaxKind::ContentBlock => None,
            SyntaxKind::Strong => Some("strong".into()),
            SyntaxKind::Emph => Some("emph".into()),
            _ => match &call {
                // Its name and arguments up to its body.
                Some(block) => Some(text[r.start..block.offset()].into()),
                None => Some(eco_format!("{kind:?}")),
            },
        };
        let named = name.is_some();
        look.extend(name);
        match call {
            Some(block) => walk(text, &block, range, look, out),
            None => node
                .children()
                .for_each(|c| walk(text, &c, range, look, out)),
        }
        if named {
            look.pop();
        }
    }
    let mut out = Vec::new();
    walk(text, root, range, &mut Vec::new(), &mut out);
    out
}

/// How many paragraph breaks lie in a range.
fn parbreaks(node: &LinkedNode<'_>, range: &Range<usize>) -> usize {
    let r = node.range();
    if r.end <= range.start || r.start >= range.end {
        return 0;
    }
    if node.kind() == SyntaxKind::Parbreak {
        // One at the range's edge is not of the block.
        return usize::from(range.start < r.start && r.end < range.end);
    }
    node.children().map(|c| parbreaks(&c, range)).sum()
}
