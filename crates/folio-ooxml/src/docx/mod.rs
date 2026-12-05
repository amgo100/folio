//! The DOCX writer (SPEC §11.2): a document of paragraphs of runs, inline
//! pictures and fields, in paragraph styles, with its defaults, theme,
//! page and core properties.
//!
//! Word lays the document out itself: the writer says what the text is
//! and how it is styled, not where it stands. Each part of §11.2 has a
//! module of its own, which the later parts of M5 fill in:
//!
//! - [`body`]: paragraphs, runs and the body's blocks;
//! - [`styles`]: `styles.xml`, `docDefaults` and the formatting of runs,
//!   paragraphs and styles (the style mapping of #106 groups paragraphs
//!   into styles);
//! - [`numbering`]: `numbering.xml` (#107);
//! - [`fields`]: complex fields with cached results (#107, #108);
//! - [`sections`]: the section's page (page masters as sections, #980);
//! - [`tables`]: tables (#981);
//! - [`drawing`]: pictures in the line (anchored floats, #982);
//! - [`notes`]: footnotes and margin notes (#110);
//! - [`templates`]: the export of render templates (#983).

pub mod body;
pub mod drawing;
pub mod fields;
pub mod notes;
pub mod numbering;
pub mod sections;
pub mod styles;
pub mod tables;
pub mod templates;

pub use body::{Block, Inline, Paragraph, Run};
pub use fields::Field;
pub use sections::PageSetup;
pub use styles::{
    Align, Border, BuiltinStyle, Color, Defaults, FontRef, ParagraphFormat, ParagraphStyle,
    RunFormat, VertAlign,
};
pub use tables::{Cell, Row, RowMerge, Table, TableStyle};

use crate::archive::ZipOptions;
use crate::deck::Metadata;
use crate::media::Media;
use crate::opc::{Error, Package, PartId, content_type, rel_type};
use crate::provenance::{ProvenanceId, ProvenanceLog};
use crate::report::{DirectReason, ExportReport};
use crate::theme::{FontSlot, Theme};
use crate::xml::XmlWriter;
use crate::{Written, ns};

/// A Word document.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Docx {
    /// The theme.
    pub theme: Theme,
    /// The language of the text, as a BCP 47 tag (`en-GB`).
    pub language: String,
    /// The page of its one section.
    pub page: PageSetup,
    /// The formatting no style changes (`docDefaults`).
    pub defaults: Defaults,
    /// Its paragraph styles. A built-in style that a paragraph names and
    /// this does not define is written with Word's defaults.
    pub styles: Vec<ParagraphStyle>,
    /// Its table styles, which its tables name.
    pub table_styles: Vec<TableStyle>,
    /// The body.
    pub body: Vec<Block>,
    /// The core properties' title and subject.
    pub metadata: Metadata,
    /// What the caller had to format directly, for the export report
    /// (SPEC §11.2).
    pub direct: Vec<Direct>,
}

/// A property the caller formatted directly, for the export report.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Direct {
    /// The property's name, as stylesheets write it.
    pub property: String,
    /// The element it was set on.
    pub element: String,
    /// Why it is direct.
    pub reason: DirectReason,
    /// Where it was met.
    pub at: ProvenanceId,
}

impl Default for Docx {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            language: "en-GB".to_owned(),
            page: PageSetup::default(),
            defaults: Defaults::default(),
            styles: Vec::new(),
            table_styles: Vec::new(),
            body: Vec::new(),
            metadata: Metadata::default(),
            direct: Vec::new(),
        }
    }
}

const DOCUMENT: &str = "/word/document.xml";

impl Docx {
    /// A document of paragraphs, in the default page, theme and styles.
    pub fn of_paragraphs(paragraphs: Vec<Paragraph>) -> Self {
        Self {
            body: paragraphs.into_iter().map(Block::Paragraph).collect(),
            ..Self::default()
        }
    }

    /// The paragraphs of the body, in order, those of tables' cells
    /// included.
    pub fn paragraphs(&self) -> impl Iterator<Item = &Paragraph> {
        body::paragraphs(&self.body).into_iter()
    }

