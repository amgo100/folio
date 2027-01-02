//! The pages of a deck's steps ([`deck_steps`], SPEC §10.1, §10.4): each
//! slide once per step, from the build of that step, with frame pages for its
//! animations (§10.3) and sample pages for its live regions (§10.6).
//!
//! [`Deck`] knows how each slide is shown. A slide's steps are laid out first
//! ([`Step`]), from the step builds ([`StepBuilds`]), then the step its
//! animations start on is found ([`Deck::animation_starts`]), then its pages
//! are added to the deck's ([`DeckPages`]), and [`SlidePages`] tells which of
//! them are copies.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use ecow::{EcoVec, eco_format};
use folio_component::{Abs, Fragment, FragmentItem, Location, Point, Size, Value};
use folio_syntax::Span;

use super::{
    AfterPause, Page, Pages, PauseIndex, SINGLE_LETTER_STEPS, SlideLabel, StepHides, content_hash,
    page_hash, pages, placed_frames, report_fitted, slide_ranges, slide_starts, sub_run,
};
use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::layout::math::{LaidImage, shown_spans, state_items};
use crate::layout::{builtin, lines};
use crate::pipeline::slides::{Slide, Slides};
use crate::pipeline::step_styled;
use crate::pipeline::steps::Effect;
use crate::style::Styled;
use crate::text::text;

/// The pages of a deck's steps ([`deck_pages`](super::deck_pages)):
/// `Some(None)` for a build without slides, whose pages are its plain ones,
/// and `None` for one that could not be laid out, a step of it included.
#[salsa::tracked(returns(ref))]
pub(super) fn deck_steps(db: &dyn Db, build: Build<'_>) -> Option<Option<Pages>> {
    let plain = pages(db, build).as_ref()?;
    // The overflow check of live regions (SPEC §10.6), on the build of
    // the defaults.
    if !build.is_pass(db) {
        crate::live::check_overflow(db, build);
    }
    let Some(sequenced) = crate::pipeline::sequence(db, build).as_ref() else {
        return Some(None);
    };
    let Some(slides) = sequenced.slides.as_ref() else {
        return Some(None);
    };
    report_animation(db, &sequenced.styled, slides);
    let deck = Deck::new(db, build, plain, slides, &sequenced.styled);
    // The sample pages of each slide's live regions (SPEC §10.6).
    let samples: Vec<Vec<crate::live::SamplePage>> = slides
        .slides
        .iter()
        .map(|slide| crate::live::sample_pages(db, build, slide))
        .collect();
    if deck.is_plain() && samples.iter().all(Vec::is_empty) {
        return Some(Some(with_transitions(plain, slides, &deck.flat)));
    }

    let mut builds = StepBuilds::new(&deck, &sequenced.styled);
    let mut out = DeckPages::default();
    for (s, slide) in slides.slides.iter().enumerate() {
        // A slide's transition plays on its first page (SPEC §10.4), but
        // not on a flattened slide's, which is meant for paper.
        if let Some(transition) = slide.transition.as_ref().filter(|_| !deck.flat[s]) {
            out.transitions.push((out.pages.len(), transition.clone()));
        }
        if !deck.flat[s] {
            report_steps(db, slide);
        }
        let mut steps = Vec::new();
        for (key, at) in deck.steps_of(s) {
            steps.push(builds.step(&deck, s, key, at)?);
        }
        // The plain build's animations, which show every primitive any step
        // shows.
        let all = deck.frames(s, 0);
        let starts = deck.animation_starts(s, &steps);
        let mut set = SlidePages::new(&deck, s, &out);
        for step in &steps {
            set.go_on();
            if slide.is_black(step.at) && !deck.flat[s] {
                out.add_black(&deck, &mut set, step.at);
                continue;
            }
            if step.range.is_empty() {
                out.add_blank(&deck, &mut set, step.at);
                continue;
            }
            let shown = StepShown {
                step,
                framed: deck.framed(s, step.key, &all),
                starts: &starts,
            };
            let step_pages = out.add_step(&shown, &mut set);
            out.add_frames(&shown, &step_pages, &mut set);
        }
        out.mark_copies(&set);
        for sample in &samples[s] {
            out.add_sample(&deck, s, sample)?;
        }
    }
    if out.pages.is_empty() && deck.flat.contains(&true) {
        // Every slide is black, and a file has a page.
        let mut set = SlidePages::new(&deck, 0, &out);
        out.add_black(&deck, &mut set, 1);
    }
    if out.pages.is_empty() {
        return Some(Some(with_transitions(plain, slides, &deck.flat)));
    }
    // Every slide has a page, a blank one where it lays nothing out, so no
    // two slides start on the same page.
    Some(Some(Pages {
        pages: out.pages,
        hashes: out.hashes,
        labels: out.labels,
        transitions: out.transitions,
        ..plain.clone()
    }))
}

