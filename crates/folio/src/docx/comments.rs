//! Comments as Word comments (SPEC §12.5, D-173-3): when a build asks
//! ([`crate::World::set_export_comments`]), each remark in the sources
//! (`/*? … */`, [`folio_syntax::remark`]) around the runs that show the
//! text it is on, its replies with it.
//!
//! A comment's range starts before the first run whose source bytes meet
//! its text and ends after the last. Runs are cut where that text starts
//! or ends inside text written as it is, so a comment on a word marks that
//! word. A remark whose text no run of the build shows, because the
//! variant leaves that content out or it is in what Word gets as a
//! picture, is not written: a variant never carries a comment on what it
//! does not show (SPEC §6.4).

use std::ops::Range;

use folio_core::db::{Build, Db};
use folio_core::text::TextSource;
use folio_ooxml::docx::drawing::Floated;
use folio_ooxml::docx::{Block, Comment, CommentRun, Docx, Inline, Mark};
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::remark::{self, Remark};
use folio_syntax::{FileId, Source, SyntaxKind, SyntaxNode, ast};

/// The comments of a build and which of them the walk has started.
#[derive(Default)]
pub(super) struct State {
    /// The files that hold remarks.
    files: Vec<File>,
    /// The comments, in the order of their files' paths and then of their
    /// remarks.
    comments: Vec<Entry>,
    /// While set, runs carry no comments: the walk is making runs that are
    /// not the document's own, such as a drawing's labels.
    pub(super) suspended: bool,
    /// The comments the run before showed the text of.
    previous: Vec<usize>,
}

/// A file's source and the ranges of its remarks.
struct File {
    id: FileId,
    source: Source,
    /// Each comment's index in [`State::comments`] and its bytes.
    anchors: Vec<(usize, Range<usize>)>,
    /// The bytes the build's runs show, as the walk meets them.
    shown: Vec<Range<usize>>,
}

/// A comment, with the ids of its range and of its replies' ranges.
struct Entry {
    remark: Remark,
    /// Its file's index in [`State::files`].
    file: usize,
    /// The id of the comment, then of each reply.
    ids: Vec<u32>,
    /// The first run it covers, once the walk has met one.
    provenance: Option<ProvenanceId>,
    /// The first byte of the last run that showed its text: a run that
    /// shows an earlier byte shows its text again, as content inserted
    /// twice does, and the comment's range ended before it.
    last: Option<usize>,
    /// Whether its range has ended so.
    closed: bool,
}

impl State {
    /// The remarks of the project's content files, where the build asks
    /// for them; none otherwise.
    pub(super) fn new(db: &dyn Db, build: Build<'_>) -> Self {
        let project = build.project(db);
        if !*project.comments(db) {
            return Self::default();
        }
        let mut state = Self::default();
        let mut next = 0u32;
        for file in project.sources(db).values() {
            let source = file.source(db).clone();
            let remarks = remark::remarks(source.root(), source.text()).remarks;
            if remarks.is_empty() {
                continue;
            }
            let mut anchors = Vec::new();
            for remark in remarks {
                let ids = (0..=remark.replies.len() as u32)
                    .map(|i| next + i)
                    .collect();
                next += remark.replies.len() as u32 + 1;
                anchors.push((state.comments.len(), remark.range.clone()));
                state.comments.push(Entry {
                    remark,
                    file: state.files.len(),
                    ids,
                    provenance: None,
                    last: None,
                    closed: false,
                });
            }
            state.files.push(File {
                id: source.id(),
                source,
                anchors,
                shown: Vec::new(),
            });
        }
        state
    }

    /// The file a paragraph's piece of text comes from, and the bytes of
    /// it the source shows, with whether they map byte for byte.
    fn bytes(&self, source: &TextSource) -> Option<(&File, Range<usize>, bool)> {
        let id = source.span.id()?;
        let file = self.files.iter().find(|f| f.id == id)?;
        let bytes =
            folio_core::span_map::text_range(&file.source, source.span, source.within.clone())?;
        let exact = source.range.len() == source.within.len() && bytes.len() == source.range.len();
        Some((file, bytes, exact))
    }

