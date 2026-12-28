//! Fields (SPEC §11.2): `SEQ`, `STYLEREF`, `REF`, `PAGEREF`, `PAGE` and
//! `TOC`, each written as Word writes a complex field, with the result
//! Folio computed cached in it, so the document shows Folio's numbers
//! until Word updates its fields.
//!
//! The numbering of figures, tables and equations (#107) is written with
//! [`Field`] and [`write_field`]; [`seq`] and [`chapter_number`] give the
//! instructions of numbers. Cross-references and contents (#108) are
//! written as [`Mark`]s around result runs of their own, beside the
//! bookmarks they name: [`reference()`], [`page_reference`], [`link`] and
//! [`contents`] give their instructions.

use crate::provenance::ProvenanceId;
use crate::xml::XmlWriter;

use super::body::write_run;
use super::styles::RunFormat;

/// A complex field: its instruction (`SEQ Figure \* ARABIC`, `PAGEREF
/// _Ref1 \h`) and its cached result.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Field {
    /// The instruction, without the spaces Word puts around it. It may
    /// hold other fields, each between [`NESTED_START`] and [`NESTED_END`]
    /// ([`nested`]).
    pub instruction: String,
    /// The result Folio computed, which Word shows until it updates the
    /// field.
    pub result: String,
    /// The formatting of the instruction's and the result's runs beyond
    /// their paragraph's style.
    pub format: RunFormat,
    /// Where the result comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

/// A mark in a paragraph's content that is not text (SPEC §11.2): where a
/// bookmark starts or ends, or where a complex field begins and ends
/// around result runs of its own. A field so written may hold other
/// fields in its result (a `TOC` field's `PAGEREF`s), and may begin in one
/// paragraph and end in another, as a `TOC` field's result is paragraphs.
/// A comment's range starts and ends with marks too, in any paragraphs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Mark {
    /// Where a bookmark starts: its id, unique in the document, and its
    /// name, which fields and links name it by.
    BookmarkStart {
        /// The id that its end names.
        id: u32,
        /// The name: letters, digits and underscores, at most 40, starting
        /// with a letter, or with an underscore for one Word hides.
        name: String,
    },
    /// Where a bookmark ends.
    BookmarkEnd {
        /// The id of its start.
        id: u32,
    },
    /// Where a field begins: a run that begins it, a run of its
    /// instruction and a run that separates it from the result that
    /// follows, each in `format`.
    FieldBegin {
        /// The instruction, without the spaces Word puts around it.
        instruction: String,
        /// The formatting of its runs beyond their paragraph's style,
        /// which a field without `\* MERGEFORMAT` gives its result when
        /// Word updates it.
        format: RunFormat,
    },
    /// Where a field ends: a run that ends it, in `format`.
    FieldEnd {
        /// The formatting of the run beyond its paragraph's style.
        format: RunFormat,
    },
    /// Where a comment's range starts (SPEC §12.5).
    CommentStart {
        /// The comment's id ([`super::Comment::id`]).
        id: u32,
    },
    /// Where a comment's range ends, followed by the comment's reference
    /// run, where Word shows its mark.
    CommentEnd {
        /// The comment's id.
        id: u32,
    },
}

/// Writes a mark.
pub(crate) fn write_mark(w: &mut XmlWriter, mark: &Mark) {
    match mark {
        Mark::BookmarkStart { id, name } => w.empty(
            "w:bookmarkStart",
            &[("w:id", &id.to_string()), ("w:name", name)],
        ),
        Mark::BookmarkEnd { id } => w.empty("w:bookmarkEnd", &[("w:id", &id.to_string())]),
        Mark::FieldBegin {
            instruction,
            format,
        } => {
            match stale(instruction) {
                true => dirty_begin_run(w, format),
                false => char_run(w, "begin", format),
            }
            instruction_run(w, instruction, format);
            char_run(w, "separate", format);
        }
        Mark::FieldEnd { format } => char_run(w, "end", format),
        Mark::CommentStart { id } => {
            w.empty("w:commentRangeStart", &[("w:id", &id.to_string())]);
        }
        Mark::CommentEnd { id } => super::comments::write_reference(w, *id),
    }
}

/// Whether a field is flagged as stale (`w:dirty`), for Word to offer
/// to update it on opening: a `TOC` field, whose entries and pages Word
/// collects again from its own pages. No other field is (#1103):
/// `w:updateFields`, which makes Word update every field on opening,
/// was seen to give a `PAGEREF` page 1, as if Word updated it before it
/// had paginated the document. A page reference keeps Folio's page until
/// Word refreshes it, and the numbers of `REF` and `SEQ` fields are
/// Folio's, which Word's match.
fn stale(instruction: &str) -> bool {
    instruction
        .split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("TOC"))
}