/// A deck, and how each of its slides is shown.
struct Deck<'db> {
    db: &'db dyn Db,
    build: Build<'db>,
    /// The pages of the build itself, and those each slide takes of them.
    plain: &'db Pages,
    ranges: Vec<Range<usize>>,
    slides: &'db Slides,
    /// The slides whose `animation` is `flatten`, which are shown at their
    /// last step alone.
    flat: Vec<bool>,
    /// The slides that show an animation with sampled frames, which PDF
    /// shows on frame pages (SPEC §10.3); a flattened slide shows its final
    /// state.
    animated: Vec<bool>,
    /// The slides of one step with no step controls and no `:step` rule on
    /// them: they are their plain pages, flattened or not.
    plain_slides: Vec<bool>,
}

impl<'db> Deck<'db> {
    fn new(
        db: &'db dyn Db,
        build: Build<'db>,
        plain: &'db Pages,
        slides: &'db Slides,
        styled: &Styled,
    ) -> Self {
        let flat = slides.flattened(styled);
        let ranges = slide_ranges(plain, slides);
        let animated: Vec<bool> = framed_slides(db, build, plain, &ranges)
            .into_iter()
            .zip(&flat)
            .map(|(animated, &flat)| animated && !flat)
            .collect();
        let styles = crate::pipeline::step_styles(db, build).as_ref();
        let restyled = |s: usize| {
            let steps = styles.and_then(|styles| styles.slides.get(s));
            steps.is_some_and(|steps| steps.steps.iter().any(|step| !step.restyled.is_empty()))
        };
        let plain_slides = slides
            .slides
            .iter()
            .enumerate()
            .map(|(s, slide)| {
                slide.steps == 1
                    && slide.controls.is_empty()
                    && !slide.is_black(1)
                    && !animated[s]
                    && !restyled(s)
            })
            .collect();
        Self {
            db,
            build,
            plain,
            ranges,
            slides,
            flat,
            animated,
            plain_slides,
        }
    }

    /// Whether its pages are those of the build itself, but for the samples
    /// of its live regions.
    fn is_plain(&self) -> bool {
        !self.animated.contains(&true)
            && (self.slides.slides.iter().enumerate()).all(|(s, slide)| {
                self.plain_slides[s] || (slide.steps == 1 && !self.flat[s] && !slide.is_black(1))
            })
    }

    /// The steps slide `s` is shown at, each with the key of its build
    /// ([`Self::build_of`]).
    fn steps_of(&self, s: usize) -> Vec<(u32, u32)> {
        let steps = self.slides.slides[s].steps;
        if self.plain_slides[s] {
            vec![(0, 1)]
        } else if self.flat[s] {
            // One that is all black has no page.
            let step = self.slides.slides[s].flat_step();
            step.map(|step| (crate::db::HANDOUT, step))
                .into_iter()
                .collect()
        } else {
            (1..=steps).map(|k| (k, k)).collect()
        }
    }

