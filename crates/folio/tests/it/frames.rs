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

/// A world of the project in `tests/corpus/<name>`, read as the loader
/// reads it, with `extra` appended to the stylesheet `sheet`.
fn corpus(name: &str, sheet: &str, extra: &str) -> World {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let mut loader = folio::loader::Loader::new(&dir).unwrap();
    let mut w = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut w, &mut warnings).unwrap();
    if !extra.is_empty() {
        let text = std::fs::read_to_string(dir.join(sheet)).unwrap();
        w.set_source(sheet, &format!("{text}\n{extra}\n")).unwrap();
    }
    w
}

fn variant(name: &str) -> Option<folio::Name> {
    Some(folio::Name::new(name).unwrap())
}

fn deck(world: &World, name: &str) -> folio::Pages {
    folio::deck_pages(world, Target::Pdf, variant(name).as_ref())
        .unwrap()
        .unwrap()
}

/// A step as its label writes it: a, b … z, aa, ab.
fn letters(mut n: u32) -> String {
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    out.iter().rev().collect()
}

/// Each page's label, as the PDF writes it.
fn labels(pages: &folio::Pages) -> Vec<String> {
    pages
        .labels
        .iter()
        .map(|label| {
            let mut out = label.slide.to_string();
            if let Some(step) = label.step {
                out.push_str(&letters(step));
            }
            if let Some(sample) = label.sample {
                out.push_str(&format!("-s{sample}"));
            }
            if let Some(frame) = label.frame {
                out.push_str(&format!("-f{frame}"));
            }
            out
        })
        .collect()
}

/// Where each run of text of a page stands, by its text, and the boxes of
/// drawings it holds, by their location, with whether each is an artifact
/// and what it draws.
#[derive(Default)]
struct Seen {
    text: Vec<(String, f64, f64)>,
    boxes: Vec<(folio_component::Location, bool, String)>,
}

fn seen(fragment: &folio::Fragment) -> Seen {
    fn walk(fragment: &folio::Fragment, x: f64, y: f64, artifact: bool, out: &mut Seen) {
        for (at, item) in &fragment.items {
            let (x, y) = (x + at.x.to_pt(), y + at.y.to_pt());
            match item {
                folio::FragmentItem::Group(group) => {
                    let artifact = artifact || group.artifact;
                    if group.location() != folio_component::Location::DETACHED
                        && group
                            .items
                            .iter()
                            .any(|(_, i)| matches!(i, folio::FragmentItem::Shape { .. }))
                    {
                        out.boxes
                            .push((group.location(), artifact, format!("{:?}", group.items)));
                    }
                    walk(group, x, y, artifact, out);
                }
                folio::FragmentItem::Text(run) => {
                    let text: String = run
                        .glyphs
                        .iter()
                        .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                        .collect();
                    out.text.push((text, x, y));
                }
                _ => {}
            }
        }
    }
    let mut out = Seen::default();
    walk(fragment, 0.0, 0.0, false, &mut out);
    out
}

/// Where the run of text that starts with `start` stands on a page.
fn place_of(seen: &Seen, start: &str) -> (f64, f64) {
    seen.text
        .iter()
        .find(|(text, _, _)| text.starts_with(start))
        .map(|(_, x, y)| (*x, *y))
        .unwrap_or_else(|| panic!("no {start:?} in {:?}", seen.text))
}

fn frames_labels(n: u32, prefix: &str) -> Vec<String> {
    (1..=n).map(|k| format!("{prefix}-f{k}")).collect()
}

