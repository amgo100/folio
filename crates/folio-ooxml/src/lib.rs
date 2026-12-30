//! OOXML packages for Folio's DOCX and PPTX targets (SPEC §2.2, §11.2,
//! §11.3).
//!
//! The package layer that both writers share:
//!
//! - [`opc`]: parts, content types and relationships, written as a zip
//!   file whose bytes depend only on what was added, in what order
//!   ([`archive`]: one fixed timestamp, 1980-01-01, and the same system,
//!   permissions and compression on every platform; SPEC §2.4);
//! - [`theme`]: the theme part from twelve colour slots and two fonts;
//! - [`media`]: images, stored once each, SVG drawings with a PNG
//!   fallback;
//! - [`report`]: the export report;
//! - [`provenance`]: the provenance of every run, picture and shape,
//!   returned beside the file for the leak check (SPEC §6.4);
//! - [`shapes`]: drawings as editable shapes, a DrawingML group that both
//!   writers place (SPEC §9.4).
//!
//! [`docx`] is the DOCX writer of §11.2: paragraphs of runs, pictures and
//! fields in paragraph styles, with the document's defaults, theme and
//! page, in a module per part of §11.2. [`pptx`] is a minimal writer of
//! slides of runs and pictures, enough to show that the packages open in
//! PowerPoint and LibreOffice. [`deck`] is the PPTX writer of §11.3: a
//! slide master with typed placeholders in named layouts, slides that
//! fill them, speaker notes, pictures and tables.

#![forbid(unsafe_code)]

pub mod archive;
pub mod content;
pub mod deck;
pub mod docx;
pub mod extract;
pub mod fonts;
pub mod media;
mod native_size;
pub mod omml;
pub mod opc;
mod outside;
pub mod pptx;
pub mod provenance;
pub mod report;
pub mod shapes;
pub mod template;
pub mod theme;
pub mod xml;

pub use archive::ZipOptions;
pub use opc::{Error, Package};

/// A written file, with what the leak check and the export report need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// The file's bytes.
    pub bytes: Vec<u8>,
    /// Every run and picture the file shows, with its provenance.
    pub provenance: provenance::ProvenanceLog,
    /// What the file could not say as Office says it.
    pub report: report::ExportReport,
}

/// XML namespaces of the parts.
pub mod ns {
    /// DrawingML (`a:`).
    pub const DRAWINGML: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    /// DrawingML pictures (`pic:`).
    pub const PICTURE: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
    /// WordprocessingML (`w:`).
    pub const WORDML: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    /// Drawings in WordprocessingML (`wp:`).
    pub const WORD_DRAWING: &str =
        "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    /// PresentationML (`p:`).
    pub const PRESENTATIONML: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
    /// Office 2016's SVG images (`asvg:`).
    pub const SVG_BLIP: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
    /// PowerPoint's live camera.
    pub const LIVE_FEED: &str = "http://schemas.microsoft.com/office/drawing/2021/livefeed";
}