    /// Adds to `cuts` the places of the paragraph's text in `source` where
    /// an anchor starts or ends, so that a run ends there.
    pub(super) fn cuts(&self, source: &TextSource, text: &str, cuts: &mut Vec<usize>) {
        if self.suspended {
            return;
        }
        let Some((file, bytes, true)) = self.bytes(source) else {
            return;
        };
        for (_, anchor) in &file.anchors {
            for at in [anchor.start, anchor.end] {
                if at > bytes.start && at < bytes.end {
                    let place = source.range.start + (at - bytes.start);
                    if text.is_char_boundary(place) {
                        cuts.push(place);
                    }
                }
            }
        }
    }

    /// The comments whose text the piece `piece` of the paragraph's text,
    /// from `source`, shows; the bytes it shows are kept, so that
    /// [`State::finish`] knows what the build shows of each comment's text.
    pub(super) fn covering(&mut self, source: &TextSource, piece: Range<usize>) -> Vec<usize> {
        if self.suspended {
            return Vec::new();
        }
        let Some((file, bytes, exact)) = self.bytes(source) else {
            self.previous.clear();
            return Vec::new();
        };
        let shown = match exact {
            true => {
                let start = piece.start.max(source.range.start) - source.range.start;
                let end = piece.end.min(source.range.end) - source.range.start;
                bytes.start + start..bytes.start + end.max(start)
            }
            false => bytes,
        };
        let id = file.id;
        self.covering_bytes(id, shown)
    }

    /// The comments whose text a node shown whole, such as an inline
    /// formula, shows.
    pub(super) fn covering_node(&mut self, span: folio_syntax::Span) -> Vec<usize> {
        if self.suspended {
            return Vec::new();
        }
        let bytes = match span.get() {
            folio_syntax::SpanKind::Number { id, num } => self
                .files
                .iter()
                .find(|f| f.id == id)
                .and_then(|f| f.source.range(num, None))
                .map(|bytes| (id, bytes)),
            folio_syntax::SpanKind::Range { id, range } => Some((id, range)),
            folio_syntax::SpanKind::Detached => None,
        };
        match bytes {
            Some((id, bytes)) => self.covering_bytes(id, bytes),
            None => {
                self.previous.clear();
                Vec::new()
            }
        }
    }

    /// The comments whose text the bytes `shown` of a file show.
    fn covering_bytes(&mut self, id: FileId, shown: Range<usize>) -> Vec<usize> {
        let Some(file) = self.files.iter().find(|f| f.id == id) else {
            self.previous.clear();
            return Vec::new();
        };
        let covering: Vec<usize> = file
            .anchors
            .iter()
            .filter(|(_, anchor)| meets(anchor, &shown))
            .map(|(index, _)| *index)
            .collect();
        let covering = covering
            .into_iter()
            .filter(|&index| {
                let entry = &mut self.comments[index];
                // Its text again: from an earlier byte, or from the same
                // byte after a run that did not show it.
                let again = entry.last.is_some_and(|last| {
                    shown.start < last || (shown.start == last && !self.previous.contains(&index))
                });
                if again {
                    entry.closed = true;
                }
                if entry.closed {
                    return false;
                }
                entry.last = Some(shown.start);
                true
            })
            .collect::<Vec<_>>();
        self.previous.clone_from(&covering);
        if let Some(file) = self.files.iter_mut().find(|f| f.id == id) {
            file.shown.push(shown);
        }
        covering
    }

    /// Whether the build shows all the text of a comment's stretch: every
    /// piece of markup text in it meets bytes a run shows. A stretch that
    /// holds text the variant leaves out is not written, so that a variant
    /// never carries a comment on what it does not show.
    fn shows_all(&self, entry: &Entry) -> bool {
        let file = &self.files[entry.file];
        let range = &entry.remark.range;
        let mut texts = Vec::new();
        text_leaves(file.source.root(), 0, range, &mut texts);
        // A thread stands apart from its passage, perhaps in content the
        // variant leaves out, such as an answer: inside a content block, a
        // formula or a heading or item, that must show text, all of it
        // shown; elsewhere, the text on each side of it must be shown.
        if entry.remark.name.is_some() {
            let root = file.source.root();
            let comment = &entry.remark.comment;
            match enclosing(root, 0, comment) {
                Some(block) => {
                    let before = texts.len();
                    leaves(root, 0, &block, Leaves::Math, &mut texts);
                    if texts.len() == before {
                        return false;
                    }
                }
                None => {
                    let mut all = Vec::new();
                    leaves(root, 0, &(0..root.len()), Leaves::TopLevel, &mut all);
                    texts.extend(all.iter().rev().find(|t| t.end <= comment.start).cloned());
                    texts.extend(all.iter().find(|t| t.start >= comment.end).cloned());
                }
            }
        }
        texts
            .iter()
            .all(|text| file.shown.iter().any(|shown| meets(text, shown)))
    }

