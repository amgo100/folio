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

use folio_syntax::remark::{self, Remark};
use folio_syntax::{Source, SyntaxKind, SyntaxNode};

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
    /// The text it is on, without the comments in it.
    pub quote: String,
    /// Whether it is resolved.
    pub resolved: bool,
    /// For a thread, the name of the passage it is on (`}<name>*/`).
    pub name: Option<String>,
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
    /// A remark there would change what the source says, as inside a
    /// string or raw text.
    Place(Range<usize>),
    /// The note would not read back as written.
    Note(&'static str),
}

impl std::fmt::Display for CommentsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown(id) => write!(f, "no comment has the id `{id}`"),
            Self::Range(r) => write!(f, "bytes {}..{} are not text of the source", r.start, r.end),
            Self::Place(r) => write!(
                f,
                "a comment on bytes {}..{} would change what the source says",
                r.start, r.end
            ),
            Self::Note(why) => f.write_str(why),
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
    let blocks = remark::block_comments(source.root());
    let quote = |range: &Range<usize>| {
        let mut quote = String::new();
        let mut at = range.start;
        for block in blocks
            .iter()
            .filter(|b| b.start >= range.start && b.end <= range.end)
        {
            quote.push_str(&text[at..block.start]);
            at = block.end;
        }
        quote.push_str(&text[at..range.end]);
        quote
    };
    remark::remarks(source.root(), text)
        .remarks
        .into_iter()
        .map(|r| Comment {
            id: id_of(&r),
            quote: quote(&r.range),
            range: r.range,
            resolved: r.resolved,
            name: r.name,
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
        text: remark::rewrite(remark, resolved, note, replies),
    }
}

/// The edits that make a change, latest bytes first, so that applying them
/// one after another leaves each one's bytes where it says.
pub fn edits(source: &Source, change: Change) -> Result<Vec<TextEdit>, CommentsError> {
    let text = source.text();
    let found = remark::remarks(source.root(), text);
    let remarks = found.remarks;
    let edits = match change {
        Change::Add { range, note } => {
            check_note(&note)?;
            if range.start > range.end
                || range.end > text.len()
                || !text.is_char_boundary(range.start)
                || !text.is_char_boundary(range.end)
            {
                return Err(CommentsError::Range(range));
            }
            let blocks = remark::block_comments(source.root());
            let range =
                place(text, &blocks, range.start, true)..place(text, &blocks, range.end, false);
            let range = range.start..range.end.max(range.start);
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
                // A stretch holds other stretches whole or not at all, so
                // that openers and closers still pair as they did.
                let passages =
                    remarks
                        .iter()
                        .filter_map(|r| {
                            let opener = r.opener.as_ref()?;
                            Some((opener.start..r.comment.end, opener.end..r.comment.start))
                        })
                        .chain(found.passages.iter().map(|(_, opener, end)| {
                            (opener.start..end.end, opener.end..end.start)
                        }));
                let crosses = passages.into_iter().any(|(outer, inner)| {
                    let apart = range.end <= outer.start || range.start >= outer.end;
                    let around = range.start <= outer.start && range.end >= outer.end;
                    let within = range.start >= inner.start && range.end <= inner.end;
                    !(apart || around || within)
                });
                // Nor may it hold an opener without a closer, which its
                // closer would pair with.
                let stray = found.stray.iter().any(|s| {
                    &text[s.clone()] == remark::OPENER && range.start < s.end && s.start < range.end
                });
                if crosses || stray {
                    return Err(CommentsError::Place(range));
                }
                let passage = vec![
                    TextEdit {
                        range: range.end..range.end,
                        text: remark::write(true, false, &note, &[]),
                    },
                    TextEdit {
                        range: range.start..range.start,
                        text: remark::OPENER.into(),
                    },
                ];
                // Passages are markup's and formulas': in a script or a
                // stylesheet the remark stands after the selection.
                if in_code(source.root(), 0, range.end, false) {
                    vec![TextEdit {
                        range: range.end..range.end,
                        text: remark::write(false, false, &note, &[]),
                    }]
                } else {
                    passage
                }
            }
        }
        Change::Reply { to, note } => {
            check_note(&note)?;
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
                    range: alone(text, &remark.comment),
                    text: String::new(),
                }];
                // A thread's passage goes with its last thread.
                if let Some((opener, end)) = &remark.passage
                    && !remarks
                        .iter()
                        .any(|r| r.comment != remark.comment && r.name == remark.name)
                {
                    edits.push(TextEdit {
                        range: alone(text, end),
                        text: String::new(),
                    });
                    edits.push(TextEdit {
                        range: alone(text, opener),
                        text: String::new(),
                    });
                    // Latest bytes first, and none overlapping.
                    edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
                    let mut merged: Vec<TextEdit> = Vec::new();
                    for edit in edits {
                        match merged.last_mut() {
                            Some(last) if edit.range.end >= last.range.start => {
                                last.range.start = last.range.start.min(edit.range.start);
                                last.range.end = last.range.end.max(edit.range.end);
                            }
                            _ => merged.push(edit),
                        }
                    }
                    edits = merged;
                }
                if let Some(opener) = &remark.opener {
                    let opener = alone(text, opener);
                    // An opener and closer whose lines meet go as one.
                    if opener.end >= edits[0].range.start {
                        edits[0].range.start = opener.start.min(edits[0].range.start);
                    } else {
                        edits.push(TextEdit {
                            range: opener,
                            text: String::new(),
                        });
                    }
                }
                edits
            }
        },
    };
    // Only comments change: what the source says stays as it was.
    if !keeps_meaning(source, &edits) {
        let start = edits.iter().map(|e| e.range.start).min().unwrap_or(0);
        let end = edits.iter().map(|e| e.range.end).max().unwrap_or(0);
        return Err(CommentsError::Place(start..end));
    }
    Ok(edits)
}