/// The corpus project `frames` (SPEC §10.3): the first slide's animation
/// starts on its second step, after which come its six frame pages; the
/// second's starts on a click, so on its one step, the first that shows it.
#[test]
fn frame_pages_follow_the_start_step_s_page() {
    let w = corpus("frames", "", "");
    let pages = deck(&w, "slides");
    let mut expected = vec!["1a".to_string(), "1b".into()];
    expected.extend(frames_labels(6, "1b"));
    expected.push("1c".into());
    expected.push("2".into());
    expected.extend(frames_labels(6, "2"));
    assert_eq!(labels(&pages), expected);
    // Frames are not steps: the written PDF labels them so.
    let compiled = folio::compile(&w, Target::Pdf, variant("slides").as_ref()).unwrap();
    let pdf = compiled.output.expect("a PDF");
    let count = pdf.windows(11).filter(|w| w == b"/Type/Page/").count();
    assert_eq!(count, expected.len());
    assert!(pdf.windows(4).any(|w| w == b"1b-f"));
}

/// Each page of the run shows its own state in the same box, so the text
/// under the drawing stays where it is; the drawing is tagged once, on
/// the last page that shows its final state, and is an artifact
/// everywhere else.
#[test]
fn frames_keep_the_slide_s_layout_and_tag_the_drawing_once() {
    let w = corpus("frames", "", "");
    let pages = deck(&w, "slides");
    let labels = labels(&pages);
    let at = |label: &str| labels.iter().position(|l| l == label).unwrap();
    let seen: Vec<Seen> = pages.pages.iter().map(|p| seen(&p.fragment)).collect();
    // The sentence under the drawing, from the start step's page to the
    // next step's.
    let under = place_of(&seen[at("1b")], "It lands");
    for page in at("1b")..=at("1c") {
        assert_eq!(place_of(&seen[page], "It lands"), under, "{}", labels[page]);
    }
    // Each page of the run draws something else, the last the final state
    // as the next step does.
    let drawn = |page: usize| {
        let boxes = &seen[page].boxes;
        assert_eq!(boxes.len(), 1, "{}: {boxes:?}", labels[page]);
        boxes[0].clone()
    };
    let states: Vec<String> = (at("1b")..=at("1c")).map(|p| drawn(p).2).collect();
    for pair in states[..7].windows(2) {
        assert_ne!(pair[0], pair[1]);
    }
    assert_eq!(states[6], states[7], "the last frame is the final state");
    // Tagged on 1c alone.
    let tagged: Vec<&str> = (0..pages.pages.len())
        .filter(|&p| seen[p].boxes.iter().any(|(_, artifact, _)| !artifact))
        .filter(|&p| pages.labels[p].slide == 1)
        .map(|p| labels[p].as_str())
        .collect();
    assert_eq!(tagged, ["1c"]);
    // On the second slide, after its frames, the last frame page.
    let tagged: Vec<&str> = (0..pages.pages.len())
        .filter(|&p| seen[p].boxes.iter().any(|(_, artifact, _)| !artifact))
        .filter(|&p| pages.labels[p].slide == 2)
        .map(|p| labels[p].as_str())
        .collect();
    assert_eq!(tagged, ["2-f6"]);
}

/// Handouts, flattened slides and decks off the PDF show the final state
/// alone, on no frame page.
#[test]
fn handouts_and_flattened_slides_have_no_frame_pages() {
    let w = corpus("frames", "", "");
    let handout = deck(&w, "handout");
    assert!(handout.labels.iter().all(|l| l.frame.is_none()));
    let w = corpus(
        "frames",
        "styles/frames.fsty",
        "doc { animation: flatten; }",
    );
    let pages = deck(&w, "slides");
    assert_eq!(labels(&pages), ["1", "2"]);
}

