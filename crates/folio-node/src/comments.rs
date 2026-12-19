//! Comments on documents for a host (SPEC §12.5, #173): the comments on
//! each source, kept in the project's store beside it
//! ([`folio::comments`]), listed with where each is found in the source
//! now, added, replied to, resolved, edited and removed, moved through an
//! editor's edits, and handed to DOCX builds as Word comments.
//!
//! Every call reads the comment file from the store and writes it back
//! when it changes it, so the store stays the only copy. The host chooses
//! ids and gives times from its own clock; Folio keeps none (SPEC §2.4).
//! Where a comment is drawn on a page, the host asks the pages it laid
//! out (`Pages.find` over the comment's `start` and `end`).

use folio::comments::{self, Anchor, Comment, Comments, Located, Note, Placement, Reply};
use folio::edit::Edits;
use folio::store::SourceStore;
use serde::{Deserialize, Serialize};

use crate::host::{Host, HostError, HostResult};

/// A comment as a host sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostComment {
    /// Its id.
    pub id: String,
    /// Who wrote it.
    pub author: String,
    /// When, as the host's clock gave it.
    pub created: Option<String>,
    /// Its text, a paragraph per line.
    pub text: String,
    /// Whether it is resolved.
    pub resolved: bool,
    /// The bytes of the source it is on now: where its anchor is found in
    /// the project's text, or its last anchor where it is detached.
    pub start: usize,
    /// The byte after the last.
    pub end: usize,
    /// The text it was written on.
    pub quote: String,
    /// `exact`, `moved` (found elsewhere, or its text changed in place)
    /// or `detached` (found nowhere: shown apart in the panel).
    pub placement: &'static str,
    /// Its replies, in order.
    pub replies: Vec<HostReply>,
}

/// A reply as a host sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostReply {
    /// Its id.
    pub id: String,
    /// Who wrote it.
    pub author: String,
    /// When.
    pub created: Option<String>,
    /// Its text.
    pub text: String,
}

/// A new comment or reply, as a host gives it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewNote {
    /// Its id, unique among the file's comments and replies.
    pub id: String,
    /// Who writes it.
    pub author: String,
    /// When, from the host's clock, as an RFC 3339 time.
    #[serde(default)]
    pub created: Option<String>,
    /// Its text.
    pub text: String,
}

/// One replacement of an editor's edit, as `Editor` events give it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostReplacement {
    /// The first byte replaced.
    pub start: usize,
    /// The byte after the last.
    pub end: usize,
    /// What replaces them.
    pub text: String,
}

/// What [`Host::reanchor_comments`] did with a comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reanchored {
    /// The comment's id.
    pub id: String,
    /// `exact`, `moved` or `detached`.
    pub placement: &'static str,
}

fn placement_name(placement: Placement) -> &'static str {
    match placement {
        Placement::Exact => "exact",
        Placement::Moved => "moved",
        Placement::Detached => "detached",
    }
}

fn error(e: impl std::fmt::Display) -> HostError {
    HostError(e.to_string())
}

fn note(new: NewNote) -> (String, Note) {
    (
        new.id,
        Note {
            author: new.author,
            created: new.created,
            text: new.text,
        },
    )
}

fn host_comment(comment: &Comment, text: &str) -> HostComment {
    let (range, placement) = match comment.anchor.locate(text) {
        Located::Exact(range) => (range, "exact"),
        Located::Moved(range) => (range, "moved"),
        Located::Detached => (comment.anchor.range(), "detached"),
    };
    HostComment {
        id: comment.id.clone(),
        author: comment.note.author.clone(),
        created: comment.note.created.clone(),
        text: comment.note.text.clone(),
        resolved: comment.resolved,
        start: range.start,
        end: range.end,
        quote: comment.anchor.quote.clone(),
        placement,
        replies: comment
            .replies
            .iter()
            .map(|r| HostReply {
                id: r.id.clone(),
                author: r.note.author.clone(),
                created: r.note.created.clone(),
                text: r.note.text.clone(),
            })
            .collect(),
    }
}

impl Host {
    /// The project's text of a source.
    fn comment_text(&self, path: &str) -> HostResult<String> {
        self.world()
            .source(path)
            .map(|s| s.text().to_owned())
            .ok_or_else(|| HostError(format!("the project has no source `{path}`")))
    }

    fn read_comments(store: &dyn SourceStore, path: &str) -> HostResult<Comments> {
        Comments::read(store, path).map_err(error)
    }

    /// The comments on a source, in the order of their anchors, each where
    /// it is found in the project's text now. Changes nothing.
    pub fn comments(&self, store: &dyn SourceStore, path: &str) -> HostResult<Vec<HostComment>> {
        let text = self.comment_text(path)?;
        let comments = Self::read_comments(store, path)?;
        Ok(comments
            .comments
            .iter()
            .map(|c| host_comment(c, &text))
            .collect())
    }

