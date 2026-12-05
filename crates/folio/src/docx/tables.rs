//! Tables (SPEC §11.2): `grid` elements as Word tables in named table
//! styles, their header rows repeated (#981).
//!
//! Until then, a grid's cells are written as paragraphs, row by row, with
//! a warning once a build.

use folio_core::text::TextBlock;

use super::Cx;

/// Writes a grid: its cells' paragraphs in order.
pub(super) fn grid<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    cx.warn_once(
        "table",
        block.span,
        "Word gets a table's cells as paragraphs, row by row, until it gets tables",
    );
    for child in &block.children {
        match child {
            folio_core::text::TextFlow::Block(cell) => cx.block(cell),
            folio_core::text::TextFlow::Paragraph(index) => {
                let paragraph = &cx.collected.paragraphs[*index];
                cx.paragraph(paragraph);
            }
        }
    }
}
