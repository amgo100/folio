//! The drawings of pictures made smaller to fit their slide (SPEC §11.3,
//! D-1758-1): drawn again by layout at the smaller size, so that their
//! text, such as a plot's axis numbers, keeps the size its stylesheet gives
//! it. What else such a picture shows is scaled with it.

use std::collections::{HashMap, HashSet};

use ecow::eco_format;
use folio_component::{Abs, Fragment, FragmentItem, Location};
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::layout::{Refit, refitted};
use folio_syntax::Span;

use super::extents::Boxes;

/// Draws the drawings in the pictures `smaller` again, each with its slide
/// and the share of its size it keeps, in the boxes of the build and those
/// of the steps laid out by themselves; `before` gives the share of the
/// width a picture loses that is before it. A drawing whose text leaves it
/// no room, or whose frames are pictures of its layout, is scaled with its
/// picture, with a warning.
pub(super) fn redraw(
    db: &dyn Db,
    build: Build<'_>,
    smaller: &[(Location, usize, f64)],
    (boxes, step_boxes): (&mut Boxes, &mut HashMap<(usize, u32), Boxes>),
    before: &dyn Fn(Location) -> f64,
) {
    if smaller.is_empty() {
        return;
    }
    let settled = folio_core::pipeline::settle(db, build).clone();
    let pass = build.pass_of(db, settled);
    let drawing_at = |location| folio_core::layout::placed_drawing(db, pass, location);
    let moving: HashSet<Location> = folio_core::motion::animations(db, build)
        .iter()
        .flat_map(|animation| animation.tracks.iter().map(|track| track.drawing))
        .collect();
    let mut warned: Vec<Diagnostic> = Vec::new();
    for &(picture, group, share) in smaller {
        // The picture as the build draws it, then as each of its slide's
        // steps does that is laid out by itself.
        let mut shown: Vec<(Option<(usize, u32)>, &mut Fragment)> = Vec::new();
        if let Some((_, _, fragment)) = boxes.get_mut(&picture) {
            shown.push((None, fragment));
        }
        let mut own: Vec<(u32, &mut Fragment)> = step_boxes
            .iter_mut()
            .filter(|((of, _), _)| *of == group)
            .filter_map(|((_, step), boxes)| Some((*step, &mut boxes.get_mut(&picture)?.2)))
            .collect();
        own.sort_by_key(|(step, _)| *step);
        shown.extend(own.into_iter().map(|(step, f)| (Some((group, step)), f)));
        // Its drawings, in the order they are drawn.
        let mut drawings: Vec<Location> = Vec::new();
        for (_, fragment) in &shown {
            walk(fragment, &mut |l| {
                if !drawings.contains(&l) && drawing_at(l).is_some() {
                    drawings.push(l);
                }
            });
        }
        if drawings.is_empty() {
            continue;
        }
        for drawing in drawings {
            // Not on a step that leaves it out.
            let mut on: Vec<_> = shown
                .iter_mut()
                .filter(|(_, fragment)| holds(fragment, drawing))
                .collect();
            let plays = moving.contains(&drawing);
            let made: Option<Vec<Refit>> = on
                .iter()
                .map(|(step, _)| refitted(db, pass, *step, drawing).filter(|_| !plays))
                .collect();
            // Its geometry is one size on every step.
            let fit = made.as_ref().and_then(|made| Refit::fit(made, db, share));
            let (Some(made), Some(fit)) = (&made, fit) else {
                let span = match &made {
                    Some(made) => made[0].span,
                    None => drawing_at(drawing)
                        .and_then(|d| d.items.first())
                        .map_or(Span::detached(), |item| item.provenance.span),
                };
                let why = match made {
                    Some(_) => "it leaves the drawing no room at its own size",
                    None => "its picture shows the frames of an animation or a dynamic element",
                };
                let warning = Diagnostic::warning(
                    span,
                    eco_format!(
                        "the text of this drawing is made smaller with it, to {:.0}% of its \
                         size, to fit its PowerPoint slide: {why}",
                        share * 100.0
                    ),
                )
                .with_hint("make the drawing smaller with `width`, or the slide's text shorter")
                .with_code("pptx-drawing-scaled");
                warned.push(warning);
                continue;
            };
            for (refit, (_, fragment)) in made.iter().zip(&mut on) {
                let (size, items, problems) = refit.drawn(db, fit);
                let mut own = Fragment::clone(fragment);
                own.size = size;
                own.items = items;
                // The picture stays the size it has in layout, for what
                // else is drawn by it, and its smaller frame scales it.
                let own = folio_core::layout::scaled(&own, 1.0 / share);
                put(fragment, drawing, &own, before(picture));
                for problem in problems {
                    let message = eco_format!(
                        "on its PowerPoint slide, where this drawing is made smaller to fit, {}",
                        problem.message
                    );
                    let problem = Diagnostic { message, ..problem };
                    if !warned.contains(&problem) {
                        warned.push(problem);
                    }
                }
            }
        }
    }
    for warning in warned {
        diag::report(db, warning);
    }
}

/// Calls `each` with the instance of every box in a fragment.
fn walk(fragment: &Fragment, each: &mut dyn FnMut(Location)) {
    each(fragment.location());
    for (_, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            walk(group, each);
        }
    }
}

/// Whether a fragment holds a box of an instance.
fn holds(fragment: &Fragment, location: Location) -> bool {
    let mut holds = false;
    walk(fragment, &mut |l| holds |= l == location);
    holds
}

/// Puts what a fragment, `drawn`, draws in the innermost boxes of the
/// instance `drawing` in another: on the box's foot, where its baseline is,
/// `beside` of the width it leaves before it. Whether there are any.
fn put(fragment: &mut Fragment, drawing: Location, drawn: &Fragment, beside: f64) -> bool {
    let mut inner = false;
    for (_, item) in fragment.items.make_mut() {
        if let FragmentItem::Group(group) = item {
            inner |= put(group, drawing, drawn, beside);
        }
    }
    if inner || fragment.location() != drawing {
        return inner;
    }
    let at = folio_component::Point::new(
        (fragment.size.width - drawn.size.width).max(Abs::zero()) * beside,
        (fragment.size.height - drawn.size.height).max(Abs::zero()),
    );
    let items = drawn.items.iter().map(|(p, item)| (*p + at, item.clone()));
    fragment.items = items.collect();
    true
}
