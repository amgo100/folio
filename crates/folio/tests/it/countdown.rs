//! A package's countdown, `text` in a line (SPEC §10.5, #1713): what it shows on a
//! static target, a stylesheet's `fallback` in its place, and the checks
//! of the triggers and published values that name them (§10.5).

use std::path::Path;

use folio::live::Dynamics;
use folio::{Diagnostic, Severity, Target, World};
use folio_component::{Abs, Point, PointerKind, SessionTime};
use folio_runtime::Session;

const MANIFEST: &str = "[components]\n\"@school/clock\" = { path = \"clock\" }\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";

fn world(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    super::clock::add(&mut world);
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

/// The text of the build's paragraphs.
fn paragraphs(world: &World) -> Vec<String> {
    folio::text(world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect()
}

#[test]
fn a_countdown_shows_its_time_on_a_static_target() {
    let w = world(
        "",
        "#slide[\n  #countdown(5min, start: on-step(2), warn-at: 1min) <timer:task>\n  \
         #countdown(90min)\n  #countdown(42.5s, start: manual, pausable: false)\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    assert_eq!(paragraphs(&w), ["05:00 1:30:00 00:43"]);
}

#[test]
fn a_stylesheet_fallback_takes_precedence() {
    let w = world(
        "@target pdf, pptx, docx {\n  countdown { fallback: text(\"5 minutes\"); }\n  \
         countdown.quiet { fallback: none; }\n}\n",
        "#slide[\n  Time: #countdown(5min)\n\n  Left: #countdown(1min, class: \"quiet\")\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    assert_eq!(paragraphs(&w), ["Time: 5 minutes", "Left: "]);
    // `text(..)` holds one string.
    let bad = world("countdown { fallback: text(5); }\n", "#countdown(1min)\n");
    assert!(
        diagnostics(&bad)
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("`text(..)` takes")),
        "{:?}",
        diagnostics(&bad)
    );
}

#[test]
fn a_countdown_takes_no_content_and_needs_a_duration() {
    let w = world("", "#countdown(5min)[Five minutes]\n");
    let found = diagnostics(&w);
    assert!(
        found.iter().any(|d| d.message.contains("takes no content")),
        "{found:?}"
    );
    let w = world("", "#countdown(start: manual)\n");
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("duration")),
        "{:?}",
        diagnostics(&w)
    );
    let w = world("", "#countdown(5)\n");
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.message.contains("expected a duration")),
        "{:?}",
        diagnostics(&w)
    );
}

#[test]
fn triggers_and_references_are_checked_against_signatures() {
    let w = world(
        "",
        "#slide[\n  #countdown(5min) <timer:task>\n  \
         #countdown(1min, start: on(<timer:task>))\n  \
         #countdown(1min, start: on(<nothing>))\n  \
         #live(bind: (t: <timer:task>.lft), (t) => [#t])\n  \
         #live(bind: (t: <timer:task>.left), (t) => [#t])\n]\n",
    );
    let found = diagnostics(&w);
    let errors: Vec<&Diagnostic> = found
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 3, "{found:?}");
    assert!(errors[0].message.contains("publishes no press count"));
    assert!(
        errors[1]
            .message
            .contains("no element is labelled `<nothing>`")
    );
    assert!(errors[2].message.contains("publishes no value `lft`"));
    assert!(errors[2].hints.iter().any(|h| h.contains("`left`")));
    // Each points at its element, and the first two at where it is found.
    for error in &errors {
        assert!(!error.span.is_detached(), "{error:?}");
    }
    assert!(!errors[0].related.is_empty());
}

#[test]
fn start_conditions_are_values() {
    let w = world(
        "",
        "#let s = on-step(2)\n#s.trigger #s.step #on-click.trigger #manual.trigger\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    assert_eq!(paragraphs(&w), ["on-step 2 on-click manual"]);
    let w = world("", "#let s = on-step(0)\n");
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.message.contains("steps count from 1")),
        "{:?}",
        diagnostics(&w)
    );
    let w = world("", "#let s = on(\"next\")\n");
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.message.contains("takes the label")),
        "{:?}",
        diagnostics(&w)
    );
    // A document's own variable of the name takes it over.
    let w = world("", "#let manual = 3\n#manual\n");
    assert_eq!(paragraphs(&w), ["3"]);
}

