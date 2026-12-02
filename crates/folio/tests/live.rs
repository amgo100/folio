//! Live regions on static targets (SPEC §10.6): their functions read the
//! inputs in scope and bound values, they are sealed, and a deck shows
//! each of their samples on a page of its own.

use folio::{Diagnostic, Severity, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";

fn world(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

fn errors(world: &World) -> Vec<Diagnostic> {
    diagnostics(world)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

/// The text of each page of the written PDF, its words separated by single
/// spaces.
fn pages(world: &World) -> Vec<String> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    folio_pdf::extract_text(&pdf)
        .expect("the PDF reads back")
        .pages
        .iter()
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

const SLIDE: &str = "#slide[\n  #slider(\"angle\", label: [Angle], min: 10, max: 80, value: 45)\n\n  \
    #toggle(\"air\", label: [Air])\n\n  \
    #live((angle, air) => [Range at #angle degrees, air #air.])\n]\n";

#[test]
fn a_region_shows_its_inputs_defaults() {
    let w = world("", SLIDE);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let shown = pages(&w).join(" ");
    assert!(shown.contains("Range at 45 degrees, air false."), "{shown}");
}

#[test]
fn parameters_name_inputs_in_scope_or_bindings() {
    let w = world(
        "",
        "#slide[\n  #slider(\"angle\", min: 0, max: 1)\n  #live((angel) => [x])\n]\n",
    );
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .message
            .contains("`angel` names no input in scope and no `bind:` entry"),
        "{found:?}"
    );
    assert!(found[0].hints.iter().any(|h| h.contains("`angle`")));
    // An input of an `#inputs` is in scope inside it only.
    let w = world(
        "",
        "#slide[\n  #inputs[#toggle(\"t\") #live((t) => [in])]\n  #live((t) => [out])\n]\n",
    );
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("`t` names no input"), "{found:?}");
    // A bound value: a countdown's time left, at its default.
    let w = world(
        "",
        "#slide[\n  #countdown(5min) <timer:task>\n  \
         #live(bind: (left: <timer:task>.remaining), (left) => [#left left])\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    assert!(
        pages(&w).join(" ").contains("300.0s left"),
        "{:?}",
        pages(&w)
    );
}

#[test]
fn a_region_is_sealed() {
    for (inner, what) in [
        ("#footnote[n]", "a note"),
        ("#strong[x] <here>", "a label"),
        ("= Head", "a heading"),
        ("#pause", "a step control"),
    ] {
        let w = world(
            "",
            &format!("#slide[\n  #toggle(\"t\")\n  #live((t) => [{inner}])\n]\n"),
        );
        let found = errors(&w);
        assert!(
            found
                .iter()
                .any(|d| d.message.contains(&format!("cannot hold {what}"))),
            "{inner}: {found:?}"
        );
    }
    let w = world("", "#slide[#live((t) => [x])[body]]\n");
    assert!(
        errors(&w)
            .iter()
            .any(|d| d.message.contains("takes no content")),
        "{:?}",
        errors(&w)
    );
}

#[test]
fn a_region_stands_on_an_explicit_slide() {
    let w = world("", "#live(() => [x])\n");
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .message
            .contains("only an explicit `#slide` can hold it"),
        "{found:?}"
    );
}
