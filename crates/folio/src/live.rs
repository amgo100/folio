//! The live target (SPEC §11.4): a deck's slides as the live presenter
//! shows them, each step of each slide laid out through Folio's layout and
//! turned into display lists ([`folio_render::DisplayList`]).
//!
//! A step shows what PDF's step page of it shows (SPEC §10.4): what the
//! step leaves out is not laid out, what it hides keeps its space and is
//! not drawn, an `#alert` shows the state its emphasis leaves it in, and
//! `:step` rules restyle it. Each slide's steps are laid out once per
//! distinct layout ([`LiveSlide::layouts`]), so a step that only reveals
//! what the step before it laid out shares nothing it need not.
//!
//! The presenter keeps the current and the next slide laid out
//! ([`Presentation::prepare`]), so that the next step is on screen within
//! one frame (SPEC §14.1): moving to it draws display lists that exist.
//! The dynamic elements of the deck, placed where its slides are laid out,
//! and the pages painted for their views are [`Dynamics`] (#1303); its
//! live regions, rendered again as what they read changes, with only
//! their boxes repainted, are [`Regions`] (#136). The
//! presenter view shows each slide's speaker notes and the deck's
//! sections from the deck's [`Outline`]. A [`LiveSlide`] carries its
//! slide's [`Slide`], with its controls and transition, and says which
//! controls hold what each item of its display lists draws
//! ([`StepLayout::holders`]), so that a view can play the effects of each
//! step change (SPEC §10.2, #1302), which it is sent as [`SlideEffects`].

use std::collections::HashMap;
use std::sync::Arc;

use folio_component::{Fragment, FragmentItem, Location, Name, Point, Target};
use folio_core::style::TextPlace;
use folio_render::{Command, DisplayList};

use crate::{Failed, Page, Slide, Slides, World, stage};

mod animate;
mod dynamic;
mod effects;
mod notes;
mod package;
pub(crate) mod places;
mod region;
pub(crate) mod sent;

pub use self::animate::{Animated, Animations};
pub use self::dynamic::{Dynamic, Dynamics, plain_values};
pub use self::effects::SlideEffects;
pub use self::region::{LiveRegion, RegionRenderer, Regions, Rendering, compose};

/// One distinct layout of a slide: the pages it takes at a step, usually
/// one, and more for a slide taller than its body (SPEC §11.3).
#[derive(Debug, Clone)]
pub struct StepLayout {
    /// The display list of each page.
    pub lists: Vec<Arc<DisplayList>>,
    /// The pages, in the order of [`StepLayout::lists`].
    pub pages: Vec<Page>,
    /// For each page, the controls that hold what each item of its display
    /// list draws, item by item ([`Holders`]); empty where the slide has
    /// no controls.
    pub holders: Vec<Vec<Holders>>,
}

/// The step controls of a slide that hold what an item of a display list
/// draws (SPEC §10.1): the element the item is drawn for and the elements
/// around it that are controls, nearest first, as an index in
/// [`LiveSlide::chains`]. A view plays the effect of the nearest control
/// whose state a step changes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Holders {
    /// One chain for the whole item.
    Item(u32),
    /// A chain for each glyph of a glyph run whose glyphs come from
    /// elements that different controls hold, such as an inline
    /// `#uncover` in a paragraph.
    Glyphs(Vec<u32>),
}

/// A slide as the live target shows it: the layout of each of its steps.
#[derive(Debug, Clone)]
pub struct LiveSlide {
    /// The slide, counted from 0.
    pub index: usize,
    /// The slide as the Sequence stage made it: its steps, title, speaker
    /// notes and transition.
    pub slide: Slide,
    /// Its distinct layouts, in the order of the first step that shows
    /// each.
    pub layouts: Vec<StepLayout>,
    /// For each step, from the first, the index of its layout in
    /// [`LiveSlide::layouts`].
    pub steps: Vec<usize>,
    /// Where the presentation stops on the slide, in order (SPEC §11.4,
    /// D-2044-1): each a step, counted from 1, and the page of it on
    /// screen, counted from 0. Every step has one at least, and a step
    /// that fills a second page may have more; there is a place for every
    /// page as each step leaves it.
    pub places: Vec<(u32, usize)>,
    /// The chains of controls that [`StepLayout::holders`] name: each
    /// chain the indices in [`Slide::controls`] of the controls that hold
    /// an element, nearest first. The first chain is empty.
    pub chains: Vec<Vec<u32>>,
    /// For each step, from the first, and each page of it, a number for
    /// what the page shows of the slide: the same for pages that show the
    /// same. Empty for a slide that fits its page.
    looks: Vec<places::StepPages<usize>>,
}

impl LiveSlide {
    /// How many steps the slide has, at least 1.
    pub fn step_count(&self) -> u32 {
        u32::try_from(self.steps.len()).unwrap_or(u32::MAX).max(1)
    }

    /// The layout of step `step`, counted from 1 and clamped to the
    /// slide's steps.
    pub fn at(&self, step: u32) -> &StepLayout {
        let i = usize::try_from(step.max(1) - 1)
            .unwrap_or(usize::MAX)
            .min(self.steps.len() - 1);
        &self.layouts[self.steps[i]]
    }

