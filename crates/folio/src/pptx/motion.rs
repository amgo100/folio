//! Motion paths of continuous animation in PowerPoint (SPEC §10.3, #128).
//!
//! The deck's slides are made from the final state of each `#animate`, as
//! every static target shows it. Where its drawing is a picture and some of
//! its primitives only translate (`folio_core::motion`), those are taken
//! out of the drawing's picture and written as pictures of their own, one
//! per group that moves alike, which PowerPoint moves along motion paths
//! when the animation starts: on a slide before its start they stand where
//! they start, and on the slide its start reaches they move from there to
//! where the final state has them, in segments of equal time fitted to
//! PowerPoint's playback ([`folio_ooxml::deck::motion::fit`]). The rest of
//! the drawing, what does not move or changes otherwise, keeps its final
//! state, as do drawings written as shapes (`export-as: native`) and
//! animations that start other than on a step, and drawings that a step
//! of their slide changes. A moving picture comes into view and leaves it
//! with its drawing's, and starts to move no earlier than it does.

use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};

use folio_component::{Abs, Fragment, FragmentItem, Location, PathItem, Point, Size};
use folio_core::db::{Build, Db};
use folio_core::layout::drawing_items;
use folio_core::layout::resolved::ResolvedDrawing;
use folio_core::motion::{Animation, INTERVALS, Start, Track};
use folio_ooxml::deck::effects::{Animated, Class, Target};
use folio_ooxml::deck::motion::{Begin, Motion, fit, interpolate};
use folio_ooxml::deck::{DeckPicture, DeckSlide, Shape};
use folio_ooxml::pptx::Frame;
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::Span;

use super::cx::Render;
use super::extents::{Boxes, inner_box};

/// Points per EMU.
const PT_PER_EMU: f64 = 1.0 / 12_700.0;

/// What [`apply`] and [`super::flipbook::apply`] write to besides the
/// slides: the deck's provenance, by id, and what exports its pictures.
pub(super) struct Cx<'a, 'r> {
    pub provenance: &'a mut Vec<(Span, Location)>,
    pub render: &'a mut Render<'r>,
}

/// Writes the motion of the build's animations on its slides (see the
/// module docs). `fitted` are the slides of `groups`, each source slide's
/// steps a range of them with its step count, and `steps` gives the steps
/// of the source slide each shows, in order; `boxes` are the boxes of the
/// slides' layout, whose pictures their drawings' are, and `size` the
/// slides' size in EMU.
pub(super) fn apply(
    db: &dyn Db,
    build: Build<'_>,
    fitted: &mut [DeckSlide],
    groups: &[(usize, Range<usize>, usize)],
    steps: &[RangeInclusive<u32>],
    (boxes, size): (&Boxes, (i64, i64)),
    cx: &mut Cx<'_, '_>,
) {
    // A sample's slides show the final state, as sample pages do.
    if build.sample(db).is_some() {
        return;
    }
    let animations = folio_core::motion::animations(db, build);
    let moving: HashMap<Location, (&Animation, Vec<&Track>)> = {
        let mut map: HashMap<Location, (&Animation, Vec<&Track>)> = HashMap::new();
        for animation in animations.iter() {
            for track in &animation.tracks {
                map.entry(track.drawing)
                    .or_insert_with(|| (animation, Vec::new()))
                    .1
                    .push(track);
            }
        }
        map
    };
    if moving.is_empty() {
        return;
    }
    let settled = folio_core::pipeline::settle(db, build).clone();
    let pass = build.pass_of(db, settled);
    for (_, range, count) in groups {
        let count = u32::try_from(*count).unwrap_or(u32::MAX).max(1);
        for at in range.clone() {
            let (Some(slide), Some(shown)) = (fitted.get_mut(at), steps.get(at)) else {
                continue;
            };
            place(slide, shown, count, &moving, ((db, pass), boxes), size, cx);
        }
    }
}

