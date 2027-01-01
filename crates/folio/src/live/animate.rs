//! Continuous animation in a live presentation (SPEC §10.3, #133): the
//! `#animate` elements of a deck as the runtime's timelines, and a step's
//! page drawn with each at the time its timeline has reached.
//!
//! [`Animations::new`] finds every animation the variant shows on its
//! slides and makes it a [`Timeline`] of the runtime's session: its slide,
//! the box its drawings take on the first step of the slide that shows
//! them, its times, start condition and `retrigger`, numbered by its node's
//! identity as dynamic elements are, so that `Session::set_timelines`
//! keeps where a timeline stands across a recompile. [`Animations::paint`]
//! draws a step's page with each animation at its time: its function
//! called at that time, and its drawings' primitives moved to where the
//! call puts them, in the box and the style of the final state that layout
//! set, without laying anything else out
//! ([`folio_core::runtime::paint_frames`]). [`Animations::sample`] draws
//! an animation's drawings at many times at once, for a client that
//! draws its frames itself from a table of them, sent once (#1306).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use folio_component::{Fragment, FragmentItem, Location, Name, Target, View};
use folio_runtime::{ElementId, Retrigger, Start, Timeline};

use super::{Dynamic, Dynamics, LiveSlide};
use crate::{Failed, Page, World, stage};

/// An `#animate` of a deck, as a timeline of the runtime.
///
/// It is `#[non_exhaustive]`: [`Animations::new`] makes it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Animated {
    /// Its number in the runtime.
    pub id: ElementId,
    /// Its timeline: slide, box, times, start condition and `retrigger`.
    pub timeline: Timeline,
    animation: folio_core::runtime::Animation,
}

impl Animated {
    /// Whether nothing in its function depends on the time: every frame
    /// is its final state, which needs no drawing.
    pub fn is_still(&self) -> bool {
        self.animation.still
    }

    /// The `draw` elements of its final state, in document order: what a
    /// frame draws anew, each in the box of its instance on the page.
    pub fn draws(&self) -> &[Location] {
        &self.animation.draws
    }
}

/// The animations of a deck for the live target, in document order.
#[derive(Debug, Clone, Default)]
pub struct Animations {
    variant: Option<Name>,
    items: Vec<Animated>,
}

