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
//! formula is the row of an `m:eqArr` with the number after `#`, as Word
//! numbers equations: the field's runs math runs there, the bookmarks
//! around the number in the row
//! ([`folio_ooxml::omml::write_display_numbered`]).

use folio_ooxml::docx::fields::Mark;
use folio_ooxml::docx::{Defaults, Docx, Inline, Paragraph, ParagraphStyle, paragraphs_mut};
use folio_ooxml::omml::{LineNumber, NumberPart, PositionTab, spaces};

use super::body::in_effect;

/// Folds every numbered display of the document, in its body, text boxes,
/// tables and footnotes; headers and footers hold no displays.
pub(super) fn fold(docx: &mut Docx) {
    let (styles, defaults) = (&docx.styles, &docx.defaults);
    let mut each = |paragraph: &mut Paragraph, _| {
        fold_paragraph(paragraph);
        inset(paragraph, styles, defaults);
        // A numbered display left between its tabs would be inline in
        // Word: whatever [`super::body`] puts in its paragraph, it folds.
        debug_assert!(
            !paragraph.content.windows(2).any(|pair| matches!(
                pair,
                [Inline::PositionTab(PositionTab::Center), Inline::Math(m)] if m.display
            )),
            "a numbered display not folded: {:?}",
            paragraph.content
        );
    };
    paragraphs_mut(&mut docx.body, &mut each);
    for note in &mut docx.footnotes {
        paragraphs_mut(&mut note.blocks, &mut each);
    }
}

/// Keeps the numbers of a display in a frame that shapes draw
/// ([`super::framing`]) as far off the end of the text's width as the
/// paragraph is set in there, by spaces after them: Word heeds no indent of
/// a display's paragraph for its number (measured, #1767).
fn inset(paragraph: &mut Paragraph, styles: &[ParagraphStyle], defaults: &Defaults) {
    let numbered = |i: &Inline| matches!(i, Inline::Math(m) if !m.numbers.is_empty());
    if !paragraph.content.iter().any(numbered) {
        return;
    }
    let borders = in_effect(paragraph, styles, |f| f.borders);
    let Some(borders) = borders.filter(|b| b.behind) else {
        return;
    };
    let indent = in_effect(paragraph, styles, |f| f.indent_end).unwrap_or(0);
    let indent = indent + borders.inset().1;
    // Its style's, or that of the nearest it is based on.
    let mut style = styles.iter().find(|s| s.id == paragraph.style);
    let mut size = None;
    for _ in 0..16 {
        let Some(at) = style.filter(|_| size.is_none()) else {
            break;
        };
        size = at.run.size;
        style = styles.iter().find(|s| Some(&s.id) == at.based_on.as_ref());
    }
    let size = size.or(defaults.run.size);
    for inline in &mut paragraph.content {
        let Inline::Math(math) = inline else { continue };
        // In half points, of which a twentieth of a point is a tenth.
        let Some(size) = math.format.size.or(size).filter(|size| *size > 0) else {
            continue;
        };
        let after = spaces(f64::from(indent) / 10.0 / f64::from(size));
        for number in math.numbers.iter_mut().flatten() {
            number.after.clone_from(&after);
        }
    }
}