/// A run that begins a field flagged as stale (`w:dirty`), so that Word
/// offers to update it on opening.
fn dirty_begin_run(w: &mut XmlWriter, format: &RunFormat) {
    w.start("w:r", &[]);
    format.write(w, None);
    w.empty(
        "w:fldChar",
        &[("w:fldCharType", "begin"), ("w:dirty", "true")],
    );
    w.end("w:r");
}

/// A run of a field character: `begin`, `separate` or `end`.
fn char_run(w: &mut XmlWriter, kind: &str, format: &RunFormat) {
    w.start("w:r", &[]);
    format.write(w, None);
    w.empty("w:fldChar", &[("w:fldCharType", kind)]);
    w.end("w:r");
}

/// The runs of a field's instruction: one, but for the fields it holds,
/// which are written without results, as Word computes them with it.
fn instruction_run(w: &mut XmlWriter, instruction: &str, format: &RunFormat) {
    let instruction = format!(" {} ", instruction.trim());
    let mut rest = instruction.as_str();
    while !rest.is_empty() {
        let end = rest.find([NESTED_START, NESTED_END]).unwrap_or(rest.len());
        if end > 0 {
            w.start("w:r", &[]);
            format.write(w, None);
            w.text_element("w:instrText", &[("xml:space", "preserve")], &rest[..end]);
            w.end("w:r");
        }
        rest = &rest[end..];
        if let Some(mark) = rest.chars().next() {
            let kind = if mark == NESTED_START { "begin" } else { "end" };
            char_run(w, kind, format);
            rest = &rest[mark.len_utf8()..];
        }
    }
}

/// Where a field inside another's instruction starts: the character Word
/// itself keeps for it in a document's text, which XML cannot hold.
pub const NESTED_START: char = '\u{13}';

/// Where a field inside another's instruction ends.
pub const NESTED_END: char = '\u{15}';

/// The field of `instruction` as a part of another field's instruction.
pub fn nested(instruction: &str) -> String {
    format!("{NESTED_START} {} {NESTED_END}", instruction.trim())
}

/// `text` as a quoted argument of a field, on one line.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The instruction of a `REF` field to a bookmark, a hyperlink to it
/// (`\h`), showing what the bookmark holds or, with `number`, the number
/// of the list item it is in without the context of the levels above
/// (`\n`); the result keeps the formatting it has (`\* MERGEFORMAT`).
pub fn reference(bookmark: &str, number: bool) -> String {
    match number {
        true => format!("REF {bookmark} \\n \\h \\* MERGEFORMAT"),
        false => format!("REF {bookmark} \\h \\* MERGEFORMAT"),
    }
}

/// The instruction of a `PAGEREF` field: the number of the page a bookmark
/// is on, as a hyperlink to it.
pub fn page_reference(bookmark: &str) -> String {
    format!("PAGEREF {bookmark} \\h \\* MERGEFORMAT")
}

/// The instruction of a `HYPERLINK` field to a bookmark in the document.
pub fn link(bookmark: &str) -> String {
    format!("HYPERLINK \\l \"{bookmark}\"")
}

/// What a `TOC` field collects.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Contents {
    /// Headings of the outline levels 1 to the given one (`\o "1-3"`), in
    /// the styles `TOC 1` … `TOC 9`.
    Headings(u8),
    /// The paragraphs that hold a `SEQ` field of a sequence (`\c
    /// "Figure"`), in the style `Table of Figures`.
    Sequence(String),
}

/// The instruction of a `TOC` field: its entries hyperlinks (`\h`),
/// without page numbers' tab leaders in web view (`\z`), each entry's
/// page number after the tab stop with dot leaders of its paragraph, as
/// Word sets contents without a `\p` switch, which keeps one character
/// only (D-1063-1).
pub fn contents(what: &Contents) -> String {
    let collect = match what {
        Contents::Headings(level) => format!("\\o \"1-{}\" \\u", (*level).clamp(1, 9)),
        Contents::Sequence(identifier) => format!("\\c \"{identifier}\""),
    };
    format!("TOC {collect} \\h \\z")
}

/// Writes a complex field: a run that begins it, a run of its
/// instruction, a run that separates it, its result's runs and a run that
/// ends it, each in `format`.
pub fn write_field(w: &mut XmlWriter, instruction: &str, result: &str, format: &RunFormat) {
    char_run(w, "begin", format);
    instruction_run(w, instruction, format);
    char_run(w, "separate", format);
    if !result.is_empty() {
        write_run(w, result, format);
    }
    char_run(w, "end", format);
}