impl Animations {
    /// The animations of a variant of the world's document on its slides
    /// for the live target, each a timeline in the box its drawings take
    /// on the first step of its slide that shows them, as the live target
    /// lays the slide out (`slide`, here [`super::slide`] or a
    /// presentation's laid-out slides). An `on(<label>)` start names a
    /// dynamic element of `dynamics` by its label; one that names none
    /// never fires. An animation that no step of its slide shows, or whose
    /// slide cannot be laid out, is left out. Fails when an edit to the
    /// world cancels it, or a query panics in a long-lived world
    /// ([`Failed`]).
    pub fn new(
        world: &World,
        variant: Option<&Name>,
        dynamics: &Dynamics,
        mut slide: impl FnMut(usize) -> Result<Option<Arc<LiveSlide>>, Failed>,
    ) -> Result<Self, Failed> {
        let found = stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), Target::Live, variant.cloned());
            folio_core::runtime::animations(db, build)
        })?;
        let mut laid: HashMap<usize, Option<Arc<LiveSlide>>> = HashMap::new();
        let mut taken: HashSet<u64> = dynamics.elements().iter().map(|d| d.id.0).collect();
        // A label that names no dynamic element never presses: the start
        // watches a number no element has (SPEC §10.5).
        let nobody = (0..=u64::MAX)
            .rev()
            .map(ElementId)
            .find(|id| dynamics.get(*id).is_none())
            .unwrap_or(ElementId(u64::MAX));
        let mut items = Vec::new();
        for animation in found {
            let live = match laid.get(&animation.slide) {
                Some(live) => live.clone(),
                None => {
                    let live = slide(animation.slide)?;
                    laid.insert(animation.slide, live.clone());
                    live
                }
            };
            let Some(live) = live else { continue };
            let areas = super::dynamic::areas(&live, |page| {
                folio_core::runtime::frame_area(page, &animation)
            });
            let Some((rect, standing)) = super::dynamic::standing(areas) else {
                continue;
            };
            let id = super::dynamic::node_number(
                world,
                animation.element.span,
                animation.element.location,
                &taken,
            );
            taken.insert(id);
            let start = match &animation.start {
                folio_core::runtime::StartSite::Step(n) => Start::Step(*n),
                folio_core::runtime::StartSite::Manual => Start::Manual,
                folio_core::runtime::StartSite::On(label) => Start::Label {
                    source: dynamics.labelled(label).unwrap_or(nobody),
                    label: label.clone(),
                },
                _ => Start::Click,
            };
            let mut timeline = Timeline::new(
                animation.slide,
                rect,
                animation.from,
                animation.to,
                animation.duration,
                start,
            )
            .standing(standing);
            if animation.ignore_retrigger {
                timeline = timeline.retrigger(Retrigger::Ignore);
            }
            items.push(Animated {
                id: ElementId(id),
                timeline,
                animation,
            });
        }
        Ok(Self {
            variant: variant.cloned(),
            items,
        })
    }

    /// The animations, in document order.
    pub fn items(&self) -> &[Animated] {
        &self.items
    }

    /// Whether the deck has no animation.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The animations on a slide, in document order.
    pub fn on_slide(&self, slide: usize) -> impl Iterator<Item = &Animated> {
        self.items.iter().filter(move |a| a.timeline.slide == slide)
    }

    /// The timelines, as `Session::set_timelines` takes them.
    pub fn timelines(&self) -> Vec<(ElementId, Timeline)> {
        self.items
            .iter()
            .map(|a| (a.id, a.timeline.clone()))
            .collect()
    }

    /// The page of a step of a slide drawn with the animations on it at
    /// the times `time` gives (SPEC §10.3): each animation whose time is
    /// not its final state's has its function called at that time and its
    /// drawings drawn where that puts their primitives, in the box and the
    /// style layout gave the final state. An animation without a time,
    /// at its end, or whose state at the time differs from the final state
    /// in more than where primitives stand, is drawn as laid out. `None`
    /// where nothing on the page changes. Fails when an edit to the world
    /// cancels it, or a query panics in a long-lived world ([`Failed`]).
    pub fn paint(
        &self,
        world: &World,
        page: &Page,
        slide: usize,
        step: u32,
        time: impl FnMut(ElementId) -> Option<Duration>,
    ) -> Result<Option<Page>, Failed> {
        self.paint_at(world, page, slide, step, time, &[], &|_| None)
    }

    /// [`Animations::paint`] on a page that `dynamics` painted for the views
    /// of its elements ([`Dynamics::paint`]), which `view` gives: a 3D
    /// drawing in an animation that has been turned is drawn as it is turned,
    /// at the animation's time.
    #[expect(clippy::too_many_arguments, reason = "`paint` and the views")]
    pub fn paint_viewed(
        &self,
        world: &World,
        dynamics: &Dynamics,
        page: &Page,
        slide: usize,
        step: u32,
        time: impl FnMut(ElementId) -> Option<Duration>,
        view: impl Fn(ElementId) -> Option<View>,
    ) -> Result<Option<Page>, Failed> {
        let changed = changed_views(dynamics, slide, &view);
        let views: Vec<(&Dynamic, View)> = dynamics
            .on_slide(slide)
            .filter(|d| !d.placement.is_hidden_on(step))
            .filter_map(|d| Some((d, view(d.id)?)))
            .collect();
        let states: Vec<_> = views.iter().map(|(d, view)| (d.site(), view)).collect();
        self.paint_at(world, page, slide, step, time, &states, &|location| {
            let mut changed = changed.iter();
            let found = changed.find(|(at, _)| *at == location);
            found.map(|(_, view)| view.clone())
        })
    }

    /// The animations of a slide that hold an element which draws something
    /// other than it does as it starts, such as a 3D drawing that has been
    /// turned: a table of frames ([`Animations::sample`]) does not show them
    /// as they are, and [`Animations::paint_viewed`] does.
    pub fn viewed(
        &self,
        dynamics: &Dynamics,
        slide: usize,
        view: impl Fn(ElementId) -> Option<View>,
    ) -> Vec<ElementId> {
        let views = changed_views(dynamics, slide, view);
        self.on_slide(slide)
            .filter(|a| !a.is_still())
            .filter(|a| {
                let mut drawings = a.animation.generated();
                drawings.any(|own| views.iter().any(|(at, _)| *at == own))
            })
            .map(|a| a.id)
            .collect()
    }

    #[expect(clippy::too_many_arguments, reason = "`paint` and the views")]
    fn paint_at(
        &self,
        world: &World,
        page: &Page,
        slide: usize,
        step: u32,
        mut time: impl FnMut(ElementId) -> Option<Duration>,
        states: &[(&folio_core::runtime::Site, &View)],
        view: &dyn Fn(Location) -> Option<View>,
    ) -> Result<Option<Page>, Failed> {
        let at: Vec<(&Animated, Duration)> = self
            .on_slide(slide)
            .filter(|a| !a.animation.still)
            .filter_map(|a| Some((a, time(a.id)?)))
            .filter(|(a, t)| *t != a.animation.to)
            .collect();
        if at.is_empty() {
            return Ok(None);
        }
        stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), Target::Live, self.variant.clone());
            let frames: Vec<(&Animated, folio_core::runtime::Frame)> = at
                .iter()
                .filter_map(|(a, t)| {
                    Some((
                        *a,
                        folio_core::runtime::frame(db, build, &a.animation, *t, view)?,
                    ))
                })
                .collect();
            let frames: Vec<(&folio_core::runtime::Animation, &folio_core::runtime::Frame)> =
                frames.iter().map(|(a, f)| (&a.animation, f)).collect();
            let stepped = build.base(db).with_step(db, step.max(1));
            let painted =
                folio_core::runtime::paint_frames(db, stepped, &page.fragment, &frames, states);
            painted.map(|fragment| Page {
                fragment,
                ..page.clone()
            })
        })
    }
}

