//! Comments (SPEC §12.5, D-173-3): Word comments in `comments.xml`, each
//! around the text it is anchored to by a comment range in the body, its
//! replies threaded and resolved comments marked done in
//! `commentsExtended.xml`, as Word 2013 and later write them.
//!
//! A comment's range is a [`super::Mark::CommentStart`] and a
//! [`super::Mark::CommentEnd`] in the body; the end writes the reference
//! run that Word shows the comment's mark at. A reply has a range of its
//! own, the same as its comment's, as Word writes replies.

use crate::ns;
use crate::opc::{Error, Package, PartId};
use crate::provenance::{Emitted, ProvenanceId, ProvenanceLog};
use crate::xml::XmlWriter;

/// The content type of the comments part.
const COMMENTS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml";
/// The relationship from the document to the comments part.
const COMMENTS_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
/// The comments part's name.
pub(crate) const PART: &str = "/word/comments.xml";
/// The content type of Word 2013's extension of comments: replies and
/// whether a comment is done.
const EXTENDED: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtended+xml";
/// The relationship from the document to the extension.
const EXTENDED_REL: &str =
    "http://schemas.microsoft.com/office/2011/relationships/commentsExtended";
/// The extension's part name.
const EXTENDED_PART: &str = "/word/commentsExtended.xml";
/// Word 2010's namespace, for a paragraph's id (`w14:paraId`).
const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
/// Word 2012's namespace, for the extension (`w15:`).
const W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
/// Markup compatibility (`mc:`).
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// A comment, or a reply to one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Comment {
    /// Its id, which the marks of its range in the body name; unique among
    /// the document's comments.
    pub id: u32,
    /// Who wrote it.
    pub author: String,
    /// When, as an ISO 8601 time (`2026-12-19T15:30:00Z`), if known.
    pub date: Option<String>,
    /// Its text, a paragraph per line.
    pub text: String,
    /// Its text with its formatting, a paragraph at each `\n`; where
    /// empty, `text` unformatted.
    pub runs: Vec<CommentRun>,
    /// The comment it replies to, by id.
    pub parent: Option<u32>,
    /// Whether it is resolved (done, in Word's words).
    pub done: bool,
    /// What it is anchored to, for the leak check (SPEC §6.4).
    pub provenance: ProvenanceId,
}

/// A piece of a comment's text in one format.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct CommentRun {
    /// The text; a `\n` starts a paragraph.
    pub text: String,
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
}

impl Comment {
    /// Its paragraphs, each the runs it holds.
    fn paragraphs(&self) -> Vec<Vec<CommentRun>> {
        let plain;
        let runs = if self.runs.is_empty() {
            plain = [CommentRun {
                text: self.text.clone(),
                ..CommentRun::default()
            }];
            &plain[..]
        } else {
            &self.runs[..]
        };
        let mut paragraphs = vec![Vec::new()];
        for run in runs {
            for (i, piece) in run.text.split('\n').enumerate() {
                if i > 0 {
                    paragraphs.push(Vec::new());
                }
                if !piece.is_empty() {
                    paragraphs
                        .last_mut()
                        .expect("one paragraph")
                        .push(CommentRun {
                            text: piece.to_owned(),
                            ..run.clone()
                        });
                }
            }
        }
        paragraphs
    }

    /// Word's initials of the author: the first letter of each word, at
    /// most nine.
    fn initials(&self) -> String {
        self.author
            .split_whitespace()
            .filter_map(|word| word.chars().next())
            .flat_map(char::to_uppercase)
            .take(9)
            .collect()
    }
}

/// The paragraph id of a comment's last paragraph (`w14:paraId`), by its
/// place among the comments: unique, and below `0x80000000` as Word
/// requires.
fn para_id(index: usize) -> String {
    format!("{:08X}", 0x1000_0000 + index as u32 + 1)
}

/// Writes the reference run that ends a comment's range: the mark Word
/// shows the comment at.
pub(crate) fn write_reference(w: &mut XmlWriter, id: u32) {
    let id = id.to_string();
    w.empty("w:commentRangeEnd", &[("w:id", &id)]);
    w.start("w:r", &[]);
    w.empty("w:commentReference", &[("w:id", &id)]);
    w.end("w:r");
}

/// Adds the comments part and its extension, with their relationships
/// from the document, and logs each comment's text. Nothing where there
/// are no comments.
pub(crate) fn add_part(
    pkg: &mut Package,
    document: PartId,
    comments: &[Comment],
    log: &mut ProvenanceLog,
) -> Result<(), Error> {
    if comments.is_empty() {
        return Ok(());
    }
    let mut w = XmlWriter::new();
    w.start(
        "w:comments",
        &[
            ("xmlns:w", ns::WORDML),
            ("xmlns:w14", W14),
            ("xmlns:mc", MC),
            ("mc:Ignorable", "w14"),
        ],
    );
    for (index, comment) in comments.iter().enumerate() {
        let id = comment.id.to_string();
        let initials = comment.initials();
        let mut attrs = vec![("w:id", id.as_str()), ("w:author", comment.author.as_str())];
        if let Some(date) = &comment.date {
            attrs.push(("w:date", date.as_str()));
        }
        attrs.push(("w:initials", initials.as_str()));
        w.start("w:comment", &attrs);
        let paragraphs = comment.paragraphs();
        for (line, runs) in paragraphs.iter().enumerate() {
            let last = line + 1 == paragraphs.len();
            let para = para_id(index);
            match last {
                true => w.start("w:p", &[("w14:paraId", &para)]),
                false => w.start("w:p", &[]),
            }
            if line == 0 {
                w.start("w:r", &[]);
                w.empty("w:annotationRef", &[]);
                w.end("w:r");
            }
            for run in runs {
                w.start("w:r", &[]);
                if run.bold || run.italic {
                    w.start("w:rPr", &[]);
                    if run.bold {
                        w.empty("w:b", &[]);
                    }
                    if run.italic {
                        w.empty("w:i", &[]);
                    }
                    w.end("w:rPr");
                }
                w.text_element("w:t", &[("xml:space", "preserve")], &run.text);
                w.end("w:r");
            }
            w.end("w:p");
            let text: String = runs.iter().map(|run| run.text.as_str()).collect();
            log.record(PART, index as u32, Emitted::Run(text), comment.provenance);
        }
        w.end("w:comment");
    }
    w.end("w:comments");
    let part = pkg.add_part(PART, COMMENTS, w.finish())?;
    pkg.relate(document, COMMENTS_REL, part);

    // Replies and resolved comments, by the id of each comment's last
    // paragraph.
    let mut w = XmlWriter::new();
    w.start(
        "w15:commentsEx",
        &[
            ("xmlns:w15", W15),
            ("xmlns:mc", MC),
            ("mc:Ignorable", "w15"),
        ],
    );
    for (index, comment) in comments.iter().enumerate() {
        let para = para_id(index);
        let parent = comment
            .parent
            .and_then(|p| comments.iter().position(|c| c.id == p))
            .map(para_id);
        let mut attrs = vec![("w15:paraId", para.as_str())];
        if let Some(parent) = &parent {
            attrs.push(("w15:paraIdParent", parent.as_str()));
        }
        attrs.push(("w15:done", if comment.done { "1" } else { "0" }));
        w.empty("w15:commentEx", &attrs);
    }
    w.end("w15:commentsEx");
    let part = pkg.add_part(EXTENDED_PART, EXTENDED, w.finish())?;
    pkg.relate(document, EXTENDED_REL, part);
    Ok(())
}
