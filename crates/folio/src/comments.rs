//! Comments on documents (SPEC §12.5, #173): remarks a reader attaches to
//! text or an element of a rendered page, kept beside the sources and
//! never in them.
//!
//! **Storage** (D-173-1). The comments on a source are a file of their
//! own, [`file_path`]: `.folio/comments/main.fol.toml` for `main.fol`. It
//! is a hidden file of the project, so no build reads it (SPEC §12.1) and
//! no output can carry a comment by accident; a host's store holds it like
//! any other file ([`crate::store::SourceStore`]), so Folio Studio on a
//! folder and a host application on its own store keep comments alike.
//! [`Comments::read`] and [`Comments::write`] read and write it through a
//! store; [`Comments::parse`] and [`Comments::to_toml`] are the format.
//! Folio writes the whole file in one form, comments in the order of their
//! anchors, so that two people's comments on different places merge.
//!
//! **Anchoring** (D-173-2). A comment is anchored to a range of its
//! source's bytes ([`Anchor`]), with the text it quotes and up to
//! [`CONTEXT`] characters on each side. Node identity is not saved (SPEC
//! §12.4), so the quote is what finds the place again. While an editor
//! holds the file, [`Comments::follow`] moves anchors through each
//! transaction's edits exactly. When the file changed elsewhere, as after
//! an edit in another editor or a merge, [`Comments::reanchor`] finds each
//! quote again: where it stood, else the occurrence whose surroundings
//! match best and, among those, the nearest, else the text between its
//! surroundings where only the quote changed. A comment found nowhere is
//! [`Placement::Detached`]: kept, with its last anchor, for the panel to
//! show apart until it is deleted or anchored again.
//!
//! **Export** (D-173-3). [`export`] gives the world the comments a DOCX
//! build writes as Word comments ([`crate::World::set_export_comments`]),
//! each found again in the world's text, detached comments left out. No
//! other target reads them.

use std::fmt::{self, Display, Formatter};
use std::io;
use std::ops::Range;

use ecow::EcoVec;
use folio_core::comments::{ExportAnchor, ExportComment, ExportNote, Exported};
use folio_syntax::fmt::Edits;

use crate::span_map::{Found, Index};
use crate::store::SourceStore;
use crate::{ProjectPath, World};

/// The directory of comment files, from the project's root: hidden, so no
/// build reads it.
pub const DIR: &str = ".folio/comments";

/// The format of comment files that this compiler reads and writes.
pub const FORMAT: i64 = 1;

/// The characters of text an anchor keeps on each side of its quote.
pub const CONTEXT: usize = 32;

/// The path of the comment file of a source: `.folio/comments/<path>.toml`.
pub fn file_path(source: &str) -> String {
    format!("{DIR}/{source}.toml")
}

/// The source a comment file's path is for, or `None` for a path that is
/// not one.
pub fn source_of(path: &str) -> Option<&str> {
    path.strip_prefix(DIR)?
        .strip_prefix('/')?
        .strip_suffix(".toml")
}

/// The comments on one source file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comments {
    /// The source's project path.
    pub source: String,
    /// The comments, in the order of their anchors.
    pub comments: Vec<Comment>,
}

/// A comment, with its replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    /// Its id, unique among the file's comments and replies; the host
    /// chooses it.
    pub id: String,
    /// The text it is anchored to.
    pub anchor: Anchor,
    /// Its text, with who wrote it and when.
    pub note: Note,
    /// Whether it is resolved.
    pub resolved: bool,
    /// Its replies, in order.
    pub replies: Vec<Reply>,
}

/// A reply to a comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// Its id, unique among the file's comments and replies.
    pub id: String,
    /// Its text, with who wrote it and when.
    pub note: Note,
}

/// The text of a comment or reply, who wrote it and when.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Note {
    /// Who wrote it, as the host names them.
    pub author: String,
    /// When, as an RFC 3339 time from the host's clock (Folio keeps no
    /// clock, SPEC §2.4).
    pub created: Option<String>,
    /// The text, a paragraph per line.
    pub text: String,
}

/// Where a comment is anchored: bytes of its source, with the text they
/// held and the text around them when the anchor was last placed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Anchor {
    /// The first byte.
    pub start: usize,
    /// The byte after the last; `start` for a place between two bytes.
    pub end: usize,
    /// The text of the bytes.
    pub quote: String,
    /// Up to [`CONTEXT`] characters before them.
    pub before: String,
    /// Up to [`CONTEXT`] characters after them.
    pub after: String,
}

