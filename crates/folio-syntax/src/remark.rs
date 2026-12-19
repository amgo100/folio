//! Remarks: comments for people, written in the source as block comments
//! that a build never reads (SPEC §12.5, D-173-1).
//!
//! A remark is a block comment whose text starts with `?`, or with `✓`
//! once it is resolved. Standing alone it is on the word written directly
//! before it, or, with a space before it, the word after it:
//!
//! ```text
//! A ball is dropped/*? Adam 2026-12-19: From what height?
//! > Asia 2026-12-19: Twenty metres. */ from rest.
//! ```
//!
//! A longer stretch is marked by `/*{*/` before it and a remark starting
//! `}?` (or `}✓`) after it: `/*{*/from rest/*}? Adam: Say why. */`. Openers
//! and closers pair like brackets.
//!
//! The first line of a remark is its note, `author date: text`, where the
//! date (`2026-12-19` or an RFC 3339 time) and the author can be left out;
//! the note goes on over the lines that follow. A line starting with `>`
//! starts a reply in the same form. In the text, `*\/` stands for `*/`,
//! `/\*` for `/*` and `\>` at the start of a line for `>`, so that a note
//! can say anything without ending the comment or starting a reply.
//!
//! Since remarks are comments, no build evaluates, lays out or prints
//! them; only a Word build that asks writes them, as Word comments.

use std::ops::Range;

use crate::{SyntaxKind, SyntaxNode};

/// A note of a remark: the remark itself or a reply.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Note {
    /// Who wrote it; empty if the note does not say.
    pub author: String,
    /// When, as written (`2026-12-19` or an RFC 3339 time).
    pub date: Option<String>,
    /// What it says, lines joined by `\n`.
    pub text: String,
}

/// A remark found in a source.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Remark {
    /// The bytes of the text it is on (empty where there is none).
    pub range: Range<usize>,
    /// The bytes of its comment, `/*? … */` or `/*}? … */`.
    pub comment: Range<usize>,
    /// The bytes of the `/*{*/` that opens its stretch, if it marks one.
    pub opener: Option<Range<usize>>,
    /// Whether it is resolved (`✓`).
    pub resolved: bool,
    /// Its note.
    pub note: Note,
    /// The replies to it, in order.
    pub replies: Vec<Note>,
}

/// The remarks of a source, in the order of their comments.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Remarks {
    /// The remarks.
    pub remarks: Vec<Remark>,
    /// Openers without a closer and closers without an opener, by bytes:
    /// a closer is still a remark, on nothing.
    pub stray: Vec<Range<usize>>,
}

/// What a block comment's text makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// `/*{*/`.
    Opener,
    /// A remark; `closes` where it starts with `}`.
    Remark { closes: bool, resolved: bool },
}

fn kind(text: &str) -> Option<(Kind, &str)> {
    if text.trim() == "{" {
        return Some((Kind::Opener, ""));
    }
    let (closes, rest) = match text.strip_prefix('}') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    if let Some(rest) = rest.strip_prefix('?') {
        Some((
            Kind::Remark {
                closes,
                resolved: false,
            },
            rest,
        ))
    } else {
        rest.strip_prefix('✓').map(|rest| {
            (
                Kind::Remark {
                    closes,
                    resolved: true,
                },
                rest,
            )
        })
    }
}

/// Finds the remarks in a parsed source; `text` is its text.
pub fn remarks(root: &SyntaxNode, text: &str) -> Remarks {
    let mut comments = Vec::new();
    collect(root, 0, &mut comments);
    let mut found = Remarks::default();
    let mut open: Vec<Range<usize>> = Vec::new();
    for (i, (range, body)) in comments.iter().enumerate() {
        let range = range.clone();
        let Some((kind, rest)) = kind(body) else {
            continue;
        };
        match kind {
            Kind::Opener => open.push(range),
            Kind::Remark { closes, resolved } => {
                let (opener, on) = if closes {
                    match open.pop() {
                        Some(opener) => (Some(opener.clone()), opener.end..range.start),
                        None => {
                            found.stray.push(range.clone());
                            (None, range.start..range.start)
                        }
                    }
                } else {
                    (None, word_at(text, &comments[..i], &range))
                };
                let (note, replies) = notes(rest);
                found.remarks.push(Remark {
                    range: on,
                    comment: range,
                    opener,
                    resolved,
                    note,
                    replies,
                });
            }
        }
    }
    found.stray.extend(open);
    found.stray.sort_by_key(|r| r.start);
    found
}

