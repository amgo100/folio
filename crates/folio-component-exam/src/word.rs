//! The exam in Word (SPEC §13.1): the component's own DOCX mapping.
//!
//! The component maps its elements to Word through its default
//! stylesheet's `@target docx` rules, and gives no output of its own
//! (`Component::export` returns `None`), so the core writes each instance
//! as its styles and templates set it (SPEC §3.5):
//!
//! - questions and parts are items of one multi-level list (*1*, *(a)*,
//!   *(i)*): a question's number, in a numbered paragraph style, stands
//!   beside its body as its default template sets it, with its total
//!   after it; a part is shown without a template, so its number is its
//!   first paragraph's marker, which the Word writer makes the list's
//!   label, its marks at the right margin as its trailer (D-609-1);
//! - an answer is its answer space, ruled lines or a box (SPEC §6.3), and
//!   in the mark scheme its framed box;
//! - a mark code is a run of its badge's text, and a note for the marker
//!   an italic paragraph;
//! - the paper's total is its text (D-72-1).
//!
//! A project that chooses `template: markscheme-table` gets the mark
//! scheme's table as a Word table, as the template exports.

use crate::elements::{ANSWER, MARK, MARKSCHEME_NOTE, PART, QUESTION};

/// Whether the component maps an element to Word itself.
pub fn mapped(element: &str) -> bool {
    matches!(element, QUESTION | PART | ANSWER | MARK | MARKSCHEME_NOTE)
}

#[cfg(test)]
mod tests {
    use folio_component::{Component, Target};

    use crate::Exam;

    #[test]
    fn every_element_and_the_total_are_mapped_to_word_and_powerpoint() {
        let declarations = Exam::new().declarations();
        for element in &declarations.elements {
            let mapping = declarations
                .mappings
                .iter()
                .find(|m| m.element == element.name)
                .unwrap_or_else(|| panic!("no mapping of {}", element.name));
            assert!(mapping.targets.contains(&Target::Docx), "{}", element.name);
            assert!(mapping.targets.contains(&Target::Pptx), "{}", element.name);
        }
        let total = declarations
            .mappings
            .iter()
            .find(|m| m.element.as_str() == crate::marks::TOTAL_MARKS)
            .unwrap();
        assert_eq!(total.targets.as_slice(), [Target::Pptx, Target::Docx]);
    }
}
