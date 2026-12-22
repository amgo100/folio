//! Inputs built with `folio` (SPEC §10.6, §13.5): their captions on a
//! static target, in the document's language, the scope rules, and the
//! range lint.

use folio::{Diagnostic, Severity, Target, World};

fn manifest(lang: &str) -> String {
    format!(
        "[components]\ninputs = {{}}\nunits = {{}}\n\"@school/clock\" = {{ path = \"clock\" }}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"styles/main.fsty\"]\n"
    )
}

fn world_in(lang: &str, style: &str, text: &str) -> World {
    let mut world = World::new(&manifest(lang)).unwrap();
    super::clock::add(&mut world);
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn world(style: &str, text: &str) -> World {
    world_in("en", style, text)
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

/// The text of the written PDF, its words separated by single spaces:
/// quantities are set as inline formulas, which the text stage holds as
/// objects.
fn shown(world: &World) -> String {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    folio_pdf::extract_text(&pdf)
        .expect("the PDF reads back")
        .pages
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[track_caller]
fn shows(world: &World, phrases: &[&str]) {
    let text = shown(world);
    for phrase in phrases {
        assert!(text.contains(phrase), "{phrase:?} not in {text:?}");
    }
}

const CONTROLS: &str = "#slide[\n  \
    #slider(\"angle\", label: [Launch angle], min: 10, max: 80, step: 1, value: 45, unit: \"deg\")\n\n  \
    #stepper(\"n\", label: [Balls], min: 1, max: 9)\n\n  \
    #toggle(\"air\", label: [Air resistance], value: true)\n\n  \
    #choice(\"planet\", label: [Planet], options: (\"Earth\", \"Mars\"))\n\n  \
    #button(\"again\", label: [New sample]) <again>\n\n  \
    #slider(\"speed\", min: 5, max: 25, value: 12.5, unit: \"m s^-1\")\n]\n";

#[test]
fn controls_show_their_captions() {
    let w = world("", CONTROLS);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    shows(
        &w,
        &[
            "Launch angle: 45°",
            "Balls: 1",
            "Air resistance: on",
            "Planet: Earth",
            "New sample",
            "12.5",
        ],
    );
}

#[test]
fn captions_follow_the_language() {
    let w = world_in("pl", "", CONTROLS);
    // The language's word, and its decimal marker.
    shows(&w, &["Air resistance: wł.", "12,5"]);
}

#[test]
fn a_button_without_a_label_shows_its_name() {
    let w = world("", "#slide[#button(\"again\")]\n");
    shows(&w, &["again"]);
}

#[test]
fn a_stylesheet_caption_and_text() {
    let w = world(
        "slider { fallback: caption; }\ntoggle { fallback: \"Air: see the slide\"; }\n",
        "#slide[\n  #slider(\"a\", label: [Angle], min: 0, max: 90, value: 30, unit: \"deg\")\n\n  \
         #toggle(\"t\", label: [Air])\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    shows(&w, &["Angle: 30°", "Air: see the slide"]);
}

#[test]
fn inputs_stand_on_an_explicit_slide() {
    let w = world("", "#slider(\"a\", min: 0, max: 1)\n");
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("only a `#slide` can hold"));
    assert!(!found[0].span.is_detached());

    let w = world("", "#inputs[#toggle(\"t\")]\n");
    let found = errors(&w);
    assert!(
        found.iter().any(|d| d.message.contains("groups inputs")),
        "{found:?}"
    );

    // An input outside the slides of a deck is a handout note, on no
    // slide.
    let w = world("", "#slide[One.]\n\n#slider(\"a\", min: 0, max: 1)\n");
    assert!(
        errors(&w)
            .iter()
            .any(|d| d.message.contains("only a `#slide`")),
        "{:?}",
        errors(&w)
    );
}

#[test]
fn names_are_unique_in_a_scope() {
    let w = world(
        "",
        "#slide[\n  #slider(\"a\", min: 0, max: 1)\n  #toggle(\"a\")\n  \
         #inputs[#slider(\"a\", min: 0, max: 1) #toggle(\"b\")]\n  \
         #inputs[#toggle(\"b\")]\n]\n\n#slide[#toggle(\"a\")]\n",
    );
    let found = errors(&w);
    // Only the second `a` of the slide itself: an `#inputs` is a scope of
    // its own, and so is the next slide.
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("named `a`"));
    assert_eq!(found[0].related.len(), 1);
}

#[test]
fn values_fit_their_ranges() {
    let w = world(
        "",
        "#slide[\n  #slider(\"a\", min: 10, max: 80, value: 95)\n  \
         #stepper(\"b\", min: 5, max: 5)\n  \
         #choice(\"c\", options: (\"x\", \"y\"), value: \"z\")\n  \
         #slider(\"d\", min: 0, max: 1, step: 0)\n]\n",
    );
    let found = errors(&w);
    let messages: Vec<&str> = found.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(found.len(), 4, "{messages:?}");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("outside the range from 10 to 80"))
    );
    assert!(messages.iter().any(|m| m.contains("greater than `min`")));
    assert!(
        messages
            .iter()
            .any(|m| m.contains("not one of the options"))
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`step` must be greater than 0"))
    );
}

