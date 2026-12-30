//! Flipbooks of sampled frames in PowerPoint (SPEC §10.3, #1324).
//!
//! An `#animate` with `animation-frames` whose drawing is not a pure
//! translation, which motion paths would show (`super::motion`), plays its
//! states one after another in one place. Layout resolves each state in
//! the box the states share ([`folio_core::layout::Maths::drawing_states`]).
//! On a slide before the animation's start step its drawing shows the
//! state at `from`, as PDF's step pages do. On the slide its start reaches,
//! a picture shows each state, the state at `from` in the drawing's place
//! and the frames after it at the same frame, the last the final state;
//! the deck's flipbook ([`folio_ooxml::deck::flipbook`]) brings them in one
//! after another when the animation starts, as its motion paths would
//! start, `duration` ÷ *n* apart. The effects on the drawing after that
//! click are the final frame's, which stays in view.
//!
//! A drawing written as shapes (`export-as: native`) is a group, whose
//! flipbook is not yet written on one slide, though PowerPoint plays one
//! of groups there (#1402): its state at `from` is set on the steps before
//! its start before the steps are planned, the planner splits the slide
//! where it starts (`super::native`), and from there each frame is a slide
//! of its own that PowerPoint moves on from by itself after `duration` ÷
//! *n* (`advTm`), the state at `from` first, as on one slide, and the last,
//! the final state, keeping the slide's clicks. PowerPoint takes a little
//! longer than `advTm` over each slide change (SPEC §16.2, #1325). A state
//! that shapes cannot express is its picture there.
//!
//! An animation that does not start on a step keeps its final state, as
//! for motion paths, and so does a drawing that a step of its slide
//! changes. Every frame is logged with the provenance of its drawing and
//! exported as a box, so the leak check reads each.

use std::collections::{HashMap, HashSet};
use std::ops::{Range, RangeInclusive};
use std::sync::Arc;

use folio_component::Location;
use folio_core::db::{Build, Db};
use folio_core::layout::drawing_items;
use folio_core::layout::resolved::ResolvedDrawing;
use folio_core::motion::{Animation, Start};
use folio_ooxml::deck::effects::{Class, Target};
use folio_ooxml::deck::flipbook::Flipbook;
use folio_ooxml::deck::motion::Begin;
use folio_ooxml::deck::{DeckPicture, DeckSlide, Shape};
use folio_ooxml::provenance::ProvenanceId;

use super::extents::Boxes;
use super::matched::Draft;
use super::motion::{Cx, insert, replace, visible};
use super::place::{Drawings, FreeKind};

/// The animations of a build that play a flipbook, by the `draw` instance
/// of their final state: those that start on a step, are not a pure
/// translation, and whose drawing layout gave sampled states in one box,
/// with those states.
struct Framed<'a> {
    by_drawing: HashMap<Location, (&'a Animation, &'a [Arc<ResolvedDrawing>])>,
}

impl<'a> Framed<'a> {
    fn of(db: &'a dyn Db, pass: Build<'a>, animations: &'a [Animation]) -> Self {
        let mut by_drawing = HashMap::new();
        for animation in animations {
            if animation.translates || !matches!(animation.start, Start::Step(_)) {
                continue;
            }
            for &drawing in &animation.drawings {
                let states = folio_core::layout::placed_states(db, pass, drawing);
                if !states.is_empty() {
                    by_drawing.insert(drawing, (animation, states));
                }
            }
        }
        Self { by_drawing }
    }

    fn get(&self, location: Location) -> Option<(&'a Animation, &'a [Arc<ResolvedDrawing>], u32)> {
        let &(animation, states) = self.by_drawing.get(&location)?;
        let Start::Step(start) = animation.start else {
            return None;
        };
        Some((animation, states, start))
    }
}

/// The milliseconds between two frames of an animation of `frames` frames:
/// its `duration` over them, at least 1.
fn interval(animation: &Animation, frames: usize) -> u32 {
    let ms = animation.duration.get() * 1000.0 / frames.max(1) as f64;
    ms.round().clamp(1.0, 86_400_000.0) as u32
}

/// The layout pass the deck's drawings are resolved in.
pub(super) fn laid_pass<'db>(db: &'db dyn Db, build: Build<'db>) -> Build<'db> {
    let settled = folio_core::pipeline::settle(db, build).clone();
    build.pass_of(db, settled)
}

