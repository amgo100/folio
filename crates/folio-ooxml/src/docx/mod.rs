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
//! - [`sections`]: sections, each a page master's page, and their header
//!   and footer parts (SPEC §7.1);
//! - [`tables`]: tables (#981);
//! - [`drawing`]: pictures in the line, and anchored drawings for floats;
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
pub use sections::{HeaderFooter, PageSetup, Section, SectionStart};
pub use styles::{
    Align, Border, BuiltinStyle, Color, Defaults, FontRef, ParagraphFormat, ParagraphStyle,
    RunFormat, VertAlign,
};

use crate::archive::ZipOptions;
use crate::deck::Metadata;
use crate::media::{Media, write_blip};
use crate::opc::{Error, Package, PartId, content_type, rel_type};
use crate::provenance::{Emitted, ProvenanceId, ProvenanceLog};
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
    /// The page of its one section where [`Docx::sections`] is empty, and
    /// the page of the document's own master, whose width the body's
    /// content is measured by.
    pub page: PageSetup,
    /// Its sections, in order (SPEC §11.2); empty for one section of
    /// [`Docx::page`] without headers or footers.
    pub sections: Vec<Section>,
    /// Whether left-hand pages mirror their margins (`w:mirrorMargins`):
    /// each section's left margin is then the inner one.
    pub mirrored: bool,
    /// Whether even pages have headers and footers of their own
    /// (`w:evenAndOddHeaders`), each section's [`HeaderFooter::even`].
    pub even_and_odd: bool,
    /// The formatting no style changes (`docDefaults`).
    pub defaults: Defaults,
    /// Its paragraph styles. A built-in style that a paragraph names and
    /// this does not define is written with Word's defaults.
    pub styles: Vec<ParagraphStyle>,
    /// The body.
    pub body: Vec<Block>,
    /// The core properties' title and subject.
    pub metadata: Metadata,
    /// What the caller had to format directly, for the export report
    /// (SPEC §11.2).
    pub direct: Vec<Direct>,
    /// What the caller left out because Word cannot express it, for the
    /// export report.
    pub omitted: Vec<Omitted>,
}

