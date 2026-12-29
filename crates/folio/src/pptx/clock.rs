//! The dynamic elements of packages in PowerPoint (SPEC §10.5, §11.3,
//! D-1641-1).
//!
//! An element that its package draws, such as a timer, is a group of shapes
//! of its first state (`crate::dynamic`) on every slide that shows it.
//! Where a clock brings it from its start to an end, PowerPoint plays it on
//! the slide it starts on: its group becomes a layer for each part that
//! changes, and a timeline ([`folio_ooxml::deck::timeline`]) of effects at
//! the times of its states, read from its drawing in each:
//!
//! - a ring, a full circle at the start that is an arc of itself half way,
//!   is a circle that a wheel exit empties over the element's whole time, in
//!   another colour from the moment a state gives its arc one;
//! - what a state brings into view, such as a word at the warning or the
//!   box of the line after it, appears then, and what it takes out of view
//!   disappears;
//! - at the end everything shows its last state.
//!
//! What follows the clock otherwise, the figures and any other shape that
//! the time moves, stays as it starts until the end: PowerPoint counts no
//! text down. An element that a step starts begins with that step's click,
//! one without a start condition with its slide, and one started by a click
//! on it with a click after the slide's others. One that starts another
//! way, that a step of its slide changes, or that a click would follow,
//! which ends PowerPoint's running effects, stands still in its first
//! state, and so does one whose states go round without an end. The export
//! report says which.
//!
//! One that clicks on it alone change, up to a last state, such as a score,
//! plays by those clicks ([`by_clicks`]): its layers are made as those of a
//! clock, a click in the place of a time, and an unseen shape over them is
//! what is clicked ([`folio_ooxml::deck::interactive`]), as the look it has
//! at one click is out of view after the next. It plays on the one slide
//! that shows it, where no step changes it.
//!
//! What its states restyle outside it plays with it (D-1712-2): the step
//! planner has made the effects of each moment ([`super::native::join`]),
//! which wait on their slide ([`waiting`]) for the click it starts on, or
//! with its group as their trigger ([`waiting_clicks`]). One
//! that does not play is reported back, for the deck to be made again with
//! it in its static state.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;
use std::time::Duration;

use folio_component::{Location, Point};
use folio_core::db::{Build, Db};
use folio_core::layout::resolved::{ResolvedDrawing, ResolvedKind};
use folio_core::motion::Animation;
use folio_core::runtime::{Scene, Schedule, Site, StartSite};
use folio_ooxml::deck::effects::{Animated, Class, Effect, Preset, Target};
use folio_ooxml::deck::interactive::Interactive;
use folio_ooxml::deck::motion::Begin;
use folio_ooxml::deck::timeline::{Timed, Timeline};
use folio_ooxml::deck::{DeckSlide, Shape};
use folio_ooxml::pptx::Frame;
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::StillReason;
use folio_ooxml::shapes::{self, Drawing, Geometry, Item, Preset as Outline, Rgba};
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::extents::Boxes;
use crate::dynamic::{Drawn, Dynamic, Key, Part};

/// The dynamic elements of a deck, by location: each as the last of its slides' steps
/// made it.
pub(super) type Dynamics = HashMap<Location, Rc<Dynamic>>;

/// What PowerPoint does not play of each element, by location: `None` where
/// it plays all of it.
pub(crate) type Stills = Vec<(Location, Option<StillReason>)>;

/// What [`apply`] reads of the deck.
pub(super) struct Cx<'a> {
    /// The deck's provenance, by id.
    pub provenance: &'a [(Span, Location)],
    pub dynamics: &'a Dynamics,
    /// The boxes of the build's own layout, and its drawings.
    pub boxes: &'a Boxes,
    pub drawn: &'a Drawn,
    /// Each element that plays with what its states restyle outside it
    /// ([`folio_core::runtime::restyled_by`]).
    pub restyled: &'a [(Location, Location)],
    /// The slides that a flipbook's frames come before, as slides of their
    /// own ([`super::flipbook::split`]).
    pub split: &'a HashSet<usize>,
}

/// The click of a timeline that waits for the element whose states make its
/// effects.
const WAITING: Begin = Begin::Click(u32::MAX);

/// What the moments of a slide change on it, until [`apply`] plays it.
pub(super) fn waiting(effects: Vec<Timed>) -> Timeline {
    Timeline {
        begin: WAITING,
        effects,
    }
}

/// What clicks on the dynamic element whose group is the shape at `own` change on its
/// slide, by the number of the click, until [`apply`] plays it.
pub(super) fn waiting_clicks(own: usize, clicks: Vec<super::native::Click>) -> Interactive {
    let mut out = Interactive {
        trigger: Target::Shape(own),
        clicks: Vec::new(),
    };
    for (click, effects) in clicks {
        at_click(&mut out.clicks, click).extend(effects);
    }
    out
}

/// The effects of a click, by its number from 1.
fn at_click(clicks: &mut Vec<Vec<Animated>>, click: u32) -> &mut Vec<Animated> {
    let n = (click.max(1) - 1) as usize;
    if clicks.len() <= n {
        clicks.resize_with(n + 1, Vec::new);
    }
    &mut clicks[n]
}

