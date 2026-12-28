//! Completion (SPEC §12.3): what may be written at a place, read from the
//! text before it, so that what is half typed still completes.

use folio::World;
use folio::complete::{self, ItemKind};

use super::support::manifest;

const MANIFEST: &str = manifest!("[components]\nexam = {}\n\n", "lang = \"en-GB\"\n");

fn labels(world: &World, text: &str) -> Vec<String> {
    complete::complete(world, "main.fol", text.len())
        .map(|c| c.items.into_iter().map(|i| i.label.to_string()).collect())
        .unwrap_or_default()
}

#[test]
fn fields_complete_in_open_and_closed_calls() {
    let mut world = World::new(MANIFEST).unwrap();
    for text in [
        "#figure(",
        "#figure(placement: top, ",
        "#figure(cap",
        "= A\n\n#figure(placement: top, ca",
        "#figure(placement: \"top\", ",
    ] {
        world.set_source("main.fol", text).unwrap();
        let found = labels(&world, text);
        assert!(found.contains(&"caption".to_owned()), "{text:?}: {found:?}");
        if text.contains("placement:") {
            assert!(
                !found.contains(&"placement".to_owned()),
                "{text:?}: {found:?}"
            );
        }
    }
    // A closed call, the cursor before its `)`.
    let text = "#figure()[A]";
    world.set_source("main.fol", text).unwrap();
    let found = complete::complete(&world, "main.fol", 8).unwrap();
    assert!(
        found
            .items
            .iter()
            .any(|i| i.label == "caption" && i.kind == ItemKind::Field)
    );
    assert_eq!(found.items[0].insert, format!("{}: ", found.items[0].label));
    // Inside the body, no field.
    let found = complete::complete(&world, "main.fol", 11);
    assert!(
        found.as_ref().is_none_or(|c| c.items.is_empty()),
        "{found:?}"
    );
}

#[test]
fn a_component_element_completes_unqualified_and_qualified() {
    let mut world = World::new(MANIFEST).unwrap();
    let text = "#ques";
    world.set_source("main.fol", text).unwrap();
    let found = labels(&world, text);
    assert!(found.contains(&"question".to_owned()), "{found:?}");
    let text = "#exam.pa";
    world.set_source("main.fol", text).unwrap();
    assert_eq!(labels(&world, text), ["exam.part"]);
    let text = "#question(";
    world.set_source("main.fol", text).unwrap();
    assert!(labels(&world, text).contains(&"marks".to_owned()));
}

/// What a stylesheet completes, past comments, in `@export theme` and
/// render blocks, and straight after a property's `:`.
#[test]
fn stylesheet_places_are_read_past_comments_and_blocks() {
    let manifest = format!("{MANIFEST}styles = [\"s.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let mut offered = |text: &str| -> Vec<String> {
        world.set_source("s.fsty", text).unwrap();
        complete::complete(&world, "s.fsty", text.len())
            .map(|c| c.items.into_iter().map(|i| i.label.to_string()).collect())
            .unwrap_or_default()
    };
    // A comment before an `@variant` block: selectors there.
    let found = offered("$ink: #000;\n// Exam only\n@variant exam {\n  fig");
    assert!(found.contains(&"figure".to_owned()), "{found:?}");
    // The compound a `:not(..)` leaves out, and the child in one.
    let found = offered("paragraph:not(fig");
    assert_eq!(found, ["figure"]);
    let found = offered("paragraph:not(.a):not(:has(fig");
    assert_eq!(found, ["figure"]);
    // A comment with a colon in a rule's block: properties still.
    let found = offered("figure {\n  // Note: spacing\n  space-be");
    assert_eq!(found, ["space-before"]);
    // Straight after the colon.
    let found = offered("paragraph {\n  align:ce");
    assert_eq!(found, ["center"]);
    // The theme's slots, and tokens for their values.
    let found = offered("$ink: #000;\n@export theme {\n  acc");
    assert!(found.contains(&"accent1".to_owned()), "{found:?}");
    assert!(!found.contains(&"figure".to_owned()), "{found:?}");
    let found = offered("$ink: #000;\n@export theme {\n  accent1: $");
    assert_eq!(found, ["$ink"]);
    // A render template is code: nothing.
    let found = offered("render figure {\n  box(fi");
    assert!(found.is_empty(), "{found:?}");
    // A slide layout: what places its areas, and its values.
    let layout = "slide-layout \"Pair\" {\n  body: area(5%, 5%, 40%, 90%);\n  ";
    assert_eq!(offered(&format!("{layout}al")), ["align-areas"]);
    assert_eq!(
        offered(&format!("{layout}align-areas: ")),
        ["auto", "start", "center", "end"]
    );
    let found = offered(&format!("{layout}body {{\n  align-con"));
    assert_eq!(found, ["align-content"]);
    // A selector that only starts like `render` is a rule.
    let found = offered("renderer {\n  space-be");
    assert_eq!(found, ["space-before"]);
}

