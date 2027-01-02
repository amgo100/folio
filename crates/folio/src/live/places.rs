//! The places a slide is shown at in a live presentation (SPEC §11.4,
//! D-2044-1): the steps of a slide, each with the page of it on screen.
//!
//! A slide longer than its page takes several pages at a step, which PDF
//! prints one after the other for every step (SPEC §10.4). A window shows
//! one page at a time, so the live target walks the slide's pages in
//! reading order as far as its steps let it: a page is *waiting* while it
//! has not been shown as it is now, and a step shows the waiting pages, in
//! order, up to the last that cannot wait longer.

use std::collections::BTreeSet;

/// The pages of a step as [`places`] reads them: for each, what it shows of
/// the slide, or `None` for a page that shows nothing of it.
pub(crate) type StepPages<T> = Vec<Option<T>>;

/// The places of a slide, in order, each a step counted from 1 and a page
/// of the step counted from 0; `started` holds the places where something
/// starts on the step (`on-step(n)`).
///
/// A page waits while it is not on screen, or was not when it last was
/// shown, as it is now. A waiting page is shown at a step where
///
/// - no later step changes a page before it, or starts something on one;
/// - or the next step changes it, so that it would never be seen as it is;
/// - or something starts on it at the step, which shows it whether it waits
///   or not.
///
/// The waiting pages before it are shown before it. A step that changes a
/// page and would show none shows the first it changes, so that the step is
/// seen; one that changes none stays on the page on screen. So every step
/// has a place, the places' steps never go down, and every page is shown in
/// every state it takes.
pub(crate) fn places<T: PartialEq>(
    steps: &[StepPages<T>],
    started: &BTreeSet<(u32, usize)>,
) -> Vec<(u32, usize)> {
    let page = |s: usize, p: usize| steps.get(s).and_then(|pages| pages.get(p)?.as_ref());
    let number = |s: usize| u32::try_from(s + 1).unwrap_or(u32::MAX);
    let count = steps.iter().map(Vec::len).max().unwrap_or(0);
    // The first page that each step and those after it change, or start
    // something on.
    let mut first_changed = vec![usize::MAX; steps.len() + 1];
    for s in (1..steps.len()).rev() {
        let here =
            (0..count).find(|&p| page(s, p) != page(s - 1, p) || started.contains(&(number(s), p)));
        first_changed[s] = here.unwrap_or(usize::MAX).min(first_changed[s + 1]);
    }
    let mut out: Vec<(u32, usize)> = Vec::new();
    // The step each page was last shown at, while it shows what it did.
    let mut shown: Vec<Option<usize>> = vec![None; count];
    let mut on_screen = 0;
    for s in 0..steps.len() {
        for (p, seen) in shown.iter_mut().enumerate() {
            if s > 0 && page(s, p) != page(s - 1, p) {
                *seen = None;
            }
        }
        let starts = |p: usize| started.contains(&(number(s), p));
        let waits = |p: usize| page(s, p).is_some() && shown[p].is_none();
        let due = |p: usize| {
            starts(p)
                || waits(p)
                    && (first_changed[s + 1] >= p
                        || s + 1 < steps.len() && page(s + 1, p) != page(s, p))
        };
        let last = (0..count)
            .rev()
            .find(|&p| due(p))
            .or_else(|| (0..count).find(|&p| waits(p) && s > 0 && page(s, p) != page(s - 1, p)));
        let now: Vec<usize> = match last {
            Some(last) => (0..=last).filter(|&p| starts(p) || waits(p)).collect(),
            None => {
                // The page on screen, or the nearest that shows something.
                let near = (0..=on_screen).rev().find(|&p| page(s, p).is_some());
                let near = near.or_else(|| (0..count).find(|&p| page(s, p).is_some()));
                let has = steps[s].len().saturating_sub(1);
                vec![near.unwrap_or(on_screen.min(has))]
            }
        };
        for p in now {
            if let Some(seen) = shown.get_mut(p) {
                *seen = Some(s);
            }
            on_screen = p;
            out.push((number(s), p));
        }
    }
    out
}

