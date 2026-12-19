//! Comments on documents (SPEC §12.5): remarks written in the sources as
//! block comments (`/*? … */`, [`folio_syntax::remark`]), listed with the
//! text each is on, and the text edits that add, answer, resolve, change
//! and remove them, which an editor applies as any other edit of the
//! source, with its undo (D-173-1, D-173-2).
//!
//! Since remarks are comments, no build reads them; a DOCX build writes
//! them as Word comments when asked ([`crate::World::set_export_comments`],
//! D-173-3).

use std::ops::Range;

use folio_syntax::Source;
use folio_syntax::remark::{self, Remark};

/// A note of a comment: the comment itself or a reply.
pub use folio_syntax::remark::Note;

/// A comment in a source, as a front end lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    /// Its id: `c` and the byte its remark starts at. An edit before it
    /// changes it, so a front end reads the comments again after each.
    pub id: String,
    /// The bytes of the text it is on (empty where there is none).
    pub range: Range<usize>,
    /// The text it is on.
    pub quote: String,
    /// Whether it is resolved.
    pub resolved: bool,
    /// Its note.
    pub note: Note,
    /// Its replies, with ids `<id>.1`, `<id>.2`, ….
    pub replies: Vec<Note>,
}

/// A change to a source's comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A comment on bytes `range`.
    Add {
        /// The bytes it is on.
        range: Range<usize>,
        /// What it says.
        note: Note,
    },
    /// A reply to the comment `to`.
    Reply {
        /// The comment's id.
        to: String,
        /// The reply.
        note: Note,
    },
    /// The comment `id` marked resolved, or open again.
    Resolve {
        /// The comment's id.
        id: String,
        /// Resolved or open.
        resolved: bool,
    },
    /// The text of a comment or reply replaced.
    Edit {
        /// The comment's or reply's id.
        id: String,
        /// The new text.
        text: String,
    },
    /// A comment removed with its replies, or one reply.
    Remove {
        /// The comment's or reply's id.
        id: String,
    },
}

/// A replacement of a source's bytes `range` by `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    /// The bytes replaced.
    pub range: Range<usize>,
    /// What replaces them.
    pub text: String,
}

/// Why a change cannot be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentsError {
    /// No comment or reply has this id.
    Unknown(String),
    /// The range is not within the source or not on character boundaries.
    Range(Range<usize>),
}

impl std::fmt::Display for CommentsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown(id) => write!(f, "no comment has the id `{id}`"),
            Self::Range(r) => write!(f, "bytes {}..{} are not text of the source", r.start, r.end),
        }
    }
}

impl std::error::Error for CommentsError {}

fn id_of(remark: &Remark) -> String {
    format!("c{}", remark.comment.start)
}

/// The comments in a source, in the order of their remarks.
pub fn comments(source: &Source) -> Vec<Comment> {
    let text = source.text();
    remark::remarks(source.root(), text)
        .remarks
        .into_iter()
        .map(|r| Comment {
            id: id_of(&r),
            quote: text[r.range.clone()].to_string(),
            range: r.range,
            resolved: r.resolved,
            note: r.note,
            replies: r.replies,
        })
        .collect()
}

/// Finds a comment, and the index of a reply, by id.
fn find<'a>(remarks: &'a [Remark], id: &str) -> Result<(&'a Remark, Option<usize>), CommentsError> {
    let unknown = || CommentsError::Unknown(id.into());
    let (comment, reply) = match id.split_once('.') {
        Some((comment, reply)) => {
            let reply = reply
                .parse::<usize>()
                .ok()
                .filter(|&n| n >= 1)
                .ok_or_else(unknown)?;
            (comment, Some(reply - 1))
        }
        None => (id, None),
    };
    let remark = remarks
        .iter()
        .find(|r| id_of(r) == comment)
        .ok_or_else(unknown)?;
    if reply.is_some_and(|n| n >= remark.replies.len()) {
        return Err(unknown());
    }
    Ok((remark, reply))
}

/// The edit that writes a remark again.
fn rewrite(remark: &Remark, resolved: bool, note: &Note, replies: &[Note]) -> TextEdit {
    TextEdit {
        range: remark.comment.clone(),
        text: remark::write(remark.opener.is_some(), resolved, note, replies),
    }
}

