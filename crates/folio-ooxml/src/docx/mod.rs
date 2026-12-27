//! The DOCX writer (SPEC §11.2): a document of paragraphs of runs, inline
//! pictures and fields, in paragraph styles, with its defaults, theme,
//! lists, page and core properties.
//!
//! Word lays the document out itself: the writer says what the text is
//! and how it is styled, not where it stands. Each part of §11.2 has a
//! module of its own:
//!
//! - [`body`]: paragraphs, runs and the body's blocks; OMML math is to
//!   come there (#109);
//! - [`styles`]: `styles.xml`, `docDefaults` and the formatting of runs,
//!   paragraphs and styles (the style mapping of #106 groups paragraphs
//!   into styles);
//! - [`numbering`]: `numbering.xml`: multi-level lists, their instances
//!   with start overrides, and the references paragraphs and styles make
//!   to them (#107);
//! - [`fields`]: complex fields with cached results, and the instructions
//!   of `SEQ` and `STYLEREF` numbers (#107); references and contents are
//!   to come (#108);
//! - [`sections`]: sections, each a page master's page, and their header
//!   and footer parts (SPEC §7.1);
//! - [`tables`]: tables (#981);
//! - [`drawing`]: pictures in the line, and anchored drawings for floats;
//! - [`notes`]: footnotes in their own part, their references and how
//!   Word numbers them (#110); margin notes are anchored text boxes;
//! - [`comments`]: Word comments, with their replies and whether each is
//!   resolved (SPEC §12.5, #173);
//! - [`templates`]: nothing of its own: the export of render templates
//!   (#983) is written with [`tables`] and paragraph frames;
//! - [`dotx`]: Word templates (`docx-template`, #111): a document written
//!   on a school's `.dotx`, and the mapping report.

pub mod body;
pub mod comments;
pub mod dotx;
pub mod drawing;
pub mod fields;
pub mod notes;
pub mod numbering;
pub mod sections;
pub mod styles;
pub mod tables;
pub mod templates;