/// Whether the place `at` of a source, under `node` starting at byte
/// `offset`, is in code rather than markup or a formula; `code` is what
/// the nodes around `node` make it.
fn in_code(node: &SyntaxNode, offset: usize, at: usize, code: bool) -> bool {
    let code = match node.kind() {
        SyntaxKind::Stylesheet | SyntaxKind::Code | SyntaxKind::CodeBlock => true,
        SyntaxKind::Markup | SyntaxKind::Math => false,
        _ => code,
    };
    let mut start = offset;
    let mut after_hash = false;
    for child in node.children() {
        let end = start + child.len();
        // A place at a node's end is in what holds the node, unless the
        // node is the markup or formula inside brackets or dollars.
        let inside = start < at
            && (at < end || matches!(child.kind(), SyntaxKind::Markup | SyntaxKind::Math));
        if inside && at <= end && child.children().len() > 0 {
            // In markup, what is not markup is an embedded expression; in
            // a formula, what follows a `#` is.
            let embedded = match node.kind() {
                SyntaxKind::Markup => !matches!(
                    child.kind(),
                    SyntaxKind::Strong
                        | SyntaxKind::Emph
                        | SyntaxKind::Heading
                        | SyntaxKind::ListItem
                        | SyntaxKind::EnumItem
                        | SyntaxKind::TermItem
                        | SyntaxKind::TableRow
                        | SyntaxKind::Equation
                        | SyntaxKind::Link
                        | SyntaxKind::Ref
                ),
                SyntaxKind::Math => after_hash,
                _ => false,
            };
            return in_code(child, start, at, code || embedded);
        }
        if !child.kind().is_trivia() {
            after_hash = child.kind() == SyntaxKind::Hash;
        }
        start = end;
    }
    code
}

/// Whether edits change only the comments of a source.
fn keeps_meaning(source: &Source, edits: &[TextEdit]) -> bool {
    let after = apply(source.text(), edits);
    let parsed = match source.root().kind() {
        SyntaxKind::Stylesheet => folio_syntax::parse_stylesheet(&after),
        _ => folio_syntax::parse(&after),
    };
    significant(source.root()) == significant(&parsed)
}