/// Before the steps are planned: each drawing written as shapes whose
/// animation plays a flipbook takes its state at `from` on the steps of its
/// slide before its start (see the module docs). Returns those drawings:
/// the planner splits their slide where they change (`super::native`),
/// so that the split slides start where the animation does.
pub(super) fn before_planning(
    db: &dyn Db,
    build: Build<'_>,
    drafts: &[Draft],
    drawings: &mut Drawings,
) -> HashSet<Location> {
    let mut flipping = HashSet::new();
    if build.sample(db).is_some() || drawings.is_empty() {
        return flipping;
    }
    let animations = folio_core::motion::animations(db, build);
    if animations.is_empty() {
        return flipping;
    }
    let framed = Framed::of(db, laid_pass(db, build), animations);
    if framed.by_drawing.is_empty() {
        return flipping;
    }
    // The steps of each source slide.
    let mut counts: HashMap<usize, u32> = HashMap::new();
    for draft in drafts {
        let count = counts.entry(draft.group).or_default();
        *count = (*count).max(draft.step);
    }
    // The drawings a step changes, which keep their final state.
    let stepped: HashSet<Location> = drawings
        .keys()
        .filter(|(_, step)| *step != 0)
        .map(|(location, _)| *location)
        .collect();
    for draft in drafts.iter().filter(|d| d.step != 0) {
        for free in &draft.free {
            if !matches!(free.kind, FreeKind::Native(_)) || stepped.contains(&free.location) {
                continue;
            }
            let Some((_, states, start)) = framed.get(free.location) else {
                continue;
            };
            // A start on a step its slide does not have never comes; and
            // a state with labels, whose text the shapes have only for the
            // final state, keeps it.
            let count = counts.get(&draft.group).copied().unwrap_or(0);
            if start <= count {
                flipping.insert(free.location);
            }
            if draft.step < start
                && start <= count
                && let Some(first) = states.first()
                && first.labels.is_empty()
            {
                drawings.insert((free.location, draft.step), first.clone());
            }
        }
    }
    flipping
}

/// Writes the flipbooks of the build's animations on its slides (see the
/// module docs), as [`super::motion::apply`] writes motion paths: `groups`
/// are each source slide's slides with its step count, which this keeps
/// up to date as split slides are added, and `steps` the steps of its
/// source slide each slide shows. The slides, with the split slides.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply(
    db: &dyn Db,
    build: Build<'_>,
    fitted: Vec<DeckSlide>,
    groups: &mut [(usize, Range<usize>, usize)],
    steps: &[RangeInclusive<u32>],
    boxes: &Boxes,
    cx: &mut Cx<'_, '_>,
) -> Vec<DeckSlide> {
    // A sample's slides show the final state, as sample pages do.
    if build.sample(db).is_some() {
        return fitted;
    }
    let animations = folio_core::motion::animations(db, build);
    if animations.is_empty() {
        return fitted;
    }
    let framed = Framed::of(db, laid_pass(db, build), animations);
    if framed.by_drawing.is_empty() {
        return fitted;
    }
    let count_of = counts(groups, fitted.len());
    let mut out: Vec<DeckSlide> = Vec::with_capacity(fitted.len());
    // Where each slide of `fitted` starts in `out`.
    let mut starts: Vec<usize> = Vec::with_capacity(fitted.len() + 1);
    for (at, mut slide) in fitted.into_iter().enumerate() {
        starts.push(out.len());
        let (Some(shown), Some(&count)) = (steps.get(at), count_of.get(at)) else {
            out.push(slide);
            continue;
        };
        let split = flip(&mut slide, shown, count, &framed, boxes, cx);
        out.extend(split);
        out.push(slide);
    }
    starts.push(out.len());
    for (_, range, _) in groups.iter_mut() {
        let start = starts.get(range.start).copied().unwrap_or(out.len());
        let end = starts.get(range.end).copied().unwrap_or(out.len());
        *range = start..end;
    }
    out
}

/// The step count of the source slide of each of `len` slides.
fn counts(groups: &[(usize, Range<usize>, usize)], len: usize) -> Vec<u32> {
    let mut count_of = vec![1u32; len];
    for (_, range, count) in groups {
        for at in range.clone() {
            if let Some(slot) = count_of.get_mut(at) {
                *slot = u32::try_from(*count).unwrap_or(u32::MAX).max(1);
            }
        }
    }
    count_of
}