/// A property the caller left out of the document, for the export report.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Omitted {
    /// The property's name, as stylesheets write it.
    pub property: String,
    /// The element, or part, it was set on.
    pub element: String,
    /// Where it was met, if anywhere in the content.
    pub at: Option<ProvenanceId>,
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
            sections: Vec::new(),
            mirrored: false,
            even_and_odd: false,
            defaults: Defaults::default(),
            styles: Vec::new(),
            body: Vec::new(),
            metadata: Metadata::default(),
            direct: Vec::new(),
            omitted: Vec::new(),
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

    /// The paragraphs of the body, in order.
    pub fn paragraphs(&self) -> impl Iterator<Item = &Paragraph> {
        self.body.iter().map(|block| match block {
            Block::Paragraph(paragraph) => paragraph,
        })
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
            for style in std::iter::once(&paragraph.style).chain(drawing::boxed_styles(paragraph)) {
                if !used.contains(style) {
                    used.push(style.clone());
                }
            }
        }
        let styles = pkg.add_part(
            "/word/styles.xml",
            content_type::DOCX_STYLES,
            styles::write(&self.defaults, &self.language, &self.styles, &used),
        )?;
        pkg.relate(document, rel_type::STYLES, styles);
        let settings = pkg.add_part(
            "/word/settings.xml",
            content_type::DOCX_SETTINGS,
            settings(self.mirrored, self.even_and_odd),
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
        for omitted in &self.omitted {
            report.unsupported(&omitted.property, &omitted.element, omitted.at);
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
        let sections = &self.kept_sections()[..];
        let refs = sections::add_parts(pkg, document, sections, self.even_and_odd, log)?;
        // The section each block ends, but the last.
        let ends = |block: usize| {
            (1..sections.len())
                .find(|&s| sections[s].from == block + 1)
                .map(|s| s - 1)
        };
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
                ("xmlns:wps", drawing::WORD_SHAPE),
                ("xmlns:mc", drawing::COMPATIBILITY),
            ],
        );
        w.start("w:body", &[]);
        for (index, paragraph) in self.paragraphs().enumerate() {
            let index = index as u32;
            w.start("w:p", &[]);
            match ends(index as usize) {
                Some(section) => sections::write_ending_paragraph_props(
                    &mut w, paragraph, sections, section, &refs,
                ),
                None => body::write_paragraph_props(&mut w, paragraph),
            }
            for inline in &paragraph.content {
                match inline {
                    Inline::Run(run) => {
                        body::write_run(&mut w, &run.text, &run.format);
                        log.record(
                            DOCUMENT,
                            index,
                            Emitted::Run(run.text.clone()),
                            run.provenance,
                        );
                    }
                    Inline::Field(field) => {
                        fields::write_field(
                            &mut w,
                            &field.instruction,
                            &field.result,
                            &field.format,
                        );
                        log.record(
                            DOCUMENT,
                            index,
                            Emitted::Run(field.result.clone()),
                            field.provenance,
                        );
                    }
                    Inline::Picture(picture) => {
                        drawing_id += 1;
                        let parts = media.add(pkg, &picture.image)?;
                        let ids = parts.relate(pkg, document);
                        drawing::write_inline_picture(&mut w, picture, drawing_id, |w| {
                            write_blip(w, &ids)
                        });
                        log.record(
                            DOCUMENT,
                            index,
                            Emitted::Picture {
                                alt: picture.alt.clone(),
                            },
                            picture.provenance,
                        );
                    }
                    Inline::Anchored(anchored) => drawing::write_anchored(
                        &mut w,
                        anchored,
                        &mut drawing::Parts {
                            pkg,
                            part: document,
                            part_name: DOCUMENT,
                            media: &mut media,
                            log,
                            paragraph: index,
                            drawing_id: &mut drawing_id,
                        },
                    )?,
                }
            }
            w.end("w:p");
        }
        sections::write_section(&mut w, sections, sections.len() - 1, &refs);
        w.end("w:body");
        w.end("w:document");
        Ok(w.finish())
    }

    /// The sections that hold blocks: each other section starts at a block
    /// after the one before it starts, one that would hold none giving way
    /// to the next. One section of [`Docx::page`] where there are none.
    fn kept_sections(&self) -> Vec<Section> {
        let blocks = self.body.len();
        let mut kept: Vec<Section> = Vec::new();
        for section in &self.sections {
            match kept.last_mut() {
                None => kept.push(Section {
                    from: 0,
                    ..section.clone()
                }),
                // At the end of the body, a section holds nothing.
                Some(_) if section.from >= blocks => {}
                // The section before it holds nothing: it takes its place.
                Some(last) if section.from <= last.from => {
                    let first = last.from == 0;
                    let mut taken = Section {
                        from: last.from,
                        start: if first { last.start } else { section.start },
                        ..section.clone()
                    };
                    // The document's first page keeps its own header and
                    // footer.
                    if first && last.title_page {
                        taken.title_page = true;
                        taken.headers.first = std::mem::take(&mut last.headers.first);
                        taken.footers.first = std::mem::take(&mut last.footers.first);
                    }
                    *last = taken;
                }
                Some(_) => kept.push(section.clone()),
            }
        }
        if kept.is_empty() {
            kept.push(Section::new(self.page));
        }
        kept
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

/// `settings.xml`: mirrored margins and even headers where the document
/// has them, and Word 2013 and later compatibility, as the fixtures of
/// `tests/office` write it.
fn settings(mirrored: bool, even_and_odd: bool) -> Vec<u8> {
    let mut w = XmlWriter::new();
    w.start("w:settings", &[("xmlns:w", ns::WORDML)]);
    if mirrored {
        w.empty("w:mirrorMargins", &[]);
    }
    w.empty("w:defaultTabStop", &[("w:val", "720")]);
    if even_and_odd {
        w.empty("w:evenAndOddHeaders", &[]);
    }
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
