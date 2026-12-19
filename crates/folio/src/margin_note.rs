//! Margin notes on the page (SPEC §7.6, §12.4, "Editing objects"; #150):
//! a click in a page's margin column adds a sidenote anchored at the end
//! of the body line beside it, and a sidenote or margin figure dragged
//! onto the body is anchored again where its handle is dropped.
//!
//! Both answer places in source: [`add_place`] the byte a new note's call
//! is inserted at, [`move_place`] the byte a note's call moves to. The
//! anchor is the end of the body line nearest the pointer down the page
//! ([`anchor`]), after the word that line ends in, so a note is only ever
//! anchored after text written as it is shown, in markup.

use std::ops::Range;

use ecow::EcoString;
use folio_component::{Abs, Point, Rect};

use folio_syntax::{FileId, LinkedNode, Side, Source, SyntaxKind};
use icu_segmenter::WordSegmenter;
use icu_segmenter::options::WordBreakInvariantOptions;

use crate::caret::CaretMap;
use crate::diag::Files;
use crate::float_drag::Frame;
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
    /// The anchor is inside the note itself, or where it already stands.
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
    files: &dyn Files,
    caret: &CaretMap,
    frame: &Frame,
    page: usize,
    point: Point,
) -> Result<(EcoString, usize), NoteError> {
    let margin = frame.margin.ok_or(NoteError::NotInMargin)?;
    if !contains(margin, point) {
        return Err(NoteError::NotInMargin);
    }
    let (stop, at) = anchor(files, caret, frame, page, point).ok_or(NoteError::NoAnchor)?;
    let found = caret.stop(stop).ok_or(NoteError::NoAnchor)?;
    let path = caret.path(found).ok_or(NoteError::NoAnchor)?;
    Ok((path.into(), at))
}

/// Where a note dropped at `point` of page `page` is anchored: the caret
/// stop at the end of the body line nearest the point down the page, and
/// the byte its call goes to, after the last word that line ends in.
///
/// A body line is one that stands within the page's body, of text written
/// in markup, outside notes (`footnote`, `sidenote`, `marginfigure`) and
/// outside loops, functions and bindings, which may show it more than once
/// or nowhere; the nearest such line is taken.
pub fn anchor(
    files: &dyn Files,
    caret: &CaretMap,
    frame: &Frame,
    page: usize,
    point: Point,
) -> Option<(usize, usize)> {
    anchor_in(files, caret, frame, page, point, |_, _, _| true)
}

/// [`anchor`] among the places `accept` takes (a file, its source and a
/// byte in it).
fn anchor_in(
    files: &dyn Files,
    caret: &CaretMap,
    frame: &Frame,
    page: usize,
    point: Point,
    accept: impl Fn(FileId, &Source, usize) -> bool,
) -> Option<(usize, usize)> {
    let mut lines = caret.line_ends(page, frame.body);
    let distance = |low: Abs, high: Abs, at: Abs| (low - at).max(at - high).max(Abs::zero());
    // Nearest down the page, then across it, so that of lines level with
    // the point in two columns the one nearer the point is taken.
    lines.sort_by_key(|&(rect, _)| {
        (
            distance(rect.origin.y, rect.origin.y + rect.size.height, point.y),
            distance(rect.origin.x, rect.origin.x + rect.size.width, point.x),
        )
    });
    lines.into_iter().find_map(|(_, stop)| {
        let found = caret.stop(stop)?;
        let source = files.source(found.file)?;
        let at = word_end(source.text(), found.offset);
        (anchorable(&source, at) && accept(found.file, &source, at)).then_some((stop, at))
    })
}

/// Where the note `element` (by its index among `handles`' elements)
/// moves when dropped at `point` of page `page`: the file its call is
/// written in, the bytes that move (its call with the `#` before it, and
/// a label written after it, which names the note), the byte they move
/// to and the caret stop it is beside, among the lines of the note's own
/// file. A drop where the note already stands is [`NoteError::InsideItself`].
pub fn move_place(
    files: &dyn Files,
    handles: &Handles,
    caret: &CaretMap,
    frame: &Frame,
    element: usize,
    page: usize,
    point: Point,
) -> Result<(EcoString, Range<usize>, usize, usize), NoteError> {
    if element >= handles.len() || !NOTES.contains(&handles.name(element)) {
        return Err(NoteError::NotANote);
    }
    let span = handles.span(element);
    let id = span.id().ok_or(NoteError::NotANote)?;
    let source = files.source(id).ok_or(NoteError::NotANote)?;
    let moved = embedded(&source, span).ok_or(NoteError::NotANote)?;
    let path = files.path(id).ok_or(NoteError::NotANote)?;
    // Lines of its own file only, under the same variant and step
    // conditions, so that a move changes no build's notes but where they
    // stand.
    let call = source.find(span).ok_or(NoteError::NotANote)?;
    let own = gates(&call);
    let (stop, to) = anchor_in(files, caret, frame, page, point, |file, source, at| {
        file == id
            && LinkedNode::new(source.root())
                .leaf_at(at, Side::Before)
                .is_some_and(|leaf| gates(&leaf) == own)
    })
    .ok_or(NoteError::NoAnchor)?;
    if moved.start <= to && to <= moved.end {
        return Err(NoteError::InsideItself);
    }
    Ok((path, moved, to, stop))
}

