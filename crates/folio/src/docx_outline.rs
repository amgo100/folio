//! The DOCX outline of a variant (SPEC §12.4, "Variants and targets",
//! #153): each paragraph of the Word document a DOCX build writes, in
//! order, with the Word style it receives and the place in the sources
//! its text comes from, so that an editor shows what Word will make of the
//! document beside the pages.
//!
//! The outline is read from the document the DOCX target's Emit stage
//! makes and the file the writer writes from it, so it follows the style
//! mapping of SPEC §11.2 exactly: a paragraph's style is the one its
//! `w:pStyle` names in the file, by the name the file's `styles.xml` gives
//! it, as Word shows it. On a Word template (`docx-template`), a style the
//! template already has is the template's, under its id
//! ([`OutlineStyle::reused`]), and a style of Folio's own whose id or name
//! the template takes has the fresh one the writer gives it.

use std::collections::HashMap;
use std::ops::Range;

use ecow::EcoString;
use folio_component::Name;
use folio_core::project::Target;
use folio_ooxml::docx::{Block, BuiltinStyle, Inline, Paragraph};
use folio_ooxml::report::{ReportItem, ReportStyleKind, StyleOrigin};

use crate::diag::locate;
use crate::{BuildKey, Failed, World, pipeline, stage};

/// A paragraph of the outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineParagraph {
    /// The id of its style in the written file, which its `w:pStyle`
    /// names (`Heading1`, `Question2`, a template's `Kop1`), an index into
    /// [`DocxOutline::styles`] by id.
    pub style: EcoString,
    /// Its text: its runs' and fields' results, without what Word
    /// numbers itself (list numbers) or draws (formulas, pictures).
    pub text: String,
    /// How deeply it is nested: 0 in the body, one more inside each table
    /// cell or text box around it.
    pub depth: u32,
    /// Where its text is written: the source node of its first run that
    /// comes from a source, as a file and byte range of its current text.
    pub source: Option<(EcoString, Range<usize>)>,
}

/// A paragraph style the outline's paragraphs name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineStyle {
    /// Its id in the written file.
    pub id: EcoString,
    /// Its name as Word shows it (`Heading 1`, `Question 2`).
    pub name: EcoString,
    /// The id of the style it is based on, if any.
    pub based_on: Option<EcoString>,
    /// Whether the document's Word template defines it, so that the file
    /// reuses the template's style.
    pub reused: bool,
}

/// The DOCX outline of a build.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocxOutline {
    /// The body's paragraphs, in the order Word reads them: those of
    /// table cells and anchored text boxes where they stand, and the empty
    /// paragraphs the writer adds after a table that ends the body or a
    /// section, and at the end of a cell that does not end with one.
    pub paragraphs: Vec<OutlineParagraph>,
    /// The paragraph styles they name, in the order first named.
    pub styles: Vec<OutlineStyle>,
}

/// The DOCX outline of a variant (and version) of the world's project:
/// `None` where the DOCX build makes no document, because the stages
/// before Emit failed (its diagnostics say why).
pub fn docx_outline(
    world: &World,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Option<DocxOutline>, Failed> {
    let key = BuildKey {
        variant: variant.cloned(),
        version: version.cloned(),
        target: Target::Docx,
    };
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            key.target,
            key.variant.clone(),
            key.version.clone(),
        );
        let made = pipeline::docx_made(db, build).as_ref()?;
        let office = pipeline::docx_package(db, build);
        // Where each of the document's paragraph styles landed, by its
        // name, as the writer reports it on a template: its id in the
        // file, and whether it is the template's.
        let placed: HashMap<String, (&str, bool)> = office
            .report
            .styles()
            .filter_map(|item| match item {
                ReportItem::Style {
                    name,
                    kind: ReportStyleKind::Paragraph,
                    origin,
                    id,
                    ..
                } => Some((
                    name.to_lowercase(),
                    (id.as_str(), *origin == StyleOrigin::Template),
                )),
                _ => None,
            })
            .collect();
        // The names the written file gives its styles, and their bases.
        let written = office
            .written
            .as_ref()
            .and_then(|(bytes, _)| style_names(bytes))
            .unwrap_or_default();
        let defined: HashMap<&str, &folio_ooxml::docx::ParagraphStyle> = made
            .docx
            .styles
            .iter()
            .map(|s| (s.id.as_str(), s))
            .collect();

        let mut outline = DocxOutline::default();
        let mut paragraphs = Vec::new();
        walk(&made.docx.body, 0, &mut paragraphs);
        // The writer ends the body, and each section, that ends with a
        // table with an empty paragraph, and writes one for each empty
        // section between two blocks.
        let sections = made.docx.kept_sections();
        let mut ended = Vec::new();
        let mut at = 0;
        for (index, block) in made.docx.body.iter().enumerate() {
            at += count(std::slice::from_ref(block));
            let ends = index + 1 == made.docx.body.len()
                || sections.iter().skip(1).any(|s| s.from == index + 1);
            if matches!(block, Block::Table(_)) && ends {
                ended.push(at + ended.len());
            }
            let starts = sections.iter().skip(1).filter(|s| s.from == index + 1);
            if index + 1 < made.docx.body.len() && starts.count() > 1 {
                ended.push(at + ended.len());
            }
        }
        for at in ended {
            paragraphs.insert(at, (None, 0));
        }
        for (paragraph, depth) in paragraphs {
            // The paragraph the writer ends a cell with is in the default
            // style.
            let own = paragraph.map_or("Normal", |p| p.style.as_str());
            let content = paragraph.map_or(&[][..], |p| &p.content[..]);
            let style = defined.get(own);
            // The name the writer places it by: a built-in style's is
            // Word's (`heading 1`).
            let name = match (style, BuiltinStyle::from_id(own)) {
                (Some(style), _) => style.name.clone(),
                (None, Some(builtin)) => builtin.name(),
                (None, None) => own.to_owned(),
            };
            let (id, reused) = placed
                .get(&name.to_lowercase())
                .copied()
                .unwrap_or((own, false));
            if !outline.styles.iter().any(|s| s.id == id) {
                // The file's name and base where it writes the style (on a
                // template, the template's ids), else the document's.
                let (name, based_on) = match written.get(id) {
                    Some((name, based_on)) => (name.clone(), based_on.clone()),
                    None => (name, style.and_then(|s| s.based_on.clone())),
                };
                outline.styles.push(OutlineStyle {
                    id: id.into(),
                    name: shown_name(id, &name).into(),
                    based_on: based_on.map(Into::into),
                    reused,
                });
            }
            let mut text = String::new();
            let mut first = None;
            for inline in content {
                let (part, provenance) = match inline {
                    Inline::Run(run) => (run.text.as_str(), run.provenance),
                    Inline::Field(field) => (field.result.as_str(), field.provenance),
                    _ => continue,
                };
                text.push_str(part);
                if first.is_none()
                    && let Some((span, _)) = made.provenance.get(provenance.0 as usize)
                    && !span.is_detached()
                {
                    first = locate(world, (*span).into());
                }
            }
            outline.paragraphs.push(OutlineParagraph {
                style: id.into(),
                text,
                depth,
                source: first.map(|l| (l.path, l.bytes)),
            });
        }
        Some(outline)
    })
}

