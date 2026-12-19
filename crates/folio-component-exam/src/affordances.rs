//! The exam's editor affordances (SPEC §3.2, §12.4, §13.1): how an
//! editor's inspector shows its fields, the handle that drags an answer
//! space's lines, and its entries in the insert menu.
//!
//! - A question's and a part's marks are set with a spinner, from zero in
//!   whole marks; an answer's lines with a spinner from one line, and by
//!   dragging the foot of its answer space, which grows its lines in
//!   proportion; a mark code with a text box.
//! - The insert menu offers a question, a question with two parts, a
//!   part, an answer space, a mark code and a note for the marker, each
//!   with its fields and body ready to fill in.

use ecow::EcoVec;
use folio_component::{
    AffordanceDecl, Edge, FieldAffordance, HandleDecl, InsertCall, InsertEntry, InsertPiece,
    LocaleString, Steps, Widget,
};

use crate::elements::{ANSWER, CODE, LINES, MARK, MARKS, MARKSCHEME_NOTE, PART, QUESTION};
use crate::name;

/// The key of the label of the marks field.
const FORM_MARKS: &str = "form-marks";
/// The key of the help beside the marks field.
const FORM_MARKS_HELP: &str = "form-marks-help";
/// The key of the label of the lines field.
const FORM_LINES: &str = "form-lines";
/// The key of the label of the mark-code field.
const FORM_CODE: &str = "form-code";

/// The marks of a question or part: whole marks from zero.
fn marks() -> FieldAffordance {
    FieldAffordance::new(name(MARKS), Widget::Spinner(Steps::new(1.0).from(0.0)))
        .labelled(name(FORM_MARKS))
        .helped(name(FORM_MARKS_HELP))
}

/// The lines of answer space: whole lines from one.
fn lines() -> Steps {
    Steps::new(1.0).from(1.0)
}

/// The affordances of the exam's elements.
pub fn declarations() -> EcoVec<AffordanceDecl> {
    EcoVec::from([
        AffordanceDecl::new(name(QUESTION)).with_field(marks()),
        AffordanceDecl::new(name(PART)).with_field(marks()),
        AffordanceDecl::new(name(ANSWER))
            .with_field(
                FieldAffordance::new(name(LINES), Widget::Spinner(lines()))
                    .labelled(name(FORM_LINES)),
            )
            .with_handle(HandleDecl::new(name(LINES), Edge::Bottom, lines())),
        AffordanceDecl::new(name(MARK))
            .with_field(FieldAffordance::new(name(CODE), Widget::Text).labelled(name(FORM_CODE))),
    ])
}

/// A part with its marks, its text and an empty answer space.
fn part(marks: &str, lines: &str) -> InsertCall {
    InsertCall::new(name(PART))
        .field(name(MARKS), marks)
        .piece(InsertPiece::Markup("Part text.".into()))
        .piece(InsertPiece::Call(
            InsertCall::new(name(ANSWER))
                .field(name(LINES), lines)
                .empty_body(),
        ))
}

/// The exam's entries in the insert menu.
pub fn insert_entries() -> EcoVec<InsertEntry> {
    EcoVec::from([
        InsertEntry::new(
            name(QUESTION),
            name("insert-question"),
            InsertCall::new(name(QUESTION))
                .field(name(MARKS), "1")
                .piece(InsertPiece::Markup("Question text.".into()))
                .piece(InsertPiece::Call(
                    InsertCall::new(name(ANSWER))
                        .field(name(LINES), "2")
                        .empty_body(),
                )),
        ),
        InsertEntry::new(
            name("question-with-parts"),
            name("insert-question-with-parts"),
            InsertCall::new(name(QUESTION))
                .piece(InsertPiece::Markup("Question text.".into()))
                .piece(InsertPiece::Call(part("1", "2")))
                .piece(InsertPiece::Call(part("2", "3"))),
        ),
        InsertEntry::new(name(PART), name("insert-part"), part("1", "2")),
        InsertEntry::new(
            name(ANSWER),
            name("insert-answer"),
            InsertCall::new(name(ANSWER))
                .field(name(LINES), "3")
                .empty_body(),
        ),
        InsertEntry::new(
            name(MARK),
            name("insert-mark"),
            InsertCall::new(name(MARK)).field(name(CODE), "\"M1\""),
        ),
        InsertEntry::new(
            name(MARKSCHEME_NOTE),
            name("insert-markscheme-note"),
            InsertCall::new(name(MARKSCHEME_NOTE))
                .piece(InsertPiece::Markup("Note for the marker.".into())),
        ),
    ])
}

/// The words of the exam's inspector forms and insert menu, in English
/// and Polish.
pub fn locale_strings() -> EcoVec<LocaleString> {
    EcoVec::from([
        LocaleString::new("en", name(FORM_MARKS), "Marks"),
        LocaleString::new("pl", name(FORM_MARKS), "Punkty"),
        LocaleString::new(
            "en",
            name(FORM_MARKS_HELP),
            "Leave empty on a question with parts: its total is theirs.",
        ),
        LocaleString::new(
            "pl",
            name(FORM_MARKS_HELP),
            "Zostaw puste w zadaniu z częściami: jego suma to suma ich punktów.",
        ),
        LocaleString::new("en", name(FORM_LINES), "Answer lines"),
        LocaleString::new("pl", name(FORM_LINES), "Linie na odpowiedź"),
        LocaleString::new("en", name(FORM_CODE), "Mark code"),
        LocaleString::new("pl", name(FORM_CODE), "Kod punktu"),
        LocaleString::new("en", name("insert-question"), "Question"),
        LocaleString::new("pl", name("insert-question"), "Zadanie"),
        LocaleString::new(
            "en",
            name("insert-question-with-parts"),
            "Question with parts",
        ),
        LocaleString::new(
            "pl",
            name("insert-question-with-parts"),
            "Zadanie z częściami",
        ),
        LocaleString::new("en", name("insert-part"), "Part"),
        LocaleString::new("pl", name("insert-part"), "Część zadania"),
        LocaleString::new("en", name("insert-answer"), "Answer space"),
        LocaleString::new("pl", name("insert-answer"), "Miejsce na odpowiedź"),
        LocaleString::new("en", name("insert-mark"), "Mark code"),
        LocaleString::new("pl", name("insert-mark"), "Kod punktu"),
        LocaleString::new("en", name("insert-markscheme-note"), "Note for the marker"),
        LocaleString::new(
            "pl",
            name("insert-markscheme-note"),
            "Uwaga dla sprawdzającego",
        ),
    ])
}