/// The slides of `fitted` that [`apply`] will put split slides before.
pub(super) fn split(
    db: &dyn Db,
    build: Build<'_>,
    fitted: &[DeckSlide],
    groups: &[(usize, Range<usize>, usize)],
    steps: &[RangeInclusive<u32>],
    log: &[(folio_syntax::Span, Location)],
) -> HashSet<usize> {
    let animations = folio_core::motion::animations(db, build);
    if build.sample(db).is_some() || animations.is_empty() {
        return HashSet::new();
    }
    let framed = Framed::of(db, laid_pass(db, build), animations);
    let slides = fitted.iter().zip(steps).zip(counts(groups, fitted.len()));
    slides
        .enumerate()
        .filter(|(_, ((slide, shown), count))| {
            let at = Steps {
                shown,
                count: *count,
            };
            (0..slide.shapes.len())
                .any(|index| starting_native(slide, index, at, &framed, log).is_some())
        })
        .map(|(at, _)| at)
        .collect()
}

/// The flipbooks of one slide, which shows the steps `shown` of its source
/// slide of `count` steps: the split slides that come before it, in order,
/// where drawings written as shapes start with it.
fn flip(
    slide: &mut DeckSlide,
    shown: &RangeInclusive<u32>,
    count: u32,
    framed: &Framed<'_>,
    boxes: &Boxes,
    cx: &mut Cx<'_, '_>,
) -> Vec<DeckSlide> {
    let at = Steps { shown, count };
    let natives: Vec<Starting<'_>> = (0..slide.shapes.len())
        .filter_map(|index| starting_native(slide, index, at, framed, cx.provenance))
        .collect();
    let split = split_slides(slide, &natives, at, framed, boxes, cx);
    // Pictures that start with the slide play on its split slides where it
    // has them; on the slide itself, they show their final state.
    let with_slide = !natives.is_empty();
    let mut index = 0;
    while index < slide.shapes.len() {
        let added = match plan(slide, index, at, framed, boxes, cx) {
            Some(plan) => pictures(slide, index, plan, with_slide, cx),
            None => 0,
        };
        index += 1 + added;
    }
    split
}

/// The steps a slide shows of its source slide, and how many it has.
#[derive(Clone, Copy)]
struct Steps<'a> {
    shown: &'a RangeInclusive<u32>,
    count: u32,
}

/// The drawing's location, where the shape is a drawing's picture or
/// shapes, by its provenance.
pub(super) fn location_of(
    shape: &Shape,
    log: &[(folio_syntax::Span, Location)],
) -> Option<Location> {
    let id = match shape {
        Shape::Picture { picture, .. } => picture.provenance,
        Shape::Drawing { drawing, .. } => drawing.provenance,
        _ => return None,
    };
    log.get(id.0 as usize).map(|&(_, location)| location)
}

/// The click a shape or a picture comes into view on, if one brings it: 0 where it is
/// in view from the slide's start.
pub(super) fn entering(slide: &DeckSlide, target: Target) -> u32 {
    slide
        .animation
        .clicks
        .iter()
        .position(|click| {
            click.iter().any(|a| {
                a.target == target && a.paragraph.is_none() && a.effect.class == Class::Entrance
            })
        })
        .map_or(0, |k| k as u32 + 1)
}

/// A state's picture in the drawing's box, `boxed`: the box with the
/// drawing's items those of the state. With its provenance logged as the
/// drawing's, `at`.
fn state_picture(
    boxed: &folio_component::Fragment,
    location: Location,
    state: &ResolvedDrawing,
    (frame, alt, at): (
        folio_ooxml::pptx::Frame,
        &str,
        (folio_syntax::Span, Location),
    ),
    cx: &mut Cx<'_, '_>,
) -> Option<Shape> {
    let mut fragment = boxed.clone();
    if !replace(&mut fragment, location, &drawing_items(state)) {
        return None;
    }
    let image = cx.render.exporter.export(&fragment, alt)?;
    let id = ProvenanceId(u32::try_from(cx.provenance.len()).ok()?);
    cx.provenance.push(at);
    Some(Shape::Picture {
        frame,
        picture: DeckPicture {
            image,
            width: frame.width,
            height: frame.height,
            alt: alt.to_owned(),
            provenance: id,
            clip: None,
            camera: false,
        },
    })
}