/// A `#` in a link or escaped completes nothing.
#[test]
fn a_hash_in_a_link_completes_nothing() {
    let mut world = World::new(MANIFEST).unwrap();
    for text in ["See https://example.org/page#", "A \\#"] {
        world.set_source("main.fol", text).unwrap();
        let found = complete::complete(&world, "main.fol", text.len());
        assert!(
            found.as_ref().is_none_or(|c| c.items.is_empty()),
            "{text}: {found:?}"
        );
    }
}

const SWITCHES: &str = "[switches]\naudience = [\"student\", \"teacher\"]\n\
                        answers = [\"none\", \"appendix\"]\n\n[variants.handout]\ntargets = [\"pdf\"]\n\n\
                        [variants.key]\ntargets = [\"pdf\"]\naudience = \"teacher\"\n";

/// Variants, switches and their values, wherever a condition names them
/// (SPEC §6.1): content, scripts, stylesheets and scoped rules.
#[test]
fn conditions_complete() {
    let mut world = World::new(&format!("{MANIFEST}\n{SWITCHES}")).unwrap();
    let mut found = |path: &str, text: &str, after: &str| {
        world
            .set_source(path, &format!("{text}{after}"))
            .unwrap_or_else(|e| panic!("{e}"));
        complete::complete(&world, path, text.len())
            .map(|c| c.items.into_iter().map(|i| i.insert.to_string()).collect())
            .unwrap_or_default()
    };
    let mut content = |text: &str, after: &str| -> Vec<String> { found("main.fol", text, after) };
    assert_eq!(content("#in-variant(aud", ")[a]"), ["audience: "]);
    assert_eq!(
        content("#in-variant(audience: \"", "\")[a]"),
        ["student", "teacher"]
    );
    assert_eq!(
        content("#except-variant(audience: (\"student\", \"t", "\"))[a]"),
        ["teacher"]
    );
    assert_eq!(content("#in-variant(\"", "\")[a]"), ["handout", "key"]);
    assert_eq!(content("#in-variant(\"key\", \"h", "\")[a]"), ["handout"]);
    assert_eq!(
        content("#if switch.", " == \"none\" [a]"),
        ["switch.audience", "switch.answers"]
    );
    assert_eq!(content("#switch.an", ""), ["switch.answers"]);
    assert_eq!(
        content("#if switch.answers == \"", "\" [a]"),
        ["none", "appendix"]
    );
    assert_eq!(content("#if variant == \"k", "\" [a]"), ["key"]);
    // Not after the string, in text, nor in another string.
    assert!(content("#in-variant(\"key\"", ")[a]").is_empty());
    assert!(content("#if variant == \"key\"", " [a]").is_empty());
    assert!(content("The @variant ", "").is_empty());
    assert!(
        content("See @variant-table. #figure(caption: [a], ", ")[b]")
            .contains(&"placement: ".to_owned())
    );
    assert!(content("Flip the switch.", "").is_empty());
    assert!(content("#let a = \"", "\"").is_empty());
    assert_eq!(
        content("#rule @variant[aud", "=teacher] heading { color: red; }"),
        ["audience="]
    );

    assert_eq!(
        content("#rule @variant[audience=\"", "\"] heading { color: red; }"),
        ["student", "teacher"]
    );

    let mut sheet = |text: &str| -> Vec<String> { found("s.fsty", text, "") };
    assert_eq!(sheet("@variant "), ["handout", "key"]);
    assert_eq!(sheet("@variant["), ["audience=", "answers="]);
    assert_eq!(sheet("@variant[audience="), ["student", "teacher"]);
    assert_eq!(sheet("@variant key, [answers=ap"), ["appendix"]);
    assert!(sheet("heading[level=").is_empty());
    assert!(sheet("// rules for @variant\nfig").contains(&"figure".to_owned()));
    assert!(sheet("@variant[audience=teacher] { fig").contains(&"figure".to_owned()));
}

