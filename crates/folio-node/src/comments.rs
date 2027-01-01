//! Comments on documents for a host (SPEC §12.5, #173): the remarks in a
//! source (`/*? … */`, [`folio::comments`]), listed with the text each is
//! on, the text edits that add, answer, resolve, change and remove them,
//! which the host applies through its editor (an `editSource` operation
//! per edit, so they are undone like any edit), and whether DOCX builds
//! write them as Word comments.
//!
//! The host gives authors and times from its own clock; Folio keeps none
//! (SPEC §2.4). Where a comment is drawn on a page, the host asks the
//! pages it laid out (`Pages.find` over the comment's `start` and `end`).

use folio::comments::{self, Change, Comment, Note};
use serde::{Deserialize, Serialize};

use crate::host::{Host, HostError, HostResult};

/// A comment as a host sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostComment {
    /// Its id: valid until the next edit of the source.
    pub id: String,
    /// Who wrote it; empty where the remark does not say.
    pub author: String,
    /// When, as written.
    pub created: Option<String>,
    /// Its text, a paragraph per line.
    pub text: String,
    /// Whether it is resolved.
    pub resolved: bool,
    /// The bytes of the source it is on.
    pub start: usize,
    /// The byte after the last.
    pub end: usize,
    /// The text it is on.
    pub quote: String,
    /// Its replies, in order.
    pub replies: Vec<HostReply>,
}

/// A reply as a host sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostReply {
    /// Its id, `<comment id>.<n>`.
    pub id: String,
    /// Who wrote it.
    pub author: String,
    /// When.
    pub created: Option<String>,
    /// Its text.
    pub text: String,
}

/// A change to a source's comments, as a host gives it.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum HostChange {
    /// A comment on bytes `start..end` (equal for the word at a place).
    Add {
        /// The first byte.
        start: usize,
        /// The byte after the last.
        end: usize,
        /// Who writes it.
        author: String,
        /// When, from the host's clock (`2026-12-19` or an RFC 3339 time).
        #[serde(default)]
        created: Option<String>,
        /// Its text.
        text: String,
    },
    /// A reply to the comment `to`.
    Reply {
        /// The comment's id.
        to: String,
        /// Who writes it.
        author: String,
        /// When.
        #[serde(default)]
        created: Option<String>,
        /// Its text.
        text: String,
    },
    /// A comment marked resolved, or open again.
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

/// A text edit of a source: bytes `start..end` replaced by `text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostEdit {
    /// The first byte replaced.
    pub start: usize,
    /// The byte after the last.
    pub end: usize,
    /// What replaces them.
    pub text: String,
}

fn host_comment(comment: Comment) -> HostComment {
    let id = comment.id;
    HostComment {
        author: comment.note.author,
        created: comment.note.date,
        text: comment.note.text,
        resolved: comment.resolved,
        start: comment.range.start,
        end: comment.range.end,
        quote: comment.quote,
        replies: comment
            .replies
            .into_iter()
            .enumerate()
            .map(|(i, r)| HostReply {
                id: format!("{id}.{}", i + 1),
                author: r.author,
                created: r.date,
                text: r.text,
            })
            .collect(),
        id,
    }
}

fn note(author: String, date: Option<String>, text: String) -> Note {
    Note { author, date, text }
}

impl Host {
    fn comment_source(&self, path: &str) -> HostResult<folio::Source> {
        self.world()
            .source(path)
            .ok_or_else(|| HostError(format!("the project has no source `{path}`")))
    }

    /// The comments in a source, in the order of their remarks.
    pub fn comments(&self, path: &str) -> HostResult<Vec<HostComment>> {
        let source = self.comment_source(path)?;
        Ok(comments::comments(&source)
            .into_iter()
            .map(host_comment)
            .collect())
    }

