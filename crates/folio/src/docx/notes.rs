//! Notes (SPEC §11.2): footnotes in `footnotes.xml`, and margin notes as
//! anchored text boxes in the margin or as footnotes, as the stylesheet
//! chooses (D-110-1; #110).
//!
//! Until then, a footnote's text is written as paragraphs in Word's
//! `FootnoteText` style after the paragraph of its anchor, whose marker
//! is raised, with a warning once a build; margin notes stay where they
//! are anchored.

use folio_core::text::{CollectedParagraph, TextBlock};

use super::Cx;

/// Writes the footnotes anchored in a paragraph after it.
pub(super) fn after_paragraph<'a>(cx: &mut Cx<'a>, paragraph: &CollectedParagraph) {
    if paragraph.notes.is_empty() {
        return;
    }
    let collected = cx.collected;
    for anchor in &paragraph.notes {
        let Some(note) = collected.notes.get(anchor.note) else {
            continue;
        };
        cx.warn_once(
            "footnote",
            note.span,
            "Word gets footnotes as paragraphs after the paragraph of their anchor, until it \
             gets footnotes",
        );
        let outer = std::mem::replace(&mut cx.note_style, true);
        let depth = std::mem::take(&mut cx.depth);
        cx.block(note);
        cx.depth = depth;
        cx.note_style = outer;
    }
}

/// Whether a block is a margin note's (SPEC §7.6).
pub(super) fn is_margin_note(block: &TextBlock) -> bool {
    block.element.namespace.is_none()
        && matches!(block.element.name.as_str(), "sidenote" | "margin-figure")
}

/// Warns once a build that margin notes stay at their anchors.
pub(super) fn warn_margin_note(cx: &mut Cx<'_>, block: &TextBlock) {
    cx.warn_once(
        "margin-note",
        block.span,
        "Word gets margin notes where they are anchored until it gets them in the margin",
    );
}
