//! The slides of a slide too long for one, which is split into parts (SPEC
//! §11.3, D-2128-1): which steps each part is shown at, and in which order.
//!
//! The parts are walked as a live presentation walks the pages of a long
//! slide ([`places`], D-2044-1): in reading order, each once for every look
//! that the steps give it, and not before it shows something. So no part is
//! blank, and none is repeated for a step that does not change it.

use std::collections::{BTreeSet, HashSet};

use folio_component::Location;
use folio_core::motion::{Animation, Start};
use folio_ooxml::deck::{DeckSlide, TextBody};
use folio_syntax::Span;

use super::flipbook::location_of;
use super::native::{plain, shown};
use crate::live::places::places;

/// Whether some of a text is in view.
fn in_view(text: &TextBody) -> bool {
    text.paragraphs.iter().any(|paragraph| {
        let text = paragraph.runs.iter().any(|run| !run.text.trim().is_empty());
        shown(paragraph).0 && (text || !paragraph.math.is_empty())
    })
}

/// Whether a slide shows nothing but its title.
pub(super) fn blank(slide: &DeckSlide) -> bool {
    let mut texts = slide.body.iter().chain(slide.areas.iter().map(|a| &a.body));
    slide.pictures.is_empty()
        && slide.shapes.is_empty()
        && slide.behind.is_empty()
        && !texts.any(in_view)
}

/// What part `part` of a split slide shows on a step, whose slide is
/// `slide`, or `None` where that is nothing. The title is the first part's:
/// the others repeat it.
pub(super) fn look(slide: &DeckSlide, part: usize) -> Option<DeckSlide> {
    let titled = part == 0 && slide.title.as_ref().is_some_and(in_view);
    if !titled && blank(slide) {
        return None;
    }
    let mut look = plain(slide);
    if part > 0 {
        (look.title, look.title_frame) = (None, None);
    }
    Some(look)
}

/// The steps and parts a deck shows, in order, both counted from 0, of what
/// the parts show on each step (`looks`). Something starts at `started`,
/// steps counted from 1, which are shown whether they look new or not.
pub(super) fn order<T: PartialEq>(
    looks: &[Vec<Option<T>>],
    started: &BTreeSet<(u32, usize)>,
) -> Vec<(usize, usize)> {
    let look = |step: usize, part: usize| looks.get(step)?.get(part)?.as_ref();
    let count = looks.iter().map(Vec::len).max().unwrap_or(0);
    // The step each part was last shown at.
    let mut last: Vec<Option<usize>> = vec![None; count];
    let mut out = Vec::new();
    for (number, part) in places(looks, started) {
        let step = (number as usize).saturating_sub(1);
        let Some(last) = last.get_mut(part) else {
            continue;
        };
        // A step that changes nothing has a place, but no slide.
        let same = last.is_some_and(|last| look(last, part) == look(step, part));
        if !same || started.contains(&(number, part)) {
            *last = Some(step);
            out.push((step, part));
        }
    }
    out
}

/// The steps that drawings of animations start on, each with its drawing.
pub(super) fn starts(animations: &[Animation]) -> HashSet<(u32, Location)> {
    let mut out = HashSet::new();
    for animation in animations {
        if let Start::Step(step) = animation.start {
            let tracks = animation.tracks.iter().map(|track| track.drawing);
            let drawings = animation.drawings.iter().copied().chain(tracks);
            out.extend(drawings.map(|drawing| (step, drawing)));
        }
    }
    out
}

/// The slides a deck shows of `made`, a slide per step of `steps` for each
/// part, part by part, each with its step. A step that an animation on a
/// part starts on (`starts`) has a slide of that part, which plays it.
pub(super) fn seen(
    made: Vec<DeckSlide>,
    steps: &[u32],
    starts: &HashSet<(u32, Location)>,
    provenance: &[(Span, Location)],
) -> Vec<(DeckSlide, u32)> {
    let count = steps.len().max(1);
    let mut looks: Vec<Vec<Option<DeckSlide>>> = vec![Vec::new(); count];
    let mut started = BTreeSet::new();
    for (at, slide) in made.iter().enumerate() {
        let (part, n) = (at / count, at % count);
        looks[n].push(look(slide, part));
        let begins = steps.get(n).is_some_and(|step| {
            slide.shapes.iter().any(|shape| {
                let drawing = location_of(shape, provenance);
                drawing.is_some_and(|drawing| starts.contains(&(*step, drawing)))
            })
        });
        if begins {
            started.insert((n as u32 + 1, part));
        }
    }
    let mut made: Vec<Option<DeckSlide>> = made.into_iter().map(Some).collect();
    let order = order(&looks, &started).into_iter();
    order
        .filter_map(|(n, part)| {
            let slide = made.get_mut(part * count + n)?.take()?;
            Some((slide, steps.get(n).copied().unwrap_or(1)))
        })
        .collect()
}

/// The slides that a run of a slide's steps makes of one of the parts it is
/// split into, with clicks for its steps.
pub(super) struct Part {
    pub slides: Vec<DeckSlide>,
    /// What the part shows as the run starts and as it ends, in the form of
    /// [`look`].
    pub looks: Option<(DeckSlide, DeckSlide)>,
}

/// The slides of runs of a slide's steps, each run its parts: a part that a
/// run leaves as the one before had it is not shown again.
pub(super) fn woven(runs: Vec<Vec<Part>>) -> Vec<DeckSlide> {
    // The looks a part takes, by numbers that go up where it changes.
    let mut looks: Vec<Vec<Option<usize>>> = Vec::new();
    for (n, run) in runs.iter().enumerate() {
        let own = run.iter().enumerate().map(|(at, part)| {
            let (first, last) = part.looks.as_ref()?;
            let before = n.checked_sub(1).and_then(|n| {
                let (_, ended) = runs[n].get(at)?.looks.as_ref()?;
                looks[n].get(at).copied().flatten().map(|id| (ended, id))
            });
            Some(match before {
                Some((ended, id)) if part.slides.len() == 1 && first == last && ended == first => {
                    id
                }
                _ => n,
            })
        });
        let own = own.collect();
        looks.push(own);
    }
    let mut runs = runs;
    let order = order(&looks, &BTreeSet::new()).into_iter();
    order
        .flat_map(|(run, part)| {
            let part = runs.get_mut(run).and_then(|run| run.get_mut(part));
            part.map(|part| std::mem::take(&mut part.slides))
                .unwrap_or_default()
        })
        .collect()
}
