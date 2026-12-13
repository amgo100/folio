//! Sampled frames of animations (SPEC §10.3, D-1295-1): `animation-frames`
//! on `animate` samples its function in the Style stage, and every state
//! is laid out in one box, the union of the states' boxes.

use folio::{Diagnostic, Severity, Target, World};

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; }}\n{style}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

fn messages(world: &World, severity: Severity) -> Vec<String> {
    diagnostics(world)
        .into_iter()
        .filter(|d| d.severity == severity)
        .map(|d| d.message.to_string())
        .collect()
}

/// A ball that moves 6cm to the right over 2s, alone in its drawing, so
/// that each state's box is the ball's.
const BALL: &str = "Before.\n\n#animate(to: 2s, t => [\n  \
    #draw(alt: \"A ball moving right.\")[\n    \
      #shape(circle((t / 1s * 3, 0), 0.5))\n  ]\n])\n\nAfter.\n";

/// The width of the first drawing laid out, in points, and how many other
/// states share its box.
fn drawing(world: &World) -> (f64, usize) {
    let text = folio::text(world, Target::Pdf, None).unwrap().unwrap();
    let lines = folio::lines(world, Target::Pdf, None).unwrap().unwrap();
    let object = text
        .paragraphs
        .iter()
        .flat_map(|p| &p.objects)
        .find(|o| o.drawing.is_some())
        .expect("a drawing")
        .clone();
    let states = object.drawing.as_ref().unwrap().states.len();
    (lines.maths.object(&object).unwrap().0.width.to_pt(), states)
}

#[test]
fn without_frames_the_final_state_has_its_own_box() {
    let w = world("", BALL);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (width, states) = drawing(&w);
    assert_eq!(states, 0);
    // The ball, 1cm across.
    assert!((width - 28.35).abs() < 1.0, "{width}");
}

#[test]
fn frames_share_the_box_of_the_union_of_the_states() {
    let w = world("animate { animation-frames: 4; }\n", BALL);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (width, states) = drawing(&w);
    // The states at 0s, 0.5s, 1s and 1.5s beside the final one.
    assert_eq!(states, 4);
    // From the ball at 0cm to the ball at 6cm, 7cm across.
    assert!((width - 7.0 * 28.35).abs() < 1.0, "{width}");
}

#[test]
fn a_scaled_drawing_scales_every_state_alike() {
    let w = world(
        "animate { animation-frames: 4; }\ndraw { width: 7cm; }\n",
        BALL,
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (width, _) = drawing(&w);
    // The union of the states spans 7cm, at the scale of one unit to the
    // centimetre, as one drawing of them all would.
    assert!((width - 7.0 * 28.35).abs() < 1.0, "{width}");
}

#[test]
fn the_number_of_frames_is_checked() {
    for (style, expected) in [
        ("animate { animation-frames: 1; }", "not 1"),
        ("animate { animation-frames: 61; }", "not 61"),
        ("animate { animation-frames: auto; }", "animation-frames"),
    ] {
        let w = world(style, BALL);
        let errors = messages(&w, Severity::Error);
        assert_eq!(errors.len(), 1, "{style}: {errors:?}");
        assert!(errors[0].contains(expected), "{style}: {errors:?}");
        // The animation shows its final state in its own box.
        assert_eq!(drawing(&w).1, 0);
    }
}

#[test]
fn frames_elsewhere_have_no_effect() {
    let w = world("doc { animation-frames: 6; }\n", BALL);
    let warnings = messages(&w, Severity::Warning);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("`animation-frames` has no effect here"),
        "{warnings:?}"
    );
    assert_eq!(drawing(&w).1, 0);
}

#[test]
fn states_that_are_not_drawings_keep_their_own_boxes() {
    let w = world(
        "animate { animation-frames: 3; }\n",
        "#animate(to: 2s, t => [Time: #t])\n",
    );
    let warnings = messages(&w, Severity::Warning);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("the states of this animation are not each one drawing"),
        "{warnings:?}"
    );
    // The final state is what the page shows.
    let compiled = folio::compile(&w, Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    let text = folio_pdf::extract_text(&pdf).unwrap().pages.join(" ");
    assert!(text.contains("Time: 2.0s"), "{text}");
    assert!(!text.contains("Time: 0.0s"), "{text}");
}