/// The name Word shows for a style of the file: a built-in style's in
/// English with a capital (`Heading 1` for `heading 1`), by its id or by
/// its name (a template's `Kop1` named `heading 1`).
fn shown_name(id: &str, name: &str) -> String {
    if let Some(builtin) = BuiltinStyle::from_id(id) {
        return builtin.display_name();
    }
    let builtins = [
        BuiltinStyle::Normal,
        BuiltinStyle::Title,
        BuiltinStyle::FootnoteText,
        BuiltinStyle::TableOfFigures,
    ]
    .into_iter()
    .chain((1..=9).map(BuiltinStyle::Heading))
    .chain((1..=9).map(BuiltinStyle::Toc));
    for builtin in builtins {
        if builtin.name().eq_ignore_ascii_case(name) {
            return builtin.display_name();
        }
    }
    name.to_owned()
}

/// The name and base of each paragraph style of a written package's
/// `styles.xml`, by its id.
fn style_names(package: &[u8]) -> Option<HashMap<String, (String, Option<String>)>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(package)).ok()?;
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("word/styles.xml").ok()?, &mut xml).ok()?;
    let attribute = |text: &str, name: &str| -> Option<String> {
        let (_, rest) = text.split_once(&format!("{name}=\""))?;
        Some(unescape(rest.split_once('"')?.0))
    };
    let mut out = HashMap::new();
    for style in xml.split("<w:style ").skip(1) {
        let style = style.split("</w:style>").next().unwrap_or(style);
        let head = style.split_once('>').map_or(style, |(h, _)| h);
        if attribute(head, "w:type").as_deref() != Some("paragraph") {
            continue;
        }
        let name = style
            .split_once("<w:name ")
            .and_then(|(_, rest)| attribute(rest, "w:val"));
        let based_on = style
            .split_once("<w:basedOn ")
            .and_then(|(_, rest)| attribute(rest, "w:val"));
        if let (Some(id), Some(name)) = (attribute(head, "w:styleId"), name) {
            out.insert(id, (name, based_on));
        }
    }
    Some(out)
}

/// XML's five escapes undone.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// How many paragraphs [`walk`] lists for blocks.
fn count(blocks: &[Block]) -> usize {
    let mut out = Vec::new();
    walk(blocks, 0, &mut out);
    out.len()
}

/// The paragraphs of blocks in the order the writer writes them, each with
/// its depth; `None` for the empty paragraph the writer ends a table cell
/// with where its content does not end with one, as Word requires.
fn walk<'a>(blocks: &'a [Block], depth: u32, out: &mut Vec<(Option<&'a Paragraph>, u32)>) {
    for block in blocks {
        match block {
            Block::Paragraph(paragraph) => {
                out.push((Some(paragraph), depth));
                for inline in &paragraph.content {
                    if let Inline::Anchored(anchored) = inline
                        && let folio_ooxml::docx::drawing::Floated::TextBox(boxed) =
                            &anchored.content
                    {
                        walk(boxed, depth + 1, out);
                    }
                }
            }
            Block::Table(table) => {
                for row in &table.rows {
                    for cell in &row.cells {
                        let content: &[Block] = match cell.merge {
                            folio_ooxml::docx::RowMerge::Continue => &[],
                            _ => &cell.content,
                        };
                        walk(content, depth + 1, out);
                        if !matches!(content.last(), Some(Block::Paragraph(_))) {
                            out.push((None, depth + 1));
                        }
                    }
                }
            }
        }
    }
}