/// Plays the build's dynamic elements on its slides (see the module docs), as
/// [`super::motion::apply`] writes motion paths. What it leaves still;
/// those of them that the deck was to play by time join `unplayed`.
pub(super) fn apply(
    db: &dyn Db,
    build: Build<'_>,
    fitted: &mut [DeckSlide],
    groups: &[(usize, Range<usize>, usize)],
    steps: &[RangeInclusive<u32>],
    cx: &Cx<'_>,
    unplayed: &mut Vec<Location>,
) -> Stills {
    let mut stills = Stills::new();
    // A sample's slides stand still, as sample pages do.
    if build.sample(db).is_some() {
        return stills;
    }
    let mut sites: Vec<Site> = folio_core::runtime::sites(db, build)
        .into_iter()
        .filter(|site| cx.dynamics.contains_key(&site.element.location))
        .collect();
    // Those a step starts first: a click on another comes after the slide's
    // clicks.
    sites.sort_by_key(|site| !matches!(site.start, None | Some(StartSite::Step(_))));
    let animations = folio_core::motion::animations(db, build);
    let follows = folio_core::runtime::follows(db, build);
    let played = build.played(db).as_ref();
    for site in &sites {
        let location = site.element.location;
        let Some((_, range, _)) = groups.iter().find(|(group, ..)| *group == site.slide) else {
            continue;
        };
        // The last slide that shows it.
        let last = range.clone().rev().find_map(|at| {
            let slide = fitted.get(at)?;
            Some((at, index_of(slide, location, cx.provenance)?))
        });
        // Not among shapes: its picture.
        let Some((at, index)) = last else {
            stills.push((location, Some(StillReason::Fallback)));
            continue;
        };
        // One the deck does not play is in its static state, and so is what
        // its states restyle.
        let stands =
            follows.contains(&location) && !played.is_some_and(|p| p.plays.contains(&location));
        // Its states follow no clock, or go round and round.
        let Some(schedule) = folio_core::runtime::schedule(db, build, site) else {
            let step = steps.get(at).map(|shown| *shown.end()).filter(|_| !stands);
            let plays = step.and_then(|step| {
                let on = (&mut *fitted, range.clone(), at, index);
                by_clicks(db, build, site, step, on, cx)
            });
            let why = plays.is_none().then_some(StillReason::Fallback);
            stills.push((location, why));
            continue;
        };
        let begin = begin(
            site,
            &fitted[at],
            index,
            steps.get(at),
            (animations, cx.provenance),
        );
        // What it restyles is on the slide of its group's that changes with
        // it, which has to be the one it plays on.
        let restyles = cx.restyled.iter().any(|(play, _)| *play == location);
        let apart = restyles
            && range.clone().any(|n| {
                let slide = fitted.get(n).filter(|_| n != at);
                slide.is_some_and(|s| s.timelines.iter().any(|t| t.begin == WAITING))
            });
        let layers = match &begin {
            Ok(_) if stands || apart => Err(StillReason::Fallback),
            Ok((_, step)) => {
                let from = (&schedule, *step);
                layers(db, build, site, from, &fitted[at], index, cx)
            }
            Err(reason) => Err(*reason),
        };
        match (begin, layers) {
            (Ok((click, _)), Ok(Layers { layers, held })) => {
                let slide = &mut fitted[at];
                let plays = !layers.is_empty();
                if plays {
                    play(slide, index, click, layers);
                }
                if restyles {
                    with_restyled(slide, click, plays);
                }
                stills.push((location, held.then_some(StillReason::Figures)));
            }
            (_, Err(reason)) | (Err(reason), _) => {
                stills.push((location, Some(reason)));
            }
        }
    }
    // One that starts otherwise, or shows nothing of its clock.
    let plays = |at: &Location| {
        stills
            .iter()
            .any(|(of, why)| of == at && matches!(why, None | Some(StillReason::Figures)))
    };
    if let Some(played) = build.played(db) {
        unplayed.extend(played.plays.iter().filter(|at| !plays(at)).copied());
    }
    stills
}

