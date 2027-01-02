//! The slides of a slide too long for one, which is split into parts (SPEC
//! §11.3, D-2128-1): which steps each part is shown at, and in which order.
//!
//! The parts are walked as a live presentation walks the pages of a long
//! slide ([`places`], D-2044-1): in reading order, each once for every look
//! that the steps give it, and not before it shows something. So no part is
//! blank, and none is repeated for a step that does not change it.

use std::collections::{BTreeSet, HashSet};

use folio_component::Location;
use folio_core::db::{Build, Db};
use folio_core::motion::Start;
use folio_core::runtime::StartSite;
use folio_ooxml::deck::{DeckSlide, TextBody};
use folio_syntax::Span;

use super::flipbook::location_of;
use super::native::plain;
use crate::live::places::places_around;

/// Whether some of a text is in view.
fn in_view(text: &TextBody) -> bool {
    text.paragraphs.iter().any(|paragraph| {
        let mut runs = paragraph.runs.iter();
        runs.any(|run| !run.style.hidden && !run.text.trim().is_empty())
            || paragraph.math.iter().any(|math| !math.style.hidden)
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
    if !titled && !slide.black && blank(slide) {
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
/// steps counted from 1, which are shown whether they look new or not. The
/// steps in `noted`, counted from 1, have speaker notes of their own, and
/// are shown at least once. Those in `black`, counted from 1 too, are black
/// slides, after which the part on screen before is shown again.
pub(super) fn order<T: PartialEq>(
    looks: &[Vec<Option<T>>],
    started: &BTreeSet<(u32, usize)>,
    noted: &BTreeSet<u32>,
    black: &BTreeSet<u32>,
) -> Vec<(usize, usize)> {
    let look = |step: usize, part: usize| looks.get(step)?.get(part)?.as_ref();
    let count = looks.iter().map(Vec::len).max().unwrap_or(0);
    // The step each part was last shown at.
    let mut last: Vec<Option<usize>> = vec![None; count];
    let mut out: Vec<(usize, usize)> = Vec::new();
    let places = places_around(looks, started, &|step| black.contains(&step));
    let mut places = places.into_iter().peekable();
    let mut dark = false;
    while let Some((number, part)) = places.next() {
        let step = (number as usize).saturating_sub(1);
        if black.contains(&number) {
            dark = true;
            out.push((step, part));
            continue;
        }
        let back = std::mem::take(&mut dark);
        let Some(last) = last.get_mut(part) else {
            continue;
        };
        // A step that changes nothing has a place, but no slide; one that
        // takes away all the part on screen shows has the slide of another.
        let same = last.is_some_and(|last| look(last, part) == look(step, part));
        let gone = |&(_, on): &(usize, usize)| on != part && look(step, on).is_none();
        let unseen = noted.contains(&number)
            && places.peek().is_none_or(|(next, _)| *next != number)
            && out.last().is_none_or(|(on, _)| *on != step);
        let starts = started.contains(&(number, part));
        if !same || starts || back || out.last().is_some_and(gone) || unseen {
            *last = Some(step);
            out.push((step, part));
        }
    }
    out
}

/// The steps that animations, dynamic elements and online videos start on,
/// each with the drawing, the element or the video's picture.
pub(super) fn starts(db: &dyn Db, build: Build<'_>) -> HashSet<(u32, Location)> {
    let mut out = HashSet::new();
    for site in folio_core::runtime::sites(db, build) {
        if let Some(StartSite::Step(step)) = site.start {
            out.insert((step, site.element.location));
        }
    }
    for animation in folio_core::motion::animations(db, build) {
        if let Start::Step(step) = animation.start {
            let tracks = animation.tracks.iter().map(|track| track.drawing);
            let drawings = animation.drawings.iter().copied().chain(tracks);
            out.extend(drawings.map(|drawing| (step, drawing)));
        }
    }
    for embed in folio_core::runtime::embed_pictures(db, build) {
        if let Some(StartSite::Step(step)) = embed.start {
            out.insert((step, embed.picture));
        }
    }
    out
}

/// The slides a deck shows of `made`, a slide per step of `steps` for each
/// part, part by part, each with its step. A step that something on a part
/// starts on (`starts`) has a slide of that part, which plays it, and so has
/// one whose speaker notes `noted` says are others than before.
pub(super) fn seen(
    made: Vec<DeckSlide>,
    steps: &[u32],
    starts: &HashSet<(u32, Location)>,
    noted: impl Fn(u32) -> bool,
    provenance: &[(Span, Location)],
) -> Vec<(DeckSlide, u32)> {
    let count = steps.len().max(1);
    let mut looks: Vec<Vec<Option<DeckSlide>>> = vec![Vec::new(); count];
    let mut started = BTreeSet::new();
    for (at, slide) in made.iter().enumerate() {
        let (part, n) = (at / count, at % count);
        looks[n].push(look(slide, part));
        let begins = steps.get(n).is_some_and(|step| {
            let drawings = slide.shapes.iter().map(|s| location_of(s, provenance));
            let pictures = slide.pictures.iter().map(|(picture, _)| {
                let id = picture.provenance.0 as usize;
                provenance.get(id).map(|(_, at)| *at)
            });
            let mut all = drawings.chain(pictures).flatten();
            all.any(|at| starts.contains(&(*step, at)))
        });
        if begins {
            started.insert((n as u32 + 1, part));
        }
    }
    let first = made.iter().take(count).zip(1..);
    let made_black: Vec<u32> = (first.filter(|(slide, _)| slide.black))
        .map(|(_, n)| n)
        .collect();
    let mut made: Vec<Option<DeckSlide>> = made.into_iter().map(Some).collect();
    let numbered = steps.iter().zip(1..);
    let noted = numbered.filter(|(step, _)| noted(**step)).map(|(_, n)| n);
    let black = made_black.into_iter().collect();
    let order = order(&looks, &started, &noted.collect(), &black).into_iter();
    order
        .filter_map(|(n, part)| {
            let slide = made.get_mut(part * count + n)?.take()?;
            Some((slide, steps.get(n).copied().unwrap_or(1)))
        })
        .collect()
}

/// The slides that a run of a slide's steps makes of one of the parts it is
/// split into, with clicks for its steps; none where it shows nothing.
pub(super) struct Part {
    pub slides: Vec<DeckSlide>,
    /// What the part shows as the run starts and as it ends ([`look`]).
    pub first: Option<DeckSlide>,
    /// See [`Self::first`].
    pub last: Option<DeckSlide>,
    /// Whether the run starts with other speaker notes than the one before.
    pub noted: bool,
}

impl Part {
    /// Whether it changes in its run, or plays a video in it.
    fn moves(&self) -> bool {
        let plays = |s: &DeckSlide| s.videos.iter().any(|v| v.begin.is_some());
        let mut slides = self.slides.iter();
        self.slides.len() > 1 || slides.any(|s| !s.animation.clicks.is_empty() || plays(s))
    }
}

/// The slides of runs of a slide's steps, each run its parts: a part that a
/// run leaves as the one before had it is not shown again.
pub(super) fn woven(mut runs: Vec<Vec<Part>>) -> Vec<DeckSlide> {
    // The looks a part takes, by the run that brings each.
    let mut looks: Vec<Vec<Option<usize>>> = Vec::new();
    // The parts a run changes with clicks, which only its own slides play.
    let mut moving = BTreeSet::new();
    let dark = |run: &[Part]| run.iter().any(|p| p.slides.iter().any(|s| s.black));
    // The last run that is no black slide.
    let mut lit: Option<usize> = None;
    for (n, run) in runs.iter().enumerate() {
        let mut own = Vec::new();
        for (at, part) in run.iter().enumerate() {
            if part.moves() {
                moving.insert((u32::try_from(n + 1).unwrap_or(u32::MAX), at));
            }
            let before = lit.and_then(|before| {
                let kept = !part.moves() && runs[before].get(at)?.last == part.first;
                looks[before].get(at).copied().flatten().filter(|_| kept)
            });
            own.push((!part.slides.is_empty()).then(|| before.unwrap_or(n)));
        }
        looks.push(own);
        if !dark(run) {
            lit = Some(n);
        }
    }
    let black = runs.iter().zip(1..).filter(|(run, _)| dark(run));
    let black = black.map(|(_, n)| n).collect();
    let noted = runs.iter().zip(1..);
    let noted = noted.filter(|(run, _)| run.iter().any(|part| part.noted));
    let noted = noted.map(|(_, n)| n).collect();
    let order = order(&looks, &moving, &noted, &black).into_iter();
    order
        .flat_map(|(run, part)| {
            let part = runs.get_mut(run).and_then(|run| run.get_mut(part));
            part.map(|part| std::mem::take(&mut part.slides))
                .unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use folio_ooxml::deck::{DeckRun, Paragraph, TextStyle};
    use folio_ooxml::provenance::ProvenanceId;

    use super::*;

    /// A slide of one run of text for each of `texts`, hidden where that says
    /// so.
    fn slide(texts: &[(&str, bool)]) -> DeckSlide {
        let runs = texts.iter().map(|(text, hidden)| DeckRun {
            text: (*text).to_owned(),
            style: TextStyle {
                hidden: *hidden,
                ..TextStyle::default()
            },
            provenance: ProvenanceId(0),
        });
        let mut slide = DeckSlide::new(0);
        slide.body = Some(TextBody {
            paragraphs: vec![Paragraph::new(runs.collect())],
            ..TextBody::default()
        });
        slide
    }

    fn still(text: &str) -> Part {
        let slide = slide(&[(text, false)]);
        Part {
            first: Some(plain(&slide)),
            last: Some(plain(&slide)),
            noted: false,
            slides: vec![slide],
        }
    }

    /// A part whose clicks take it from one text to another.
    fn moving(first: &str, last: &str) -> Part {
        let mut part = still(first);
        part.last = still(last).last;
        part.slides[0].animation.clicks.push(Vec::new());
        part
    }

    fn texts(slides: &[DeckSlide]) -> Vec<(&str, bool)> {
        let text = |s| -> &str {
            let s: &DeckSlide = s;
            let body = s.body.as_ref().expect("a body");
            &body.paragraphs[0].runs[0].text
        };
        let clicks = |s: &DeckSlide| !s.animation.clicks.is_empty();
        slides.iter().map(|s| (text(s), clicks(s))).collect()
    }

    #[test]
    fn a_space_between_hidden_texts_shows_nothing() {
        assert!(blank(&slide(&[
            ("One.", true),
            (" ", false),
            ("Two.", true)
        ])));
        assert!(!blank(&slide(&[("One.", true), (" two", false)])));
    }

    #[test]
    fn a_step_that_empties_the_part_on_screen_is_shown() {
        let none = BTreeSet::new();
        let looks = [vec![Some('a'), Some('b')], vec![Some('a'), None]];
        assert_eq!(
            order(&looks, &none, &BTreeSet::new(), &BTreeSet::new()),
            [(0, 0), (0, 1), (1, 0)]
        );
        // And once only.
        let looks = [&looks[..], &looks[1..]].concat();
        assert_eq!(
            order(&looks, &none, &BTreeSet::new(), &BTreeSet::new()),
            [(0, 0), (0, 1), (1, 0)]
        );
    }

    #[test]
    fn a_step_that_changes_nothing_has_no_slide() {
        let same = vec![Some('a'), Some('b')];
        let order = order(
            &[same.clone(), same],
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(order, [(0, 0), (0, 1)]);
    }

    #[test]
    fn a_step_with_notes_of_its_own_has_a_slide() {
        let same = vec![Some('a'), Some('b')];
        let noted = BTreeSet::from([2]);
        let looks = [same.clone(), same.clone(), same];
        let order = order(&looks, &BTreeSet::new(), &noted, &BTreeSet::new());
        assert_eq!(order, [(0, 0), (0, 1), (1, 1)]);
        let mut again = still("a");
        again.noted = true;
        let slides = woven(vec![vec![still("a")], vec![again]]);
        assert_eq!(texts(&slides), [("a", false), ("a", false)]);
    }

    #[test]
    fn a_part_that_leaves_with_a_click_is_there() {
        let mut leaves = moving("b", "");
        leaves.last = None;
        let slides = woven(vec![vec![still("a"), leaves]]);
        assert_eq!(texts(&slides), [("a", false), ("b", true)]);
    }

    #[test]
    fn the_clicks_of_a_part_are_played_in_their_own_run() {
        // The second run changes the first part alone.
        let runs = vec![
            vec![still("a"), moving("b", "c")],
            vec![still("A"), still("c")],
        ];
        let own = [("a", false), ("b", true), ("A", false)];
        assert_eq!(texts(&woven(runs)), own);
        // Clicks that end where they start.
        let runs = vec![
            vec![still("a"), still("b")],
            vec![still("A"), moving("b", "b")],
        ];
        let slides = woven(runs);
        assert_eq!(texts(&slides).last(), Some(&("b", true)));
    }

    #[test]
    fn a_part_no_run_changes_comes_once() {
        let runs = vec![vec![still("a"), still("b")], vec![still("A"), still("b")]];
        assert_eq!(
            texts(&woven(runs)),
            [("a", false), ("A", false), ("b", false)]
        );
    }
}
