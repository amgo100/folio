//! Whether `folio present` draws in time (SPEC §14.1): the tests that
//! measure frames in Chromium by the wall clock. They are an executable of
//! their own, because Cargo runs executables one after another: beside the
//! browsers and compiles of `preview.rs`, on a machine of few cores, frames
//! come late whatever the viewer does. For the same reason they take turns.

mod common;

use std::sync::{Mutex, MutexGuard, PoisonError};

use common::{effects_deck, node, playwright, present_corpus, present_dir, present_lesson};

/// Holds the machine for one test of this file at a time.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn a_presentation_steps_within_a_frame() {
    let _alone = alone();
    // The audience view in Chromium (`tests/present.cjs`): each step drawn
    // within a frame, without holes, and a second window following.
    // Needs Node.js with Playwright and its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let presenter = present_lesson();
    node("present.cjs", &[&presenter.url(), "12"]);
    presenter.stop();
}

#[test]
fn a_presentation_plays_its_animations_at_60_fps_in_chromium() {
    let _alone = alone();
    // The audience view in Chromium (`tests/present.cjs animation`): the
    // projectile of `tests/corpus/dynamic`'s last slide, and the falling
    // ball of `tests/corpus/motion`'s second slide, which its second step
    // starts, drawn by the view from the table it was sent once, at 60
    // fps (#1306). Needs Node.js with Playwright and its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let dynamic = present_corpus("dynamic");
    node("present.cjs", &["animation", &dynamic.url(), "3", "0"]);
    dynamic.stop();
    let motion = present_corpus("motion");
    node("present.cjs", &["animation", &motion.url(), "1", "1"]);
    motion.stop();
}

#[test]
fn a_presentation_plays_every_effect() {
    let _alone = alone();
    // Every effect of SPEC §10.2 and every transition plays in the
    // audience view in Chromium (`tests/present.cjs effects`), each frame
    // within a frame's time, and the presenter view plays them too.
    // Needs Node.js with Playwright and its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let (dir, expected) = effects_deck();
    let presenter = present_dir(dir.path());
    node(
        "present.cjs",
        &[
            "effects",
            &presenter.url(),
            &presenter.presenter_url(),
            &expected.join(","),
        ],
    );
    presenter.stop();
}

#[test]
fn the_lesson_plays_the_effects_an_embedded_deck_plays() {
    let _alone = alone();
    // The acceptance lesson's effects, the ones `packages/present/test/
    // effects.mjs` expects of `@folio/present` (#2119).
    // Needs Node.js with Playwright and its Chromium.
    if !playwright() {
        eprintln!("skipped: Node.js with Playwright is not installed");
        return;
    }
    let expected = include_str!("../../../packages/present/test/lesson-effects.txt");
    let expected: Vec<&str> = expected.split_whitespace().collect();
    let presenter = present_corpus("lesson");
    node(
        "present.cjs",
        &[
            "deck-effects",
            &presenter.url(),
            &presenter.presenter_url(),
            &expected.join(","),
        ],
    );
    presenter.stop();
}