    /// The build of a step by its key: 0 is the plain build.
    fn build_of(&self, key: u32) -> Build<'db> {
        match key {
            0 => self.build,
            _ => self.build.base(self.db).with_step(self.db, key),
        }
    }

    /// The animations with frames that the build with key `key` lays out,
    /// none where slide `s` shows none.
    fn frames(&self, s: usize, key: u32) -> HashMap<Location, &'db LaidImage> {
        match self.animated[s] {
            true => placed_frames(self.db, self.build_of(key)).collect(),
            false => HashMap::new(),
        }
    }

    /// Those of a step of the slide, each with the primitives it shows on
    /// some step (`all`, the plain build's) but not on this one.
    fn framed(
        &self,
        s: usize,
        key: u32,
        all: &HashMap<Location, &LaidImage>,
    ) -> HashMap<Location, Framed<'db>> {
        let frame = |(location, laid): (Location, &'db LaidImage)| {
            let mut left_out = HashSet::new();
            let every = all.get(&location).and_then(|all| all.drawing.as_ref());
            if let (Some(every), Some(here)) = (every, laid.drawing.as_ref()) {
                shown_spans(every, &mut left_out);
                let mut shown = HashSet::new();
                shown_spans(here, &mut shown);
                left_out.retain(|span| !shown.contains(span));
            }
            (location, Framed { laid, left_out })
        };
        self.frames(s, key).into_iter().map(frame).collect()
    }

    /// The step each animation of slide `s` starts on: the first of `steps`
    /// that shows it from the step its `start` names, the first for any other
    /// start. One that no such step shows is left out: it has no frames and
    /// shows its final state.
    fn animation_starts(&self, s: usize, steps: &[Step<'db>]) -> HashMap<Location, u32> {
        if !self.animated[s] {
            return HashMap::new();
        }
        let named = named_starts(self.db, self.build);
        let mut starts: HashMap<Location, u32> = HashMap::new();
        for step in steps {
            let framed = self.frames(s, step.key);
            if framed.is_empty() || self.slides.slides[s].is_black(step.at) {
                continue;
            }
            for page in &step.pages.pages[step.range.clone()] {
                let mut shows = HashSet::new();
                groups_of(&step.hides.left(&page.fragment), &framed, &mut shows);
                for location in shows {
                    if step.at >= named.get(&location).copied().unwrap_or(1) {
                        let start = starts.entry(location).or_insert(step.at);
                        *start = (*start).min(step.at);
                    }
                }
            }
        }
        starts
    }
}

/// The step builds a deck's slides are taken from, by their key
/// ([`Deck::build_of`]).
struct StepBuilds<'db> {
    laid: HashMap<u32, LaidBuild<'db>>,
    pauses: HashMap<u32, PauseIndex<'db>>,
}

/// A step build laid out: its pages, those each slide takes, and its tree.
struct LaidBuild<'db> {
    pages: &'db Pages,
    ranges: Vec<Range<usize>>,
    tree: &'db Styled,
}

impl<'db> StepBuilds<'db> {
    /// With the plain build of `deck`, whose tree is `tree`.
    fn new(deck: &Deck<'db>, tree: &'db Styled) -> Self {
        let plain = LaidBuild {
            pages: deck.plain,
            ranges: deck.ranges.clone(),
            tree,
        };
        Self {
            laid: HashMap::from([(0, plain)]),
            pauses: HashMap::new(),
        }
    }

    /// Slide `s` at step `at`, from the build with key `key`; `None` where
    /// that could not be laid out.
    fn step(&mut self, deck: &Deck<'db>, s: usize, key: u32, at: u32) -> Option<Step<'db>> {
        let db = deck.db;
        let laid = match self.laid.entry(key) {
            Entry::Occupied(laid) => laid.into_mut(),
            Entry::Vacant(entry) => {
                let (pages, tree) = lay_out(db, deck.build_of(key))?;
                entry.insert(LaidBuild {
                    pages,
                    ranges: slide_ranges(pages, deck.slides),
                    tree,
                })
            }
        };
        let slide = &deck.slides.slides[s];
        let range = laid.ranges[s].clone();
        let pauses = &slide.state(at).pauses;
        let after_pause = if pauses.is_empty() || range.is_empty() {
            AfterPause::new()
        } else {
            self.pauses
                .entry(key)
                .or_insert_with(|| PauseIndex::new(db, deck.build_of(key)))
                .after(pauses)
        };
        Some(Step {
            key,
            at,
            pages: laid.pages,
            range,
            hides: StepHides {
                hidden: crate::pipeline::steps::hidden(slide, at, &laid.tree.root),
                after_pause,
            },
        })
    }
}

/// The pages and the tree of a step's or a sample's build, with the images it
/// makes smaller reported.
fn lay_out<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<(&'db Pages, &'db Styled)> {
    let pages = pages(db, build).as_ref()?;
    if let Some(lines) = lines(db, build) {
        report_fitted(db, &lines.maths, pages);
    }
    Some((pages, step_styled(db, build)?))
}

/// A slide at one of its steps.
struct Step<'db> {
    /// The key of its build.
    key: u32,
    /// The step, counted from 1.
    at: u32,
    /// The pages of its build, and those the slide takes of them: none where
    /// the step lays nothing of it out.
    pages: &'db Pages,
    range: Range<usize>,
    hides: StepHides,
}