#[test]
fn a_hidden_target_follows_the_rules_of_references() {
    let manifest = format!(
        "{MANIFEST}\n[variants.exam]\ntargets = [\"pdf\"]\n\n[variants.slides]\ntargets = [\"pdf\"]\n"
    );
    let text = "#slide[\n  #in-variant(\"slides\")[#countdown(5min) <timer:task>]\n  \
                #live(bind: (t: <timer:task>.left), (t) => [#t])\n]\n";
    let mut w = world("", text);
    w.set_manifest(&manifest).unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let found = folio::compile(&w, Target::Pdf, Some(&exam))
        .unwrap()
        .diagnostics
        .to_vec();
    assert!(
        found.iter().any(|d| d.severity == Severity::Warning
            && d.message
                .contains("does not show, so `left` stays at its default")),
        "{found:?}"
    );
    // In strict mode, an error.
    let strict = format!("{manifest}\n[formatting]\nmode = \"strict\"\n");
    w.set_manifest(&strict).unwrap();
    let found = folio::compile(&w, Target::Pdf, Some(&exam))
        .unwrap()
        .diagnostics
        .to_vec();
    assert!(
        found
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("does not show")),
        "{found:?}"
    );
    // The variant that shows it has nothing to say.
    w.set_manifest(&manifest).unwrap();
    let slides = folio::Name::new("slides").unwrap();
    let found = folio::compile(&w, Target::Pdf, Some(&slides))
        .unwrap()
        .diagnostics
        .to_vec();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn every_rendering_fits_the_reserved_box() {
    // `auto` takes the largest rendering, which every one fits.
    let w = world("", "#slide[#countdown(90min)]\n");
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    // A string as wide as the widest rendering fits too, in the tabular
    // figures of the default font.
    let w = world(
        "countdown { reserve: \"00:00\"; }\n",
        "#slide[#countdown(5min)]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    // A 90-minute countdown shows `1:30:00` at its start, wider than
    // `00:00`: a warning, or an error under `overflow: error`.
    let text = "#slide[#countdown(90min)]\n";
    let w = world("countdown { reserve: \"00:00\"; }\n", text);
    let found = diagnostics(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].severity, Severity::Warning);
    assert!(
        found[0]
            .message
            .contains("to show `1:30:00`, but `reserve` gives it"),
        "{found:?}"
    );
    assert!(!found[0].span.is_detached());
    let w = world("countdown { reserve: \"00:00\"; overflow: error; }\n", text);
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("`1:30:00`")),
        "{:?}",
        diagnostics(&w)
    );
    // A size: its width and height.
    let w = world(
        "countdown { reserve: (10pt, 30pt); }\n",
        "#slide[#countdown(5min)]\n",
    );
    assert!(
        diagnostics(&w).iter().any(|d| d
            .message
            .contains("to show `05:00`, but `reserve` gives it 10pt")),
        "{:?}",
        diagnostics(&w)
    );
    let w = world(
        "countdown { font-size: 48pt; reserve: (10cm, 1cm); }\n",
        "#slide[#countdown(5min)]\n",
    );
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.message.contains("needs a height of 48pt")),
        "{:?}",
        diagnostics(&w)
    );
}

#[test]
fn a_published_value_is_no_text() {
    let w = world(
        "",
        "#slide[#countdown(5min) <timer:task>]\n\n#(<timer:task>.left)\n",
    );
    assert!(
        diagnostics(&w).iter().any(|d| d.severity == Severity::Error
            && d.message
                .contains("`<timer:task>.left` is a value that a dynamic element publishes")),
        "{:?}",
        diagnostics(&w)
    );
    // `overflow` takes its keywords only.
    let w = world(
        "countdown { overflow: eror; }\n",
        "#slide[#countdown(5min)]\n",
    );
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.severity == Severity::Error),
        "{:?}",
        diagnostics(&w)
    );
    let w = world(
        "countdown { overflow: clip; reserve: 1pt; }\n",
        "#slide[#countdown(5min)]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
}

#[test]
fn a_dictionary_of_ones_own_shows_as_before() {
    let w = world(
        "",
        "#let meta = (published: true, title: \"Notes\")\n#meta\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
}

#[test]
fn a_reserve_of_a_share_of_the_width_checks_the_height() {
    let w = world(
        "countdown { font-size: 48pt; reserve: (50%, 1cm); }\n",
        "#slide[#countdown(5min)]\n",
    );
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.message.contains("needs a height of 48pt")),
        "{:?}",
        diagnostics(&w)
    );
    let w = world(
        "countdown { reserve: (-50%, 1cm); }\n",
        "#slide[#countdown(5min)]\n",
    );
    assert!(
        diagnostics(&w)
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("must not be negative")),
        "{:?}",
        diagnostics(&w)
    );
}

