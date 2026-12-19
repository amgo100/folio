//! Comments as Word comments (SPEC §12.5, D-173-3): each comment the host
//! passed the world ([`crate::World::set_export_comments`]) around the
//! runs that show the text it is anchored to, its replies with it.
//!
//! A comment's range starts before the first run whose source bytes meet
//! its anchor and ends after the last. Runs are cut where an anchor starts
//! or ends inside text written as it is, so a comment on a word marks that
//! word. A comment whose anchor no run of the build shows, because the
//! variant leaves that content out or the anchor is in what Word gets as
//! a picture, is not written: a variant never carries a comment on what it
//! does not show (SPEC §6.4).

use std::ops::Range;

use folio_core::comments::ExportComment;
use folio_core::db::{Build, Db};
use folio_core::text::TextSource;
use folio_ooxml::docx::drawing::Floated;
use folio_ooxml::docx::{Block, Comment, Docx, Inline, Mark};
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::{FileId, Source};

/// The comments of a build and which of them the walk has started.
#[derive(Default)]
pub(super) struct State {
    /// The files that hold anchors.
    files: Vec<File>,
    /// The comments, in the order of their files' paths and then as given.
    comments: Vec<Entry>,
}

/// A file's source and the anchors in it.
struct File {
    id: FileId,
    source: Source,
    /// Each comment's index in [`State::comments`] and its bytes.
    anchors: Vec<(usize, Range<usize>)>,
}

/// A comment, with the ids of its range and of its replies' ranges.
struct Entry {
    comment: ExportComment,
    /// The id of the comment, then of each reply.
    ids: Vec<u32>,
    /// The first run it covers, once the walk has met one.
    provenance: Option<ProvenanceId>,
}

impl State {
    /// The comments the world passes the build; none unless the host
    /// asked for them.
    pub(super) fn new(db: &dyn Db, build: Build<'_>) -> Self {
        let project = build.project(db);
        let Some(exported) = project.comments(db).as_ref().filter(|c| !c.is_empty()) else {
            return Self::default();
        };
        let mut state = Self::default();
        let mut next = 0u32;
        for (path, comments) in &exported.files {
            let Some(file) = project.sources(db).get(path) else {
                continue;
            };
            let source = file.source(db).clone();
            let text = source.text();
            let mut anchors = Vec::new();
            for comment in comments {
                // Found again in the text as it is now.
                let anchor = crate::comments::Anchor {
                    start: comment.anchor.range.start,
                    end: comment.anchor.range.end,
                    quote: comment.anchor.quote.to_string(),
                    before: comment.anchor.before.to_string(),
                    after: comment.anchor.after.to_string(),
                };
                let range = match anchor.locate(text) {
                    crate::comments::Located::Exact(range)
                    | crate::comments::Located::Moved(range) => range,
                    crate::comments::Located::Detached => continue,
                };
                let ids = (0..=comment.replies.len() as u32)
                    .map(|i| next + i)
                    .collect();
                next += comment.replies.len() as u32 + 1;
                anchors.push((state.comments.len(), range));
                state.comments.push(Entry {
                    comment: comment.clone(),
                    ids,
                    provenance: None,
                });
            }
            state.files.push(File {
                id: source.id(),
                source,
                anchors,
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

    /// The comments whose anchors the piece `piece` of the paragraph's
    /// text, from `source`, shows.
    pub(super) fn covering(&self, source: &TextSource, piece: Range<usize>) -> Vec<usize> {
        let Some((file, bytes, exact)) = self.bytes(source) else {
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
        file.anchors
            .iter()
            .filter(|(_, anchor)| meets(anchor, &shown))
            .map(|(index, _)| *index)
            .collect()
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
        // An id is written where it starts and has an end in that story.
        let written = |id: u32| {
            starts
                .get(&id)
                .filter(|story| ends.contains_key(&(id, **story)))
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

        for entry in self.comments {
            let Some(provenance) = entry.provenance else {
                continue;
            };
            if entry.ids.iter().any(|id| written(*id).is_none()) {
                continue;
            }
            let comment = &entry.comment;
            let parent = entry.ids[0];
            let notes = std::iter::once(&comment.note).chain(comment.replies.iter());
            for (index, (note, &id)) in notes.zip(&entry.ids).enumerate() {
                docx.comments.push(Comment {
                    id,
                    author: note.author.to_string(),
                    date: note.created.as_deref().and_then(word_date),
                    text: note.text.to_string(),
                    parent: (index > 0).then_some(parent),
                    done: comment.resolved,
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

/// Whether an anchor meets the bytes a run shows: they overlap, or an
/// empty anchor stands inside them or at their start.
fn meets(anchor: &Range<usize>, shown: &Range<usize>) -> bool {
    if anchor.is_empty() {
        return anchor.start >= shown.start && anchor.start < shown.end.max(shown.start + 1);
    }
    anchor.start < shown.end && shown.start < anchor.end
}

/// An RFC 3339 time as Word writes a comment's date (an `xsd:dateTime`):
/// to the second, its fraction left out, with its zone (`Z` or `+01:00`)
/// where it has one; `None` for text that is no such time, which the
/// comment is then written without.
fn word_date(time: &str) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