#[test]
fn a_failing_state_is_reported_and_leaves_the_final_state() {
    // The function fails before its end: at 0s, it divides by zero.
    let w = world(
        "animate { animation-frames: 2; }\n",
        "#animate(from: 0s, to: 2s, t => [\n  \
           #draw(alt: \"A ball.\")[#shape(circle((1 / (t / 1s), 0), 0.5))]\n])\n",
    );
    let errors = messages(&w, Severity::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(drawing(&w).1, 0);
}

#[test]
fn a_state_that_reads_the_variant_is_sampled_per_variant() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.wide]\ntargets = [\"pdf\"]\n\n[variants.narrow]\ntargets = [\"pdf\"]\n";
    let mut w = World::new(manifest).unwrap();
    w.set_source("styles/main.fsty", "animate { animation-frames: 2; }\n")
        .unwrap();
    w.set_source(
        "main.fol",
        "#animate(to: 2s, t => [\n  \
           #let far = if variant == \"wide\" { 6 } else { 2 }\n  \
           #draw(alt: \"A ball.\")[#shape(circle((t / 1s * far / 2, 0), 0.5))]\n])\n",
    )
    .unwrap();
    for (variant, units) in [("wide", 7.0), ("narrow", 3.0)] {
        let name = folio::Name::new(variant).unwrap();
        let text = folio::text(&w, Target::Pdf, Some(&name)).unwrap().unwrap();
        let lines = folio::lines(&w, Target::Pdf, Some(&name)).unwrap().unwrap();
        let object = text
            .paragraphs
            .iter()
            .flat_map(|p| &p.objects)
            .find(|o| o.drawing.is_some())
            .unwrap()
            .clone();
        let width = lines.maths.object(&object).unwrap().0.width.to_pt();
        assert!((width - units * 28.35).abs() < 1.0, "{variant}: {width}");
    }
}

#[test]
fn rules_match_every_state_as_they_match_the_final_one() {
    // A child rule reaches the drawing of every state, which stands where
    // the final state does.
    let w = world(
        "animate { animation-frames: 4; }\nanimate > draw { width: 7cm; }\n",
        BALL,
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (width, states) = drawing(&w);
    assert_eq!(states, 4);
    assert!((width - 7.0 * 28.35).abs() < 1.0, "{width}");
}

#[test]
fn an_animation_the_build_does_not_show_is_not_sampled() {
    // At 0s the function divides by zero; the build leaves the animation
    // out, so nothing samples it.
    let w = world(
        "animate { animation-frames: 2; }\n.answer { display: none; }\n",
        "Before.\n\n#animate(class: \"answer\", from: 0s, to: 2s, t => [\n  \
           #draw(alt: \"A ball.\")[#shape(circle((1 / (t / 1s), 0), 0.5))]\n])\n",
    );
    assert!(
        messages(&w, Severity::Error).is_empty(),
        "{:?}",
        diagnostics(&w)
    );
}

#[test]
fn states_too_far_apart_keep_their_own_boxes() {
    // At 0s the ball is 20,000 units away, more than a drawing may span.
    let w = world(
        "animate { animation-frames: 2; }\n",
        "#animate(from: 0s, to: 2s, t => [\n  \
           #draw(unit: 1pt, alt: \"A ball.\")[#shape(circle((20000 - t / 1s * 10000, 0), 5))]\n])\n",
    );
    let warnings = messages(&w, Severity::Warning);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("the states of this animation together would be more than"),
        "{warnings:?}"
    );
    // The final state, in its own box.
    let (width, _) = drawing(&w);
    assert!((width - 10.0).abs() < 1.0, "{width}");
}

/// The acceptance lesson (SPEC §15) with six frames of its projectile's
/// animation in its slides (#1322): seven states, the state at `from` and
/// six frames, in one box. (The graph that grows beside it is a plot, which
/// sampled states do not draw.)
#[test]
fn the_lesson_samples_six_frames_of_its_animation() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/lesson");
    let mut loader = folio::loader::Loader::new(&dir).unwrap();
    let mut w = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut w, &mut warnings).unwrap();
    let deck = std::fs::read_to_string(dir.join("styles/deck.fsty")).unwrap();
    w.set_source(
        "styles/deck.fsty",
        &format!("{deck}\nanimate.flight {{ animation-frames: 6; }}\n"),
    )
    .unwrap();
    let slides = folio::Name::new("slides").unwrap();
    let compiled = folio::compile(&w, Target::Pdf, Some(&slides)).unwrap();
    let problems: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("animation"))
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    let text = folio::text(&w, Target::Pdf, Some(&slides))
        .unwrap()
        .unwrap();
    let states: Vec<usize> = text
        .paragraphs
        .iter()
        .flat_map(|p| &p.objects)
        .filter_map(|o| o.drawing.as_ref())
        .map(|d| d.states.len())
        .filter(|n| *n > 0)
        .collect();
    // One animation, its final state shown with six others beside it.
    assert_eq!(states, [6]);
}