impl Anchor {
    /// An anchor at `range` of `text`, or `None` where the range is not
    /// one of the text's: reversed, past its end or not at character
    /// boundaries.
    pub fn at(text: &str, range: Range<usize>) -> Option<Self> {
        let quote = text.get(range.clone())?;
        let before = &text[..range.start];
        let before = &before[before
            .char_indices()
            .rev()
            .nth(CONTEXT - 1)
            .map_or(0, |(i, _)| i)..];
        let after = &text[range.end..];
        let after = &after[..after
            .char_indices()
            .nth(CONTEXT)
            .map_or(after.len(), |(i, _)| i)];
        Some(Self {
            start: range.start,
            end: range.end,
            quote: quote.to_owned(),
            before: before.to_owned(),
            after: after.to_owned(),
        })
    }

    /// The bytes it is anchored to.
    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    /// Where the anchor is in `text`, found again by [`Comments::reanchor`]'s
    /// rules, without changing it.
    pub fn locate(&self, text: &str) -> Located {
        if text.get(self.range()) == Some(self.quote.as_str())
            && (!self.quote.is_empty() || self.context_at(text, self.start, self.end) > 0)
        {
            return Located::Exact(self.range());
        }
        // The quote elsewhere, unless its surroundings match far worse
        // than the anchor's own surroundings found around other text, or
        // found with nothing between them: the quoted text was deleted.
        let quoted = self.by_quote(text);
        let bracketed = self.by_context(text);
        let context = self.before.chars().count() + self.after.chars().count();
        let strong = |score: usize| score * 2 >= context;
        match (quoted, bracketed) {
            (Some((range, score)), Some(_)) if strong(score) => Located::Moved(range),
            (Some((range, score)), Some(Bracketed::Deleted)) if strong(score) => {
                Located::Moved(range)
            }
            (_, Some(Bracketed::Deleted)) => Located::Detached,
            (_, Some(Bracketed::Between(range))) | (Some((range, _)), None) => {
                Located::Moved(range)
            }
            (None, None) => Located::Detached,
        }
    }

