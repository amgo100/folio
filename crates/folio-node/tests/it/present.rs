//! A presentation session that a host drives (#1381): the `present`
//! module without Node, and `@folio/present` on the addon where `node` is
//! on the path.

use std::path::Path;
use std::process::Command;

use folio_node::present::{Present, Viewport};

use crate::{lesson_dir, open_in_memory};

fn lesson() -> Present {
    let mut host = open_in_memory(&lesson_dir());
    let deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    Present::new(deck)
}

/// Goes to the last step of the first slide with a slider; its element.
fn slider(present: &mut Present) -> folio_node::host::ElementView {
    for slide in 0..present.deck().slide_count() {
        let steps = present.deck().outline().expect("an outline").slides[slide].steps;
        present.go_to(slide, steps, 0);
        let state = present.presenter().expect("started");
        if let Some(e) = state
            .elements
            .into_iter()
            // A slider publishes a value and is wider than it is tall.
            .find(|e| e.values.contains_key("value") && e.rect[2] > e.rect[3])
        {
            return e;
        }
    }
    panic!("the lesson has a slider");
}

#[test]
fn navigation_answers_with_the_next_step() {
    let mut present = lesson();
    let place = present.place().expect("started");
    assert_eq!((place.slide, place.step), (0, 1));
    let mut walked = 1;
    loop {
        let next = present.next();
        let moved = present.next_step();
        assert_eq!(next.is_some(), moved);
        if !moved {
            break;
        }
        assert_eq!(present.place(), next);
        walked += 1;
    }
    assert!(walked > 20);
    assert!(present.previous_step());
    assert!(present.go_to(0, 1, 0));
}

#[test]
fn pointer_input_maps_from_any_window() {
    let mut present = lesson();
    let element = slider(&mut present);
    let [x, y, w, h] = element.rect;
    let place = present.place().expect("a place");
    let lists = present
        .deck_mut()
        .step(place.slide, place.step)
        .expect("a step");
    let (sw, sh) = (f64::from(lists.width), f64::from(lists.height));
    let value = |present: &Present| {
        present
            .audience()
            .expect("started")
            .elements
            .into_iter()
            .find(|e| e.id == element.id)
            .expect("the slider")
            .values["value"]
            .clone()
    };
    let before = value(&present);
    // An audience screen at three times the slide's points.
    let big = Viewport::new(0.0, 0.0, sw * 3.0, sh * 3.0).expect("a viewport");
    let mid = (y + h / 2.0) * 3.0;
    present
        .pointer("down", (x + w / 2.0) * 3.0, mid, big)
        .expect("down");
    present.pointer("move", x * 3.0, mid, big).expect("move");
    present.pointer("up", x * 3.0, mid, big).expect("up");
    let left = value(&present);
    assert_ne!(left, before);
    // A thumbnail at half size, offset in its window.
    let small = Viewport::new(40.0, 20.0, sw / 2.0, sh / 2.0).expect("a viewport");
    let at = |px: f64| 40.0 + px / 2.0;
    let my = 20.0 + (y + h / 2.0) / 2.0;
    present
        .pointer("down", at(x + 1.0), my, small)
        .expect("down");
    present.pointer("move", at(x + w), my, small).expect("move");
    present.pointer("up", at(x + w), my, small).expect("up");
    let right = value(&present);
    assert!(right.as_f64() > left.as_f64(), "{left} then {right}");
    assert!(Viewport::new(0.0, 0.0, 0.0, 10.0).is_err());
    assert!(Viewport::new(f64::NAN, 0.0, 1.0, 1.0).is_err());
}

