//! The extra slides of live regions' samples (SPEC §10.6): a slide per
//! sample of a region whose `live-static` is `samples`, after the slides
//! of its slide's steps, each the slide from the deck of the build of that
//! sample, at the step its region is last visible on.

use std::collections::HashMap;
use std::ops::Range;

use folio_component::Location;
use folio_core::db::{Build, Db};
use folio_core::pipeline::slides::Slides;
use folio_ooxml::deck::DeckSlide;
use folio_syntax::Span;

use super::Made;

/// What a deck keeps of its slides besides them, which the sample
/// slides join: their provenance, and what the leak check reads (SPEC
/// §6.4).
pub(super) struct Joined<'a> {
    pub provenance: &'a mut Vec<(Span, Location)>,
    pub exported: &'a mut Vec<folio_component::Fragment>,
    pub pieces: &'a mut Vec<super::Piece>,
    pub stepped: &'a mut Vec<crate::docx::embed::Extra>,
}

/// `fitted` with the sample slides of each of `slides` after the
/// slides of its steps, `groups` and `joined` kept in step.
pub(super) fn insert(
    db: &dyn Db,
    build: Build<'_>,
    slides: &Slides,
    fitted: Vec<DeckSlide>,
    groups: &mut Vec<(usize, Range<usize>, usize)>,
    joined: &mut Joined<'_>,
) -> Vec<DeckSlide> {
    if build.sample(db).is_some() {
        return fitted;
    }
    let pages: Vec<_> = slides
        .slides
        .iter()
        .map(|slide| folio_core::live::sample_pages(db, build, slide))
        .collect();
    if pages.iter().all(Vec::is_empty) {
        return fitted;
    }
    let mut decks: HashMap<u32, Option<Made>> = HashMap::new();
    let mut out = Vec::with_capacity(fitted.len());
    let mut regrouped = Vec::with_capacity(groups.len());
    let mut fitted: Vec<Option<DeckSlide>> = fitted.into_iter().map(Some).collect();
    for (group, range, steps) in groups.drain(..) {
        let start = out.len();
        out.extend(fitted[range].iter_mut().filter_map(Option::take));
        for page in pages.get(group).into_iter().flatten() {
            let made = decks.entry(page.sample).or_insert_with(|| {
                let sampled = |slide: usize| {
                    let mut own = pages.get(slide).into_iter().flatten();
                    own.any(|own| own.sample == page.sample)
                };
                super::deck_of(db, build.with_sample(db, page.sample), &sampled)
            });
            let Some(made) = made else {
                continue;
            };
            let Some((_, made_slides, made_steps)) = made.groups.iter().find(|(g, ..)| *g == group)
            else {
                continue;
            };
            // A slide too long for its body is split into parts, each a
            // slide per step of the sample's deck: the sample takes
            // every part at its step.
            let made_steps = (*made_steps).max(1);
            let at = page.step.map_or(0, |s| s as usize - 1).min(made_steps - 1);
            let len = made_slides.len();
            let parts = len.div_ceil(made_steps);
            let offset = u32::try_from(joined.provenance.len()).unwrap_or(u32::MAX);
            for part in 0..parts {
                let index = made_slides.start + (part * made_steps + at).min(len.saturating_sub(1));
                let Some(slide) = made.deck.slides.get(index) else {
                    continue;
                };
                // One that shows nothing at the step has nothing of the
                // sample.
                if part > 0 && super::parts::blank(slide) {
                    continue;
                }
                let mut slide = slide.clone();
                offset_slide(&mut slide, offset);
                // A sample follows its slide's steps, so it plays no
                // transition of its own (SPEC §11.3).
                slide.transition = None;
                out.push(slide);
            }
            joined.provenance.extend(made.provenance.iter().copied());
            joined.exported.extend(made.exported.iter().cloned());
            joined.pieces.extend(made.pieces.iter().cloned());
            joined.stepped.extend(made.stepped.iter().cloned());
        }
        regrouped.push((group, start..out.len(), steps));
    }
    *groups = regrouped;
    out
}

/// Moves the provenance ids of a slide by `offset`, as its deck's
/// provenance follows the deck it joins.
fn offset_slide(slide: &mut DeckSlide, offset: u32) {
    slide.provenances_mut(&mut |id| id.0 = id.0.saturating_add(offset));
}