    /// The marks that start a comment's range, with its replies', where
    /// the walk has not started it yet; none where it has.
    pub(super) fn start(&mut self, comment: usize, provenance: ProvenanceId) -> Vec<Inline> {
        let entry = &mut self.comments[comment];
        if entry.provenance.is_some() {
            return Vec::new();
        }
        entry.provenance = Some(provenance);
        entry
            .ids
            .iter()
            .map(|&id| Inline::Mark(Mark::CommentStart { id }))
            .collect()
    }

    /// The marks that end a comment's range after a run it covers: only
    /// the last of them is kept ([`State::finish`]).
    pub(super) fn end(&self, comment: usize) -> Vec<Inline> {
        self.comments[comment]
            .ids
            .iter()
            .map(|&id| Inline::Mark(Mark::CommentEnd { id }))
            .collect()
    }

    /// Keeps, of each comment's range, its start and the last end in the
    /// same story (the body, a text box, a footnote), and writes the
    /// comments whose ranges have both into the document; the marks of the
    /// others go. A range never starts in one story and ends in another,
    /// which Word does not allow.
    pub(super) fn finish(self, docx: &mut Docx) {
        use std::collections::HashMap;

        if self.comments.is_empty() {
            return;
        }
        // Where each id starts and how many ends each story holds of it.
        let mut starts: HashMap<u32, usize> = HashMap::new();
        let mut ends: HashMap<(u32, usize), usize> = HashMap::new();
        stories(docx, &mut |story, content| {
            for inline in content.iter() {
                match inline {
                    Inline::Mark(Mark::CommentStart { id }) => {
                        starts.entry(*id).or_insert(story);
                    }
                    Inline::Mark(Mark::CommentEnd { id }) => {
                        *ends.entry((*id, story)).or_default() += 1;
                    }
                    _ => {}
                }
            }
        });
        // The ids of comments on text the build does not all show.
        let partial: std::collections::HashSet<u32> = self
            .comments
            .iter()
            .filter(|entry| !self.shows_all(entry))
            .flat_map(|entry| entry.ids.iter().copied())
            .collect();
        // An id is written where it starts and has an end in that story.
        let written = |id: u32| {
            starts
                .get(&id)
                .filter(|story| ends.contains_key(&(id, **story)) && !partial.contains(&id))
                .copied()
        };
        let mut seen: HashMap<u32, usize> = HashMap::new();
        stories(docx, &mut |story, content| {
            content.retain(|inline| match inline {
                Inline::Mark(Mark::CommentStart { id }) => written(*id) == Some(story),
                Inline::Mark(Mark::CommentEnd { id }) => {
                    if written(*id) != Some(story) {
                        return false;
                    }
                    let n = seen.entry(*id).or_default();
                    *n += 1;
                    *n == ends[&(*id, story)]
                }
                _ => true,
            });
        });

        for entry in &self.comments {
            let Some(provenance) = entry.provenance else {
                continue;
            };
            if entry.ids.iter().any(|id| written(*id).is_none()) {
                continue;
            }
            let remark = &entry.remark;
            let parent = entry.ids[0];
            let notes = std::iter::once(&remark.note).chain(remark.replies.iter());
            for (index, (note, &id)) in notes.zip(&entry.ids).enumerate() {
                let runs = note_runs(&note.text);
                docx.comments.push(Comment {
                    id,
                    author: note.author.clone(),
                    date: note.date.as_deref().and_then(word_date),
                    text: runs.iter().map(|run| run.text.as_str()).collect(),
                    runs,
                    parent: (index > 0).then_some(parent),
                    done: remark.resolved,
                    provenance,
                });
            }
        }
    }
}