#[test]
fn an_element_of_a_package_answers_a_host_s_clicks() {
    // `tests/corpus/timers`: a score that the example package counts.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/timers");
    let mut host = open_in_memory(&dir);
    let deck = host.deck(Some("slides")).expect("lays out");
    let mut present = Present::new(deck.expect("a deck"));
    present.go_to(2, 1, 0);
    let score = |present: &Present| {
        let state = present.presenter().expect("started");
        let mut elements = state.elements.into_iter();
        elements
            .find(|e| e.values.contains_key("points"))
            .expect("a score")
    };
    let [x, y, w, h] = score(&present).rect;
    let lists = present.deck_mut().step(2, 1).expect("a step");
    let slide = Viewport::new(0.0, 0.0, lists.width.into(), lists.height.into()).unwrap();
    for _ in 0..3 {
        present
            .pointer("click", x + w / 2.0, y + h / 2.0, slide)
            .expect("a click");
    }
    let won = score(&present);
    assert_eq!(won.values["points"], 3);
    assert_eq!(won.states, ["won"]);
    assert_eq!(won.problem, None);
    assert!(present.deck_mut().painted().expect("paints").is_some());
}

#[test]
fn the_states_say_which_steps_are_black() {
    // `#blackout` in the guide's example: step 1 of the second slide, and
    // all of the third (#2277).
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide/examples/slides/notes");
    let mut host = open_in_memory(&dir);
    let deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    let mut present = Present::new(deck);
    let outline = present.deck().outline().expect("an outline");
    let black: Vec<_> = outline.slides.iter().map(|s| s.black.clone()).collect();
    assert_eq!(black, [vec![], vec![(1, Some(1))], vec![(1, None)]]);
    for (slide, step, black) in [(0, 3, false), (1, 1, true), (1, 2, false), (2, 1, true)] {
        present.go_to(slide, step, 0);
        let (audience, presenter) = (present.audience(), present.presenter());
        assert_eq!(audience.expect("started").black, black, "{slide} {step}");
        assert_eq!(presenter.expect("started").black, black, "{slide} {step}");
    }
}

#[test]
fn the_audience_state_keeps_to_what_the_audience_sees() {
    let mut present = lesson();
    let _ = slider(&mut present);
    let audience = present.audience().expect("started");
    let presenter = present.presenter().expect("started");
    assert_eq!(audience.place, presenter.place);
    assert_eq!(audience.elements.len(), presenter.elements.len());
    for (a, p) in audience.elements.iter().zip(&presenter.elements) {
        assert_eq!(a.id, p.id);
        if p.hidden {
            assert!(a.values.is_empty() && a.states.is_empty() && !a.focused);
        } else {
            assert_eq!(a.values, p.values);
        }
    }
    let json = serde_json::to_string(&audience).expect("serialises");
    assert!(!json.contains("label"), "{json}");
    assert!(!json.contains("waiting"), "{json}");
    assert!(
        present
            .check_leaks()
            .is_ok_and(|(json, errors)| !errors && json.starts_with('['))
    );
}

#[test]
fn the_host_clock_and_paint_times_reach_the_session() {
    let mut present = lesson();
    present.tick(3_000_000);
    assert_eq!(present.audience().expect("started").now, 3_000_000);
    // A simulated clock never runs back.
    present.tick(1_000_000);
    assert_eq!(present.presenter().expect("started").now, 3_000_000);
    assert!(present.frame(5_000, true));
    assert!(!present.frame(40_000, true));
    assert!(!present.frame(1_000, false));
    let presenter = present.presenter().expect("started");
    assert_eq!(presenter.missed_count, 2);
    assert_eq!(presenter.missed[0].took, Some(40_000));
    assert_eq!(presenter.missed[1].took, None);
    assert_eq!(presenter.cut_cascades, 0);
    // The start and pause keys: the presenter's data follows them.
    present.pause();
    present.start();
    let _ = present.presenter().expect("started").held;
}

