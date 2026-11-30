//! `folio::query` (SPEC §12.1): the elements of a build that a selector
//! matches, with their fields and resolved numbers, on the corpus paper
//! written with the exam component.

use std::path::Path;

use folio::loader::Loader;
use folio::query::{self, Match, Query};
use folio::{BuildKey, Name, Target, World};

fn paper() -> World {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/paper");
    let mut loader = Loader::new(&root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    world
}

fn run(world: &World, variant: &str, text: &str) -> Vec<Match> {
    let build = BuildKey {
        variant: Some(Name::new(variant).unwrap()),
        version: None,
        target: Target::Pdf,
    };
    let query = Query::new(world, text).unwrap();
    let queried = query::run(world, &build, &query).unwrap();
    assert!(!queried.has_errors(), "{:?}", queried.diagnostics);
    queried.matches.unwrap()
}

fn numbers(matches: &[Match]) -> Vec<&str> {
    matches
        .iter()
        .map(|m| m.number.as_deref().unwrap_or("-"))
        .collect()
}

#[test]
fn finds_questions_with_their_marks_and_numbers() {
    let world = paper();
    let questions = run(&world, "exam", "question");
    assert_eq!(numbers(&questions), ["1", "2", "3"]);
    let first = &questions[0];
    assert_eq!(first.element, "exam.question");
    assert_eq!(first.label.as_deref(), Some("q:ball"));
    assert_eq!(first.counter.as_deref(), Some("exam.question"));
    assert_eq!(first.values, [1]);
    assert!(
        first
            .text
            .starts_with("A ball is thrown vertically upwards"),
        "{}",
        first.text
    );
    let location = first.location.as_ref().unwrap();
    assert_eq!(location.path, "main.fol");
    let marks: Vec<_> = questions
        .iter()
        .map(|q| q.fields.get("marks").cloned())
        .collect();
    assert_eq!(
        marks,
        [None, Some(serde_json::json!(4)), Some(serde_json::json!(1))]
    );
    // The exam computes each question's total (D-477-1): its own marks,
    // or else its parts'.
    let totals: Vec<_> = questions
        .iter()
        .map(|q| q.fields.get("total").cloned())
        .collect();
    assert_eq!(
        totals,
        [
            Some(serde_json::json!(5)),
            Some(serde_json::json!(4)),
            Some(serde_json::json!(1))
        ]
    );
    // Qualified, and as a list.
    assert_eq!(run(&world, "exam", "exam.question").len(), 3);
    assert_eq!(run(&world, "exam", "question, heading").len(), 5);
}

#[test]
fn numbers_parts_within_their_question() {
    let world = paper();
    let parts = run(&world, "exam", "part");
    assert_eq!(numbers(&parts), ["(a)", "(b)", "(a)", "(b)", "(i)", "(ii)"]);
    // The part counter counts within its question and its part.
    assert_eq!(parts[5].values, [2]);
    assert_eq!(parts[5].counter.as_deref(), Some("exam.part"));
    // Selectors match as in stylesheets.
    assert_eq!(numbers(&run(&world, "exam", "part part")), ["(i)", "(ii)"]);
    // A question's body starts with its text, so a part is never first.
    assert_eq!(
        numbers(&run(&world, "exam", "question > part:first")),
        Vec::<&str>::new()
    );
    assert_eq!(
        numbers(&run(&world, "exam", "question > part:last")),
        ["(b)", "(b)"]
    );
    assert_eq!(
        numbers(&run(&world, "exam", "part[marks>=2]")),
        ["(a)", "(b)", "(a)"]
    );
    assert_eq!(
        numbers(&run(&world, "exam", "part + part")),
        ["(b)", "(b)", "(ii)"]
    );
    assert_eq!(
        numbers(&run(&world, "exam", "question:has(part)")),
        ["1", "2"]
    );
    assert_eq!(numbers(&run(&world, "exam", "#{q:ball}")), ["1"]);
    // A previous sibling is seen with its position and children.
    assert_eq!(
        numbers(&run(&world, "exam", "heading + question")),
        ["1", "3"]
    );
    assert_eq!(
        numbers(&run(&world, "exam", "question:has(part) + question")),
        ["2"]
    );
    assert_eq!(
        numbers(&run(&world, "exam", "part:first + part")),
        Vec::<&str>::new()
    );
    assert_eq!(
        numbers(&run(&world, "exam", "part:nth(2) + part")),
        ["(b)", "(b)", "(ii)"]
    );
}

#[test]
fn finds_what_the_variant_shows() {
    let world = paper();
    let marks = |variant| run(&world, variant, "mark").len();
    assert_eq!(marks("markscheme"), 10);
    assert_eq!(marks("exam"), 0);
    // The group's numbers are the same in each variant.
    assert_eq!(
        numbers(&run(&world, "markscheme", "question")),
        ["1", "2", "3"]
    );
}

/// `:nth-col(n)` needs the columns the style stage computes from a grid's
/// `column-tracks`, which a query does not have: it is refused with a
/// reason and a selector that does work, not as if there were no tables.
#[test]
fn refuses_columns_with_a_hint() {
    let error = Query::check("cell:nth-col(2)").unwrap_err();
    assert!(error.message.contains("`:nth-col(n)`"), "{}", error.message);
    assert!(!error.message.contains("no tables"), "{}", error.message);
    assert!(
        error
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("grid > cell")),
        "{:?}",
        error.hint
    );

    // The selector the hint gives finds the grid's second cell.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#grid(column-tracks: 2)[\n  #cell[Alpha] #cell[Beta]\n  #cell[Gamma] #cell[Delta]\n]\n",
        )
        .unwrap();
    let build = BuildKey {
        variant: None,
        version: None,
        target: Target::Pdf,
    };
    let query = Query::new(&world, "grid > cell:nth(2)").unwrap();
    let queried = query::run(&world, &build, &query).unwrap();
    assert!(!queried.has_errors(), "{:?}", queried.diagnostics);
    let texts: Vec<_> = queried
        .matches
        .unwrap()
        .into_iter()
        .map(|m| m.text)
        .collect();
    assert_eq!(texts, ["Beta"]);
}