/// Calls `f` on the content of every paragraph of the document, in
/// document order, with the story it is in, numbered in that order: the
/// body is 0, and each text box and footnote a story of its own.
fn stories(docx: &mut Docx, f: &mut dyn FnMut(usize, &mut Vec<Inline>)) {
    fn walk(
        blocks: &mut [Block],
        story: usize,
        next: &mut usize,
        f: &mut dyn FnMut(usize, &mut Vec<Inline>),
    ) {
        for block in blocks {
            match block {
                Block::Paragraph(paragraph) => {
                    f(story, &mut paragraph.content);
                    for inline in &mut paragraph.content {
                        if let Inline::Anchored(anchored) = inline
                            && let Floated::TextBox(inner) = &mut anchored.content
                        {
                            *next += 1;
                            let boxed = *next;
                            walk(inner, boxed, next, f);
                        }
                    }
                }
                Block::Table(table) => {
                    for row in &mut table.rows {
                        for cell in &mut row.cells {
                            walk(&mut cell.content, story, next, f);
                        }
                    }
                }
            }
        }
    }
    let mut next = 0;
    walk(&mut docx.body, 0, &mut next, f);
    for footnote in &mut docx.footnotes {
        next += 1;
        let story = next;
        walk(&mut footnote.blocks, story, &mut next, f);
    }
}

/// The bytes of the innermost content block, formula, heading or item, under `node`
/// starting at byte `at`, that holds `range`; `None` at the top level.
fn enclosing(node: &SyntaxNode, at: usize, range: &Range<usize>) -> Option<Range<usize>> {
    let mut start = at;
    for child in node.children() {
        let end = start + child.len();
        if start <= range.start && range.end <= end && child.children().len() > 0 {
            let own = matches!(
                child.kind(),
                SyntaxKind::ContentBlock
                    | SyntaxKind::Equation
                    | SyntaxKind::Heading
                    | SyntaxKind::ListItem
                    | SyntaxKind::EnumItem
                    | SyntaxKind::TermItem
                    | SyntaxKind::TableRow
            )
            .then(|| start..end);
            return enclosing(child, start, range).or(own);
        }
        start = end;
    }
    None
}

/// Collects the bytes of the markup text leaves under `node`, which
/// starts at byte `at`, that lie in `range`, cut to it.
fn text_leaves(node: &SyntaxNode, at: usize, range: &Range<usize>, out: &mut Vec<Range<usize>>) {
    leaves(node, at, range, Leaves::Text, out);
}

/// Which leaves [`leaves`] collects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaves {
    /// Markup text.
    Text,
    /// Markup and formula text.
    Math,
    /// Markup text outside content blocks.
    TopLevel,
}

/// Collects the bytes of the leaves `which` names under `node`, which
/// starts at byte `at`, that lie in `range`, cut to it.
fn leaves(
    node: &SyntaxNode,
    at: usize,
    range: &Range<usize>,
    which: Leaves,
    out: &mut Vec<Range<usize>>,
) {
    let end = at + node.len();
    if end <= range.start || at >= range.end {
        return;
    }
    if which == Leaves::TopLevel && node.kind() == SyntaxKind::ContentBlock {
        return;
    }
    let math = matches!(node.kind(), SyntaxKind::MathText | SyntaxKind::MathIdent);
    if node.kind() == SyntaxKind::Text || (math && which == Leaves::Math) {
        let cut = at.max(range.start)..end.min(range.end);
        if !node.leaf_text()[cut.start - at..cut.end - at]
            .trim()
            .is_empty()
        {
            out.push(cut);
        }
        return;
    }
    let mut at = at;
    for child in node.children() {
        leaves(child, at, range, which, out);
        at += child.len();
    }
}

/// Whether an anchor meets the bytes a run shows: they overlap, or an
/// empty anchor stands inside them or at their start.
fn meets(anchor: &Range<usize>, shown: &Range<usize>) -> bool {
    if anchor.is_empty() {
        return anchor.start >= shown.start && anchor.start < shown.end.max(shown.start + 1);
    }
    anchor.start < shown.end && shown.start < anchor.end
}

/// An RFC 3339 time, or a date, as Word writes a comment's date (an `xsd:dateTime`):
/// to the second, its fraction left out, with its zone (`Z` or `+01:00`)
/// where it has one; `None` for text that is no such time, which the
/// comment is then written without.
fn word_date(time: &str) -> Option<String> {
    // A date alone is its midnight.
    if time.len() == 10 && remark::is_date(time) {
        return Some(format!("{time}T00:00:00"));
    }
    let b = time.as_bytes();
    let digits = |r: Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    let shape = b.len() >= 19
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && matches!(b[10], b'T' | b't')
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19);
    if !shape {
        return None;
    }
    let mut rest = &time[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let n = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        rest = &fraction[n..];
    }
    let zone = match rest {
        "" => "",
        "Z" | "z" => "Z",
        zone => {
            let z = zone.as_bytes();
            let ok = z.len() == 6
                && matches!(z[0], b'+' | b'-')
                && z[1..3].iter().all(u8::is_ascii_digit)
                && z[3] == b':'
                && z[4..6].iter().all(u8::is_ascii_digit);
            if !ok {
                return None;
            }
            zone
        }
    };
    Some(format!("{}T{}{zone}", &time[..10], &time[11..19]))
}