/// What a drawing's picture on a slide shows of its animation's frames.
struct Plan<'a> {
    location: Location,
    animation: &'a Animation,
    states: &'a [Arc<ResolvedDrawing>],
    /// Its picture's frame and description, and its provenance.
    frame: folio_ooxml::pptx::Frame,
    alt: String,
    at: (folio_syntax::Span, Location),
    /// The box its picture shows.
    boxed: &'a folio_component::Fragment,
    /// `None` where the slide comes before its start, else the click it
    /// starts on.
    begin: Option<u32>,
}

impl Plan<'_> {
    /// The picture of its state `k`, the state at `from` first, or of its
    /// final state, `k` the number of its states.
    fn picture(&self, k: usize, cx: &mut Cx<'_, '_>) -> Option<Shape> {
        let state = self.states.get(k)?;
        state_picture(
            self.boxed,
            self.location,
            state,
            (self.frame, &self.alt, self.at),
            cx,
        )
    }
}

/// What the picture at `index` on a slide shows of its drawing's frames,
/// where it is the picture of a drawing whose animation plays them, it is
/// the picture the build draws (not one a step changes), and the slide
/// shows the steps before its start or its start, while its drawing is in
/// view then.
fn plan<'a>(
    slide: &DeckSlide,
    index: usize,
    Steps { shown, count }: Steps<'_>,
    framed: &Framed<'a>,
    boxes: &'a Boxes,
    cx: &mut Cx<'_, '_>,
) -> Option<Plan<'a>> {
    let Shape::Picture { frame, picture } = &slide.shapes[index] else {
        return None;
    };
    let location = location_of(&slide.shapes[index], cx.provenance)?;
    let (animation, states, start) = framed.get(location)?;
    // Started on an earlier slide, or on a step its slide does not have,
    // which never comes: the final state, as it is.
    if start < *shown.start() || start > count {
        return None;
    }
    let (_, _, boxed) = boxes.get(&location)?;
    if cx
        .render
        .exporter
        .svg_of(boxed, Some(&picture.alt))
        .as_ref()
        != Some(&picture.image)
    {
        return None;
    }
    let at = *cx.provenance.get(picture.provenance.0 as usize)?;
    // The click it starts on: not before the drawing comes into view, and
    // where its slide hides it then, not at all, as it would play unseen.
    let begin = if start > *shown.end() {
        None
    } else {
        let begin = (start - shown.start()).max(entering(slide, Target::Shape(index)));
        if !visible(slide, Target::Shape(index), begin) {
            return None;
        }
        Some(begin)
    };
    Some(Plan {
        location,
        animation,
        states,
        frame: *frame,
        alt: picture.alt.clone(),
        at,
        boxed,
        begin,
    })
}

/// Sets the image of the picture at `index` to that of `shape`, a picture.
fn set_image(slide: &mut DeckSlide, index: usize, shape: Shape) {
    if let (Shape::Picture { picture: new, .. }, Some(Shape::Picture { picture, .. })) =
        (shape, slide.shapes.get_mut(index))
    {
        picture.image = new.image;
    }
}

/// The flipbook of the picture at `index` on a slide, as `plan` says: its
/// frames put right after it. Where `with_slide`, the slide's split slides
/// play a flipbook that starts with the slide, which then shows its final
/// state. How many shapes it added.
fn pictures(
    slide: &mut DeckSlide,
    index: usize,
    plan: Plan<'_>,
    with_slide: bool,
    cx: &mut Cx<'_, '_>,
) -> usize {
    let begin = match plan.begin {
        // A slide before the start shows the state at `from`.
        None => {
            if let Some(first) = plan.picture(0, cx) {
                set_image(slide, index, first);
            }
            return 0;
        }
        Some(0) if with_slide => return 0,
        Some(begin) => begin,
    };
    let mut made = Vec::with_capacity(plan.states.len());
    for k in 0..plan.states.len() {
        match plan.picture(k, cx) {
            Some(shape) => made.push(shape),
            None => return 0,
        }
    }
    // The drawing's own picture is the state at `from`; the final state,
    // its last frame, a copy of it.
    let mut frames = made.into_iter();
    let Some(first) = frames.next() else {
        return 0;
    };
    let last = slide.shapes[index].clone();
    set_image(slide, index, first);
    let mut added = 0;
    for shape in frames.chain(std::iter::once(last)) {
        added += 1;
        insert(slide, index + added, shape);
    }
    let last = index + added;
    // What plays on the drawing after its start plays on its final frame,
    // which stays in view.
    for click in slide.animation.clicks.iter_mut().skip(begin as usize) {
        for animated in click.iter_mut() {
            if animated.target == Target::Shape(index) {
                animated.target = Target::Shape(last);
            }
        }
    }
    slide.flipbooks.push(Flipbook {
        frames: (index..=last).map(Target::Shape).collect(),
        begin: Begin::Click(begin),
        interval: interval(plan.animation, added),
    });
    added
}