/// A step with the animations it shows.
struct StepShown<'s, 'db> {
    step: &'s Step<'db>,
    /// The animations with frames that the step's build lays out.
    framed: HashMap<Location, Framed<'db>>,
    /// The step each animation of the slide starts on.
    starts: &'s HashMap<Location, u32>,
}

/// A page of a step as laid out, before the step hides anything, with the
/// animations it shows.
type StepPage<'db> = (&'db Page, HashSet<Location>);

impl StepShown<'_, '_> {
    /// `page`, one of the step's, with the animations of `states` showing the
    /// states given, with what the step hides left out, of the states too.
    fn page(&self, page: &Page, states: &HashMap<Location, usize>) -> Page {
        let mut page = page.clone();
        if !states.is_empty() {
            page.fragment = with_states(&page.fragment, &self.framed, states);
        }
        page.fragment = self.step.hides.left(&page.fragment);
        page
    }

    /// Whether the animation's frames follow this step.
    fn runs(&self, location: &Location) -> bool {
        self.starts.get(location) == Some(&self.step.at)
    }

    /// How many frames the animation has.
    fn frames_of(&self, location: &Location) -> u32 {
        u32::try_from(self.framed[location].laid.states.len()).unwrap_or(u32::MAX)
    }

    /// The state each animation of `shows` shows on the step's own page, by
    /// its index: up to its start, the one at `from`, and else its final
    /// state, which is left out.
    fn states(&self, shows: &HashSet<Location>) -> HashMap<Location, usize> {
        shows
            .iter()
            .filter(|location| {
                (self.starts.get(*location)).is_some_and(|&start| self.step.at <= start)
            })
            .map(|location| (*location, 0))
            .collect()
    }

    /// The same on frame page `k` of `m`: an animation of `n` frames that
    /// runs shows frame ⌈k · n / m⌉, its last the final state; the others the
    /// state at `from` up to their start and their final state after it.
    fn states_at(&self, shows: &HashSet<Location>, k: u32, m: u32) -> HashMap<Location, usize> {
        shows
            .iter()
            .filter_map(|location| {
                if self.runs(location) {
                    let n = self.frames_of(location);
                    // From 1 to n.
                    let frame = (u64::from(k) * u64::from(n)).div_ceil(u64::from(m));
                    let frame = usize::try_from(frame).unwrap_or(usize::MAX);
                    (frame < n as usize).then_some((*location, frame))
                } else {
                    (self.starts.get(location))
                        .is_some_and(|&start| self.step.at < start)
                        .then_some((*location, 0))
                }
            })
            .collect()
    }
}

/// The pages of one slide among the deck's.
struct SlidePages {
    /// The slide, by its index, and how many steps it has.
    slide: usize,
    steps: u32,
    flat: bool,
    /// The index of its first page.
    first: usize,
    /// Where each of its pages stands among its steps and frame pages: the
    /// pages of a step, and those of each of its frames, share a place; later
    /// places count up.
    places: Vec<u32>,
    /// The place of the pages added next.
    place: u32,
    /// Its pages, by their index in the deck, that are not blank pages of a
    /// step that lays nothing out, which are marked as copies where they
    /// stand.
    shown: Vec<usize>,
}

impl SlidePages {
    /// Those of slide `s`, which start after the pages of `out`.
    fn new(deck: &Deck<'_>, s: usize, out: &DeckPages) -> Self {
        Self {
            slide: s,
            steps: deck.slides.slides[s].steps,
            flat: deck.flat[s],
            first: out.pages.len(),
            places: Vec::new(),
            place: 0,
            shown: Vec::new(),
        }
    }

    /// Goes on with the pages of the next step or frame.
    fn go_on(&mut self) {
        self.place += 1;
    }

    /// Whether a later step shows the slide again after step `at`.
    fn copies(&self, at: u32) -> bool {
        !self.flat && at < self.steps
    }

    /// The label of a page of step `at`, or of a frame after it.
    fn label(&self, at: u32, frame: Option<u32>) -> SlideLabel {
        SlideLabel {
            slide: slide_number(self.slide),
            step: (!self.flat && self.steps > 1).then_some(at),
            sample: None,
            frame,
        }
    }
}

fn slide_number(s: usize) -> u32 {
    u32::try_from(s + 1).unwrap_or(u32::MAX)
}

/// The pages of a deck's steps, slide by slide.
#[derive(Default)]
struct DeckPages {
    pages: EcoVec<Page>,
    hashes: EcoVec<u64>,
    labels: EcoVec<SlideLabel>,
    transitions: EcoVec<(usize, Effect)>,
}

