//! What a deck paints on the slide shown beyond its laid-out steps (SPEC
//! §10.3, §10.5, §10.6): its dynamic elements' views, its `#animate`
//! drawings where their timelines stand, and its live regions rendered at
//! their inputs' values, all on one page for a host that draws a display
//! list as it is given ([`crate::host::Deck::painted`]); and, for a host
//! that runs animations itself, as `folio present`'s windows do, a table of
//! an animation's frames ([`crate::host::Deck::animation_frames`]).
//!
//! The live regions render through the sub-pipeline of
//! [`folio::live::Regions`], in a world detached from the project's
//! database, so a deck keeps rendering them after an edit has taken its
//! handle on the project: what they render is the project as the deck
//! was made.

use std::time::Duration;

use folio::live::{self, Animations, Dynamics, Position, RegionRenderer, Regions};
use folio::{Page, World};
use folio_component::SessionTime;
use folio_render::DisplayList;
use folio_runtime::{ElementId, LiveRegionSet, Session, TimelineRun};
use serde::Serialize;

use crate::host::{HostError, HostResult, failed};

/// The most times [`crate::host::Deck::animation_frames`] draws in one
/// call: half a minute at sixty frames a second, as `folio present`
/// samples an animation.
pub const MAX_FRAMES: usize = 1800;

/// An element's number from the string a host was given.
pub(crate) fn element_id(id: &str) -> HostResult<ElementId> {
    id.parse::<u64>()
        .map(ElementId)
        .map_err(|_| HostError(format!("`{id}` is not an element's number")))
}

/// An animation of the slide shown, as [`crate::host::Deck::animations`]
/// gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnimationInfo {
    /// Its number, as a string, as element numbers are.
    pub id: String,
    /// Its time parameter at the start, in microseconds.
    pub from: u64,
    /// Its time parameter at the end, in microseconds.
    pub to: u64,
    /// How long it runs, in microseconds.
    pub duration: u64,
    /// Where its timeline stands: `waiting`, `running` or `held`.
    pub run: &'static str,
    /// How long it has run at the session's time, in microseconds: a
    /// running timeline goes on from there as the clock runs, and shows
    /// its `to` once this reaches its duration.
    pub elapsed: u64,
    /// The session time at which a running timeline reported this, in
    /// microseconds.
    pub at: u64,
}

/// What paints a deck's animations and live regions.
#[derive(Debug)]
pub(crate) struct Painter {
    animations: Animations,
    /// The live regions, with their renderings; `None` for a deck without
    /// any.
    regions: Option<(Regions, LiveRegionSet<RegionRenderer>)>,
    /// When a change a region holds back is due.
    due: Option<SessionTime>,
}

impl Painter {
    /// A painter of a deck's animations and live regions, at the world the
    /// deck was made at.
    pub(crate) fn new(world: &World, animations: Animations, regions: Regions) -> Self {
        let regions = (!regions.regions().is_empty()).then(|| {
            let set = regions.set(world);
            (regions, set)
        });
        Self {
            animations,
            regions,
            due: None,
        }
    }

    /// When a change a live region of the slide last painted holds back
    /// is due.
    pub(crate) fn due(&self) -> Option<SessionTime> {
        self.due
    }

    /// The page of a step of the slide shown painted for the session: its
    /// dynamic elements' views, its animations where their timelines stand
    /// and its live regions at their values; `None` where nothing on it
    /// changes.
    pub(crate) fn paint(
        &mut self,
        world: &World,
        dynamics: &Dynamics,
        session: &Session,
        page: &Page,
        Position { slide, step, part }: Position,
    ) -> HostResult<Option<Page>> {
        let runtime = session.runtime();
        let viewed = dynamics
            .paint(world, page, slide, step, |id| runtime.view(id))
            .map_err(failed)?;
        let animated = self
            .animations
            .paint_viewed(
                world,
                dynamics,
                viewed.as_ref().unwrap_or(page),
                slide,
                step,
                |id| session.timeline_time(id),
                |id| runtime.view(id),
            )
            .map_err(failed)?;
        let base = animated.or(viewed);
        let composed = match &mut self.regions {
            Some((regions, set)) => {
                let shown = set.shown(session, runtime.now());
                self.due = shown.next;
                let mut renderings = Vec::new();
                for (id, key, rendering) in shown.regions {
                    let Some(rendering) = rendering else { continue };
                    // With the drawings in it as they have been turned.
                    let viewed = regions.viewed(set, dynamics, id, &key, |id| runtime.view(id));
                    renderings.push((id, viewed.unwrap_or(rendering)));
                }
                let placed: Vec<_> = renderings
                    .iter()
                    .filter_map(|(id, rendering)| Some((regions.get(*id)?, &**rendering)))
                    .collect();
                live::compose(base.as_ref().unwrap_or(page), part, &placed)
            }
            None => None,
        };
        Ok(composed.or(base))
    }

    /// Where the timelines of a slide's animations that move stand.
    pub(crate) fn animations(&self, session: &Session, slide: usize) -> Vec<AnimationInfo> {
        let now = session.runtime().now();
        self.animations
            .on_slide(slide)
            .filter(|a| !a.is_still())
            .filter_map(|a| {
                let run = session.timeline_run(a.id)?;
                let (name, elapsed) = match run {
                    TimelineRun::Running { since, before } => {
                        ("running", before.saturating_add(now.since(since)))
                    }
                    TimelineRun::Held { elapsed } => ("held", elapsed),
                    _ => ("waiting", Duration::ZERO),
                };
                let timeline = &a.timeline;
                Some(AnimationInfo {
                    id: a.id.0.to_string(),
                    from: micros(timeline.from),
                    to: micros(timeline.to),
                    duration: micros(timeline.duration),
                    run: name,
                    elapsed: micros(elapsed.min(timeline.duration)),
                    at: now.as_micros(),
                })
            })
            .collect()
    }

    /// The page of a step with animation `id` drawn at each of `times`,
    /// microseconds of its time parameter, each encoded: the page as laid
    /// out where the animation draws its final state at that time, or it is
    /// not on the page. A 3D drawing in it is as it starts, not as turned.
    pub(crate) fn frames(
        &self,
        world: &World,
        page: &Page,
        slide: usize,
        step: u32,
        id: ElementId,
        times: &[u64],
    ) -> HostResult<Vec<Vec<u8>>> {
        if times.len() > MAX_FRAMES {
            return Err(HostError(format!(
                "at most {MAX_FRAMES} frames are drawn at once, not {}",
                times.len()
            )));
        }
        if !self.animations.on_slide(slide).any(|a| a.id == id) {
            return Err(HostError(format!(
                "slide {slide} has no animation {}",
                id.0
            )));
        }
        let laid_out = || folio_render::wire::encode(&DisplayList::from_fragment(&page.fragment));
        times
            .iter()
            .map(|&t| {
                let t = Duration::from_micros(t);
                let painted = self
                    .animations
                    .paint(world, page, slide, step, |other| (other == id).then_some(t))
                    .map_err(failed)?;
                Ok(match painted {
                    Some(painted) => {
                        folio_render::wire::encode(&DisplayList::from_fragment(&painted.fragment))
                    }
                    None => laid_out(),
                })
            })
            .collect()
    }
}

fn micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}