    /// The characters of the anchor's surroundings that match the text
    /// around `start..end`.
    fn context_at(&self, text: &str, start: usize, end: usize) -> usize {
        let before = self
            .before
            .chars()
            .rev()
            .zip(text[..start].chars().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let after = self
            .after
            .chars()
            .zip(text[end..].chars())
            .take_while(|(a, b)| a == b)
            .count();
        before + after
    }

    /// The occurrence of the quote whose surroundings match best, the
    /// nearest of those, where the match is good enough, with the
    /// characters of the surroundings that match.
    fn by_quote(&self, text: &str) -> Option<(Range<usize>, usize)> {
        if self.quote.is_empty() {
            return None;
        }
        let mut best: Option<(usize, usize, usize)> = None;
        let mut count = 0usize;
        for (at, _) in text.match_indices(self.quote.as_str()).take(MAX_CANDIDATES) {
            count += 1;
            let end = at + self.quote.len();
            let score = self.context_at(text, at, end);
            let distance = at.abs_diff(self.start);
            let better = match best {
                None => true,
                Some((s, d, _)) => score > s || (score == s && distance < d),
            };
            if better {
                best = Some((score, distance, at));
            }
        }
        let (score, _, at) = best?;
        // A short quote that occurs elsewhere needs some of its context:
        // a shared space or line break is not enough.
        let long = self.quote.chars().count() >= LONG_QUOTE;
        let context = self.before.chars().count() + self.after.chars().count();
        (score >= MIN_CONTEXT.min(context) || long || count == 1)
            .then(|| (at..at + self.quote.len(), score))
    }

    /// The text between the anchor's surroundings, where both are found
    /// near each other and something stands between them: the quoted text
    /// was changed in place; or that nothing does, and it was deleted.
    fn by_context(&self, text: &str) -> Option<Bracketed> {
        if self.before.chars().count() < MIN_CONTEXT || self.after.chars().count() < MIN_CONTEXT {
            return None;
        }
        let window = (self.quote.len() * 4).max(256);
        let mut best: Option<(usize, Range<usize>)> = None;
        let mut deleted = false;
        for (at, _) in text
            .match_indices(self.before.as_str())
            .take(MAX_CANDIDATES)
        {
            let start = at + self.before.len();
            let rest = &text[start..floor_boundary(text, start + window)];
            let Some(gap) = rest.find(self.after.as_str()) else {
                continue;
            };
            if gap == 0 && !self.quote.is_empty() {
                deleted = true;
                continue;
            }
            let distance = start.abs_diff(self.start);
            if best.as_ref().is_none_or(|(d, _)| distance < *d) {
                best = Some((distance, start..start + gap));
            }
        }
        match best {
            Some((_, range)) => Some(Bracketed::Between(range)),
            None => deleted.then_some(Bracketed::Deleted),
        }
    }

    /// Maps the anchor through edits of the text, each on the text the one
    /// before left: text inserted at either end stays outside, text that
    /// replaces part of it is inside. Its quote and surroundings are the
    /// same edits made on the text it keeps, so it needs no copy of the
    /// source and follows edits in order whenever they are passed. Once
    /// the edits delete everything it held, it keeps its quote, and
    /// [`Anchor::locate`] reports it detached unless the text comes back.
    ///
    /// The anchor must hold its quote in the text before the edits: after
    /// a change outside the editor, [`Comments::reanchor`] first.
    fn follow(&mut self, changes: &[Edits]) {
        // An anchor whose text was deleted keeps its quote, which the text
        // no longer holds: it is not part of the text it keeps.
        let deleted_quote = self.quote.clone();
        for edits in changes {
            let (s, e) = map_range(self.start, self.end, edits);
            let held = match self.start == self.end {
                true => "",
                false => self.quote.as_str(),
            };
            // The text it keeps, `before`, `quote` and `after` in a row,
            // edited where the edits reach it; an edit across its edge cuts
            // it there.
            let mut window = format!("{}{}{}", self.before, held, self.after);
            let mut ws = self.start.saturating_sub(self.before.len());
            for edit in edits.iter().rev() {
                let (a, b) = (edit.range.start, edit.range.end);
                let we = ws + window.len();
                if a >= we {
                    continue;
                }
                if b <= ws {
                    ws = offset(ws, edit.text.len() as isize - (b - a) as isize);
                    continue;
                }
                match (a >= ws, b <= we) {
                    (true, true) => window.replace_range(a - ws..b - ws, &edit.text),
                    (false, true) => {
                        window.replace_range(..b - ws, "");
                        ws = a + edit.text.len();
                    }
                    (true, false) => window.truncate(a - ws),
                    (false, false) => {
                        window.clear();
                        ws = a + edit.text.len();
                    }
                }
            }
            let we = ws + window.len();
            let s = s.clamp(ws, we);
            let e = e.clamp(s, we);
            let quote = &window[s - ws..e - ws];
            let before = &window[..s - ws];
            let before = &before[before
                .char_indices()
                .rev()
                .nth(CONTEXT - 1)
                .map_or(0, |(i, _)| i)..];
            let after = &window[e - ws..];
            let after = &after[..after
                .char_indices()
                .nth(CONTEXT)
                .map_or(after.len(), |(i, _)| i)];
            *self = Self {
                start: s,
                end: e,
                quote: quote.to_owned(),
                before: before.to_owned(),
                after: after.to_owned(),
            };
        }
        if self.start == self.end && !deleted_quote.is_empty() {
            self.quote = deleted_quote;
        }
    }
}

/// Maps the range `start..end` through edits of one text, given in the
/// order of their ranges on the text before them all: text inserted at
/// either end stays outside, text that replaces part of it is inside.
fn map_range(start: usize, end: usize, edits: &Edits) -> (usize, usize) {
    let mut shift: isize = 0;
    let (mut ns, mut ne) = (None, None);
    for edit in edits {
        let (a, b) = (edit.range.start, edit.range.end);
        let len = edit.text.len();
        if ns.is_none() {
            if start < a || (start == a && a < b) {
                ns = Some(offset(start, shift));
            } else if start < b {
                ns = Some(offset(a, shift));
            }
        }
        if ne.is_none() {
            if end <= a {
                ne = Some(offset(end, shift));
            } else if end < b {
                ne = Some(offset(a, shift) + len);
            }
        }
        shift += len as isize - (b - a) as isize;
    }
    let s = ns.unwrap_or_else(|| offset(start, shift));
    let e = ne.unwrap_or_else(|| offset(end, shift)).max(s);
    (s, e)
}

/// How many occurrences of a quote or its context are weighed at most.
const MAX_CANDIDATES: usize = 10_000;
/// The characters of a quote long enough to be found without context.
const LONG_QUOTE: usize = 8;
/// The characters of context on each side that finding a changed quote
/// between its surroundings needs.
const MIN_CONTEXT: usize = 4;

fn offset(at: usize, shift: isize) -> usize {
    at.saturating_add_signed(shift)
}

/// The largest character boundary of `text` at or before `at`.
fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Where an anchor is in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located {
    /// Where it was, holding its quote.
    Exact(Range<usize>),
    /// Found elsewhere, or its quote changed between its surroundings.
    Moved(Range<usize>),
    /// Found nowhere.
    Detached,
}

/// What an anchor's surroundings enclose where they are found together.
enum Bracketed {
    /// Text other than the quote.
    Between(Range<usize>),
    /// Nothing: the quoted text was deleted.
    Deleted,
}

/// What [`Comments::reanchor`] did with a comment.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Placement {
    /// Its anchor was where it was.
    Exact,
    /// Its anchor moved to where the quote was found.
    Moved,
    /// Its quote was found nowhere; its anchor is as it was.
    Detached,
}