    /// The slide's first place.
    pub fn first(&self) -> Position {
        self.settled(1, 0)
    }

    /// The slide's last place.
    pub fn last(&self) -> Position {
        self.settled(u32::MAX, usize::MAX)
    }

    /// The place of the slide that shows step `step` at its page `part`:
    /// where the slide does not stop at that page on that step, the step's
    /// last place before it, or else its first. The step is clamped to the
    /// slide's steps.
    pub fn settled(&self, step: u32, part: usize) -> Position {
        let (step, part) = places::settled(&self.places, step, part);
        Position {
            slide: self.index,
            step,
            part,
        }
    }

    /// The place of the slide that shows page `part` at step `step`, for a
    /// jump to a page that is on screen elsewhere, as an editor's: that
    /// page on the step where the slide stops there, else the last place
    /// before it, or the first after it, that shows the page as it stands
    /// at the step; for a page the slide has not, or that shows nothing, as
    /// [`LiveSlide::settled`].
    pub fn showing(&self, step: u32, part: usize) -> Position {
        let look = |step: u32| {
            let i = usize::try_from(step.checked_sub(1)?).ok()?;
            *self.looks.get(i)?.get(part)?
        };
        let same = |s: u32| s == step || look(s).is_some_and(|l| Some(l) == look(step));
        let shows = |&&(s, p): &&(u32, usize)| p == part && same(s);
        let mut before = self.places.iter().rev().filter(|(s, _)| *s <= step);
        let mut after = self.places.iter().filter(|(s, _)| *s > step);
        match before.find(shows).or_else(|| after.find(shows)) {
            Some(&(step, part)) => Position {
                slide: self.index,
                step,
                part,
            },
            None => self.settled(step, part),
        }
    }

    /// The place after `at` on the slide, or `None` after its last.
    fn after(&self, at: Position) -> Option<Position> {
        self.beside(at, 1)
    }

    /// The place before `at` on the slide, or `None` before its first.
    fn before(&self, at: Position) -> Option<Position> {
        self.beside(at, -1)
    }

    fn beside(&self, at: Position, by: isize) -> Option<Position> {
        let at = self.settled(at.step, at.part);
        let here = self.places.iter().position(|&p| p == (at.step, at.part))?;
        let &(step, part) = self.places.get(here.checked_add_signed(by)?)?;
        Some(Position { step, part, ..at })
    }
}

/// The places of a slide laid out ([`LiveSlide::places`]), and what each
/// page of its steps shows ([`LiveSlide::looks`]).
fn slide_places(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    (index, slide): (usize, &Slide),
    layouts: &[StepLayout],
    steps: &[usize],
) -> (Vec<(u32, usize)>, Vec<places::StepPages<usize>>) {
    let number = |s: usize| u32::try_from(s + 1).unwrap_or(u32::MAX);
    if layouts.iter().all(|layout| layout.lists.len() <= 1) {
        let places = (0..steps.len()).map(|s| (number(s), 0)).collect();
        return (places, Vec::new());
    }
    let sites: Vec<_> = folio_core::runtime::sites(db, build)
        .into_iter()
        .filter(|site| site.slide == index)
        .collect();
    let animations: Vec<_> = folio_core::runtime::animations(db, build)
        .into_iter()
        .filter(|animation| animation.slide == index && !animation.still)
        .collect();
    let regions: Vec<_> = folio_core::live::runtime_regions(db, build)
        .into_iter()
        .filter(|region| region.slide == index)
        .collect();
    // What may draw something later, even where it draws nothing yet.
    let live = |page: &Fragment| {
        regions
            .iter()
            .any(|region| region::find_box(page, region.location, Point::default()).is_some())
            || sites
                .iter()
                .any(|site| folio_core::runtime::area(page, site).is_some())
            || animations
                .iter()
                .any(|animation| folio_core::runtime::frame_area(page, animation).is_some())
    };
    // What each page shows of the slide, as it is drawn and as a state of
    // its elements may draw it.
    let looks = |page: &Page| {
        let drawn = |fragment: &Fragment| -> Vec<Command> {
            DisplayList::from_fragment(&page.without_master(fragment))
                .items
                .into_iter()
                .map(|item| item.command)
                .filter(|command| !matches!(command, Command::Box(_)))
                .collect()
        };
        let look = (drawn(&page.fragment), page.whole.as_ref().map(drawn));
        let shows = !look.0.is_empty()
            || look.1.as_ref().is_some_and(|w| !w.is_empty())
            || live(&page.fragment);
        shows.then_some(look)
    };
    // Each look once, by its number.
    let mut seen = Vec::new();
    let mut numbered = |page: &Page| {
        let look = looks(page)?;
        let known = seen.iter().position(|l| *l == look);
        Some(known.unwrap_or_else(|| {
            seen.push(look);
            seen.len() - 1
        }))
    };
    let looks: Vec<places::StepPages<usize>> = layouts
        .iter()
        .map(|layout| layout.pages.iter().map(&mut numbered).collect())
        .collect();
    let mut started = std::collections::BTreeSet::new();
    let mut start = |start: Option<&folio_core::runtime::StartSite>,
                     shows: &dyn Fn(&Page) -> bool| {
        let Some(&folio_core::runtime::StartSite::Step(n)) = start else {
            return;
        };
        // What starts while the slide is black is seen on the step after it.
        let Some(n) = (n..=slide.steps).find(|step| !slide.is_black(*step)) else {
            return;
        };
        let layout = usize::try_from(n)
            .ok()
            .and_then(|n| steps.get(n.checked_sub(1)?));
        let Some(layout) = layout else { return };
        if let Some(part) = layouts[*layout].pages.iter().position(shows) {
            started.insert((n, part));
        }
    };
    for site in &sites {
        start(site.start.as_ref(), &|page| {
            folio_core::runtime::area(&page.fragment, site).is_some()
        });
        for &step in &site.steps {
            start(Some(&folio_core::runtime::StartSite::Step(step)), &|page| {
                folio_core::runtime::area(&page.fragment, site).is_some()
            });
        }
    }
    for animation in &animations {
        start(Some(&animation.start), &|page| {
            folio_core::runtime::frame_area(&page.fragment, animation).is_some()
        });
    }
    let shown: Vec<places::StepPages<usize>> =
        steps.iter().map(|&layout| looks[layout].clone()).collect();
    let places = places::places_around(&shown, &started, &|step| slide.is_black(step));
    (places, shown)
}