/// The edits that make a change, latest bytes first, so that applying them
/// one after another leaves each one's bytes where it says.
pub fn edits(source: &Source, change: Change) -> Result<Vec<TextEdit>, CommentsError> {
    let text = source.text();
    let remarks = remark::remarks(source.root(), text).remarks;
    let edits = match change {
        Change::Add { range, note } => {
            if range.start > range.end
                || range.end > text.len()
                || !text.is_char_boundary(range.start)
                || !text.is_char_boundary(range.end)
            {
                return Err(CommentsError::Range(range));
            }
            let word_start = text[..range.end]
                .char_indices()
                .rev()
                .take_while(|(_, c)| !c.is_whitespace())
                .last()
                .map_or(range.end, |(i, _)| i);
            if range.is_empty() || word_start == range.start {
                // A word, or a place: the remark stands alone after it.
                vec![TextEdit {
                    range: range.end..range.end,
                    text: remark::write(false, false, &note, &[]),
                }]
            } else {
                vec![
                    TextEdit {
                        range: range.end..range.end,
                        text: remark::write(true, false, &note, &[]),
                    },
                    TextEdit {
                        range: range.start..range.start,
                        text: remark::OPENER.into(),
                    },
                ]
            }
        }
        Change::Reply { to, note } => {
            let (remark, None) = find(&remarks, &to)? else {
                return Err(CommentsError::Unknown(to));
            };
            let mut replies = remark.replies.clone();
            replies.push(note);
            vec![rewrite(remark, remark.resolved, &remark.note, &replies)]
        }
        Change::Resolve { id, resolved } => {
            let (remark, None) = find(&remarks, &id)? else {
                return Err(CommentsError::Unknown(id));
            };
            vec![rewrite(remark, resolved, &remark.note, &remark.replies)]
        }
        Change::Edit { id, text } => {
            let (remark, reply) = find(&remarks, &id)?;
            let mut note = remark.note.clone();
            let mut replies = remark.replies.clone();
            match reply {
                Some(n) => replies[n].text = text,
                None => note.text = text,
            }
            vec![rewrite(remark, remark.resolved, &note, &replies)]
        }
        Change::Remove { id } => match find(&remarks, &id)? {
            (remark, Some(n)) => {
                let mut replies = remark.replies.clone();
                replies.remove(n);
                vec![rewrite(remark, remark.resolved, &remark.note, &replies)]
            }
            (remark, None) => {
                let mut edits = vec![TextEdit {
                    range: remark.comment.clone(),
                    text: String::new(),
                }];
                if let Some(opener) = &remark.opener {
                    edits.push(TextEdit {
                        range: opener.clone(),
                        text: String::new(),
                    });
                }
                edits
            }
        },
    };
    Ok(edits)
}

/// Applies edits made by [`edits`] to a text.
pub fn apply(text: &str, edits: &[TextEdit]) -> String {
    let mut text = text.to_string();
    for edit in edits {
        text.replace_range(edit.range.clone(), &edit.text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(author: &str, text: &str) -> Note {
        Note {
            author: author.into(),
            date: Some("2026-12-19".into()),
            text: text.into(),
        }
    }

    fn change(text: &str, change: Change) -> String {
        let source = Source::detached(text);
        apply(text, &edits(&source, change).unwrap())
    }

    #[test]
    fn comments_are_added_on_words_and_stretches() {
        let text = "A ball is dropped from rest.";
        let at = text.find("dropped").unwrap();
        let one = change(
            text,
            Change::Add {
                range: at..at + 7,
                note: note("Adam", "From what height?"),
            },
        );
        assert_eq!(
            one,
            "A ball is dropped/*? Adam 2026-12-19: From what height? */ from rest."
        );
        assert_eq!(comments(&Source::detached(&one))[0].quote, "dropped");
        let two = change(
            text,
            Change::Add {
                range: at..at + 17,
                note: note("Adam", "Why?"),
            },
        );
        assert_eq!(
            two,
            "A ball is /*{*/dropped from rest/*}? Adam 2026-12-19: Why? */."
        );
        let listed = comments(&Source::detached(&two));
        assert_eq!(listed[0].quote, "dropped from rest");
        assert_eq!(listed[0].note.text, "Why?");
    }

    #[test]
    fn comments_are_answered_resolved_changed_and_removed() {
        let text = "A ball is /*{*/dropped from rest/*}? Adam: Why? */.";
        let id = comments(&Source::detached(text))[0].id.clone();
        let replied = change(
            text,
            Change::Reply {
                to: id.clone(),
                note: note("Asia", "It is."),
            },
        );
        assert_eq!(
            replied,
            "A ball is /*{*/dropped from rest/*}? Adam: Why?\n> Asia 2026-12-19: It is. */."
        );
        let resolved = change(
            &replied,
            Change::Resolve {
                id: id.clone(),
                resolved: true,
            },
        );
        assert!(resolved.contains("/*}✓ Adam: Why?"));
        let edited = change(
            &resolved,
            Change::Edit {
                id: format!("{id}.1"),
                text: "Yes.".into(),
            },
        );
        assert!(edited.contains("> Asia 2026-12-19: Yes. */"));
        let fewer = change(
            &edited,
            Change::Remove {
                id: format!("{id}.1"),
            },
        );
        assert_eq!(fewer, "A ball is /*{*/dropped from rest/*}✓ Adam: Why? */.");
        assert_eq!(
            change(&fewer, Change::Remove { id }),
            "A ball is dropped from rest."
        );
    }

    #[test]
    fn unknown_ids_and_ranges_are_refused() {
        let source = Source::detached("é /*? a */");
        assert!(matches!(
            edits(&source, Change::Remove { id: "c9".into() }),
            Err(CommentsError::Unknown(_))
        ));
        assert!(matches!(
            edits(&source, Change::Remove { id: "c3.1".into() }),
            Err(CommentsError::Unknown(_))
        ));
        assert!(matches!(
            edits(
                &source,
                Change::Add {
                    range: 1..2,
                    note: Note::default()
                }
            ),
            Err(CommentsError::Range(_))
        ));
    }
}
