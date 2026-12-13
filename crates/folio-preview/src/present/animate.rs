//! Continuous animation in `folio present` (SPEC §10.3, #133): the deck's
//! `#animate` elements run as timelines of the runtime's session, on the
//! runtime's thread, and the step shown drawn at the time each has
//! reached, every frame while one of them runs.
//!
//! The thread hands the session the deck's timelines
//! ([`folio::live::Animations::timelines`]) when it starts, so that start
//! conditions, the presenter's start and pause keys and `retrigger` reach
//! them as they reach dynamic elements. While a timeline of the slide
//! shown runs, the clock moves on every frame and the step's page is drawn
//! with each animation at its time ([`folio::live::Animations::paint`]),
//! over what the dynamic elements' views paint: the function called at
//! that time and its drawings' primitives moved, laying nothing else out.
//! The windows receive it as they receive a page painted for views.

use std::time::Duration;

use folio::live::Animations;
use folio::{Page, World};
use folio_runtime::{ElementId, Session};

/// The times the animations of a slide are drawn at, in document order.
pub(super) fn times(
    session: &Session,
    animations: &Animations,
    slide: usize,
) -> Vec<(ElementId, Duration)> {
    animations
        .on_slide(slide)
        .filter(|a| !a.is_still())
        .filter_map(|a| Some((a.id, session.timeline_time(a.id)?)))
        .collect()
}

/// Whether an animation of the slide shown runs, so that the clock moves
/// on and the slide is drawn again every frame: one the presenter's pause
/// holds does not.
pub(super) fn running(session: &Session, animations: &Animations) -> bool {
    let Some((slide, _)) = session.current() else {
        return false;
    };
    !session.is_paused(slide)
        && animations
            .on_slide(slide)
            .any(|a| !a.is_still() && session.is_active(a.id))
}

/// A step's page drawn with the animations of its slide at `times`, over
/// `page`; `None` where they draw it as laid out.
pub(super) fn paint(
    world: &World,
    animations: &Animations,
    page: &Page,
    slide: usize,
    step: u32,
    times: &[(ElementId, Duration)],
) -> Option<Page> {
    animations
        .paint(world, page, slide, step, |id| {
            times.iter().find(|(t, _)| *t == id).map(|(_, time)| *time)
        })
        .ok()
        .flatten()
}