/// The moving drawings' pictures on one slide, which shows the steps
/// `shown` of its source slide of `count` steps.
fn place(
    slide: &mut DeckSlide,
    shown: &RangeInclusive<u32>,
    count: u32,
    moving: &HashMap<Location, (&Animation, Vec<&Track>)>,
    ((db, pass), boxes): ((&dyn Db, Build<'_>), &Boxes),
    size: (i64, i64),
    cx: &mut Cx<'_, '_>,
) {
    let mut index = 0;
    while index < slide.shapes.len() {
        let added = moved(
            slide,
            index,
            shown,
            count,
            moving,
            ((db, pass), boxes),
            size,
            cx,
        );
        index += 1 + added;
    }
}

/// The moving drawing's pictures of the shape at `index` on a slide, if it
/// is the picture of a drawing that moves: put right after it, so that
/// they stand where it stands among the slide's shapes. How many.
#[allow(clippy::too_many_arguments)]
fn moved(
    slide: &mut DeckSlide,
    index: usize,
    shown: &RangeInclusive<u32>,
    count: u32,
    moving: &HashMap<Location, (&Animation, Vec<&Track>)>,
    ((db, pass), boxes): ((&dyn Db, Build<'_>), &Boxes),
    size: (i64, i64),
    cx: &mut Cx<'_, '_>,
) -> usize {
    let Shape::Picture { frame, picture } = &slide.shapes[index] else {
        return 0;
    };
    let Some(&(_, location)) = cx.provenance.get(picture.provenance.0 as usize) else {
        return 0;
    };
    let Some((animation, tracks)) = moving.get(&location) else {
        return 0;
    };
    // Only a start on a step has a place in the build sequence.
    let Start::Step(start) = animation.start else {
        return 0;
    };
    // Started on an earlier slide, or on a step its slide does not have,
    // which never comes: the final state, as it is.
    if start < *shown.start() || start > count {
        return 0;
    }
    let (Some(resolved), Some((_, _, boxed))) = (
        folio_core::layout::placed_drawing(db, pass, location),
        boxes.get(&location),
    ) else {
        return 0;
    };
    // An animation that changes otherwise, with sampled frames, plays them
    // as a flipbook instead (SPEC §10.3, `super::flipbook`).
    if !animation.translates && !folio_core::layout::placed_states(db, pass, location).is_empty() {
        return 0;
    }
    let (frame, alt, image) = (*frame, picture.alt.clone(), picture.image.clone());
    let Some(moved) = Moved::of(resolved, tracks) else {
        return 0;
    };
    // A picture a step changes, which its step's pages draw, is left as it
    // is: its parts are not the build's.
    if cx.render.exporter.svg_of(boxed, Some(&alt)).as_ref() != Some(&image) {
        return 0;
    }
    // The click that brings the drawing into view, if one does: what moves
    // waits for it.
    let enters = slide
        .animation
        .clicks
        .iter()
        .position(|click| {
            click.iter().any(|a| {
                a.target == Target::Shape(index)
                    && a.paragraph.is_none()
                    && a.effect.class == Class::Entrance
            })
        })
        .map_or(0, |k| k as u32 + 1);
    // The click the motion starts on, if this slide plays it. A drawing
    // its slide hides then keeps its final state: the motion would play
    // unseen.
    let begin = shown
        .contains(&start)
        .then(|| (start - shown.start()).max(enters));
    if let Some(begin) = begin
        && !visible(slide, Target::Shape(index), begin)
    {
        return 0;
    }
    // The picture is of the drawing's box in its line, the drawing inside
    // it at `at`; EMU per point of it.
    let at = inner_box(boxed, location, Point::zero()).map_or(Point::zero(), |(at, _)| at);
    let scale = (
        frame.width as f64 / boxed.size.width.to_pt().max(f64::MIN_POSITIVE),
        frame.height as f64 / boxed.size.height.to_pt().max(f64::MIN_POSITIVE),
    );
    let placed = Placed { frame, at, scale };
    let unit = [resolved.unit[0].get(), resolved.unit[1].get()];
    // The pictures of what moves, first: what has none stays in the
    // drawing's.
    let movers: Vec<(&Track, &Vec<usize>, Shape)> = tracks
        .iter()
        .zip(&moved.each)
        .filter_map(|(track, items)| {
            let shape = mover(resolved, track, items, &placed, unit, cx)?;
            Some((*track, items, shape))
        })
        .collect();
    if movers.is_empty() {
        return 0;
    }
    // The drawing without them.
    let gone: Vec<usize> = movers
        .iter()
        .flat_map(|(_, items, _)| items.iter().copied())
        .collect();
    let still = without(resolved, |item| gone.contains(&item));
    let mut fragment = boxed.clone();
    let replaced = replace(&mut fragment, location, &drawing_items(&still));
    let Some(image) = replaced
        .then(|| cx.render.exporter.export(&fragment, &alt))
        .flatten()
    else {
        return 0;
    };
    if let Shape::Picture { picture, .. } = &mut slide.shapes[index] {
        picture.image = image;
    }
    let added = movers.len();
    for (n, (track, _, shape)) in movers.into_iter().enumerate() {
        let at = index + 1 + n;
        insert(slide, at, shape);
        let target = Target::Shape(at);
        // It comes into view and leaves it with its drawing.
        for click in &mut slide.animation.clicks {
            let with: Vec<Animated> = click
                .iter()
                .filter(|a| a.target == Target::Shape(index) && a.paragraph.is_none())
                .map(|a| Animated {
                    target,
                    ..a.clone()
                })
                .collect();
            click.extend(with);
        }
        let Some(begin) = begin else {
            continue;
        };
        // From where it stands at the start, in points on the slide.
        let first = track.offsets.first().copied().unwrap_or_default();
        let samples: Vec<[f64; 2]> = track
            .offsets
            .iter()
            .map(|o| {
                let (dx, dy) = (o[0].get() - first[0].get(), o[1].get() - first[1].get());
                [
                    dx * unit[0] * scale.0 * PT_PER_EMU,
                    -dy * unit[1] * scale.1 * PT_PER_EMU,
                ]
            })
            .collect();
        debug_assert_eq!(samples.len(), INTERVALS + 1);
        let slide_pt = [size.0 as f64 * PT_PER_EMU, size.1 as f64 * PT_PER_EMU];
        let duration = (animation.duration.get() * 1000.0)
            .round()
            .clamp(1.0, 86_400_000.0);
        let segments = fit(&|u| interpolate(&samples, u), slide_pt, duration as u32);
        slide.motions.push(Motion {
            target,
            begin: Begin::Click(begin),
            segments,
        });
    }
    added
}

/// Whether the shape or picture `target` is in view after click `click` (0 for the
/// slide's start): its last entrance or exit up to it says, and before any,
/// it is in view unless its first such effect is an entrance.
pub(super) fn visible(slide: &DeckSlide, target: Target, click: u32) -> bool {
    let whole = |a: &&Animated| {
        a.target == target
            && a.paragraph.is_none()
            && matches!(a.effect.class, Class::Entrance | Class::Exit)
    };
    let clicks = &slide.animation.clicks;
    let mut shown = clicks
        .iter()
        .flatten()
        .find(whole)
        .is_none_or(|a| a.effect.class != Class::Entrance);
    for a in clicks.iter().take(click as usize).flatten().filter(whole) {
        shown = a.effect.class == Class::Entrance;
    }
    shown
}

/// Puts `shape` at `at` among a slide's shapes, what plays on the shapes
/// after it following them.
pub(super) fn insert(slide: &mut DeckSlide, at: usize, shape: Shape) {
    slide.shapes.insert(at, shape);
    shift(slide, at, 1);
}

/// Moves what plays on the shapes from `from` on to the shapes `by` after
/// them, as shapes put before them move them.
pub(super) fn shift(slide: &mut DeckSlide, from: usize, by: usize) {
    let shift = |target: &mut Target| {
        if let Target::Shape(i) = target
            && *i >= from
        {
            *i += by;
        }
    };
    for click in &mut slide.animation.clicks {
        for animated in click {
            shift(&mut animated.target);
        }
    }
    for motion in &mut slide.motions {
        shift(&mut motion.target);
    }
    for flipbook in &mut slide.flipbooks {
        flipbook.frames.iter_mut().for_each(shift);
    }
    for timeline in &mut slide.timelines {
        for timed in &mut timeline.effects {
            shift(&mut timed.target);
        }
    }
    for video in &mut slide.videos {
        shift(&mut video.target);
    }
    for interactive in &mut slide.interactive {
        shift(&mut interactive.trigger);
        for animated in interactive.clicks.iter_mut().flatten() {
            shift(&mut animated.target);
        }
    }
}

/// The primitives of a drawing that move, by their index in it: each
/// track's.
struct Moved {
    each: Vec<Vec<usize>>,
}

impl Moved {
    fn of(resolved: &ResolvedDrawing, tracks: &[&Track]) -> Option<Self> {
        let each: Vec<Vec<usize>> = tracks
            .iter()
            .map(|track| {
                resolved
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        !item.hidden && track.primitives.contains(&item.provenance.location)
                    })
                    .map(|(i, _)| i)
                    .collect()
            })
            .collect();
        each.iter()
            .any(|items| !items.is_empty())
            .then_some(Self { each })
    }
}

/// The drawing with the items `hide` names hidden, their labels too: they
/// keep their place in its box and draw nothing.
fn without(resolved: &ResolvedDrawing, hide: impl Fn(usize) -> bool) -> ResolvedDrawing {
    let mut out = resolved.clone();
    for (i, item) in out.items.make_mut().iter_mut().enumerate() {
        if hide(i) {
            item.hidden = true;
        }
    }
    let items = out.items.clone();
    out.labels = out
        .labels
        .iter()
        .filter(|label| items.get(label.item).is_none_or(|item| !item.hidden))
        .cloned()
        .collect();
    out
}

/// Puts `items` in place of what the drawing's own box in `fragment`, of
/// the instance `location`, holds: the innermost such box, or `fragment`
/// itself where it holds none. Whether it found one.
pub(super) fn replace(
    fragment: &mut Fragment,
    location: Location,
    items: &[(Point, FragmentItem)],
) -> bool {
    fn inner(fragment: &mut Fragment, location: Location, items: &[(Point, FragmentItem)]) -> bool {
        for (_, item) in fragment.items.make_mut() {
            if let FragmentItem::Group(group) = item
                && (inner(group, location, items)
                    || (group.location() == location && {
                        group.items = items.iter().cloned().collect();
                        true
                    }))
            {
                return true;
            }
        }
        false
    }
    if inner(fragment, location, items) {
        return true;
    }
    if fragment.location() == location {
        fragment.items = items.iter().cloned().collect();
        return true;
    }
    false
}

/// Where a drawing's picture is: its frame on the slide, where the drawing
/// is in the box the picture shows, and EMU per point of that box.
struct Placed {
    frame: Frame,
    at: Point,
    scale: (f64, f64),
}

/// The picture of a track's primitives (`items`), cropped to what they
/// draw, where they stand when the animation starts: `unit` is the points
/// of one of the drawing's units.
fn mover(
    resolved: &ResolvedDrawing,
    track: &Track,
    items: &[usize],
    placed: &Placed,
    unit: [f64; 2],
    cx: &mut Cx<'_, '_>,
) -> Option<Shape> {
    let alone = without(resolved, |i| !items.contains(&i));
    // What they draw, in the drawing's coordinates: from the start of its
    // baseline, `y` down.
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut see = |x: f64, y: f64| {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    };
    for &i in items {
        let Some(item) = alone.items.get(i) else {
            continue;
        };
        for shape in &item.marks {
            let reach = shape.stroke.as_ref().map_or(0.0, |s| s.thickness.to_pt());
            for part in shape.path.0.iter() {
                let points: &[Point] = match part {
                    PathItem::MoveTo(p) | PathItem::LineTo(p) => std::slice::from_ref(p),
                    PathItem::CubicTo(a, b, c) => &[*a, *b, *c],
                    PathItem::ClosePath => &[],
                };
                for p in points {
                    see(p.x.to_pt() - reach, p.y.to_pt() - reach);
                    see(p.x.to_pt() + reach, p.y.to_pt() + reach);
                }
            }
        }
    }
    for label in alone.labels.iter() {
        see(label.origin.x.to_pt(), label.origin.y.to_pt());
        see(
            (label.origin.x + label.size.width).to_pt(),
            (label.origin.y + label.size.height).to_pt(),
        );
    }
    if !(x1 > x0 && y1 > y0) {
        return None;
    }
    // From the drawing's top-left corner, as its picture is.
    let height = resolved.size.height.to_pt();
    let (y0, y1) = (y0 + height, y1 + height);
    let Placed { frame, at, scale } = *placed;
    let (left, top) = (at.x.to_pt(), at.y.to_pt());
    let drawn = drawing_items(&alone);
    let origin = Point::new(Abs::pt(x0), Abs::pt(y0));
    let mut fragment = Fragment::new(Size::new(Abs::pt(x1 - x0), Abs::pt(y1 - y0)));
    fragment.items.extend(
        drawn
            .into_iter()
            .map(|(at, item)| (Point::new(at.x - origin.x, at.y - origin.y), item)),
    );
    let first = alone.items.get(*items.first()?)?;
    let alt = String::new();
    let image = cx.render.exporter.export(&fragment, &alt)?;
    let id = ProvenanceId(u32::try_from(cx.provenance.len()).ok()?);
    cx.provenance
        .push((first.provenance.span, first.provenance.location));
    // Where the final state has them, moved back to where they start.
    let start = track.offsets.first().copied().unwrap_or_default();
    let back = (
        start[0].get() * unit[0] * scale.0,
        -start[1].get() * unit[1] * scale.1,
    );
    let at = Frame {
        x: frame.x + ((left + x0) * scale.0 + back.0).round() as i64,
        y: frame.y + ((top + y0) * scale.1 + back.1).round() as i64,
        width: ((x1 - x0) * scale.0).max(1.0).round() as i64,
        height: ((y1 - y0) * scale.1).max(1.0).round() as i64,
    };
    Some(Shape::Picture {
        frame: at,
        picture: DeckPicture {
            image,
            width: at.width,
            height: at.height,
            alt,
            provenance: id,
            clip: None,
            camera: false,
        },
    })
}
