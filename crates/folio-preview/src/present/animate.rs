//! Continuous animation in `folio present` (SPEC §10.3, #133, #1306): the
//! deck's `#animate` elements run as timelines of the runtime's session,
//! and every window draws them itself, from a table of each animation's
//! frames that it is sent once.
//!
//! The runtime's thread hands the session the deck's timelines
//! ([`folio::live::Animations::timelines`]) when it starts, so that start
//! conditions, the presenter's start and pause keys and `retrigger` reach
//! them as they reach dynamic elements. A thread of its own samples each
//! animation once, when the deck comes to its slide or a slide beside it
//! ([`sample`]): its function
//! called at [`RATE`] times a second of its duration, from `from` to `to`,
//! and its drawings drawn at each time as [`folio::live::Animations::paint`]
//! draws them, laying nothing else out ([`folio::live::Animations::sample`]).
//! A window is sent the table of a slide's animations once, as an
//! `animation` message and a binary message per frame; the `views` message
//! then tells it where each timeline stands only when that changes, on a
//! trigger or the pause key ([`folio_runtime::TimelineRun`]), and the
//! window runs the clock and draws the frame each display frame shows. The
//! server sends events, never frames.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use folio::live::{self, Animated, Animations, LiveSlide};
use folio::{Name, World};
use folio_component::{Fragment, FragmentItem, Location, SessionTime};
use folio_render::{Command, DisplayList, Span};
use folio_runtime::{ElementId, Session, Start, TimelineRun};
use serde::Serialize;
use tokio::sync::broadcast;

use super::Note;

/// How many frames a table holds for each second of an animation's
/// duration: one for each frame of a 60 Hz display.
pub(crate) const RATE: u64 = 60;

/// The most frames a table holds for one animation: half a minute at
/// [`RATE`]. A longer animation is sampled more sparsely, and a window
/// shows the nearest frame.
pub(crate) const MAX_FRAMES: u64 = 1800;

/// How many frames are sampled at a time, between which sampling stops
/// when the presentation does.
const CHUNK: usize = 30;

/// The layout index that a frame's binary message carries.
pub(crate) const ANIMATION: u32 = 0xFFFF_FFFE;

/// The number of frames after the first in an animation's table: [`RATE`]
/// a second of its duration, one at least and [`MAX_FRAMES`] at most.
pub(crate) fn frame_count(duration: Duration) -> u64 {
    let micros = u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
    micros
        .saturating_mul(RATE)
        .div_ceil(1_000_000)
        .clamp(1, MAX_FRAMES)
}

/// The time parameter of frame `k` of `n`: from `from` to `to` in
/// proportion, in whole microseconds.
pub(crate) fn frame_time(from: Duration, to: Duration, k: u64, n: u64) -> Duration {
    let span = to.saturating_sub(from).as_micros();
    let part = span * u128::from(k) / u128::from(n.max(1));
    from + Duration::from_micros(u64::try_from(part).unwrap_or(u64::MAX))
}

/// Where a drawing of an animation stands in a page's display list: the
/// index of its box (a `Box` item), how many items after it draw it, and
/// the box's top-left corner in points. A window draws a frame's items,
/// moved by the corner, in place of those items.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct Place(usize, usize, f32, f32);

/// Where each of `draws` stands in the display list of a page, as
/// [`DisplayList::from_fragment`] makes it: `None` for one the page does
/// not show, or shows hidden, drawing nothing.
pub(crate) fn places(page: &Fragment, draws: &[Location]) -> Vec<Option<Place>> {
    if draws.is_empty() {
        return Vec::new();
    }
    places_in(page, &DisplayList::from_fragment(page), draws)
}

/// [`places`] in the page's display list, made once for several
/// animations.
fn places_in(page: &Fragment, list: &DisplayList, draws: &[Location]) -> Vec<Option<Place>> {
    draws
        .iter()
        .map(|&draw| {
            let mut next = 0;
            let (index, inner) = locate(page, draw, &mut next)?;
            // The walk counts items as the list does; the item it finds
            // must be the drawing's box.
            let item = list.items.get(index)?;
            let Command::Box(rect) = item.command else {
                return None;
            };
            if item.span != Span::from(draw) {
                return None;
            }
            let count = DisplayList::from_fragment(inner).items.len();
            (count > 0 && index + count < list.items.len())
                .then_some(Place(index, count, rect.x, rect.y))
        })
        .collect()
}

