//! Lists (SPEC §11.2): until `numbering.xml` links multi-level lists to
//! their styles (#107), a list item's marker is the text the text stage
//! sets at the start of its first paragraph, and its depth an indent.

use folio_core::text::TextBlock;
use folio_ooxml::docx::numbering::LIST_INDENT;

/// Whether a block is a list item's own block, which nests what it holds
/// a level deeper.
pub(super) fn is_item(block: &TextBlock) -> bool {
    block.element.namespace.is_none()
        && matches!(
            block.element.name.as_str(),
            "list-item" | "enum-item" | "terms-item"
        )
}

/// The indent of the paragraphs of a list item `depth` levels deep, at
/// most nine levels, as Word's lists have.
pub(super) fn indent(depth: u8) -> i32 {
    LIST_INDENT * i32::from(depth.min(9))
}
