//! Text patches and their inverses (SPEC §12.4, "Undo").

use std::ops::Range;

use folio_syntax::fmt::Edits;

use crate::EditError;

/// Edits of one text together with the edits that undo them.
///
/// The forward edits are ranges of the text before the patch; the inverse
/// edits are ranges of the text after it. Applying one and then the other
/// gives back the same bytes, which is what makes undo exact.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Patch {
    forward: Edits,
    inverse: Edits,
}

impl Patch {
    /// The patch that makes `edits` on `text`, with its inverse. Edits
    /// that replace bytes with the same bytes are left out.
    ///
    /// Fails if an edit reaches past the end of `text` or does not start
    /// and end at character boundaries.
    pub fn new(text: &str, edits: Edits) -> Result<Self, EditError> {
        let mut forward = Edits::new();
        let mut inverse = Edits::new();
        // How far the text after the edits made so far has moved.
        let mut shift: isize = 0;
        for edit in &edits {
            check_range(text, &edit.range)?;
            if text[edit.range.clone()] == *edit.text {
                continue;
            }
            forward.replace(edit.range.clone(), edit.text.clone());
            let start = edit.range.start.wrapping_add_signed(shift);
            inverse.replace(start..start + edit.text.len(), &text[edit.range.clone()]);
            shift += edit.text.len() as isize - edit.range.len() as isize;
        }
        Ok(Self { forward, inverse })
    }

    /// The edits that make the patch, on the text before it.
    pub fn forward(&self) -> &Edits {
        &self.forward
    }

    /// The edits that undo the patch, on the text after it.
    pub fn inverse(&self) -> &Edits {
        &self.inverse
    }

    /// The patch that undoes this one.
    pub fn inverted(&self) -> Self {
        Self {
            forward: self.inverse.clone(),
            inverse: self.forward.clone(),
        }
    }

    /// Whether the patch changes nothing.
    pub fn is_empty(&self) -> bool {
        self.forward.is_empty()
    }
}

/// Checks that a range lies in a text and on character boundaries.
pub(crate) fn check_range(text: &str, range: &Range<usize>) -> Result<(), EditError> {
    if range.start > range.end || range.end > text.len() {
        return Err(EditError::OutOfBounds(range.clone()));
    }
    if !text.is_char_boundary(range.start) || !text.is_char_boundary(range.end) {
        return Err(EditError::NotCharBoundary(range.clone()));
    }
    Ok(())
}

/// The smallest single edit that turns `old` into `new`: the bytes between
/// their common prefix and common suffix, on character boundaries.
pub(crate) fn diff(old: &str, new: &str) -> Edits {
    let mut edits = Edits::new();
    if old == new {
        return edits;
    }
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let room = old.len().min(new.len()) - prefix;
    let mut suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    edits.replace(prefix..old.len() - suffix, &new[prefix..new.len() - suffix]);
    edits
}
