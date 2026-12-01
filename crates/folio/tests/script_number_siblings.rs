//! Numbers a script shows in markup are `script-number` elements (SPEC
//! §4.4), but selectors see past them as they see past text (D-648-1):
//! they are no element's sibling for `+`, `:first`, `:last` or `:nth(n)`,
//! no child for `:has(..)`, and `folio query` does not list them. Rules
//! that name `script-number` still style them.

use folio::query::{self, Query};
use folio::style::{NodeName, Styled, StyledNode};
use folio::{BuildKey, Target, World};
use folio_component::{Color, Value};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["main.fsty"]
"#;

const RED: Color = Color::rgb(0xd6, 0x27, 0x28);

fn world(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn styles(world: &World) -> Styled {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    folio::styles(world, Target::Pdf, None).unwrap().unwrap()
}

/// The colours of the elements of a name, in document order.
fn colours(styled: &Styled, element: &str) -> Vec<bool> {
    styled
        .nodes()
        .into_iter()
        .filter(
            |n: &&StyledNode| matches!(&n.name, NodeName::Element(q) if q.to_string() == element),
        )
        .map(|n| styled.value(n, "color") == Some(&Value::Color(RED)))
        .collect()
}

const TEXT: &str = "#strong[Q] #(3) #emph[note] #(4)\n";

#[test]
fn sibling_selectors_see_past_script_numbers() {
    for style in [
        "strong + emph { color: #d62728; }",
        "emph:last { color: #d62728; }",
        "emph:nth(2) { color: #d62728; }",
    ] {
        let styled = styles(&world(style, TEXT));
        assert_eq!(colours(&styled, "emph"), [true], "{style}");
    }
    let styled = styles(&world(
        "strong:first { color: #d62728; }",
        &format!("#(1) {TEXT}"),
    ));
    assert_eq!(colours(&styled, "strong"), [true]);
    // `:has(..)` sees no number as a child.
    let styled = styles(&world(
        "paragraph:has(script-number) { color: #d62728; } script-number { color: #000000; }",
        TEXT,
    ));
    assert_eq!(colours(&styled, "paragraph"), [false]);
}

#[test]
fn rules_that_name_script_numbers_still_style_them() {
    let styled = styles(&world("script-number { color: #d62728; }", TEXT));
    assert_eq!(colours(&styled, "script-number"), [true, true]);
    // Numbers count among the numbers beside them.
    for (style, expected) in [
        ("script-number:nth(2) { color: #d62728; }", [false, true]),
        ("script-number:first { color: #d62728; }", [true, false]),
        (
            "script-number + script-number { color: #d62728; }",
            [false, true],
        ),
    ] {
        let styled = styles(&world(style, TEXT));
        assert_eq!(colours(&styled, "script-number"), expected, "{style}");
    }
}

#[test]
fn query_does_not_list_script_numbers() {
    let world = world("", TEXT);
    let build = BuildKey {
        variant: None,
        version: None,
        target: Target::Pdf,
    };
    for (selector, expected) in [
        ("paragraph > emph:last", vec!["emph"]),
        ("script-number", vec![]),
        ("script-number:first", vec![]),
        ("strong + emph", vec!["emph"]),
    ] {
        let query = Query::new(&world, selector).unwrap();
        let matches = query::run(&world, &build, &query).unwrap().matches.unwrap();
        let names: Vec<&str> = matches.iter().map(|m| m.element.as_str()).collect();
        assert_eq!(names, expected, "{selector}");
    }
}

/// Two lists of siblings with the same ends and length but a different
/// middle count their ranks apart: the elements at their ends may be the
/// same values, inserted twice (#803).
#[test]
fn lists_with_the_same_ends_rank_their_own_children() {
    let text = "#let a = strong[A]\n\n#a #(3) #a\n\n#a #emph[x] #a\n";
    let styled = styles(&world("strong:nth(2) { color: #d62728; }", text));
    // The number is no sibling in the first paragraph, so its second
    // `strong` is second; the second paragraph's is third.
    assert_eq!(colours(&styled, "strong"), [false, true, false, false]);
    let styled = styles(&world("strong:nth(3) { color: #d62728; }", text));
    assert_eq!(colours(&styled, "strong"), [false, false, false, true]);
}
