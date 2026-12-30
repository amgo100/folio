//! The body of `document.xml`: blocks of paragraphs, and the runs,
//! pictures and fields that paragraphs hold.

use crate::content::segments;
use crate::provenance::ProvenanceId;
use crate::xml::XmlWriter;

use super::drawing::Anchored;
use super::fields::Field;
use super::styles::{BuiltinStyle, FontRef, ParagraphFormat, RunFormat};
use super::tables::{RowMerge, Table};
use crate::content::Picture;
use crate::media::{Media, write_blip};
use crate::omml::{Enlarge, RunLook, RunSize};
pub use crate::omml::{Math, PositionTab};
use crate::opc::{Error, Package, PartId};
use crate::provenance::{Emitted, ProvenanceLog};

/// A block of the body, or of a table's cell. The other blocks of §11.2
/// join it as they are written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Block {
    /// A paragraph.
    Paragraph(Paragraph),
    /// A table.
    Table(Table),
}

/// The paragraphs of blocks, in order, those of tables' cells and of the
/// text boxes anchored in them included.
pub(crate) fn paragraphs(blocks: &[Block]) -> Vec<&Paragraph> {
    fn walk<'a>(blocks: &'a [Block], out: &mut Vec<&'a Paragraph>) {
        for block in blocks {
            match block {
                Block::Paragraph(paragraph) => {
                    out.push(paragraph);
                    for inline in &paragraph.content {
                        if let Inline::Anchored(anchored) = inline
                            && let super::drawing::Floated::TextBox(boxed) = &anchored.content
                        {
                            walk(boxed, out);
                        }
                    }
                }
                Block::Table(table) => {
                    for row in &table.rows {
                        for cell in &row.cells {
                            if cell.merge != RowMerge::Continue {
                                walk(&cell.content, out);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(blocks, &mut out);
    out
}

/// What writing the body's blocks into `document.xml` keeps track of.
pub(crate) struct Out<'a> {
    /// The package, which pictures are added to.
    pub(crate) pkg: &'a mut Package,
    /// The document part.
    pub(crate) document: PartId,
    /// The part's name, for the provenance log.
    pub(crate) part: &'a str,
    /// The pictures' media.
    pub(crate) media: &'a mut Media,
    /// The last drawing's id.
    pub(crate) drawing_id: &'a mut u32,
    /// The provenance log.
    pub(crate) log: &'a mut ProvenanceLog,
    /// The index of the next paragraph, counted in document order through
    /// tables' cells.
    pub(crate) paragraph: u32,
    /// The section that each block of the body ends, but the last
    /// section, by the block's index.
    pub(crate) ends: &'a dyn Fn(usize) -> Option<usize>,
    /// The empty section after each block of the body, if any
    /// ([`super::Docx::kept_sections`]).
    pub(crate) empty: &'a dyn Fn(usize) -> Option<usize>,
    /// Writes the properties of a section.
    pub(crate) section: &'a dyn Fn(&mut XmlWriter, usize),
    /// Writes the properties of a paragraph that ends a section.
    pub(crate) ending: &'a dyn Fn(&mut XmlWriter, &Paragraph, usize),
}

/// Writes the body's blocks: paragraphs, the last of a section with the
/// section's properties, and tables with the blocks of their cells. A
/// section, or the body, that ends with a table ends with an empty
/// paragraph after it, as Word keeps one.
pub(crate) fn write_blocks(
    w: &mut XmlWriter,
    blocks: &[Block],
    out: &mut Out<'_>,
) -> Result<(), Error> {
    for (index, block) in blocks.iter().enumerate() {
        let ends = (out.ends)(index);
        match block {
            Block::Paragraph(paragraph) => write_paragraph(w, paragraph, ends, out)?,
            Block::Table(_) => {
                write_block(w, block, out)?;
                if ends.is_some() || index + 1 == blocks.len() {
                    write_paragraph(w, &Paragraph::default(), ends, out)?;
                }
            }
        }
        if let Some(section) = (out.empty)(index) {
            write_empty_paragraph(w, |w| (out.section)(w, section));
            out.paragraph += 1;
        }
    }
    Ok(())
}

/// Writes a block of a table's cell.
fn write_block(w: &mut XmlWriter, block: &Block, out: &mut Out<'_>) -> Result<(), Error> {
    match block {
        Block::Paragraph(paragraph) => write_paragraph(w, paragraph, None, out),
        Block::Table(table) => table.write(w, &mut |w, block| write_block(w, block, out)),
    }
}

/// Writes a paragraph, with the properties of the section it ends if
/// any, and records what it holds in the provenance log.
fn write_paragraph(
    w: &mut XmlWriter,
    paragraph: &Paragraph,
    ends: Option<usize>,
    out: &mut Out<'_>,
) -> Result<(), Error> {
    let index = out.paragraph;
    out.paragraph += 1;
    w.start("w:p", &[]);
    match ends {
        Some(section) => (out.ending)(w, paragraph, section),
        None => write_paragraph_props(w, paragraph),
    }
    let alone = alone_on_lines(&paragraph.content);
    for (at, inline) in paragraph.content.iter().enumerate() {
        match inline {
            Inline::Run(run) => {
                write_run(w, &run.text, &run.format);
                out.log.record(
                    out.part,
                    index,
                    Emitted::Run(run.text.clone()),
                    run.provenance,
                );
            }
            Inline::Field(field) => {
                super::fields::write_field(w, &field.instruction, &field.result, &field.format);
                out.log.record(
                    out.part,
                    index,
                    Emitted::Run(field.result.clone()),
                    field.provenance,
                );
            }
            Inline::Mark(mark) => super::fields::write_mark(w, mark),
            Inline::Picture(picture) | Inline::FormattedPicture(picture, _) => {
                let format = match inline {
                    Inline::FormattedPicture(_, format) => Some(format),
                    _ => None,
                };
                *out.drawing_id += 1;
                let parts = out.media.add(out.pkg, &picture.image)?;
                let ids = parts.relate(out.pkg, out.document);
                let link = picture.link.as_ref().map(|address| {
                    let kind = crate::opc::rel_type::HYPERLINK;
                    out.pkg.relate_external(out.document, kind, address)
                });
                let of = (*out.drawing_id, link.as_ref());
                super::drawing::write_inline_picture(w, picture, format, of, |w| {
                    write_blip(w, &ids)
                });
                out.log.record(
                    out.part,
                    index,
                    Emitted::Picture {
                        alt: picture.alt.clone(),
                    },
                    picture.provenance,
                );
            }
            Inline::Note(mark) => {
                mark.write(w);
                out.log.record(
                    out.part,
                    index,
                    Emitted::Run(mark.text.clone()),
                    mark.provenance,
                );
            }
            Inline::Math(math) => {
                if alone.contains(&at) {
                    write_beside(w, math);
                }
                if let Some(text) = write_math(w, math) {
                    out.log
                        .record(out.part, index, Emitted::Run(text), math.provenance);
                }
            }
            Inline::PositionTab(tab) => tab.write(w),
            Inline::ClearBreak => write_clear_break(w),
            Inline::Drawing(drawing) => super::drawing::Parts {
                pkg: out.pkg,
                part: out.document,
                part_name: out.part,
                media: out.media,
                log: out.log,
                paragraph: index,
                drawing_id: out.drawing_id,
            }
            .inline_drawing(w, drawing)?,
            Inline::Anchored(anchored) => super::drawing::write_anchored(
                w,
                anchored,
                &mut super::drawing::Parts {
                    pkg: out.pkg,
                    part: out.document,
                    part_name: out.part,
                    media: out.media,
                    log: out.log,
                    paragraph: index,
                    drawing_id: out.drawing_id,
                },
            )?,
        }
    }
    w.end("w:p");
    Ok(())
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
    /// A picture in the line in a run of a format: the shading of an
    /// inline box around it, such as an icon's on a tag (SPEC §7.2,
    /// #1642).
    FormattedPicture(Picture, RunFormat),
    /// A drawing in the line as editable shapes (SPEC §9.4).
    Drawing(Box<super::drawing::InlineDrawing>),
    /// A drawing anchored at the paragraph: a float (SPEC §11.2).
    Anchored(Box<Anchored>),
    /// A field, with its result as Folio computed it.
    Field(Field),
    /// A bookmark's start or end, or where a field begins or ends around
    /// the content between (#108).
    Mark(super::fields::Mark),
    /// A footnote's mark: its reference in the text, or the mark that
    /// starts the note (SPEC §11.2, [`super::notes`]).
    Note(super::notes::NoteMark),
    /// A formula as Office Math, editable in Word's equation editor
    /// (SPEC §8.3): an `m:oMathPara` where it is the paragraph's, else an
    /// `m:oMath` in the line.
    Math(MathRun),
    /// A tab to a place of the text's width, whatever the paragraph's tab
    /// stops (`w:ptab`). Not written around a numbered display, which
    /// Word would then set inline: its number is in its equation (SPEC
    /// §8.3, #1071).
    PositionTab(PositionTab),
    /// A break after which the text starts on the first line clear of
    /// anchored drawings wrapped beside it (`w:br w:type="textWrapping"
    /// w:clear="all"`): a block that Folio clears below a `wrap` float
    /// starts with one (SPEC §7.7, §11.2).
    ClearBreak,
}

/// Writes an empty paragraph with no space around it, a twentieth of a
/// point tall, which only holds the empty section after a set of columns
/// (SPEC §13.2), whose properties `section` writes where it is not the
/// document's last.
pub(crate) fn write_empty_paragraph(w: &mut XmlWriter, section: impl FnOnce(&mut XmlWriter)) {
    w.start("w:p", &[]);
    w.start("w:pPr", &[]);
    w.empty(
        "w:spacing",
        &[
            ("w:before", "0"),
            ("w:after", "0"),
            ("w:line", "20"),
            ("w:lineRule", "exact"),
        ],
    );
    w.start("w:rPr", &[]);
    w.empty("w:sz", &[("w:val", "2")]);
    w.end("w:rPr");
    section(w);
    w.end("w:pPr");
    w.end("w:p");
}

/// Writes a break that clears anchored drawings ([`Inline::ClearBreak`]).
pub(crate) fn write_clear_break(w: &mut XmlWriter) {
    w.start("w:r", &[]);
    w.empty("w:br", &[("w:type", "textWrapping"), ("w:clear", "all")]);
    w.end("w:r");
}

/// A formula and the format of its runs beyond its paragraph's style: the
/// direct formatting and character style of the text it stands in, so that
/// it takes the text's colour, size and weight.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MathRun {
    /// The formula.
    pub math: Math,
    /// What its runs' format says beyond the paragraph's style. Its font,
    /// italic and vertical alignment are the math's own: Cambria Math, and
    /// the formula's letters and scripts as OMML sets them.
    pub format: RunFormat,
    /// The equation numbers of a display's lines, by line, where it is
    /// numbered line by line in one paragraph: each set flush right after
    /// a `#` in its line's row, with its line's bookmark around it where
    /// it has one ([`crate::omml::write_numbered`]).
    pub numbers: Vec<Option<crate::omml::LineNumber>>,
}

impl MathRun {
    /// A formula in its paragraph's style.
    pub fn new(math: Math) -> Self {
        Self {
            math,
            format: RunFormat::default(),
            numbers: Vec::new(),
        }
    }
}

impl From<Math> for MathRun {
    fn from(math: Math) -> Self {
        Self::new(math)
    }
}

impl std::ops::Deref for MathRun {
    type Target = Math;

    fn deref(&self) -> &Math {
        &self.math
    }
}

impl std::ops::DerefMut for MathRun {
    fn deref_mut(&mut self) -> &mut Math {
        &mut self.math
    }
}

/// Writes a formula as Office Math, its runs in Cambria Math, which Word
/// sets equations in, with the rest of their format as the text around
/// them has it, and returns the text of its runs; nothing where it is too
/// large ([`crate::omml::fits`]).
pub(crate) fn write_math(w: &mut XmlWriter, math: &MathRun) -> Option<String> {
    let format = RunFormat {
        font: Some(FontRef::Family(MATH_FONT.into())),
        italic: None,
        vert: None,
        ..math.format.clone()
    };
    // Its weight is the formula's own, which bold text around it does not
    // change (D-2056-1).
    let format = |look: RunLook| RunFormat {
        bold: match math.math.bold {
            true => Some(look.bold),
            false => format.bold.map(|_| look.bold),
        },
        ..format.clone()
    };
    // The larger parts of an inline formula in display style have a size
    // of their own, which stays when the text's style changes (D-1333-3).
    let base = match math.math.enlarge {
        Some(Enlarge::Word(size)) => math.format.size.or(Some(size)),
        _ => None,
    };
    crate::omml::write_numbered(
        w,
        &math.math,
        &math.numbers,
        &|w, look| match (look.size, base) {
            (RunSize::Text, _) | (_, None) => format(look).write(w, None),
            (size, Some(base)) => RunFormat {
                // The largest type Word has: 1638pt.
                size: Some(size.of(base).min(3276)),
                ..format(look)
            }
            .write(w, None),
        },
    )
}

/// Where in a paragraph's content each line starts that holds inline
/// formulas and nothing else: the place of its first formula. Word sets
/// such a formula as a display, at full size and centred, whatever the
/// paragraph's alignment (measured, #1892). A line here ends at a line
/// break or with the paragraph; what is anchored at the paragraph,
/// bookmarks and comments are not on the line.
pub(crate) fn alone_on_lines(content: &[Inline]) -> Vec<usize> {
    let mut alone = Vec::new();
    // The first formula of the line, and whether it holds anything else.
    let (mut first, mut other) = (None, false);
    for (at, inline) in content.iter().enumerate() {
        match inline {
            Inline::Math(math) if !math.paragraph && !math.display => {
                first = first.or(Some(at));
            }
            Inline::Run(run) => {
                for (i, line) in run.text.split('\n').enumerate() {
                    if i > 0 {
                        alone.extend(first.take().filter(|_| !other));
                        other = false;
                    }
                    other |= !line.is_empty();
                }
            }
            Inline::ClearBreak => {
                alone.extend(first.take().filter(|_| !other));
                other = false;
            }
            Inline::Field(field) => other |= !field.result.is_empty(),
            Inline::Mark(_) | Inline::Anchored(_) => {}
            Inline::Math(_)
            | Inline::Picture(_)
            | Inline::FormattedPicture(..)
            | Inline::Drawing(_)
            | Inline::Note(_)
            | Inline::PositionTab(_) => other = true,
        }
    }
    alone.extend(first.filter(|_| !other));
    alone
}

/// Writes the zero-width space beside a formula that is alone on its line
/// ([`alone_on_lines`]): text that shows nothing, which keeps the formula
/// inline in Word (SPEC §8.3, D-1892-1). It is in the format of the text
/// the formula stands in, less what would show.
pub(crate) fn write_beside(w: &mut XmlWriter, math: &MathRun) {
    let format = RunFormat {
        shading: None,
        border: None,
        tracking: None,
        vert: None,
        ..math.format.clone()
    };
    write_run(w, "\u{200B}", &format);
}

/// The font Word sets equations in.
const MATH_FONT: &str = "Cambria Math";

/// A paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Paragraph {
    /// The id of its style.
    pub style: String,
    /// What its formatting says beyond its style: direct formatting.
    pub format: ParagraphFormat,
    /// Its content.
    pub content: Vec<Inline>,
    /// Whether the next paragraph goes on after it on its line: its mark
    /// is hidden as Word's style separator hides it (`w:vanish` with
    /// `w:specVanish`), so that a run-in heading keeps its style and its
    /// place in the outline (SPEC §11.2, D-1643-2).
    pub run_in: bool,
    /// Whether Enter at its end gives another paragraph like it, in its
    /// style, not in `Normal`, and with the direct formatting its text
    /// shares on its mark, as in a template's header, whose text has its own
    /// colour and may be bold.
    pub stays: bool,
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
            run_in: false,
            stays: false,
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
    let mark = match paragraph.stays && !paragraph.run_in {
        true => shared_format(&paragraph.content),
        // A list's number stands as high as text that is all raised.
        false => RunFormat {
            position: shared_format(&paragraph.content).position,
            ..RunFormat::default()
        },
    };
    if !styled && paragraph.format.is_empty() && !paragraph.run_in && mark.is_empty() {
        return;
    }
    w.start("w:pPr", &[]);
    if styled {
        w.empty("w:pStyle", &[("w:val", &paragraph.style)]);
    }
    paragraph.format.write_inner(w);
    if paragraph.run_in {
        w.start("w:rPr", &[]);
        w.empty("w:vanish", &[]);
        w.empty("w:specVanish", &[]);
        w.end("w:rPr");
    }
    mark.write(w, None);
    w.end("w:pPr");
}

/// What the direct formatting of all the text of `content` has in common,
/// which a paragraph's mark gives the text typed after Enter. Raised text and
/// an inline box are a passage's own.
fn shared_format(content: &[Inline]) -> RunFormat {
    let mut formats = content.iter().filter_map(|inline| match inline {
        Inline::Run(run) => Some(&run.format),
        Inline::Field(field) => Some(&field.format),
        _ => None,
    });
    let Some(first) = formats.next() else {
        return RunFormat::default();
    };
    RunFormat {
        vert: None,
        shading: None,
        border: None,
        ..formats.fold(first.clone(), |shared, format| shared.common(format))
    }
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
