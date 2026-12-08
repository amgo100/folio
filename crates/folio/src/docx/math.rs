//! Numbered display equations in Word's own form (SPEC §8.3, §11.2,
//! #1071).
//!
//! A numbered display is first made, in [`super::body`], as a paragraph
//! of a centring position tab, its formula, a position tab to the right
//! margin and its number: the number's `SEQ` field a paragraph-level
//! field, so that [`super::fields`] places its bookmarks around it and
//! [`super::numbering`] gives it its switches. Word sets an `m:oMath`
//! that shares its paragraph with text inline, so such a paragraph would
//! set the display at the size of text. Once the fields are final,
//! [`fold`] turns each such paragraph into one `m:oMathPara` whose
//! formula is a row of an `m:eqArr` with the number after `#`, as Word
//! numbers equations: the field a simple field there, the bookmarks
//! around it in the row.

use folio_ooxml::docx::fields::Mark;
use folio_ooxml::docx::{Docx, Inline, Paragraph, paragraphs_mut};
use folio_ooxml::omml::{LineNumber, NumberPart, PositionTab};

/// Folds every numbered display of the document, in its body, text boxes,
/// tables and footnotes.
pub(super) fn fold(docx: &mut Docx) {
    let mut each = |paragraph: &mut Paragraph, _| fold_paragraph(paragraph);
    paragraphs_mut(&mut docx.body, &mut each);
    for note in &mut docx.footnotes {
        paragraphs_mut(&mut note.blocks, &mut each);
    }
}

/// Folds a paragraph of a numbered display: its bookmarks' marks, a
/// centring tab, a formula in the line, a tab to the right margin, then
/// its number's text, field and bookmarks, all of the formula's
/// provenance. Any other paragraph stays as it is.
fn fold_paragraph(paragraph: &mut Paragraph) {
    let content = &paragraph.content;
    // Bookmarks around the whole paragraph start before the first tab.
    let lead = content
        .iter()
        .take_while(|i| matches!(i, Inline::Mark(Mark::BookmarkStart { .. })))
        .count();
    let [
        Inline::PositionTab(PositionTab::Center),
        Inline::Math(math),
        Inline::PositionTab(PositionTab::End),
        number @ ..,
    ] = &content[lead..]
    else {
        return;
    };
    if math.paragraph || !math.display || !math.numbers.is_empty() {
        return;
    }
    let mut parts = Vec::new();
    for inline in content[..lead].iter().chain(number) {
        parts.push(match inline {
            Inline::Mark(Mark::BookmarkStart { id, name }) => NumberPart::BookmarkStart {
                id: *id,
                name: name.clone(),
            },
            Inline::Mark(Mark::BookmarkEnd { id }) => NumberPart::BookmarkEnd { id: *id },
            // The number's text and field are logged as the formula's
            // runs: they must come from where it comes from.
            Inline::Run(run) if run.provenance == math.provenance => {
                NumberPart::Text(run.text.clone())
            }
            Inline::Field(field) if field.provenance == math.provenance => NumberPart::Field {
                instruction: field.instruction.clone(),
                result: field.result.clone(),
            },
            _ => return,
        });
    }
    let mut run = math.clone();
    run.math.paragraph = true;
    run.numbers = vec![Some(LineNumber::from_parts(parts))];
    paragraph.content = vec![Inline::Math(run)];
}