/// [`places`] of a slide some of whose steps are `black` (`#blackout`, SPEC
/// §10.1): each of these has one place, and the steps around them go on as
/// if they were not there, so that the page on screen before comes back.
pub(crate) fn places_around<T: PartialEq>(
    steps: &[StepPages<T>],
    started: &BTreeSet<(u32, usize)>,
    black: &dyn Fn(u32) -> bool,
) -> Vec<(u32, usize)> {
    let lit: Vec<u32> = (1..).take(steps.len()).filter(|s| !black(*s)).collect();
    if lit.len() == steps.len() {
        return places(steps, started);
    }
    let pages = |step: &u32| steps[*step as usize - 1].iter().map(Option::as_ref);
    let own: Vec<StepPages<&T>> = lit.iter().map(|step| pages(step).collect()).collect();
    let started = started.iter().filter_map(|(step, page)| {
        let at = lit.binary_search(step).ok()?;
        Some((u32::try_from(at + 1).ok()?, *page))
    });
    let found = places(&own, &started.collect());
    let found = found.iter().map(|&(at, page)| (lit[at as usize - 1], page));
    let dark = (1..).take(steps.len()).filter(|step| black(*step));
    let mut out: Vec<(u32, usize)> = found.chain(dark.map(|step| (step, 0))).collect();
    // The pages of a step stay in their order.
    out.sort_by_key(|(step, _)| *step);
    out
}

