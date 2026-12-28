//! Margin notes on the page (SPEC §7.6, §12.4, "Editing objects"; #150):
//! a click in a page's margin column adds a margin note anchored at the
//! end of the body line beside it, and a margin note (a sidenote, a margin
//! figure, or a note a component or the project declares, #1614) dragged
//! onto the body is anchored again where its handle is dropped.
//!
//! Both answer places in source: [`add_place`] the byte a new note's call
//! is inserted at, [`move_place`] the byte a note's call moves to. The
//! anchor is the end of the body line nearest the pointer down the page
//! ([`anchor`]), after the word that line ends in, so a note is only ever
//! anchored after text written as it is shown, in markup.

use std::collections::HashSet;
use std::ops::Range;

use ecow::EcoString;
use folio_component::{Abs, Point, Rect};

use folio_edit::move_markup;
use folio_syntax::fmt::Edits;
use folio_syntax::{FileId, LinkedNode, Side, Source, Span, SyntaxKind};
use icu_segmenter::WordSegmenter;
use icu_segmenter::options::WordBreakInvariantOptions;

use crate::caret::CaretMap;
use crate::diag::Files;
use crate::float_drag::Frame;
use crate::handles::Handles;
use crate::{World, scope};

/// Why a note cannot be added or anchored where asked.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoteError {
    /// The point is not in the page's margin column, or the page has none.
    NotInMargin,
    /// The page shows no body text to anchor a note at.
    NoAnchor,
    /// The element is not a margin note written in a file.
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
            Self::NotANote => "the element is not a margin note written in a file",
            Self::OtherFile => "a note is anchored in the file its call is written in",
            Self::InsideItself => "a note cannot be anchored inside itself",
        })
    }
}

impl std::error::Error for NoteError {}

/// A note to add ([`add_place`]).
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct NewNote<'a> {
    /// The name a call of it writes: `sidenote`, `hint`, `school.recall`.
    pub callee: &'a str,
    /// Whether a content file of the project declares it (`#element`), so
    /// that the name is bound only after the declaration or an import of
    /// it (#1614).
    pub in_project: bool,
}

/// Where a click at `point` of page `page` in its margin column adds a
/// note, an empty call of `note`: the file and byte at the end of the body
/// line nearest the point down the page where the call names that note,
/// which is where the note's call is inserted.
pub fn add_place(
    world: &World,
    handles: &Handles,
    caret: &CaretMap,
    frame: &Frame,
    page: usize,
    point: Point,
    note: NewNote<'_>,
) -> Result<(EcoString, usize), NoteError> {
    let margin = frame.margin.ok_or(NoteError::NotInMargin)?;
    if !contains(margin, point) {
        return Err(NoteError::NotInMargin);
    }
    let NewNote { callee, in_project } = note;
    // Where an empty note's call reads as itself, taking nothing after it,
    // and the name stands for that note: a project's own is a variable, and
    // a variable of the file hides any other.
    let first = callee.split('.').next().unwrap_or(callee);
    let (stop, at) = anchor_in(
        world,
        handles,
        caret,
        frame,
        page,
        point,
        |_, source, at| {
            let bound = scope::binding(world, source, at, first);
            let named = match &bound {
                Some(scope::Binding::Element { name, .. }) => in_project && name == callee,
                Some(_) => false,
                None => !in_project,
            };
            if !named {
                return false;
            }
            let text = source.text();
            let call = format!("#{callee}[]");
            let call = call.as_str();
            reads_whole(
                &[&text[..at], call, &text[at..]].concat(),
                errors(source),
                at,
                call.len(),
            )
        },
    )
    .ok_or(NoteError::NoAnchor)?;
    let found = caret.stop(stop).ok_or(NoteError::NoAnchor)?;
    let path = caret.path(found).ok_or(NoteError::NoAnchor)?;
    Ok((path.into(), at))
}

/// Where a note dropped at `point` of page `page` is anchored: the caret
/// stop at the end of the body line nearest the point down the page, and
/// the byte its call goes to, after the last word that line ends in.
///
/// A body line is one that stands within the page's body, of text written
/// in markup, outside notes (footnotes and margin notes, a project's own
/// among them, as `handles` tells them, #1614) and
/// outside loops, functions and bindings, which may show it more than once
/// or nowhere; the nearest such line is taken.
pub fn anchor(
    files: &dyn Files,
    handles: &Handles,
    caret: &CaretMap,
    frame: &Frame,
    page: usize,
    point: Point,
) -> Option<(usize, usize)> {
    anchor_in(files, handles, caret, frame, page, point, |_, _, _| true)
}

