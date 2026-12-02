//! OOXML packages for Folio's DOCX and PPTX targets (SPEC §2.2, §11.2,
//! §11.3).
//!
//! The package layer that both writers share:
//!
//! - [`opc`]: parts, content types and relationships, written as a zip
//!   file whose bytes depend only on what was added, in what order
//!   ([`archive`]: a fixed timestamp, or one from `SOURCE_DATE_EPOCH`
//!   that the caller reads, and the same system, permissions and
//!   compression on every platform; SPEC §2.4);
//! - [`theme`]: the theme part from twelve colour slots and two fonts;
//! - [`media`]: images, stored once each, SVG drawings with a PNG
//!   fallback;
//! - [`report`]: the export report;
//! - [`provenance`]: the provenance of every run and picture, returned
//!   beside the file for the leak check (SPEC §6.4).
//!
//! [`docx`] and [`pptx`] are minimal writers on that layer: paragraphs or
//! slides of runs and pictures, enough to show that the packages open in
//! Word, PowerPoint and LibreOffice. Folio's writers of §11.2 and §11.3
//! grow from them.

#![forbid(unsafe_code)]

pub mod archive;
pub mod content;
pub mod docx;
pub mod media;
pub mod opc;
pub mod pptx;
pub mod provenance;
pub mod report;
pub mod theme;
pub mod xml;

pub use archive::{Timestamp, ZipOptions};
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
}