/// The parts that hold a marker and a trailer (D-2050-1, D-2054-1).
#[test]
fn the_parts_of_markers_and_trailers_complete_in_stylesheets() {
    let mut world = World::new(MANIFEST).unwrap();
    for (text, expected) in [
        ("enum-item > mark", "marker"),
        ("heading > trail", "trailer"),
        ("heading { trailer-position: be", "below"),
    ] {
        world.set_source("main.fsty", text).unwrap();
        let found: Vec<String> = complete::complete(&world, "main.fsty", text.len())
            .map(|c| c.items.into_iter().map(|i| i.label.to_string()).collect())
            .unwrap_or_default();
        assert!(found.contains(&expected.to_owned()), "{text:?}: {found:?}");
    }
}

/// After a `:` in a selector, the pseudo-classes that may stand there.
#[test]
fn pseudo_classes_complete_in_selectors() {
    let mut world = World::new(manifest!(
        "[components]\nexam = {}\ninputs = {}\n\n",
        "styles = [\"s.fsty\"]\n"
    ))
    .unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let mut offered = |text: &str| -> Option<Vec<String>> {
        world.set_source("s.fsty", text).unwrap();
        let found = complete::complete(&world, "s.fsty", text.len())?;
        Some(found.items.iter().map(|i| i.insert.to_string()).collect())
    };
    let all = [
        "first", "last", "nth(", "nth-col(", "nth-row(", "header", "has(", "not(", "step(",
    ];
    for text in [
        "paragraph:",
        ":",
        "figure > caption:",
        "question.hard[marks=\"2\"]:",
        "#{fig:ball}:",
        "$ink: #000;\nparagraph { color: $ink; }\n@variant exam {\n  heading:not(.a):",
    ] {
        assert_eq!(
            offered(text).as_deref(),
            Some(&all.map(String::from)[..]),
            "{text:?}"
        );
    }
    let some = |labels: &[&str]| Some(labels.iter().map(|&l| l.to_owned()).collect());
    assert_eq!(offered("cell:nth-"), some(&["nth-col(", "nth-row("]));
    assert_eq!(offered("page:"), some(&["first", "left", "right", "not("]));
    assert_eq!(offered("page.landscape:l"), some(&["left"]));
    assert_eq!(offered("page:not(:"), some(&["first", "left", "right"]));
    // What may not stand in a `:not(..)` or a `:has(..)`.
    assert_eq!(
        offered("paragraph:not(:n"),
        some(&["nth(", "nth-col(", "nth-row("])
    );
    assert_eq!(offered("paragraph:has(figure:"), some(&["not("]));
    // The states of a component's element come first.
    let states = offered("slider:").unwrap();
    assert!(
        states.contains(&"dragging".to_owned()) && states[0] != "first",
        "{states:?}"
    );
    assert_eq!(offered("inputs.slider:drag"), some(&["dragging"]));
    // A selector that names no element takes none.
    assert_eq!(offered(":drag"), some(&[]));
    assert_eq!(offered("paragraph:has(slider:drag"), some(&["dragging"]));
    assert_eq!(offered("slider:not(:drag"), some(&[]));
    assert_eq!(offered("paragraph:drag"), some(&[]));
    // Not a selector's.
    assert_eq!(offered("$ink:"), None);
    assert_eq!(offered("@import \"a:"), None);
    assert_eq!(offered("// Note:"), None);
    assert_eq!(offered("/* Note:"), None);
}
