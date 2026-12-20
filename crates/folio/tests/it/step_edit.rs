//! Editing a deck's steps and a live region's samples (`folio::step_edit`,
//! SPEC §10.7, #154), on the acceptance lesson: what the step strip shows,
//! a control moved to another step, its steps written, its effect set in
//! a stylesheet or on the element, and a region's samples rewritten, every
//! build then clean.

use std::path::{Path, PathBuf};

use folio::loader::Loader;
use folio::step_edit::{self, Change, Control, StepEditError};
use folio::{Name, Target, World};

/// The acceptance lesson, read as `folio build` reads it.
fn lesson() -> World {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/lesson");
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

fn slides() -> Name {
    Name::new("slides").unwrap()
}

fn text(world: &World) -> String {
    world.source("main.fol").unwrap().text().to_owned()
}

fn apply(world: &mut World, change: &Change) {
    let mut text = world.source(&change.path).unwrap().text().to_owned();
    text.replace_range(change.range.clone(), &change.text);
    world.set_source(&change.path, &text).unwrap();
}

fn controls(world: &World) -> Vec<Control> {
    step_edit::deck_steps(world, Target::Pdf, Some(&slides()))
        .unwrap()
        .unwrap()
        .into_iter()
        .flat_map(|s| s.controls)
        .collect()
}

/// The control whose element is written at the first `needle` of the
/// lesson (a call's place starts after its `#`).
fn control(world: &World, needle: &str) -> Control {
    let at = text(world).find(needle).unwrap() + 1;
    controls(world)
        .into_iter()
        .filter(|c| c.place.as_ref().is_some_and(|p| p.range.contains(&at)))
        .min_by_key(|c| c.place.as_ref().unwrap().range.len())
        .unwrap_or_else(|| panic!("a control at {needle}"))
}

fn errors(world: &World) -> Vec<String> {
    let mut out = Vec::new();
    for (variant, target) in [
        ("slides", Target::Pdf),
        ("slides", Target::Pptx),
        ("handout", Target::Pdf),
    ] {
        let variant = Name::new(variant).unwrap();
        let checked = folio::check(world, target, Some(&variant)).unwrap();
        for d in checked.diagnostics.iter().filter(|d| d.is_error()) {
            out.push(format!("{variant} {target:?}: {}", d.message));
        }
    }
    out
}

#[test]
fn the_strip_lists_each_slides_steps_and_controls() {
    let world = lesson();
    let deck = step_edit::deck_steps(&world, Target::Pdf, Some(&slides()))
        .unwrap()
        .unwrap();
    assert!(deck.len() >= 15, "{} slides", deck.len());
    assert!(deck.iter().any(|s| s.steps >= 3));
    assert!(deck.iter().any(|s| s.transition.is_some()));
    let kinds: Vec<&str> = deck
        .iter()
        .flat_map(|s| &s.controls)
        .map(|c| c.kind)
        .collect();
    for kind in ["pause", "only", "uncover", "alert", "reveal"] {
        assert!(kinds.contains(&kind), "{kind} in {kinds:?}");
    }
    let uncover = control(&world, "#uncover(\"3-\")[The vertical");
    assert_eq!(uncover.kind, "uncover");
    assert_eq!(uncover.steps, "3-");
    assert_eq!(uncover.first, 3);
    let spec = uncover.spec.as_ref().unwrap();
    assert_eq!(spec.field, "on");
    assert_eq!(spec.text, "\"3-\"");
    assert_eq!(&text(&world)[spec.range.clone()], "\"3-\"");
    assert_eq!(uncover.entrance.as_deref(), Some("wipe(from-left) 400ms"));
    // A pause has no specification to rewrite.
    let pause = deck
        .iter()
        .flat_map(|s| &s.controls)
        .find(|c| c.kind == "pause")
        .unwrap();
    assert!(pause.spec.is_none());
}

#[test]
fn steps_effects_and_samples_are_edited_without_source() {
    let mut world = lesson();
    let variant = slides();

    // A badge dragged from step 3 to step 2, then its steps written.
    let uncover = control(&world, "#uncover(\"3-\")[The vertical");
    let place = uncover.place.unwrap();
    let moved = step_edit::move_to(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        place.range.clone(),
        2,
    )
    .unwrap();
    assert_eq!(moved.text, "\"2-\"");
    assert_eq!(moved.label, "Move to step 2");
    apply(&mut world, &moved);
    assert!(text(&world).contains("#uncover(\"2-\")[The vertical"));
    assert_eq!(control(&world, "#uncover(\"2-\")[The vertical").steps, "2-");

    let at = text(&world).find("#uncover(\"2-\")[The vertical").unwrap();
    let range = at..at + 10;
    let set = step_edit::set_steps(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        range.clone(),
        "2-3",
    )
    .unwrap();
    apply(&mut world, &set);
    assert!(text(&world).contains("#uncover(\"2-3\")[The vertical"));
    let refused = step_edit::set_steps(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        range.clone(),
        "3-2",
    );
    assert!(matches!(refused, Err(StepEditError::BadSteps(_))));
    // A range moved keeps its length.
    let moved = step_edit::move_to(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        range.clone(),
        4,
    )
    .unwrap();
    assert_eq!(moved.text, "\"4-5\"");

    // A pause cannot be moved by its steps.
    let pause_at = text(&world).find("#pause").unwrap();
    let refused = step_edit::move_to(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        pause_at..pause_at + 6,
        3,
    );
    assert!(
        matches!(refused, Err(StepEditError::NotWritten("pause"))),
        "{refused:?}"
    );

    // An alert's effect, set on its element (local mode: a tracked override).
    let alert_at = text(&world).find("#alert(\"3\", class: \"key\")").unwrap();
    let change = folio::style_edit::format_element(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        alert_at..alert_at + 6,
        "emphasis-effect",
        Some("bold"),
    )
    .unwrap();
    for file in &change.files {
        apply(
            &mut world,
            &Change {
                path: file.path.clone(),
                range: file.range.clone(),
                text: file.text.to_string(),
                label: String::new(),
            },
        );
    }
    let alert = control(&world, "class: \"key\"");
    assert_eq!(alert.emphasis.as_deref(), Some("bold"));

    // The live region's samples: read, rewritten, taken away and added.
    let live_at = text(&world).find("#live(").unwrap();
    let region = live_at..live_at + 5;
    let found = step_edit::samples(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        region.clone(),
    )
    .unwrap();
    assert_eq!(found.params, ["angle", "speed"]);
    let sample = |pairs: &[(&str, &str)]| -> step_edit::Sample {
        pairs
            .iter()
            .map(|(n, v)| ((*n).into(), (*v).to_owned()))
            .collect()
    };
    assert_eq!(
        found.samples.unwrap(),
        vec![sample(&[("angle", "30")]), sample(&[("angle", "60")])]
    );
    let new = [
        sample(&[("angle", "20"), ("speed", "15")]),
        sample(&[("angle", "70")]),
    ];
    let change = step_edit::set_samples(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        region.clone(),
        &new,
    )
    .unwrap();
    apply(&mut world, &change);
    assert!(
        text(&world).contains("samples: ((angle: 20, speed: 15), (angle: 70)), (angle, speed) =>")
    );
    let found = step_edit::samples(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        region.clone(),
    )
    .unwrap();
    assert_eq!(found.samples.unwrap(), new);
    // A name the region does not take, and a value that is not a literal.
    let bad = step_edit::set_samples(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        region.clone(),
        &[sample(&[("height", "2")])],
    );
    assert!(matches!(bad, Err(StepEditError::BadSample(_))));
    let bad = step_edit::set_samples(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        region.clone(),
        &[sample(&[("angle", "x + 1")])],
    );
    assert!(matches!(bad, Err(StepEditError::BadSample(_))));

    let removed = step_edit::set_samples(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        region.clone(),
        &[],
    )
    .unwrap();
    apply(&mut world, &removed);
    assert!(
        text(&world).contains("#live(reserve: (100%, 8cm), (angle, speed) =>"),
        "{}",
        &text(&world)[live_at..live_at + 60]
    );
    let one = [sample(&[("angle", "40")])];
    let added = step_edit::set_samples(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        region,
        &one,
    )
    .unwrap();
    apply(&mut world, &added);
    let found = step_edit::samples(
        &world,
        Target::Pdf,
        Some(&variant),
        "main.fol",
        live_at..live_at + 5,
    )
    .unwrap();
    assert_eq!(found.samples.unwrap(), one.to_vec());

    // Every build is clean after the edits.
    assert_eq!(errors(&world), Vec::<String>::new());
}

#[test]
fn a_sliders_form_edits_its_range_and_default() {
    let world = lesson();
    let at = text(&world).find("#slider(\"angle\"").unwrap() + 1;
    let found =
        folio::inspect::inspect(&world, Target::Pdf, Some(&slides()), "main.fol", at..at + 6)
            .unwrap()
            .unwrap();
    assert_eq!(found.element.name.name.as_str(), "slider");
    let form = folio::affordance::form(&world, &found, "pl");
    let labels: Vec<(&str, &str)> = form
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.label.as_str()))
        .collect();
    assert_eq!(
        &labels[..7],
        [
            ("name", "Nazwa wejścia"),
            ("label", "Podpis"),
            ("min", "Minimum"),
            ("max", "Maksimum"),
            ("step", "Krok"),
            ("value", "Wartość domyślna"),
            ("unit", "Jednostka"),
        ]
    );
    let value = form.fields.iter().find(|f| f.name == "value").unwrap();
    assert_eq!(value.widget.kind(), "number");
    assert_eq!(value.written.as_ref().unwrap().text, "45");
}