/// Plays a dynamic element that clicks change, whose group is the shape at `index` of
/// the slide `at`, by clicks on it; `None`, and nothing changed, where it
/// cannot. `range` are the slides of its slide's steps.
fn by_clicks(
    db: &dyn Db,
    build: Build<'_>,
    site: &Site,
    step: u32,
    (fitted, range, at, index): (&mut [DeckSlide], Range<usize>, usize, usize),
    cx: &Cx<'_>,
) -> Option<()> {
    let location = site.element.location;
    let views = folio_core::runtime::clicks(db, build, site)?;
    let restyles = cx.restyled.iter().any(|(play, _)| *play == location);
    // Clicks on a slide that shows it before would be lost, and what its
    // states restyle changes on the last slide of its steps.
    let before = |n: usize| index_of(&fitted[n], location, cx.provenance).is_some();
    if range.clone().any(|n| n != at && before(n)) || restyles && at + 1 != range.end {
        return None;
    }
    // And so would they on the slides of a flipbook's frames, which come
    // before the slide it ends on.
    if cx.split.contains(&at) || plays_on(&fitted[at], Target::Shape(index)) {
        return None;
    }
    let first = views.first()?.clone();
    // A click in the place of a millisecond.
    let moments = (0u32..)
        .zip(views)
        .map(|(click, view)| (Duration::from_millis(click.into()), view, None))
        .collect();
    let schedule = Schedule::new(moments, first);
    let made = layers(db, build, site, (&schedule, step), &fitted[at], index, cx).ok()?;
    let own = |i: &Interactive| i.trigger == Target::Shape(index);
    // A click with nothing to play would be taken for the next that has.
    let waiting = fitted[at].interactive.iter().find(|i| own(i));
    let mut changes: BTreeSet<u32> = (1u32..)
        .zip(waiting.into_iter().flat_map(|i| &i.clicks))
        .filter(|(_, effects)| !effects.is_empty())
        .map(|(click, _)| click)
        .collect();
    changes.extend(
        made.layers
            .iter()
            .flat_map(|l| &l.effects)
            .map(|(at, _)| at),
    );
    if changes.is_empty() || !changes.iter().zip(1u32..).all(|(at, n)| *at == n) {
        return None;
    }
    let slide = &mut fitted[at];
    let count = made.layers.len().max(1);
    let effects = match made.layers.is_empty() {
        true => Vec::new(),
        false => put(slide, index, made.layers),
    };
    // Unseen, over all it shows at any click.
    let trigger = trigger(slide.shapes.get(index..index + count)?, cx, location)?;
    let over = slide.shapes.len();
    slide.shapes.push(trigger);
    let waiting = slide.interactive.iter().position(own);
    let place = waiting.unwrap_or(slide.interactive.len());
    if waiting.is_none() {
        slide.interactive.push(waiting_clicks(over, Vec::new()));
    }
    let sequence = &mut slide.interactive[place];
    sequence.trigger = Target::Shape(over);
    for timed in effects {
        at_click(&mut sequence.clicks, timed.at).push(Animated {
            target: timed.target,
            paragraph: None,
            effect: timed.effect,
        });
    }
    Some(())
}

/// Whether anything on a slide plays on a target.
fn plays_on(slide: &DeckSlide, target: Target) -> bool {
    let clicks = slide.animation.clicks.iter().flatten();
    let clicked = slide
        .interactive
        .iter()
        .flat_map(|i| i.clicks.iter().flatten());
    clicks.chain(clicked).any(|a| a.target == target)
        || slide.motions.iter().any(|m| m.target == target)
        || slide.flipbooks.iter().any(|f| f.frames.contains(&target))
        || slide
            .timelines
            .iter()
            .flat_map(|t| &t.effects)
            .any(|t| t.target == target)
}

/// A rectangle over `shapes` that shows nothing and takes the clicks on
/// them: PowerPoint takes none for a shape without a fill, so it has one
/// that is transparent.
fn trigger(shapes: &[Shape], cx: &Cx<'_>, location: Location) -> Option<Shape> {
    let dynamic = cx.dynamics.get(&location)?;
    let frames = || shapes.iter().map(super::native::frame_of);
    let (x, y) = (frames().map(|f| f.x).min()?, frames().map(|f| f.y).min()?);
    let width = frames().map(|f| f.x + f.width).max()? - x;
    let height = frames().map(|f| f.y + f.height).max()? - y;
    Some(Shape::Lone {
        frame: Frame {
            x,
            y,
            width,
            height,
        },
        shape: Box::new(shapes::Shape {
            name: format!("{} trigger", dynamic.name),
            geometry: Geometry::Preset {
                kind: Outline::Rect,
                at: (x, y),
                width,
                height,
            },
            fill: Some(Rgba {
                alpha: 0,
                ..Rgba::opaque(Rgb(255, 255, 255))
            }),
            line: None,
            text: None,
            provenance: dynamic.id,
        }),
    })
}

/// Where a dynamic element's group stands among a slide's shapes.
pub(super) fn index_of(
    slide: &DeckSlide,
    location: Location,
    log: &[(Span, Location)],
) -> Option<usize> {
    slide.shapes.iter().position(|shape| match shape {
        Shape::Drawing { drawing, .. } => log
            .get(drawing.provenance.0 as usize)
            .is_some_and(|(_, at)| *at == location),
        _ => false,
    })
}