#[test]
fn node_drives_two_windows_in_step() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the @folio/present tests are skipped");
        return;
    }
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/present");
    let run = |cmd: &mut Command| {
        let output = cmd.current_dir(&package).output().expect("node runs");
        assert!(
            output.status.success(),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    // The controller and the windows need @folio/viewer's compiled modules, which
    // `scripts/check.sh` builds (`npm run check`) before the cargo tests.
    let viewer = package.join("../viewer/dist/index.js");
    if !viewer.exists() {
        eprintln!(
            "packages/viewer/dist is not built (run `npm run --silent check` or \
             scripts/check.sh): the @folio/present tests are skipped"
        );
        return;
    }
    let tests: Vec<_> = std::fs::read_dir(package.join("test"))
        .expect("the tests")
        .map(|e| e.expect("a test").path())
        .filter(|p| p.to_string_lossy().ends_with(".test.mjs"))
        .collect();
    run(Command::new("node").arg("--test").args(&tests));
    let Some(addon) = crate::node::addon() else {
        eprintln!("the addon was not built beside the tests: the addon test is skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    run(Command::new("node")
        .arg("test/addon.mjs")
        .arg(&copy)
        .arg(lesson_dir()));
    // The lesson's effects in two windows in Chromium (#2119).
    run(Command::new("node")
        .arg("test/effects.mjs")
        .arg(&copy)
        .arg(lesson_dir()));
    // A large picture beside a slider reaches each window once (#2121).
    run(Command::new("node").arg("test/pictures.mjs").arg(&copy));
}

#[test]
fn a_label_moves_the_session_to_its_slide() {
    let mut present = lesson();
    // A figure's label names the slide that holds it.
    assert!(
        present
            .go_to_label("fig:forces")
            .expect("a label on a slide")
    );
    let place = present.place().expect("started");
    let outline = present.deck().outline().expect("an outline");
    assert_eq!(
        outline.slides[place.slide].title.as_deref(),
        Some("The forces on the ball")
    );
    assert_eq!(place.step, 1);
    // Already there: it does not move.
    assert!(!present.go_to_label("<fig:forces>").expect("the same label"));
    let missing = present.go_to_label("no-such-label").unwrap_err();
    assert!(missing.0.contains("<no-such-label>"), "{missing}");
}

#[test]
fn a_deck_opened_again_after_an_edit_keeps_its_session() {
    let mut host = open_in_memory(&lesson_dir());
    let deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    let mut present = Present::new(deck);
    let element = slider(&mut present);
    let place = present.place().expect("a place");
    let lists = present
        .deck_mut()
        .step(place.slide, place.step)
        .expect("a step");
    let [x, y, w, h] = element.rect;
    let view = Viewport::new(0.0, 0.0, f64::from(lists.width), f64::from(lists.height))
        .expect("a viewport");
    present
        .pointer("down", x + w / 2.0, y + h / 2.0, view)
        .expect("down");
    present
        .pointer("move", x + 1.0, y + h / 2.0, view)
        .expect("move");
    present
        .pointer("up", x + 1.0, y + h / 2.0, view)
        .expect("up");
    let value = |present: &Present| {
        present
            .audience()
            .expect("started")
            .elements
            .into_iter()
            .find(|e| e.id == element.id)
            .map(|e| e.values["value"].clone())
    };
    let moved = value(&present).expect("the slider");

    // The host adds a slide before the title slide: the deck goes stale.
    let main = host.world().source("main.fol").expect("main.fol");
    let text = main.text().replacen(
        "// The title slide.",
        "#slide[\n  == Before we start\n]\n\n// The title slide.",
        1,
    );
    host.set_source("main.fol", &text).expect("an edit");
    assert!(present.deck().is_stale());
    present.reopen(&mut host).expect("opens again");
    assert!(!present.deck().is_stale());
    // The session shows the same slide, one place on, and the slider keeps
    // the value it was dragged to.
    let now = present.place().expect("a place");
    assert_eq!((now.slide, now.step), (place.slide + 1, place.step));
    assert_eq!(value(&present), Some(moved));
    assert!(present.deck_mut().step(now.slide, now.step).is_ok());
}

#[test]
fn a_deck_jumps_to_a_label() {
    let mut host = open_in_memory(&lesson_dir());
    let mut deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    assert!(deck.go_to_label("fig:forces").expect("a label on a slide"));
    assert!(deck.go_to_label("missing").is_err());
}

#[test]
fn a_slide_longer_than_its_page_is_presented_whole() {
    // `tests/corpus/longslides` (#2044, D-2044-1).
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/longslides");
    let mut host = open_in_memory(&dir);
    let deck = host.deck(Some("slides")).expect("lays out");
    let mut present = Present::new(deck.expect("a deck"));
    let place = |present: &Present| {
        let at = present.place().expect("started");
        (at.slide, at.step, at.part)
    };
    let mut walked = vec![place(&present)];
    while present.next_step() {
        walked.push(place(&present));
    }
    let expected = [
        (0, 1, 0),
        (1, 1, 0),
        (1, 2, 0),
        (1, 2, 1),
        (2, 1, 0),
        (2, 1, 1),
        (2, 2, 1),
        (3, 1, 0),
        (3, 1, 1),
        (4, 1, 0),
    ];
    assert_eq!(walked, expected);
    for at in expected.iter().rev().skip(1) {
        assert!(present.previous_step());
        assert_eq!(place(&present), *at);
    }
    // A jump past a step's pages is its last place.
    assert!(present.go_to(1, 2, usize::MAX));
    assert_eq!(place(&present), (1, 2, 1));
    // A page the step left as it was is shown where the deck shows it, as
    // from the last step page an editor shows; the step alone is the step.
    assert!(present.go_to(2, 2, 0));
    assert_eq!(place(&present), (2, 1, 0));
    assert!(present.go_to(2, 2, None));
    assert_eq!(place(&present), (2, 2, 1));

    // The slider on the second page takes no input until it is shown, then
    // moves, and the live region beside it is painted at its value.
    let slider = |present: &Present| {
        let state = present.presenter().expect("started");
        let mut elements = state.elements.into_iter();
        elements
            .find(|e| e.values.contains_key("value"))
            .expect("the slider")
    };
    assert!(present.go_to(2, 1, 0));
    let hidden = slider(&present);
    assert!(hidden.hidden);
    let lists = present.deck_mut().step(2, 1).expect("a step");
    assert_eq!(lists.lists.len(), 2);
    let window = Viewport::new(0.0, 0.0, lists.width.into(), lists.height.into()).unwrap();
    let [x, y, w, h] = hidden.rect;
    let drag = |present: &mut Present| {
        for kind in ["down", "move", "up"] {
            present
                .pointer(kind, x + w - 1.0, y + h / 2.0, window)
                .expect("input");
        }
    };
    drag(&mut present);
    assert_eq!(slider(&present).values["value"], hidden.values["value"]);
    assert!(present.next_step());
    assert!(!slider(&present).hidden);
    let before = present.deck_mut().painted().expect("paints");
    drag(&mut present);
    assert_ne!(slider(&present).values["value"], hidden.values["value"]);
    let after = present.deck_mut().painted().expect("paints");
    assert!(after.is_some() && after != before);

    // The animation on the last page starts when the page is shown.
    let deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    let mut present = Present::new(deck);
    assert!(present.go_to(3, 1, 0));
    assert_eq!(present.deck_mut().animations()[0].run, "waiting");
    assert!(present.next_step());
    assert_eq!(present.deck_mut().animations()[0].run, "running");
}

#[test]
fn notes_have_blocks_and_only_the_manifest_sources() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide/examples/slides/notes");
    let mut host = open_in_memory(&dir);
    let text = "#slide[\n  == A\n\n  #speaker[Use *bold* $F = m a$.]\n]\n";
    host.set_source("main.fol", text).expect("a source");
    let deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    let outline = deck.outline().expect("an outline");
    let note = serde_json::to_value(&outline.slides[0].staged_notes[0]).unwrap();
    let start = text.find("speaker").unwrap();
    assert!(note["source"]["range"]["start"].as_u64().unwrap() <= start as u64);
    assert_eq!(note["source"]["path"], "main.fol");
    let runs = &note["blocks"][0]["runs"];
    assert_eq!(note["blocks"][0]["type"], "paragraph");
    assert_eq!(
        runs[1],
        serde_json::json!({ "text": "bold", "strong": true })
    );
    assert_eq!(runs[3]["math"]["display"], false);
    assert!(
        runs[3]["math"]["mathml"]
            .as_str()
            .unwrap()
            .contains("<mi>F</mi>")
    );
    assert!(runs[3]["math"].get("source").is_none());
    let manifest = host.deck_manifest("pdf", Some("slides")).unwrap().unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    let note = &manifest["slides"][0]["notes"][0];
    assert_eq!(note["blocks"][0]["runs"][3]["math"]["source"], "$F = m a$");
}
