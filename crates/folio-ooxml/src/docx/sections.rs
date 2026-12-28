//! Sections (SPEC §11.2): page masters as Word sections. Each section has
//! the page size, orientation and margins of its master, says how it
//! starts (on the next page, or the next odd or even one), and names the
//! header and footer parts of its first, odd and even pages. The last
//! section's properties are the body's last `w:sectPr`; each other's end
//! the section's last paragraph.
//!
//! Word's sections hold what a master can say in Word, and nothing else:
//! a first page of other margins than the section's other pages, or pages
//! of the `blank` master that padding adds, are the caller's to report.

use std::collections::HashMap;

use crate::media::Media;
use crate::ns;
use crate::opc::{Error, Package, PartId, RelId, rel_type};
use crate::provenance::ProvenanceLog;
use crate::xml::XmlWriter;

use super::body::{Inline, Paragraph, write_paragraph_props, write_run};
use super::drawing::{self, Parts, write_anchored};
use super::fields::write_field;

/// A page size and margins, in twentieths of a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageSetup {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
    /// The top margin.
    pub top: u32,
    /// The right margin: the outer one where margins are mirrored
    /// ([`super::Docx::mirrored`]).
    pub right: u32,
    /// The bottom margin.
    pub bottom: u32,
    /// The left margin: the inner one where margins are mirrored.
    pub left: u32,
    /// How far the header stands from the page's top edge; never more
    /// than the top margin.
    pub header: u32,
    /// How far the footer stands from the page's bottom edge; never more
    /// than the bottom margin.
    pub footer: u32,
}

impl Default for PageSetup {
    /// A4 with one-inch margins, its header and footer half an inch from
    /// the edge.
    fn default() -> Self {
        Self {
            width: 11_906,
            height: 16_838,
            top: 1_440,
            right: 1_440,
            bottom: 1_440,
            left: 1_440,
            header: 708,
            footer: 708,
        }
    }
}

impl PageSetup {
    /// The width between the margins.
    pub fn text_width(&self) -> u32 {
        self.width.saturating_sub(self.left + self.right)
    }

    /// The height between the margins.
    pub fn text_height(&self) -> u32 {
        self.height.saturating_sub(self.top + self.bottom)
    }

    /// Whether its pages are wider than they are tall.
    pub fn landscape(&self) -> bool {
        self.width > self.height
    }
}

/// How a section starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SectionStart {
    /// On the next page.
    #[default]
    NextPage,
    /// On the next odd page, after a blank even one if need be.
    OddPage,
    /// On the next even page, after a blank odd one if need be.
    EvenPage,
    /// On the same page, below the section before (SPEC §13.2): Word
    /// balances the columns of the section before it.
    Continuous,
}

impl SectionStart {
    fn value(self) -> &'static str {
        match self {
            Self::NextPage => "nextPage",
            Self::OddPage => "oddPage",
            Self::EvenPage => "evenPage",
            Self::Continuous => "continuous",
        }
    }
}

/// The headers, or the footers, of a section: each the paragraphs it
/// holds, empty for one that shows nothing. They hold what the body's
/// paragraphs do, pictures and anchored drawings included (#1221), but for
/// footnotes, whose marks are text there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct HeaderFooter {
    /// Odd pages', and every page's where neither of the others is given.
    pub default: Vec<Paragraph>,
    /// The section's first page's ([`Section::title_page`]).
    pub first: Vec<Paragraph>,
    /// Even pages', where the document has even headers and footers of
    /// their own ([`super::Docx::even_and_odd`]).
    pub even: Vec<Paragraph>,
}

impl HeaderFooter {
    /// Whether every one of them shows nothing.
    pub fn is_empty(&self) -> bool {
        self.default.is_empty() && self.first.is_empty() && self.even.is_empty()
    }
}

/// The text columns of a section (`w:cols`, SPEC §13.2): equal columns
/// with a gap between each two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Columns {
    /// How many: 2 to 45, Word's greatest.
    pub count: u32,
    /// The gap between two columns, in twentieths of a point.
    pub space: u32,
    /// Whether a line stands in each gap (`w:sep`).
    pub separator: bool,
}

impl Columns {
    /// Writes its `w:cols`.
    fn write(&self, w: &mut XmlWriter) {
        let (count, space) = (self.count.clamp(2, 45).to_string(), self.space.to_string());
        let mut attrs = vec![("w:num", count.as_str()), ("w:space", space.as_str())];
        if self.separator {
            attrs.push(("w:sep", "1"));
        }
        w.empty("w:cols", &attrs);
    }
}

