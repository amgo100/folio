//! What one frame of the live target evaluates (SPEC §10.3, §10.6, §14.1;
//! #1307): the acceptance lesson's animated slide drawn at a time, and its
//! live region rendered again at a slider's value, each to the display
//! list a client receives.
//!
//! The instruction-count benchmarks (`benches/compile.rs`, group `live`)
//! and `folio-wall`'s scenarios `live-animate` and `live-region` both
//! measure through this module, so that both count the same work:
//!
//! - [`AnimationFrames::frame`] is a frame of the lesson's slide "The
//!   path is a parabola" while its animations run, the projectile and the
//!   graph of its vertical velocity both at one time: each function called
//!   at the time (`folio_core::runtime::frame`), the moved primitives
//!   drawn again in the final state's drawing and the plot drawn again on
//!   the step's page (`Animations::paint`), and that page's display list
//!   encoded for the wire, as `folio present` sends it every frame.
//! - [`RegionFrames::frame`] is the update of the lesson's slide "Explore:
//!   launch angle and speed" after its angle slider moves to a value not
//!   rendered before: the region's sub-pipeline (Evaluate, Style and
//!   Layout of what the value changes: the plot sampled again and the
//!   range written again), the region's box composed into the page, and
//!   the page's display list encoded. Values rendered before come from the
//!   runtime's render cache and cost nothing here, so this is the cost of
//!   a drag to a new value, the worst case of an input event.
//!
//! Both are prepared outside the measurement: the lesson compiled for the
//! live target, the slide laid out and one frame drawn, so that what is
//! measured is a frame in the middle of a run, not the first. Each frame
//! is at a time or value no frame before it used, so nothing it computes
//! is memoised from an earlier one.
//!
//! The live targets of SPEC §14.1 (#1310) are measured here too, in
//! process: [`StepFrames::step`], the next step as `folio present`'s
//! runtime makes it with every step laid out ahead, and
//! [`SliderFrames::frame`], a drag of the lesson's slider to a new value
//! through the runtime's session to the repainted page. `folio-wall`'s
//! `live-step` and `live-slider` time them, and `live-second` a second of
//! [`AnimationFrames`], sixty frames back to back.

use std::sync::Arc;
use std::time::Duration;

use folio::live::{
    self, Animations, Dynamics, LiveRegion, Position, Presentation, RegionRenderer, Regions,
};
use folio::{BuildMode, Name, Page, World};
use folio_component::{Abs, Point, PointerKind, Rect, SessionTime, Value, View};
use folio_runtime::{ElementId, LiveRegionSet, Session};

use crate::corpus::{self, Project};

/// The variant of the acceptance lesson that is its deck.
const VARIANT: &str = "slides";

/// The acceptance lesson (SPEC §15, `tests/corpus/lesson`), whose
/// `slides` variant is its deck.
pub fn lesson() -> Project {
    corpus::projects()
        .into_iter()
        .find(|project| project.name == "lesson")
        .expect("the lesson corpus project")
}

/// The slides of the acceptance lesson (SPEC §15).
pub const LESSON_SLIDES: usize = 20;

/// The acceptance lesson padded to `slides` slides, at least its own
/// [`LESSON_SLIDES`], with slides of text, a list built up step by step and
/// a formula added in a section at its end: a longer deck around the same
/// live region and animation, which a frame of the live target should not
/// cost more in (SPEC §10.6, "Update path"; #1396).
pub fn padded_lesson(slides: usize) -> Project {
    let mut project = lesson();
    let main = project
        .sources
        .get_mut("main.fol")
        .expect("the lesson's main.fol");
    main.push_str("\n= More practice\n");
    for n in LESSON_SLIDES + 1..=slides {
        main.push_str(&format!(
            "\n#slide[\n  == Practice {n}\n\n  A ball is launched at {u} m/s and {a}° above the \
             horizontal. #pause\n\n  - Resolve its velocity into components. #pause\n  - Find \
             its time of flight. #pause\n  - Find its range: $R = (u^2 sin 2 theta) / g$.\n]\n",
            u = 10 + n % 7,
            a = 20 + n % 50,
        ));
    }
    project
}

/// A project in a world for presenting, with its deck's variant.
fn presented(project: &Project) -> (World, Name) {
    (
        project.world(BuildMode::Build),
        Name::new(VARIANT).expect("a name"),
    )
}

/// The dynamic elements of the lesson's deck, and how to lay out a slide
/// of it for the live target.
fn dynamics(world: &World, variant: &Name) -> Dynamics {
    let slide = |i| Ok(live::slide(world, Some(variant), i)?.map(Arc::new));
    Dynamics::new(world, Some(variant), slide).expect("not cancelled")
}