/// The bytes of the block comments in a parsed source, in order.
pub fn block_comments(root: &SyntaxNode) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    collect(root, 0, &mut out);
    out.into_iter().map(|(range, _)| range).collect()
}

/// Collects the block comments under `node`, which starts at byte `at`.
fn collect(node: &SyntaxNode, at: usize, out: &mut Vec<(Range<usize>, String)>) {
    if node.kind() == SyntaxKind::BlockComment {
        let text = node.leaf_text();
        if let Some(body) = text.strip_prefix("/*").and_then(|t| t.strip_suffix("*/")) {
            out.push((at..at + text.len(), body.to_string()));
        }
        return;
    }
    let mut at = at;
    for child in node.children() {
        collect(child, at, out);
        at += child.len();
    }
}

/// The word a remark standing alone is on: the one directly before it
/// (past the comments written directly before it), or with a space
/// before it, the one after it. `earlier` are the block comments before
/// it, in order.
fn word_at(text: &str, earlier: &[(Range<usize>, String)], comment: &Range<usize>) -> Range<usize> {
    let mut end = comment.start;
    for (other, _) in earlier.iter().rev() {
        if other.end == end {
            end = other.start;
        } else {
            break;
        }
    }
    let start = text[..end]
        .char_indices()
        .rev()
        .take_while(|(_, c)| !c.is_whitespace())
        .last()
        .map_or(end, |(i, _)| i);
    // Not back into another comment.
    let start = earlier
        .iter()
        .rev()
        .find(|(other, _)| other.end > start && other.end <= end)
        .map_or(start, |(other, _)| other.end);
    if start < end {
        return start..end;
    }
    let after = &text[comment.end..];
    let skipped = after.len() - after.trim_start_matches([' ', '\t']).len();
    let from = comment.end + skipped;
    let len = text[from..]
        .char_indices()
        .find(|(_, c)| c.is_whitespace())
        .map_or(text.len() - from, |(i, _)| i);
    // Not into another comment.
    let len = text[from..from + len].find("/*").unwrap_or(len);
    from..from + len
}

/// Reads a remark's text after its `?` into its note and replies.
fn notes(text: &str) -> (Note, Vec<Note>) {
    let mut notes: Vec<Vec<&str>> = vec![Vec::new()];
    for (i, line) in text.split('\n').enumerate() {
        let trimmed = line.trim_start();
        match trimmed.strip_prefix('>') {
            Some(rest) if i > 0 => notes.push(vec![rest]),
            _ => notes.last_mut().expect("one note").push(line),
        }
    }
    let mut notes = notes.into_iter().map(|lines| note(&lines));
    let first = notes.next().unwrap_or_default();
    (first, notes.collect())
}

fn note(lines: &[&str]) -> Note {
    let first = lines.first().copied().unwrap_or("").trim();
    let (author, date, head) = header(first);
    let mut text = vec![unescape(head)];
    text.extend(
        lines[1.min(lines.len())..]
            .iter()
            .map(|line| unescape(line.trim())),
    );
    while text.last().is_some_and(String::is_empty) {
        text.pop();
    }
    Note {
        author,
        date,
        text: text.join("\n").trim().to_string(),
    }
}

/// The longest header, `author date`, read as one.
pub const MAX_HEADER: usize = 100;

/// Splits `author date: text`.
fn header(line: &str) -> (String, Option<String>, &str) {
    let colon = line
        .char_indices()
        .find(|&(i, c)| c == ':' && line[i + 1..].chars().next().is_none_or(char::is_whitespace));
    let Some((at, _)) = colon else {
        return (String::new(), None, line);
    };
    let head = line[..at].trim();
    let rest = line[at + 1..].trim_start();
    if head.is_empty() {
        return (String::new(), None, rest);
    }
    if head.len() > MAX_HEADER {
        return (String::new(), None, line);
    }
    match head.rsplit_once(char::is_whitespace) {
        Some((author, date)) if is_date(date) => (unescape(author.trim()), Some(date.into()), rest),
        _ if is_date(head) => (String::new(), Some(head.into()), rest),
        // Without a date, only a name is an author, so that a note whose
        // first words end in a colon reads as text.
        _ if is_name(head) => (unescape(head), None, rest),
        _ => (String::new(), None, line),
    }
}

