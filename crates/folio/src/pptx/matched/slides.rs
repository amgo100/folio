//! Fits the slides of a PDF-matching deck: each source slide's steps, seated
//! where layout has their content, fitted to their placeholders and joined
//! into the slides PowerPoint can animate.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::RangeInclusive;

use folio_component::Location;
use folio_core::layout::Lines;
use folio_core::pipeline::slides::Slide;
use folio_ooxml::deck::{Anchor, DeckSlide, Frame, TextBody};
use folio_ooxml::report::SplitReason;
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::super::cx::Cx;
use super::super::fit::{INSET_Y, Kept, fit, kept_rooms, lowered};
use super::super::measured::Measured;
use super::super::seat::{Lift, across};
use super::super::setup::Setup;
use super::super::{Unplayed, clock, columns, coverage, native, notes, parts, ruled, tall};
use super::draft::Draft;
use super::layout::LaidSlides;
use super::seated::{Bodies, RuledBoxes, Seated};
use super::texts::{TextOf, Texts, title_sizes, uneven};

/// The deck's slides that each slide of the build made, by its index, with
/// its number of steps.
type Groups = Vec<(usize, std::ops::Range<usize>, usize)>;

/// Fits the slides of a deck, one source slide after the other.
pub(super) struct Fitter<'f, 'a> {
    pub cx: &'f mut Cx<'a>,
    pub setup: &'f Setup<'a>,
    pub laid: &'f LaidSlides,
    pub texts: &'f Texts,
    pub dynamics: &'f Dynamics,
    /// The background of the deck's master.
    pub master_under: Rgb,
    /// What each slide taller than its page is laid out for.
    laid_for: &'f HashMap<usize, tall::LaidFor>,
    /// The texts that PowerPoint's own anchor would not set where layout does.
    pub uneven: HashSet<TextOf>,
    /// The size of the title on each of the deck's masters.
    pub title_sizes: Vec<Option<u32>>,
    /// The lines of the captions that stand under pictures in placeholders.
    pub caption_lines: Option<&'a Lines>,
    /// Those too long for their places, already reported.
    pub long_captions: HashSet<Location>,
    /// The grids written as shapes already warned of as too tall.
    pub overflowing: HashSet<Span>,
    /// The boxes behind text that is on another slide or page than they are.
    pub left_boxes: Vec<Location>,
    /// The slides whose text stands where layout aligns it, for the export
    /// report.
    fixed: Vec<&'f Slide>,
    out: Fitted,
}

/// What moves or changes on a deck's slides beside their steps.
pub(super) struct Dynamics {
    /// The drawings whose flipbook runs as split slides from its start.
    pub flipbooks: HashSet<Location>,
    /// The dynamic elements the deck is to play, by their slides (SPEC §10.5).
    pub playing: Vec<(usize, Location)>,
    /// Each with what its states restyle outside it.
    pub restyled: Vec<(Location, Location)>,
}

/// The slides of a deck, fitted.
#[derive(Default)]
pub(super) struct Fitted {
    pub slides: Vec<DeckSlide>,
    pub groups: Groups,
    /// What the step planner made of each slide's steps, for the animation
    /// coverage (#127).
    pub plannings: Vec<coverage::Recorded>,
    /// The steps each slide the planner joined shows, and each slide of a
    /// split one, by its index.
    pub shown: HashMap<usize, RangeInclusive<u32>>,
    pub unplayed: Unplayed,
}

/// The slides of a source slide's steps, fitted, before they are joined.
struct Steps {
    /// Where they start among the deck's.
    start: usize,
    /// Each one's number, and the areas its texts are in.
    numbers: Vec<u32>,
    areas: Vec<Vec<usize>>,
    /// How tall the columns of the texts in columns are.
    heights: columns::Heights,
    /// Whether its text's length split it.
    overflowed: bool,
}

/// The dynamic elements a slide plays, and what they restyle.
struct Playing {
    plays: HashSet<Location>,
    restyled: Vec<Location>,
}

/// What the planner takes of a slide's steps.
struct ToPlan {
    owners: Vec<Vec<Location>>,
    seated: Seated,
}

