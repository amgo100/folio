//! Labels set on an element (SPEC §4.5, §12.4, #160), so that a reference
//! can name it without its label being typed: `<fig:wave>` after a call or
//! an equation, at the end of a heading's line, or at the end of a list
//! item's first line (D-348-1), before a comment that ends it. A label
//! already written there is replaced, or removed with the spaces before it.

use std::ops::Range;

use ecow::eco_format;
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, Side, SyntaxKind, is_valid_label_literal_id};

use crate::EditError;
use crate::patch::check_range;
use crate::transaction::Transaction;

/// Whether `label` may be written as `<label>`: letters, digits, `_`, `:`
/// and `-`, as the lexer reads a label.
pub fn is_label(label: &str) -> bool {
    is_valid_label_literal_id(label)
}

impl Transaction<'_> {
    /// Sets the label of the element written at `range` (as the inspector
    /// gives an element's bytes) to `label`, or removes it with `None`.
    ///
    /// Refused for an element a loop, a function or a binding writes, whose
    /// every instance would take the label, and for a label written
    /// otherwise (an `id:` field), which a rename changes.
    pub fn set_label(&mut self, range: Range<usize>, label: Option<&str>) -> Result<(), EditError> {
        check_range(self.text(), &range)?;
        let invalid = |message| EditError::InvalidValue {
            field: "label".into(),
            message,
        };
        if let Some(label) = label
            && !is_label(label)
        {
            return Err(invalid(eco_format!(
                "`{label}` is not a label: letters, digits, `_`, `:` and `-`"
            )));
        }
        let text = self.text();
        let root = LinkedNode::new(self.source().root());
        // A heading or list item starting at the element's bytes, labelled
        // on its first line; and whether a loop, a function or a binding
        // writes the element.
        let mut line_item = None;
        let mut node = root.leaf_at(range.start + 1, Side::Before);
        while let Some(n) = node {
            if matches!(
                n.kind(),
                SyntaxKind::ForLoop
                    | SyntaxKind::WhileLoop
                    | SyntaxKind::Closure
                    | SyntaxKind::LetBinding
            ) {
                return Err(invalid(
                    "a loop, function or binding writes this element, so each element it \
                     writes would take the label: edit its source"
                        .into(),
                ));
            }
            if line_item.is_none()
                && n.offset() == range.start
                && matches!(
                    n.kind(),
                    SyntaxKind::Heading
                        | SyntaxKind::ListItem
                        | SyntaxKind::EnumItem
                        | SyntaxKind::TermItem
                )
            {
                line_item = Some(n.clone());
            }
            node = n.parent().cloned();
        }
        // The label written there already, and where a new one goes.
        let (existing, at) = if let Some(element) = &line_item {
            let first_line = text[range.clone()]
                .find('\n')
                .map_or(range.end, |n| range.start + n);
            // The last leaf of the first line that is not a space or comment.
            let mut last: Option<(Range<usize>, SyntaxKind)> = None;
            visit_leaves(element, &mut |leaf| {
                if leaf.offset() < first_line
                    && !matches!(
                        leaf.kind(),
                        SyntaxKind::Space | SyntaxKind::LineComment | SyntaxKind::BlockComment
                    )
                {
                    last = Some((leaf.offset()..leaf.offset() + leaf.len(), leaf.kind()));
                }
            });
            let Some(last) = last else {
                return Err(invalid("this element has no text to label".into()));
            };
            let end = last.0.end;
            // A label in the item's markup, or after the heading's.
            let existing = if last.1 == SyntaxKind::Label {
                Some(last.0)
            } else {
                let rest = &text[end..];
                label_at(
                    text,
                    end + rest.len() - rest.trim_start_matches([' ', '\t']).len(),
                )
            };
            (existing, end)
        } else {
            (existing_after(text, range.end), range.end)
        };
        let mut edits = Edits::new();
        match (existing, label) {
            (Some(old), Some(label)) => edits.replace(old, eco_format!("<{label}>")),
            (Some(old), None) => {
                // With the spaces before it.
                let start = text[..old.start].trim_end_matches([' ', '\t']).len();
                edits.delete(start..old.end);
            }
            (None, Some(label)) => edits.insert(at, eco_format!(" <{label}>")),
            (None, None) => {
                return Err(invalid(
                    "no label is written after this element: one written as a field is changed by a rename".into(),
                ));
            }
        }
        self.edit_checked(edits)
    }
}

/// Calls `f` on each leaf of `node`, in order.
fn visit_leaves(node: &LinkedNode<'_>, f: &mut impl FnMut(&LinkedNode<'_>)) {
    if node.children().len() == 0 {
        f(node);
    }
    for child in node.children() {
        visit_leaves(&child, f);
    }
}

/// The bytes of a label `<..>` written after `at`, past spaces and at most
/// one line break, as markup attaches it.
fn existing_after(text: &str, at: usize) -> Option<Range<usize>> {
    let rest = &text[at..];
    let mut start = at + (rest.len() - rest.trim_start_matches([' ', '\t']).len());
    if let Some(next) = text[start..]
        .strip_prefix('\n')
        .or_else(|| text[start..].strip_prefix("\r\n"))
    {
        start = text.len() - next.trim_start_matches([' ', '\t']).len();
    }
    label_at(text, start)
}

/// The bytes of a label `<name>` starting at `at`.
fn label_at(text: &str, at: usize) -> Option<Range<usize>> {
    let rest = text.get(at..)?.strip_prefix('<')?;
    let close = rest.find('>')?;
    is_label(&rest[..close]).then_some(at..at + close + 2)
}