/// A note's text, which is Folio markup, as runs of Word's formatting:
/// strong text bold, emphasis italic, escapes and shorthands as the
/// characters they stand for, a line break a paragraph, and the rest as
/// written.
fn note_runs(text: &str) -> Vec<CommentRun> {
    fn walk(node: &SyntaxNode, bold: bool, italic: bool, out: &mut Vec<CommentRun>) {
        let mut push = |text: &str| match out.last_mut() {
            Some(last) if last.bold == bold && last.italic == italic => last.text.push_str(text),
            _ => out.push(CommentRun {
                text: text.to_owned(),
                bold,
                italic,
            }),
        };
        match node.kind() {
            SyntaxKind::Strong => {
                for child in node.children().filter(|c| c.kind() != SyntaxKind::Star) {
                    walk(child, true, italic, out);
                }
            }
            SyntaxKind::Emph => {
                for child in node
                    .children()
                    .filter(|c| c.kind() != SyntaxKind::Underscore)
                {
                    walk(child, bold, true, out);
                }
            }
            SyntaxKind::Raw => {
                let raw: ast::Raw<'_> = node.cast().expect("a raw node");
                let lines: Vec<&str> = raw.lines().map(|line| line.get().as_str()).collect();
                push(&lines.join("\n"));
            }
            SyntaxKind::Escape => {
                let escape: ast::Escape<'_> = node.cast().expect("an escape");
                push(escape.get().encode_utf8(&mut [0; 4]));
            }
            SyntaxKind::Shorthand => {
                let shorthand: ast::Shorthand<'_> = node.cast().expect("a shorthand");
                push(shorthand.get().encode_utf8(&mut [0; 4]));
            }
            SyntaxKind::Space if node.leaf_text().contains('\n') => push("\n"),
            SyntaxKind::Parbreak | SyntaxKind::Linebreak => push("\n"),
            _ if node.children().len() == 0 => push(node.leaf_text()),
            _ => {
                for child in node.children() {
                    walk(child, bold, italic, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&folio_syntax::parse(text), false, false, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_markup() {
        let runs = note_runs("Why *all* forces\\? _Say_ `F = ma`\nNext -- line");
        let text: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(text, "Why all forces? Say F = ma\nNext \u{2013} line");
        let bold: Vec<&str> = runs
            .iter()
            .filter(|r| r.bold)
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(bold, ["all"]);
        let italic: Vec<&str> = runs
            .iter()
            .filter(|r| r.italic)
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(italic, ["Say"]);
    }

    #[test]
    fn dates_lose_their_fraction() {
        let date = |t| word_date(t);
        assert_eq!(
            date("2026-12-19T15:30:00.123Z").unwrap(),
            "2026-12-19T15:30:00Z"
        );
        assert_eq!(
            date("2026-12-19T15:30:00Z").unwrap(),
            "2026-12-19T15:30:00Z"
        );
        assert_eq!(
            date("2026-12-19t15:30:00+01:00").unwrap(),
            "2026-12-19T15:30:00+01:00"
        );
        assert_eq!(date("2026-12-19T15:30:00").unwrap(), "2026-12-19T15:30:00");
        assert_eq!(date("2026-12-19").unwrap(), "2026-12-19T00:00:00");
        assert_eq!(date("yesterday"), None);
        assert_eq!(date("2026-12-19 15:30:00Z"), None);
        assert_eq!(date("2026-12-19T15:30:00.Z"), None);
        assert_eq!(date("2026-12-19T15:30:00+1"), None);
    }

    #[test]
    fn anchors_meet_what_runs_show() {
        assert!(meets(&(3..5), &(4..10)));
        assert!(!meets(&(3..4), &(4..10)));
        assert!(meets(&(4..4), &(4..10)));
        assert!(!meets(&(10..10), &(4..10)));
    }
}
