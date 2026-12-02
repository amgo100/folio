//! A component's own output for a target it maps an element to itself
//! (SPEC §3.2, §3.5; decision D-92-1 = A).
//!
//! A component that declares a target in its manifest or an element's
//! [`MappingDecl`](crate::MappingDecl) gives, for each instance of the
//! element, ordinary content of the kinds every document has: paragraphs
//! of text with strong and emphasised runs, lists, tables and images. The
//! core's writers write it as they write a document's own content, so a
//! component gets every improvement to them, but it cannot ask for
//! features of one Office format, such as a particular PowerPoint shape.
//! [`ExportBlock::Part`] places one of the instance's parts (its body, a
//! slot or a content field) as the core writes it.
//!
//! The content is plain data, writer-neutral: it names no DOCX or PPTX
//! construct.

use ecow::{EcoString, EcoVec};

use crate::image::Image;
use crate::names::Name;

/// A block of a component's output.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExportBlock {
    /// A paragraph of runs.
    Paragraph(EcoVec<ExportInline>),
    /// A list: each item is blocks, its first paragraph marked with a
    /// bullet or, when `numbered`, a number counted from 1.
    List {
        /// Whether its items are numbered rather than bulleted.
        numbered: bool,
        /// The items.
        items: EcoVec<EcoVec<ExportBlock>>,
    },
    /// A table: rows of cells, each cell blocks, its first `header_rows`
    /// rows its header.
    Table {
        /// How many of its first rows are header rows.
        header_rows: usize,
        /// The rows, each as many cells as the widest row; a shorter row
        /// is filled with empty cells.
        rows: EcoVec<EcoVec<EcoVec<ExportBlock>>>,
    },
    /// An image, with its description.
    Image {
        /// The image.
        image: Image,
        /// Its alternative text.
        alt: EcoString,
    },
    /// One of the instance's parts, by its name ([`crate::BODY`] for the
    /// body), as the core writes it.
    Part(Name),
}

/// A run of a paragraph of a component's output.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExportInline {
    /// Text.
    Text(EcoString),
    /// Strong text.
    Strong(EcoVec<ExportInline>),
    /// Emphasised text.
    Emph(EcoVec<ExportInline>),
    /// A line break within the paragraph.
    LineBreak,
}

impl ExportInline {
    /// Plain text.
    pub fn text(text: impl Into<EcoString>) -> Self {
        Self::Text(text.into())
    }
}

impl ExportBlock {
    /// A paragraph of one run of plain text.
    pub fn paragraph(text: impl Into<EcoString>) -> Self {
        Self::Paragraph(EcoVec::from([ExportInline::text(text)]))
    }
}