/// A drawing written as shapes whose animation starts with its slide.
struct Starting<'a> {
    index: usize,
    animation: &'a Animation,
    states: &'a [Arc<ResolvedDrawing>],
    /// Its description and provenance, and the location of its box.
    name: String,
    alt: String,
    own: ProvenanceId,
    at: (folio_syntax::Span, Location),
}

/// The shapes at `index` on a slide, where they are a drawing's whose
/// animation plays frames and starts with the slide, in view from its
/// start; a slide split where it starts has no other start.
fn starting_native<'a>(
    slide: &DeckSlide,
    index: usize,
    Steps { shown, count }: Steps<'_>,
    framed: &Framed<'a>,
    log: &[(folio_syntax::Span, Location)],
) -> Option<Starting<'a>> {
    let Shape::Drawing { drawing, .. } = &slide.shapes[index] else {
        return None;
    };
    let location = location_of(&slide.shapes[index], log)?;
    let (animation, states, start) = framed.get(location)?;
    if start != *shown.start() || start > count {
        return None;
    }
    if entering(slide, Target::Shape(index)) != 0 || !visible(slide, Target::Shape(index), 0) {
        return None;
    }
    let at = *log.get(drawing.provenance.0 as usize)?;
    Some(Starting {
        index,
        animation,
        states,
        name: drawing.name.clone(),
        alt: drawing.alt.clone(),
        own: drawing.provenance,
        at,
    })
}

/// The frame an animation of `frames` frames shows on split slide `k` of a
/// run of `run`, from 0, the state at `from`: ⌈k · frames / run⌉, as PDF's frame pages share a
/// run (SPEC §10.3).
fn frame_at(k: usize, frames: usize, run: usize) -> usize {
    (k * frames).div_ceil(run.max(1))
}