/// Animations that start on the same step share one run of frame pages,
/// as many as the most frames among them; one of fewer frames shows frame
/// ⌈k · n / m⌉ on page k of m.
#[test]
fn animations_on_one_step_share_a_run() {
    let ball = |class: &str| {
        format!(
            "#animate(class: \"{class}\", to: 2s, start: on-step(1), t => [\n  \
             #draw(alt: \"A ball.\")[#shape(circle((t / 1s * 3, 0), 0.5))]\n])\n\n"
        )
    };
    let w = world(
        "animate { animation-frames: 4; }\nanimate.two { animation-frames: 2; }\n",
        &format!("#slide[\n{}{}]\n", ball("two"), ball("four")),
    );
    let pages = folio::deck_pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(labels(&pages), ["1", "1-f1", "1-f2", "1-f3", "1-f4"]);
    let seen: Vec<Seen> = pages.pages.iter().map(|p| seen(&p.fragment)).collect();
    // The first animation, of two frames, shows frame 1 on pages 1 and 2
    // of the run and frame 2, its final state, on 3 and 4.
    let first = |page: usize| seen[page].boxes[0].2.clone();
    assert_eq!(first(1), first(2));
    assert_eq!(first(3), first(4));
    assert_ne!(first(2), first(3));
    // The second, of four, a new frame on each.
    let second = |page: usize| seen[page].boxes[1].2.clone();
    for pair in (1..=4).collect::<Vec<_>>().windows(2) {
        assert_ne!(second(pair[0]), second(pair[1]));
    }
}

/// The acceptance lesson (SPEC §15) with `animate { animation-frames: 6; }`
/// (#1323): six frame pages after its animation's step page, with the
/// sentence under the drawing in the same place on each.
#[test]
fn the_lesson_has_six_frame_pages_after_its_animation_s_step() {
    let w = corpus(
        "lesson",
        "styles/deck.fsty",
        "animate { animation-frames: 6; }",
    );
    let pages = deck(&w, "slides");
    let labels = labels(&pages);
    let frames: Vec<usize> = (0..labels.len())
        .filter(|&p| pages.labels[p].frame.is_some())
        .collect();
    assert_eq!(frames.len(), 6, "{labels:?}");
    let step = frames[0] - 1;
    let prefix = labels[step].clone();
    assert_eq!(
        frames
            .iter()
            .map(|&p| labels[p].clone())
            .collect::<Vec<_>>(),
        frames_labels(6, &prefix)
    );
    // The text after the drawing stands where it does on the step's page.
    let seen: Vec<Seen> = pages.pages[step..=frames[5]]
        .iter()
        .map(|p| seen(&p.fragment))
        .collect();
    let last = seen[0]
        .text
        .last()
        .expect("text on the step's page")
        .clone();
    for page in &seen {
        assert_eq!(place_of(page, &last.0), (last.1, last.2));
    }
}

/// A sampled state is selected as the final state is: what the variant
/// does not show stays off its frame pages, which the leak check checks.
#[test]
fn frames_show_only_what_the_variant_shows() {
    let mut w = corpus("frames", "", "");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/frames");
    let text = std::fs::read_to_string(dir.join("main.fol")).unwrap();
    let ball = "class: \"ball\")\n";
    assert!(text.contains(ball));
    let text = text.replacen(
        ball,
        &format!(
            "{ball}      #label((0, 0), [Start #in-variant(\"handout\")[secretword alpha beta \
             gamma delta epsilon zeta]])\n"
        ),
        1,
    );
    w.set_source("main.fol", &text).unwrap();
    let compiled = folio::compile(&w, Target::Pdf, variant("slides").as_ref()).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let pages = deck(&w, "slides");
    assert!(pages.labels.iter().any(|l| l.frame.is_some()));
    for page in &pages.pages {
        let seen = seen(&page.fragment);
        assert!(seen.text.iter().all(|(t, _, _)| !t.contains("secretword")));
    }
}

/// What a step hides of a drawing stays hidden in its sampled states, on
/// the page of the step it starts on and on its frame pages.
#[test]
fn a_step_hides_its_primitives_in_every_state() {
    let w = world(
        "animate { animation-frames: 2; }\n",
        "#slide[\n#animate(to: 2s, start: on-step(1), t => [\n  \
         #draw(alt: \"A ball.\")[#shape(circle((t / 1s * 3, 0), 0.5)) \
         #only(\"2\")[#shape(rect((0, 2), (1, 3)))]]\n])\n\n#pause\n\nMore.\n]\n",
    );
    let pages = folio::deck_pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(labels(&pages), ["1a", "1a-f1", "1a-f2", "1b"]);
    // Each shape is drawn as a fill and a stroke.
    let shapes: Vec<usize> = pages
        .pages
        .iter()
        .map(|page| {
            let seen = seen(&page.fragment);
            seen.boxes[0].2.matches("Shape").count()
        })
        .collect();

    assert_eq!(shapes[0], shapes[1]);
    assert_eq!(shapes[1], shapes[2]);
    assert!(shapes[3] > shapes[2], "{shapes:?}");
}

