//! The exam on slides (SPEC §13.1): the component's own PowerPoint mapping
//! (`Component::export`, D-92-1).
//!
//! A question, a part, an answer and a note for the marker are their own
//! text on a slide: the core writes each one's body as the paragraphs of
//! the slide's body, with its number set before its first paragraph and a
//! part's marks after its text, as the default stylesheet's `@target pptx`
//! rules leave them without the grids of their templates. A mark code is
//! exported by the generic mapping, as its text.

use ecow::EcoVec;
use folio_component::{BODY, ExportBlock, Instance, Target};

use crate::elements::{ANSWER, MARKSCHEME_NOTE, PART, QUESTION};
use crate::name;

/// Whether the component maps an element to PowerPoint itself.
pub fn mapped(element: &str) -> bool {
    matches!(element, QUESTION | PART | ANSWER | MARKSCHEME_NOTE)
}

/// The component's output for an instance on a target it maps the element
/// to: on PowerPoint, its body as the core writes it.
pub fn export(element: &str, target: Target, instance: &Instance) -> Option<EcoVec<ExportBlock>> {
    let _ = instance;
    (target == Target::Pptx && mapped(element))
        .then(|| EcoVec::from([ExportBlock::Part(name(BODY))]))
}