/// The split slides of a slide whose drawings written as shapes start with
/// it, `natives`: as many as the most frames among them, each showing
/// every animation that starts with it at its frame there and moving on by
/// itself, the first its state at `from`, so that each frame, as on one
/// slide, comes in an interval after the one before (#1325); the slide
/// itself shows the last frame, the final state. Pictures that start later, or after the slide, show their state
/// at `from` on them.
fn split_slides(
    slide: &DeckSlide,
    natives: &[Starting<'_>],
    at: Steps<'_>,
    framed: &Framed<'_>,
    boxes: &Boxes,
    cx: &mut Cx<'_, '_>,
) -> Vec<DeckSlide> {
    let Some(longest) = natives.iter().max_by_key(|n| n.states.len()) else {
        return Vec::new();
    };
    let run = longest.states.len();
    let interval = interval(longest.animation, run);
    let plans: Vec<(usize, Plan<'_>)> = (0..slide.shapes.len())
        .filter_map(|index| Some((index, plan(slide, index, at, framed, boxes, cx)?)))
        .collect();
    let mut out = Vec::with_capacity(run);
    for k in 0..run {
        let mut split = slide.clone();
        for native in natives {
            let frames = native.states.len();
            let frame = frame_at(k, frames, run);
            if frame >= frames {
                continue;
            }
            let state = &native.states[frame];
            let Shape::Drawing { frame: place, .. } = split.shapes[native.index] else {
                continue;
            };
            let shape = match state_shapes(
                state,
                (&native.name, &native.alt, native.own),
                native.at,
                cx,
            ) {
                Some(drawing) => Some(Shape::Drawing {
                    frame: place,
                    drawing,
                }),
                // What the shapes cannot express, a picture of the state.
                None => boxes.get(&native.at.1).and_then(|(_, _, boxed)| {
                    state_picture(
                        boxed,
                        native.at.1,
                        state,
                        (place, &native.alt, native.at),
                        cx,
                    )
                }),
            };
            if let Some(shape) = shape {
                split.shapes[native.index] = shape;
            }
        }
        for (index, plan) in &plans {
            let state = match plan.begin {
                Some(0) => frame_at(k, plan.states.len(), run),
                _ => 0,
            };
            if state < plan.states.len()
                && let Some(picture) = plan.picture(state, cx)
            {
                set_image(&mut split, *index, picture);
            }
        }
        out.push(at_start(split, interval));
    }
    out
}

/// A slide as it shows before its first click, with no clicks of its own,
/// moving on by itself after `advance` milliseconds: what a click brings
/// into view first is not there, a paragraph of it as text that shows
/// nothing, as split slides hide it (SPEC §10.4).
fn at_start(mut slide: DeckSlide, advance: u32) -> DeckSlide {
    // Each target's, and each paragraph's, first effect.
    let mut first: HashMap<(Target, Option<u32>), Class> = HashMap::new();
    for animated in slide.animation.clicks.iter().flatten() {
        first
            .entry((animated.target, animated.paragraph))
            .or_insert(animated.effect.class);
    }
    // A flipbook's frames come into view when it plays, after its state
    // at `from`.
    for flipbook in &slide.flipbooks {
        for frame in flipbook.frames.iter().skip(1) {
            first.insert((*frame, None), Class::Entrance);
        }
    }
    // And what a dynamic element's state brings in.
    for timed in slide.timelines.iter().flat_map(|t| &t.effects) {
        first
            .entry((timed.target, timed.paragraph))
            .or_insert(timed.effect.class);
    }
    for animated in slide
        .interactive
        .iter()
        .flat_map(|i| i.clicks.iter().flatten())
    {
        first
            .entry((animated.target, animated.paragraph))
            .or_insert(animated.effect.class);
    }
    let later = |target: Target, paragraph: Option<u32>| {
        first.get(&(target, paragraph)) == Some(&Class::Entrance)
    };
    let hide = |body: &mut Option<folio_ooxml::deck::TextBody>, target: Target| {
        if let Some(body) = body {
            for (n, paragraph) in body.paragraphs.iter_mut().enumerate() {
                let n = u32::try_from(n).unwrap_or(u32::MAX);
                if later(target, None) || later(target, Some(n)) {
                    paragraph.hidden = true;
                    for run in &mut paragraph.runs {
                        run.style.hidden = true;
                    }
                }
            }
        }
    };
    hide(&mut slide.title, Target::Title);
    hide(&mut slide.body, Target::Body);
    let areas = std::mem::take(&mut slide.areas);
    slide.areas = areas
        .into_iter()
        .enumerate()
        .map(|(n, mut area)| {
            let mut text = Some(area.body);
            hide(&mut text, Target::Area(n));
            area.body = text.unwrap_or_default();
            area
        })
        .collect();
    let mut n = 0;
    slide.pictures.retain(|_| {
        n += 1;
        !later(Target::Picture(n - 1), None)
    });
    let mut n = 0;
    slide.shapes.retain(|_| {
        n += 1;
        !later(Target::Shape(n - 1), None)
    });
    slide.animation = Default::default();
    slide.motions = Vec::new();
    slide.flipbooks = Vec::new();
    slide.timelines = Vec::new();
    slide.interactive = Vec::new();
    // They play on the slide that all of this ends on.
    slide.videos = Vec::new();
    slide.advance = Some(advance);
    slide
}

/// A state's shapes, as the drawing's (`name`, `alt` and provenance `own`)
/// are: each primitive logged with its own source node and the drawing's
/// instance, `at`. `None` where shapes cannot express it.
fn state_shapes(
    state: &ResolvedDrawing,
    (name, alt, own): (&str, &str, ProvenanceId),
    at: (folio_syntax::Span, Location),
    cx: &mut Cx<'_, '_>,
) -> Option<Box<folio_ooxml::shapes::Drawing>> {
    let mut ids = HashMap::new();
    let mut seen = HashSet::new();
    for item in state.items.iter() {
        let key = (item.provenance.span, item.provenance.location);
        if seen.insert(key) {
            let id = ProvenanceId(u32::try_from(cx.provenance.len()).ok()?);
            cx.provenance.push((item.provenance.span, at.1));
            ids.insert(key, id);
        }
    }
    let mut drawing = crate::office_shapes::native(state, name, own, &ids, &HashMap::new()).ok()?;
    drawing.alt = alt.to_owned();
    Some(Box::new(drawing))
}