/// [`anchor`] among the places `accept` takes (a file, its source and a
/// byte in it).
fn anchor_in(
    files: &dyn Files,
    handles: &Handles,
    caret: &CaretMap,
    frame: &Frame,
    page: usize,
    point: Point,
    accept: impl Fn(FileId, &Source, usize) -> bool,
) -> Option<(usize, usize)> {
    let notes = handles.note_spans();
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
        if !anchorable(&source, at, &notes) {
            return None;
        }
        let at = past_spans(&source, at);
        accept(found.file, &source, at).then_some((stop, at))
    })
}

/// A margin note's move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteMove {
    /// The file the note's call is written in.
    pub path: EcoString,
    /// The edits of its text: the call taken out, with the `#` before it, a
    /// label after it and the spaces that would otherwise be left behind (a
    /// space before a full stop, or a line of its own), and written at its
    /// anchor, with what keeps the markup beside both places as it was.
    pub edits: Edits,
    /// The caret stop at the end of the line it is anchored at.
    pub stop: usize,
}

/// Where the note `element` (by its index among `handles`' elements)
/// moves when dropped at `point` of page `page`: after the last word of
/// the body line nearest the point among those of its own file, under the
/// same conditions, where its call reads as itself. A drop where it
/// already stands is [`NoteError::InsideItself`].
pub fn move_place(
    world: &World,
    handles: &Handles,
    caret: &CaretMap,
    frame: &Frame,
    element: usize,
    page: usize,
    point: Point,
) -> Result<NoteMove, NoteError> {
    if element >= handles.len() || !handles.is_margin_note(element) {
        return Err(NoteError::NotANote);
    }
    let span = handles.span(element);
    let id = span.id().ok_or(NoteError::NotANote)?;
    let source = Files::source(world, id).ok_or(NoteError::NotANote)?;
    let moved = embedded(&source, span, &handles.note_spans()).ok_or(NoteError::NotANote)?;
    let path = Files::path(world, id).ok_or(NoteError::NotANote)?;
    let text = source.text();
    let remove = removal(text, &moved);
    // Lines of its own file only, under the same conditions, so that a
    // move changes no build's notes but where they stand; a line where the
    // call would read otherwise is passed over, as a click in the margin
    // passes it over.
    let call = source.find(span).ok_or(NoteError::NotANote)?;
    let own = gates(&call);
    // A note the project declares is a variable, so its call is written
    // only where the name it starts with is bound to the same thing.
    let name = call
        .leftmost_leaf()
        .map(|leaf| leaf.get().leaf_text().clone())
        .unwrap_or_default();
    let bound = scope::binding(world, &source, moved.start, &name);
    let had = errors(&source);
    let (stop, to) = anchor_in(
        world,
        handles,
        caret,
        frame,
        page,
        point,
        |file, other, at| {
            if file != id {
                return false;
            }
            gates_at(other, at).is_some_and(|g| g == own)
                && scope::binding(world, other, at, &name) == bound
                && (stands_at(text, &moved, &remove, at)
                    || moves_whole(&source, had, &moved, &remove, at).is_some())
        },
    )
    .ok_or(NoteError::NoAnchor)?;
    if stands_at(text, &moved, &remove, to) {
        return Err(NoteError::InsideItself);
    }
    let edits = moves_whole(&source, had, &moved, &remove, to).ok_or(NoteError::NoAnchor)?;
    Ok(NoteMove { path, edits, stop })
}

/// Whether a note at `moved` already stands at byte `at`: inside what its
/// move takes out, at the end of its line with only punctuation after it,
/// or after the word before it with spaces and at most one line break
/// between (no paragraph break).
fn stands_at(text: &str, moved: &Range<usize>, remove: &Range<usize>, at: usize) -> bool {
    (remove.start <= at && at <= remove.end)
        || (moved.start <= at && at <= moved.end)
        // Before the punctuation that ends the line after it.
        || (at > moved.end
            && text[moved.end..at]
                .chars()
                .all(|c| !c.is_alphanumeric() && c != '\n'))
        || (at < moved.start && {
            let between = &text[at..moved.start];
            between.trim().is_empty() && between.matches('\n').count() <= 1
        })
}

