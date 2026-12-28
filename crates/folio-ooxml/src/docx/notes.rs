//! Notes (SPEC §11.2): footnotes in `footnotes.xml`, each referred to
//! from the text by a footnote reference, and the numbering Word gives
//! them (`w:footnotePr`, in the settings and in each section).
//!
//! Margin notes that the stylesheet keeps in the margin (`docx-note:
//! text-box`, D-110-1) are anchored text boxes ([`super::drawing`]),
//! which need nothing of their own here.
//!
//! The generic export of render templates (SPEC §5.3, §11.2, #983) needs
//! no writer of its own either: the DOCX target writes a template's text
//! in a paragraph style framed and filled by its borders and shading
//! ([`super::ParagraphBorders`]), a header and a body as a one-cell table
//! and grids and rows as tables ([`super::tables`]), and graphic
//! primitives as pictures ([`super::drawing`]).

use crate::media::Media;
use crate::ns;
use crate::opc::{Error, Package, PartId, rel_type};
use crate::provenance::{ProvenanceId, ProvenanceLog};
use crate::xml::XmlWriter;

use super::body::{self, Block};
use super::styles::{ParagraphStyle, RunFormat, VertAlign};

/// The id of Word's footnote reference character style, which marks take.
pub const REFERENCE_STYLE: &str = "FootnoteReference";

/// The content type of the footnotes part.
const FOOTNOTES: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml";
/// The relationship from the document to the footnotes part.
const FOOTNOTES_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes";
/// The footnotes part's name.
pub(crate) const PART: &str = "/word/footnotes.xml";

/// A footnote: its blocks, the first paragraph starting with the note's
/// own mark ([`NoteMark`] with no [`NoteMark::note`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Footnote {
    /// What it holds.
    pub blocks: Vec<Block>,
}

/// A footnote's mark: in the text, the reference to the note; in the
/// note, the mark that starts it. Word numbers it, or shows its custom
/// mark.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NoteMark {
    /// The note it refers to, as an index into [`super::Docx::footnotes`];
    /// `None` for the mark that starts a note.
    pub note: Option<usize>,
    /// The mark it shows in place of Word's number (`customMarkFollows`).
    pub custom: Option<String>,
    /// The text Folio shows for it, for the provenance log.
    pub text: String,
    /// Its formatting beyond its paragraph's style: the footnote
    /// reference style, by default.
    pub format: RunFormat,
    /// Where it comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

impl NoteMark {
    /// A mark in the footnote reference style.
    pub fn new(note: Option<usize>, provenance: ProvenanceId) -> Self {
        Self {
            note,
            custom: None,
            text: String::new(),
            format: RunFormat {
                style: Some(REFERENCE_STYLE.to_owned()),
                ..RunFormat::default()
            },
            provenance,
        }
    }

    /// Writes the mark as a run: a footnote reference, or the note's own
    /// mark, followed by its custom mark where it has one.
    pub(crate) fn write(&self, w: &mut XmlWriter) {
        w.start("w:r", &[]);
        self.format.write(w, None);
        match (self.note, &self.custom) {
            (Some(note), custom) => {
                let id = note_id(note).to_string();
                let mut attrs = Vec::new();
                if custom.is_some() {
                    attrs.push(("w:customMarkFollows", "1"));
                }
                attrs.push(("w:id", id.as_str()));
                w.empty("w:footnoteReference", &attrs);
            }
            (None, None) => w.empty("w:footnoteRef", &[]),
            (None, Some(_)) => {}
        }
        if let Some(custom) = &self.custom {
            w.text_element("w:t", &[("xml:space", "preserve")], custom);
        }
        w.end("w:r");
    }
}

/// The id of footnote `index` in `footnotes.xml`: after the separators'.
fn note_id(index: usize) -> u32 {
    u32::try_from(index).map_or(u32::MAX, |i| i.saturating_add(1))
}

/// When Word starts its footnote numbers again (`w:numRestart`).
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub enum Restart {
    /// Never: numbered through the document.
    #[default]
    Continuous,
    /// At each section.
    EachSection,
    /// On each page.
    EachPage,
}

