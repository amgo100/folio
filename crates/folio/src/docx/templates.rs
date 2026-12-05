//! Render templates and components' own output (SPEC §5.3, §11.2): the
//! output a component gives for the instances it maps to DOCX itself, and
//! the generic export of the templates others are shown with (#983).
//!
//! Until the generic export, an element shown with a template is written
//! as the text of the pieces its template places, in order, which the
//! text stage collects as blocks; the target mappings warn of it.

use folio_component::{ExportBlock, ExportInline, Value};
use folio_core::text::{TextBlock, TextFlow, TextImage};
use folio_ooxml::docx::{Inline, ParagraphFormat, RunFormat};
use folio_ooxml::provenance::ProvenanceId;

use super::Cx;
use super::body::{Draft, Item};

/// Writes a component's output for an instance, in place of its content.
pub(super) fn export_blocks<'a>(cx: &mut Cx<'a>, blocks: &[ExportBlock], owner: &'a TextBlock) {
    for block in blocks {
        match block {
            ExportBlock::Paragraph(inlines) => {
                let provenance = cx.id(owner.span, owner.location);
                let mut items = Vec::new();
                inline_items(cx, inlines, &RunFormat::default(), provenance, &mut items);
                cx.drafts.push(Draft {
                    style: "Normal".into(),
                    format: ParagraphFormat::default(),
                    items,
                });
            }
            ExportBlock::List { numbered, items } => {
                for (n, item) in items.iter().enumerate() {
                    let marker = match numbered {
                        true => format!("{}.\t", n + 1),
                        false => "•\t".to_owned(),
                    };
                    let first = cx.drafts.len();
                    cx.depth = cx.depth.saturating_add(1);
                    export_blocks(cx, item, owner);
                    cx.depth = cx.depth.saturating_sub(1);
                    let indent = super::numbering::indent(cx.depth.saturating_add(1));
                    // A nested list's items keep their own, deeper indent.
                    for draft in &mut cx.drafts[first..] {
                        draft.format.indent_start.get_or_insert(indent);
                    }
                    let provenance = cx.id(owner.span, owner.location);
                    if let Some(draft) = cx.drafts.get_mut(first) {
                        draft.items.insert(
                            0,
                            Item::Inline(Inline::Run(folio_ooxml::docx::Run::new(
                                &marker, provenance,
                            ))),
                        );
                    }
                }
            }
            ExportBlock::Table { rows, .. } => {
                cx.warn_once(
                    "table",
                    owner.span,
                    "Word gets a table's cells as paragraphs, row by row, until it gets tables",
                );
                for cell in rows.iter().flatten() {
                    export_blocks(cx, cell, owner);
                }
            }
            ExportBlock::Image { image, alt } => {
                // Read and checked as a document's own image is.
                let Ok(loaded) = folio_core::image::read_image(image.bytes().clone()) else {
                    cx.warn_once(
                        "export-image",
                        owner.span,
                        "an image a component gives for Word cannot be read, so it is left out",
                    );
                    continue;
                };
                let image = TextImage {
                    loaded,
                    width: Value::Auto,
                    alt: Some(alt.clone()),
                };
                let provenance = cx.id(owner.span, owner.location);
                let line = cx.width;
                if let Some(picture) = cx.render.picture(&image, line, provenance) {
                    cx.drafts.push(Draft {
                        style: "Normal".into(),
                        format: ParagraphFormat::default(),
                        items: vec![Item::Inline(Inline::Picture(picture))],
                    });
                }
            }
            ExportBlock::Part(name) => {
                let own = name.as_str() == folio_component::BODY;
                for child in &owner.children {
                    match child {
                        TextFlow::Block(part)
                            if part.part.as_ref() == Some(name) || (own && part.part.is_none()) =>
                        {
                            cx.block(part);
                        }
                        TextFlow::Paragraph(index) if own => {
                            let paragraph = &cx.collected.paragraphs[*index];
                            cx.paragraph(paragraph);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// The runs of a component's inline output.
fn inline_items(
    cx: &mut Cx<'_>,
    inlines: &[ExportInline],
    format: &RunFormat,
    provenance: ProvenanceId,
    items: &mut Vec<Item>,
) {
    for inline in inlines {
        match inline {
            ExportInline::Text(text) => {
                cx.push_run(items, text.to_string(), format.clone(), provenance);
            }
            ExportInline::Strong(inner) => {
                let format = RunFormat {
                    bold: Some(true),
                    ..format.clone()
                };
                inline_items(cx, inner, &format, provenance, items);
            }
            ExportInline::Emph(inner) => {
                let format = RunFormat {
                    italic: Some(true),
                    ..format.clone()
                };
                inline_items(cx, inner, &format, provenance, items);
            }
            ExportInline::LineBreak => {
                cx.push_run(items, "\n".into(), format.clone(), provenance);
            }
            _ => {}
        }
    }
}