/// The instruction of a `SEQ` field (SPEC §11.2): the sequence
/// `identifier` (`Figure`, `Table`, `Equation`), its number in `format`,
/// restarted at each paragraph of the outline level `chapter` (from 1)
/// where the number follows a chapter's (`\s 1`), and reset to `reset`
/// where a numbering group leaves a gap before it (`\r 4`).
pub fn seq(
    identifier: &str,
    format: super::numbering::NumFormat,
    chapter: Option<u8>,
    reset: Option<u64>,
) -> String {
    let mut out = format!("SEQ {identifier}");
    if let Some(switch) = format.field_switch() {
        out.push_str(&format!(" \\* {switch}"));
    }
    if let Some(reset) = reset {
        out.push_str(&format!(" \\r {reset}"));
    }
    if let Some(level) = chapter {
        out.push_str(&format!(" \\s {}", level.clamp(1, 9)));
    }
    out
}

/// The instruction of a `STYLEREF` field that shows the number of the
/// nearest paragraph before it in the heading of outline level `level`
/// (from 1): a chapter number (`STYLEREF 1 \s`).
pub fn chapter_number(level: u8) -> String {
    format!("STYLEREF {} \\s", level.clamp(1, 9))
}

/// The texts that the fields of an instruction may print: its quoted
/// arguments, as [`quoted`] writes them.
pub fn quoted_texts(instruction: &str) -> Vec<String> {
    let mut texts = Vec::new();
    let mut text: Option<String> = None;
    let mut chars = instruction.chars();
    while let Some(c) = chars.next() {
        match (c, &mut text) {
            ('"', None) => text = Some(String::new()),
            ('"', Some(_)) => texts.extend(text.take()),
            ('\\', Some(text)) => text.extend(chars.next()),
            (c, Some(text)) => text.push(c),
            _ => {}
        }
    }
    texts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docx::NumFormat;

    #[test]
    fn a_field_in_an_instruction_is_a_field_of_its_own() {
        assert_eq!(
            quoted_texts(&format!("IF 1 = 1 {} \"\"", quoted("a \"b\" \\ c"))),
            ["a \"b\" \\ c", ""]
        );
        let mut w = XmlWriter::new();
        w.start("w:p", &[]);
        let instruction = format!("IF {} = 1 {} \"\"", nested("PAGE"), quoted("a \"b\" \\ c"));
        write_field(&mut w, &instruction, "x", &RunFormat::default());
        w.end("w:p");
        let xml = String::from_utf8(w.finish()).unwrap();
        let kinds: Vec<&str> = xml
            .split("fldCharType=\"")
            .skip(1)
            .map(|s| &s[..s.find('"').unwrap()])
            .collect();
        assert_eq!(kinds, ["begin", "begin", "end", "separate", "end"]);
        let texts: Vec<&str> = xml
            .split("<w:instrText xml:space=\"preserve\">")
            .skip(1)
            .map(|s| &s[..s.find('<').unwrap()])
            .collect();
        assert_eq!(texts[..2], [" IF ", " PAGE "]);
        assert!(texts[2].starts_with(" = 1 "), "{texts:?}");
        assert!(texts[2].contains("\\\\ c"), "{texts:?}");
    }

    #[test]
    fn sequences_as_the_fixture_writes_them() {
        assert_eq!(
            seq("Figure", NumFormat::Decimal, Some(1), Some(4)),
            "SEQ Figure \\* ARABIC \\r 4 \\s 1"
        );
        assert_eq!(
            seq("Table", NumFormat::Decimal, None, None),
            "SEQ Table \\* ARABIC"
        );
        assert_eq!(
            seq("Figure", NumFormat::LowerRoman, None, None),
            "SEQ Figure \\* roman"
        );
        assert_eq!(chapter_number(1), "STYLEREF 1 \\s");
    }

    #[test]
    fn a_field_caches_its_result() {
        let mut w = XmlWriter::new();
        write_field(&mut w, "PAGE", "4", &RunFormat::default());
        let xml = String::from_utf8(w.finish()).unwrap();
        let begin = xml.find("begin").unwrap();
        let instr = xml.find("> PAGE <").unwrap();
        let separate = xml.find("separate").unwrap();
        let result = xml.find(">4<").unwrap();
        let end = xml.find("\"end\"").unwrap();
        assert!(begin < instr && instr < separate && separate < result && result < end);
    }
}
