//! The deck that looks as the PDF does (`office = "match-pdf"`, SPEC
//! §11.3): each step's slide with its content placed where Folio's layout
//! has it, and the steps PowerPoint can animate joined into one slide.

use std::collections::{HashMap, HashSet};

use folio_component::Location;

use super::cx::Cx;
use super::finish::{MadeSlides, finish};
use super::notes::StagedNotes;
use super::place::shown_steps;
use super::setup::Setup;
use super::{Made, clock, flipbook, motion, samples};
use crate::dynamic::Drawn;

mod draft;
mod layout;
mod lines;
mod seated;
mod slides;
mod texts;
mod title;

pub(super) use draft::{Draft, Part};
use draft::{Drafts, drafts};
use layout::{LaidSlides, lay_out};
use lines::{line_sets, shrink};
use slides::{Dynamics, Fitted, fit_slides};
use texts::{Texts, space_titles};

/// The deck, with only those of its slides that `wanted_slide` names by
/// their index.
pub(super) fn deck<'a>(
    mut cx: Cx<'a>,
    setup: Setup<'a>,
    wanted_slide: &dyn Fn(usize) -> bool,
) -> Made {
    // The background of the deck's master.
    let master_under = cx.slide.under;
    let mut made = drafts(&mut cx, &setup, wanted_slide);
    let mut laid = lay_out(&cx, &setup, &mut made);
    let Drafts {
        mut slides,
        vacated,
        notes,
        ..
    } = made;
    let mut sets = line_sets(&cx, &setup, &slides, &laid);
    let shrunk = shrink(&mut cx, &setup, &mut slides, &mut laid, &mut sets);
    // Drawings written as shapes whose animation plays a flipbook show its
    // state at `from` before its start (SPEC §10.3). A change of one of those
    // drawings splits its slide, so that the flipbook's split slides start
    // there.
    let flipbooks = flipbook::before_planning(cx.db, cx.build, &slides, &mut laid.drawings);
    let texts = Texts::new(&mut cx, &setup, &slides, &laid, sets, &shrunk, vacated);
    if setup.template.is_none() {
        space_titles(&cx, &setup, &mut slides, &laid.extents, &texts.line_sets);
    }
    let dynamics = dynamics(&cx, flipbooks);
    let fitted = fit_slides(
        &mut cx,
        &setup,
        slides,
        (&laid, &texts),
        &shrunk.laid_for,
        &dynamics,
        master_under,
    );
    let made = animate(&mut cx, &setup, &laid, &dynamics, fitted, &notes);
    finish(cx, setup, made)
}

/// The dynamic elements the deck is to play, by their slides, and what their
/// states restyle (SPEC §10.5).
fn dynamics(cx: &Cx<'_>, flipbooks: HashSet<Location>) -> Dynamics {
    let (db, build) = (cx.db, cx.build);
    let playing = match build.played(db) {
        None => Vec::new(),
        Some(played) => folio_core::runtime::sites(db, build)
            .into_iter()
            .map(|site| (site.slide, site.element.location))
            .filter(|(_, at)| played.plays.contains(at))
            .collect(),
    };
    Dynamics {
        flipbooks,
        playing,
        restyled: folio_core::runtime::restyled_by(db, build),
    }
}