/// Fits the slides of a deck's drafts.
pub(super) fn fit_slides<'a>(
    cx: &mut Cx<'a>,
    setup: &Setup<'a>,
    drafts: Vec<Draft>,
    (laid, texts): (&LaidSlides, &Texts),
    laid_for: &HashMap<usize, tall::LaidFor>,
    dynamics: &Dynamics,
    master_under: Rgb,
) -> Fitted {
    let captioned = drafts.iter().any(|made| !made.captions.is_empty());
    let caption_lines = captioned.then(|| {
        let pass = super::super::flipbook::laid_pass(cx.db, cx.build);
        folio_core::layout::lines(cx.db, pass).as_ref()
    });
    let mut fitter = Fitter {
        uneven: uneven(setup, &drafts),
        title_sizes: title_sizes(setup),
        caption_lines: caption_lines.flatten(),
        long_captions: HashSet::new(),
        overflowing: HashSet::new(),
        left_boxes: Vec::new(),
        fixed: Vec::new(),
        out: Fitted::default(),
        cx,
        setup,
        laid,
        texts,
        dynamics,
        master_under,
        laid_for,
    };
    // The slides of one source slide's steps are fitted together.
    let mut drafts = drafts.into_iter().peekable();
    while let Some(first) = drafts.next() {
        let group = first.group;
        let rest = std::iter::from_fn(|| drafts.next_if(|d| d.group == group));
        let made: Vec<Draft> = std::iter::once(first).chain(rest).collect();
        fitter.slide(made);
    }
    fitter.report();
    fitter.out
}

/// Where the text of a template's placeholders stands in them.
fn template_anchor(setup: &Setup<'_>, slide: &DeckSlide, area: Option<usize>) -> Option<Anchor> {
    let (_, read) = setup.template.as_ref()?;
    let idx = match area {
        Some(n) => Some(slide.areas.get(n)?.placeholder.as_ref()?.idx),
        None => None,
    };
    read.anchor(read.layouts.get(slide.layout)?, idx)
}