    /// The text edits that make a change to a source's comments, latest
    /// bytes first, for the host to apply in one editor transaction.
    pub fn comment_edits(&self, path: &str, change: HostChange) -> HostResult<Vec<HostEdit>> {
        let source = self.comment_source(path)?;
        let change = match change {
            HostChange::Add {
                start,
                end,
                author,
                created,
                text,
            } => Change::Add {
                range: start..end,
                note: note(author, created, text),
            },
            HostChange::Reply {
                to,
                author,
                created,
                text,
            } => Change::Reply {
                to,
                note: note(author, created, text),
            },
            HostChange::Resolve { id, resolved } => Change::Resolve { id, resolved },
            HostChange::Edit { id, text } => Change::Edit { id, text },
            HostChange::Remove { id } => Change::Remove { id },
        };
        let edits = comments::edits(&source, change).map_err(|e| HostError(e.to_string()))?;
        Ok(edits
            .into_iter()
            .map(|e| HostEdit {
                start: e.range.start,
                end: e.range.end,
                text: e.text,
            })
            .collect())
    }

    /// Has DOCX builds write the remarks in the sources as Word comments
    /// (D-173-3), or none.
    pub fn export_comments(&mut self, on: bool) {
        self.world_mut().set_export_comments(on);
    }
}

#[cfg(test)]
mod tests {
    use folio::store::MemoryStore;

    use super::*;

    const MANIFEST: &str =
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n";

    const MAIN: &str = "One claim. Another claim.\n";

    fn host() -> Host {
        let mut store = MemoryStore::from_files([
            ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
            ("main.fol".to_owned(), MAIN.as_bytes().to_vec()),
        ]);
        crate::store::open(&mut store).unwrap()
    }

    fn apply(host: &mut Host, edits: &[HostEdit]) {
        let mut text = host.world().source("main.fol").unwrap().text().to_owned();
        for e in edits {
            text.replace_range(e.start..e.end, &e.text);
        }
        host.set_source("main.fol", &text).unwrap();
    }

    fn add(start: usize, end: usize, text: &str) -> HostChange {
        HostChange::Add {
            start,
            end,
            author: "Adam".into(),
            created: Some("2026-12-19T16:00:00Z".into()),
            text: text.into(),
        }
    }

    #[test]
    fn comments_are_written_in_the_source() {
        let mut host = host();
        let edits = host
            .comment_edits("main.fol", add(11, 18, "Which?"))
            .unwrap();
        apply(&mut host, &edits);
        let text = host.world().source("main.fol").unwrap().text().to_owned();
        assert_eq!(
            text,
            "One claim. Another/*? Adam 2026-12-19T16:00:00Z: Which? */ claim.\n"
        );
        let listed = host.comments("main.fol").unwrap();
        assert_eq!(listed[0].quote, "Another");
        let id = listed[0].id.clone();
        let reply = HostChange::Reply {
            to: id.clone(),
            author: "Kim".into(),
            created: None,
            text: "The second.".into(),
        };
        let edits = host.comment_edits("main.fol", reply).unwrap();
        apply(&mut host, &edits);
        let listed = host.comments("main.fol").unwrap();
        assert_eq!(listed[0].replies[0].id, format!("{id}.1"));
        assert_eq!(listed[0].replies[0].text, "The second.");
        let edits = host
            .comment_edits("main.fol", HostChange::Remove { id })
            .unwrap();
        apply(&mut host, &edits);
        assert_eq!(host.world().source("main.fol").unwrap().text(), MAIN);
        assert!(
            host.comment_edits("main.fol", HostChange::Remove { id: "c0".into() })
                .is_err()
        );
    }

    #[test]
    fn changes_read_as_hosts_write_them() {
        let change: HostChange = serde_json::from_value(serde_json::json!({
            "kind": "resolve", "id": "c3", "resolved": true
        }))
        .unwrap();
        assert!(matches!(change, HostChange::Resolve { resolved: true, .. }));
        assert!(
            serde_json::from_value::<HostChange>(serde_json::json!({
                "kind": "resolve", "id": "c3", "resolved": true, "extra": 1
            }))
            .is_err()
        );
    }

    #[test]
    fn remarks_reach_docx_builds_when_asked() {
        let mut host = host();
        let docx = |host: &Host| host.compile(None, "docx", None).unwrap().output.unwrap();
        let has = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
        let plain = docx(&host);
        let edits = host
            .comment_edits("main.fol", add(11, 18, "Which?"))
            .unwrap();
        apply(&mut host, &edits);
        assert_eq!(docx(&host), plain);
        host.export_comments(true);
        assert!(has(&docx(&host), b"word/comments.xml"));
        host.export_comments(false);
        assert_eq!(docx(&host), plain);
    }
}