/// Where a remark goes for a place: out of any comment it is in (to its
/// start for the start of a stretch, else its end), then back before the
/// `/`, `\\` and `*` written directly before it, after which a comment
/// would start a line comment, be escaped or end a comment, though not
/// back into a comment.
fn place(text: &str, blocks: &[Range<usize>], at: usize, start: bool) -> usize {
    if at > text.len() {
        return at;
    }
    let mut at = at;
    if let Some(block) = blocks.iter().find(|b| b.start < at && at < b.end) {
        at = if start { block.start } else { block.end };
    }
    while at > 0
        && matches!(text.as_bytes()[at - 1], b'/' | b'\\' | b'*')
        && !blocks.iter().any(|b| b.end == at)
    {
        at -= 1;
    }
    at
}

/// A comment's bytes, with the line it stands alone on, if it does: its
/// line break goes with it, so that the lines around it do not become a
/// paragraph break.
fn alone(text: &str, comment: &Range<usize>) -> Range<usize> {
    let line_start = text[..comment.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[comment.end..]
        .find('\n')
        .map_or(text.len(), |i| comment.end + i);
    let blank = |s: &str| s.chars().all(|c| c == ' ' || c == '\t' || c == '\r');
    if !blank(&text[line_start..comment.start]) || !blank(&text[comment.end..line_end]) {
        return comment.clone();
    }
    if line_end < text.len() {
        line_start..line_end + 1
    } else if line_start > 0 {
        line_start - 1..line_end
    } else {
        line_start..line_end
    }
}

fn check_note(note: &Note) -> Result<(), CommentsError> {
    match remark::note_problem(note) {
        Some(why) => Err(CommentsError::Note(why)),
        None => Ok(()),
    }
}

/// The text of a syntax tree's leaves other than comments, with their
/// kinds: what a build reads of it.
fn significant(node: &SyntaxNode) -> Vec<(SyntaxKind, String)> {
    fn walk(node: &SyntaxNode, out: &mut Vec<(SyntaxKind, String)>) {
        match node.kind() {
            SyntaxKind::BlockComment | SyntaxKind::LineComment => {}
            _ if node.children().len() == 0 && node.leaf_text().is_empty() => {}
            _ if node.children().len() == 0 => {
                // Markup's spaces and text read alike: a comment after a
                // word makes the space after it a leaf of its own.
                let kind = match node.kind() {
                    SyntaxKind::Space => SyntaxKind::Text,
                    kind => kind,
                };
                out.push((kind, node.leaf_text().to_string()));
            }
            _ => node.children().for_each(|child| walk(child, out)),
        }
    }
    let mut out = Vec::new();
    walk(node, &mut out);
    // Text next to text, which a comment between them splits or a removed
    // one joins, reads as one.
    out.dedup_by(|b, a| {
        if a.0 == SyntaxKind::Text && b.0 == SyntaxKind::Text {
            a.1.push_str(&b.1);
            true
        } else {
            false
        }
    });
    // Within markup text, a run of spaces and line breaks reads as one
    // space (a paragraph break is a leaf of its own).
    for (kind, text) in &mut out {
        if *kind == SyntaxKind::Text {
            *text = text
                .split(|c: char| c.is_whitespace())
                .collect::<Vec<_>>()
                .join(" ");
            // Empty pieces of a run of whitespace collapse.
            while text.contains("  ") {
                *text = text.replace("  ", " ");
            }
        }
    }
    // Spaces at the ends of the file and beside a paragraph break, which
    // a line removed with its remark takes, read as none.
    let n = out.len();
    let breaks: Vec<bool> = out
        .iter()
        .map(|(k, _)| *k == SyntaxKind::Parbreak)
        .collect();
    for (i, (kind, text)) in out.iter_mut().enumerate() {
        if *kind != SyntaxKind::Text {
            continue;
        }
        if i == 0 || breaks[i - 1] {
            *text = text.trim_start().to_string();
        }
        if i + 1 == n || breaks[i + 1] {
            *text = text.trim_end().to_string();
        }
    }
    out.retain(|(kind, text)| *kind != SyntaxKind::Text || !text.is_empty());
    // Nor does a paragraph break at either end of the file.
    while out
        .first()
        .is_some_and(|(kind, _)| *kind == SyntaxKind::Parbreak)
    {
        out.remove(0);
    }
    while out
        .last()
        .is_some_and(|(kind, _)| *kind == SyntaxKind::Parbreak)
    {
        out.pop();
    }
    out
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
            "A ball is /*{dropped from rest}? Adam 2026-12-19: Why? */."
        );
        let listed = comments(&Source::detached(&two));
        assert_eq!(listed[0].quote, "dropped from rest");
        assert_eq!(listed[0].note.text, "Why?");
    }

    #[test]
    fn comments_are_answered_resolved_changed_and_removed() {
        let text = "A ball is /*{dropped from rest}? Adam: Why? */.";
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
            "A ball is /*{dropped from rest}? Adam: Why?\n> Asia 2026-12-19: It is. */."
        );
        let resolved = change(
            &replied,
            Change::Resolve {
                id: id.clone(),
                resolved: true,
            },
        );
        assert!(resolved.contains("}! Adam: Why?"));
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
        assert_eq!(fewer, "A ball is /*{dropped from rest}! Adam: Why? */.");
        assert_eq!(
            change(&fewer, Change::Remove { id }),
            "A ball is dropped from rest."
        );
    }

    #[test]
    fn remarks_go_where_they_change_nothing() {
        let text = "Use and/or here.";
        let at = text.find("or").unwrap();
        let made = change(
            text,
            Change::Add {
                range: at..at + 2,
                note: note("Adam", "Which?"),
            },
        );
        let listed = comments(&Source::detached(&made));
        assert_eq!(listed.len(), 1, "{made}");
        assert!(!made.contains("//*"), "{made}");
        let text = "#let title = \"Forces\"\n= #title\n";
        let at = text.find("Forces").unwrap();
        let source = Source::detached(text);
        assert!(matches!(
            edits(
                &source,
                Change::Add {
                    range: at..at + 6,
                    note: note("Adam", "Why?")
                }
            ),
            Err(CommentsError::Place(_))
        ));
        assert!(matches!(
            edits(
                &source,
                Change::Add {
                    range: 0..0,
                    note: Note {
                        author: "Lab 2026-01-01".into(),
                        date: None,
                        text: "x".into()
                    }
                }
            ),
            Err(CommentsError::Note(_))
        ));
    }

    #[test]
    fn remarks_go_around_bold_text_and_other_remarks() {
        let text = "a *bold* b";
        let at = text.find("bold").unwrap();
        let made = change(
            text,
            Change::Add {
                range: at..at + 4,
                note: note("Adam", "Why?"),
            },
        );
        assert_eq!(
            comments(&Source::detached(&made))[0].note.text,
            "Why?",
            "{made}"
        );
        let text = "/*{from rest}? x */ and on";
        let at = text.find("from").unwrap();
        let made = change(
            text,
            Change::Add {
                range: at..at + 4,
                note: note("Adam", "Where?"),
            },
        );
        let listed = comments(&Source::detached(&made));
        assert_eq!(listed.len(), 2, "{made}");
        assert!(listed.iter().any(|c| c.quote == "from"), "{made}");
        // A stretch's quote leaves out the remarks inside it.
        assert!(listed.iter().any(|c| c.quote == "from rest"), "{made}");
    }

    #[test]
    fn passages_do_not_cross_named_ones_without_threads() {
        let text = "/*{one two}<x>*/ three";
        let at = text.find("two").unwrap();
        let made = edits(
            &Source::detached(text),
            Change::Add {
                range: at..text.len(),
                note: note("Adam", "x"),
            },
        );
        assert!(matches!(made, Err(CommentsError::Place(_))), "{made:?}");
    }

    #[test]
    fn in_code_a_comment_stands_after_the_selection() {
        let text = "#let x = (1, 2)\n";
        let at = text.find("1, 2").unwrap();
        let made = change(
            text,
            Change::Add {
                range: at..at + 4,
                note: note("Adam", "Why?"),
            },
        );
        assert_eq!(made, "#let x = (1, 2/*? Adam 2026-12-19: Why? */)\n");
        // A selection that ends with an embedded call is markup's.
        let text = "Some text #emph[important] here.";
        let end = text.find(" here").unwrap();
        let made = change(
            text,
            Change::Add {
                range: 0..end,
                note: note("Adam", "Why?"),
            },
        );
        assert_eq!(
            made,
            "/*{Some text #emph[important]}? Adam 2026-12-19: Why? */ here."
        );
    }

    #[test]
    fn stretches_do_not_cross() {
        let text = "/*{one two}? old */ three";
        let source = Source::detached(text);
        let at = text.find("two").unwrap();
        assert!(matches!(
            edits(
                &source,
                Change::Add {
                    range: at..text.len(),
                    note: note("Adam", "x")
                }
            ),
            Err(CommentsError::Place(_))
        ));
        let made = change(
            text,
            Change::Add {
                range: 0..text.len(),
                note: note("Adam", "All."),
            },
        );
        let listed = comments(&Source::detached(&made));
        assert_eq!(listed[0].quote, "one two");
        assert_eq!(listed[1].note.text, "All.");
    }

    #[test]
    fn a_remark_alone_on_its_line_goes_with_its_line() {
        let text = "x\n/*? Adam: Check. */\nz";
        let id = comments(&Source::detached(text))[0].id.clone();
        assert_eq!(change(text, Change::Remove { id }), "x\nz");
    }

    #[test]
    fn remarks_at_the_edges_of_a_file_are_removed() {
        for (text, left) in [
            ("/*? Adam: Note. */\nText", "Text"),
            ("x\n/*? Adam: Note. */", "x"),
            ("x\n/*? Adam: Check. */\n\nz", "x\n\nz"),
            ("/*{\n}? Adam: x */", ""),
            ("/*? Adam: Note. */\n\n= Heading", "\n= Heading"),
            ("x\n\n/*? Adam: n */", "x\n"),
        ] {
            let id = comments(&Source::detached(text))[0].id.clone();
            assert_eq!(change(text, Change::Remove { id }), left, "{text:?}");
        }
    }

    #[test]
    fn threads_are_answered_and_removed_with_their_passage() {
        let text = "/*{The ball moves.}<split>*/ Then.\n\n/*? @split Adam: Two questions? */\n";
        let listed = comments(&Source::detached(text));
        assert_eq!(listed[0].quote, "The ball moves.");
        assert_eq!(listed[0].name.as_deref(), Some("split"));
        let id = listed[0].id.clone();
        let replied = change(
            text,
            Change::Reply {
                to: id.clone(),
                note: note("Asia", "Yes."),
            },
        );
        assert!(
            replied.contains("/*? @split Adam: Two questions?\n> Asia 2026-12-19: Yes. */"),
            "{replied}"
        );
        let id = comments(&Source::detached(&replied))[0].id.clone();
        assert_eq!(
            change(&replied, Change::Remove { id }),
            "The ball moves. Then.\n\n"
        );
    }

    #[test]
    fn a_stretch_does_not_hold_a_stray_opener() {
        let text = "one /*{ two three";
        let source = Source::detached(text);
        let end = text.find(" three").unwrap();
        assert!(matches!(
            edits(
                &source,
                Change::Add {
                    range: 0..end,
                    note: note("Adam", "x")
                }
            ),
            Err(CommentsError::Place(_))
        ));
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
