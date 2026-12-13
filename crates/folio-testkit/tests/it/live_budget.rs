//! The frames the live target's budgets measure (#1307): the harness of
//! the benchmark group `live` and `folio-wall`'s `live-animate` and
//! `live-region` draws frames of the acceptance lesson: each one moves the
//! projectile, or changes the region's box, or `frame` panics.

use folio_testkit::live_budget::{AnimationFrames, RegionFrames};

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