/// The place that shows a step at a page, or, where the slide has no such
/// place, the last of the step's before the page asked for, else its
/// first; the step is brought within the slide's.
pub(super) fn settled(places: &[(u32, usize)], step: u32, part: usize) -> (u32, usize) {
    let step = step.clamp(1, places.last().map_or(1, |&(step, _)| step).max(1));
    let of = || places.iter().filter(|&&(s, _)| s == step);
    of().rfind(|&&(_, p)| p == part)
        .or_else(|| of().rfind(|&&(_, p)| p <= part))
        .or_else(|| of().next())
        .copied()
        .unwrap_or((step, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(steps: &[StepPages<u8>]) -> Vec<(u32, usize)> {
        places(steps, &BTreeSet::new())
    }

    #[test]
    fn a_long_slide_shows_its_pages_in_reading_order() {
        // Without steps, page after page, and a page of nothing passed over.
        assert_eq!(at(&[vec![Some(1), Some(2)]]), [(1, 0), (1, 1)]);
        assert_eq!(at(&[vec![Some(1), None, Some(2)]]), [(1, 0), (1, 2)]);
        // The steps of the first page before the second page.
        assert_eq!(
            at(&[vec![Some(1), Some(2)], vec![Some(3), Some(2)]]),
            [(1, 0), (2, 0), (2, 1)]
        );
        // A page the next step changes is shown before it does.
        assert_eq!(
            at(&[vec![Some(1), Some(2)], vec![Some(1), Some(3)]]),
            [(1, 0), (1, 1), (2, 1)]
        );
        // A step whose text goes on to a new page shows that page.
        assert_eq!(
            at(&[vec![Some(1)], vec![Some(1), Some(2)]]),
            [(1, 0), (2, 1)]
        );
        // A step that changes nothing stays where it is.
        assert_eq!(
            at(&[vec![Some(1), Some(2)], vec![Some(1), Some(2)]]),
            [(1, 0), (1, 1), (2, 1)]
        );
    }

    #[test]
    fn the_page_on_screen_comes_back_after_a_black_step() {
        let text = vec![Some(1), Some(2)];
        let steps = [text.clone(), vec![Some(0)], text, vec![Some(1), Some(3)]];
        let none = BTreeSet::new();
        assert_eq!(
            places_around(&steps, &none, &|step| step == 2),
            [(1, 0), (1, 1), (2, 0), (3, 1), (4, 1)]
        );
        // What starts on a step after it is found there.
        assert_eq!(
            places_around(&steps, &BTreeSet::from([(3, 0)]), &|step| step == 2),
            [(1, 0), (2, 0), (3, 0), (3, 1), (4, 1)]
        );
        assert_eq!(
            places_around(&steps, &none, &|_| true),
            [(1, 0), (2, 0), (3, 0), (4, 0)]
        );
    }

    #[test]
    fn what_starts_on_a_step_is_shown_on_it() {
        let steps = [vec![Some(1), Some(2)], vec![Some(3), Some(2)]];
        assert_eq!(
            places(&steps, &BTreeSet::from([(1, 1)])),
            [(1, 0), (1, 1), (2, 0)]
        );
    }

    #[test]
    fn a_place_the_slide_does_not_have_gives_the_nearest_of_its_step() {
        let places = [(1, 0), (2, 0), (2, 2), (3, 1)];
        assert_eq!(settled(&places, 1, 0), (1, 0));
        assert_eq!(settled(&places, 2, 1), (2, 0));
        assert_eq!(settled(&places, 2, usize::MAX), (2, 2));
        assert_eq!(settled(&places, 3, 0), (3, 1));
        assert_eq!(settled(&places, 0, 0), (1, 0));
        assert_eq!(settled(&places, u32::MAX, usize::MAX), (3, 1));
    }

    /// Checks the rule of D-2044-1 on the places of a slide.
    fn check(steps: &[StepPages<u8>], started: &BTreeSet<(u32, usize)>) {
        let places = places(steps, started);
        let page = |s: u32, p: usize| steps[s as usize - 1].get(p).copied().flatten();
        let context = || format!("{steps:?} starting {started:?} gives {places:?}");
        // The steps in order, none left out.
        assert_eq!(places[0].0, 1, "{}", context());
        assert_eq!(places.last().unwrap().0 as usize, steps.len());
        for pair in places.windows(2) {
            let ((s, p), (t, q)) = (pair[0], pair[1]);
            assert!(t == s || t == s + 1, "{}", context());
            // No place twice in a row, unless the step shows nothing new
            // anywhere or something starts there.
            if p == q && page(s, p) == page(t, q) {
                let new = (0..steps[t as usize - 1].len())
                    .any(|p| page(t, p).is_some() && page(t, p) != page(s, p));
                assert!(
                    t > s && (!new || started.contains(&(t, q))),
                    "{}",
                    context()
                );
            }
        }
        // Every page is shown in every state it takes.
        for p in 0..steps.iter().map(Vec::len).max().unwrap() {
            let mut from = 1;
            for s in 1..=steps.len() as u32 {
                let ends = s as usize == steps.len() || page(s + 1, p) != page(s, p);
                if ends {
                    assert!(
                        page(s, p).is_none()
                            || places
                                .iter()
                                .any(|&(t, q)| q == p && (from..=s).contains(&t)),
                        "page {p} from step {from} to {s} is not shown: {}",
                        context()
                    );
                    from = s + 1;
                }
            }
        }
        // What starts on a step is shown on it.
        assert!(
            started.iter().all(|at| places.contains(at)),
            "{}",
            context()
        );
        // A place is found again from its step and page.
        for &(s, p) in &places {
            assert_eq!(settled(&places, s, p), (s, p));
        }
    }

    #[test]
    fn every_small_slide_is_shown_whole() {
        // Every slide of three steps with three pages and of five steps
        // with two, each page blank or in one of two looks, with nothing
        // that starts and with something that starts at each place.
        for (count, pages) in [(3_u32, 3_usize), (5, 2)] {
            let cells = count as usize * pages;
            for mut n in 0..3_usize.pow(cells as u32) {
                let mut steps = vec![vec![None; pages]; count as usize];
                for cell in 0..cells {
                    steps[cell / pages][cell % pages] = [None, Some(1), Some(2)][n % 3];
                    n /= 3;
                }
                check(&steps, &BTreeSet::new());
                for s in 1..=count {
                    for p in 0..pages {
                        if steps[s as usize - 1][p].is_some() {
                            check(&steps, &BTreeSet::from([(s, p)]));
                        }
                    }
                }
            }
        }
    }
}