/// Why a comment file could not be read.
#[derive(Debug)]
pub enum CommentsError {
    /// The store failed.
    Io(io::Error),
    /// The file is not a comment file this compiler reads.
    Format(String),
}

impl Display for CommentsError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "cannot read the comments: {e}"),
            Self::Format(e) => write!(f, "the comment file is not valid: {e}"),
        }
    }
}

impl std::error::Error for CommentsError {}

impl Comments {
    /// No comments on a source.
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            comments: Vec::new(),
        }
    }

    /// Reads the comments on a source from a store: none where the store
    /// has no comment file for it.
    pub fn read(store: &dyn SourceStore, source: &str) -> Result<Self, CommentsError> {
        match store.read(&file_path(source)).map_err(CommentsError::Io)? {
            None => Ok(Self::new(source)),
            Some(bytes) => {
                let text = String::from_utf8(bytes)
                    .map_err(|_| CommentsError::Format("it is not UTF-8".into()))?;
                let mut comments = Self::parse(&text)?;
                comments.source = source.to_owned();
                Ok(comments)
            }
        }
    }

    /// Writes the comments to their file in a store, or removes the file
    /// where there are none. Writes nothing where the file holds them
    /// already.
    pub fn write(&self, store: &mut dyn SourceStore) -> io::Result<()> {
        let path = file_path(&self.source);
        if self.comments.is_empty() {
            store.remove(&path)?;
            return Ok(());
        }
        let text = self.to_toml();
        if store.read(&path)?.as_deref() == Some(text.as_bytes()) {
            return Ok(());
        }
        store.write(&path, text.as_bytes())
    }

    /// The comment with an id.
    pub fn get(&self, id: &str) -> Option<&Comment> {
        self.comments.iter().find(|c| c.id == id)
    }

    /// The comment with an id, to change.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut Comment> {
        self.comments.iter_mut().find(|c| c.id == id)
    }

    /// Whether a comment or reply has the id.
    pub fn contains_id(&self, id: &str) -> bool {
        self.comments
            .iter()
            .any(|c| c.id == id || c.replies.iter().any(|r| r.id == id))
    }

    /// Adds a comment in the order of anchors. Returns `false`, adding
    /// nothing, where its id or a reply's is taken.
    pub fn add(&mut self, comment: Comment) -> bool {
        if self.contains_id(&comment.id) || comment.replies.iter().any(|r| self.contains_id(&r.id))
        {
            return false;
        }
        let at = self
            .comments
            .partition_point(|c| order(c) <= order(&comment));
        self.comments.insert(at, comment);
        true
    }

    /// Adds a reply to the comment `to`. Returns `false` where there is no
    /// such comment or the reply's id is taken.
    pub fn reply(&mut self, to: &str, reply: Reply) -> bool {
        if self.contains_id(&reply.id) {
            return false;
        }
        match self.get_mut(to) {
            Some(comment) => {
                comment.replies.push(reply);
                true
            }
            None => false,
        }
    }

    /// Removes the comment or reply with an id. Returns whether there was
    /// one.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.comments.len();
        self.comments.retain(|c| c.id != id);
        if self.comments.len() != before {
            return true;
        }
        for comment in &mut self.comments {
            let before = comment.replies.len();
            comment.replies.retain(|r| r.id != id);
            if comment.replies.len() != before {
                return true;
            }
        }
        false
    }

    /// Moves every anchor through an editor's edits of the source, as
    /// [`crate::edit::Editor::transact`], `undo` and `redo` return them,
    /// in the order they were made. It reads no text, so a host may pass
    /// edits after the source has changed again, as long as it passes
    /// them all, in order. The anchors must hold their quotes in the text
    /// before the edits ([`Comments::reanchor`] after an outside change).
    pub fn follow(&mut self, changes: &[Edits]) {
        for comment in &mut self.comments {
            comment.anchor.follow(changes);
        }
        self.sort();
    }

    /// Finds every anchor again in the source's text, after it changed
    /// outside the editor that held it, and moves those found elsewhere.
    /// Returns what happened to each comment, by id.
    pub fn reanchor(&mut self, text: &str) -> Vec<(String, Placement)> {
        let mut placed = Vec::new();
        for comment in &mut self.comments {
            let placement = match comment.anchor.locate(text) {
                Located::Exact(_) => Placement::Exact,
                Located::Moved(range) => {
                    if let Some(anchor) = Anchor::at(text, range) {
                        comment.anchor = anchor;
                    }
                    Placement::Moved
                }
                Located::Detached => Placement::Detached,
            };
            placed.push((comment.id.clone(), placement));
        }
        self.sort();
        placed
    }

    /// The parts of pages that show each comment's anchor, by id, for a
    /// viewer to draw the comments over (SPEC §12.5): what
    /// [`crate::span_map::Index::find`] finds for the bytes where the
    /// anchor is found in `text`, the source the pages were made from.
    /// A detached comment, and one whose anchor no page shows, has none.
    pub fn areas(&self, index: &Index, text: &str) -> Vec<(String, Vec<Found>)> {
        self.comments
            .iter()
            .map(|c| {
                let found = match c.anchor.locate(text) {
                    Located::Exact(range) | Located::Moved(range) => {
                        index.find(&self.source, range)
                    }
                    Located::Detached => Vec::new(),
                };
                (c.id.clone(), found)
            })
            .collect()
    }

    fn sort(&mut self) {
        self.comments.sort_by(|a, b| order(a).cmp(&order(b)));
    }

    /// Parses a comment file. Keys this compiler does not know are
    /// ignored, so that a later format can add some.
    pub fn parse(text: &str) -> Result<Self, CommentsError> {
        use toml::de::{DeTable, DeValue};

        let err = |m: &str| CommentsError::Format(m.to_owned());
        let root = DeTable::parse(text)
            .map_err(|e| CommentsError::Format(e.message().trim_end().to_owned()))?;
        let root = root.get_ref();
        let format = match root.get("format").map(|v| v.get_ref()) {
            Some(DeValue::Integer(i)) => i64::from_str_radix(i.as_str(), i.radix()).ok(),
            _ => None,
        };
        if format != Some(FORMAT) {
            return Err(err(&format!("expected `format = {FORMAT}`")));
        }
        let source = string(root, "source").unwrap_or_default();
        let mut comments = Vec::new();
        if let Some(value) = root.get("comment") {
            let DeValue::Array(array) = value.get_ref() else {
                return Err(err("`comment` must be an array of tables"));
            };
            for item in array.iter() {
                let DeValue::Table(table) = item.get_ref() else {
                    return Err(err("each `comment` must be a table"));
                };
                let id = string(table, "id").ok_or_else(|| err("a comment needs an `id`"))?;
                let Some(DeValue::Table(anchor)) = table.get("anchor").map(|v| v.get_ref()) else {
                    return Err(err(&format!("comment `{id}` needs an `anchor` table")));
                };
                let start = integer(anchor, "start");
                let end = integer(anchor, "end");
                let (Some(start), Some(end)) = (start, end) else {
                    return Err(err(&format!(
                        "the anchor of comment `{id}` needs a `start` and an `end`"
                    )));
                };
                if end < start {
                    return Err(err(&format!(
                        "the anchor of comment `{id}` ends before it starts"
                    )));
                }
                let mut replies = Vec::new();
                if let Some(value) = table.get("reply") {
                    let DeValue::Array(array) = value.get_ref() else {
                        return Err(err("`reply` must be an array of tables"));
                    };
                    for item in array.iter() {
                        let DeValue::Table(reply) = item.get_ref() else {
                            return Err(err("each `reply` must be a table"));
                        };
                        let id = string(reply, "id").ok_or_else(|| err("a reply needs an `id`"))?;
                        replies.push(Reply {
                            id,
                            note: note(reply),
                        });
                    }
                }
                comments.push(Comment {
                    id,
                    anchor: Anchor {
                        start,
                        end,
                        quote: string(anchor, "quote").unwrap_or_default(),
                        before: string(anchor, "before").unwrap_or_default(),
                        after: string(anchor, "after").unwrap_or_default(),
                    },
                    note: note(table),
                    resolved: matches!(
                        table.get("resolved").map(|v| v.get_ref()),
                        Some(DeValue::Boolean(true))
                    ),
                    replies,
                });
            }
        }
        let mut parsed = Self { source, comments };
        let mut seen = std::collections::HashSet::new();
        for comment in &parsed.comments {
            for id in std::iter::once(&comment.id).chain(comment.replies.iter().map(|r| &r.id)) {
                if !seen.insert(id.clone()) {
                    return Err(err(&format!("the id `{id}` is used twice")));
                }
            }
        }
        parsed.sort();
        Ok(parsed)
    }

    /// The comment file's text: the format, the source, then each comment
    /// in the order of its anchor, its replies after it.
    pub fn to_toml(&self) -> String {
        use std::fmt::Write;

        let mut out = String::new();
        let _ = writeln!(
            out,
            "# Comments on {}, kept by Folio (SPEC §12.5). No build reads this file.",
            self.source.replace(['\n', '\r'], " ")
        );
        let _ = writeln!(out, "format = {FORMAT}");
        let _ = writeln!(out, "source = {}", quote(&self.source));
        for comment in &self.comments {
            let _ = writeln!(out, "\n[[comment]]");
            let _ = writeln!(out, "id = {}", quote(&comment.id));
            write_note(&mut out, &comment.note);
            if comment.resolved {
                let _ = writeln!(out, "resolved = true");
            }
            let anchor = &comment.anchor;
            let _ = writeln!(out, "\n[comment.anchor]");
            let _ = writeln!(out, "start = {}", anchor.start);
            let _ = writeln!(out, "end = {}", anchor.end);
            let _ = writeln!(out, "quote = {}", quote(&anchor.quote));
            let _ = writeln!(out, "before = {}", quote(&anchor.before));
            let _ = writeln!(out, "after = {}", quote(&anchor.after));
            for reply in &comment.replies {
                let _ = writeln!(out, "\n[[comment.reply]]");
                let _ = writeln!(out, "id = {}", quote(&reply.id));
                write_note(&mut out, &reply.note);
            }
        }
        out
    }
}

