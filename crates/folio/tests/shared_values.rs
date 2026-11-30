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
