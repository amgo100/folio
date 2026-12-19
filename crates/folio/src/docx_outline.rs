//! The DOCX outline of a variant (SPEC §12.4, "Variants and targets",
//! #153): each paragraph of the Word document a DOCX build writes, in
//! order, with the Word style it receives and the place in the sources
//! its text comes from, so that an editor shows what Word will make of the
//! document beside the pages.
//!
//! The outline is read from the document the DOCX target's Emit stage
//! makes, the one the writer writes, so it follows the style mapping of
//! SPEC §11.2 exactly: a paragraph's style is the one its `w:pStyle`
//! names, by the name Word shows. On a Word template (`docx-template`), a
//! style the template already has keeps the template's id in the file;
//! [`OutlineStyle::reused`] says so.

use std::collections::HashMap;
use std::ops::Range;

use ecow::EcoString;
use folio_component::Name;
use folio_core::project::Target;
use folio_ooxml::docx::{Block, BuiltinStyle, Inline, Paragraph};
use folio_ooxml::report::{ReportItem, StyleOrigin};

use crate::diag::locate;
use crate::{BuildKey, Failed, World, pipeline, stage};

/// A paragraph of the outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineParagraph {
    /// The id of its style in the document Folio makes (`Heading1`,
    /// `Question2`), an index into [`DocxOutline::styles`] by id.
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
    /// Its id in the document Folio makes.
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
    /// table cells and anchored text boxes where they stand.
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
        // Where each of the document's styles landed, where the writer
        // reports it: on a template, a reused style.
        let office = pipeline::docx_package(db, build);
        let reused: HashMap<&str, bool> = office
            .report
            .styles()
            .filter_map(|item| match item {
                ReportItem::Style { name, origin, .. } => {
                    Some((name.as_str(), *origin == StyleOrigin::Template))
                }
                _ => None,
            })
            .collect();
        let defined: HashMap<&str, &folio_ooxml::docx::ParagraphStyle> = made
            .docx
            .styles
            .iter()
            .map(|s| (s.id.as_str(), s))
            .collect();

        let mut outline = DocxOutline::default();
        let mut paragraphs = Vec::new();
        walk(&made.docx.body, 0, &mut paragraphs);
        for (paragraph, depth) in paragraphs {
            let id = paragraph.style.as_str();
            if !outline.styles.iter().any(|s| s.id == id) {
                // Word's built-in styles by the names Word shows
                // (`Heading 1`, not `heading 1`).
                let style = defined.get(id);
                let name = match (BuiltinStyle::from_id(id), style) {
                    (Some(builtin), _) => builtin.display_name(),
                    (None, Some(style)) => style.name.clone(),
                    (None, None) => id.to_owned(),
                };
                let based_on = style.and_then(|s| s.based_on.clone());
                outline.styles.push(OutlineStyle {
                    id: id.into(),
                    reused: reused.get(name.as_str()).copied().unwrap_or(false),
                    name: name.into(),
                    based_on: based_on.map(Into::into),
                });
            }
            let mut text = String::new();
            let mut first = None;
            for inline in &paragraph.content {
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

/// The paragraphs of blocks in the order the writer writes them, as
/// [`folio_ooxml::docx::Docx::paragraphs`] walks the body, each with its
/// depth.
fn walk<'a>(blocks: &'a [Block], depth: u32, out: &mut Vec<(&'a Paragraph, u32)>) {
    for block in blocks {
        match block {
            Block::Paragraph(paragraph) => {
                out.push((paragraph, depth));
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
                        if cell.merge != folio_ooxml::docx::RowMerge::Continue {
                            walk(&cell.content, depth + 1, out);
                        }
                    }
                }
            }
        }
    }
}
