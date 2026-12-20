//! The exam component of Folio (SPEC §13.1): question papers and their mark
//! schemes from one source.
//!
//! It adds, in the namespace `exam`:
//!
//! - **Elements** ([`elements`]): `question(marks)`, `part(marks)`,
//!   `answer(lines)`, `mark(code)` and `markscheme-note`. Questions count
//!   through the paper and parts are scoped to questions and parts, so they
//!   nest: *1*, *(a)*, *(i)*, *(ii)*, *(b)* (SPEC §4.5).
//! - **An aggregate** ([`marks`]): `total-marks`, the marks of the paper,
//!   which content shows with `#exam.total-marks()`. A question or part
//!   without marks of its own counts the marks of its parts.
//! - **Lints** ([`marks`]): a question's or part's marks must equal the sum
//!   of its parts' (`exam.marks-sum`), and an answer has 1 to
//!   [`MAX_LINES`] ruled lines (`exam.answer-lines`).
//! - **Templates** ([`templates`]): `markscheme-box` for answers, `badge`
//!   for mark codes and `markscheme-table` for questions and parts, and the
//!   default templates that set a question's trailer and a part's marks.
//! - **Slides** (D-1314-1): a question starts a slide when its paper is
//!   built as a deck, so a mark scheme built to PowerPoint is a deck of its
//!   questions, its answers revealed one per step.
//! - **Target mappings** ([`slides`]): on PPTX a question, a part, an
//!   answer and a note for the marker are their own text, set as
//!   paragraphs of the slide, without the grids of their templates (SPEC
//!   §13.1); in Word ([`word`]) questions and parts are items of one
//!   multi-level list, set by the default stylesheet's `@target docx`
//!   rules.
//! - **Page furniture** ([`furniture`]): `turn-over()` and
//!   `continuation-note()`, which a page's header or footer calls.
//! - **A default stylesheet** (`src/exam.fsty`): questions and parts
//!   numbered, answers shown as answer space and mark codes and notes
//!   hidden, except in the variant `markscheme`, which shows them (SPEC
//!   §6.2, §6.3).
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

pub mod affordances;
pub mod elements;
pub mod furniture;
pub mod marks;
pub mod slides;
pub mod studio;
pub mod templates;
pub mod word;

use ecow::{EcoString, EcoVec};
use folio_component::{
    AggregateDecl, Component, ComponentManifest, ComponentName, ComputedFieldDecl, Declarations,
    ExportBlock, FieldType, Instance, InstanceTree, LintDiagnostic, LintReads, MappingDecl, Name,
    PageView, ProjectTemplateDecl, SlideDecl, Target, Value,
};

/// The component's name, which is also its namespace.
pub const NAME: &str = "exam";

/// The most lines `#answer(lines: n)` sets as ruled lines: more than an A4
/// page holds at the default spacing. A larger number is a warning
/// (`exam.answer-lines`) and sets no lines.
pub const MAX_LINES: i64 = 40;

/// The default stylesheet, before the rules that `answer(lines)` needs
/// ([`stylesheet`]).
const SHEET: &str = include_str!("exam.fsty");

/// The exam component.
#[derive(Debug, Default, Copy, Clone)]
pub struct Exam;

impl Exam {
    /// The exam component.
    pub fn new() -> Self {
        Self
    }
}