impl DeckPages {
    fn push(&mut self, page: Page, hash: u64, label: SlideLabel) {
        self.hashes.push(hash);
        self.pages.push(page);
        self.labels.push(label);
    }

    /// Adds a page of the slide's that shows something of it.
    fn push_shown(&mut self, page: Page, hash: u64, label: SlideLabel, set: &mut SlidePages) {
        set.shown.push(self.pages.len());
        set.places.push(set.place);
        self.push(page, hash, label);
    }

    /// Adds the page of step `at`, which lays nothing of the slide out: a
    /// blank page of its master, as the plain build places it.
    fn add_blank(&mut self, deck: &Deck<'_>, set: &mut SlidePages, at: u32) {
        let first = deck.ranges[set.slide].start;
        let mut page = (deck.plain.pages.get(first))
            .map_or_else(|| Page::empty(deck.plain.master), Page::emptied);
        if set.copies(at) {
            for (_, item) in page.fragment.items.make_mut() {
                if let FragmentItem::Group(group) = item {
                    group.artifact = true;
                }
            }
        }
        set.places.push(set.place);
        let hash = shown_hash(&page);
        self.push(page, hash, set.label(at, None));
    }

    /// Adds the page of a black step (`#blackout`, SPEC §10.1).
    fn add_black(&mut self, deck: &Deck<'_>, set: &mut SlidePages, at: u32) {
        let page = Page::black(deck.plain, deck.ranges[set.slide].start);
        set.places.push(set.place);
        let hash = shown_hash(&page);
        self.push(page, hash, set.label(at, None));
    }

    /// Adds the pages of a step, and gives them as they were laid out.
    fn add_step<'db>(
        &mut self,
        shown: &StepShown<'_, 'db>,
        set: &mut SlidePages,
    ) -> Vec<StepPage<'db>> {
        let step = shown.step;
        let mut step_pages = Vec::new();
        for i in step.range.clone() {
            let laid = &step.pages.pages[i];
            let mut page = shown.page(laid, &HashMap::new());
            let mut shows = HashSet::new();
            if !shown.framed.is_empty() {
                groups_of(&page.fragment, &shown.framed, &mut shows);
            }
            let states = shown.states(&shows);
            if !states.is_empty() {
                page = shown.page(laid, &states);
            }
            let as_laid = step.hides.is_empty() && !set.copies(step.at) && states.is_empty();
            let hash = match as_laid {
                true => step.pages.hashes[i],
                false => shown_hash(&page),
            };
            self.push_shown(page, hash, set.label(step.at, None), set);
            step_pages.push((laid, shows));
        }
        step_pages
    }

    /// Adds the frame pages of the animations that start on a step, whose
    /// pages are `step_pages`: as many as the most frames among them.
    fn add_frames(
        &mut self,
        shown: &StepShown<'_, '_>,
        step_pages: &[StepPage<'_>],
        set: &mut SlidePages,
    ) {
        let running = step_pages
            .iter()
            .flat_map(|(_, shows)| shows.iter().filter(|l| shown.runs(l)));
        let m = running.map(|l| shown.frames_of(l)).max().unwrap_or(0);
        for k in 1..=m {
            set.go_on();
            for (laid, shows) in step_pages {
                if !shows.iter().any(|l| shown.runs(l)) {
                    continue;
                }
                let page = shown.page(laid, &shown.states_at(shows, k, m));
                let hash = shown_hash(&page);
                self.push_shown(page, hash, set.label(shown.step.at, Some(k)), set);
            }
        }
    }

    /// Marks the slide's copies: every page before its last place, a step
    /// page before its last step, or a frame page before the last frame of a
    /// run that follows the last step. A copy's content is an artifact where
    /// a later step page of the slide shows it again; what it shows for the
    /// last time, such as `#only` content of the earlier steps, stays tagged
    /// there, so the structure holds every element of the slide (SPEC §11.1,
    /// #913).
    fn mark_copies(&mut self, set: &SlidePages) {
        let last = set.places.last().copied().unwrap_or(0);
        // By their index among the slide's pages.
        let copies: Vec<usize> = set
            .shown
            .iter()
            .map(|i| i - set.first)
            .filter(|&j| !set.flat && set.places[j] < last)
            .collect();
        if copies.is_empty() {
            return;
        }
        let shown: Vec<HashSet<Location>> = self.pages[set.first..]
            .iter()
            .map(|page| {
                let mut found = HashSet::new();
                shown_locations(&page.fragment, Location::DETACHED, &mut found);
                found
            })
            .collect();
        let later = shown_later(&set.places, &shown);
        for j in copies {
            let after = &later[&set.places[j]];
            let keep: HashSet<Location> = shown[j].difference(after).copied().collect();
            let page = &mut self.pages.make_mut()[set.first + j];
            page.fragment = mark_copy(&page.fragment, &keep, Location::DETACHED)
                .unwrap_or_else(|| artifact_copy(&page.fragment));
            self.hashes.make_mut()[set.first + j] = shown_hash(page);
        }
    }

    /// Adds a sample page of slide `s`: the slide from the build of its
    /// sample, at the step its region is last visible on. `None` where that
    /// could not be laid out.
    fn add_sample(
        &mut self,
        deck: &Deck<'_>,
        s: usize,
        sample: &crate::live::SamplePage,
    ) -> Option<()> {
        let db = deck.db;
        let sampled = deck.build.base(db).with_sample(db, sample.sample);
        let build = match sample.step {
            Some(step) => sampled.with_step(db, step),
            None => sampled,
        };
        let (pages, _) = lay_out(db, build)?;
        let hides = match sample.step {
            Some(step) => StepHides::new(db, build, &deck.slides.slides[s], step, true)?,
            None => StepHides::default(),
        };
        for i in slide_ranges(pages, deck.slides)[s].clone() {
            let mut page = pages.pages[i].clone();
            page.fragment = hides.left(&page.fragment);
            let label = SlideLabel {
                slide: slide_number(s),
                step: None,
                sample: Some(sample.sample),
                frame: None,
            };
            let hash = shown_hash(&page);
            self.push(page, hash, label);
        }
        Some(())
    }
}