/// Lays out every step of slide `slide` (counted from 0) of a variant of
/// the world's document for the live target, or `None` where the build has
/// no such slide or a step of it cannot be laid out. Steps whose display
/// lists are equal share one layout. Fails when an edit to the world
/// cancels it, or a query panics in a long-lived world ([`Failed`]).
///
/// Each step is laid out as a build of the deck at that step, as PDF's
/// step pages are, and the page cache serves the slides a step leaves as
/// they were (SPEC §10.4), so laying out the next slide after this one
/// costs only what its own steps change.
pub fn slide(
    world: &World,
    variant: Option<&Name>,
    slide: usize,
) -> Result<Option<LiveSlide>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), Target::Live, variant.cloned());
        live_slide(db, build, slide)
    })
}

/// [`slide`] on the database.
fn live_slide(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    index: usize,
) -> Option<LiveSlide> {
    let sequenced = folio_core::pipeline::sequence(db, build).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    let slide = slides.slides.get(index)?.clone();
    let stepped: Vec<Vec<Page>> = (1..=slide.steps.max(1))
        .map(|step| folio_core::layout::slide_step_pages(db, build, index, step))
        .collect::<Option<_>>()?;
    let mut layouts: Vec<StepLayout> = Vec::new();
    let mut steps = Vec::new();
    let mut holding = Holding::new(db, build, &slide);
    for mut pages in stepped.iter().cloned() {
        // A step that lays nothing out is a blank page of the slide's
        // master, as PDF's step page of it is.
        if pages.is_empty() {
            let lit = stepped.iter().zip(1..);
            let mut lit = lit.filter(|(_, step)| !slide.is_black(*step));
            let blank = match lit.find_map(|(pages, _)| pages.first()) {
                Some(page) => page.emptied(),
                None => {
                    let plain = folio_core::layout::pages(db, build).as_ref()?;
                    let first = plain.pages_of(&[slide.start])[0].unwrap_or(0);
                    plain
                        .pages
                        .get(first)
                        .map_or_else(|| Page::empty(plain.master), Page::emptied)
                }
            };
            pages.push(blank);
        }
        let lists: Vec<Arc<DisplayList>> = pages
            .iter()
            .map(|page| Arc::new(DisplayList::from_fragment(&page.fragment)))
            .collect();
        let at = match layouts.iter().position(|seen| {
            // Steps that look the same may differ in what a state shows.
            let whole = |pages: &[Page]| pages.iter().map(|p| p.whole.clone()).collect::<Vec<_>>();
            seen.lists == lists && whole(&seen.pages) == whole(&pages)
        }) {
            Some(at) => at,
            None => {
                let holders = pages
                    .iter()
                    .zip(&lists)
                    .map(|(page, list)| holding.page(&page.fragment, list.items.len()))
                    .collect();
                layouts.push(StepLayout {
                    lists,
                    pages,
                    holders,
                });
                layouts.len() - 1
            }
        };
        steps.push(at);
    }
    let chains = holding.chains;
    let (places, looks) = slide_places(db, build, (index, &slide), &layouts, &steps);
    Some(LiveSlide {
        index,
        slide,
        layouts,
        steps,
        places,
        chains,
        looks,
    })
}

/// Finds the controls that hold what the items of a slide's display lists
/// draw ([`Holders`]).
struct Holding<'a> {
    /// The slide's controls.
    controls: &'a [crate::StepControl],
    /// The parent of each element in the slide, in the build's selected
    /// tree, which the controls' locations are of; empty where the slide
    /// has no controls.
    parents: HashMap<Location, Location>,
    /// The chains found, the first empty.
    chains: Vec<Vec<u32>>,
    /// The index in `chains` of each chain found, and of each location's.
    known: HashMap<Vec<u32>, u32>,
    of: HashMap<Location, u32>,
}

