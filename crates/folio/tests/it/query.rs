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
    // `:not` leaves out what its compound matches (D-1342-1).
    assert_eq!(
        numbers(&run(&world, "exam", "question:not(:has(part))")),
        ["3"]
    );
    assert_eq!(
        numbers(&run(&world, "exam", "part:not([marks>=2])")),
        ["(b)", "(i)", "(ii)"]
    );
    assert_eq!(
        numbers(&run(&world, "exam", "question > part:not(:last)")),
        ["(a)", "(a)"]
    );
    assert_eq!(
        numbers(&run(&world, "exam", "question:has(part:not([marks>=2]))")),
        ["2"]
    );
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

/// `:nth-col(n)` matches the cells a stylesheet rule `cell:nth-col(n)`
/// styles: the column each cell starts in, as the style stage places it
/// from the grid's `column-tracks` and the cells' spans (#644).
#[test]
fn columns_are_the_style_stages() {
    let mut world =
        World::new("[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n")
            .unwrap();
    world
        .set_source(
            "main.fol",
            "#grid(column-tracks: (1fr, 1fr, 1fr), header-rows: 1)[\n  #cell[a] #cell[b] #cell[c]\n  \
             #cell(colspan: 2)[d] #cell[e]\n  #cell[f] #cell[g] #cell[h]\n]\n",
        )
        .unwrap();
    let build = BuildKey {
        variant: None,
        version: None,
        target: Target::Pdf,
    };
    for (selector, expected) in [
        ("cell:nth-col(1)", vec!["a", "d", "f"]),
        ("cell:nth-col(2)", vec!["b", "g"]),
        ("cell:nth-col(3)", vec!["c", "e", "h"]),
        ("cell:nth-col(4)", vec![]),
        ("cell:nth-row(2)", vec!["d", "e"]),
        ("cell:header", vec!["a", "b", "c"]),
        ("cell:not(:header):nth-col(1)", vec!["d", "f"]),
    ] {
        let query = Query::new(&world, selector).unwrap();
        let queried = query::run(&world, &build, &query).unwrap();
        assert!(!queried.has_errors(), "{:?}", queried.diagnostics);
        let texts: Vec<String> = queried
            .matches
            .unwrap()
            .iter()
            .map(|m| m.text.clone())
            .collect();
        assert_eq!(texts, expected, "{selector}");
    }
    assert!(Query::check("cell:nth-col(0)").is_err());
    assert!(Query::check("cell:nth-row(0)").is_err());

    // Where the stylesheet tests columns too, and hides a cell, the query
    // finds the cells the rule styles: the hidden cell takes no column, so
    // the cells after it move one column back.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fsty",
            "cell.gone { display: none; }\ncell:nth-col(2) { color: #d62728; }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#grid(column-tracks: (1fr, 1fr))[\n  #cell(class: \"gone\")[a] #cell[b] #cell[c] #cell[d]\n]\n",
        )
        .unwrap();
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let red: Vec<String> = styled
        .nodes()
        .into_iter()
        .filter(
            |n| matches!(&n.name, folio::style::NodeName::Element(q) if q.to_string() == "cell"),
        )
        .filter(|n| {
            styled.value(n, "color")
                == Some(&folio_component::Value::Color(folio_component::Color::rgb(
                    0xd6, 0x27, 0x28,
                )))
        })
        .map(|n| format!("{:?}", n.location))
        .collect();
    let query = Query::new(&world, "cell:nth-col(2)").unwrap();
    let queried = query::run(&world, &build, &query).unwrap();
    let texts: Vec<String> = queried
        .matches
        .unwrap()
        .iter()
        .map(|m| m.text.clone())
        .collect();
    assert_eq!(texts, ["c"]);
    assert_eq!(red.len(), 1, "{red:?}");
}

/// A cell that a scoped rule of content hides takes no column, as one the
/// stylesheet hides does not (#787): the cells after it move one column
/// back, for `:nth-col(n)` rules and for queries alike.
#[test]
fn a_cell_a_scoped_rule_hides_takes_no_column() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", "cell:nth-col(1) { color: #d62728; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#styled[\n  #rule cell:nth(1) { display: none; }\n  \
             #grid(column-tracks: (1fr, 1fr))[\n    #cell[a] #cell[b] #cell[c]\n  ]\n]\n",
        )
        .unwrap();
    let build = BuildKey {
        variant: None,
        version: None,
        target: Target::Pdf,
    };
    let query = Query::new(&world, "cell:nth-col(1)").unwrap();
    let queried = query::run(&world, &build, &query).unwrap();
    assert!(!queried.has_errors(), "{:?}", queried.diagnostics);
    let texts: Vec<String> = queried
        .matches
        .unwrap()
        .iter()
        .map(|m| m.text.clone())
        .collect();
    assert_eq!(texts, ["b"]);
    // The stylesheet's rule styles the same cell.
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let red = folio_component::Value::Color(folio_component::Color::rgb(0xd6, 0x27, 0x28));
    let cells: Vec<bool> = styled
        .nodes()
        .into_iter()
        .filter(
            |n| matches!(&n.name, folio::style::NodeName::Element(q) if q.to_string() == "cell"),
        )
        .map(|n| styled.value(n, "color") == Some(&red))
        .collect();
    assert_eq!(cells, [false, true, false]);

    // A rule in the cell's own content hides it in the same way.
    world
        .set_source(
            "main.fol",
            "#grid(column-tracks: (1fr, 1fr))[\n  \
             #cell[#rule cell { display: none; }\n a] #cell[b] #cell[c]\n]\n",
        )
        .unwrap();
    let queried = query::run(&world, &build, &query).unwrap();
    let texts: Vec<String> = queried
        .matches
        .unwrap()
        .iter()
        .map(|m| m.text.clone())
        .collect();
    assert_eq!(texts, ["b"]);
}