/// Folds a paragraph of a numbered display: floats anchored at it and
/// the starts of bookmarks around it, a centring tab, a formula in the
/// line, a tab to the right margin, then its number's text, field and
/// bookmarks, the text and field of the formula's provenance. The floats
/// and the bookmarks and comment ranges around the paragraph stay around the formula; the
/// number's pieces go into its row. Any other paragraph stays as it is.
fn fold_paragraph(paragraph: &mut Paragraph) {
    let content = &paragraph.content;
    // What layout and the bookmarks put before the first tab.
    let lead = content
        .iter()
        .take_while(|i| {
            matches!(
                i,
                Inline::Anchored(_)
                    | Inline::Mark(Mark::BookmarkStart { .. } | Mark::CommentStart { .. })
            )
        })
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
    let around: Vec<u32> = content[..lead]
        .iter()
        .filter_map(|i| match i {
            Inline::Mark(Mark::BookmarkStart { id, .. }) => Some(*id),
            _ => None,
        })
        .collect();
    let mut parts = Vec::new();
    let mut ends = Vec::new();
    for inline in number {
        match inline {
            // A bookmark around the paragraph ends after the formula, as
            // does a comment's range (SPEC §12.5).
            Inline::Mark(Mark::BookmarkEnd { id }) if around.contains(id) => {
                ends.push(inline.clone());
            }
            Inline::Mark(Mark::CommentEnd { .. }) => ends.push(inline.clone()),
            Inline::Mark(Mark::BookmarkStart { id, name }) => {
                parts.push(NumberPart::BookmarkStart {
                    id: *id,
                    name: name.clone(),
                });
            }
            Inline::Mark(Mark::BookmarkEnd { id }) => {
                parts.push(NumberPart::BookmarkEnd { id: *id });
            }
            // The number's text and field are logged as the formula's
            // runs: they must come from where it comes from. They are set
            // in the formula's format, as [`super::body`] gives them
            // none of their own.
            Inline::Run(run) if run.provenance == math.provenance => {
                parts.push(NumberPart::Text(run.text.clone()));
            }
            Inline::Field(field) if field.provenance == math.provenance => {
                parts.push(NumberPart::Field {
                    instruction: field.instruction.clone(),
                    result: field.result.clone(),
                });
            }
            _ => return,
        }
    }
    let mut run = math.clone();
    run.math.paragraph = true;
    run.numbers = vec![Some(LineNumber::whole(parts))];
    let mut folded: Vec<Inline> = content[..lead].to_vec();
    folded.push(Inline::Math(run));
    folded.extend(ends);
    paragraph.content = folded;
}

#[cfg(test)]
mod tests {
    use folio_ooxml::docx::{Field, Run};
    use folio_ooxml::provenance::ProvenanceId;

    use super::*;

    fn formula(provenance: ProvenanceId) -> Inline {
        Inline::Math(
            folio_ooxml::omml::Math {
                formula: folio_math::Formula::default(),
                number: folio_math::NumberFormat::default(),
                vector: folio_math::layout::VectorStyle::default(),
                bold: false,
                line: None,
                display: true,
                enlarge: None,
                upright_text: false,
                paragraph: false,
                provenance,
            }
            .into(),
        )
    }

    fn start(id: u32) -> Inline {
        Inline::Mark(Mark::BookmarkStart {
            id,
            name: format!("b{id}"),
        })
    }

    fn end(id: u32) -> Inline {
        Inline::Mark(Mark::BookmarkEnd { id })
    }

    #[test]
    fn bookmarks_around_the_paragraph_stay_around_the_formula() {
        let p = ProvenanceId(3);
        let mut paragraph = Paragraph {
            content: vec![
                start(1),
                Inline::PositionTab(PositionTab::Center),
                formula(p),
                Inline::PositionTab(PositionTab::End),
                Inline::Run(Run::new("(", p)),
                start(2),
                Inline::Field(Field {
                    instruction: "SEQ Equation".into(),
                    result: "4".into(),
                    format: Default::default(),
                    provenance: p,
                }),
                end(2),
                Inline::Run(Run::new(")", p)),
                end(1),
            ],
            ..Paragraph::default()
        };
        fold_paragraph(&mut paragraph);
        let [first, Inline::Math(math), last] = &paragraph.content[..] else {
            panic!("folded: {:?}", paragraph.content);
        };
        assert_eq!(first, &start(1));
        assert_eq!(last, &end(1));
        assert!(math.paragraph);
        let [Some(number)] = &math.numbers[..] else {
            panic!("one number: {:?}", math.numbers);
        };
        assert!(number.whole);
        assert_eq!(number.text, "(4)");
        assert_eq!(
            number.parts,
            vec![
                NumberPart::Text("(".into()),
                NumberPart::BookmarkStart {
                    id: 2,
                    name: "b2".into()
                },
                NumberPart::Field {
                    instruction: "SEQ Equation".into(),
                    result: "4".into()
                },
                NumberPart::BookmarkEnd { id: 2 },
                NumberPart::Text(")".into()),
            ]
        );
    }

    #[test]
    fn text_from_elsewhere_leaves_the_paragraph_as_it_is() {
        let mut paragraph = Paragraph {
            content: vec![
                Inline::PositionTab(PositionTab::Center),
                formula(ProvenanceId(3)),
                Inline::PositionTab(PositionTab::End),
                Inline::Run(Run::new("(1)", ProvenanceId(4))),
            ],
            ..Paragraph::default()
        };
        let before = paragraph.clone();
        fold_paragraph(&mut paragraph);
        assert_eq!(paragraph, before);
    }
}