impl<'a> Holding<'a> {
    fn new(
        db: &dyn folio_core::db::Db,
        build: folio_core::db::Build<'_>,
        slide: &'a Slide,
    ) -> Self {
        let parents = if slide.controls.is_empty() {
            HashMap::new()
        } else {
            // The controls stand in the slide, so the parents of the
            // elements in it are all a chain needs.
            folio_core::pipeline::selected_root(db, build)
                .and_then(|root| {
                    let wanted = std::collections::HashSet::from([slide.start]);
                    folio_core::mapping::elements_at(root, &wanted)
                        .first()
                        .map(|element| folio_core::mapping::parents_of(element))
                })
                .unwrap_or_default()
        };
        Self {
            controls: &slide.controls,
            parents,
            chains: vec![Vec::new()],
            known: HashMap::from([(Vec::new(), 0)]),
            of: HashMap::new(),
        }
    }

    /// The holders of each item of a page's display list, in the order in
    /// which [`DisplayList::from_fragment`] makes the items; none where the
    /// slide has no controls, or where the walk does not make as many
    /// items as the list has.
    fn page(&mut self, fragment: &Fragment, items: usize) -> Vec<Holders> {
        if self.controls.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(items);
        let outer = self.chain(fragment.location());
        self.walk(fragment, outer, &mut out);
        if out.len() != items {
            return Vec::new();
        }
        out
    }

    /// The holders of a fragment's items, as `from_fragment` walks them:
    /// an item drawn for no element the controls know takes the chain of
    /// the box around it (`outer`).
    fn walk(&mut self, fragment: &Fragment, outer: u32, out: &mut Vec<Holders>) {
        let own = |this: &mut Self, location: Location| match this.chain(location) {
            0 => outer,
            chain => chain,
        };
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(inner) => {
                    let chain = own(self, inner.location());
                    out.push(Holders::Item(chain));
                    self.walk(inner, chain, out);
                }
                FragmentItem::Text(run) => {
                    let glyphs: Vec<u32> = (0..run.glyphs.len())
                        .map(|i| match run.instance(i) {
                            Location::DETACHED => outer,
                            at => own(self, at),
                        })
                        .collect();
                    out.push(match glyphs.first() {
                        None => Holders::Item(outer),
                        Some(&first) if glyphs.iter().all(|&g| g == first) => Holders::Item(first),
                        Some(_) => Holders::Glyphs(glyphs),
                    });
                }
                FragmentItem::Shape { source, .. } => {
                    let chain = if source.is_detached() {
                        outer
                    } else {
                        own(
                            self,
                            Location {
                                source: *source,
                                instance: fragment.instance,
                            },
                        )
                    };
                    out.push(Holders::Item(chain));
                }
                FragmentItem::Object(object) => {
                    let chain = own(self, object.location);
                    out.push(Holders::Item(chain));
                }
                FragmentItem::Image(image) => {
                    let chain = own(self, image.location);
                    out.push(Holders::Item(chain));
                }
                _ => {}
            }
        }
    }

    /// The index of the chain of controls that hold the element at
    /// `location`, nearest first: those of the element and of its
    /// ancestors, an element made of another (the paragraph of its text)
    /// standing for it.
    fn chain(&mut self, location: Location) -> u32 {
        if let Some(&known) = self.of.get(&location) {
            return known;
        }
        let mut chain = Vec::new();
        let mut at = Some(location);
        for _ in 0..=self.parents.len() {
            let Some(here) = at else { break };
            // An element's own controls are nearer than those of the
            // paragraph of its text: an `#uncover` that holds a whole
            // paragraph after a `#pause` comes in as the uncover has it,
            // not as the pause on its paragraph (#1405).
            let mut level: Vec<(bool, u32)> = Vec::new();
            for (i, control) in self.controls.iter().enumerate() {
                let i = u32::try_from(i).unwrap_or(u32::MAX);
                if same_element(control.location, here) && !chain.contains(&i) {
                    level.push((control.location != unmade(control.location), i));
                }
            }
            level.sort_by_key(|&(made, _)| made);
            chain.extend(level.into_iter().map(|(_, i)| i));
            at = self
                .parents
                .get(&here)
                .or_else(|| self.parents.get(&unmade(here)))
                .copied();
        }
        let next = u32::try_from(self.chains.len()).unwrap_or(u32::MAX);
        let index = *self.known.entry(chain.clone()).or_insert(next);
        if index == next {
            self.chains.push(chain);
        }
        self.of.insert(location, index);
        index
    }
}

/// What made an instance is in its location's top two bits
/// (`folio_core::locate`): a paragraph of the document model made of an
/// element's text has the element's location with the paragraph's bits,
/// and stands for the element. A list or a section the model makes stands
/// for no element: it takes the span of its first item or its heading,
/// whose controls hold that item or heading, not what the list or section
/// holds.
const MADE: u64 = 0b11 << 62;
const PARAGRAPH: u64 = 0b01 << 62;

fn unmade(location: Location) -> Location {
    if location.instance & MADE != PARAGRAPH {
        return location;
    }
    Location {
        source: location.source,
        instance: location.instance & !MADE,
    }
}