/// The innermost box of an instance in a fragment, the first in painting
/// order, as [`folio::live::Animations::sample`] finds it, with the index
/// of its `Box` item in the fragment's display list, counting from `next`
/// the items [`DisplayList::from_fragment`] makes: a box for each nested
/// fragment before its items, and one for each run of glyphs, shape,
/// object and image.
fn locate<'f>(
    fragment: &'f Fragment,
    location: Location,
    next: &mut usize,
) -> Option<(usize, &'f Fragment)> {
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(inner) => {
                let index = *next;
                *next += 1;
                if let Some(found) = locate(inner, location, next) {
                    return Some(found);
                }
                if inner.location() == location {
                    return Some((index, inner));
                }
            }
            FragmentItem::Text(_)
            | FragmentItem::Shape { .. }
            | FragmentItem::Object(_)
            | FragmentItem::Image(_) => *next += 1,
            _ => {}
        }
    }
    None
}

/// The animations of a slide as a window is sent them, once: the
/// `animation` message and a binary message for each frame of each
/// drawing that differs from its final state.
pub(crate) struct Table {
    /// The `animation` message.
    pub(crate) json: String,
    /// The binary messages of the frames.
    pub(crate) frames: Vec<Arc<[u8]>>,
}

/// An animation of a slide, as the `animation` message gives it.
#[derive(Serialize)]
struct AnimationEntry {
    /// Its number, as a string, as the `views` message names it.
    id: String,
    /// Its times in microseconds: its time parameter at the start and at
    /// the end, and how long it runs.
    from: u64,
    to: u64,
    duration: u64,
    /// The step that starts it moving forward, for `on-step(n)`.
    start: Option<u32>,
    /// How many frames after the first its table holds.
    frames: u64,
    /// For each step of the slide, from the first, and each page of the
    /// step, where each of its drawings stands in the page.
    steps: Vec<Vec<Vec<Option<Place>>>>,
}

#[derive(Serialize)]
struct AnimationMessage<'a> {
    r#type: &'static str,
    slide: usize,
    animations: &'a [AnimationEntry],
}