/// The order comments are kept in: by anchor, then by id.
fn order(comment: &Comment) -> (usize, usize, &str) {
    (comment.anchor.start, comment.anchor.end, &comment.id)
}

fn write_note(out: &mut String, note: &Note) {
    use std::fmt::Write;
    let _ = writeln!(out, "author = {}", quote(&note.author));
    if let Some(created) = &note.created {
        let _ = writeln!(out, "created = {}", quote(created));
    }
    let _ = writeln!(out, "text = {}", quote(&note.text));
}

fn note(table: &toml::de::DeTable<'_>) -> Note {
    Note {
        author: string(table, "author").unwrap_or_default(),
        created: string(table, "created"),
        text: string(table, "text").unwrap_or_default(),
    }
}

fn string(table: &toml::de::DeTable<'_>, key: &str) -> Option<String> {
    match table.get(key).map(|v| v.get_ref()) {
        Some(toml::de::DeValue::String(s)) => Some(s.to_string()),
        _ => None,
    }
}

fn integer(table: &toml::de::DeTable<'_>, key: &str) -> Option<usize> {
    match table.get(key).map(|v| v.get_ref()) {
        Some(toml::de::DeValue::Integer(i)) => {
            usize::from_str_radix(&i.as_str().replace('_', ""), i.radix()).ok()
        }
        _ => None,
    }
}