/// The hash of what a page shows ([`Pages::hashes`]).
fn shown_hash(page: &Page) -> u64 {
    page_hash(content_hash(&page.fragment), &page.master)
}

/// What the pages after each place show, by the place, of a slide whose pages
/// stand at `places` and show `shown`: gathered from the last back.
fn shown_later(places: &[u32], shown: &[HashSet<Location>]) -> HashMap<u32, HashSet<Location>> {
    let mut later = HashMap::new();
    let mut seen: HashSet<Location> = HashSet::new();
    let mut end = places.len();
    // The pages of a place stand together.
    while let Some(&place) = places[..end].last() {
        let start = places[..end].partition_point(|p| *p < place);
        later.insert(place, seen.clone());
        seen.extend(shown[start..end].iter().flatten().copied());
        end = start;
    }
    later
}

/// Warns at a slide with more steps than letters label its pages with.
fn report_steps(db: &dyn Db, slide: &Slide) {
    if slide.steps > SINGLE_LETTER_STEPS {
        diag::report(
            db,
            Diagnostic::warning(
                slide.span,
                eco_format!(
                    "this slide has {} steps, so its pages are labelled on past `z`, \
                     with `aa`, `ab` …",
                    slide.steps
                ),
            )
            .with_hint("split the slide in two, or reveal several items on one step"),
        );
    }
}

/// The step that each animation with sampled frames names in its `start`
/// (`on-step(n)`, SPEC §10.3), by the location of the drawing that shows
/// its final state.
fn named_starts(db: &dyn Db, build: Build<'_>) -> HashMap<Location, u32> {
    let Some(text) = text(db, build).as_ref() else {
        return HashMap::new();
    };
    text.paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.objects)
        .filter_map(|object| {
            let drawing = object.drawing.as_ref()?;
            let start = drawing.start.filter(|_| !drawing.states.is_empty())?;
            Some((object.location, start))
        })
        .collect()
}

/// Whether each slide of a deck shows an animation with sampled frames
/// (SPEC §10.3) on its plain pages, `plain`: only on the step pages of PDF.
fn framed_slides(
    db: &dyn Db,
    build: Build<'_>,
    plain: &Pages,
    ranges: &[Range<usize>],
) -> Vec<bool> {
    let none = vec![false; ranges.len()];
    if build.target(db) != folio_component::Target::Pdf {
        return none;
    }
    let Some(lines) = lines(db, build).as_ref() else {
        return none;
    };
    let framed: HashMap<Location, &LaidImage> = lines.maths.frames().collect();
    if framed.is_empty() {
        return none;
    }
    ranges
        .iter()
        .map(|range| {
            plain.pages[range.clone()].iter().any(|page| {
                let mut found = HashSet::new();
                groups_of(&page.fragment, &framed, &mut found);
                !found.is_empty()
            })
        })
        .collect()
}

