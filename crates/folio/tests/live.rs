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

const SAMPLED: &str = "#slide[\n  \
    #slider(\"angle\", label: [Angle], min: 10, max: 80, value: 45, unit: \"deg\")\n\n  \
    #live(samples: ((angle: 30), (angle: 60)), (angle) => [Range at #angle degrees.])\n]\n\n\
    #slide[Next.]\n";

#[test]
fn a_deck_shows_each_sample_on_a_page_of_its_own() {
    let w = world("", SAMPLED);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let shown = pages(&w);
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(shown[0].contains("Range at 45 degrees."), "{shown:?}");
    assert!(!shown[0].contains("30"), "{shown:?}");
    // The sample's value, in the region and in its input's caption.
    assert!(shown[1].contains("Range at 30 degrees."), "{shown:?}");
    assert!(shown[1].contains("Angle: 30°"), "{shown:?}");
    assert!(shown[2].contains("Range at 60 degrees."), "{shown:?}");
    assert!(shown[2].contains("Angle: 60°"), "{shown:?}");
    assert_eq!(shown[3], "Next.");
    // Labelled 1, 1-s1, 1-s2, 2.
    let labels: Vec<(u32, Option<u32>, Option<u32>)> = folio::deck_pages(&w, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .labels
        .iter()
        .map(|l| (l.slide, l.step, l.sample))
        .collect();
    assert_eq!(
        labels,
        [
            (1, None, None),
            (1, None, Some(1)),
            (1, None, Some(2)),
            (2, None, None)
        ]
    );
    // `live-static: default` shows the defaults alone.
    let w = world("live { live-static: default; }\n", SAMPLED);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    assert_eq!(pages(&w).len(), 2);
}

#[test]
fn a_sample_page_shows_the_last_step_its_region_is_on() {
    let w = world(
        "",
        "#slide[\n  #toggle(\"t\", label: [Drag])\n\n  First.\n\n  #only(\"2\")[\n    \
         #live(samples: ((t: true),), (t) => [Drag is #t.])\n  ]\n\n  #pause\n\n  Then.\n\n  \
         #pause\n\n  Last.\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let shown = pages(&w);
    // Steps a, b, c, then the sample at step 2, where the region is last.
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(shown[3].contains("Drag is true."), "{shown:?}");
    assert!(shown[3].contains("Drag: on"), "{shown:?}");
    assert!(shown[3].contains("Then."), "{shown:?}");
    assert!(!shown[3].contains("Last."), "{shown:?}");
}