/// The bytes of a page's display list as the wire carries it.
fn encoded(page: &Page) -> usize {
    let list = folio_render::DisplayList::from_fragment(&page.fragment);
    folio_render::wire::encode(&list).len()
}

/// The lesson's animated slide, ready to be drawn frame by frame.
pub struct AnimationFrames {
    world: World,
    animations: Animations,
    page: Page,
    slide: usize,
    step: u32,
    from: Duration,
    to: Duration,
    /// The frames drawn so far, the warm-up included.
    drawn: u64,
}

impl AnimationFrames {
    /// Frames of a run: [`Self::frame`] steps through evenly spaced
    /// times of the animation's parameter between `from` and `to` (240 is
    /// 60 frames a second over the lesson's 4 s `duration`).
    pub const FRAMES: u64 = 240;

    /// The lesson compiled for the live target, the slide of its
    /// animations laid out and one frame drawn.
    pub fn new() -> Self {
        Self::of(&lesson())
    }

    /// The same for another project with variant `slides`: the lesson in
    /// a longer deck, say. Its first animation that moves names the slide
    /// and the times; every animation of that slide is drawn at each
    /// time, on the step the first one's `on-step(n)` names, or on the
    /// slide's first step for another start.
    pub fn of(project: &Project) -> Self {
        let (world, variant) = presented(project);
        let dynamics = dynamics(&world, &variant);
        let slide = |i| Ok(live::slide(&world, Some(&variant), i)?.map(Arc::new));
        let animations =
            Animations::new(&world, Some(&variant), &dynamics, slide).expect("not cancelled");
        let animated = animations
            .items()
            .iter()
            .find(|a| !a.is_still())
            .expect("the lesson's projectile");
        let timeline = &animated.timeline;
        let (slide, from, to) = (timeline.slide, timeline.from, timeline.to);
        let step = match timeline.start {
            folio_runtime::Start::Step(n) => n,
            _ => 1,
        };
        let laid = live::slide(&world, Some(&variant), slide)
            .expect("not cancelled")
            .expect("the animation's slide");
        let page = laid.at(step).pages[0].clone();
        let mut frames = Self {
            world,
            animations,
            page,
            slide,
            step,
            from,
            to,
            drawn: 0,
        };
        frames.frame();
        frames
    }

    /// The next frame, at a time no frame drew before, before the
    /// animations' end: the bytes of its page's display list.
    pub fn frame(&mut self) -> usize {
        // Frame k of a run of FRAMES, at from + (to − from) · k / FRAMES,
        // with k from 1 to FRAMES − 1: never `from` itself, which the
        // final state's comparison may treat apart, nor `to`, which is the
        // laid-out page. Past one run, the times shift by a microsecond
        // per run, so that none repeats.
        let k = self.drawn % (Self::FRAMES - 1) + 1;
        let run = self.drawn / (Self::FRAMES - 1);
        self.drawn += 1;
        let span = (self.to - self.from).as_micros() as u64;
        let t = self.from
            + Duration::from_micros(span * k / Self::FRAMES + run % (span / Self::FRAMES).max(1));
        let painted = self
            .animations
            .paint(&self.world, &self.page, self.slide, self.step, |_| Some(t))
            .expect("not cancelled")
            .expect("a frame before the end moves");
        encoded(&painted)
    }
}

impl std::fmt::Debug for AnimationFrames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimationFrames")
            .field("slide", &self.slide)
            .field("step", &self.step)
            .field("drawn", &self.drawn)
            .finish_non_exhaustive()
    }
}

impl Default for AnimationFrames {
    fn default() -> Self {
        Self::new()
    }
}

/// The lesson's live region, ready to be rendered at new slider values.
pub struct RegionFrames {
    renderer: RegionRenderer,
    region: LiveRegion,
    page: Page,
    /// The first step of its slide that shows it.
    step: u32,
    /// The renderings so far, the warm-up included.
    rendered: i64,
}

impl RegionFrames {
    /// The angle slider's range in the lesson, in degrees.
    const ANGLES: (i64, i64) = (10, 80);

    /// The lesson compiled for the live target, the slide of its region
    /// laid out, its sub-pipeline warmed and one value rendered.
    pub fn new() -> Self {
        Self::of(&lesson())
    }