/// The drawing of an animation with sampled frames on a step: as the step's
/// build lays it out, and the sources of the primitives it shows on some
/// step but not this one, which its sampled states leave out too.
struct Framed<'a> {
    laid: &'a LaidImage,
    left_out: HashSet<Span>,
}

/// The animations of `framed` whose drawings `fragment` shows: the boxes of
/// those drawings it holds, by their locations.
fn groups_of<V>(fragment: &Fragment, framed: &HashMap<Location, V>, out: &mut HashSet<Location>) {
    for (_, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            if framed.contains_key(&group.location()) {
                out.insert(group.location());
            } else {
                groups_of(group, framed, out);
            }
        }
    }
}

/// `fragment` with the drawing of each animation in `states` showing the
/// sampled state given, by its index among [`LaidFrames::states`]
/// (SPEC §10.3): the drawing's box drawing that state, in the same place,
/// as an artifact, since the structure holds the drawing once, where it
/// shows its final state.
fn with_states(
    fragment: &Fragment,
    framed: &HashMap<Location, Framed<'_>>,
    states: &HashMap<Location, usize>,
) -> Fragment {
    let mut out = fragment.clone();
    for (_, item) in out.items.make_mut() {
        let FragmentItem::Group(group) = item else {
            continue;
        };
        let location = group.location();
        let state = states.get(&location).and_then(|&index| {
            let framed = framed.get(&location)?;
            let laid = framed.laid;
            Some((
                laid.metrics.ascent,
                laid.states.get(index)?,
                &framed.left_out,
            ))
        });
        match state {
            Some((ascent, items, left_out)) => {
                group.artifact = true;
                group.items = state_items(items, left_out)
                    .iter()
                    .map(|(pos, item)| (Point::new(pos.x, ascent + pos.y), item.clone()))
                    .collect();
            }
            None => *group = with_states(group, framed, states),
        }
    }
    out
}

/// `pages`, the plain pages of a deck, with the transition of each slide
/// that has one on the slide's first page, unless the slide is flattened
/// (`flat`). Of slides that start on the same page, as an empty first
/// slide and the one after it do, the last's transition is the page's.
fn with_transitions(pages: &Pages, slides: &Slides, flat: &[bool]) -> Pages {
    let mut at: BTreeMap<usize, Effect> = BTreeMap::new();
    for (s, (slide, start)) in slides
        .slides
        .iter()
        .zip(slide_starts(pages, slides))
        .enumerate()
    {
        if let Some(start) = start
            && !flat[s]
        {
            match &slide.transition {
                Some(transition) => {
                    at.insert(start, transition.clone());
                }
                None => {
                    at.remove(&start);
                }
            }
        }
    }
    Pages {
        transitions: at.into_iter().collect(),
        ..pages.clone()
    }
}

/// Warns, once, at the first element other than the `doc` element and a
/// `#slide` whose `animation` is `flatten`: only those flatten slides
/// (SPEC §10.4).
fn report_animation(db: &dyn Db, styled: &Styled, slides: &Slides) {
    let whole: HashSet<Location> = slides.slides.iter().map(|slide| slide.start).collect();
    let props = &styled.properties;
    let found = styled.nodes().into_iter().skip(1).find(|node| {
        matches!(node.name, crate::style::NodeName::Element(_))
            && !whole.contains(&node.location)
            && matches!(
                node.style.value(props, builtin(props, "animation")),
                Some(Value::Keyword(k)) if k.as_str() == "flatten"
            )
    });
    if let Some(node) = found {
        diag::report(
            db,
            Diagnostic::warning(
                node.span,
                "`animation: flatten` has no effect here: it flattens a `#slide`, or every \
                 slide when set on `doc`",
            )
            .with_hint("to flatten every slide, write `doc { animation: flatten; }`"),
        );
    }
}

