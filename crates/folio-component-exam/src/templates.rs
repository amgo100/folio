//! The exam's render templates (SPEC §5.3, §13.1), written in the
//! stylesheet language from the closed primitive set.

use ecow::EcoVec;
use folio_component::TemplateDecl;

use crate::elements::{ANSWER, MARK, PART, QUESTION};
use crate::name;

/// The name of the template that sets an answer in a framed box.
pub const MARKSCHEME_BOX: &str = "markscheme-box";
/// The name of the template that sets a mark code as a badge.
pub const BADGE: &str = "badge";
/// The name of the template that sets a question or part as a row of the
/// mark scheme's table: its number, what the variant shows of its body
/// (its answers and notes, with `show-only`), and its marks.
pub const MARKSCHEME_TABLE: &str = "markscheme-table";

/// A question: its number beside its body, and after it the trailer with
/// its total: its own marks, or else its parts' (the computed field
/// `total`, D-477-1), in the words of the paper's language (`word`,
/// D-479-1).
const QUESTION_DEFAULT: &str = "
    body: stack(grid(strong(counter()), slot(), columns: 8mm 1fr))
          box(strong(\"(\" word(total-for) \" \" term() \" \" counter() \": \" field(total) \" \"
              if field(total) == 1 { word(mark) } else { word(marks) } \")\")) if field(total);
";

/// A part: its number beside its body. Its marks stand in brackets at the
/// right margin, level with the end of its text: the default stylesheet
/// sets them as the part's trailer (D-609-1).
const PART_DEFAULT: &str = "
    body: stack(grid(counter(), slot(), columns: 9mm 1fr));
";

/// A row of the mark scheme's table, in four columns as exam boards set
/// it: the number, what the variant shows of the body (its answers, with
/// `show-only`) but its notes for the marker, those notes in a column of
/// their own (`slot(body, markscheme-note)`, D-478-1), and the marks it
/// gives. A question that gives none leaves its marks to its parts' rows,
/// so the column adds up to the paper's total.
const TABLE_ROW: &str = "
    body: stack(stack(grid(strong(counter()), slot(), slot(body, markscheme-note),
                           align-end(field(marks)) if field(marks),
                           columns: 18mm minmax(auto, 2fr) minmax(auto, 1fr) 15mm)));
";

// Each template wraps its grid in a `stack`, and the table's in two, so
// that the default stylesheet's rules (`question > stack > grid`,
// `question > stack > stack > grid`) style the grid the template makes
// and never a table the question holds: `grid` is also a built-in
// element, and `stack` is only a template's part.

/// The name of the template that sets a question on a slide (SPEC
/// §13.1): its number and total as the slide's title, its body below.
pub const SLIDE: &str = "slide";

/// The name of the template that sets a mark code as bold text, as a
/// slide shows it after the answer line it marks.
pub const CODE: &str = "code";

/// A question on a slide: a box of its term, number and total, which the
/// default stylesheet makes the slide's title, *Question 1 (6 marks)*,
/// and its body (D-103-2). The box stands in a `stack`, so that the rule
/// `question > stack > box` names it and no other template's box.
const QUESTION_SLIDE: &str = "
    body: stack(box(term() \" \" counter()
              if field(total) { \" (\" field(total) \" \"
                  if field(total) == 1 { word(mark) } else { word(marks) } \")\" }))
          slot();
";

/// The name of the template that sets a question in Word (SPEC §13.1):
/// its body, its number the marker of its first paragraph, which Word
/// numbers as an item of a list, and after it the trailer with its total.
pub const NUMBERED: &str = "numbered";

/// A question as Word's numbered paragraphs: no grid beside its number,
/// which is its first paragraph's marker, and its total after its body,
/// as in [`QUESTION_DEFAULT`].
const QUESTION_NUMBERED: &str = "
    body: slot()
          box(strong(\"(\" word(total-for) \" \" term() \" \" counter() \": \" field(total) \" \"
              if field(total) == 1 { word(mark) } else { word(marks) } \")\")) if field(total);
";

/// The component's templates.
pub fn templates() -> EcoVec<TemplateDecl> {
    EcoVec::from([
        TemplateDecl::new(name(QUESTION), QUESTION_DEFAULT),
        TemplateDecl::new(name(PART), PART_DEFAULT),
        TemplateDecl::named(name(QUESTION), name(MARKSCHEME_TABLE), TABLE_ROW),
        TemplateDecl::named(name(PART), name(MARKSCHEME_TABLE), TABLE_ROW),
        TemplateDecl::named(name(ANSWER), name(MARKSCHEME_BOX), "body: box(slot());"),
        TemplateDecl::named(name(MARK), name(BADGE), "body: badge(field(code));"),
        TemplateDecl::named(name(QUESTION), name(SLIDE), QUESTION_SLIDE),
        TemplateDecl::named(name(MARK), name(CODE), "body: strong(field(code));"),
        TemplateDecl::named(name(QUESTION), name(NUMBERED), QUESTION_NUMBERED),
    ])
}