/// The table of the animations of a slide that move, drawn on `laid`; `None`
/// where none of them moves or is shown, or the samples could not be
/// drawn.
pub(crate) fn table(
    world: &World,
    animations: &Animations,
    slide: usize,
    laid: &LiveSlide,
    halt: &AtomicBool,
) -> Option<Table> {
    let mut entries = Vec::new();
    let mut frames = Vec::new();
    let moving: Vec<&Animated> = animations
        .on_slide(slide)
        .filter(|a| !a.is_still())
        .collect();
    for animated in moving {
        if halt.load(Ordering::Relaxed) {
            return None;
        }
        let steps: Vec<Vec<Vec<Option<Place>>>> = (1..=laid.step_count())
            .map(|step| {
                let pages = laid.at(step).pages.iter();
                pages
                    .map(|page| places(&page.fragment, animated.draws()))
                    .collect()
            })
            .collect();
        // Sampled on the step that starts it, where that shows it, else on
        // the first step that shows it, in that step's styles: what it
        // shows while it moves.
        let shown_on = |step: u32| {
            let pages = steps.get(step.saturating_sub(1) as usize)?;
            let part = pages
                .iter()
                .position(|page| page.iter().any(Option::is_some))?;
            Some((step, part..pages.len()))
        };
        let starts = match animated.timeline.start {
            Start::Step(n) => shown_on(n),
            _ => None,
        };
        let Some((step, parts)) = starts.or_else(|| (1..=laid.step_count()).find_map(shown_on))
        else {
            continue;
        };
        let timeline = &animated.timeline;
        let n = frame_count(timeline.duration);
        let times: Vec<Duration> = (0..=n)
            .map(|k| frame_time(timeline.from, timeline.to, k, n))
            .collect();
        // In chunks, so that the presentation stops without waiting for
        // a long animation's every frame.
        // Each drawing is sampled on the page it stands on: an animation of
        // several drawings may be broken across pages.
        let mut samples: Vec<Vec<Option<Fragment>>> = Vec::with_capacity(times.len());
        for (part, page) in laid.at(step).pages.iter().enumerate() {
            let shown = |step: &[Vec<Option<Place>>]| step[part].iter().any(Option::is_some);
            if !parts.contains(&part) || !shown(&steps[step.saturating_sub(1) as usize]) {
                continue;
            }
            let mut drawn = Vec::with_capacity(times.len());
            for chunk in times.chunks(CHUNK) {
                if halt.load(Ordering::Relaxed) {
                    return None;
                }
                match animations.sample(world, page, step, animated.id, chunk) {
                    Ok(chunk) => drawn.extend(chunk),
                    Err(_) => break,
                }
            }
            if samples.is_empty() {
                samples = drawn;
                continue;
            }
            for (all, here) in samples.iter_mut().zip(drawn) {
                for (all, here) in all.iter_mut().zip(here) {
                    if all.is_none() {
                        *all = here;
                    }
                }
            }
        }
        // An animation that could not be sampled shows its final state.
        if samples.len() != times.len() {
            continue;
        }
        let index = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        for (k, drawn) in samples.iter().enumerate() {
            for (d, fragment) in drawn.iter().enumerate() {
                let Some(fragment) = fragment else { continue };
                let list = DisplayList::from_fragment(fragment);
                let mut message = Vec::new();
                for n in [
                    u32::try_from(slide).unwrap_or(u32::MAX),
                    ANIMATION,
                    index,
                    u32::try_from(d).unwrap_or(u32::MAX),
                    u32::try_from(k).unwrap_or(u32::MAX),
                ] {
                    message.extend_from_slice(&n.to_le_bytes());
                }
                message.extend_from_slice(&folio_render::wire::encode(&list));
                frames.push(Arc::from(message));
            }
        }
        entries.push(AnimationEntry {
            id: animated.id.0.to_string(),
            from: micros(timeline.from),
            to: micros(timeline.to),
            duration: micros(timeline.duration),
            start: match timeline.start {
                Start::Step(n) => Some(n),
                _ => None,
            },
            frames: n,
            steps,
        });
    }
    if entries.is_empty() {
        return None;
    }
    let json = serde_json::to_string(&AnimationMessage {
        r#type: "animation",
        slide,
        animations: &entries,
    })
    .ok()?;
    Some(Table { json, frames })
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// The tables of a deck's slides, by slide, as the sampling thread makes
/// them.
pub(crate) type Tables = Arc<Mutex<BTreeMap<usize, Arc<Table>>>>;

/// How often the sampling thread looks at where the deck is.
const LOOK: Duration = Duration::from_millis(50);

/// Samples the animations of each slide that has one into `tables` once
/// the deck shows it or a slide beside it (`shown`, which the runtime's
/// thread keeps), as the slides around the one shown are laid out ahead,
/// so that sampling takes no time from the slides far from it; tells the
/// windows of each table as it is made. Stops when `halt` is set.
pub(crate) fn sample(
    world: &World,
    variant: Option<&Name>,
    animations: &Animations,
    tables: &Tables,
    notes: &broadcast::Sender<Note>,
    shown: &AtomicUsize,
    halt: &AtomicBool,
) {
    let mut slides: Vec<usize> = animations
        .items()
        .iter()
        .filter(|a| !a.is_still())
        .map(|a| a.timeline.slide)
        .collect();
    slides.dedup();
    while !slides.is_empty() {
        if halt.load(Ordering::Relaxed) {
            return;
        }
        let at = shown.load(Ordering::Relaxed);
        let Some(next) = (0..slides.len())
            .filter(|&i| slides[i].abs_diff(at) <= 1)
            .min_by_key(|&i| (slides[i].abs_diff(at), slides[i]))
        else {
            std::thread::sleep(LOOK);
            continue;
        };
        let slide = slides.remove(next);
        let Ok(Some(laid)) = live::slide(world, variant, slide) else {
            continue;
        };
        if let Some(table) = table(world, animations, slide, &laid, halt) {
            tables
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(slide, Arc::new(table));
            let _ = notes.send(Note::Animation);
        }
    }
}

/// Where a timeline stands, as the `views` message gives it: `waiting`,
/// `running` or `held`, and how long it had run when the message was made,
/// in microseconds.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct RunMessage {
    id: String,
    run: &'static str,
    elapsed: u64,
    /// Where each of its drawings stands in the list the step shows: its
    /// layout or the page painted for its dynamic elements. A window leaves
    /// what has no place as the list has it.
    places: Vec<Option<Place>>,
}