    /// Adds a comment on bytes `start..end` of a source (empty for a place
    /// between two bytes), and saves the source's comments.
    pub fn add_comment(
        &mut self,
        store: &mut dyn SourceStore,
        path: &str,
        start: usize,
        end: usize,
        new: NewNote,
    ) -> HostResult<HostComment> {
        let text = self.comment_text(path)?;
        let anchor = Anchor::at(&text, start..end).ok_or_else(|| {
            HostError(format!(
                "{start}..{end} is not a range of `{path}` at character boundaries"
            ))
        })?;
        let mut comments = Self::read_comments(store, path)?;
        let (id, note) = note(new);
        let comment = Comment {
            id: id.clone(),
            anchor,
            note,
            resolved: false,
            replies: Vec::new(),
        };
        if !comments.add(comment) {
            return Err(HostError(format!("the id `{id}` is taken")));
        }
        comments.write(store).map_err(error)?;
        self.refresh_export(store)?;
        let added = comments.get(&id).expect("the comment was just added");
        Ok(host_comment(added, &text))
    }

    /// Changes a comment and saves the source's comments, and hands DOCX
    /// builds the comments again where they write them.
    fn change_comment(
        &mut self,
        store: &mut dyn SourceStore,
        path: &str,
        f: impl FnOnce(&mut Comments) -> HostResult<()>,
    ) -> HostResult<()> {
        let mut comments = Self::read_comments(store, path)?;
        f(&mut comments)?;
        comments.write(store).map_err(error)?;
        self.refresh_export(store)
    }

    /// Where DOCX builds write comments, hands them the store's comments
    /// as they are now ([`Host::export_comments`]).
    fn refresh_export(&mut self, store: &mut dyn SourceStore) -> HostResult<()> {
        if self.world().exports_comments() {
            self.export_comments(Some(store))?;
        }
        Ok(())
    }

    /// Adds a reply to the comment `to` on a source.
    pub fn reply_comment(
        &mut self,
        store: &mut dyn SourceStore,
        path: &str,
        to: &str,
        new: NewNote,
    ) -> HostResult<()> {
        self.change_comment(store, path, |comments| {
            let (id, note) = note(new);
            match comments.reply(to, Reply { id, note }) {
                true => Ok(()),
                false => Err(HostError(format!(
                    "there is no comment `{to}`, or the reply's id is taken"
                ))),
            }
        })
    }

    /// Marks a comment resolved, or open again.
    pub fn resolve_comment(
        &mut self,
        store: &mut dyn SourceStore,
        path: &str,
        id: &str,
        resolved: bool,
    ) -> HostResult<()> {
        self.change_comment(store, path, |comments| {
            let comment = comments
                .get_mut(id)
                .ok_or_else(|| HostError(format!("there is no comment `{id}`")))?;
            comment.resolved = resolved;
            Ok(())
        })
    }

    /// Replaces the text of a comment or reply.
    pub fn edit_comment(
        &mut self,
        store: &mut dyn SourceStore,
        path: &str,
        id: &str,
        text: &str,
    ) -> HostResult<()> {
        self.change_comment(store, path, |comments| {
            for comment in &mut comments.comments {
                if comment.id == id {
                    comment.note.text = text.to_owned();
                    return Ok(());
                }
                if let Some(reply) = comment.replies.iter_mut().find(|r| r.id == id) {
                    reply.note.text = text.to_owned();
                    return Ok(());
                }
            }
            Err(HostError(format!("there is no comment or reply `{id}`")))
        })
    }

    /// Removes a comment with its replies, or one reply. Returns whether
    /// there was one.
    pub fn remove_comment(
        &mut self,
        store: &mut dyn SourceStore,
        path: &str,
        id: &str,
    ) -> HostResult<bool> {
        let mut removed = false;
        self.change_comment(store, path, |comments| {
            removed = comments.remove(id);
            Ok(())
        })?;
        Ok(removed)
    }

    /// Moves the anchors of a source's comments through an editor's edits
    /// (an `Editor` event's `changes`) and saves them. It reads no text,
    /// so the host may pass each event's changes after later edits, as
    /// long as it passes every event's, in order.
    pub fn follow_comments(
        &mut self,
        store: &mut dyn SourceStore,
        path: &str,
        changes: Vec<Vec<HostReplacement>>,
    ) -> HostResult<()> {
        let mut edits = Vec::with_capacity(changes.len());
        for change in changes {
            let mut one = Edits::new();
            let mut last = 0;
            for r in change {
                if r.end < r.start || r.start < last {
                    return Err(HostError(
                        "the replacements of an edit must be in order and not overlap".into(),
                    ));
                }
                last = r.end;
                one.replace(r.start..r.end, r.text);
            }
            edits.push(one);
        }
        self.change_comment(store, path, |comments| {
            comments.follow(&edits);
            Ok(())
        })
    }