/// The views of the elements of a slide that publish something other than
/// they do as they start, by their instances.
fn changed_views(
    dynamics: &Dynamics,
    slide: usize,
    view: impl Fn(ElementId) -> Option<View>,
) -> Vec<(Location, View)> {
    dynamics
        .on_slide(slide)
        .filter_map(|d| Some((d.location, view(d.id).filter(|v| !d.at_start(v))?)))
        .collect()
}

impl Animations {
    /// An animation's drawings at each of `times`, on the page of a step
    /// of its slide (SPEC §10.3, #1306): for each time, each of its
    /// drawings ([`Animated::draws`]) as the innermost box of its instance
    /// on the page, drawing where the time puts its primitives, as
    /// [`Animations::paint`] draws it. A drawing is `None` at a time where
    /// it draws its final state there (the time is `to`, or the state
    /// differs from the final state in more than where primitives stand)
    /// or the page does not show it; every one is `None` for an animation
    /// not of this deck. Fails when an edit to the world cancels it, or a
    /// query panics in a long-lived world ([`Failed`]).
    pub fn sample(
        &self,
        world: &World,
        page: &Page,
        step: u32,
        id: ElementId,
        times: &[Duration],
    ) -> Result<Vec<Vec<Option<Fragment>>>, Failed> {
        let Some(animated) = self.items.iter().find(|a| a.id == id) else {
            return Ok(times.iter().map(|_| Vec::new()).collect());
        };
        stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), Target::Live, self.variant.clone());
            sample_frames(db, build, &animated.animation, page, step, times)
        })
    }
}

/// [`Animations::sample`] on the database: an animation's drawings at each
/// of `times` on the page of a step of its slide, in a live build. The
/// leak check reads the frames as the presenter sends them (SPEC §6.4).
pub(crate) fn sample_frames(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    animation: &folio_core::runtime::Animation,
    page: &Page,
    step: u32,
    times: &[Duration],
) -> Vec<Vec<Option<Fragment>>> {
    let draws = &animation.draws;
    let stepped = build.base(db).with_step(db, step.max(1));
    times
        .iter()
        .map(|&t| {
            let none = || draws.iter().map(|_| None).collect();
            if animation.still || t == animation.to {
                return none();
            }
            let Some(frame) = folio_core::runtime::frame(db, build, animation, t, &|_| None) else {
                return none();
            };
            let Some(painted) = folio_core::runtime::paint_frames(
                db,
                stepped,
                &page.fragment,
                &[(animation, &frame)],
                &[],
            ) else {
                return none();
            };
            draws
                .iter()
                .map(|&draw| innermost(&painted, draw).cloned())
                .collect()
        })
        .collect()
}

/// The innermost box of an instance in a fragment, the first in painting
/// order: where a drawing's object is drawn.
pub(crate) fn innermost(fragment: &Fragment, location: Location) -> Option<&Fragment> {
    for (_, item) in fragment.items.iter() {
        let FragmentItem::Group(inner) = item else {
            continue;
        };
        if let Some(found) = innermost(inner, location) {
            return Some(found);
        }
        if inner.location() == location {
            return Some(inner);
        }
    }
    None
}