/// What a note's move takes out: its call (`moved`), the line it stands
/// on alone, or the spaces before it where text other than a word follows
/// it (`energy #sidenote[..].`), or after it at a line's start.
fn removal(text: &str, moved: &Range<usize>) -> Range<usize> {
    let line_start = text[..moved.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[moved.end..]
        .find('\n')
        .map_or(text.len(), |i| moved.end + i);
    let before = &text[line_start..moved.start];
    let after = &text[moved.end..line_end];
    let spaces = |s: &str| s.chars().all(|c| matches!(c, ' ' | '\t' | '\r'));
    if spaces(before) && spaces(after) {
        return line_start..(line_end + 1).min(text.len());
    }
    if spaces(before) {
        let gap = after.len() - after.trim_start_matches([' ', '\t', '\r']).len();
        return moved.start..moved.end + gap;
    }
    let gap = before.len() - before.trim_end_matches([' ', '\t']).len();
    let joins = after.chars().next().is_some_and(char::is_alphanumeric);
    if gap > 0 && !joins {
        return moved.start - gap..moved.end;
    }
    moved.clone()
}

/// The bytes of an embedded call written once in markup (`#sidenote[..]`,
/// its `#` included), with the space and label after it where a label
/// follows; `None` for a call in code, or in a loop, a function or a
/// binding, whose move would change what every use shows.
fn embedded(source: &Source, span: Span, notes: &HashSet<Span>) -> Option<Range<usize>> {
    let call = source.find(span)?;
    if call.kind() != SyntaxKind::FuncCall {
        return None;
    }
    let hash = call.prev_sibling_with_trivia()?;
    if hash.kind() != SyntaxKind::Hash || hash.parent_kind() != Some(SyntaxKind::Markup) {
        return None;
    }
    if outside_markup(&call, notes) {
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

/// The edits that take `remove` out and write the call at `moved` (with the
/// `#` before it) at `to` instead, where it reads as the same call there,
/// with no new syntax errors: not taking the brackets or a field access after
/// it as its own. The markup beside both places stays what it was: the bold
/// word of `*bold*#sidenote[..]word` is written as a call.
fn moves_whole(
    source: &Source,
    before: usize,
    moved: &Range<usize>,
    remove: &Range<usize>,
    to: usize,
) -> Option<Edits> {
    let text = source.text();
    let piece = &text[moved.clone()];
    let len = embedded_call_len(piece);
    // The markup of a file with errors is a guess: it is kept only where the
    // move alone would add one.
    let plain = (before > 0).then_some(false);
    plain.into_iter().chain([true]).find_map(|mended| {
        let (edits, at) = move_markup(source, remove.clone(), to, piece, mended);
        reads_whole(&edits.apply(text), before, at, len).then_some(edits)
    })
}

/// The syntax errors of a source.
fn errors(source: &Source) -> usize {
    source.root().errors_and_warnings().0.len()
}

/// Whether `after`, a file's text with an embedded call written at `at`,
/// `len` bytes from its `#`, has no more syntax errors than the file had
/// (`before`) and reads the call there as `len` bytes long.
fn reads_whole(after: &str, before: usize, at: usize, len: usize) -> bool {
    let changed = Source::detached(after);
    if errors(&changed) > before {
        return false;
    }
    let root = LinkedNode::new(changed.root());
    let Some(hash) = root.leaf_at(at, Side::After) else {
        return false;
    };
    let call = hash.next_sibling_with_trivia();
    hash.kind() == SyntaxKind::Hash
        && hash.parent_kind() == Some(SyntaxKind::Markup)
        && call.is_some_and(|c| c.kind() == SyntaxKind::FuncCall && c.range().end == at + len)
}

/// The bytes of a moved piece's call: its `#` and call, without a label
/// after it.
fn embedded_call_len(piece: &str) -> usize {
    let source = Source::detached(piece);
    let root = LinkedNode::new(source.root());
    root.leaf_at(0, Side::After)
        .and_then(|hash| hash.next_sibling_with_trivia())
        .map_or(piece.len(), |call| call.range().end)
}

/// Whether a note's call can be written at a byte: after text of markup,
/// outside notes, raw text, strings, maths, loops, functions and
/// bindings.
fn anchorable(source: &Source, at: usize, notes: &HashSet<Span>) -> bool {
    let root = LinkedNode::new(source.root());
    let Some(leaf) = root.leaf_at(at, Side::Before) else {
        return false;
    };
    matches!(
        leaf.kind(),
        SyntaxKind::Text | SyntaxKind::SmartQuote | SyntaxKind::Shorthand | SyntaxKind::Escape
    ) && leaf.parent_kind() == Some(SyntaxKind::Markup)
        && !outside_markup(&leaf, notes)
        && !repeated(&leaf)
}

/// A byte after text of markup moved out of the inline spans it ends
/// (`*strong*`, `_emphasis_`, `#link(..)[..]`, `#styled[..]`), so that a
/// note written there takes neither their style nor their link.
fn past_spans(source: &Source, at: usize) -> usize {
    let root = LinkedNode::new(source.root());
    let Some(leaf) = root.leaf_at(at, Side::Before) else {
        return at;
    };
    let mut at = at;
    let mut up = leaf.parent().cloned();
    while let Some(n) = up {
        let inline = match n.kind() {
            SyntaxKind::Strong | SyntaxKind::Emph => true,
            SyntaxKind::FuncCall => n
                .children()
                .next()
                .is_some_and(|c| INLINE.contains(&c.get().leaf_text().as_str())),
            SyntaxKind::Markup | SyntaxKind::ContentBlock | SyntaxKind::Args => false,
            _ => break,
        };
        // Only a span the text ends: where more of it follows, the line
        // breaks inside it, and the note stays in it.
        if inline {
            let rest = source.text().get(at..n.range().end).unwrap_or("");
            if !rest.chars().all(|c| matches!(c, '*' | '_' | ']' | ' ')) {
                break;
            }
            at = n.range().end;
        }
        up = n.parent().cloned();
    }
    at
}

/// The inline elements whose body a note written at its end leaves.
const INLINE: &[&str] = &[
    "link",
    "styled",
    "strong",
    "emph",
    "underline",
    "highlight",
    "sub",
    "super",
    "smallcaps",
    "strike",
];

/// The conditions at a byte of markup, by the leaf that follows it (or,
/// at the file's end, the one before it).
fn gates_at(source: &Source, at: usize) -> Option<(Vec<Range<usize>>, usize)> {
    let root = LinkedNode::new(source.root());
    let leaf = root
        .leaf_at(at, Side::After)
        .or_else(|| root.leaf_at(at, Side::Before))?;
    Some(gates(&leaf))
}

/// Whether a node stands where the build repeats or moves its text: in a
/// heading (the contents, running marks and bookmarks), a field written by
/// name (a caption, which lists of figures repeat) or a figure, which
/// floats away from its anchor. A note beside one goes to another line.
fn repeated(node: &LinkedNode<'_>) -> bool {
    let mut up = node.parent().cloned();
    while let Some(n) = up {
        let figure = n.kind() == SyntaxKind::FuncCall
            && n.children()
                .next()
                .is_some_and(|c| c.get().leaf_text() == "figure");
        if figure || matches!(n.kind(), SyntaxKind::Heading | SyntaxKind::Named) {
            return true;
        }
        up = n.parent().cloned();
    }
    false
}

/// The conditions a node stands under, outermost last: the branch of each
/// `#if` around it, and the element calls around it, by their bytes,
/// which decide in which builds, slides and steps it shows (SPEC §6.1,
/// §10.1, §11.3); then the `#pause`s before it on its slide (or in its
/// file), which decide from which step.
fn gates(node: &LinkedNode<'_>) -> (Vec<Range<usize>>, usize) {
    let mut out = Vec::new();
    let mut from = node.clone();
    let mut slide = None;
    let mut up = node.parent().cloned();
    while let Some(n) = up {
        match n.kind() {
            // The branch it stands in, not the whole conditional, so that
            // `then` and `else` differ.
            SyntaxKind::Conditional => out.push(from.range()),
            // Every element call: its fields (`steps:`, `reveal`), its
            // kind (`#in-variant`, `#only`) or a stylesheet (an exam's
            // `answer` in one variant) may decide where its body shows.
            SyntaxKind::FuncCall => {
                out.push(n.range());
                let callee = n.children().next().map(|c| c.get().leaf_text().clone());
                if slide.is_none() && callee.as_deref() == Some("slide") {
                    slide = Some(n.clone());
                }
            }
            _ => {}
        }
        from = n.clone();
        up = n.parent().cloned();
    }
    let within = slide.unwrap_or(from);
    let mut pauses = 0;
    count_pauses(&within, node.offset(), &mut pauses);
    (out, pauses)
}

/// Counts the `#pause` calls inside `node` that end before byte `before`.
fn count_pauses(node: &LinkedNode<'_>, before: usize, count: &mut usize) {
    for child in node.children() {
        if child.offset() >= before {
            break;
        }
        // `#pause`, or `#pause()`.
        let pause = match child.kind() {
            SyntaxKind::Ident => {
                child.get().leaf_text() == "pause"
                    && child.prev_sibling_kind() == Some(SyntaxKind::Hash)
            }
            SyntaxKind::FuncCall => child
                .children()
                .next()
                .is_some_and(|c| c.get().leaf_text() == "pause"),
            _ => false,
        };
        if pause {
            *count += 1;
        } else {
            count_pauses(&child, before, count);
        }
    }
}

/// Whether a node stands inside something a note's call may not be
/// written in or moved out of: a note, raw text, a string, maths, a loop,
/// a function or a binding. A note is a call of a built-in note, or one
/// of `notes`, the spans of the notes a build shows, which a project's
/// own notes are among (#1614).
fn outside_markup(node: &LinkedNode<'_>, notes: &HashSet<Span>) -> bool {
    let mut up = node.parent().cloned();
    while let Some(n) = up {
        if folio_edit::repeats(&n) {
            return true;
        }
        match n.kind() {
            SyntaxKind::Raw | SyntaxKind::Str | SyntaxKind::Equation => return true,
            SyntaxKind::FuncCall
                if notes.contains(&n.span())
                    || n.children().next().is_some_and(|callee| {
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
    use std::collections::HashSet;

    use folio_syntax::{LinkedNode, Side, Source, SyntaxKind};

    use super::{anchorable, gates, moves_whole, word_end};

    /// The conditions of the call at `call` and of the text before `at`.
    fn same_gates(text: &str, call: &str, at: &str) -> bool {
        let source = Source::detached(text);
        let root = LinkedNode::new(source.root());
        let hash = root.leaf_at(text.find(call).unwrap(), Side::After).unwrap();
        let note = hash.next_sibling_with_trivia().unwrap();
        let end = text.find(at).unwrap() + at.len();
        let leaf = root.leaf_at(end, Side::Before).unwrap();
        gates(&note) == gates(&leaf)
    }

    #[test]
    fn a_moved_note_keeps_its_branch_slide_and_step() {
        let branches = "#if x [A word #sidenote[n] here] else [B text]";
        assert!(same_gates(branches, "#sidenote", "here"));
        assert!(!same_gates(branches, "#sidenote", "text"));
        let steps = "One #sidenote[n] word. #pause Two words.";
        assert!(same_gates(steps, "#sidenote", "word"));
        assert!(!same_gates(steps, "#sidenote", "Two"));
        let variants = "#in-variant(\"a\")[Kept #sidenote[n] here.] Shared text.";
        assert!(!same_gates(variants, "#sidenote", "Shared"));
    }

    #[test]
    fn no_note_goes_where_the_build_repeats_or_moves_text() {
        let at = |text: &str, word: &str| {
            anchorable(
                &Source::detached(text),
                text.find(word).unwrap() + word.len(),
                &HashSet::new(),
            )
        };
        let text = "= Heading words\n\nPlain words.\n\n#figure(caption: [Cap words])[Body words]\n";
        assert!(at(text, "Plain"));
        assert!(!at(text, "Heading"));
        assert!(!at(text, "Cap"));
        assert!(!at(text, "Body"));
        assert!(!at("`raw words`", "raw"));
        assert!(at("called \"work\".", "\"work\""));
    }

    #[test]
    fn no_note_goes_inside_a_note_the_build_declares() {
        // #1614: a project's own note is known by its span, not its name.
        let text = "Plain words #hint[Hint words] more.";
        let source = Source::detached(text);
        let at = |word: &str| text.find(word).unwrap() + word.len();
        let root = LinkedNode::new(source.root());
        let leaf = root.leaf_at(at("Hint"), Side::Before).unwrap();
        let mut call = leaf.parent().cloned();
        while let Some(n) = call.as_ref().filter(|n| n.kind() != SyntaxKind::FuncCall) {
            call = n.parent().cloned();
        }
        let notes = HashSet::from([call.unwrap().span()]);
        assert!(anchorable(&source, at("Hint"), &HashSet::new()));
        assert!(!anchorable(&source, at("Hint"), &notes));
        assert!(anchorable(&source, at("Plain"), &notes));
        assert!(!anchorable(
            &Source::detached("A #sidenote[side words]"),
            16,
            &HashSet::new()
        ));
    }

    #[test]
    fn a_note_is_written_after_the_spans_its_line_ends_in() {
        let past = |text: &str, word: &str| {
            super::past_spans(
                &Source::detached(text),
                text.find(word).unwrap() + word.len(),
            )
        };
        let text = "the *key result* and _more words_ then #link(\"u\")[a link]";
        assert_eq!(past(text, "result"), text.find(" and").unwrap());
        assert_eq!(past(text, "words"), text.find(" then").unwrap());
        assert_eq!(past(text, "a link"), text.len());
        // A line broken inside a span keeps the note in it.
        assert_eq!(past(text, "key"), text.find("key").unwrap() + 3);
    }

    #[test]
    fn a_moved_note_takes_the_spaces_it_would_leave() {
        let take = |text: &str| {
            let start = text.find('#').unwrap();
            let end = start + text[start..].find(']').unwrap() + 1;
            let r = super::removal(text, &(start..end));
            [&text[..r.start], &text[r.end..]].concat()
        };
        assert_eq!(take("energy #sidenote[x]."), "energy.");
        assert_eq!(take("word #sidenote[x] next"), "word next");
        assert_eq!(take("word#sidenote[x] next"), "word next");
        assert_eq!(take("text\n#sidenote[x]\nmore"), "text\nmore");
        assert_eq!(take("text\n#sidenote[x] Next"), "text\nNext");
        assert_eq!(take("word #sidenote[x]next"), "word next");
        assert_eq!(take("text\r\n#sidenote[x]\r\nmore"), "text\r\nmore");
        // At the start of a paragraph, it does not stand after the
        // paragraph before.
        let text = "last word\n\n#sidenote[x] Next";
        let start = text.find('#').unwrap();
        let moved = start..start + "#sidenote[x]".len();
        let remove = super::removal(text, &moved);
        assert!(!super::stands_at(text, &moved, &remove, "last word".len()));
        assert!(super::stands_at(
            "a word #sidenote[x]",
            &(7..19),
            &(6..19),
            6
        ));
        // Before the full stop that ends its line.
        assert!(super::stands_at(
            "a word #sidenote[x].",
            &(7..19),
            &(6..19),
            20
        ));
    }

    #[test]
    fn a_move_that_changes_how_the_call_reads_is_refused() {
        let source = Source::detached("word[1] more #sidenote[x].");
        let text = source.text();
        let start = text.find('#').unwrap();
        let moved = start..start + "#sidenote[x]".len();
        // Before `[1]`, the brackets would become the note's second body.
        let remove = super::removal(text, &moved);
        assert!(moves_whole(&source, 0, &moved, &remove, "word".len()).is_none());
        // After `more`, it reads as itself.
        assert!(moves_whole(&source, 0, &moved, &remove, "word[1] more".len()).is_some());
    }

    #[test]
    fn a_move_keeps_the_markup_beside_the_note() {
        let take = |text: &str| {
            let source = Source::detached(text);
            let start = text.find('#').unwrap();
            let end = start + text[start..].find(']').unwrap() + 1;
            let moved = start..end;
            let remove = super::removal(text, &moved);
            let to = text.find("Here").unwrap() + "Here".len();
            let edits = moves_whole(&source, 0, &moved, &remove, to).expect("a move");
            edits.apply(text)
        };
        assert_eq!(
            take("Here. A *bold*#note[x]word."),
            "Here#note[x]. A #strong[bold]word."
        );
        assert_eq!(
            take("A *bold*#note[x]word. Here."),
            "A #strong[bold]word. Here#note[x]."
        );
        assert_eq!(take("Here, @fig#note[x]s."), "Here#note[x], #[@fig]s.");
        assert_eq!(take("Here. a#note[x]_b_"), "Here#note[x]. a#emph[b]");
        assert_eq!(take("Here.\n\n#note[x] - b"), "Here#note[x].\n\n\\- b");
        assert_eq!(take("Here. *a* #note[x] b"), "Here#note[x]. *a* b");
    }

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