impl<'f> Fitter<'f, '_> {
    /// Fits the slides of one source slide's steps, and joins those that
    /// PowerPoint can animate.
    fn slide(&mut self, made: Vec<Draft>) {
        let mut seated = self.seat(made);
        let bodies = self.lift_bodies(&mut seated);
        let own_title = self.set_title(&mut seated, &bodies);
        self.end_at_foot(&mut seated);
        let ruled = self.ruled_boxes(&seated);
        self.fit_areas(&mut seated, &ruled);
        self.hang_lists(&mut seated);
        if seated.placed_text || !seated.placed_areas.is_empty() {
            let source = self.setup.slides.slides.get(seated.group);
            self.fixed.extend(source);
        }
        let heights = self.share_columns(&mut seated);
        let start = self.out.slides.len();
        let slides = seated.slides.iter();
        let owners: Vec<Vec<Location>> = slides.map(|(_, owners, _)| owners.clone()).collect();
        let later = self.fit_bodies(&mut seated, &bodies, own_title, &ruled);
        self.leave_boxes(&mut seated, &ruled, start, &later);
        let steps = Steps {
            start,
            numbers: seated.steps.iter().map(|step| step.step).collect(),
            areas: (seated.parts.iter())
                .map(|parts| parts.iter().map(|part| part.area).collect())
                .collect(),
            heights,
            overflowed: self.out.slides.len() - start != owners.len(),
        };
        self.grow_columns(&steps, seated.body_frame);
        self.plan(&steps, ToPlan { owners, seated });
    }

    /// How tall the columns of the texts in columns are, whose boxes follow
    /// them (D-1902-1); the space above what starts each column goes with
    /// them.
    fn share_columns(&self, seated: &mut Seated) -> columns::Heights {
        let mut tops: HashMap<Option<usize>, columns::Tops> = HashMap::new();
        let heights = self.column_heights(seated, |area, text, owners, measured| {
            tops.entry(area).or_default().add(text, owners, measured);
        });
        // Not in a box that stays tall, whose first column holds them all.
        tops.retain(|area, _| heights.iter().all(|((_, of), h)| of != area || h.is_some()));
        for ((out, owners, _), parts) in seated.slides.iter_mut().zip(&seated.parts) {
            if let (Some(text), Some(tops)) = (&mut out.body, tops.get(&None)) {
                tops.space(text, owners);
            }
            for (text, part) in out.areas.iter_mut().zip(parts) {
                if let Some(tops) = tops.get(&Some(part.area)) {
                    tops.space(&mut text.body, &part.owners);
                }
            }
        }
        // With the spaces just given.
        self.column_heights(seated, |_, _, _, _| {})
    }

    /// Measures the columns of the texts in columns, and gives each of them
    /// to `read`.
    fn column_heights(
        &self,
        seated: &Seated,
        mut read: impl FnMut(Option<usize>, &TextBody, &[Location], Measured<'_>),
    ) -> columns::Heights {
        let mut heights = columns::Heights::new();
        let steps = seated.steps.iter().zip(&seated.parts);
        for ((out, owners, _), (step, parts)) in seated.slides.iter().zip(steps) {
            let measured = self.texts.measured_on((seated.group, step.step));
            let body = out.body.as_ref();
            let body = body.map(|b| (None, b, &**owners, &*step.laid));
            let areas = out.areas.iter().zip(parts);
            let areas =
                areas.map(|(text, part)| (Some(part.area), &text.body, &*part.owners, &*part.laid));
            for (area, text, owners, laid) in body.into_iter().chain(areas) {
                if text.grows {
                    let height = columns::tallest(text, owners, laid, measured, self.setup.scale);
                    heights.insert((step.step, area), height);
                    read(area, text, owners, measured);
                }
            }
        }
        heights
    }

    /// Fits the text of a slide's steps to its body, and adds their slides,
    /// or those they are split into, to the deck's; the blocks that later
    /// parts of a split slide hold.
    fn fit_bodies(
        &mut self,
        seated: &mut Seated,
        bodies: &Bodies,
        own_title: Option<Frame>,
        ruled: &RuledBoxes,
    ) -> HashSet<Location> {
        let (first, frame) = (seated.body_frame, bodies.frame);
        let source = self.setup.slides.slides.get(seated.group);
        // What the slides of a slide split by its text's length keep: its
        // title's place, and its body's below a title in the same area.
        let shared = source
            .and_then(|s| s.areas.as_deref())
            .zip(seated.title.shared)
            .is_some_and(|(areas, title)| areas.of(title) == areas.body());
        let text_alone = seated.text_alone();
        let keeps_body = shared || text_alone;
        // Below the title, not below shapes that take most of the room, which
        // the later slides do not have (#2082).
        let rest = match own_title.filter(|_| shared && !text_alone) {
            Some(title) => {
                let y = title.y + title.height - INSET_Y;
                let below = lowered(first, y - first.y);
                match 2 * frame.height < below.height {
                    true => below,
                    false => frame,
                }
            }
            None => frame,
        };
        let kept = Kept {
            title: own_title,
            body: keeps_body.then_some(rest),
            lines: ruled.lines(ruled.body),
            there: seated.lifts().contains(&Lift::There),
        };
        fit(
            self.cx.db,
            std::mem::take(&mut seated.slides),
            [frame, if keeps_body { rest } else { first }],
            kept,
            (seated.fitting, self.laid_for.get(&seated.group).copied()),
            seated.span,
            self.texts.measured(),
            &mut self.out.slides,
        )
    }

    /// Takes off a fitted slide the boxes behind text that is not where they
    /// are any more: the first part of a split slide keeps its boxes but for
    /// those of text that a `later` part holds, or that stand below where it
    /// starts.
    fn leave_boxes(
        &mut self,
        seated: &mut Seated,
        ruled: &RuledBoxes,
        start: usize,
        later: &HashSet<Location>,
    ) {
        let slides = &mut self.out.slides[start..];
        let closed = closed_areas(slides, ruled);
        if later.is_empty() && closed.is_empty() {
            return;
        }
        let cx = &mut *self.cx;
        let extents = &self.laid.extents;
        let at = |l: &Location| extents.get(l)?.first().copied();
        let from = later.iter().filter_map(at);
        let from = from.min_by_key(|(page, f)| (*page, f.y));
        // Whether a box goes with a later part.
        let gone = |location: &Location| {
            let holds = || {
                later.iter().any(|text| {
                    std::iter::successors(Some(text), |l| cx.parents.get(l)).any(|l| l == location)
                })
            };
            let below = || {
                let area = ruled.within.get(location).copied().or(ruled.body);
                let places = from.zip(at(location));
                area == ruled.body
                    && places.is_some_and(|((page, text), (on, own))| {
                        across(text, own) && (on, own.y) >= (page, text.y)
                    })
            };
            cx.matched.around.contains(location) && (holds() || below())
        };
        // Whether its ruled lines would stand under other text.
        let crossed = |location: &Location| {
            let area = ruled.boxes.get(location);
            area.is_some_and(|area| closed.contains(area))
        };
        let mut unlined: Vec<Location> = Vec::new();
        for (slide, placed) in slides.iter_mut().zip(&mut seated.placements) {
            let mut kept = Vec::new();
            let mut at = placed.behind.iter();
            slide.behind.retain_mut(|shape| {
                let at = at.next().copied().flatten();
                let crossed = at.filter(|at| crossed(at) && !gone(at));
                unlined.extend(crossed);
                // The rest of its box stays.
                if crossed.is_some() && !ruled::without_lines(shape) {
                    self.left_boxes.extend(crossed);
                    return false;
                }
                let of = at.filter(gone);
                self.left_boxes.extend(of);
                if of.is_none() {
                    kept.push(at);
                }
                of.is_none()
            });
            placed.behind = kept;
        }
        let boxes = &cx.matched.ruled_boxes;
        let ids = unlined.iter().filter_map(|l| boxes.get(l));
        cx.report.lines_cut.extend(ids.flatten().cloned());
    }

    /// Makes the boxes of texts in columns as tall as their columns, of one
    /// height on every step until the planner has said which share a slide.
    /// A slide split by its text's length holds other text than was measured,
    /// and its boxes stay as tall as they are.
    fn grow_columns(&mut self, steps: &Steps, body: Frame) {
        let setup = self.setup;
        let anchors = |slide: &DeckSlide, area| template_anchor(setup, slide, area);
        let slides = &mut self.out.slides[steps.start..];
        if steps.overflowed {
            for slide in slides {
                let areas = slide.areas.iter_mut().map(|area| &mut area.body);
                let texts = slide.body.iter_mut().chain(areas);
                texts.for_each(|text| text.grows = false);
            }
            return;
        }
        for (slide, areas) in slides.iter_mut().zip(&steps.areas) {
            columns::grow_all(slide, body, areas, &steps.heights, &anchors);
        }
    }

    /// Joins the steps that PowerPoint can show on one slide into one with a
    /// click build sequence (SPEC §10.4), where `slide-overflow` has not split
    /// them and they have no sample slides after them, which a sample's deck
    /// takes by its step (SPEC §10.6).
    fn plan(&mut self, steps: &Steps, made: ToPlan) {
        let group = made.seated.group;
        let source = self.setup.slides.slides.get(group);
        let playing = self.playing(group);
        let count = made.owners.len();
        if let Some(source) = source {
            self.blacken(steps, source);
        }
        let apart = self.split_steps(steps, count, source);
        // What the coverage says of the slide where the planner does not join
        // its steps (#127).
        let planning = match source {
            _ if steps.overflowed => coverage::Planning::Apart(SplitReason::Overflow, apart),
            _ if count < 2 => coverage::Planning::One,
            _ if self.sampled(source) => coverage::Planning::Apart(SplitReason::Samples, apart),
            Some(source) => {
                let planned = self.join(source, steps.start, made, &playing);
                coverage::Planning::Joined(planned)
            }
            None => coverage::Planning::Planned,
        };
        if !matches!(planning, coverage::Planning::Joined(_))
            && source.is_some_and(|s| !s.moments.is_empty())
        {
            // Its steps are slides of their own, which no clock spans.
            self.out.unplayed.plays.extend(&playing.plays);
        }
        self.settle_columns(steps);
        let last = source.map_or(1, Slide::last_step) as usize;
        let slides = steps.start..self.out.slides.len();
        self.out.groups.push((group, slides, last));
        self.out.plannings.push(coverage::Recorded {
            group,
            planning,
            samples: 0,
        });
    }

    /// Makes the slides of a slide's black steps black (SPEC §11.3): the
    /// first part's, where its text's length splits it.
    fn blacken(&mut self, steps: &Steps, source: &Slide) {
        let count = steps.numbers.len().max(1);
        for (n, slide) in self.out.slides[steps.start..].iter_mut().enumerate() {
            let step = steps.numbers.get(n % count).copied().unwrap_or(1);
            if source.is_black(step.max(1)) {
                let (layout, master) = (slide.layout, slide.master);
                *slide = match n < count {
                    true => DeckSlide::black(layout, master),
                    false => DeckSlide::new(layout),
                };
            }
        }
    }

    /// The dynamic elements that a slide plays, and what they restyle.
    fn playing(&self, group: usize) -> Playing {
        let plays = self.dynamics.playing.iter();
        let plays: HashSet<Location> = plays
            .filter(|(slide, _)| *slide == group)
            .map(|(_, at)| *at)
            .collect();
        let restyled = self.dynamics.restyled.iter();
        let restyled = restyled
            .filter(|(play, _)| plays.contains(play))
            .map(|(_, target)| *target)
            .collect();
        Playing { plays, restyled }
    }

    /// Whether a slide has sample slides, or is one of a sample's deck.
    fn sampled(&self, source: Option<&Slide>) -> bool {
        let (db, build) = (self.cx.db, self.cx.build);
        build.sample(db).is_some()
            || source.is_some_and(|s| !folio_core::live::sample_pages(db, build, s).is_empty())
    }

    /// Leaves each part of a slide split by its text's length a slide for the
    /// steps that show something new on it (D-2128-1); a sample's deck keeps
    /// them all, by whose place its slides are found. Gives the step that each
    /// slide after the first shows, where they are not joined.
    fn split_steps(&mut self, steps: &Steps, count: usize, source: Option<&Slide>) -> Vec<u32> {
        let (db, build) = (self.cx.db, self.cx.build);
        let out = &mut self.out;
        if !steps.overflowed {
            return steps.numbers.iter().skip(1).copied().collect();
        }
        if count < 2 || build.sample(db).is_some() {
            let numbers = steps.numbers.iter().cycle().map(|step| (*step).max(1));
            return numbers
                .take(out.slides.len() - steps.start)
                .skip(1)
                .collect();
        }
        let starts = parts::starts(db, build);
        let made = out.slides.split_off(steps.start);
        let noted = |step| {
            source.is_some_and(|slide| slide.is_black(step) || notes::changes_at(slide, step))
        };
        let log = &self.cx.log.provenance;
        let seen = parts::seen(made, &steps.numbers, &starts, noted, log);
        let apart = seen.iter().skip(1).map(|(_, step)| *step).collect();
        for (slide, step) in seen {
            out.shown.insert(out.slides.len(), step..=step);
            out.slides.push(slide);
        }
        apart
    }

    /// Joins the steps of a slide where the planner can.
    fn join(
        &mut self,
        source: &Slide,
        start: usize,
        made: ToPlan,
        playing: &Playing,
    ) -> native::Planned {
        let seated = made.seated;
        let slides = self.out.slides.drain(start..).zip(made.owners);
        let steps = seated.steps.into_iter().zip(seated.parts);
        let steps = steps.zip(seated.placements);
        let made = slides.zip(steps);
        let made = made.map(|((slide, owners), ((step, parts), placed))| native::Made {
            slide,
            title: step.title,
            pictures: step.pictured,
            owners,
            areas: parts.into_iter().map(|p| (p.area, p.owners)).collect(),
            placed,
            alerted: source.state(step.step).alerted,
            step: step.step,
        });
        let controls = native::Controls {
            controls: &source.controls,
            parents: &self.cx.parents,
            text: seated.text,
            flipbooks: &self.dynamics.flipbooks,
            restyled: &playing.restyled,
            copies: true,
        };
        let causes: Vec<_> = source.moments.iter().map(|m| m.cause).collect();
        let moments = native::Moments {
            causes: &causes,
            plays: &playing.plays,
        };
        let joined = native::join(made.collect(), &moments, &controls);
        let out = &mut self.out;
        for (slide, steps) in joined.slides {
            out.shown.insert(out.slides.len(), steps);
            out.slides.push(slide);
        }
        if let Some(last) = out.slides.last_mut() {
            if !joined.timed.is_empty() {
                last.timelines.push(clock::waiting(joined.timed));
            }
            for (on, clicks) in joined.clicked {
                // One that is not among the slide's shapes does not play
                // (`clock::apply`).
                let own = clock::index_of(last, on, &self.cx.log.provenance);
                let own = own.map(|own| clock::waiting_clicks(own, clicks));
                last.interactive.extend(own);
            }
        }
        self.note_unplayed(&joined.unplayed, playing);
        joined.planned
    }

    /// Notes what PowerPoint does not play of a joined slide: its `culprits`,
    /// and the backdrops a moment would draw another way.
    fn note_unplayed(&mut self, culprits: &[Option<Location>], playing: &Playing) {
        let (cx, unplayed) = (&*self.cx, &mut self.out.unplayed);
        for at in &cx.matched.redrawn {
            let targets = cx.related(*at, &playing.restyled);
            unplayed.targets.extend(targets);
        }
        for culprit in culprits {
            let targets = culprit.map(|at| cx.related(at, &playing.restyled));
            match targets.filter(|targets| !targets.is_empty()) {
                Some(targets) => unplayed.targets.extend(targets),
                // Whose change it is, nothing says: any of them.
                None if !playing.restyled.is_empty() => {
                    unplayed.targets.extend(&playing.restyled);
                }
                None => unplayed.plays.extend(&playing.plays),
            }
        }
    }

    /// Gives the texts in columns of each slide the height that the steps it
    /// shows need.
    fn settle_columns(&mut self, steps: &Steps) {
        if steps.overflowed {
            return;
        }
        let setup = self.setup;
        let anchors = |slide: &DeckSlide, area| template_anchor(setup, slide, area);
        let Fitted { slides, shown, .. } = &mut self.out;
        for (at, slide) in slides.iter_mut().enumerate().skip(steps.start) {
            let own = steps.numbers.get(at - steps.start);
            let own = own.map(|step| *step..=*step);
            let Some(of) = shown.get(&at).cloned().or(own) else {
                continue;
            };
            // Its areas are those of all its steps, in order.
            let areas = steps.numbers.iter().zip(&steps.areas);
            let areas = areas.filter(|(step, _)| of.contains(step));
            let areas: BTreeSet<usize> = areas.flat_map(|(_, a)| a).copied().collect();
            let areas: Vec<usize> = areas.into_iter().collect();
            columns::settle(slide, &areas, &steps.heights, of, &anchors);
        }
    }

    /// Notes for the export report what the slides leave out and where they
    /// fix their text.
    fn report(&mut self) {
        for location in std::mem::take(&mut self.left_boxes) {
            self.cx.leave_box(location);
        }
        for slide in std::mem::take(&mut self.fixed) {
            let at = self.cx.id(slide.span, slide.start);
            self.cx.report.direct.push(folio_ooxml::docx::Direct {
                property: "align-content".to_owned(),
                element: "slide".to_owned(),
                reason: folio_ooxml::report::DirectReason::FixedPlace,
                at,
            });
        }
    }
}

/// The areas whose text is too long for its placeholder even shrunk, and so
/// keeps no room, that ruled lines stand behind: it would stand across them.
fn closed_areas(slides: &[DeckSlide], ruled: &RuledBoxes) -> HashSet<Option<usize>> {
    let mut closed = HashSet::new();
    for (slide, before) in slides.iter().zip(&ruled.rooms) {
        for ((area, before), after) in before.iter().zip(kept_rooms(slide)) {
            let mut rooms = before.iter().zip(after);
            if rooms.any(|(before, after)| *before && !after) {
                closed.insert(*area);
            }
        }
    }
    closed.retain(|area| ruled.lines(*area));
    closed
}