/// Whether a location is an element's, or that of the paragraph of its
/// text.
fn same_element(element: Location, at: Location) -> bool {
    element == at || element == unmade(at)
}

/// Lays out every step of every slide of a live build, as the presenter
/// lays them out, so that a check of the build reports what laying them out
/// finds; a build without slides lays out its pages.
pub(crate) fn check(db: &dyn folio_core::db::Db, build: folio_core::db::Build<'_>) {
    folio_core::layout::check_fitted(db, build);
    let slides = folio_core::pipeline::sequence(db, build)
        .as_ref()
        .and_then(|sequenced| sequenced.slides.clone());
    let Some(slides) = slides else {
        folio_core::layout::pages(db, build);
        return;
    };
    for (i, slide) in slides.slides.iter().enumerate() {
        for step in 1..=slide.steps.max(1) {
            folio_core::layout::slide_step_pages(db, build, i, step);
        }
    }
    let steps = slides.slides.iter().map(|slide| slide.steps.max(1));
    for step in 1..=steps.max().unwrap_or(0) {
        folio_core::layout::check_fitted_step(db, build, step);
    }
}

/// Where a presentation stands: a slide, counted from 0, a step of it,
/// counted from 1, and the page of the step on screen, counted from 0: a
/// slide longer than its page takes several (SPEC §11.4, D-2044-1).
///
/// The places a presentation stops at, and the ways from one to the next,
/// are [`Presentation`]'s, which knows how the slides are laid out.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Position {
    /// The slide, counted from 0.
    pub slide: usize,
    /// The step, counted from 1.
    pub step: u32,
    /// The page of the step, counted from 0.
    pub part: usize,
}

impl Position {
    /// The first step of the first slide.
    pub const START: Self = Self {
        slide: 0,
        step: 1,
        part: 0,
    };

    /// The first page of a step of a slide.
    pub fn new(slide: usize, step: u32) -> Self {
        Self {
            slide,
            step,
            part: 0,
        }
    }

    /// The first step of slide `slide`.
    pub fn at_slide(slide: usize) -> Self {
        Self::new(slide, 1)
    }

    /// The position as the deck has it: its slide no further than the last
    /// and its step within the slide's steps.
    pub fn clamped(self, slides: &Slides) -> Self {
        let slide = self.slide.min(slides.slides.len().saturating_sub(1));
        Self {
            slide,
            step: self.step.clamp(1, steps_of(slides, slide)),
            part: self.part,
        }
    }
}

/// How many steps slide `slide` has: at least 1, and 1 for a slide the
/// deck does not have.
fn steps_of(slides: &Slides, slide: usize) -> u32 {
    slides
        .slides
        .get(slide)
        .map_or(1, |slide| slide.steps.max(1))
}

/// A deck for the live target, with the slides laid out around the one
/// shown: what the presenter keeps of a build (SPEC §10.4: all step
/// layouts of the current and next slide precomputed; SPEC §11.4: and of
/// the slide before).
///
/// A presentation is of the world's revision it was made in and of the
/// variant's unversioned build: after an edit, make a new one, whose
/// slides the page cache serves where the edit left them as they were.
#[derive(Debug, Clone)]
pub struct Presentation {
    variant: Option<Name>,
    slides: Arc<Slides>,
    laid: Vec<Option<Arc<LiveSlide>>>,
}

impl Presentation {
    /// The deck of a variant of the world's document for the live target,
    /// with no slide laid out yet; or `None` when nothing in it starts a
    /// slide, or the document could not be styled. Fails as [`slide`]
    /// does.
    pub fn new(world: &World, variant: Option<&Name>) -> Result<Option<Self>, Failed> {
        let Some(slides) = crate::slides(world, Target::Live, variant)? else {
            return Ok(None);
        };
        let laid = vec![None; slides.slides.len()];
        Ok(Some(Self {
            variant: variant.cloned(),
            slides,
            laid,
        }))
    }

    /// The deck's slides as the Sequence stage made them.
    pub fn slides(&self) -> &Arc<Slides> {
        &self.slides
    }

    /// The variant presented.
    pub fn variant(&self) -> Option<&Name> {
        self.variant.as_ref()
    }