    /// The same for another project with the lesson's region (the first,
    /// with its `angle` and `speed` sliders) and variant `slides`,
    /// rendered on the first step of its slide that shows it.
    pub fn of(project: &Project) -> Self {
        let (world, variant) = presented(project);
        let dynamics = dynamics(&world, &variant);
        let slide = |i| Ok(live::slide(&world, Some(&variant), i)?.map(Arc::new));
        let regions =
            Regions::new(&world, Some(&variant), &dynamics, slide).expect("not cancelled");
        let region = regions
            .regions()
            .first()
            .expect("the lesson's live region")
            .clone();
        let laid = live::slide(&world, Some(&variant), region.region.slide)
            .expect("not cancelled")
            .expect("the region's slide");
        let step = (1..=laid.step_count())
            .find(|&step| region.rect_on(step).is_some())
            .expect("a step that shows the region");
        let page = laid.at(step).pages[0].clone();
        let mut renderer = regions.renderer(&world);
        renderer.warm();
        let mut frames = Self {
            renderer,
            region,
            page,
            step,
            rendered: 0,
        };
        frames.frame();
        frames
    }

    /// The region at the next angle no rendering used before, composed
    /// into its page: the bytes of the page's display list.
    pub fn frame(&mut self) -> usize {
        // The angle steps by one degree through the slider's range, and
        // the speed, off the slider's grid of 0.5 m/s so that no pair is
        // the defaults or a sample, by a hundredth of a metre per second
        // each time the angles run out, from 12.25 to 19.24 m/s and round
        // again: no pair repeats within 49,700 renderings.
        let (low, high) = Self::ANGLES;
        let count = high - low + 1;
        let angle = low + self.rendered % count;
        let speed = 12.25 + ((self.rendered / count) % 700) as f64 / 100.0;
        self.rendered += 1;
        let values = [
            (Name::new("angle").expect("a name"), Value::Int(angle)),
            (
                Name::new("speed").expect("a name"),
                Value::Number(speed.into()),
            ),
        ];
        let rendering = self
            .renderer
            .rendering(
                self.region.id(),
                self.step,
                &values,
                // The lesson's region binds no button, so its seed is its
                // own with no presses, as the runtime gives it.
                folio_runtime::region_seed(self.region.region.seed, []),
            )
            .expect("a rendering");
        let page = live::compose(&self.page, &[(&self.region, &rendering)])
            .expect("a value other than the defaults changes the box");
        encoded(&page)
    }
}

impl std::fmt::Debug for RegionFrames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegionFrames")
            .field("region", &self.region.id())
            .field("rendered", &self.rendered)
            .finish_non_exhaustive()
    }
}

impl Default for RegionFrames {
    fn default() -> Self {
        Self::new()
    }
}

/// The interval of the session clock between two frames, a frame at
/// 60 Hz.
const FRAME: Duration = folio_runtime::FRAME;

/// The live regions of a deck with their renderings, as `folio present`'s
/// runtime keeps them: `None` for a deck without any.
fn region_set(
    world: &World,
    variant: &Name,
    dynamics: &Dynamics,
) -> Option<(Regions, LiveRegionSet<RegionRenderer>)> {
    let slide = |i| Ok(live::slide(world, Some(variant), i)?.map(Arc::new));
    let regions = Regions::new(world, Some(variant), dynamics, slide).expect("not cancelled");
    if regions.regions().is_empty() {
        return None;
    }
    let mut set = regions.set(world);
    set.pipeline_mut().warm();
    Some((regions, set))
}

/// The runtime's session of a deck, started, with the timelines of its
/// animations, as `folio present`'s runtime makes it.
fn session(world: &World, variant: &Name, dynamics: &Dynamics) -> Session {
    let slide = |i| Ok(live::slide(world, Some(variant), i)?.map(Arc::new));
    let animations = Animations::new(world, Some(variant), dynamics, slide).expect("not cancelled");
    let mut session = dynamics.session();
    session.set_timelines(animations.timelines());
    session.start();
    session
}

/// What a window shows of a step, as `folio present`'s runtime makes it
/// (SPEC §10.5, §11.4): the step's page painted for the views of the
/// dynamic elements on it and with its live regions' renderings composed
/// in, encoded for the wire, its bytes; 0 where nothing on the page
/// changes, and the window shows the step's display list, which it was
/// sent ahead.
fn painted(
    world: &World,
    dynamics: &Dynamics,
    regions: Option<&mut (Regions, LiveRegionSet<RegionRenderer>)>,
    session: &Session,
    now: SessionTime,
    page: &Page,
    (slide, step): (usize, u32),
) -> usize {
    let runtime = session.runtime();
    let views: Vec<(ElementId, View)> = dynamics
        .on_slide(slide)
        .filter_map(|d| Some((d.id, runtime.view(d.id)?)))
        .collect();
    let viewed = dynamics
        .paint(world, page, slide, step, |id| {
            views
                .iter()
                .find(|(v, _)| *v == id)
                .map(|(_, view)| view.clone())
        })
        .expect("not cancelled");
    let composed = regions.and_then(|(regions, set)| {
        let shown = set.shown(session, now);
        let placed: Vec<_> = shown
            .regions
            .iter()
            .filter_map(|(id, _, rendering)| Some((regions.get(*id)?, &**rendering.as_ref()?)))
            .collect();
        live::compose(viewed.as_ref().unwrap_or(page), &placed)
    });
    composed.or(viewed).map_or(0, |page| encoded(&page))
}

