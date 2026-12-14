//! The frames the live target's budgets measure (#1307): the harness of
//! the benchmark group `live` and `folio-wall`'s `live-animate` and
//! `live-region` draws frames of the acceptance lesson: each one moves the
//! projectile, or changes the region's box, or `frame` panics.

use folio_testkit::live_budget::{AnimationFrames, RegionFrames, SliderFrames, StepFrames};

#[test]
fn the_lessons_animation_draws_frame_after_frame() {
    let mut frames = AnimationFrames::new();
    for _ in 0..3 {
        assert!(frames.frame() > 0);
    }
}

#[test]
fn the_lessons_region_renders_new_values() {
    let mut frames = RegionFrames::new();
    for _ in 0..3 {
        assert!(frames.frame() > 0);
    }
}

#[test]
fn the_lesson_steps_through_its_deck() {
    let mut frames = StepFrames::new();
    // Round the whole deck and on: every step moves somewhere.
    let start = frames.at();
    let mut painted = 0;
    for _ in 0..80 {
        painted += usize::from(frames.step() > 0);
    }
    assert_ne!(frames.at(), start);
    // The countdowns' and controls' slides are painted for their views.
    assert!(painted > 0);
}

#[test]
fn the_lessons_slider_drags_to_new_values() {
    let mut frames = SliderFrames::new();
    // Past the end of the angles, where the speed moves on.
    for _ in 0..75 {
        assert!(frames.frame() > 0);
    }
}