    /// Lays out every step of slide `slide`, then of the slide after it and
    /// the slide before, where they are not laid out yet, so that the
    /// presenter can move to any step of them at once, and lets go of the
    /// layouts of the other slides. A slide that cannot be laid out stays
    /// without its layouts, and the others are still laid out. Fails as
    /// [`slide`] does, with each slide that failed.
    pub fn prepare(&mut self, world: &World, slide: usize) -> Result<(), Vec<(usize, Failed)>> {
        let keep = slide.saturating_sub(1)..=slide + 1;
        for (i, laid) in self.laid.iter_mut().enumerate() {
            if !keep.contains(&i) {
                *laid = None;
            }
        }
        let mut order = vec![slide, slide + 1];
        if slide > 0 {
            order.push(slide - 1);
        }
        let failed: Vec<(usize, Failed)> = order
            .into_iter()
            .filter_map(|i| self.lay_out(world, i).err().map(|failed| (i, failed)))
            .collect();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(failed)
        }
    }

    /// Lays out every step of slide `slide`, where it is not laid out yet,
    /// and keeps the layouts of the other slides. Fails as [`slide`] does.
    pub fn prepare_one(&mut self, world: &World, slide: usize) -> Result<(), Failed> {
        self.lay_out(world, slide)
    }

    /// Lays out every step of every slide not laid out yet. Fails as
    /// [`slide`] does.
    pub fn prepare_all(&mut self, world: &World) -> Result<(), Failed> {
        for i in 0..self.laid.len() {
            self.lay_out(world, i)?;
        }
        Ok(())
    }

    /// Lays out slide `i` unless it is laid out or the deck has no such
    /// slide.
    fn lay_out(&mut self, world: &World, i: usize) -> Result<(), Failed> {
        if matches!(self.laid.get(i), Some(None)) {
            self.laid[i] = slide(world, self.variant.as_ref(), i)?.map(Arc::new);
        }
        Ok(())
    }

    /// Slide `slide` with its step layouts, where it has been laid out.
    pub fn slide(&self, slide: usize) -> Option<&Arc<LiveSlide>> {
        self.laid.get(slide)?.as_ref()
    }

    /// The place the presentation stops at that shows a position
    /// ([`LiveSlide::settled`]), within the deck. On a slide not laid out
    /// yet, whose places are not known, each step is taken as one place and
    /// the page stays as asked: settle it again once the slide is laid out.
    pub fn settled(&self, at: Position) -> Position {
        let at = at.clamped(&self.slides);
        match self.slide(at.slide) {
            Some(slide) => slide.settled(at.step, at.part),
            None => at,
        }
    }

    /// The next place (SPEC §11.4, D-2044-1): the next page or step of this
    /// slide, or the first place of the next slide after its last; the last
    /// place of the deck stays where it is.
    pub fn forward(&self, at: Position) -> Position {
        let at = self.settled(at);
        let next = match self.slide(at.slide) {
            Some(slide) => slide.after(at),
            None => (at.step < steps_of(&self.slides, at.slide))
                .then(|| Position::new(at.slide, at.step + 1)),
        };
        next.unwrap_or_else(|| match at.slide + 1 < self.slides.slides.len() {
            true => self.at_slide(at.slide + 1),
            false => at,
        })
    }

    /// The place before: the places of [`Presentation::forward`] backwards,
    /// so from a slide's first place the last of the slide before; the
    /// first place of the deck stays where it is.
    pub fn back(&self, at: Position) -> Position {
        let at = self.settled(at);
        let before = match self.slide(at.slide) {
            Some(slide) => slide.before(at),
            None => (at.step > 1).then(|| Position::new(at.slide, at.step - 1)),
        };
        before.unwrap_or_else(|| match at.slide {
            0 => at,
            slide => self.end_of(slide - 1),
        })
    }

    /// The first place of slide `slide`, or of the deck's last.
    pub fn at_slide(&self, slide: usize) -> Position {
        self.settled(Position::at_slide(slide))
    }

    /// The last place of the deck.
    pub fn last(&self) -> Position {
        self.end_of(usize::MAX)
    }

    /// The last place of slide `slide`, or of the deck's last. Its page is
    /// `usize::MAX` where the slide is not laid out yet.
    fn end_of(&self, slide: usize) -> Position {
        self.settled(Position {
            slide,
            step: u32::MAX,
            part: usize::MAX,
        })
    }

    /// The layout a position shows, where its slide has been laid out.
    pub fn layout(&self, at: Position) -> Option<&StepLayout> {
        Some(self.slide(at.slide)?.at(at.step))
    }

    /// The page a position shows, where its slide has been laid out.
    pub fn page(&self, at: Position) -> Option<&Page> {
        let at = self.settled(at);
        self.layout(at)?.pages.get(at.part)
    }

    /// The titles and speaker notes of the deck's slides and its deck
    /// sections, for the presenter view ([`outline`]): an empty outline
    /// for each slide where the document cannot be styled. Fails as
    /// [`slide`] does.
    pub fn outline(&self, world: &World) -> Result<Outline, Failed> {
        let outline = outline(world, self.variant.as_ref())?;
        Ok(outline.unwrap_or_else(|| Outline {
            slides: vec![OutlineSlide::default(); self.slides.slides.len()],
            sections: Vec::new(),
        }))
    }
}

/// What the presenter view shows of a deck besides its slides (SPEC
/// §11.4): each slide's title and speaker notes, and the deck's sections,
/// as plain text.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct Outline {
    /// Each slide's title and notes, in the order of [`Slides::slides`].
    pub slides: Vec<OutlineSlide>,
    /// The deck sections (D-1014-3), in document order.
    pub sections: Vec<OutlineSection>,
}

/// A slide's title and speaker notes, as plain text.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct OutlineSlide {
    /// The text of its title (its element whose `slide-role` is `title`),
    /// or `None` for a slide without one.
    pub title: Option<String>,
    /// Its speaker notes (D-1014-4), a paragraph each: each block of a
    /// `#speaker` and each other element whose `slide-role` is `notes`.
    /// Never its handout notes.
    pub notes: Vec<String>,
    /// The same notes one by one, each with its steps.
    pub staged_notes: Vec<StagedNote>,
    /// Its black steps (`#blackout`, SPEC §10.1), each range from its first
    /// step to its last, or on from its first.
    pub black: Vec<(u32, Option<u32>)>,
}