/// Adds what plays on the slides, and the slides of flipbooks' frames and of
/// live regions' samples.
fn animate(
    cx: &mut Cx<'_>,
    setup: &Setup<'_>,
    laid: &LaidSlides,
    dynamics: &Dynamics,
    fitted: Fitted,
    notes: &HashMap<usize, StagedNotes>,
) -> MadeSlides {
    let (db, build, boxes) = (cx.db, cx.build, &laid.boxes);
    let Fitted {
        slides: mut fitted,
        mut groups,
        mut plannings,
        shown,
        mut unplayed,
    } = fitted;
    let shown = shown_steps(&groups, fitted.len(), &shown);
    // The speaker notes of the steps that each slide shows.
    let font = setup.notes_font.as_deref();
    for (group, range, last) in &groups {
        let Some(notes) = notes.get(group) else {
            continue;
        };
        let last = u32::try_from(*last).unwrap_or(u32::MAX).max(1);
        for at in range.clone() {
            let (Some(slide), Some(own)) = (fitted.get_mut(at), shown.get(at)) else {
                continue;
            };
            // The moments after the last step have its notes.
            let own = (*own.start()).min(last)..=(*own.end()).min(last);
            let notes = cx.notes(&setup.note_elements, notes, &own, font);
            slide.notes = (!notes.is_empty()).then_some(notes);
        }
    }
    // The clicks that only start an online video (SPEC §13.10), which what
    // runs until the next click counts too.
    let mut paced = Vec::new();
    for (_, range, _) in &groups {
        for at in range.clone() {
            let (Some(slide), Some(own)) = (fitted.get_mut(at), shown.get(at)) else {
                continue;
            };
            // A step that changes nothing is on no slide. The parts of a long
            // slide follow each other at one step.
            let mut after = (at + 1..range.end).filter_map(|at| shown.get(at));
            let next = after.find(|next| next.start() > own.end());
            let steps = super::videos::Steps {
                clicks: own.clone().collect(),
                last: next.map_or(u32::MAX, |next| next.start().saturating_sub(1)),
            };
            let videos = &cx.doc.videos;
            let steps = super::videos::add_clicks(videos, slide, steps, &cx.log.provenance);
            paced.push((at, steps));
        }
    }
    // The motion paths of continuous animations (SPEC §10.3), on the
    // slides of each source slide's steps.
    motion::apply(
        db,
        build,
        &mut fitted,
        &groups,
        &shown,
        (boxes, setup.size),
        &mut motion::Cx {
            provenance: &mut cx.log.provenance,
            render: &mut cx.render,
        },
    );
    // The dynamic elements (SPEC §10.5).
    let drawn: Drawn = laid
        .drawings
        .iter()
        .filter(|((_, step), _)| *step == 0)
        .map(|((location, _), drawing)| (*location, drawing.clone()))
        .collect();
    let split = flipbook::split(db, build, &fitted, &groups, &shown, &cx.log.provenance);
    let stills = clock::apply(
        db,
        build,
        &mut fitted,
        &groups,
        &shown,
        &clock::Cx {
            provenance: &cx.log.provenance,
            dynamics: &cx.log.dynamics,
            boxes,
            drawn: &drawn,
            restyled: &dynamics.restyled,
            split: &split,
        },
        &mut unplayed.plays,
    );
    for (at, steps) in &paced {
        let slide = &mut fitted[*at];
        super::videos::apply(&cx.doc.videos, slide, steps, &cx.log.provenance);
        // A sample's slide only shows them again.
        if build.sample(db).is_some() {
            slide.videos.iter_mut().for_each(|video| video.begin = None);
        }
    }
    // And the flipbooks of their sampled frames (SPEC §10.3).
    let fitted = flipbook::apply(
        db,
        build,
        fitted,
        &mut groups,
        &shown,
        boxes,
        &mut motion::Cx {
            provenance: &mut cx.log.provenance,
            render: &mut cx.render,
        },
    );
    // A slide of each sample of its live regions after its steps (SPEC
    // §10.6).
    let unsampled: Vec<usize> = groups.iter().map(|(_, range, _)| range.len()).collect();
    let deck_slides = samples::insert(
        db,
        build,
        &setup.slides,
        fitted,
        &mut groups,
        &mut samples::Joined {
            provenance: &mut cx.log.provenance,
            exported: &mut cx.render.exporter.exported,
            pieces: &mut cx.log.pieces,
            stepped: &mut cx.log.stepped,
        },
    );
    // The sample slides each slide's live regions added, for the
    // animation coverage.
    for (recorded, ((_, range, _), before)) in
        plannings.iter_mut().zip(groups.iter().zip(&unsampled))
    {
        recorded.samples = range.len().saturating_sub(*before) as u32;
    }
    MadeSlides {
        slides: deck_slides,
        groups,
        plannings,
        dynamics: stills,
        unplayed,
        played: build.played(db).clone(),
        bases: Vec::new(),
    }
}