/// A TOML basic string: in quotes, with quotes, backslashes and control
/// characters escaped.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The comments a DOCX build writes as Word comments (D-173-3), for
/// [`World::set_export_comments`]: those of the comment file of each of
/// the world's sources that the store has, but those found nowhere in the
/// world's text. Each build finds them again in the text as it is then
/// (`Anchor::locate`), so edits made afterwards move them. Reports the comment files it
/// cannot read, by path, and goes on.
///
/// It reads each source's comment file by its path, as a store lists no
/// hidden file it need not ([`crate::loader`] does not).
pub fn export(
    store: &mut dyn SourceStore,
    world: &World,
) -> io::Result<(Exported, Vec<(String, CommentsError)>)> {
    let mut exported = Exported::default();
    let mut errors = Vec::new();
    let sources: Vec<ProjectPath> = world.source_paths().cloned().collect();
    for source in sources {
        let Some(file) = world.source(source.as_str()) else {
            continue;
        };
        let comments = match Comments::read(store, source.as_str()) {
            Ok(comments) => comments,
            Err(CommentsError::Io(e)) => return Err(e),
            Err(e) => {
                errors.push((file_path(source.as_str()), e));
                continue;
            }
        };
        let mut out = EcoVec::new();
        for comment in &comments.comments {
            // Detached comments are left out where the build finds them
            // again (`docx::comments`), in the text as it is then.
            if comment.anchor.locate(file.text()) == Located::Detached {
                continue;
            }
            let anchor = &comment.anchor;
            out.push(ExportComment {
                anchor: ExportAnchor {
                    range: anchor.range(),
                    quote: anchor.quote.as_str().into(),
                    before: anchor.before.as_str().into(),
                    after: anchor.after.as_str().into(),
                },
                note: export_note(&comment.note),
                resolved: comment.resolved,
                replies: comment
                    .replies
                    .iter()
                    .map(|r| export_note(&r.note))
                    .collect(),
            });
        }
        if !out.is_empty() {
            exported.files.insert(source, out);
        }
    }
    Ok((exported, errors))
}