/// The click a dynamic element starts on (0 with the slide) and the step of its slide
/// it starts at; a click past the slide's last is one to add.
fn begin(
    site: &Site,
    slide: &DeckSlide,
    index: usize,
    shown: Option<&RangeInclusive<u32>>,
    (animations, log): (&[Animation], &[(Span, Location)]),
) -> Result<(u32, u32), StillReason> {
    let shown = shown.ok_or(StillReason::Fallback)?;
    let clicks = u32::try_from(slide.animation.clicks.len()).unwrap_or(u32::MAX);
    // One without a start condition runs from the first step of its slide.
    let start = match &site.start {
        None => Some(1),
        Some(StartSite::Step(step)) => Some(*step),
        Some(_) => None,
    };
    let click = match (start, &site.start) {
        (Some(step), _) => {
            // Started on a slide before, whose clicks end it.
            let Some(click) = step.checked_sub(*shown.start()) else {
                return Err(StillReason::Clicks);
            };
            // No earlier than it comes into view.
            click.max(super::flipbook::entering(slide, Target::Shape(index)))
        }
        (_, Some(StartSite::Click)) if slide.timelines.iter().all(|t| t.begin == WAITING) => {
            clicks + 1
        }
        (_, Some(StartSite::Click)) => return Err(StillReason::Clicks),
        _ => return Err(StillReason::Start),
    };
    // On a step its slide does not have.
    if start.is_some_and(|step| step > *shown.end()) {
        return Err(StillReason::Start);
    }
    if click < clicks {
        return Err(StillReason::Clicks);
    }
    // Emphasised by a step as a whole, which its parts are not: each would
    // grow about its own middle.
    let emphasised =
        |a: &Animated| a.target == Target::Shape(index) && a.effect.class == Class::Emphasis;
    if slide.animation.clicks.iter().flatten().any(emphasised) {
        return Err(StillReason::FinalState);
    }
    if !super::motion::visible(slide, Target::Shape(index), click) {
        return Err(StillReason::Fallback);
    }
    // The click added to start it ends what the last one started.
    if click > clicks && runs(slide, clicks, *shown.start(), animations, log) {
        return Err(StillReason::Clicks);
    }
    Ok((click, *shown.end()))
}

/// Whether a continuous animation starts on a slide's last click, `clicks`,
/// or after it: a motion path, or one that will be a flipbook
/// ([`super::flipbook`]). `first` is the first step the slide shows.
fn runs(
    slide: &DeckSlide,
    clicks: u32,
    first: u32,
    animations: &[Animation],
    log: &[(Span, Location)],
) -> bool {
    let moves = slide.motions.iter().any(|m| {
        let Begin::Click(click) = m.begin;
        click >= clicks
    });
    let on_slide = |of: &Location| {
        slide.shapes.iter().any(|shape| {
            let id = match shape {
                Shape::Picture { picture, .. } => picture.provenance,
                Shape::Drawing { drawing, .. } => drawing.provenance,
                _ => return false,
            };
            log.get(id.0 as usize).is_some_and(|(_, at)| at == of)
        })
    };
    moves
        || animations.iter().any(|a| {
            matches!(a.start, folio_core::motion::Start::Step(step)
                if !a.translates && step.checked_sub(first).is_some_and(|n| n >= clicks))
                && a.drawings.iter().any(on_slide)
        })
}

/// A layer of a dynamic element that plays: its shape on the slide, and its effects
/// with their times.
struct Layer {
    shape: Shape,
    effects: Vec<(u32, Effect)>,
}

/// A dynamic element's layers, back to front, and whether something that follows its
/// clock stays as it starts until the end.
struct Layers {
    layers: Vec<Layer>,
    held: bool,
}

/// The effect of a part at a moment.
fn at_once(class: Class) -> Effect {
    Effect {
        class,
        preset: Preset::Appear,
        duration: 1,
    }
}

pub(super) fn millis(at: Duration) -> u32 {
    u32::try_from(at.as_millis())
        .unwrap_or(u32::MAX)
        .min(86_400_000)
}

/// A part of a dynamic element on the slide, with what plays on it.
struct Playing {
    part: Part,
    effects: Vec<(u32, Effect)>,
    /// Whether it is in view after the last effect so far.
    shown: bool,
}

