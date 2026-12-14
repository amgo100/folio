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
//! is memoised from an earlier one. #1310, the benchmarks of the live
//! targets, builds on these.

use std::sync::Arc;
use std::time::Duration;

use folio::live::{self, Animations, Dynamics, LiveRegion, RegionRenderer, Regions};
use folio::{BuildMode, Name, Page, World};
use folio_component::Value;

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