impl Component for Exam {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`exam` is a component name"),
            version,
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.elements = elements::schemas();
        declarations.locale_strings = elements::locale_strings();
        declarations
            .locale_strings
            .extend(furniture::locale_strings());
        declarations
            .locale_strings
            .extend(affordances::locale_strings());
        declarations.locale_strings.extend(studio::locale_strings());
        declarations.furniture = furniture::declarations();
        declarations.templates = templates::templates();
        declarations.project_templates = EcoVec::from([project_template()]);
        declarations.stylesheet = Some(stylesheet());
        declarations.aggregates = EcoVec::from([
            AggregateDecl::new(name(marks::TOTAL_MARKS)).reading([name(elements::MARKS)])
        ]);
        // A question's total, from its own marks or its parts', which its
        // trailer shows (D-477-1).
        declarations.computed_fields = EcoVec::from([ComputedFieldDecl::new(
            name(elements::QUESTION),
            name(marks::TOTAL),
            FieldType::Number,
        )
        .reading([name(elements::MARKS)])]);
        declarations.lint_reads =
            LintReads::Fields(EcoVec::from([name(elements::MARKS), name(elements::LINES)]));
        // PowerPoint: questions, parts, answers and notes for the marker
        // are their own text (SPEC §13.1). Word: questions and parts are
        // items of one numbered list, through the default stylesheet's
        // `@target docx` rules ([`word`]).
        declarations.mappings = declarations
            .elements
            .iter()
            .map(|element| {
                let element = element.name.as_str();
                let targets = [
                    slides::mapped(element).then_some(Target::Pptx),
                    word::mapped(element).then_some(Target::Docx),
                ];
                MappingDecl::new(name(element), targets.into_iter().flatten())
            })
            .collect();
        // A question is a slide when its paper is built as a deck (SPEC
        // §13.1, D-1314-1): the paper, its mark scheme and its deck of
        // questions share one source.
        declarations.slides = EcoVec::from([SlideDecl::new(name(elements::QUESTION))]);
        // An editor's inspector forms, drag handle and insert menu (SPEC
        // §3.2, §12.4).
        declarations.affordances = affordances::declarations();
        declarations.insert_entries = affordances::insert_entries();
        // What it adds to an editor's window: the paper's marks, the
        // outline of questions, commands and its variants' roles (#1563).
        declarations.studio = studio::contributions();
        // The paper's total is its text on a slide and in Word (D-72-1).
        declarations.mappings.push(MappingDecl::new(
            name(marks::TOTAL_MARKS),
            [Target::Pptx, Target::Docx],
        ));
        declarations
    }

    fn lint(&self, view: &InstanceTree) -> EcoVec<LintDiagnostic> {
        marks::lint(view)
    }

    fn furniture(&self, function: &str, page: &PageView) -> Option<EcoString> {
        furniture::furniture(function, page)
    }

    fn aggregate(&self, name: &str, view: &InstanceTree) -> Option<Value> {
        match name {
            marks::TOTAL_MARKS => Some(marks::total(view)),
            _ => None,
        }
    }

    fn export(
        &self,
        element: &str,
        target: Target,
        instance: &Instance,
    ) -> Option<EcoVec<ExportBlock>> {
        slides::export(element, target, instance)
    }

    fn compute(&self, element: &str, field: &str, instance: &Instance) -> Option<Value> {
        match (element, field) {
            (elements::QUESTION, marks::TOTAL) => marks::question_total(instance),
            _ => None,
        }
    }
}

/// The default stylesheet: `src/exam.fsty`, then a rule for each number of
/// lines up to [`MAX_LINES`] that gives an answer with `lines: n` that many
/// ruled lines (`rule-lines`, SPEC §6.3), and the mark scheme's reset of
/// them, which must come after those rules.
pub fn stylesheet() -> EcoString {
    let mut sheet = EcoString::from(SHEET);
    sheet.push_str(
        "\n// `#answer(lines: n)` sets `rule-lines: n` (SPEC §6.3), for n up to the\n\
         // component's limit; the mark scheme shows the answer instead.\n",
    );
    for n in 1..=MAX_LINES {
        sheet.push_str(&format!("answer[lines={n}] {{ rule-lines: {n}; }}\n"));
    }
    sheet.push_str("@variant markscheme { answer[lines] { rule-lines: none; } }\n");
    sheet
}

/// A name the component spells out, which is always valid.
fn name(text: &str) -> Name {
    Name::new(text).expect("the component's names are identifiers")
}

/// The project template the component offers (SPEC §3.2, §12.1): `exam`, a
/// question paper and its mark scheme in a numbering group, which `folio
/// new exam` writes.
fn project_template() -> ProjectTemplateDecl {
    ProjectTemplateDecl::new(name("exam"), "a question paper and its mark scheme")
        .with_file("folio.toml", include_str!("../templates/exam/folio.toml"))
        .with_file("main.fol", include_str!("../templates/exam/main.fol"))
        .with_file(
            "styles/exam.fsty",
            include_str!("../templates/exam/styles/exam.fsty"),
        )
}