/// The box a countdown keeps on a static target, by layout: from the left
/// of its text to the right of the space it keeps after it (SPEC §10.5,
/// #915), with the height of the line it is on. One for each countdown, in
/// order.
fn boxes(world: &World) -> Vec<(f64, f64)> {
    use folio::{Fragment, FragmentItem, Point};
    use folio_component::Location;
    fn walk(
        fragment: &Fragment,
        at: Point,
        runs: &mut Vec<(Location, f64)>,
        spaces: &mut Vec<(Location, f64, f64)>,
    ) {
        for (pos, item) in &fragment.items {
            let p = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) if group.items.is_empty() => spaces.push((
                    group.location(),
                    (p.x + group.size.width).to_pt(),
                    group.size.height.to_pt(),
                )),
                FragmentItem::Group(group) => walk(group, p, runs, spaces),
                FragmentItem::Text(run) => {
                    for i in 0..run.glyphs.len() {
                        runs.push((run.instance(i), p.x.to_pt()));
                    }
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut runs = Vec::new();
    let mut spaces = Vec::new();
    for page in pages.pages.iter() {
        walk(&page.fragment, Point::zero(), &mut runs, &mut spaces);
    }
    spaces
        .iter()
        .map(|(location, right, height)| {
            let left = runs
                .iter()
                .filter(|(l, _)| l == location)
                .map(|(_, x)| *x)
                .fold(f64::INFINITY, f64::min);
            (right - left, *height)
        })
        .collect()
}

/// Layout keeps the box `reserve` gives a countdown, which its time does
/// not fill: a size, a string, and `auto`, the widest rendering, which a
/// countdown that shows its widest time fills already (#915).
#[test]
fn layout_keeps_the_reserved_box() {
    // A size: 4cm wide, 30pt tall, though `05:00` is narrower and lower.
    let w = world(
        "countdown { reserve: (4cm, 30pt); }\n",
        "#slide[Left #countdown(5min) right.]\n",
    );
    let found = boxes(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        (found[0].0 - 113.385_826_771_653_55).abs() < 0.01,
        "{found:?}"
    );
    assert!((found[0].1 - 30.0).abs() < 0.01, "{found:?}");
    // A string: as wide as `00:00:00` set in the countdown's style.
    let w = world(
        "countdown { reserve: \"00:00:00\"; }\n",
        "#slide[Left #countdown(5min) right.]\n",
    );
    let string = boxes(&w);
    assert_eq!(string.len(), 1, "{string:?}");
    assert!(string[0].0 > 0.0, "{string:?}");
    let w = world(
        "countdown { reserve: \"00:00:00\"; }\n",
        "#slide[Left #countdown(90min) right.]\n",
    );
    // `1:30:00` is narrower than `00:00:00` in tabular figures, by one.
    let wide = boxes(&w);
    assert_eq!(wide.len(), 1, "{wide:?}");
    assert!(
        (wide[0].0 - string[0].0).abs() < 0.01,
        "same box: {wide:?} {string:?}"
    );
    // `auto`: the widest rendering, which `05:00` is, keeps no more.
    let w = world("", "#slide[Left #countdown(5min) right.]\n");
    assert!(boxes(&w).is_empty(), "{:?}", boxes(&w));
}

/// The countdown's states are pseudo-classes of stylesheets (#1309): rules on them are accepted, a state it does not have is warned
/// of, and they repaint only.
#[test]
fn stylesheets_address_the_countdown_states() {
    let text = "#slide[#countdown(5min, warn-at: 1min)]\n";
    let style = "countdown:warning { color: #c00000; }\n\
                 countdown:expired { color: #c00000; state-effect: pulse 1s; }\n\
                 countdown:waiting, countdown:running, countdown:paused { color: #000000; }\n";
    let w = world(style, text);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let w = world("countdown:dragging { color: #c00000; }\n", text);
    let found = diagnostics(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].severity, Severity::Warning);
    assert!(
        found[0].message.contains("no state `dragging`"),
        "{found:?}"
    );
    let w = world("countdown:warning { font-size: 20pt; }\n", text);
    let found = diagnostics(&w);
    assert!(
        found.iter().any(|d| d.severity == Severity::Error),
        "{found:?}"
    );
}

/// A deck of one slide with a countdown, live: its elements and a session
/// at its first step.
fn live(call: &str) -> (Dynamics, Session) {
    let w = world(
        "doc { presentation: deck; }\n",
        &format!("#slide[{call}]\n"),
    );
    let dynamics = Dynamics::new(&w, None, |i| {
        Ok(folio::live::slide(&w, None, i)?.map(Into::into))
    })
    .unwrap();
    let mut session = dynamics.session();
    session.start();
    (dynamics, session)
}

/// Moves the session's clock on to `seconds`, a frame at a time.
fn run_to(session: &mut Session, seconds: u64) {
    let mut now = session.runtime().now().as_micros() / 1000;
    while now < seconds * 1000 {
        now = (now + 16).min(seconds * 1000);
        session.advance_to(SessionTime::from_millis(now));
    }
}

/// The states and the words of the first element.
fn now((dynamics, session): &(Dynamics, Session)) -> (Vec<String>, String) {
    let view = session.runtime().view(dynamics.elements()[0].id).unwrap();
    let states = view.states.iter().map(ToString::to_string).collect();
    (states, view.words.unwrap().to_string())
}

fn click((dynamics, session): &mut (Dynamics, Session)) {
    let rect = dynamics.elements()[0].placement.rect;
    let at = Point::new(rect.origin.x + Abs::pt(1.0), rect.origin.y + Abs::pt(1.0));
    session.pointer(PointerKind::Click, at);
}

fn is(states: &[&str], words: &str) -> (Vec<String>, String) {
    (
        states.iter().map(ToString::to_string).collect(),
        words.into(),
    )
}

/// It counts down from its start through its warning to its end.
#[test]
fn a_countdown_warns_and_expires() {
    let mut deck = live("#countdown(90s, start: on-step(1), warn-at: 30s)");
    run_to(&mut deck.1, 10);
    let (states, words) = now(&deck);
    assert_eq!(states, ["running"]);
    assert!(["01:20", "01:21"].contains(&words.as_str()), "{words}");
    run_to(&mut deck.1, 65);
    let (states, words) = now(&deck);
    assert_eq!(states, ["warning"]);
    assert!(["00:25", "00:26"].contains(&words.as_str()), "{words}");
    run_to(&mut deck.1, 91);
    assert_eq!(now(&deck), is(&["expired"], "00:00"));
}

/// A click pauses it and lets it go on, and so does the presenter's key;
/// one that is not `pausable` runs on through clicks.
#[test]
fn a_countdown_pauses() {
    let mut deck = live("#countdown(60s, start: on-step(1))");
    run_to(&mut deck.1, 10);
    click(&mut deck);
    let held = now(&deck);
    assert_eq!(held.0, ["running", "paused"]);
    run_to(&mut deck.1, 20);
    assert_eq!(now(&deck), held);
    // The key resumes what a click paused (#1363).
    deck.1.pause_key();
    run_to(&mut deck.1, 25);
    let (states, words) = now(&deck);
    assert_eq!(states, ["running"]);
    assert!(words < held.1, "{words} {held:?}");
    deck.1.pause_key();
    assert_eq!(now(&deck).0, ["running", "paused"]);

    let mut deck = live("#countdown(60s, start: on-step(1), pausable: false)");
    run_to(&mut deck.1, 10);
    click(&mut deck);
    assert_eq!(now(&deck).0, ["running"]);
}

/// Once it is over there is nothing to pause: neither key holds the slide,
/// and a presenter view offers no pause button (#2027).
#[test]
fn a_countdown_that_is_over_is_not_paused() {
    let mut deck = live("#countdown(5s, start: manual)");
    let slide = deck.1.current().unwrap().0;
    // Paused before it starts, it would start held.
    assert!(deck.1.can_pause(slide));
    deck.1.start_key();
    assert!(deck.1.can_pause(slide));
    deck.1.pause_key();
    assert!(deck.1.is_held(slide) && deck.1.can_pause(slide));
    deck.1.pause_key();
    run_to(&mut deck.1, 6);
    assert_eq!(now(&deck), is(&["expired"], "00:00"));
    assert!(!deck.1.can_pause(slide));
    deck.1.start_key();
    deck.1.pause_key();
    assert!(!deck.1.is_held(slide));
    assert_eq!(now(&deck), is(&["expired"], "00:00"));
}

/// The start key starts one that starts by hand, and starts it again only
/// where `retrigger` lets it.
#[test]
fn a_countdown_started_by_hand_or_by_a_click() {
    let mut deck = live("#countdown(60s, start: manual, retrigger: \"ignore\")");
    run_to(&mut deck.1, 5);
    assert_eq!(now(&deck), is(&["waiting"], "01:00"));
    deck.1.start_key();
    run_to(&mut deck.1, 15);
    assert_eq!(now(&deck).0, ["running"]);
    // Left out, `start` is a click, on it again once it is over.
    let mut deck = live("#countdown(5s)");
    click(&mut deck);
    run_to(&mut deck.1, 6);
    assert_eq!(now(&deck), is(&["expired"], "00:00"));
    click(&mut deck);
    assert_eq!(now(&deck), is(&["running"], "00:05"));
}

/// The copies of the package in the corpus and the guide are one package.
#[test]
fn every_copy_of_the_package_is_the_same() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let copies = ["tests/corpus/dynamic", "docs/guide/examples/slides/explore"];
    for file in ["folio-package.toml", "lib.fol", "clock.fsty"] {
        let read = |project: &str| {
            std::fs::read_to_string(root.join(project).join("clock").join(file)).unwrap()
        };
        for copy in copies {
            assert_eq!(read(copy), read("tests/corpus/lesson"), "{copy}: {file}");
        }
    }
}