/// One of a slide's speaker notes: a `#speaker`, or another element whose
/// `slide-role` is `notes`.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct StagedNote {
    /// The steps it holds on, each range from its first step to its last,
    /// or on from its first; or `None` for a note of the whole slide.
    pub steps: Option<Vec<(u32, Option<u32>)>>,
    /// Its text, a paragraph each.
    pub paragraphs: Vec<String>,
    /// The same text with its format (D-2279-1).
    pub blocks: Vec<NoteBlock>,
    /// Where it is written, or `None` where no source of the world has it.
    pub source: Option<NoteSource>,
}

impl StagedNote {
    /// The note as a live client may have it: without the sources of its
    /// formulas, which may hold what the variant hides (SPEC §6.4).
    pub fn for_clients(mut self) -> Self {
        self.blocks.iter_mut().for_each(NoteBlock::drop_sources);
        self
    }
}

/// A place in a source: the element of a [`StagedNote`].
#[derive(Debug, Clone, Eq, PartialEq, serde::Serialize)]
pub struct NoteSource {
    /// The source's path in the project.
    pub path: String,
    /// The bytes of its text.
    pub range: std::ops::Range<usize>,
}

/// A block of a speaker note. What is none of these, such as a table or a
/// picture, is paragraphs of its text.
#[derive(Debug, Clone, Eq, PartialEq, serde::Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum NoteBlock {
    /// A paragraph, which a display formula and a block of code are too.
    Paragraph {
        /// Its text.
        runs: Vec<NoteRun>,
    },
    /// A heading.
    Heading {
        /// Its level.
        level: i64,
        /// Its text.
        runs: Vec<NoteRun>,
    },
    /// A list.
    List {
        /// Its items.
        items: Vec<NoteItem>,
    },
}

/// An item of a list of a speaker note.
#[derive(Debug, Clone, Eq, PartialEq, serde::Serialize)]
pub struct NoteItem {
    /// Its number, or `None` in a list without numbers.
    pub number: Option<u64>,
    /// What it holds.
    pub blocks: Vec<NoteBlock>,
}

impl NoteBlock {
    /// Its runs, those of a list's items among them, in order.
    pub fn runs(&self) -> Vec<&NoteRun> {
        match self {
            Self::Paragraph { runs } | Self::Heading { runs, .. } => runs.iter().collect(),
            Self::List { items } => {
                let blocks = items.iter().flat_map(|item| &item.blocks);
                blocks.flat_map(Self::runs).collect()
            }
        }
    }

    fn drop_sources(&mut self) {
        match self {
            Self::Paragraph { runs } | Self::Heading { runs, .. } => {
                for math in runs.iter_mut().filter_map(|run| run.math.as_mut()) {
                    math.source = None;
                }
            }
            Self::List { items } => {
                let blocks = items.iter_mut().flat_map(|item| &mut item.blocks);
                blocks.for_each(Self::drop_sources);
            }
        }
    }
}

/// A run of text of one format in a [`NoteBlock`], or a formula.
#[derive(Debug, Clone, Default, Eq, PartialEq, serde::Serialize)]
pub struct NoteRun {
    /// Its text, line breaks as line feeds; a formula's as it is read out.
    pub text: String,
    /// Whether it is strong.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub strong: bool,
    /// Whether it is emphasised.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub emph: bool,
    /// Whether it is code.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub code: bool,
    /// The address of the link it is in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// The formula it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub math: Option<NoteMath>,
}

/// A formula of a speaker note.
#[derive(Debug, Clone, Eq, PartialEq, serde::Serialize)]
pub struct NoteMath {
    /// Its source as written, `$F = m a$`, or `None` where no source of the
    /// world has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// It as a MathML `math` element, or `None` for one too large or empty.
    pub mathml: Option<String>,
    /// Whether it stands on lines of its own.
    pub display: bool,
}

/// A deck section: its heading's text, its level and its slides.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct OutlineSection {
    /// The text of its heading.
    pub title: String,
    /// The heading's level.
    pub level: i64,
    /// The index of its first slide ([`folio_core::pipeline::slides::DeckSection::first`]).
    pub first: usize,
}

/// The outline of a variant of the world's document for the live target:
/// the titles and speaker notes of its slides and its deck sections; or
/// `None` when nothing in it starts a slide, or the document could not be
/// styled. Fails as [`slide`] does.
pub fn outline(world: &World, variant: Option<&Name>) -> Result<Option<Outline>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), Target::Live, variant.cloned());
        live_outline(Some(world), db, build)
    })
}