/// The element instances `fragment` shows: its boxes', its glyphs' and
/// its objects' and images'. `around` is the element it is in.
fn shown_locations(fragment: &Fragment, around: Location, out: &mut HashSet<Location>) {
    let own = match fragment.location() {
        Location::DETACHED => around,
        location => location,
    };
    if own != Location::DETACHED {
        out.insert(own);
    }
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => shown_locations(group, own, out),
            FragmentItem::Text(run) => {
                for i in 0..run.glyphs.len() {
                    let location = run.instance(i);
                    if location != Location::DETACHED {
                        out.insert(location);
                    }
                }
            }
            FragmentItem::Object(object) if object.location != Location::DETACHED => {
                out.insert(object.location);
            }
            FragmentItem::Image(image) if image.location != Location::DETACHED => {
                out.insert(image.location);
            }
            _ => {}
        }
    }
}

/// A copy page of a slide's step, all of whose content a later step shows
/// again: each of its boxes an artifact, and its glyphs, objects and images
/// outside any box each wrapped in an artifact box of their own (shapes are
/// artifacts already).
fn artifact_copy(fragment: &Fragment) -> Fragment {
    let mut out = fragment.clone();
    for (_, item) in out.items.make_mut() {
        match item {
            FragmentItem::Group(group) => group.artifact = true,
            FragmentItem::Text(_) | FragmentItem::Object(_) | FragmentItem::Image(_) => {
                let mut wrapper = Fragment::new(Size::zero());
                wrapper.push(Point::zero(), item.clone());
                wrapper.artifact = true;
                *item = FragmentItem::Group(wrapper);
            }
            _ => {}
        }
    }
    out
}

/// `fragment`, a copy page of a slide's step or part of one, with what
/// `keep` does not hold made an artifact: each box that holds none of
/// its instances, and the glyphs, objects and images of other instances,
/// each wrapped in a box of their own (shapes are artifacts already); or
/// `None` when it holds none, for the caller to make it an artifact
/// whole. `around` is the element it is in. One pass over the tree.
fn mark_copy(fragment: &Fragment, keep: &HashSet<Location>, around: Location) -> Option<Fragment> {
    let own = match fragment.location() {
        Location::DETACHED => around,
        location => location,
    };
    if own != Location::DETACHED && keep.contains(&own) {
        return Some(fragment.clone());
    }
    let wrap = |pos: Point, item: FragmentItem| {
        let mut wrapper = Fragment::new(Size::zero());
        wrapper.push(Point::zero(), item);
        wrapper.artifact = true;
        (pos, FragmentItem::Group(wrapper))
    };
    let kept_at = |location: Location| location != Location::DETACHED && keep.contains(&location);
    let mut holds = false;
    let mut items = EcoVec::new();
    for (pos, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => match mark_copy(group, keep, own) {
                Some(marked) => {
                    holds = true;
                    items.push((*pos, FragmentItem::Group(marked)));
                }
                None => {
                    let mut group = group.clone();
                    group.artifact = true;
                    items.push((*pos, FragmentItem::Group(group)));
                }
            },
            FragmentItem::Text(run) => {
                let kept = |i: usize| match run.instance(i) {
                    Location::DETACHED => false,
                    location => kept_at(location),
                };
                if !(0..run.glyphs.len()).any(kept) {
                    items.push(wrap(*pos, item.clone()));
                    continue;
                }
                holds = true;
                // The stretches of the run, each where it stood, those kept
                // tagged and the others artifacts.
                let mut x = Abs::zero();
                let mut start = 0;
                let mut start_x = Abs::zero();
                for i in 1..=run.glyphs.len() {
                    x += run.glyphs[i - 1].x_advance.at(run.size);
                    if i < run.glyphs.len() && kept(i) == kept(start) {
                        continue;
                    }
                    let part = FragmentItem::Text(sub_run(run, start, i));
                    let at = Point::new(pos.x + start_x, pos.y);
                    if kept(start) {
                        items.push((at, part));
                    } else {
                        items.push(wrap(at, part));
                    }
                    start = i;
                    start_x = x;
                }
            }
            FragmentItem::Object(object) => {
                if kept_at(object.location) {
                    holds = true;
                    items.push((*pos, item.clone()));
                } else {
                    items.push(wrap(*pos, item.clone()));
                }
            }
            FragmentItem::Image(image) => {
                if kept_at(image.location) {
                    holds = true;
                    items.push((*pos, item.clone()));
                } else {
                    items.push(wrap(*pos, item.clone()));
                }
            }
            _ => items.push((*pos, item.clone())),
        }
    }
    holds.then(|| {
        let mut out = fragment.clone();
        out.items = items;
        out
    })
}
