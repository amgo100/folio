//! What the exam adds to an editor's window (SPEC §3.2, §12.4, §13.1,
//! #1563), as plain data the editor renders as it renders any
//! component's:
//!
//! - a status item with the paper's total marks;
//! - a summary panel, *Questions*: the outline of questions and parts with
//!   their numbers, the start of their text and their marks, each row
//!   leading to where it is written;
//! - commands that insert a question and a question with parts;
//! - the variant names its stylesheet gives a meaning: `exam` as *Paper*
//!   in blue and `markscheme` as *Mark scheme* in orange.

use ecow::EcoVec;
use folio_component::{
    ColumnValue, CommandAction, CommandDecl, LocaleString, StatusItemDecl, StudioContributions,
    SummaryColumn, SummaryPanelDecl, VariantRoleDecl,
};

use crate::elements::{MARKS, PART, QUESTION};
use crate::marks::{TOTAL, TOTAL_MARKS};
use crate::name;

/// The colour of the paper: blue.
pub const PAPER_COLOUR: [u8; 3] = [0x2f, 0x5b, 0xd3];
/// The colour of the mark scheme: orange.
pub const MARKSCHEME_COLOUR: [u8; 3] = [0xb4, 0x54, 0x0a];

/// The exam's Studio contributions.
pub fn contributions() -> StudioContributions {
    let mut studio = StudioContributions::new();
    studio.status_items = EcoVec::from([StatusItemDecl::new(
        name(TOTAL_MARKS),
        name("studio-marks"),
        name(TOTAL_MARKS),
    )]);
    studio.summary_panels = EcoVec::from([SummaryPanelDecl::new(
        name("questions"),
        name("studio-questions"),
        [name(QUESTION), name(PART)],
    )
    .column(SummaryColumn::new(
        name("studio-number"),
        ColumnValue::Number,
    ))
    .column(SummaryColumn::new(name("studio-text"), ColumnValue::Text))
    .column(SummaryColumn::new(
        name("studio-marks"),
        // A question's total, from its own marks or its parts'; a part's
        // own marks.
        ColumnValue::Field(EcoVec::from([name(TOTAL), name(MARKS)])),
    ))]);
    studio.commands = EcoVec::from([
        CommandDecl::new(
            name("insert-question"),
            name("insert-question"),
            CommandAction::Insert(name(QUESTION)),
        ),
        CommandDecl::new(
            name("insert-question-with-parts"),
            name("insert-question-with-parts"),
            CommandAction::Insert(name("question-with-parts")),
        ),
    ]);
    studio.variant_roles = EcoVec::from([
        VariantRoleDecl::new(name("exam"), name("studio-paper"), PAPER_COLOUR),
        VariantRoleDecl::new(
            name("markscheme"),
            name("studio-markscheme"),
            MARKSCHEME_COLOUR,
        ),
    ]);
    studio
}

/// The words of the exam's Studio contributions, in English and Polish.
pub fn locale_strings() -> EcoVec<LocaleString> {
    EcoVec::from([
        LocaleString::new("en", name("studio-marks"), "Marks"),
        LocaleString::new("pl", name("studio-marks"), "Punkty"),
        LocaleString::new("en", name("studio-questions"), "Questions"),
        LocaleString::new("pl", name("studio-questions"), "Zadania"),
        LocaleString::new("en", name("studio-number"), "No."),
        LocaleString::new("pl", name("studio-number"), "Nr"),
        LocaleString::new("en", name("studio-text"), "Text"),
        LocaleString::new("pl", name("studio-text"), "Treść"),
        LocaleString::new("en", name("studio-paper"), "Paper"),
        LocaleString::new("pl", name("studio-paper"), "Arkusz"),
        LocaleString::new("en", name("studio-markscheme"), "Mark scheme"),
        LocaleString::new("pl", name("studio-markscheme"), "Klucz odpowiedzi"),
    ])
}
