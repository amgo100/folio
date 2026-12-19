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
use folio_ooxml::docx::{Comment, Docx, Inline, Mark, paragraphs_mut};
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
        let Some(exported) = project.comments(db) else {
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
                let range = comment.range.clone();
                if range.start > range.end
                    || range.end > text.len()
                    || !text.is_char_boundary(range.start)
                    || !text.is_char_boundary(range.end)
                {
                    continue;
                }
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

    /// Keeps the last end of each comment's range and writes the comments
    /// the walk started into the document.
    pub(super) fn finish(self, docx: &mut Docx) {
        if self.comments.is_empty() {
            return;
        }
        // The last end of each id, counted in document order: the body,
        // then the footnotes.
        let mut last: std::collections::HashMap<u32, usize> = Default::default();
        let mut count = 0usize;
        let mut note = |content: &mut Vec<Inline>| {
            for inline in content.iter() {
                if let Inline::Mark(Mark::CommentEnd { id }) = inline {
                    last.insert(*id, count);
                    count += 1;
                }
            }
        };
        each(&mut docx.body, &mut note);
        for footnote in &mut docx.footnotes {
            each(&mut footnote.blocks, &mut note);
        }
        let mut count = 0usize;
        let mut keep = |content: &mut Vec<Inline>| {
            content.retain(|inline| match inline {
                Inline::Mark(Mark::CommentEnd { id }) => {
                    count += 1;
                    last.get(id) == Some(&(count - 1))
                }
                _ => true,
            });
        };
        each(&mut docx.body, &mut keep);
        for footnote in &mut docx.footnotes {
            each(&mut footnote.blocks, &mut keep);
        }

        for entry in self.comments {
            let Some(provenance) = entry.provenance else {
                continue;
            };
            let comment = &entry.comment;
            let parent = entry.ids[0];
            let notes = std::iter::once(&comment.note).chain(comment.replies.iter());
            for (index, (note, &id)) in notes.zip(&entry.ids).enumerate() {
                docx.comments.push(Comment {
                    id,
                    author: note.author.to_string(),
                    date: note.created.as_ref().map(|d| word_date(d)),
                    text: note.text.to_string(),
                    parent: (index > 0).then_some(parent),
                    done: comment.resolved,
                    provenance,
                });
            }
        }
    }
}

/// Calls `f` on the content of every paragraph of blocks, in document
/// order.
fn each(blocks: &mut [folio_ooxml::docx::Block], f: &mut dyn FnMut(&mut Vec<Inline>)) {
    paragraphs_mut(blocks, &mut |p, _| f(&mut p.content));
}

/// Whether an anchor meets the bytes a run shows: they overlap, or an
/// empty anchor stands inside them or at their start.
fn meets(anchor: &Range<usize>, shown: &Range<usize>) -> bool {
    if anchor.is_empty() {
        return anchor.start >= shown.start && anchor.start < shown.end.max(shown.start + 1);
    }
    anchor.start < shown.end && shown.start < anchor.end
}

/// An RFC 3339 time as Word writes a comment's date: to the second, in
/// UTC where it says so (`2026-12-19T15:30:00Z`), its fraction left out.
fn word_date(time: &str) -> String {
    match time.split_once('.') {
        Some((whole, rest)) => {
            let zone = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            format!("{whole}{zone}")
        }
        None => time.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_lose_their_fraction() {
        assert_eq!(
            word_date("2026-12-19T15:30:00.123Z"),
            "2026-12-19T15:30:00Z"
        );
        assert_eq!(word_date("2026-12-19T15:30:00Z"), "2026-12-19T15:30:00Z");
    }

    #[test]
    fn anchors_meet_what_runs_show() {
        assert!(meets(&(3..5), &(4..10)));
        assert!(!meets(&(3..4), &(4..10)));
        assert!(meets(&(4..4), &(4..10)));
        assert!(!meets(&(10..10), &(4..10)));
    }
}