/// The layers of a dynamic element whose group is the shape at `index`.
fn layers(
    db: &dyn Db,
    build: Build<'_>,
    site: &Site,
    (schedule, step): (&Schedule, u32),
    slide: &DeckSlide,
    index: usize,
    cx: &Cx<'_>,
) -> Result<Layers, StillReason> {
    let still = StillReason::Fallback;
    let location = site.element.location;
    let dynamic = cx.dynamics.get(&location).ok_or(still)?;
    let (_, _, fragment) = cx.boxes.get(&location).ok_or(still)?;
    let Shape::Drawing { frame, drawing } = &slide.shapes[index] else {
        return Err(still);
    };
    // One that a step changes is not the build's own, whose states follow.
    let start = dynamic.parts(fragment, cx.drawn, None);
    let items = start.iter().flat_map(|p| p.items.clone()).collect();
    let (corner, plain) = dynamic.grouped(fragment, items).trimmed().ok_or(still)?;
    if unnamed(&plain) != unnamed(drawing) {
        return Err(StillReason::FinalState);
    }
    let of = |view| folio_core::runtime::scene(db, build, step, fragment, site, view);
    let half = of(&schedule.half).ok_or(still)?;
    let scenes: Vec<(u32, Scene)> = schedule
        .moments
        .iter()
        .map(|(at, view, _)| Some((millis(*at), of(view)?)))
        .collect::<Option<_>>()
        .ok_or(still)?;
    let end = scenes.last().map_or(0, |(at, _)| *at).max(1);
    let halfway = dynamic.parts(fragment, cx.drawn, Some(&half));
    let ring = ring(&start, cx.drawn, (&half, &halfway));
    // What follows its clock: what the time alone changes in a state.
    let mut follows: HashSet<Key> = HashSet::new();
    for ((_, scene), (.., later)) in scenes.iter().zip(&schedule.moments) {
        let Some(later) = later else {
            continue;
        };
        let later = dynamic.parts(fragment, cx.drawn, Some(&of(later).ok_or(still)?));
        for part in dynamic.parts(fragment, cx.drawn, Some(scene)) {
            if later
                .iter()
                .any(|l| l.key == part.key && geometry(l) != geometry(&part))
            {
                follows.insert(part.key);
            }
        }
    }
    // It stays as it starts until the end, but for the ring.
    let held = start
        .iter()
        .any(|part| follows.contains(&part.key) && ring.as_ref().is_none_or(|r| r.key != part.key));
    let mut playing: Vec<Playing> = start
        .iter()
        .map(|part| Playing {
            part: part.clone(),
            effects: Vec::new(),
            shown: true,
        })
        .collect();
    let mut ring_color = ring
        .as_ref()
        .and_then(|r| start.iter().find(|p| p.key == r.key))
        .and_then(|p| line_color(&p.items));
    for (n, (at, scene)) in scenes.iter().enumerate() {
        let last = n + 1 == scenes.len();
        let mut parts = dynamic.parts(fragment, cx.drawn, Some(scene));
        if parts
            .iter()
            .flat_map(|p| &p.items)
            .any(|item| matches!(item, Item::Unsupported { .. }))
        {
            return Err(still);
        }
        // The arcs of the ring, whichever primitive a state draws them as,
        // are the ring's own.
        if let Some(ring) = &ring {
            let mut color = None;
            // What of it the last state draws comes in as it has emptied.
            let mut left = Vec::new();
            parts.retain(|part| {
                let own = part.key == ring.key
                    || (!start.iter().any(|p| p.key == part.key) && ring.holds(part, scene));
                if own {
                    color = line_color(&part.items);
                    if last && ring.sweep(part.index, scene).is_some_and(|s| s > 1.0) {
                        left.push(part.clone());
                    }
                }
                !own
            });
            let place = playing.iter().position(|p| p.part.key == ring.key);
            for (n, mut part) in left.into_iter().enumerate() {
                // Not the ring itself, which leaves.
                part.key = Key::Primitive(ring.of, "ring at the end".into(), n);
                playing.insert(
                    place.map_or(0, |p| p + 1 + n),
                    Playing {
                        part,
                        effects: vec![(*at, at_once(Class::Entrance))],
                        shown: false,
                    },
                );
            }
            if let Some(color) = color
                && !last
                && ring_color != Some(color)
            {
                ring_color = Some(color);
                if let Some(playing) = playing.iter_mut().find(|p| p.part.key == ring.key) {
                    playing.effects.push((
                        *at,
                        Effect {
                            class: Class::Emphasis,
                            preset: Preset::LineColor(color.rgb),
                            duration: 1,
                        },
                    ));
                }
            }
        }
        let ringed = |key: &Key| ring.as_ref().is_some_and(|r| r.key == *key);
        // What the state takes out of view.
        for playing in playing
            .iter_mut()
            .filter(|p| p.shown && !ringed(&p.part.key))
        {
            if !parts.iter().any(|part| part.key == playing.part.key) {
                playing.effects.push((*at, at_once(Class::Exit)));
                playing.shown = false;
            }
        }
        // What it shows, in its order: each part after the one below it.
        let mut below = None;
        for part in parts {
            let now = playing
                .iter()
                .position(|p| p.shown && p.part.key == part.key);
            if let Some(now) = now {
                let same = alike(&playing[now].part, &part);
                // What the time moves or writes waits for the end, from how
                // the clock's first state has it.
                let waits = follows.contains(&part.key) && !last && *at > 0;
                if same || waits {
                    below = Some(now);
                    continue;
                }
                playing[now].effects.push((*at, at_once(Class::Exit)));
                playing[now].shown = false;
                below = Some(now);
            }
            let place = below.map_or(0, |b| b + 1);
            // One it showed before, unchanged, comes back.
            let again = playing
                .iter()
                .position(|p| !p.shown && p.part.key == part.key && alike(&p.part, &part));
            let place = match again {
                Some(again) => again,
                None => {
                    playing.insert(
                        place,
                        Playing {
                            part,
                            effects: Vec::new(),
                            shown: false,
                        },
                    );
                    place
                }
            };
            playing[place].effects.push((*at, at_once(Class::Entrance)));
            playing[place].shown = true;
            below = Some(place);
        }
    }
    if let Some(ring) = &ring
        && let Some(playing) = playing.iter_mut().find(|p| p.part.key == ring.key)
    {
        let empties = Effect {
            class: Class::Exit,
            preset: Preset::Wheel,
            duration: end,
        };
        playing.effects.insert(0, (0, empties));
    }
    // On the slide: the group's box is of what it draws, from `corner`.
    let place = Place {
        frame: *frame,
        corner,
        scale: (
            frame.width as f64 / plain.width.max(1) as f64,
            frame.height as f64 / plain.height.max(1) as f64,
        ),
    };
    let mut out: Vec<Layer> = Vec::new();
    let mut group: Vec<Item> = Vec::new();
    let mut rest = playing.into_iter().peekable();
    while let Some(Playing { part, effects, .. }) = rest.next() {
        if let Some(ring) = &ring
            && part.key == ring.key
        {
            if let Some(shape) = ring.shape(&part, &place) {
                out.push(Layer { shape, effects });
            }
            continue;
        }
        group.extend(part.items);
        // The parts above it that play alike are one group with it.
        let joins = rest.peek().is_some_and(|next| {
            next.effects == effects && ring.as_ref().is_none_or(|r| r.key != next.part.key)
        });
        if !joins
            && let Some(shape) = place.group(dynamic.grouped(fragment, std::mem::take(&mut group)))
        {
            out.push(Layer { shape, effects });
        }
    }
    // Its description on the first group alone.
    let mut described = false;
    for layer in &mut out {
        if let Shape::Drawing { drawing, .. } = &mut layer.shape
            && std::mem::replace(&mut described, true)
        {
            drawing.alt = String::new();
        }
    }
    if out.iter().all(|layer| layer.effects.is_empty()) {
        // Its states may show elsewhere alone.
        if !cx.restyled.iter().any(|(play, _)| *play == location) {
            return Err(still);
        }
        out.clear();
    }
    Ok(Layers { layers: out, held })
}

