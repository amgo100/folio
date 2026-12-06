//! The body of `document.xml`: blocks of paragraphs, and the runs,
//! pictures and fields that paragraphs hold.

use crate::content::segments;
use crate::provenance::ProvenanceId;
use crate::xml::XmlWriter;

use super::drawing::Anchored;
use super::fields::Field;
use super::styles::{BuiltinStyle, ParagraphFormat, RunFormat};
use crate::content::Picture;

/// A block of the body. Tables (#981) and the other blocks of §11.2 join
/// it as they are written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Block {
    /// A paragraph.
    Paragraph(Paragraph),
}

/// A run of text in one format.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Run {
    /// The text. A tab is written as a tab and a line feed as a line break.
    pub text: String,
    /// What its format says beyond its paragraph's style: direct
    /// formatting.
    pub format: RunFormat,
    /// Where the text comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

impl Run {
    /// A run in its paragraph's style.
    pub fn new(text: &str, provenance: ProvenanceId) -> Self {
        Self {
            text: text.to_owned(),
            format: RunFormat::default(),
            provenance,
        }
    }
}

impl From<crate::content::Run> for Run {
    fn from(run: crate::content::Run) -> Self {
        Self {
            text: run.text,
            format: RunFormat {
                bold: run.bold.then_some(true),
                italic: run.italic.then_some(true),
                ..RunFormat::default()
            },
            provenance: run.provenance,
        }
    }
}

/// What a paragraph holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Inline {
    /// A run of text.
    Run(Run),
    /// A picture in the line.
    Picture(Picture),
    /// A drawing anchored at the paragraph: a float (SPEC §11.2).
    Anchored(Box<Anchored>),
    /// A field, with its result as Folio computed it.
    Field(Field),
}

/// A paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Paragraph {
    /// The id of its style.
    pub style: String,
    /// What its formatting says beyond its style: direct formatting.
    pub format: ParagraphFormat,
    /// Its content.
    pub content: Vec<Inline>,
}

impl Default for Paragraph {
    fn default() -> Self {
        Self::new(BuiltinStyle::Normal)
    }
}

impl Paragraph {
    /// An empty paragraph in a style.
    pub fn new(style: impl Into<StyleName>) -> Self {
        Self {
            style: style.into().0,
            format: ParagraphFormat::default(),
            content: Vec::new(),
        }
    }
}

/// A style's id, from a built-in style or an id.
#[derive(Debug)]
pub struct StyleName(pub String);

impl From<BuiltinStyle> for StyleName {
    fn from(style: BuiltinStyle) -> Self {
        Self(style.id())
    }
}

impl From<&str> for StyleName {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

impl From<String> for StyleName {
    fn from(id: String) -> Self {
        Self(id)
    }
}

/// Writes a paragraph's `w:pPr`, when it names a style other than
/// `Normal` or formats itself.
pub(crate) fn write_paragraph_props(w: &mut XmlWriter, paragraph: &Paragraph) {
    let styled = paragraph.style != "Normal";
    if !styled && paragraph.format.is_empty() {
        return;
    }
    w.start("w:pPr", &[]);
    if styled {
        w.empty("w:pStyle", &[("w:val", &paragraph.style)]);
    }
    paragraph.format.write_inner(w);
    w.end("w:pPr");
}

/// Writes a run: its direct formatting, then its text, tabs and breaks.
pub(crate) fn write_run(w: &mut XmlWriter, text: &str, format: &RunFormat) {
    w.start("w:r", &[]);
    format.write(w, None);
    for (segment, separator) in segments(text) {
        if !segment.is_empty() {
            w.text_element("w:t", &[("xml:space", "preserve")], segment);
        }
        match separator {
            Some('\t') => w.empty("w:tab", &[]),
            Some(_) => w.empty("w:br", &[]),
            None => {}
        }
    }
    w.end("w:r");
}