impl Restart {
    fn value(self) -> &'static str {
        match self {
            Self::Continuous => "continuous",
            Self::EachSection => "eachSect",
            Self::EachPage => "eachPage",
        }
    }
}

/// How Word writes footnote numbers (`w:numFmt`).
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub enum NoteFormat {
    /// 1, 2, 3.
    #[default]
    Decimal,
    /// a, b, c.
    LowerLetter,
    /// A, B, C.
    UpperLetter,
    /// i, ii, iii.
    LowerRoman,
    /// I, II, III.
    UpperRoman,
    /// *, †, ‡, §, then doubled.
    Symbols,
}

impl NoteFormat {
    fn value(self) -> &'static str {
        match self {
            Self::Decimal => "decimal",
            Self::LowerLetter => "lowerLetter",
            Self::UpperLetter => "upperLetter",
            Self::LowerRoman => "lowerRoman",
            Self::UpperRoman => "upperRoman",
            Self::Symbols => "chicago",
        }
    }
}

/// How Word numbers footnotes: in the settings for the document, and in
/// each section.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub struct NoteNumbering {
    /// When the numbers start again.
    pub restart: Restart,
    /// How they are written.
    pub format: NoteFormat,
}

impl NoteNumbering {
    /// Whether it is Word's default, which needs no properties.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Writes its properties inside `w:footnotePr` (`CT_FtnProps` order).
    fn write_inner(&self, w: &mut XmlWriter) {
        if self.format != NoteFormat::Decimal {
            w.empty("w:numFmt", &[("w:val", self.format.value())]);
        }
        if self.restart != Restart::Continuous {
            w.empty("w:numRestart", &[("w:val", self.restart.value())]);
        }
    }

    /// Writes a section's `w:footnotePr`, where it is not the default.
    pub(crate) fn write_section(&self, w: &mut XmlWriter) {
        if self.is_default() {
            return;
        }
        w.start("w:footnotePr", &[]);
        self.write_inner(w);
        w.end("w:footnotePr");
    }

    /// Writes the settings' `w:footnotePr`: the numbering and the
    /// separators' ids, as Word writes them.
    pub(crate) fn write_settings(&self, w: &mut XmlWriter) {
        w.start("w:footnotePr", &[]);
        self.write_inner(w);
        w.empty("w:footnote", &[("w:id", "-1")]);
        w.empty("w:footnote", &[("w:id", "0")]);
        w.end("w:footnotePr");
    }
}

/// The line above the footnotes of a page, for the whole document, in
/// twentieths of a point (D-1925-1). Word draws it on a line of text of its
/// own, whose paragraph would follow `Normal` in what it does not say.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct NoteSeparator {
    /// How much room it takes between the text and the notes.
    pub height: u32,
    /// How much it takes above a note that goes on from the page before.
    pub continued: u32,
    /// How far below the text it stands.
    pub rule: u32,
    /// Whether it starts at the right of the text, not at the left.
    pub right: bool,
    /// How much shorter than the text it is, where that is less than the two
    /// inches Word draws; `None` for Word's length.
    pub inset: Option<u32>,
}

impl Default for NoteSeparator {
    /// Folio's distances, as long as Word draws it.
    fn default() -> Self {
        Self {
            height: 180,
            continued: 180,
            rule: 120,
            right: false,
            inset: None,
        }
    }
}

impl NoteSeparator {
    /// The height of the line of text Word draws it on.
    const LINE: u32 = 20;
    /// The size of that text, in half-points: Word draws the line a
    /// twentieth of it thick, here as Folio's 0.5pt.
    const SIZE: &str = "20";
    /// How far above the top of that line of text Word draws it, as
    /// measured: a quarter of the text's size above its baseline, which is
    /// 0.8 of the line down.
    const RAISED: u32 = 35;