/// Where the timelines of a slide's animations that move stand, in
/// document order: what changes only on events.
pub(crate) fn runs(
    session: &Session,
    animations: &Animations,
    slide: usize,
) -> Vec<(ElementId, TimelineRun)> {
    animations
        .on_slide(slide)
        .filter(|a| !a.is_still())
        .filter_map(|a| Some((a.id, session.timeline_run(a.id)?)))
        .collect()
}

/// The `views` message's entries for the timelines of a slide, at session
/// time `now`, with their drawings' places on `page`, the page the step
/// shows. Those of `painted` are on that page as they are, and have no
/// places.
pub(crate) fn run_messages(
    animations: &Animations,
    runs: &[(ElementId, TimelineRun)],
    painted: &[(ElementId, Duration)],
    page: Option<&Fragment>,
    now: SessionTime,
) -> Vec<RunMessage> {
    // The page's display list, made once for all of them.
    let list = match page {
        Some(page) if !runs.is_empty() => Some((page, DisplayList::from_fragment(page))),
        _ => None,
    };
    runs.iter()
        .filter_map(|(id, run)| {
            let animated = animations.items().iter().find(|a| a.id == *id)?;
            let (name, elapsed) = match *run {
                TimelineRun::Running { since, before } => {
                    ("running", before.saturating_add(now.since(since)))
                }
                TimelineRun::Held { elapsed } => ("held", elapsed),
                _ => ("waiting", Duration::ZERO),
            };
            Some(RunMessage {
                id: id.0.to_string(),
                run: name,
                elapsed: micros(elapsed),
                places: match &list {
                    Some((page, list)) if !painted.iter().any(|(p, _)| p == id) => {
                        places_in(page, list, animated.draws())
                    }
                    _ => vec![None; animated.draws().len()],
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_hold_sixty_frames_a_second() {
        assert_eq!(frame_count(Duration::from_secs(4)), 240);
        assert_eq!(frame_count(Duration::from_micros(1)), 1);
        assert_eq!(frame_count(Duration::from_millis(1010)), 61);
        assert_eq!(frame_count(Duration::from_secs(3600)), MAX_FRAMES);
        let (from, to) = (Duration::ZERO, Duration::from_millis(2400));
        assert_eq!(frame_time(from, to, 0, 240), from);
        assert_eq!(frame_time(from, to, 120, 240), Duration::from_millis(1200));
        assert_eq!(frame_time(from, to, 240, 240), to);
    }

    #[test]
    fn an_animation_over_two_pages_moves_on_both() {
        // Two drawings, the second on the slide's second page (#2044).
        let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n";
        let ball = "#draw(unit: 2cm, alt: \"A ball.\")[\n      #path((0, 0), (0, 4))\n      \
                    #shape(circle((1, t / 1s), 0.2))\n    ]";
        let text = format!(
            "#slide[\n  #animate(from: 0s, to: 1s, duration: 1s, start: on-step(1), t => [\n    \
             {ball}\n\n    {ball}\n\n    {ball}\n  ])\n]\n"
        );
        let mut world = World::new(manifest).unwrap();
        world.set_source("main.fsty", "").unwrap();
        world.set_source("main.fol", &text).unwrap();
        let laid = live::slide(&world, None, 0).unwrap().unwrap();
        let slide = |_| Ok(Some(Arc::new(laid.clone())));
        let dynamics = live::Dynamics::new(&world, None, slide).unwrap();
        let animations = Animations::new(&world, None, &dynamics, slide).unwrap();
        let table = table(&world, &animations, 0, &laid, &AtomicBool::new(false)).unwrap();
        let mut drawn = std::collections::BTreeSet::new();
        for frame in &table.frames {
            drawn.insert(u32::from_le_bytes(frame[12..16].try_into().unwrap()));
        }
        assert!(laid.at(1).pages.len() > 1);
        assert_eq!(drawn, [0, 1, 2].into());
    }
}