/// An animation named to start on a step before the slide shows it starts
/// where it is first shown, with its frames after that step's page.
#[test]
fn an_animation_shown_after_its_start_step_starts_where_it_is_shown() {
    let w = world(
        "animate { animation-frames: 2; }\n",
        &format!(
            "#slide[\nFirst.\n\n#pause\n\n{}]\n",
            "#animate(to: 2s, start: on-step(1), t => [\n  \
         #draw(alt: \"A ball.\")[#shape(circle((t / 1s * 3, 0), 0.5))]\n])\n"
        ),
    );
    let pages = folio::deck_pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(labels(&pages), ["1a", "1b", "1b-f1", "1b-f2"]);
}

/// An animation named to start on a step after the last that shows it has
/// no frame pages, and shows its final state, tagged.
#[test]
fn an_animation_hidden_when_it_would_start_keeps_its_final_state() {
    let w = world(
        "animate { animation-frames: 2; }\n",
        &format!(
            "#slide[\n#only(\"1-2\")[{}]\n\nOne. #pause Two. #pause Three.\n]\n",
            "#animate(to: 2s, start: on-step(3), t => [\n  \
             #draw(alt: \"A ball.\")[#shape(circle((t / 1s * 3, 0), 0.5))]\n])\n"
        ),
    );
    let pages = folio::deck_pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(labels(&pages), ["1a", "1b", "1c"]);
    let boxes: Vec<Vec<(folio_component::Location, bool, String)>> = pages
        .pages
        .iter()
        .map(|p| seen(&p.fragment).boxes)
        .collect();
    // The final state on both steps that show it, tagged on the last.
    assert_eq!(boxes[0][0].2, boxes[1][0].2);
    assert!(
        boxes[0][0].1 && !boxes[1][0].1,
        "{:?}",
        (boxes[0][0].1, boxes[1][0].1)
    );
    assert!(boxes[2].is_empty());
}

/// What Select warns of in an animation is warned of once, not once for
/// each of its sampled states.
#[test]
fn a_warning_in_an_animation_is_given_once() {
    let w = world(
        "animate { animation-frames: 4; }\n",
        "#animate(to: 2s, t => [\n  #draw(alt: \"A ball.\")[#shape(circle((t / 1s * 3, 0), 0.5)) \
         #in-variant(\"typo\")[#shape(rect((0, 2), (1, 3)))]]\n])\n",
    );
    let warnings: Vec<String> = messages(&w, Severity::Warning)
        .into_iter()
        .filter(|m| m.contains("typo"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

/// A step leaves a primitive's label out of the sampled states with the
/// primitive.
#[test]
fn a_step_hides_a_primitive_s_label_in_every_state() {
    let w = world(
        "animate { animation-frames: 2; }\n",
        "#slide[\n#animate(to: 2s, start: on-step(1), t => [\n  \
         #draw(alt: \"A ball.\")[#shape(circle((t / 1s * 3, 0), 0.5)) \
         #only(\"2\")[#arrow((0, 2), (1, 2), label: [vee])]]\n])\n\n#pause\n\nMore.\n]\n",
    );
    let pages = folio::deck_pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(labels(&pages), ["1a", "1a-f1", "1a-f2", "1b"]);
    let shows: Vec<bool> = pages
        .pages
        .iter()
        .map(|p| {
            seen(&p.fragment)
                .text
                .iter()
                .any(|(t, _, _)| t.contains("vee"))
        })
        .collect();
    assert_eq!(shows, [false, false, false, true]);
}
