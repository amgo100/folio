//! The exam on slides (SPEC §13.1): the component's own PowerPoint mapping
//! (`Component::export`, D-92-1).
//!
//! A question, a part, an answer and a note for the marker are their own
//! text on a slide: the core writes each one's body as the paragraphs of
//! the slide's body, a question's number and total as the slide's title
//! (its `slide` template) and a part's marks after its text, as the default
//! stylesheet's `@target pptx` rules set them (D-103-2). A mark code is
//! inline: its `code` template's bold text stands in the line it marks.

use ecow::EcoVec;
use folio_component::{BODY, ExportBlock, Instance, Target};

use crate::elements::{ANSWER, MARK, MARKSCHEME_NOTE, PART, QUESTION};
use crate::name;

/// Whether the component maps an element to PowerPoint itself.
pub fn mapped(element: &str) -> bool {
    matches!(element, QUESTION | PART | ANSWER | MARK | MARKSCHEME_NOTE)
}

/// The component's output for an instance on a target it maps the element
/// to: on PowerPoint, a block's body as the core writes it. A mark code
/// gives none: it is inline, and its template's text is its output.
pub fn export(element: &str, target: Target, instance: &Instance) -> Option<EcoVec<ExportBlock>> {
    let _ = instance;
    (target == Target::Pptx && mapped(element) && element != MARK)
        .then(|| EcoVec::from([ExportBlock::Part(name(BODY))]))
}