/// The bytes of an embedded call written once in markup (`#sidenote[..]`,
/// its `#` included), with the space and label after it where a label
/// follows; `None` for a call in code, or in a loop, a function or a
/// binding, whose move would change what every use shows.
fn embedded(source: &Source, span: folio_syntax::Span) -> Option<Range<usize>> {
    let call = source.find(span)?;
    if call.kind() != SyntaxKind::FuncCall {
        return None;
    }
    let hash = call.prev_sibling_with_trivia()?;
    if hash.kind() != SyntaxKind::Hash || hash.parent_kind() != Some(SyntaxKind::Markup) {
        return None;
    }
    if outside_markup(&call) {
        return None;
    }
    let mut end = call.range().end;
    let mut next = call.next_sibling_with_trivia();
    if next
        .as_ref()
        .is_some_and(|n| n.kind() == SyntaxKind::Space && !n.get().leaf_text().contains('\n'))
    {
        next = next.and_then(|n| n.next_sibling_with_trivia());
    }
    if let Some(label) = next.filter(|n| n.kind() == SyntaxKind::Label) {
        end = label.range().end;
    }
    Some(hash.offset()..end)
}

/// Whether a note's call can be written at a byte: after text of markup,
/// outside notes, raw text, strings, maths, loops, functions and
/// bindings.
fn anchorable(source: &Source, at: usize) -> bool {
    let root = LinkedNode::new(source.root());
    let Some(leaf) = root.leaf_at(at, Side::Before) else {
        return false;
    };
    leaf.kind() == SyntaxKind::Text
        && leaf.parent_kind() == Some(SyntaxKind::Markup)
        && !outside_markup(&leaf)
}

/// The conditions a node stands under, outermost last: the `#if`
/// conditionals and the variant and step calls around it (SPEC §6.1,
/// §10.1), by their bytes, which decide in which builds and steps it shows.
fn gates(node: &LinkedNode<'_>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut up = node.parent().cloned();
    while let Some(n) = up {
        let gate = match n.kind() {
            SyntaxKind::Conditional => true,
            SyntaxKind::FuncCall => n
                .children()
                .next()
                .is_some_and(|callee| GATES.contains(&callee.get().leaf_text().as_str())),
            _ => false,
        };
        if gate {
            out.push(n.range());
        }
        up = n.parent().cloned();
    }
    out
}

/// The calls whose body shows in some builds or steps only.
const GATES: &[&str] = &["in-variant", "except-variant", "only", "uncover", "live"];

/// Whether a node stands inside something a note's call may not be
/// written in or moved out of: a note, raw text, a string, maths, a loop,
/// a function or a binding.
fn outside_markup(node: &LinkedNode<'_>) -> bool {
    let mut up = node.parent().cloned();
    while let Some(n) = up {
        match n.kind() {
            SyntaxKind::ForLoop
            | SyntaxKind::WhileLoop
            | SyntaxKind::Closure
            | SyntaxKind::LetBinding
            | SyntaxKind::Raw
            | SyntaxKind::Str
            | SyntaxKind::Equation => return true,
            SyntaxKind::FuncCall
                if n.children().next().is_some_and(|callee| {
                    matches!(
                        callee.get().leaf_text().as_str(),
                        "footnote" | "sidenote" | "marginfigure"
                    )
                }) =>
            {
                return true;
            }
            _ => {}
        }
        up = n.parent().cloned();
    }
    false
}

/// The end of the word a byte stands inside, or the byte itself between
/// words, by UAX #29 within its line of source: a line broken inside a
/// word (at a hyphen it adds) ends mid-word, and a note anchored there
/// would split it. A word joined to the next by a hyphen (`well-known`)
/// ends after the next.
fn word_end(text: &str, at: usize) -> usize {
    if !text.is_char_boundary(at) {
        return at;
    }
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let line = &text[start..end];
    let segmenter =
        WordSegmenter::new_for_non_complex_scripts(WordBreakInvariantOptions::default());
    let breaks: Vec<usize> = segmenter.segment_str(line).collect();
    let mut at = at - start;
    loop {
        let Some(&next) = breaks.iter().find(|&&b| b >= at) else {
            return start + at;
        };
        at = next;
        let hyphen = |c: Option<char>| matches!(c, Some('-' | '\u{2010}'));
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let mut before = line[..at].chars().rev();
        let mut after = line[at..].chars();
        let (b1, b2) = (before.next(), before.next());
        let (a1, a2) = (after.next(), after.next());
        // At the hyphen of a compound, on either side of it.
        let joined = (hyphen(b1) && word(b2) && word(a1)) || (word(b1) && hyphen(a1) && word(a2));
        if !joined {
            return start + at;
        }
        at += 1;
    }
}

fn contains(rect: Rect, point: Point) -> bool {
    rect.origin.x <= point.x
        && point.x <= rect.origin.x + rect.size.width
        && rect.origin.y <= point.y
        && point.y <= rect.origin.y + rect.size.height
}

#[cfg(test)]
mod tests {
    use super::word_end;

    #[test]
    fn a_line_broken_inside_a_word_anchors_after_the_word() {
        assert_eq!(word_end("transformation of", 5), "transformation".len());
        assert_eq!(word_end("zażółć jaźń", "zaż".len()), "zażółć".len());
        assert_eq!(word_end("energy. Next", "energy.".len()), "energy.".len());
        assert_eq!(word_end("end", 3), 3);
        assert_eq!(word_end("x", 0), 0);
        // A line broken after the hyphen of a compound ends after it.
        assert_eq!(
            word_end("well-known fact", "well-".len()),
            "well-known".len()
        );
        assert_eq!(word_end("well-known fact", 2), "well-known".len());
        // A combining accent belongs to its letter.
        let decomposed = "cafe\u{301}s here";
        assert_eq!(word_end(decomposed, 2), "cafe\u{301}s".len());
    }
}