#[test]
fn a_button_starts_a_countdown() {
    let w = world(
        "",
        "#slide[\n  #button(\"go\", label: [Go]) <go>\n  #countdown(1min, start: on(<go>))\n  \
         #slider(\"a\", min: 0, max: 1) <a>\n  #countdown(1min, start: on(<a>))\n]\n",
    );
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .message
            .contains("`inputs.slider` publishes no press count")
    );
}

#[test]
fn a_slider_is_measured_at_its_extremes() {
    // The value starts at 5 but reaches 100, wider than `00`.
    let w = world(
        "slider { reserve: \"00\"; }\n",
        "#slide[#slider(\"a\", min: 0, max: 100, value: 5)]\n",
    );
    let found = diagnostics(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("to show `100`"), "{found:?}");
    // A choice at its longest option, a toggle at both words.
    let w = world(
        "choice { reserve: \"Earth\"; }\ntoggle { reserve: \"on\"; }\n",
        "#slide[\n  #choice(\"p\", options: (\"Earth\", \"Jupiter\"))\n  #toggle(\"t\")\n]\n",
    );
    let found = diagnostics(&w);
    let messages: Vec<&str> = found.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(found.len(), 2, "{messages:?}");
    assert!(messages.iter().any(|m| m.contains("`Jupiter`")));
    assert!(messages.iter().any(|m| m.contains("`off`")));
    // A button's text does not change: nothing to check.
    let w = world(
        "button { reserve: 1pt; }\n",
        "#slide[#button(\"b\", label: [Again])]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
}

#[test]
fn content_shared_by_two_places_is_checked_in_each() {
    // One list of controls given to a slide and to the text outside it:
    // the copy outside is found, though the slide's was walked first.
    let w = world(
        "",
        "#let row = ([#toggle(\"a\")],)\n\
         #slide[#grid(rows: (row,))]\n\n#grid(rows: (row,))\n",
    );
    let found = errors(&w);
    assert!(
        found
            .iter()
            .any(|d| d.message.contains("only a `#slide` can hold")),
        "{found:?}"
    );
}

#[test]
fn stylesheets_address_the_controls_states() {
    let style = "slider:dragging { color: #c00000; }\n\
                 stepper:focused:dragging { color: #c00000; }\n\
                 button:disabled { color: #808080; }\n";
    let w = world(style, CONTROLS);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    // A toggle is never dragged: the state is not one of its own.
    let w = world("toggle:dragging { color: #c00000; }\n", CONTROLS);
    let found = diagnostics(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].severity, Severity::Warning);
    assert!(
        found[0].message.contains("no state `dragging`"),
        "{found:?}"
    );
    assert!(found[0].hints[0].contains("`:focused`"), "{found:?}");
    // State rules repaint only.
    let w = world("slider:focused { font-size: 20pt; }\n", CONTROLS);
    assert_eq!(errors(&w).len(), 1, "{:?}", diagnostics(&w));
}