/// Whether an author without a date reads as one: one to three words,
/// each starting with a capital letter, with no sentence punctuation.
pub fn is_name(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    (1..=3).contains(&words.len())
        && words
            .iter()
            .all(|w| w.chars().next().is_some_and(char::is_uppercase))
        && !text.contains(['.', ',', ';', '?', '!', '(', ')', '"'])
}

/// Whether a word is a date, `2026-12-19`, or starts as an RFC 3339 time.
pub fn is_date(word: &str) -> bool {
    let b = word.as_bytes();
    b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
        && (b.len() == 10 || matches!(b[10], b'T' | b't'))
}

fn unescape(text: &str) -> String {
    let text = text
        .strip_prefix("\\>")
        .map_or_else(|| text.to_string(), |rest| format!(">{rest}"));
    text.replace("*\\/", "*/").replace("/\\*", "/*")
}

fn escape(line: &str, first: bool) -> String {
    let line = line.replace("*/", "*\\/").replace("/*", "/\\*");
    match line.trim_start().starts_with('>') && !first {
        true => format!("\\{}", line.trim_start()),
        false => line,
    }
}

/// Writes a note, as the start of a remark or a reply.
fn write_note(note: &Note, out: &mut String) {
    // An author never holds a colon or a line break, and a date that is
    // none is left out: see [`note_problem`].
    let author = escape(note.author.replace([':', '\n', '\r'], " ").trim(), true);
    let author = author.as_str();
    let date = note
        .date
        .as_ref()
        .filter(|d| is_date(d) && !d.contains(char::is_whitespace));
    match (author.is_empty(), date) {
        (false, Some(date)) => out.push_str(&format!("{author} {date}: ")),
        (false, None) => out.push_str(&format!("{author}: ")),
        (true, Some(date)) => out.push_str(&format!("{date}: ")),
        (true, None) => {
            // A first line that would read as a header is kept as text
            // behind an empty one.
            let first = note.text.trim().lines().next().unwrap_or("");
            let (author, date, rest) = header(first);
            if !author.is_empty() || date.is_some() || rest.len() != first.len() {
                out.push_str(": ");
            }
        }
    }
    for (i, line) in note.text.trim().split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&escape(line.trim_end(), i == 0));
    }
}

/// Why a note would not read back as written, if it would not: an author
/// with a colon or a line break, one whose last word is a date, a header
/// longer than [`MAX_HEADER`], or a date that is none.
pub fn note_problem(note: &Note) -> Option<&'static str> {
    if note.author.contains([':', '\n', '\r']) {
        return Some("an author cannot hold a colon or a line break");
    }
    if note.author.split_whitespace().last().is_some_and(is_date) {
        return Some("an author cannot end in a date");
    }
    if note.date.is_none() && !note.author.trim().is_empty() && !is_name(note.author.trim()) {
        return Some("an author without a date is one to three capitalised words");
    }
    if let Some(date) = &note.date
        && (!is_date(date) || date.contains(char::is_whitespace))
    {
        return Some("a date is `2026-12-19` or an RFC 3339 time");
    }
    let header = note.author.trim().len() + note.date.as_ref().map_or(0, |d| d.len() + 1);
    if header > MAX_HEADER {
        return Some("the author and date are too long");
    }
    None
}

/// Writes the comment of a remark: `/*? … */`, `/*✓ … */`, or with
/// `closes`, `/*}? … */`.
pub fn write(closes: bool, resolved: bool, note: &Note, replies: &[Note]) -> String {
    let mut out = String::from("/*");
    if closes {
        out.push('}');
    }
    out.push(if resolved { '✓' } else { '?' });
    out.push(' ');
    write_note(note, &mut out);
    for reply in replies {
        out.push_str("\n> ");
        write_note(reply, &mut out);
    }
    out.push_str(" */");
    out
}

/// The opener of a remark's stretch.
pub const OPENER: &str = "/*{*/";

#[cfg(test)]
mod tests {
    use super::*;

    fn find(text: &str) -> Remarks {
        remarks(&crate::parse(text), text)
    }