/// How Word writes page numbers (`ST_NumberFormat`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PageNumberFormat {
    /// 1, 2, 3.
    #[default]
    Decimal,
    /// i, ii, iii.
    LowerRoman,
    /// I, II, III.
    UpperRoman,
    /// a, b, c.
    LowerLetter,
    /// A, B, C.
    UpperLetter,
}

impl PageNumberFormat {
    fn value(self) -> &'static str {
        match self {
            Self::Decimal => "decimal",
            Self::LowerRoman => "lowerRoman",
            Self::UpperRoman => "upperRoman",
            Self::LowerLetter => "lowerLetter",
            Self::UpperLetter => "upperLetter",
        }
    }

    /// The switch that writes a field's count so, such as `NUMPAGES`'s,
    /// which does not follow the section's format; `None` for 1, 2, 3.
    pub fn switch(self) -> Option<&'static str> {
        match self {
            Self::Decimal => None,
            Self::LowerRoman => Some("\\* roman"),
            Self::UpperRoman => Some("\\* ROMAN"),
            Self::LowerLetter => Some("\\* alphabetic"),
            Self::UpperLetter => Some("\\* ALPHABETIC"),
        }
    }
}

/// How the pages of a section are numbered (`w:pgNumType`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct PageNumbering {
    /// How `PAGE` and the `PAGEREF` fields to its pages write them.
    pub format: PageNumberFormat,
    /// The number of its first page; `None` counts on from the section
    /// before it.
    pub start: Option<u32>,
}

impl PageNumbering {
    /// Writes its `w:pgNumType`, where it is not Word's default.
    fn write(self, w: &mut XmlWriter) {
        let start = self.start.map(|start| start.to_string());
        let mut attrs = Vec::new();
        if self.format != PageNumberFormat::Decimal {
            attrs.push(("w:fmt", self.format.value()));
        }
        if let Some(start) = &start {
            attrs.push(("w:start", start.as_str()));
        }
        if !attrs.is_empty() {
            w.empty("w:pgNumType", &attrs);
        }
    }
}

/// A section: a run of the body's blocks on the pages of one master.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Section {
    /// The index of its first block in the body. The first section starts
    /// at the first block, and each other where the one before it ends.
    pub from: usize,
    /// Its page.
    pub page: PageSetup,
    /// How it starts; the first section starts the document.
    pub start: SectionStart,
    /// Whether its first page has a header and footer of its own.
    pub title_page: bool,
    /// Its headers.
    pub headers: HeaderFooter,
    /// Its footers.
    pub footers: HeaderFooter,
    /// How Word numbers its footnotes ([`super::notes`]).
    pub footnotes: super::notes::NoteNumbering,
    /// How Word numbers its pages (D-881-1).
    pub numbering: PageNumbering,
    /// The pitch of its baseline grid (SPEC §7.3), in twentieths of a
    /// point: written as its document grid's (`w:docGrid w:linePitch`),
    /// without Word's snapping to it, which would round the lines of
    /// auto spacing (a table's cells, say) up to the grid where Folio
    /// does not. Exact line spacing and padding carry the grid.
    pub grid: Option<u32>,
    /// Its text columns, `None` for one column.
    pub columns: Option<Columns>,
    /// Whether a continuous section of one column stays where it holds no
    /// block, so that Word balances the columns of the section before it
    /// (SPEC §13.2).
    pub balances: bool,
    /// The heights of the lines of its headers and of its footers, in
    /// twentieths of a point, where drawings make them taller than their
    /// text (D-2058-2). They start so near the paper's edge that they end
    /// before the text, which Word otherwise moves, whichever margins the
    /// page takes from a template.
    pub furniture_lines: [Option<u32>; 2],
}

impl Section {
    /// A section of a page, with no header or footer.
    pub fn new(page: PageSetup) -> Self {
        Self {
            page,
            ..Self::default()
        }
    }
}

/// The content type of a header part.
const HEADER: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml";
/// The content type of a footer part.
const FOOTER: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml";
/// The relationship from the document to a header part.
const HEADER_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
/// The relationship from the document to a footer part.
const FOOTER_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";

/// The header and footer parts of each section, by kind: what its
/// `w:sectPr` names.
#[derive(Debug, Default)]
pub(crate) struct References {
    /// For each section, its references: (`header` or `footer`, `default`,
    /// `first` or `even`, the relationship's id).
    by_section: Vec<Vec<(&'static str, &'static str, RelId)>>,
}