    /// Finds every anchor of a source's comments again in the project's
    /// text, after the source changed outside the editor (a reload, a
    /// merge), and saves those that moved.
    pub fn reanchor_comments(
        &mut self,
        store: &mut dyn SourceStore,
        path: &str,
    ) -> HostResult<Vec<Reanchored>> {
        let text = self.comment_text(path)?;
        let mut placed = Vec::new();
        self.change_comment(store, path, |comments| {
            placed = comments
                .reanchor(&text)
                .into_iter()
                .map(|(id, p)| Reanchored {
                    id,
                    placement: placement_name(p),
                })
                .collect();
            Ok(())
        })?;
        Ok(placed)
    }

    /// Has DOCX builds write the comments of every source in the store as
    /// Word comments (D-173-3), those found again in the project's text;
    /// or, with `None`, none. While they do, each call that changes a
    /// comment hands them the comments again. Returns the comment files it could not read,
    /// each with why, which it leaves out.
    pub fn export_comments(
        &mut self,
        store: Option<&mut dyn SourceStore>,
    ) -> HostResult<Vec<String>> {
        let Some(store) = store else {
            self.world_mut().set_export_comments(None);
            return Ok(Vec::new());
        };
        let (exported, errors) = comments::export(store, self.world()).map_err(error)?;
        self.world_mut().set_export_comments(Some(exported));
        Ok(errors
            .into_iter()
            .map(|(path, e)| format!("{path}: {e}"))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use folio::store::MemoryStore;

    use super::*;

    const MANIFEST: &str =
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";

    fn host() -> (Host, MemoryStore) {
        let mut store = MemoryStore::from_files([
            ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
            (
                "main.fol".to_owned(),
                b"One claim. Another claim.\n".to_vec(),
            ),
        ]);
        (crate::store::open(&mut store).unwrap(), store)
    }

    fn new(id: &str, text: &str) -> NewNote {
        NewNote {
            id: id.into(),
            author: "Adam".into(),
            created: Some("2026-12-19T16:00:00Z".into()),
            text: text.into(),
        }
    }

    #[test]
    fn comments_are_kept_in_the_store() {
        let (mut host, mut store) = host();
        let added = host
            .add_comment(&mut store, "main.fol", 11, 18, new("c1", "Which?"))
            .unwrap();
        assert_eq!(added.quote, "Another");
        assert_eq!(added.placement, "exact");
        assert!(store.files().contains_key(".folio/comments/main.fol.toml"));
        host.reply_comment(&mut store, "main.fol", "c1", new("r1", "The second."))
            .unwrap();
        host.resolve_comment(&mut store, "main.fol", "c1", true)
            .unwrap();
        host.edit_comment(&mut store, "main.fol", "r1", "The second one.")
            .unwrap();
        let listed = host.comments(&store, "main.fol").unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].resolved);
        assert_eq!(listed[0].replies[0].text, "The second one.");
        assert!(
            host.add_comment(&mut store, "main.fol", 0, 3, new("r1", "x"))
                .is_err()
        );
        assert!(host.remove_comment(&mut store, "main.fol", "c1").unwrap());
        assert!(!store.files().contains_key(".folio/comments/main.fol.toml"));
    }

    #[test]
    fn anchors_follow_edits_and_reloads() {
        let (mut host, mut store) = host();
        host.add_comment(&mut store, "main.fol", 11, 18, new("c1", "Which?"))
            .unwrap();
        // An edit inserts "Now. " at the start.
        host.set_source("main.fol", "Now. One claim. Another claim.\n")
            .unwrap();
        host.follow_comments(
            &mut store,
            "main.fol",
            vec![vec![HostReplacement {
                start: 0,
                end: 0,
                text: "Now. ".into(),
            }]],
        )
        .unwrap();
        let listed = host.comments(&store, "main.fol").unwrap();
        assert_eq!((listed[0].start, listed[0].placement), (16, "exact"));
        // A change elsewhere, found again by its quote.
        host.set_source("main.fol", "Intro. Now. One claim. Another claim.\n")
            .unwrap();
        let placed = host.reanchor_comments(&mut store, "main.fol").unwrap();
        assert_eq!(placed[0].placement, "moved");
        assert_eq!(host.comments(&store, "main.fol").unwrap()[0].start, 23);
    }

    #[test]
    fn exported_comments_reach_docx_builds() {
        let (mut host, mut store) = host();
        let docx = |host: &Host| host.compile(None, "docx", None).unwrap().output.unwrap();
        let has = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
        let plain = docx(&host);
        // Asked for before there are any: comments added later are written.
        assert!(host.export_comments(Some(&mut store)).unwrap().is_empty());
        assert_eq!(docx(&host), plain);
        host.add_comment(&mut store, "main.fol", 11, 18, new("c1", "Which?"))
            .unwrap();
        let commented = docx(&host);
        assert!(has(&commented, b"word/comments.xml"));
        assert!(!has(&plain, b"word/comments.xml"));
        host.remove_comment(&mut store, "main.fol", "c1").unwrap();
        assert_eq!(docx(&host), plain);
        host.add_comment(&mut store, "main.fol", 11, 18, new("c1", "Which?"))
            .unwrap();
        host.export_comments(None).unwrap();
        assert_eq!(docx(&host), plain);
    }
}