/// A one-slide deck in memory.
fn small(main: &str) -> World {
    let mut world =
        World::new("[components]\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n")
            .unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

#[test]
fn steps_by_the_pause_counter_and_a_paused_control_keep_their_meaning() {
    let main = "#slide[\n#uncover(\"+-\")[A]\n#uncover(\"+-\")[B]\n#pause\n#only(\"3\")[Hint]\n]\n";
    let world = small(main);
    let all = step_edit::deck_steps(&world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .remove(0)
        .controls;
    // `+` follows the controls before it: not offered for rewriting.
    let a = main.find("#uncover").unwrap();
    assert!(matches!(
        step_edit::move_to(&world, Target::Pdf, None, "main.fol", a + 2..a + 2, 2),
        Err(StepEditError::NotWritten(_))
    ));
    // An element after a pause: its own control, not the pause's, moves.
    let only = main.find("#only").unwrap();
    assert!(all.iter().any(|c| c.kind == "only" && c.spec.is_some()));
    let moved =
        step_edit::move_to(&world, Target::Pdf, None, "main.fol", only + 2..only + 2, 4).unwrap();
    assert_eq!(moved.text, "\"4\"");
}

#[test]
fn samples_are_added_after_a_trailing_comma_and_spreads_are_kept_to_the_source() {
    let main = "#slider(\"angle\", min: 10, max: 80, value: 45)\n#slide[\n#slider(\"angle\", min: 10, max: 80, value: 45)\n#live(\n  reserve: (100%, 3cm),\n  (angle) => [Angle #angle.],\n)\n]\n";
    let main = &main[main.find("#slide").unwrap()..];
    let mut world = small(main);
    let at = main.find("#live").unwrap() + 2;
    let change = step_edit::set_samples(
        &world,
        Target::Pdf,
        None,
        "main.fol",
        at..at,
        &[vec![("angle".into(), "30".into())]],
    )
    .unwrap();
    apply(&mut world, &change);
    assert!(
        text(&world).contains("(angle) => [Angle #angle.], samples: ((angle: 30),)\n)"),
        "{}",
        text(&world)
    );
    let found = step_edit::samples(&world, Target::Pdf, None, "main.fol", at..at).unwrap();
    assert_eq!(
        found.samples,
        Some(vec![vec![("angle".into(), "30".into())]])
    );
    // An escape in a string is refused rather than written broken.
    assert!(matches!(
        step_edit::set_samples(
            &world,
            Target::Pdf,
            None,
            "main.fol",
            at..at,
            &[vec![("angle".into(), "\"C:\\\"".into())]],
        ),
        Err(StepEditError::BadSample(_))
    ));

    // A spread in a sample: not offered as literals.
    let spread = "#slide[\n#slider(\"angle\", min: 10, max: 80, value: 45)\n#let base = (angle: 20)\n#live(reserve: (100%, 3cm), samples: ((..base, angle: 30),), (angle) => [Angle #angle.])\n]\n";
    let world = small(spread);
    let at = spread.find("#live").unwrap() + 2;
    let found = step_edit::samples(&world, Target::Pdf, None, "main.fol", at..at).unwrap();
    assert_eq!(found.samples, None);
}