    /// Writes the paragraph of `mark`, Word's separator, `height` high.
    fn write(&self, w: &mut XmlWriter, mark: &str, height: u32) {
        let line = Self::LINE.to_string();
        let room = height.saturating_sub(Self::LINE);
        let above = self.rule + Self::RAISED;
        let before = above.min(room);
        // The rest by lowering the text, in half-points: past its paragraph
        // too, into what Word sets above the text of a note's first line.
        let lowered = (above - before + 5) / 10;
        let after = (room - before).to_string();
        let before = before.to_string();
        let inset = self.inset.unwrap_or(0).to_string();
        let (left, right, side) = match self.right {
            true => (inset.as_str(), "0", "right"),
            false => ("0", inset.as_str(), "left"),
        };
        w.start("w:p", &[]);
        w.start("w:pPr", &[]);
        // In a paragraph that runs right to left, as a template's `Normal`
        // may, left and right are the start and the end.
        w.empty("w:bidi", &[("w:val", "0")]);
        w.empty(
            "w:spacing",
            &[
                ("w:before", &before),
                ("w:after", &after),
                ("w:line", &line),
                ("w:lineRule", "exact"),
            ],
        );
        w.empty(
            "w:ind",
            &[("w:left", left), ("w:right", right), ("w:firstLine", "0")],
        );
        w.empty("w:jc", &[("w:val", side)]);
        w.end("w:pPr");
        w.start("w:r", &[]);
        w.start("w:rPr", &[]);
        if lowered > 0 {
            w.empty("w:position", &[("w:val", &format!("-{lowered}"))]);
        }
        w.empty("w:sz", &[("w:val", Self::SIZE)]);
        w.empty("w:szCs", &[("w:val", Self::SIZE)]);
        w.end("w:rPr");
        w.empty(mark, &[]);
        w.end("w:r");
        w.end("w:p");
    }
}

/// Word's footnote reference character style: raised, as Word defines it.
pub fn reference_style() -> ParagraphStyle {
    let mut style = ParagraphStyle::character(REFERENCE_STYLE, "footnote reference");
    style.run.vert = Some(VertAlign::Superscript);
    style
}

/// Adds the footnotes part, with `separator` above the notes of a page, and
/// its relationship from the document, its pictures to `media` and what it holds to the provenance log. Nothing
/// where there are no footnotes.
pub(crate) fn add_part(
    pkg: &mut Package,
    document: PartId,
    footnotes: &[Footnote],
    separator: &NoteSeparator,
    media: &mut Media,
    drawing_id: &mut u32,
    log: &mut ProvenanceLog,
) -> Result<(), Error> {
    if footnotes.is_empty() {
        return Ok(());
    }
    let part = pkg.add_part(PART, FOOTNOTES, Vec::new())?;
    pkg.relate(document, FOOTNOTES_REL, part);
    let mut w = XmlWriter::new();
    w.start(
        "w:footnotes",
        &[
            ("xmlns:w", ns::WORDML),
            ("xmlns:r", rel_type::NAMESPACE),
            ("xmlns:wp", ns::WORD_DRAWING),
            ("xmlns:a", ns::DRAWINGML),
            ("xmlns:pic", ns::PICTURE),
            ("xmlns:wps", super::drawing::WORD_SHAPE),
            ("xmlns:mc", super::drawing::COMPATIBILITY),
        ],
    );
    let (first, continued) = (separator.height, separator.continued);
    for (kind, id, mark, height) in [
        ("separator", "-1", "w:separator", first),
        (
            "continuationSeparator",
            "0",
            "w:continuationSeparator",
            continued,
        ),
    ] {
        w.start("w:footnote", &[("w:type", kind), ("w:id", id)]);
        separator.write(&mut w, mark, height);
        w.end("w:footnote");
    }
    let mut out = body::Out {
        pkg,
        document: part,
        part: PART,
        media,
        drawing_id,
        log,
        paragraph: 0,
        ends: &|_| None,
        empty: &|_| None,
        section: &|_, _| {},
        ending: &|_, _, _| {},
    };
    for (index, note) in footnotes.iter().enumerate() {
        let id = note_id(index).to_string();
        w.start("w:footnote", &[("w:id", &id)]);
        if note.blocks.is_empty() {
            w.empty("w:p", &[]);
        }
        body::write_blocks(&mut w, &note.blocks, &mut out)?;
        w.end("w:footnote");
    }
    w.end("w:footnotes");
    out.pkg.set_data(part, w.finish());
    Ok(())
}