/// Where a dynamic element's shapes stand on its slide.
struct Place {
    /// Its group's box.
    frame: Frame,
    /// Where that box stands in the element's own, in EMU.
    corner: shapes::Pt,
    /// The slide's EMU per EMU of the element's box.
    scale: (f64, f64),
}

impl Place {
    /// A point of the element's box on the slide.
    fn point(&self, (x, y): shapes::Pt) -> shapes::Pt {
        (
            self.frame.x + scaled(x - self.corner.0, self.scale.0),
            self.frame.y + scaled(y - self.corner.1, self.scale.1),
        )
    }

    /// A group in the box of what it draws.
    fn group(&self, drawing: Drawing) -> Option<Shape> {
        let (corner, drawing) = drawing.trimmed()?;
        let (x, y) = self.point(corner);
        Some(Shape::Drawing {
            frame: Frame {
                x,
                y,
                width: scaled(drawing.width, self.scale.0).max(1),
                height: scaled(drawing.height, self.scale.1).max(1),
            },
            drawing: Box::new(drawing),
        })
    }
}

fn scaled(value: i64, by: f64) -> i64 {
    (value as f64 * by).round() as i64
}

/// A drawing without what names its sources and shapes, to compare.
fn unnamed(drawing: &Drawing) -> Drawing {
    let mut out = drawing.clone();
    out.provenances_mut(&mut |id| *id = ProvenanceId(0));
    out
}

/// Whether two parts look the same: the primitives a drawing draws for two
/// states are of two instances.
fn alike(a: &Part, b: &Part) -> bool {
    let bare = |part: &Part| {
        let mut drawing = Drawing {
            width: 0,
            height: 0,
            name: String::new(),
            alt: String::new(),
            items: part.items.clone(),
            provenance: ProvenanceId(0),
        };
        drawing.provenances_mut(&mut |id| *id = ProvenanceId(0));
        drawing.items
    };
    bare(a) == bare(b)
}

/// The colour of the line of a part's first shape.
fn line_color(items: &[Item]) -> Option<Rgba> {
    items.iter().find_map(|item| match item {
        Item::Shape(shape) => shape.line.as_ref().map(|l| l.color),
        _ => None,
    })
}

/// A part without its paint: what it draws where, and its text.
fn geometry(part: &Part) -> Vec<Item> {
    fn bare(item: &mut Item) {
        let label = |label: &mut shapes::Label| {
            for piece in &mut label.pieces {
                let (shapes::Piece::Run { look, .. } | shapes::Piece::Math { look, .. }) = piece;
                look.color = Rgb(0, 0, 0);
            }
        };
        match item {
            Item::Shape(shape) => {
                shape.fill = None;
                shape.line = None;
                // A box filled and stroked, or not, is the same box.
                if let Geometry::Custom(paths) = &mut shape.geometry {
                    for path in paths {
                        (path.filled, path.stroked) = (true, true);
                    }
                }
                if let Some(text) = &mut shape.text {
                    label(text);
                }
            }
            Item::Label(text) => label(text),
            Item::Group(group) => group.items.iter_mut().for_each(bare),
            Item::Unsupported { .. } => {}
        }
    }
    let mut items = part.items.clone();
    items.iter_mut().for_each(bare);
    items
}