    #[test]
    fn remarks_are_on_words_and_stretches() {
        let text = "A ball is dropped/*? Adam 2026-12-19: From what height?\n> Asia: Twenty metres. */ from rest.\n\n/*{*/Air is still./*}✓ Adam: Say why. */ /* plain */\n";
        let found = find(text);
        assert_eq!(found.remarks.len(), 2);
        let first = &found.remarks[0];
        assert_eq!(&text[first.range.clone()], "dropped");
        assert_eq!(first.note.author, "Adam");
        assert_eq!(first.note.date.as_deref(), Some("2026-12-19"));
        assert_eq!(first.note.text, "From what height?");
        assert_eq!(first.replies[0].author, "Asia");
        assert_eq!(first.replies[0].text, "Twenty metres.");
        assert!(!first.resolved);
        let second = &found.remarks[1];
        assert_eq!(&text[second.range.clone()], "Air is still.");
        assert!(second.resolved);
        assert_eq!(&text[second.opener.clone().unwrap()], OPENER);
        assert!(found.stray.is_empty());
    }

    #[test]
    fn a_remark_alone_is_on_the_next_word() {
        let text = "/*? Look. */ Energy is kept.";
        assert_eq!(&text[find(text).remarks[0].range.clone()], "Energy");
        let text = "Text /*? end */";
        assert!(find(text).remarks[0].range.is_empty());
    }

    #[test]
    fn stray_markers_are_found() {
        let text = "/*{*/ one /*}? a */ /*}? b */ /*{*/";
        let found = find(text);
        assert_eq!(found.remarks.len(), 2);
        assert_eq!(found.stray.len(), 2);
    }

    #[test]
    fn remarks_inside_strings_and_raw_are_not_remarks() {
        assert!(find("`/*? no */` #\"/*? no */\"").remarks.is_empty());
    }

    #[test]
    fn a_second_remark_on_a_word_keeps_the_first_on_it() {
        let text = "dropped/*? new *//*? old */ from";
        let found = find(text);
        assert_eq!(&text[found.remarks[0].range.clone()], "dropped");
        assert_eq!(&text[found.remarks[1].range.clone()], "dropped");
    }

    #[test]
    fn authors_cannot_end_a_remark() {
        let note = Note {
            author: "Ann*/B Cy/*D".into(),
            date: Some("x */ y".into()),
            text: "t".into(),
        };
        assert!(note_problem(&note).is_some());
        let text = format!("w{} after", write(false, false, &note, &[]));
        let found = find(&text);
        assert_eq!(found.remarks.len(), 1, "{text}");
        assert_eq!(found.remarks[0].note.author, "Ann*/B Cy/*D");
        assert_eq!(found.remarks[0].note.date, None);
        assert!(text.ends_with(" */ after"), "{text}");
    }

    #[test]
    fn a_first_line_with_a_colon_is_text_unless_it_names_someone() {
        let found = find("speed/*? Check the units: m/s or km/h? */");
        assert_eq!(found.remarks[0].note.author, "");
        assert_eq!(found.remarks[0].note.text, "Check the units: m/s or km/h?");
        let found = find("speed/*? Asia Nowak: units? */");
        assert_eq!(found.remarks[0].note.author, "Asia Nowak");
        let found = find("speed/*? the lab 2026-12-19: units? */");
        assert_eq!(found.remarks[0].note.author, "the lab");
    }

    #[test]
    fn notes_that_would_not_read_back_are_named() {
        let note = |author: &str, date: Option<&str>| Note {
            author: author.into(),
            date: date.map(Into::into),
            text: "t".into(),
        };
        assert!(note_problem(&note("Adam", Some("2026-12-19"))).is_none());
        assert!(note_problem(&note("Adam", Some("yesterday"))).is_some());
        assert!(note_problem(&note("Lab 2026-01-01", None)).is_some());
        assert!(note_problem(&note("a: b", None)).is_some());
        assert!(note_problem(&note("the lab", None)).is_some());
        assert!(note_problem(&note("the lab", Some("2026-12-19"))).is_none());
        assert!(note_problem(&note(&"x".repeat(120), None)).is_some());
    }

    #[test]
    fn written_remarks_read_back() {
        let note = Note {
            author: "Adam".into(),
            date: Some("2026-12-19T16:00:00Z".into()),
            text: "Ends */ here,\n> not a reply\nand /* opens".into(),
        };
        let reply = Note {
            author: String::new(),
            date: None,
            text: "Key: value".into(),
        };
        let comment = write(false, true, &note, std::slice::from_ref(&reply));
        let text = format!("word{comment} after");
        let found = find(&text);
        assert_eq!(found.remarks.len(), 1, "{text}");
        let remark = &found.remarks[0];
        assert!(remark.resolved);
        assert_eq!(remark.note, note);
        assert_eq!(remark.replies, vec![reply]);
        assert_eq!(remark.comment, 4..4 + comment.len());
    }
}