/// The lesson presented step by step, every slide laid out ahead (SPEC
/// §14.1, "next step on screen, step layouts precomputed"; #1310).
///
/// [`StepFrames::step`] is what `folio present`'s runtime does when the
/// presenter moves to the next step, before a window can draw it: the
/// session moved there (which starts the countdowns that start on it),
/// the dynamic elements' views painted into the step's page and the live
/// regions rendered at what they read and composed in, the page encoded
/// where that changed it. The step's own display list was sent ahead, as
/// `folio present` sends the steps of the slides around the one shown, so
/// a step with nothing to paint costs only the move. The window's drawing
/// of the list, a few milliseconds in Chromium, is measured by
/// `crates/folio-preview/tests/present.cjs`.
pub struct StepFrames {
    world: World,
    presentation: Presentation,
    dynamics: Dynamics,
    regions: Option<(Regions, LiveRegionSet<RegionRenderer>)>,
    session: Session,
    at: Position,
    clock: Duration,
}

impl StepFrames {
    /// The lesson compiled for the live target, every step of every slide
    /// laid out and its regions warmed, at its first step: the steps of
    /// a first pass through the deck paint each view the first time, and
    /// those of later passes find what they paint again memoised.
    pub fn new() -> Self {
        Self::of(&lesson())
    }

    /// The same for another project with variant `slides`.
    pub fn of(project: &Project) -> Self {
        let (world, variant) = presented(project);
        let mut presentation = Presentation::new(&world, Some(&variant))
            .expect("not cancelled")
            .expect("a deck");
        presentation.prepare_all(&world).expect("not cancelled");
        let dynamics = dynamics(&world, &variant);
        let regions = region_set(&world, &variant, &dynamics);
        let session = session(&world, &variant, &dynamics);
        Self {
            world,
            presentation,
            dynamics,
            regions,
            session,
            at: Position::START,
            clock: Duration::ZERO,
        }
    }

    /// Moves to the next step, from the deck's last back to its first: the
    /// bytes of the page painted for it, 0 where the window draws the
    /// list it was sent ahead.
    pub fn step(&mut self) -> usize {
        let slides = self.presentation.slides().clone();
        let next = self.at.forward(&slides);
        self.at = if next == self.at {
            Position::START
        } else {
            next
        };
        self.clock += FRAME;
        let now = SessionTime::from_duration(self.clock);
        self.session.advance_to(now);
        self.session.go_to(self.at.slide, self.at.step);
        let layout = self
            .presentation
            .layout(self.at)
            .expect("every slide laid out ahead");
        let page = layout.pages.first().expect("a page");
        painted(
            &self.world,
            &self.dynamics,
            self.regions.as_mut(),
            &self.session,
            now,
            page,
            (self.at.slide, self.at.step),
        )
    }

    /// Where the presentation stands.
    pub fn at(&self) -> Position {
        self.at
    }
}

impl std::fmt::Debug for StepFrames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepFrames")
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl Default for StepFrames {
    fn default() -> Self {
        Self::new()
    }
}

/// The lesson's slider dragged in process (SPEC §14.1, "live input
/// (slider drag) to repainted region"; #1310).
///
/// [`SliderFrames::frame`] is a move of the pointer that drags the angle
/// slider of "Explore: launch angle and speed" to a value not rendered
/// before, a frame after the last, taken as `folio present`'s runtime
/// takes it: the session delivers the move to the slider, which publishes
/// its new value; the region renders at it (from its cache where it
/// rendered those values before, which this avoids); the slider's view and
/// the rendering are painted into the step's page, which is encoded for
/// the wire. [`RegionFrames`] times the rendering alone.
pub struct SliderFrames {
    world: World,
    dynamics: Dynamics,
    regions: Option<(Regions, LiveRegionSet<RegionRenderer>)>,
    session: Session,
    page: Page,
    slide: usize,
    step: u32,
    /// The angle and speed sliders' reserved boxes.
    angle: Rect,
    speed: Rect,
    clock: Duration,
    /// The moves so far, the warm-up included.
    moved: i64,
}