pub use body::{Block, Inline, Paragraph, Run};
pub use comments::{Comment, CommentRun};
pub use dotx::{DocxTemplate, Dotx, DotxError, read_dotx};
pub use fields::{Field, Mark};
pub use notes::{Footnote, NoteFormat, NoteMark, NoteNumbering, NoteSeparator, Restart};
pub use numbering::{
    AbstractList, Instance, Level, NumFormat, NumRef, Numbering, Suffix, paragraphs_mut,
};
pub use sections::{
    Columns, HeaderFooter, PageNumberFormat, PageNumbering, PageSetup, Section, SectionStart,
};
pub use styles::{
    Align, Border, BuiltinStyle, Color, Defaults, FontRef, FrameSide, HeaderStops, LineHeight,
    ParagraphBorders, ParagraphFormat, ParagraphStyle, Rule, RunFormat, VertAlign,
};
pub use tables::{Cell, CellAlign, Row, RowMerge, Table, TableStyle, TableWidth};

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
    /// Its table styles, which its tables name.
    pub table_styles: Vec<TableStyle>,
    /// Whether Word hyphenates its text (`w:autoHyphenation`), the
    /// paragraphs Folio does not hyphenate saying so
    /// ([`ParagraphFormat::hyphenate`]).
    pub hyphenate: bool,
    /// The body.
    pub body: Vec<Block>,
    /// Its lists, which its paragraphs and styles name (SPEC §11.2).
    pub numbering: Numbering,
    /// The core properties' title and subject.
    pub metadata: Metadata,
    /// What the caller had to format directly, for the export report
    /// (SPEC §11.2).
    pub direct: Vec<Direct>,
    /// What the caller left out because Word cannot express it, for the
    /// export report.
    pub omitted: Vec<Omitted>,
    /// The drawings written as pictures where shapes were asked for, for
    /// the export report.
    pub pictures: Vec<crate::shapes::Fallback>,
    /// The decorated blocks whose frames are placed from Folio's pages,
    /// each its element and where it was met, for the export report
    /// ([`crate::report::ReportItem::FromPages`]).
    pub from_pages: Vec<(String, ProvenanceId)>,
    /// The blocks written a paragraph for each of their lines, by element
    /// ([`crate::report::ReportItem::FixedLines`]).
    pub fixed_lines: Vec<(String, ProvenanceId)>,
    /// The Word template the document is written on (SPEC §11.2,
    /// `docx-template`), if any.
    pub template: Option<DocxTemplate>,
    /// The families the text uses, with the faces embedded for them
    /// (SPEC §2.5; [`crate::fonts`]).
    pub fonts: Vec<crate::fonts::OfficeFont>,
    /// Its footnotes, which marks in the body refer to by index (#110).
    pub footnotes: Vec<Footnote>,
    /// How Word numbers its footnotes, for the whole document; each
    /// section says it again ([`Section::footnotes`]).
    pub footnote_numbering: NoteNumbering,
    /// The line above the footnotes of a page.
    pub footnote_separator: NoteSeparator,
    /// Its comments, which marks in the body place by id (SPEC §12.5),
    /// replies after the comments they reply to.
    pub comments: Vec<Comment>,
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
            table_styles: Vec::new(),
            hyphenate: false,
            body: Vec::new(),
            numbering: Numbering::default(),
            metadata: Metadata::default(),
            direct: Vec::new(),
            omitted: Vec::new(),
            pictures: Vec::new(),
            from_pages: Vec::new(),
            fixed_lines: Vec::new(),
            template: None,
            fonts: Vec::new(),
            footnotes: Vec::new(),
            footnote_numbering: NoteNumbering::default(),
            footnote_separator: NoteSeparator::default(),
            comments: Vec::new(),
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

    /// The paragraphs of the body, in order, those of tables' cells and
    /// of anchored text boxes included, then those of the footnotes.
    pub fn paragraphs(&self) -> impl Iterator<Item = &Paragraph> {
        body::paragraphs(&self.body).into_iter().chain(
            self.footnotes
                .iter()
                .flat_map(|n| body::paragraphs(&n.blocks)),
        )
    }

    /// Writes the document: on its template, where it has one.
    pub fn write(&self, options: &ZipOptions) -> Result<Written, Error> {
        match &self.template {
            Some(template) => {
                let (docx, placed, report) = dotx::prepare(self, template);
                docx.write_package(options, Some((template, &placed)), report)
            }
            None => self.write_package(options, None, ExportReport::new()),
        }
    }

    /// Writes the package, on a template whose styles are placed so, with
    /// the report so far.
    fn write_package(
        &self,
        options: &ZipOptions,
        template: Option<(&DocxTemplate, &dotx::Placed)>,
        mut report: ExportReport,
    ) -> Result<Written, Error> {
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
        // The styles of paragraphs that name a list themselves, or that Enter
        // repeats.
        let mut listed: Vec<String> = Vec::new();
        for paragraph in self.paragraphs() {
            if !used.contains(&paragraph.style) {
                used.push(paragraph.style.clone());
            }
            if (paragraph.format.numbering.is_some() || paragraph.stays)
                && !listed.contains(&paragraph.style)
            {
                listed.push(paragraph.style.clone());
            }
        }
        let on_template = template.and_then(|(template, placed)| {
            dotx::styles_xml(template, placed, &self.language, &listed)
        });
        if template.is_none() {
            dotx::report_own(self, &used, &mut report);
        }
        let styles_xml = match on_template {
            Some(xml) => xml,
            None => {
                // A template without styles: the document's own.
                let (own, tables) = match template {
                    Some((_, placed)) => (placed.styles(), placed.table_styles()),
                    None => (&self.styles[..], &self.table_styles[..]),
                };
                styles::write(&self.defaults, &self.language, own, &used, &listed, tables)
            }
        };
        let styles = pkg.add_part("/word/styles.xml", content_type::DOCX_STYLES, styles_xml)?;
        pkg.relate(document, rel_type::STYLES, styles);
        let settings = pkg.add_part(
            "/word/settings.xml",
            content_type::DOCX_SETTINGS,
            settings(
                self.mirrored,
                self.hyphenate,
                self.even_and_odd,
                &self.fonts,
                (!self.footnotes.is_empty()).then_some(&self.footnote_numbering),
                match template {
                    Some((_, placed)) => placed.default_table(),
                    None => self
                        .table_styles
                        .iter()
                        .find(|s| s.default)
                        .map(|s| s.id.as_str()),
                },
            ),
        )?;
        pkg.relate(document, rel_type::SETTINGS, settings);
        let mut copied = dotx::Copied::default();
        match template {
            Some((template, _)) => {
                dotx::add_theme(&mut pkg, document, template, &self.theme, &mut copied)?;
                dotx::add_numbering(&mut pkg, document, template, &self.numbering, &mut copied)?;
            }
            None => {
                let theme = pkg.add_part(
                    "/word/theme/theme1.xml",
                    content_type::THEME,
                    self.theme.to_xml(),
                )?;
                pkg.relate(document, rel_type::THEME, theme);
                if !self.numbering.is_empty() {
                    let id = pkg.add_part(
                        "/word/numbering.xml",
                        dotx::NUMBERING,
                        self.numbering.to_xml(),
                    )?;
                    pkg.relate(document, dotx::NUMBERING_REL, id);
                }
            }
        }

        let mut log = ProvenanceLog::new();
        let template = template.map(|(t, _)| t);
        let body = self.document(&mut pkg, document, &mut log, template, &mut copied)?;
        pkg.set_data(document, body);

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
        for fallback in &self.pictures {
            report.picture(
                &fallback.element,
                &fallback.uncovered.reason,
                Some(fallback.uncovered.provenance),
            );
        }
        for (element, at) in &self.from_pages {
            report.from_pages(element, Some(*at));
        }
        for (element, at) in &self.fixed_lines {
            report.fixed_lines(element, Some(*at));
        }
        crate::fonts::add_docx(&mut pkg, document, &self.fonts)?;
        crate::fonts::report(&self.fonts, &mut report);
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
        template: Option<&DocxTemplate>,
        copied: &mut dotx::Copied,
    ) -> Result<Vec<u8>, Error> {
        let sections = &self.kept_sections()[..];
        let mut media = Media::new("/word/media");
        let mut drawing_id = 0u32;
        let refs = sections::add_parts(
            pkg,
            document,
            sections,
            self.even_and_odd,
            &mut media,
            &mut drawing_id,
            log,
        )?;
        // The template's headers and footers, where the sections have none.
        let furniture = match template {
            Some(template) => {
                let even_and_odd = self.even_and_odd;
                dotx::add_furniture(pkg, document, template, sections, even_and_odd, copied)?
            }
            None => Vec::new(),
        };
        // The section each block ends, but the last.
        let ends = |block: usize| {
            (1..sections.len())
                .find(|&s| sections[s].from == block + 1)
                .map(|s| s - 1)
        };
        // The empty section after each block, if any.
        let empty = |block: usize| {
            (1..sections.len() - 1)
                .find(|&s| sections[s].from == block + 1 && sections[s + 1].from == block + 1)
        };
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
                ends: &ends,
                empty: &empty,
                section: &|w, index| dotx::write_section(w, sections, index, &refs, &furniture),
                ending: &|w, paragraph, section| {
                    dotx::write_ending_paragraph_props(
                        w, paragraph, sections, section, &refs, &furniture,
                    )
                },
            },
        )?;
        // A last section that ends a set of columns holds an empty
        // paragraph, a twentieth of a point tall ([`Docx::kept_sections`]).
        if sections.len() > 1 && sections[sections.len() - 1].from >= self.body.len() {
            body::write_empty_paragraph(&mut w, |_| {});
        }
        dotx::write_section(&mut w, sections, sections.len() - 1, &refs, &furniture);
        w.end("w:body");
        w.end("w:document");
        // The footnotes, their pictures stored with the body's (#110).
        notes::add_part(
            pkg,
            document,
            &self.footnotes,
            &self.footnote_separator,
            &mut media,
            &mut drawing_id,
            log,
        )?;
        comments::add_part(pkg, document, &self.comments, log)?;
        Ok(w.finish())
    }

    /// The sections that hold blocks: each other section starts at a block
    /// after the one before it starts, one that would hold none giving way
    /// to the next, unless it is there to balance a set of columns before
    /// a section on a new page ([`Section::balances`]), when it holds an
    /// empty paragraph. One section of [`Docx::page`] where there are none.
    pub fn kept_sections(&self) -> Vec<Section> {
        let blocks = self.body.len();
        let mut kept: Vec<Section> = Vec::new();
        for section in &self.sections {
            let ends_columns = matches!(kept.as_slice(), [.., set, last]
                if last.balances && last.columns.is_none() && set.columns.is_some());
            match kept.last_mut() {
                None => kept.push(Section {
                    from: 0,
                    ..section.clone()
                }),
                // At the end of the body, a section holds nothing, but
                // for one that ends a set of columns there, so that Word
                // balances them (SPEC §13.2): it holds an empty paragraph.
                Some(last) if section.from >= blocks => {
                    if section.start == SectionStart::Continuous
                        && last.columns.is_some()
                        && last.from < blocks
                    {
                        kept.push(Section {
                            from: blocks,
                            ..section.clone()
                        });
                    }
                }
                // Nor does one that ends a set of columns before a section
                // on a new page, for the same reason.
                Some(last)
                    if section.from <= last.from
                        && section.start != SectionStart::Continuous
                        && ends_columns =>
                {
                    kept.push(section.clone());
                }
                // The section before it holds nothing: it takes its place.
                Some(last) if section.from <= last.from => {
                    let first = last.from == 0;
                    let mut taken = Section {
                        from: last.from,
                        start: if first { last.start } else { section.start },
                        ..section.clone()
                    };
                    // Its pages start at the number the empty one's did.
                    if taken.numbering.start.is_none()
                        && taken.numbering.format == last.numbering.format
                    {
                        taken.numbering.start = last.numbering.start;
                    }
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

/// `settings.xml`: mirrored margins, even headers and how footnotes are
/// numbered where the document has them, Word's
/// automatic hyphenation where the text hyphenates, the
/// document's default table style, which Word's Insert Table gives a new
/// table (`w:defaultTableStyle`), and Word 2013 and later compatibility,
/// as the fixtures of `tests/office` write it, with justified lines that
/// end in a line break left unspread (`w:doNotExpandShiftReturn`), as
/// Folio's layout sets them (SPEC §11.2).
fn settings(
    mirrored: bool,
    hyphenate: bool,
    even_and_odd: bool,
    fonts: &[crate::fonts::OfficeFont],
    footnotes: Option<&NoteNumbering>,
    default_table: Option<&str>,
) -> Vec<u8> {
    let mut w = XmlWriter::new();
    w.start("w:settings", &[("xmlns:w", ns::WORDML)]);
    crate::fonts::docx_settings(&mut w, fonts);
    if mirrored {
        w.empty("w:mirrorMargins", &[]);
    }
    w.empty("w:defaultTabStop", &[("w:val", "720")]);
    if hyphenate {
        w.empty("w:autoHyphenation", &[]);
    }
    // The schema puts it between `w:defaultTabStop` and
    // `w:evenAndOddHeaders`.
    if let Some(id) = default_table {
        w.empty("w:defaultTableStyle", &[("w:val", id)]);
    }
    if even_and_odd {
        w.empty("w:evenAndOddHeaders", &[]);
    }
    w.empty("w:characterSpacingControl", &[("w:val", "doNotCompress")]);
    // No `w:updateFields`: Word updates every field on opening before it
    // has paginated, so that page references read page 1 (#1103). Only
    // the `TOC` fields are flagged for an update (`w:dirty`).
    if let Some(numbering) = footnotes {
        numbering.write_settings(&mut w);
    }
    w.start("w:compat", &[]);
    // A justified line that ends in a line break is not spread across
    // the line, as in Folio's layout (§7.2); the schema puts the flag
    // before every `w:compatSetting`.
    w.empty("w:doNotExpandShiftReturn", &[]);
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