/// A ring that empties: a primitive of a drawing, and its circle.
struct Ring {
    key: Key,
    of: Location,
    /// From the origin of the drawing as laid out, in points.
    centre: (f64, f64),
    radius: f64,
}

/// The first primitive that is a line all the way round a circle as the
/// element starts and an arc of that circle half way, or that another
/// primitive, an arc of it, has taken the place of by then, as where the
/// warning has begun.
fn ring(start: &[Part], drawn: &Drawn, (half, halfway): (&Scene, &[Part])) -> Option<Ring> {
    start.iter().find_map(|part| {
        let Key::Primitive(of, ..) = part.key else {
            return None;
        };
        // A line alone, as one shape.
        let [Item::Shape(shape)] = part.items.as_slice() else {
            return None;
        };
        if shape.fill.is_some() || shape.line.is_none() || shape.text.is_some() {
            return None;
        }
        let (centre, radius) = circle(drawn.get(&of)?, part.index)?;
        let ring = Ring {
            key: part.key.clone(),
            of,
            centre,
            radius,
        };
        let own = halfway.iter().find(|h| h.key == part.key);
        let empties = |part: &Part| {
            matches!(part.key, Key::Primitive(at, ..) if at == of)
                && ring.sweep(part.index, half).is_some_and(|s| s < 350.0)
                && ring.ends_at_top(part.index, half)
        };
        let found = match own {
            Some(own) => empties(own),
            None => halfway
                .iter()
                .any(|h| !start.iter().any(|p| p.key == h.key) && empties(h)),
        };
        found.then_some(ring)
    })
}

/// The points of an open line, in points from its drawing's origin.
fn points(drawing: &ResolvedDrawing, index: usize, shift: Point) -> Option<Vec<(f64, f64)>> {
    let item = drawing.items.get(index)?;
    let ResolvedKind::Path { points, .. } = &item.kind else {
        return None;
    };
    let place = |p: &Point| ((p.x + shift.x).to_pt(), (p.y + shift.y).to_pt());
    (!item.hidden).then(|| points.iter().map(place).collect())
}

/// The circle that a line goes all the way round, if it does.
fn circle(drawing: &ResolvedDrawing, index: usize) -> Option<((f64, f64), f64)> {
    let points = points(drawing, index, Point::zero())?;
    if points.len() < 8 {
        return None;
    }
    let bounds = |of: fn(&(f64, f64)) -> f64| {
        points
            .iter()
            .map(of)
            .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)))
    };
    let ((x0, x1), (y0, y1)) = (bounds(|p| p.0), bounds(|p| p.1));
    let radius = (x1 - x0 + y1 - y0) / 4.0;
    let centre = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let on = |p: &(f64, f64)| (distance(*p, centre) - radius).abs() <= radius * 0.02;
    let closes = distance(*points.first()?, *points.last()?) <= radius * 0.02;
    // From the top, where PowerPoint's wheel starts.
    let top = distance(*points.first()?, (centre.0, centre.1 - radius)) <= radius * 0.02;
    (radius > 0.0 && closes && top && points.iter().all(on)).then_some((centre, radius))
}

fn distance(a: (f64, f64), b: (f64, f64)) -> f64 {
    libm::hypot(a.0 - b.0, a.1 - b.1)
}

impl Ring {
    /// How far round it a line of its drawing in a scene goes, in degrees;
    /// `None` for one that is not an arc of it.
    fn sweep(&self, index: usize, scene: &Scene) -> Option<f64> {
        let of = scene.drawings.get(&self.of)?;
        let points = points(&of.drawing, index, of.shift)?;
        let on =
            |p: &(f64, f64)| (distance(*p, self.centre) - self.radius).abs() <= self.radius * 0.02;
        if points.len() < 2 || !points.iter().all(on) {
            return None;
        }
        // The chords between its points, as angles.
        let sweep = points
            .windows(2)
            .map(|p| {
                let half = (distance(p[0], p[1]) / (2.0 * self.radius)).min(1.0);
                2.0 * libm::asin(half).to_degrees()
            })
            .sum();
        Some(sweep)
    }

    /// Whether an arc of it is what PowerPoint's wheel, which takes a ring
    /// away clockwise from the top, leaves of it: from where it has got to,
    /// on clockwise to the top.
    fn ends_at_top(&self, index: usize, scene: &Scene) -> bool {
        let Some(sweep) = self.sweep(index, scene) else {
            return false;
        };
        let Some(of) = scene.drawings.get(&self.of) else {
            return false;
        };
        let top = (self.centre.0, self.centre.1 - self.radius);
        points(&of.drawing, index, of.shift).is_some_and(|points| {
            points.iter().all(|p| {
                let (x, y) = (p.0 - self.centre.0, p.1 - self.centre.1);
                let turned = libm::atan2(x, -y).to_degrees().rem_euclid(360.0);
                distance(*p, top) <= self.radius * 0.02 || turned >= 360.0 - sweep - 3.0
            })
        })
    }