/// [`outline`] on the database; the places and sources in its notes are
/// those of `world`, where there is one.
fn live_outline(
    world: Option<&World>,
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
) -> Option<Outline> {
    use std::collections::{HashMap, HashSet};

    use folio_component::Location;
    use folio_core::eval::Element;

    let sequenced = folio_core::pipeline::sequence(db, build).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    let root = folio_core::pipeline::selected_root(db, build)?;
    let wanted: HashSet<Location> = slides
        .slides
        .iter()
        .flat_map(|slide| slide.title.iter().chain(&slide.notes).copied())
        .chain(slides.sections.iter().map(|section| section.heading))
        .collect();
    let elements: HashMap<Location, &Element> = folio_core::mapping::elements_at(root, &wanted)
        .into_iter()
        .map(|element| (element.location, element))
        .collect();
    let text = |location: &Location| {
        elements
            .get(location)
            .map(|element| element_text(db, build, element))
    };
    let noted = slides.slides.iter().flat_map(|slide| &slide.notes);
    let noted: Vec<&Element> = noted.filter_map(|at| elements.get(at).copied()).collect();
    let mut notes = notes::read(world, db, build, &noted);
    let outline_slides = slides
        .slides
        .iter()
        .map(|slide| {
            let mut staged_notes = Vec::new();
            for location in &slide.notes {
                let Some(mut note) = notes.remove(location) else {
                    continue;
                };
                if !note.paragraphs.is_empty() {
                    let steps = slide.steps_of_note(*location);
                    note.steps = steps.map(|steps| steps.ranges.to_vec());
                    staged_notes.push(note);
                }
            }
            OutlineSlide {
                title: slide
                    .title
                    .as_ref()
                    .and_then(text)
                    .filter(|t| !t.is_empty()),
                notes: staged_notes
                    .iter()
                    .flat_map(|note| note.paragraphs.iter().cloned())
                    .collect(),
                staged_notes,
                black: slide.black.ranges.to_vec(),
            }
        })
        .collect();
    let sections = slides
        .sections
        .iter()
        .map(|section| OutlineSection {
            title: text(&section.heading).unwrap_or_default(),
            level: section.level,
            first: section.first,
        })
        .collect();
    Some(Outline {
        slides: outline_slides,
        sections,
    })
}

/// The slide a label names in a variant of the world's document for the
/// live target, counted from 0, for a host that jumps to it (#1383): the
/// slide whose `#slide` element has the label or holds the element that
/// has it; or, for the heading of a deck section, the section's header
/// slide where it has one, else its first slide. `None` where no element
/// the variant shows has the label, where its element is on no slide and
/// starts no deck section, or where nothing in the document starts a
/// slide. Fails as [`slide`] does.
pub fn labelled_slide(
    world: &World,
    variant: Option<&Name>,
    label: &str,
) -> Result<Option<usize>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), Target::Live, variant.cloned());
        live_labelled(db, build, label)
    })
}

/// [`labelled_slide`] on the database.
fn live_labelled(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    label: &str,
) -> Option<usize> {
    let sequenced = folio_core::pipeline::sequence(db, build).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    let target = folio_core::pipeline::resolution(db, build)?
        .label(
            label
                .strip_prefix('<')
                .and_then(|l| l.strip_suffix('>'))
                .unwrap_or(label),
        )?
        .target
        .location;
    let starts: HashMap<Location, usize> = slides
        .slides
        .iter()
        .enumerate()
        .map(|(i, slide)| (slide.start, i))
        .collect();
    // A section holds the slides from its first up to the first of the
    // next section of its level or a higher one; one that holds none and
    // has no header slide names none.
    let sections: HashMap<Location, usize> = slides
        .sections
        .iter()
        .enumerate()
        .filter_map(|(k, section)| {
            let end = slides.sections[k + 1..]
                .iter()
                .find(|next| next.level <= section.level)
                .map_or(slides.slides.len(), |next| next.first);
            let at = section
                .slide
                .or((section.first < end).then_some(section.first))?;
            Some((section, at))
        })
        .flat_map(|(section, at)| {
            std::iter::once((section.heading, at)).chain(section.holder.map(|h| (h, at)))
        })
        .collect();
    // The label's element, then the elements it is in, innermost first:
    // the first that starts a slide, or the heading of a deck section.
    if let Some(&at) = starts.get(&target).or_else(|| sections.get(&target)) {
        return Some(at);
    }
    let root = folio_core::pipeline::selected_root(db, build)?;
    let parents = folio_core::mapping::parents_of(root);
    let mut at = target;
    while let Some(&parent) = parents.get(&at) {
        if let Some(&slide) = starts.get(&parent) {
            return Some(slide);
        }
        at = parent;
    }
    None
}

/// The text of an element's content fields as each reads
/// ([`folio_core::model::reading`]), white space collapsed.
fn element_text(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    element: &folio_core::eval::Element,
) -> String {
    let texts: Vec<String> = element
        .fields
        .iter()
        .filter_map(|(name, value)| match value {
            folio_core::eval::Value::Content(content) => {
                let at = TextPlace::new(element.location, name);
                Some(read(db, build, &at, content))
            }
            _ => None,
        })
        .collect();
    collapse(&texts.join(" "))
}

/// Content as it reads ([`folio_core::model::reading`]), white space
/// collapsed and without the object characters that stand for a note's
/// anchor, a formula or an image without `alt` text.
fn read(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    at: &TextPlace<'_>,
    content: &folio_core::eval::Content,
) -> String {
    collapse(&folio_core::model::reading(db, build, at, content).replace("\u{FFFC}", ""))
}

/// Text with each run of white space one space, and none at its ends.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
