//! A value of content with shared parts is checked in time that does not
//! grow with the parts it shares (#491): `a = (a, a)` forty times makes a
//! value of 2^40 items, which a walk of every item never finishes.

use std::time::{Duration, Instant};

use folio::{Severity, Target, World};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
"#;

/// The errors of a build of this content, and how long it took.
fn build(text: &str) -> (Vec<String>, Duration) {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", text).unwrap();
    let start = Instant::now();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let errors = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    (errors, start.elapsed())
}

/// Content that doubles a list `n` times and gives it to `field`.
fn doubled(n: usize, field: &str) -> String {
    let mut text = String::from("#let a = (rgb(\"000000\"),)\n");
    for _ in 0..n {
        text.push_str("#let a = (a, a)\n");
    }
    text.push_str(&format!("#figure({field})[]\n"));
    text
}

#[test]
fn shared_nested_values_of_overrides_are_checked_quickly() {
    for field in [
        "override: (padding: a)",
        "override: (border: a)",
        "override: (show-only: a)",
        "placement: a",
        "override: (counter-reset: a)",
    ] {
        let (errors, took) = build(&doubled(40, field));
        assert!(took < Duration::from_secs(20), "{field}: {took:?}");
        assert!(
            errors.iter().any(|e| e.starts_with("wrong value for")),
            "{field}: {errors:?}"
        );
    }
}

/// Content in a list is still walked: a label given twice there is found.
#[test]
fn labels_in_shared_lists_of_content_are_still_found() {
    let text = "#let c = [#strong[Cell] <twice>]\n#let row = (c, c)\n#grid(rows: (row,))\n";
    let (errors, _) = build(text);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("label `<twice>` is used twice")),
        "{errors:?}"
    );
}

/// The leak check of a strict project walks the shared value quickly too.
#[test]
fn the_leak_check_walks_shared_values_quickly() {
    let manifest = format!("{MANIFEST}\n[formatting]\nmode = \"strict\"\n");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source("main.fol", &doubled(40, "override: (padding: a)"))
        .unwrap();
    let start = Instant::now();
    let _ = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

/// The deepest value a property reads, a list of `repeat(..)` of
/// `minmax(..)` tracks, is within the limit, from content and from a
/// stylesheet alike.
#[test]
fn the_deepest_track_list_is_accepted() {
    let (errors, _) = build(
        "#grid(column-tracks: (repeat(2, minmax(2cm, 1fr)), 1fr))[#cell[a] #cell[b] #cell[c]]\n",
    );
    assert_eq!(errors, Vec::<String>::new());
    let manifest = format!("{MANIFEST}styles = [\"main.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "main.fsty",
            "grid { column-tracks: repeat(2, minmax(2cm, 1fr)), 1fr; }\n",
        )
        .unwrap();
    world
        .set_source("main.fol", "#grid[#cell[a] #cell[b] #cell[c]]\n")
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(errors, Vec::<String>::new());
}

/// Content shared without limit in a field that holds style values, which
/// no document shows, is not walked (D-735-1): an `override` entry, a
/// hint and a property of `#styled`.
#[test]
fn shared_content_in_style_fields_is_not_walked() {
    let doubled_content = |field: &str| {
        let mut text = String::from("#let a = ([#strong[x] <l>],)\n");
        for _ in 0..40 {
            text.push_str("#let a = (a, a)\n");
        }
        text.push_str(&format!("{field}\n"));
        text
    };
    for field in [
        "#figure(override: (padding: a))[]",
        "#figure(placement: a)[]",
        "#styled(padding: a)[Text]",
    ] {
        let (errors, took) = build(&doubled_content(field));
        assert!(took < Duration::from_secs(20), "{field}: {took:?}");
        assert!(
            !errors.iter().any(|e| e.contains("is used twice")),
            "{field}: {errors:?}"
        );
    }
    // A strict project's leak check skips them too.
    let manifest = format!("{MANIFEST}\n[formatting]\nmode = \"strict\"\n");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "main.fol",
            &doubled_content("#figure(override: (padding: a))[]"),
        )
        .unwrap();
    let start = Instant::now();
    let _ = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

/// `folio query` writes a field too large to write as a placeholder, with
/// a warning, rather than 2^40 items (D-735-1).
#[test]
fn query_writes_a_value_too_large_as_a_placeholder() {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source("main.fol", &doubled(40, "override: (padding: a)"))
        .unwrap();
    let build = folio::BuildKey {
        variant: None,
        version: None,
        target: Target::Pdf,
    };
    let query = folio::query::Query::new(&world, "figure").unwrap();
    let start = Instant::now();
    let queried = folio::query::run(&world, &build, &query).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
    let matches = queried.matches.unwrap();
    assert_eq!(
        matches[0].fields["override"],
        serde_json::json!("<value too large to write>")
    );
    assert!(
        queried.diagnostics.iter().any(|d| d
            .message
            .starts_with("the field `override` is too large to write")),
        "{:?}",
        queried.diagnostics
    );
    // Many elements sharing one value share the budget of the build too.
    let mut text = String::from("#let a = (1,)\n");
    for _ in 0..16 {
        text.push_str("#let a = (a, a)\n");
    }
    text.push_str("#for i in range(40) [#figure(override: (padding: a))[]]\n");
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", &text).unwrap();
    let queried = folio::query::run(&world, &build, &query).unwrap();
    let matches = queried.matches.unwrap();
    assert_eq!(matches.len(), 40);
    let written = matches
        .iter()
        .filter(|m| m.fields["override"] != serde_json::json!("<value too large to write>"))
        .count();
    assert!(written > 0 && written < 40, "{written}");
    // A value within the budget is written in full.
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source("main.fol", &doubled(3, "override: (padding: a)"))
        .unwrap();
    let queried = folio::query::run(&world, &build, &query).unwrap();
    assert_ne!(
        queried.matches.unwrap()[0].fields["override"],
        serde_json::json!("<value too large to write>")
    );
}

/// A deck walks shared values once too (#928): the Sequence stage collects
/// the elements of each slide's fields, and a handout looks for what
/// `handout: "keep"` keeps, through lists and dictionaries.
#[test]
fn a_deck_walks_shared_values_quickly() {
    let deck = format!(
        "{}\n#slide[Text. #only(\"1\")[Gone.]\n\n#pause\n\nMore.]\n",
        doubled(40, "override: (padding: a)")
    );
    let (errors, took) = build(&deck);
    assert!(took < Duration::from_secs(20), "deck: {took:?}");
    assert!(
        errors.iter().any(|e| e.starts_with("wrong value for")),
        "deck: {errors:?}"
    );

    // A handout flattens the slide, which has steps, so it looks for what
    // `handout: "keep"` keeps, and warns of the `#only` it leaves out.
    let manifest = format!("{MANIFEST}styles = [\"handout.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source("handout.fsty", "doc { animation: flatten; }\n")
        .unwrap();
    world.set_source("main.fol", &deck).unwrap();
    let start = Instant::now();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(20), "handout: {took:?}");
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("flattened to its last step")),
        "the handout path ran: {:?}",
        compiled.diagnostics
    );
}