impl SliderFrames {
    /// The angle and speed sliders' ranges in the lesson, in their steps:
    /// 10° to 80° by 1°, and 5 to 20 m/s by 0.5 m/s.
    const ANGLES: i64 = 71;
    const SPEEDS: i64 = 31;
    /// The speed's default, 12 m/s, its step from 5 m/s, which the drag
    /// leaves out: the build rendered the defaults and the samples (30°
    /// and 60°) at it.
    const DEFAULT_SPEED: i64 = 14;

    /// The lesson presented at the step of its region's slide that first
    /// shows the region, the angle slider pressed and moved once.
    pub fn new() -> Self {
        Self::of(&lesson())
    }

    /// The same for another project with the lesson's region slide (its
    /// first region, on a slide whose first two dynamic elements are the
    /// `angle` and `speed` sliders) and variant `slides`.
    pub fn of(project: &Project) -> Self {
        let (world, variant) = presented(project);
        let dynamics = dynamics(&world, &variant);
        let regions = region_set(&world, &variant, &dynamics);
        let region = regions
            .as_ref()
            .and_then(|(regions, _)| regions.regions().first().cloned())
            .expect("the lesson's live region");
        let slide = region.region.slide;
        let laid = live::slide(&world, Some(&variant), slide)
            .expect("not cancelled")
            .expect("the region's slide");
        let step = (1..=laid.step_count())
            .find(|&step| region.rect_on(step).is_some())
            .expect("a step that shows the region");
        let page = laid.at(step).pages[0].clone();
        let slider = |name: &str| {
            dynamics
                .on_slide(slide)
                .find(|d| {
                    matches!(d.fields().field("name"), Some(Value::Str(n)) if n.as_str() == name)
                })
                .unwrap_or_else(|| panic!("the `{name}` slider"))
                .placement
                .rect
        };
        let (angle, speed) = (slider("angle"), slider("speed"));
        let mut session = session(&world, &variant, &dynamics);
        session.go_to(slide, step);
        let mut frames = Self {
            world,
            dynamics,
            regions,
            session,
            page,
            slide,
            step,
            angle,
            speed,
            clock: Duration::ZERO,
            moved: 0,
        };
        frames.frame();
        frames
    }

    /// The middle of the `k`-th of `count` equal parts of a slider's box:
    /// where the pointer sets its `k`-th value.
    fn place(rect: Rect, k: i64, count: i64) -> Point {
        let x = rect.origin.x.to_pt() + rect.size.width.to_pt() * (k as f64 + 0.5) / count as f64;
        let y = rect.origin.y.to_pt() + rect.size.height.to_pt() / 2.0;
        Point::new(Abs::pt(x), Abs::pt(y))
    }

    /// Drags the angle slider to its next value, a frame after the last
    /// move: the bytes of the page the window is sent. Each time the
    /// angles run out, the speed slider is clicked one step on, within
    /// that frame, to a speed other than the default, so no pair of
    /// values repeats, nor is one the build rendered, within 2,130 moves;
    /// after that the region's render cache may hold them, so a run
    /// longer than that measures less than a drag.
    pub fn frame(&mut self) -> usize {
        let k = self.moved % Self::ANGLES;
        let lap = self.moved / Self::ANGLES;
        self.moved += 1;
        self.clock += FRAME;
        let now = SessionTime::from_duration(self.clock);
        self.session.advance_to(now);
        if k == 0 {
            // A new speed, then the angle slider pressed at its first
            // value, which captures the pointer for the drag.
            self.session
                .pointer(PointerKind::Up, Self::place(self.angle, 0, 1));
            // The speeds but the default's, in turn.
            let mut index = (lap + 1) % (Self::SPEEDS - 1);
            if index >= Self::DEFAULT_SPEED {
                index += 1;
            }
            let speed = Self::place(self.speed, index, Self::SPEEDS);
            self.session.pointer(PointerKind::Down, speed);
            self.session.pointer(PointerKind::Up, speed);
            self.session
                .pointer(PointerKind::Down, Self::place(self.angle, 0, Self::ANGLES));
        } else {
            self.session
                .pointer(PointerKind::Move, Self::place(self.angle, k, Self::ANGLES));
        }
        painted(
            &self.world,
            &self.dynamics,
            self.regions.as_mut(),
            &self.session,
            now,
            &self.page,
            (self.slide, self.step),
        )
    }
}

impl std::fmt::Debug for SliderFrames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliderFrames")
            .field("moved", &self.moved)
            .finish_non_exhaustive()
    }
}

impl Default for SliderFrames {
    fn default() -> Self {
        Self::new()
    }
}