/// Adds the header and footer parts the sections name, each part once
/// for each distinct content, related to `document`. With no header or
/// footer anywhere, it adds none, and the sections name none.
///
/// A section names every kind of header and footer the document uses
/// (its first page's only where it has one of its own, its even pages'
/// where the document has them), so that none inherits the section's
/// before it: one that shows nothing is a part with an empty paragraph.
///
/// The pictures of the parts are stored in `media` with the body's, each
/// part related to those it shows, and their drawings take the first
/// numbers of `drawing_id`, which are unique in the document.
pub(crate) fn add_parts(
    pkg: &mut Package,
    document: PartId,
    sections: &[Section],
    even_and_odd: bool,
    media: &mut Media,
    drawing_id: &mut u32,
    log: &mut ProvenanceLog,
) -> Result<References, Error> {
    let mut refs = References::default();
    if sections
        .iter()
        .all(|s| s.headers.is_empty() && s.footers.is_empty())
    {
        return Ok(refs);
    }
    let mut parts: HashMap<(&'static str, &Vec<Paragraph>), RelId> = HashMap::new();
    let mut count = [0u32; 2];
    for section in sections {
        let mut mine = Vec::new();
        for (tag, set) in [("header", &section.headers), ("footer", &section.footers)] {
            let mut kinds = vec![("default", &set.default)];
            if section.title_page {
                kinds.push(("first", &set.first));
            }
            if even_and_odd {
                kinds.push(("even", &set.even));
            }
            for (kind, paragraphs) in kinds {
                let id = match parts.get(&(tag, paragraphs)) {
                    Some(id) => id.clone(),
                    None => {
                        let header = tag == "header";
                        let n = &mut count[usize::from(!header)];
                        *n += 1;
                        let name = format!("/word/{tag}{n}.xml");
                        let (content_type, rel) = match header {
                            true => (HEADER, HEADER_REL),
                            false => (FOOTER, FOOTER_REL),
                        };
                        let part = pkg.add_part(&name, content_type, Vec::new())?;
                        let mut parts_of = Parts {
                            pkg,
                            part,
                            part_name: &name,
                            media,
                            log,
                            paragraph: 0,
                            drawing_id,
                        };
                        let xml = part_xml(tag, paragraphs, &mut parts_of)?;
                        pkg.set_data(part, xml);
                        let id = pkg.relate(document, rel, part);
                        parts.insert((tag, paragraphs), id.clone());
                        id
                    }
                };
                mine.push((tag, kind, id));
            }
        }
        refs.by_section.push(mine);
    }
    Ok(refs)
}

/// Whether a paragraph holds a drawing: a picture, a group of shapes or an
/// anchored one.
fn draws(paragraph: &Paragraph) -> bool {
    paragraph.content.iter().any(|inline| {
        matches!(
            inline,
            Inline::Picture(_)
                | Inline::FormattedPicture(..)
                | Inline::Drawing(_)
                | Inline::Anchored(_)
        )
    })
}

/// The content of a header (`w:hdr`) or footer (`w:ftr`) part of
/// paragraphs, an empty one where it has none. The images of its drawings
/// are related to the part itself (#1221).
fn part_xml(tag: &str, paragraphs: &[Paragraph], parts: &mut Parts<'_>) -> Result<Vec<u8>, Error> {
    let root = match tag {
        "header" => "w:hdr",
        _ => "w:ftr",
    };
    let mut w = XmlWriter::new();
    let mut namespaces = vec![("xmlns:w", ns::WORDML), ("xmlns:r", rel_type::NAMESPACE)];
    if paragraphs.iter().any(draws) {
        namespaces.extend([
            ("xmlns:wp", ns::WORD_DRAWING),
            ("xmlns:a", ns::DRAWINGML),
            ("xmlns:pic", ns::PICTURE),
            ("xmlns:wps", drawing::WORD_SHAPE),
            ("xmlns:mc", drawing::COMPATIBILITY),
        ]);
    }
    w.start(root, &namespaces);
    if paragraphs.is_empty() {
        w.empty("w:p", &[]);
    }
    for (index, paragraph) in paragraphs.iter().enumerate() {
        parts.paragraph = index as u32;
        w.start("w:p", &[]);
        write_paragraph_props(&mut w, paragraph);
        let alone = super::body::alone_on_lines(&paragraph.content);
        for (at, inline) in paragraph.content.iter().enumerate() {
            match inline {
                Inline::Run(run) => {
                    write_run(&mut w, &run.text, &run.format);
                    parts.run_logged(run.text.clone(), run.provenance);
                }
                Inline::Field(field) => {
                    write_field(&mut w, &field.instruction, &field.result, &field.format);
                    parts.run_logged(field.result.clone(), field.provenance);
                }
                Inline::Mark(mark) => super::fields::write_mark(&mut w, mark),
                Inline::Math(math) => {
                    if alone.contains(&at) {
                        super::body::write_beside(&mut w, math);
                    }
                    if let Some(text) = super::body::write_math(&mut w, math) {
                        parts.run_logged(text, math.provenance);
                    }
                }
                Inline::PositionTab(tab) => tab.write(&mut w),
                Inline::ClearBreak => super::body::write_clear_break(&mut w),
                // A footnote's mark: its text, as furniture holds no notes.
                Inline::Note(mark) => {
                    write_run(&mut w, &mark.text, &mark.format);
                    parts.run_logged(mark.text.clone(), mark.provenance);
                }
                Inline::Picture(picture) => parts.inline_picture(&mut w, picture, None)?,
                Inline::FormattedPicture(picture, format) => {
                    parts.inline_picture(&mut w, picture, Some(format))?
                }
                Inline::Drawing(drawing) => parts.inline_drawing(&mut w, drawing)?,
                Inline::Anchored(anchored) => write_anchored(&mut w, anchored, parts)?,
            }
        }
        w.end("w:p");
    }
    w.end(root);
    Ok(w.finish())
}

/// Writes the properties of section `index` of `sections`: its header
/// and footer references, how it starts, its page size, orientation and
/// margins, and whether its first page is its own.
pub(crate) fn write_section(
    w: &mut XmlWriter,
    sections: &[Section],
    index: usize,
    refs: &References,
) {
    let section = &sections[index];
    let page = &section.page;
    w.start("w:sectPr", &[]);
    for (tag, kind, id) in refs.by_section.get(index).into_iter().flatten() {
        let element = match *tag {
            "header" => "w:headerReference",
            _ => "w:footerReference",
        };
        w.empty(element, &[("w:type", kind), ("r:id", id.as_str())]);
    }
    // How Word numbers its footnotes (#110).
    section.footnotes.write_section(w);
    if index > 0 {
        w.empty("w:type", &[("w:val", section.start.value())]);
    }
    let (width, height) = (page.width.to_string(), page.height.to_string());
    let mut size = vec![("w:w", width.as_str()), ("w:h", height.as_str())];
    if page.landscape() {
        size.push(("w:orient", "landscape"));
    }
    w.empty("w:pgSz", &size);
    let from_edge = |distance: u32, margin: u32, line: Option<u32>| {
        let most = line.map_or(margin, |line| margin.saturating_sub(line) / 2);
        distance.min(most).to_string()
    };
    let [header_line, footer_line] = section.furniture_lines;
    let header = from_edge(page.header, page.top, header_line);
    let footer = from_edge(page.footer, page.bottom, footer_line);
    w.empty(
        "w:pgMar",
        &[
            ("w:top", &page.top.to_string()),
            ("w:right", &page.right.to_string()),
            ("w:bottom", &page.bottom.to_string()),
            ("w:left", &page.left.to_string()),
            ("w:header", &header),
            ("w:footer", &footer),
            ("w:gutter", "0"),
        ],
    );
    // `w:pgNumType` and `w:cols` stand after the margins, before
    // `w:titlePg`.
    section.numbering.write(w);
    if let Some(columns) = &section.columns {
        columns.write(w);
    }
    if section.title_page {
        w.empty("w:titlePg", &[]);
    }
    if let Some(pitch) = section.grid {
        w.empty("w:docGrid", &[("w:linePitch", &pitch.max(1).to_string())]);
    }
    w.end("w:sectPr");
}

/// Writes the `w:pPr` of a paragraph that ends section `index`: its style
/// and formatting, then the section's properties.
pub(crate) fn write_ending_paragraph_props(
    w: &mut XmlWriter,
    paragraph: &Paragraph,
    sections: &[Section],
    index: usize,
    refs: &References,
) {
    w.start("w:pPr", &[]);
    if paragraph.style != "Normal" {
        w.empty("w:pStyle", &[("w:val", &paragraph.style)]);
    }
    paragraph.format.write_inner(w);
    write_section(w, sections, index, refs);
    w.end("w:pPr");
}