    /// Whether a part of a scene is an arc of it.
    fn holds(&self, part: &Part, scene: &Scene) -> bool {
        matches!(part.key, Key::Primitive(of, ..)
            if of == self.of && self.sweep(part.index, scene).is_some())
    }

    /// Its line all the way round as a circle on its own, whose line
    /// PowerPoint colours.
    fn shape(&self, part: &Part, place: &Place) -> Option<Shape> {
        let [Item::Shape(shape)] = part.items.as_slice() else {
            return None;
        };
        let (at, width, height) = bounds(&shape.geometry)?;
        let (x, y) = place.point(at);
        let (width, height) = (
            scaled(width, place.scale.0).max(1),
            scaled(height, place.scale.1).max(1),
        );
        let mut shape = shape.clone();
        shape.geometry = Geometry::Preset {
            kind: Outline::Ellipse,
            at: (x, y),
            width,
            height,
        };
        if let Some(line) = &mut shape.line {
            line.width = scaled(line.width, (place.scale.0 + place.scale.1) / 2.0);
        }
        Some(Shape::Lone {
            frame: Frame {
                x,
                y,
                width,
                height,
            },
            shape: Box::new(shape),
        })
    }
}

/// The box of the ends of a custom outline's segments, which a circle's
/// quarters reach.
fn bounds(geometry: &Geometry) -> Option<(shapes::Pt, i64, i64)> {
    let Geometry::Custom(paths) = geometry else {
        return None;
    };
    let mut reach: Option<(i64, i64, i64, i64)> = None;
    for segment in paths.iter().flat_map(|p| &p.segments) {
        let (shapes::Segment::Move((x, y))
        | shapes::Segment::Line((x, y))
        | shapes::Segment::Cubic(_, _, (x, y))) = *segment
        else {
            continue;
        };
        let (x0, y0, x1, y1) = reach.unwrap_or((x, y, x, y));
        reach = Some((x0.min(x), y0.min(y), x1.max(x), y1.max(y)));
    }
    reach.map(|(x0, y0, x1, y1)| ((x0, y0), x1 - x0, y1 - y0))
}

/// Plays what waits on a slide for an element that starts on click `click`:
/// on its own timeline, the last, where it `plays` there itself.
fn with_restyled(slide: &mut DeckSlide, click: u32, plays: bool) {
    let Some(at) = slide.timelines.iter().position(|t| t.begin == WAITING) else {
        return;
    };
    let mut waiting = slide.timelines.remove(at);
    match slide.timelines.last_mut().filter(|_| plays) {
        Some(own) => {
            own.effects.append(&mut waiting.effects);
            own.effects.sort_by_key(|t| t.at);
        }
        None => {
            while slide.animation.clicks.len() < click as usize {
                slide.animation.clicks.push(Vec::new());
            }
            waiting.begin = Begin::Click(click);
            slide.timelines.push(waiting);
        }
    }
}

/// Puts a dynamic element's layers in place of its group at `index`, each coming into
/// view and leaving it as the group did, and plays their effects from click
/// `click` on.
fn play(slide: &mut DeckSlide, index: usize, click: u32, layers: Vec<Layer>) {
    while slide.animation.clicks.len() < click as usize {
        slide.animation.clicks.push(Vec::new());
    }
    let effects = put(slide, index, layers);
    slide.timelines.push(Timeline {
        begin: Begin::Click(click),
        effects,
    });
}

/// Puts a dynamic element's layers in place of its group at `index`. Their effects.
fn put(slide: &mut DeckSlide, index: usize, layers: Vec<Layer>) -> Vec<Timed> {
    let more = layers.len() - 1;
    slide.shapes.remove(index);
    // The shapes after it move up.
    super::motion::shift(slide, index + 1, more);
    let mut timed: Vec<Timed> = Vec::new();
    let mut late = HashSet::new();
    for (n, layer) in layers.into_iter().enumerate() {
        let at = index + n;
        slide.shapes.insert(at, layer.shape);
        if matches!(layer.effects.first(), Some((_, e)) if e.class == Class::Entrance) {
            late.insert(at);
        }
        timed.extend(layer.effects.into_iter().map(|(time, effect)| Timed {
            at: time,
            paragraph: None,
            target: Target::Shape(at),
            effect,
        }));
    }
    // One a later effect brings into view is out of view until then: it
    // takes none of the group's.
    for effects in &mut slide.animation.clicks {
        let own: Vec<Animated> = effects
            .extract_if(.., |a| a.target == Target::Shape(index))
            .collect();
        for at in (index..=index + more).filter(|at| !late.contains(at)) {
            effects.extend(own.iter().map(|a| {
                let mut a = a.clone();
                a.target = Target::Shape(at);
                // These move each part from or to a place of its own.
                if matches!(a.effect.preset, Preset::Zoom | Preset::FlyIn(_)) {
                    a.effect.preset = Preset::Fade;
                }
                a
            }));
        }
    }
    timed.sort_by_key(|t| t.at);
    timed
}