fn export_note(note: &Note) -> ExportNote {
    ExportNote {
        author: note.author.as_str().into(),
        created: note.created.as_deref().map(Into::into),
        text: note.text.as_str().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(id: &str, text: &str, range: Range<usize>) -> Comment {
        Comment {
            id: id.into(),
            anchor: Anchor::at(text, range).unwrap(),
            note: Note {
                author: "Adam".into(),
                created: Some("2026-12-19T15:30:00Z".into()),
                text: "Check the units.\nAnd the sign.".into(),
            },
            resolved: false,
            replies: Vec::new(),
        }
    }

    #[test]
    fn paths() {
        assert_eq!(file_path("main.fol"), ".folio/comments/main.fol.toml");
        assert_eq!(source_of(".folio/comments/a/b.fol.toml"), Some("a/b.fol"));
        assert_eq!(source_of(".folio/other/b.fol.toml"), None);
    }

    #[test]
    fn round_trip() {
        let text = "The \"speed\" is 3 m/s.\n";
        let mut comments = Comments::new("main.fol");
        let mut c = comment("c1", text, 4..11);
        c.replies.push(Reply {
            id: "r1".into(),
            note: Note {
                author: "Asia".into(),
                created: None,
                text: "Done \\ fixed".into(),
            },
        });
        c.resolved = true;
        assert!(comments.add(c));
        assert!(comments.add(comment("c0", text, 0..3)));
        assert!(!comments.add(comment("r1", text, 0..3)));
        let toml = comments.to_toml();
        let parsed = Comments::parse(&toml).unwrap();
        assert_eq!(parsed, comments);
        assert_eq!(parsed.comments[0].id, "c0");
        assert_eq!(parsed.comments[1].anchor.quote, "\"speed\"");
    }

    #[test]
    fn parse_errors() {
        assert!(Comments::parse("format = 2\n").is_err());
        assert!(Comments::parse("format = 1\n[[comment]]\nid = \"a\"\n").is_err());
        let twice = "format = 1\n[[comment]]\nid = \"a\"\n[comment.anchor]\nstart = 0\nend = 0\n\
                     [[comment]]\nid = \"a\"\n[comment.anchor]\nstart = 0\nend = 0\n";
        assert!(Comments::parse(twice).is_err());
    }

    #[test]
    fn follows_edits() {
        let text = "one two three";
        let mut comments = Comments::new("main.fol");
        comments.add(comment("c", text, 4..7));
        // Typing before it moves it; typing at its ends stays outside.
        let mut edits = Edits::new();
        edits.insert(0, "zero ");
        edits.insert(4, "x");
        edits.insert(7, "y");
        let after = edits.apply(text);
        comments.follow(&[edits]);
        let anchor = &comments.comments[0].anchor;
        assert_eq!(&after[anchor.range()], "two");
        // Replacing part of it is inside.
        let mut edits = Edits::new();
        edits.replace(anchor.start + 1..anchor.start + 2, "OO");
        let next = edits.apply(&after);
        comments.follow(&[edits]);
        assert_eq!(comments.comments[0].anchor.quote, "tOOo");
        // Deleting all of it keeps the quote, and it is then detached.
        let anchor = comments.comments[0].anchor.clone();
        let mut edits = Edits::new();
        edits.delete(anchor.range());
        let gone = edits.apply(&next);
        comments.follow(&[edits]);
        assert_eq!(comments.comments[0].anchor.quote, "tOOo");
        assert_eq!(comments.comments[0].anchor.locate(&gone), Located::Detached);
    }

    #[test]
    fn reanchors() {
        let text = "Energy is conserved. Energy is a scalar.";
        let mut comments = Comments::new("main.fol");
        comments.add(comment("c", text, 21..27));
        // Unchanged.
        assert_eq!(comments.reanchor(text)[0].1, Placement::Exact);
        // Text inserted before it elsewhere: the occurrence with its
        // surroundings, not the first.
        let edited = format!("Intro. {text}");
        assert_eq!(comments.reanchor(&edited)[0].1, Placement::Moved);
        assert_eq!(comments.comments[0].anchor.start, 28);
        // The quote changed in place: found between its surroundings.
        let changed = edited.replace("Energy is a", "Work is a");
        assert_eq!(comments.reanchor(&changed)[0].1, Placement::Moved);
        assert_eq!(comments.comments[0].anchor.quote, "Work");
        // Gone.
        assert_eq!(comments.reanchor("Nothing here.")[0].1, Placement::Detached);
    }

    #[test]
    fn reanchors_in_text_of_many_bytes_a_character() {
        // The window after the surroundings ends inside a character.
        let text = format!("Zadanie {}", "ą".repeat(400));
        let mut comments = Comments::new("main.fol");
        comments.add(comment("c", &text, 0..7));
        let changed = format!("Pytanie {}", "ą".repeat(400));
        let placed = comments.reanchor(&changed);
        assert_eq!(placed[0].1, Placement::Detached);
        let edited = text.replace("Zadanie ", "Zadanie nowe ");
        assert_ne!(comments.reanchor(&edited)[0].1, Placement::Detached);
    }

    #[test]
    fn follows_edits_in_order_without_the_text() {
        // Two edits passed together, the second made after the first:
        // the quote is the edits made on the text the anchor keeps.
        let text = "alpha beta gamma";
        let mut comments = Comments::new("main.fol");
        comments.add(comment("c", text, 6..10));
        let mut one = Edits::new();
        one.insert(0, "x ");
        let mut two = Edits::new();
        two.replace(9..10, "E");
        comments.follow(&[one, two]);
        let anchor = &comments.comments[0].anchor;
        assert_eq!(anchor.quote, "bEta");
        assert_eq!(anchor.before, "alpha ");
        assert_eq!(anchor.after, " gamma");
        assert_eq!(anchor.range(), 8..12);
    }

    #[test]
    fn anchors_keep_context_by_characters() {
        let text = "ąęółżźćńśąęółżźćńśąęółżźćńśąęółżźćńś word ąęó";
        let at = text.find("word").unwrap();
        let anchor = Anchor::at(text, at..at + 4).unwrap();
        assert_eq!(anchor.before.chars().count(), CONTEXT);
        assert_eq!(anchor.after, " ąęó");
        assert!(Anchor::at(text, 1..2).is_none());
    }
}