    /// Writes the document.
    pub fn write(&self, options: &ZipOptions) -> Result<Written, Error> {
        let mut pkg = Package::new();
        let document = pkg.add_part(DOCUMENT, content_type::DOCX_DOCUMENT, Vec::new())?;
        pkg.relate_package(rel_type::OFFICE_DOCUMENT, document);
        if self.metadata.title.is_some() || self.metadata.subject.is_some() {
            let core = pkg.add_part(
                "/docProps/core.xml",
                content_type::CORE_PROPERTIES,
                self.core_xml(),
            )?;
            pkg.relate_package(rel_type::CORE_PROPERTIES, core);
        }
        let mut used: Vec<String> = Vec::new();
        for paragraph in self.paragraphs() {
            if !used.contains(&paragraph.style) {
                used.push(paragraph.style.clone());
            }
        }
        let styles = pkg.add_part(
            "/word/styles.xml",
            content_type::DOCX_STYLES,
            styles::write(
                &self.defaults,
                &self.language,
                &self.styles,
                &used,
                &self.table_styles,
            ),
        )?;
        pkg.relate(document, rel_type::STYLES, styles);
        let settings = pkg.add_part(
            "/word/settings.xml",
            content_type::DOCX_SETTINGS,
            settings(),
        )?;
        pkg.relate(document, rel_type::SETTINGS, settings);
        let theme = pkg.add_part(
            "/word/theme/theme1.xml",
            content_type::THEME,
            self.theme.to_xml(),
        )?;
        pkg.relate(document, rel_type::THEME, theme);

        let mut log = ProvenanceLog::new();
        let body = self.document(&mut pkg, document, &mut log)?;
        pkg.set_data(document, body);

        let mut report = ExportReport::new();
        for direct in &self.direct {
            report.direct(
                &direct.property,
                &direct.element,
                direct.reason,
                Some(direct.at),
            );
        }
        report.font(self.theme.font(FontSlot::Minor), false);
        report.font(self.theme.font(FontSlot::Major), false);
        Ok(Written {
            bytes: pkg.write(options)?,
            provenance: log,
            report,
        })
    }

    fn document(
        &self,
        pkg: &mut Package,
        document: PartId,
        log: &mut ProvenanceLog,
    ) -> Result<Vec<u8>, Error> {
        let mut media = Media::new("/word/media");
        let mut drawing_id = 0u32;
        let mut w = XmlWriter::new();
        w.start(
            "w:document",
            &[
                ("xmlns:w", ns::WORDML),
                ("xmlns:r", rel_type::NAMESPACE),
                ("xmlns:wp", ns::WORD_DRAWING),
                ("xmlns:a", ns::DRAWINGML),
                ("xmlns:pic", ns::PICTURE),
            ],
        );
        w.start("w:body", &[]);
        body::write_blocks(
            &mut w,
            &self.body,
            &mut body::Out {
                pkg,
                document,
                part: DOCUMENT,
                media: &mut media,
                drawing_id: &mut drawing_id,
                log,
                paragraph: 0,
            },
        )?;
        sections::write_section(&mut w, &self.page);
        w.end("w:body");
        w.end("w:document");
        Ok(w.finish())
    }

    /// The core properties: the title and subject, and no date.
    fn core_xml(&self) -> Vec<u8> {
        let mut w = XmlWriter::new();
        w.start(
            "cp:coreProperties",
            &[
                (
                    "xmlns:cp",
                    "http://schemas.openxmlformats.org/package/2006/metadata/core-properties",
                ),
                ("xmlns:dc", "http://purl.org/dc/elements/1.1/"),
            ],
        );
        if let Some(title) = &self.metadata.title {
            w.text_element("dc:title", &[], title);
        }
        if let Some(subject) = &self.metadata.subject {
            w.text_element("dc:subject", &[], subject);
        }
        w.end("cp:coreProperties");
        w.finish()
    }
}

/// `settings.xml`: Word 2013 and later compatibility, as the fixtures of
/// `tests/office` write it.
fn settings() -> Vec<u8> {
    let mut w = XmlWriter::new();
    w.start("w:settings", &[("xmlns:w", ns::WORDML)]);
    w.empty("w:defaultTabStop", &[("w:val", "720")]);
    w.empty("w:characterSpacingControl", &[("w:val", "doNotCompress")]);
    w.start("w:compat", &[]);
    w.empty(
        "w:compatSetting",
        &[
            ("w:name", "compatibilityMode"),
            ("w:uri", "http://schemas.microsoft.com/office/word"),
            ("w:val", "15"),
        ],
    );
    w.end("w:compat");
    w.end("w:settings");
    w.finish()
}
