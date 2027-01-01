//! Live regions in a live presentation (SPEC §10.6, "Update path"): the
//! `#live` regions of a deck, placed where the live target lays them out,
//! rendered again at what their inputs and bound values are now, and the
//! slides' pages with each region's box repainted.
//!
//! [`Regions::new`] finds every region the variant shows on its slides,
//! with where each parameter of its function reads its value: the input
//! of that name in the innermost scope around it, or the value its
//! `bind:` names, each a dynamic element of [`Dynamics`]. Its box is that
//! of its block on the first step that shows it.
//!
//! [`RegionRenderer`] is the region's sub-pipeline, which the runtime's
//! [`LiveRegionSet`] calls: Evaluate, Style and Layout of the region at
//! its values, in a world of its own ([`World::detached`]) whose only
//! inputs that change are the values regions render at
//! ([`World::set_live_values`]) and the slide they stand on
//! ([`World::set_live_scope`]). Evaluation calls the region's function at
//! those values alone, and the document of that world holds the region's
//! slide alone, with the sections around it: Style, Select, Sequence,
//! Step styling and Layout run over that slide, and Resolve gives the
//! deck's resolution as the build of the defaults made it, so that the
//! variant, step, counters, references and page numbers stay as they were
//! and a rendering costs the same whatever the deck's length. What it
//! gives is the region's box ([`Rendering`]), which [`compose`] sets in
//! place of the box on the page shown: only that box is repainted.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ecow::EcoString;
use folio_component::{
    Abs, Fragment, FragmentItem, Location, Name, Point, Rect, Size, Target, Value, View,
};
use folio_core::live::{ParamSource, RegionScope, RegionSite, RuntimeValues};
use folio_core::resolve::Resolution;
use folio_runtime::{ElementId, LiveRegionSet, LiveRegions, Region, RegionId, RenderKey};
use folio_syntax::Span;

use super::{Dynamics, LiveSlide};
use crate::{Failed, Page, World, stage};

/// A live region of a deck, placed on its slide.
///
/// It is `#[non_exhaustive]`: [`Regions::new`] makes it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct LiveRegion {
    /// What the runtime reads for it: its number, slide, the steps that
    /// hide it, and its parameters' sources.
    pub region: Region,
    /// Which instance of the document tree it is.
    pub location: Location,
    /// Its box on the first step of its slide that shows it, in points
    /// from the page's top-left corner: as wide as its block, and as tall
    /// as `reserve` gives it where it gives a height, else as its block at
    /// the defaults ([`LiveRegion::rect_on`] for another step).
    pub rect: Rect,
    /// The pages of each step it stands on, from the first step, and its box
    /// on each, more than one where it breaks across pages; none on a step
    /// that hides it.
    boxes: Vec<Vec<(usize, Rect)>>,
    /// The height `reserve` gives it, where it gives one.
    pub reserved: Option<Abs>,
    /// Whether its `overflow` accepts a rendering taller than its box.
    pub accepts_overflow: bool,
    site: RegionSite,
    /// The `#slide` element of its slide, where it is written, and how
    /// many slides of the deck written there come before it.
    slide_start: (Location, Span, usize),
}

impl LiveRegion {
    /// Its number in the runtime.
    pub fn id(&self) -> RegionId {
        self.region.id
    }

    /// Where it stands on a step of its slide, counted from 1: the page of
    /// the step, counted from 0, and its box there, as for
    /// [`LiveRegion::rect`]; `None` on a step that hides it. One that breaks
    /// across pages stands on more ([`LiveRegion::rects_on`]), and this is
    /// the first.
    pub fn rect_on(&self, step: u32) -> Option<(usize, Rect)> {
        self.rects_on(step).next()
    }

    /// Every page of a step it stands on, in order, with its box there, as
    /// for [`LiveRegion::rect_on`]; none on a step that hides it.
    pub fn rects_on(&self, step: u32) -> impl Iterator<Item = (usize, Rect)> + '_ {
        let boxes = usize::try_from(step.max(1) - 1)
            .ok()
            .and_then(|i| self.boxes.get(i))
            .map_or(&[][..], Vec::as_slice);
        // One broken across pages is as tall on each as it is laid out.
        let reserved = self.reserved.filter(|_| boxes.len() == 1);
        boxes.iter().map(move |&(part, laid)| {
            let height = reserved.unwrap_or(laid.size.height);
            let size = Size::new(laid.size.width, height);
            (part, Rect::new(laid.origin, size))
        })
    }
}

/// The live regions of a deck for the live target, in document order.
#[derive(Debug, Clone, Default)]
pub struct Regions {
    variant: Option<Name>,
    regions: Vec<LiveRegion>,
    /// The deck's resolution at the defaults, which the sub-pipeline keeps
    /// frozen ([`RegionScope`]); `None` where the deck could not be
    /// resolved, and its regions render in the whole deck.
    resolution: Option<Arc<Resolution>>,
}

impl Regions {
    /// The live regions of a variant of the world's document on its slides
    /// for the live target, each placed on the first step of its slide that
    /// shows it, as the live target lays the slide out (`slide`, as for
    /// [`Dynamics::new`]), its parameters reading the elements of
    /// `dynamics`. A region that no step of its slide shows, whose slide
    /// cannot be laid out, or whose `live-static` is `grid`, which shows
    /// small multiples that read no input, is left out. Fails when an edit
    /// to the
    /// world cancels it, or a query panics in a long-lived world
    /// ([`Failed`]).
    pub fn new(
        world: &World,
        variant: Option<&Name>,
        dynamics: &Dynamics,
        mut slide: impl FnMut(usize) -> Result<Option<Arc<LiveSlide>>, Failed>,
    ) -> Result<Self, Failed> {
        let (sites, resolution, occurrences) = stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), Target::Live, variant.cloned());
            let resolution = folio_core::pipeline::resolve(db, build)
                .as_ref()
                .map(|resolved| Arc::new(resolved.resolution.clone()));
            // How many slides written at the same place, as a loop's, come
            // before each slide.
            let mut seen: HashMap<Span, usize> = HashMap::new();
            let occurrences: HashMap<Location, usize> = folio_core::pipeline::sequence(db, build)
                .as_ref()
                .and_then(|sequenced| sequenced.slides.as_ref())
                .map(|slides| {
                    slides
                        .slides
                        .iter()
                        .map(|slide| {
                            let count = seen.entry(slide.span).or_default();
                            *count += 1;
                            (slide.start, *count - 1)
                        })
                        .collect()
                })
                .unwrap_or_default();
            (
                folio_core::live::runtime_regions(db, build),
                resolution,
                occurrences,
            )
        })?;
        let by_location: HashMap<Location, ElementId> = dynamics
            .elements()
            .iter()
            .map(|d| (d.location, d.id))
            .collect();
        let by_label: HashMap<&EcoString, ElementId> = dynamics
            .elements()
            .iter()
            .filter_map(|d| Some((d.label()?, d.id)))
            .collect();
        let mut laid: HashMap<usize, Option<Arc<LiveSlide>>> = HashMap::new();
        let mut taken = HashSet::new();
        let mut regions = Vec::new();
        for site in sites {
            if site.multiples {
                continue;
            }
            let live = match laid.get(&site.slide) {
                Some(live) => live.clone(),
                None => {
                    let live = slide(site.slide)?;
                    laid.insert(site.slide, live.clone());
                    live
                }
            };
            let Some(live) = live else { continue };
            // A step that hides the region leaves its box out.
            let boxes: Vec<Vec<(usize, Rect)>> = (1..=live.step_count())
                .map(|step| {
                    live.at(step)
                        .pages
                        .iter()
                        .enumerate()
                        .filter_map(|(part, page)| {
                            let (at, group) =
                                find_box(&page.fragment, site.location, Point::default())?;
                            Some((part, Rect::new(at, group.size)))
                        })
                        .collect()
                })
                .collect();
            let Some((_, laid_box)) = boxes.iter().flatten().next().copied() else {
                continue;
            };
            let hidden = boxes
                .iter()
                .enumerate()
                .filter(|(_, b)| b.is_empty())
                .map(|(i, _)| u32::try_from(i + 1).unwrap_or(u32::MAX));
            let id = region_number(world, &site, &taken);
            taken.insert(id);
            let mut region = Region::new(RegionId(id), site.slide).hidden_on(hidden);
            for param in &site.params {
                let Some(name) = Name::new(&param.name) else {
                    continue;
                };
                let source = match &param.source {
                    Some(ParamSource::Input(location)) => by_location
                        .get(location)
                        .map(|&id| (id, Name::new("value").expect("a name"))),
                    Some(ParamSource::Bound { label, value }) => {
                        match (by_label.get(label), Name::new(value)) {
                            (Some(&id), Some(value)) => Some((id, value)),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                // A button publishes its press count, not a `value`.
                let source = source.map(|(id, value)| match dynamics.get(id) {
                    Some(dynamic) if value.as_str() == "value" => {
                        (id, dynamic.read_value().unwrap_or(value))
                    }
                    _ => (id, value),
                });
                // A press count seeds the region's randomness.
                if let Some((id, value)) = &source
                    && dynamics
                        .get(*id)
                        .and_then(|d| d.presses_value())
                        .is_some_and(|presses| presses == *value)
                {
                    region = region.reads_presses(name.clone());
                }
                region = match param.source {
                    Some(ParamSource::Bound { .. }) => region.bound_param(name, source),
                    _ => region.param(name, source),
                };
            }
            let region = region.seeded(region_seed(world, &site));
            let height = site.reserved.unwrap_or(laid_box.size.height);
            regions.push(LiveRegion {
                region,
                location: site.location,
                rect: Rect::new(laid_box.origin, Size::new(laid_box.size.width, height)),
                boxes,
                reserved: site.reserved,
                accepts_overflow: site.accepts_overflow,
                site,
                slide_start: (
                    live.slide.start,
                    live.slide.span,
                    occurrences.get(&live.slide.start).copied().unwrap_or(0),
                ),
            });
        }
        Ok(Self {
            variant: variant.cloned(),
            regions,
            resolution,
        })
    }

    /// The regions, in document order.
    pub fn regions(&self) -> &[LiveRegion] {
        &self.regions
    }

    /// The region of a number.
    pub fn get(&self, id: RegionId) -> Option<&LiveRegion> {
        self.regions.iter().find(|r| r.id() == id)
    }

    /// The regions on a slide, in document order.
    pub fn on_slide(&self, slide: usize) -> impl Iterator<Item = &LiveRegion> {
        self.regions.iter().filter(move |r| r.region.slide == slide)
    }

    /// The sub-pipeline of these regions, in a world of its own made from
    /// `world` as it is now ([`World::detached`]): nothing of it is
    /// computed until it renders.
    pub fn renderer(&self, world: &World) -> RegionRenderer {
        let mut scoped = world.detached();
        scoped.set_live_values(Some(RuntimeValues::new()));
        let mut whole = world.detached();
        whole.set_live_values(Some(RuntimeValues::new()));
        RegionRenderer {
            world: scoped,
            whole,
            resolution: self.resolution.clone(),
            scope: None,
            unscoped: HashSet::new(),
            fonts: None,
            depths: HashMap::new(),
            values: RuntimeValues::new(),
            variant: self.variant.clone(),
            regions: self
                .regions
                .iter()
                .map(|r| {
                    let placed = Placed {
                        span: r.site.span,
                        slide: r.region.slide,
                        slide_start: r.slide_start,
                        location: r.location,
                        heights: (1..=r.boxes.len())
                            .map(|step| {
                                let step = u32::try_from(step).unwrap_or(u32::MAX);
                                r.rects_on(step)
                                    .map(|(part, rect)| (part, rect.size.height))
                                    .collect()
                            })
                            .collect(),
                        accepts_overflow: r.accepts_overflow,
                    };
                    (r.id(), placed)
                })
                .collect(),
        }
    }

    /// A region of `set` rendered at `key`, as it is shown, with the drawings
    /// in it in the views that `view` gives, such as a 3D drawing that has
    /// been turned (#2268): its view stays as an input changes the rest.
    /// `None` where each is as it starts or as the region's values have it, and where the region cannot be
    /// rendered: what the set shows stands.
    pub fn viewed(
        &self,
        set: &mut LiveRegionSet<RegionRenderer>,
        dynamics: &Dynamics,
        region: RegionId,
        key: &RenderKey,
        view: impl Fn(ElementId) -> Option<View>,
    ) -> Option<Arc<Rendering>> {
        let LiveRegion {
            location,
            region: Region { slide, .. },
            ..
        } = self.get(region)?;
        let views: Vec<(Location, View)> = dynamics
            .on_slide(*slide)
            .filter(|d| d.is_drawn_in(*location))
            .filter_map(|d| {
                let turned = |view: &View| !view.as_given && !d.at_start(view);
                Some((d.location, view(d.id).filter(turned)?))
            })
            // No state restyles what a region shows.
            .map(|(at, mut view)| {
                view.states = Default::default();
                (at, view)
            })
            .collect();
        if views.is_empty() {
            return None;
        }
        let renderer = set.pipeline_mut();
        let rendering = renderer.rendering_in(region, key.step, &key.values, key.seed, &views);
        rendering.map(Arc::new)
    }

    /// The runtime's set of these regions, rendered through their
    /// sub-pipeline ([`Regions::renderer`]), with the default render cache.
    pub fn set(&self, world: &World) -> LiveRegionSet<RegionRenderer> {
        LiveRegionSet::new(
            self.renderer(world),
            self.regions.iter().map(|r| r.region.clone()),
        )
    }
}

/// A region rendered at some values: its box as layout sets it, with
/// what it holds, positioned from the box's top-left corner, clipped to
/// the height of its box ([`LiveRegion::rect_on`]): the height `reserve`
/// gives it, else that of its static rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendering {
    /// The region's box, on the first page of the step it stands on.
    pub fragment: Fragment,
    /// The page of the step that box is on, counted from 0.
    pub part: usize,
    /// The boxes a region broken across pages has on further pages of the
    /// step, each with its page.
    pub rest: Vec<(usize, Fragment)>,
    /// Where the rendering was taller than the region's box, and was
    /// clipped to it, how tall it was. The overflow check of the static
    /// build looks for this where `reserve` gives a height (SPEC §10.6);
    /// one it missed, or one of a region without that height, is warned
    /// of in the presenter view, unless the region's `overflow` accepts
    /// it ([`Rendering::warns`]).
    pub overflow: Option<Abs>,
    /// Whether the region's `overflow` accepts a rendering taller than
    /// its box: `clip` or `shrink`, which the runtime clips.
    pub accepted: bool,
}

impl Rendering {
    /// Whether the presenter view warns of the rendering: it was clipped,
    /// and the region's `overflow` does not accept that.
    pub fn warns(&self) -> bool {
        self.overflow.is_some() && !self.accepted
    }

    /// The region's box on a page of the step, counted from 0.
    fn on(&self, part: usize) -> Option<&Fragment> {
        if part == self.part {
            return Some(&self.fragment);
        }
        let mut rest = self.rest.iter();
        rest.find(|(on, _)| *on == part).map(|(_, f)| f)
    }
}

/// Where a region stands, as its sub-pipeline renders it.
#[derive(Debug, Clone)]
struct Placed {
    span: Span,
    /// Its slide in the deck, counted from 0.
    slide: usize,
    /// The `#slide` element of its slide, where it is written, and how
    /// many slides of the deck written there come before it.
    slide_start: (Location, Span, usize),
    location: Location,
    /// The pages it stands on at each step of its slide, from the first,
    /// and the height of its box on each ([`LiveRegion::rects_on`]); none
    /// on a step that hides it.
    heights: Vec<Vec<(usize, Abs)>>,
    accepts_overflow: bool,
}

/// The sub-pipeline of a deck's live regions (SPEC §10.6, "Update path"),
/// in a world of its own ([`Regions::renderer`]): it renders a region at a
/// step of its slide with its values by evaluating, styling and laying out
/// what the values change, and gives the region's box.
pub struct RegionRenderer {
    /// The world scoped to a slide, where regions render on their slide
    /// alone: once scoped, it stays scoped, moved from slide to slide, so
    /// that evaluation does not run again.
    world: World,
    /// The world of the whole deck, where the regions of the slides that
    /// cannot render alone render, and renderings that need the whole deck
    /// once.
    whole: World,
    /// The deck's resolution at the defaults, which renderings keep
    /// frozen; `None` where the deck could not be resolved, and regions
    /// render in the whole deck.
    resolution: Option<Arc<Resolution>>,
    /// The slide whose regions the world renders ([`World::set_live_scope`]).
    scope: Option<Location>,
    /// The slides whose regions cannot render in a world scoped to them,
    /// whose renderings are made in the whole deck instead.
    unscoped: HashSet<Location>,
    /// The values each region rendered at last.
    values: RuntimeValues,
    variant: Option<Name>,
    regions: HashMap<RegionId, Placed>,
    /// The faces glyph runs name, read once, which the clip measures runs
    /// by.
    fonts: Option<crate::Fonts>,
    /// How far below the baseline each glyph measured reaches, in ems, by
    /// face and glyph, kept across renderings.
    depths: HashMap<(u32, u16), Option<f64>>,
}

impl std::fmt::Debug for RegionRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegionRenderer")
            .field("variant", &self.variant)
            .field("regions", &self.regions.len())
            .finish()
    }
}

impl RegionRenderer {
    /// The same sub-pipeline rendering every region in the whole deck, its
    /// regions at their values and every other stage run again for them,
    /// as renderings were made before they were scoped to their slide: what
    /// a scoped rendering must equal, for the tests that check it.
    pub fn in_whole_deck(mut self) -> Self {
        self.resolution = None;
        self
    }

    /// Whether the region renders in a world scoped to its slide (SPEC
    /// §10.6, "Update path"): `false` for a region of a deck that could
    /// not be resolved, or of a slide whose regions could not render on
    /// their own and render in the whole deck instead.
    pub fn renders_on_its_slide(&self, region: RegionId) -> bool {
        self.resolution.is_some()
            && self
                .regions
                .get(&region)
                .is_some_and(|p| !self.unscoped.contains(&p.slide_start.0))
    }

    /// Lays out the deck's first slide with regions at its first step, at
    /// its defaults, so that the first input event there pays only for
    /// what it changes. The world is scoped to one slide at a time, so
    /// warming the others would only be undone; each of them pays for
    /// its first layout at its first event.
    pub fn warm(&mut self) {
        let first = self
            .regions
            .values()
            .map(|p| (p.slide, p.slide_start))
            .min_by_key(|(slide, _)| *slide);
        if let Some((slide, start)) = first {
            if self.scope_to(start) {
                let _ = self.scoped_pages(start.0, 1, &[]);
            } else {
                let _ = self.whole_pages(slide, 1, &[]);
            }
        }
    }

    /// Scopes the scoped world to the slide whose `#slide` element is at
    /// `start` ([`RegionScope`]), where the deck could be resolved and the
    /// slide's regions can render in such a world; `false` where they
    /// render in the whole deck instead.
    fn scope_to(&mut self, (start, span, occurrence): (Location, Span, usize)) -> bool {
        let Some(resolution) = &self.resolution else {
            return false;
        };
        if self.unscoped.contains(&start) {
            return false;
        }
        if self.scope != Some(start) {
            self.world.set_live_scope(Some(Arc::new(RegionScope::new(
                start,
                span,
                occurrence,
                resolution.clone(),
            ))));
            self.scope = Some(start);
        }
        true
    }

    /// The pages of step `step` of the slide whose `#slide` element is at
    /// `start`, laid out alone in the world scoped to it, with the regions'
    /// values now; `Ok(None)` where it cannot be laid out at them, as where
    /// a region's function fails.
    fn scoped_pages(
        &mut self,
        start: Location,
        step: u32,
        views: &[(Location, View)],
    ) -> Result<Option<Vec<Page>>, Fallback> {
        self.world.set_live_values(Some(self.values.clone()));
        let world = &self.world;
        stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), Target::Live, self.variant.clone());
            let Some(sequenced) = folio_core::pipeline::sequence(db, build).as_ref() else {
                return Ok(None);
            };
            let slides = sequenced.slides.as_ref().map_or(&[][..], |s| &s.slides[..]);
            let Some(index) = slides.iter().position(|s| s.start == start) else {
                return Err(Fallback::Always);
            };
            if !*folio_core::live::resolves_alone(db, build) {
                return Err(Fallback::Once);
            }
            let pages = folio_core::layout::slide_step_pages(db, build, index, step);
            Ok(pages.map(|pages| painted(db, build, index, step, pages, views)))
        })
        .unwrap_or(Ok(None))
    }

    /// The pages of step `step` of the deck's slide `slide`, laid out in the
    /// whole deck with the regions' values now.
    fn whole_pages(
        &mut self,
        slide: usize,
        step: u32,
        views: &[(Location, View)],
    ) -> Option<Vec<Page>> {
        self.whole.set_live_values(Some(self.values.clone()));
        let world = &self.whole;
        stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), Target::Live, self.variant.clone());
            let pages = folio_core::layout::slide_step_pages(db, build, slide, step)?;
            Some(painted(db, build, slide, step, pages, views))
        })
        .ok()?
    }

    /// The region at a step of its slide with its values and the seed of
    /// its randomness ([`folio_runtime::region_seed`]), clipped to the
    /// height of its box on that step; `None` where it cannot be rendered: the
    /// step does not show it, or the slide cannot be laid out.
    pub fn rendering(
        &mut self,
        region: RegionId,
        step: u32,
        values: &[(Name, Value)],
        seed: u64,
    ) -> Option<Rendering> {
        self.rendering_in(region, step, values, seed, &[])
    }

    /// [`RegionRenderer::rendering`] with the drawings at some instances in
    /// views of their own ([`Regions::viewed`]).
    fn rendering_in(
        &mut self,
        region: RegionId,
        step: u32,
        values: &[(Name, Value)],
        seed: u64,
        views: &[(Location, View)],
    ) -> Option<Rendering> {
        let placed = self.regions.get(&region)?;
        let (span, slide, start, location, accepts_overflow) = (
            placed.span,
            placed.slide,
            placed.slide_start,
            placed.location,
            placed.accepts_overflow,
        );
        // A step past those its static layout has is as its last step; a
        // step that hides the region has no box to render.
        let heights = usize::try_from(step.max(1) - 1)
            .ok()
            .and_then(|i| placed.heights.get(i))
            .or(placed.heights.last())?
            .clone();
        if heights.is_empty() {
            return None;
        }
        // The other regions keep the values they rendered at last, so that
        // rendering one evaluates nothing of the others again.
        self.values.set(
            span,
            values
                .iter()
                .map(|(name, value)| (EcoString::from(name.as_str()), value.clone())),
            seed,
        );
        let found = |pages: Option<Vec<Page>>| {
            let pages = pages?;
            let boxes = pages.iter().enumerate().filter_map(|(part, page)| {
                let (_, group) = find_box(&page.fragment, location, Point::default())?;
                Some((part, group.clone()))
            });
            Some(boxes.collect::<Vec<_>>()).filter(|boxes| !boxes.is_empty())
        };
        let mut group = None;
        let mut whole = true;
        if self.scope_to(start) {
            whole = false;
            match self.scoped_pages(start.0, step, views) {
                // The region's function fails at these values, as it would
                // in the whole deck: the runtime keeps the last rendering.
                Ok(None) => return None,
                Ok(pages) => {
                    group = found(pages);
                    // Laid out without the region's box: unless the whole
                    // deck has none either, the slide renders there from
                    // now on.
                    if group.is_none() {
                        self.unscoped.insert(start.0);
                        whole = true;
                    }
                }
                // A slide that the scoped world does not hold renders in
                // the whole deck from now on.
                Err(Fallback::Always) => {
                    self.unscoped.insert(start.0);
                    whole = true;
                }
                // Values that number or refer to what the deck at the
                // defaults has not render there this once.
                Err(Fallback::Once) => whole = true,
            }
        }
        if whole {
            group = found(self.whole_pages(slide, step, views));
            if group.is_none() {
                self.unscoped.remove(&start.0);
            }
        }
        let mut groups = group?;
        let tall = groups
            .iter()
            .fold(Abs::zero(), |sum, (_, group)| sum + group.size.height);
        // Each page the region stands on shows the rendering's box there:
        // nothing, where the rendering has none on that page, and what it
        // has on another page is lost, as what a box clips is. A rendering
        // on none of those pages is one that moved on whole, such as one
        // grown too tall for its page: it is clipped to the first box.
        let mut empty = groups[0].1.clone();
        empty.items = ecow::EcoVec::new();
        if !groups
            .iter()
            .any(|(on, _)| heights.iter().any(|(part, _)| part == on))
        {
            groups[0].0 = heights[0].0;
        }
        let mut lost = groups
            .iter()
            .any(|(on, _)| heights.iter().all(|(part, _)| part != on));
        let mut boxes = heights.into_iter().map(|(part, height)| {
            let group = groups.iter().find(|(on, _)| *on == part);
            let group = group.map_or_else(|| empty.clone(), |(_, group)| group.clone());
            let (fragment, clipped) = self.clipped(group, height);
            lost |= clipped;
            (part, fragment)
        });
        let (part, fragment) = boxes.next()?;
        let rest = boxes.collect();
        Some(Rendering {
            fragment,
            part,
            rest,
            overflow: lost.then_some(tall),
            accepted: accepts_overflow,
        })
    }

    /// A box of a rendering clipped to a height, and whether it was taller:
    /// overflow that the static check missed.
    fn clipped(&mut self, group: Fragment, height: Abs) -> (Fragment, bool) {
        if group.size.height > height + Abs::pt(0.01) {
            if self.fonts.is_none() {
                self.fonts = crate::fonts(&self.world).ok();
            }
            let fonts = self.fonts.as_ref();
            let depths = std::cell::RefCell::new(std::mem::take(&mut self.depths));
            let clipped = folio_core::layout::clip_below(&group, height, &|run| {
                run_depth(fonts, &mut depths.borrow_mut(), run)
            });
            self.depths = depths.into_inner();
            (clipped, true)
        } else {
            (group, false)
        }
    }
}

/// The pages of a step of a slide with the drawings at some instances in
/// views of their own.
fn painted(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    slide: usize,
    step: u32,
    mut pages: Vec<Page>,
    views: &[(Location, View)],
) -> Vec<Page> {
    if views.is_empty() {
        return pages;
    }
    let sites = folio_core::runtime::sites(db, build);
    let views: Vec<(&folio_core::runtime::Site, &View)> = views
        .iter()
        .filter_map(|(at, view)| {
            let site = sites.iter().find(|s| s.element.location == *at)?;
            Some((site, view))
        })
        .collect();
    for page in &mut pages {
        if let Some(fragment) = folio_core::runtime::paint(db, build, slide, step, page, &views) {
            page.fragment = fragment;
        }
    }
    pages
}

/// Why a slide's regions render in the whole deck rather than in the
/// world scoped to the slide.
#[derive(Debug)]
enum Fallback {
    /// The scoped world does not hold the slide, as one whose regions a
    /// closure call made: always.
    Always,
    /// The deck's resolution does not resolve what the regions make at
    /// these values: this once.
    Once,
}

impl LiveRegions for RegionRenderer {
    type Rendering = Arc<Rendering>;

    fn render(&mut self, region: RegionId, key: &RenderKey) -> Option<Self::Rendering> {
        self.rendering(region, key.step, &key.values, key.seed)
            .map(Arc::new)
    }
}

/// How far below its baseline a run of text paints: the lowest its glyphs'
/// outlines reach, with the shifts of the glyphs it moves down, measured
/// once per face and glyph (`depths`); a glyph the face lacks reaches the
/// face's descender, and a glyph of a face not known an em.
fn run_depth(
    fonts: Option<&crate::Fonts>,
    depths: &mut HashMap<(u32, u16), Option<f64>>,
    run: &folio_component::GlyphRun,
) -> Abs {
    let face = run.font.0;
    let font = fonts
        .and_then(|fonts| fonts.faces().get(usize::try_from(face).ok()?))
        .and_then(|face| face.font());
    let descender = font
        .as_ref()
        .map_or(1.0, |font| -font.metrics().to_em(font.metrics().descender));
    if let Some(font) = &font {
        let missing: Vec<u16> = run
            .glyphs
            .iter()
            .map(|g| g.id)
            .filter(|id| !depths.contains_key(&(face, *id)))
            .collect();
        for (id, depth) in missing.iter().zip(font.depths(missing.iter().copied())) {
            depths.insert((face, *id), depth);
        }
    }
    let em = run
        .glyphs
        .iter()
        .map(|glyph| {
            let depth = font
                .as_ref()
                .and_then(|_| depths.get(&(face, glyph.id)).copied().flatten());
            depth.unwrap_or(descender) - glyph.y_offset.get()
        })
        .fold(0.0, f64::max);
    run.size * em
}

/// Page `part` of a step, counted from 0, with the box of each region in
/// `renderings` replaced by its rendering there, set where the box stands: nothing else on the page moves
/// (SPEC §10.6). `None` where that changes nothing: the page shows none of
/// the regions, or shows each as its rendering does.
pub fn compose(page: &Page, part: usize, renderings: &[(&LiveRegion, &Rendering)]) -> Option<Page> {
    let mut fragment = page.fragment.clone();
    let mut changed = false;
    for (region, rendering) in renderings {
        if let Some(with) = rendering.on(part) {
            changed |= replace_box(&mut fragment, region.location, with);
        }
    }
    changed.then(|| Page {
        fragment,
        ..page.clone()
    })
}

/// Replaces the first box of an element in a fragment; returns whether
/// that changed it.
fn replace_box(fragment: &mut Fragment, location: Location, with: &Fragment) -> bool {
    for (_, item) in fragment.items.make_mut().iter_mut() {
        let FragmentItem::Group(inner) = item else {
            continue;
        };
        if inner.location() == location {
            if *inner == *with {
                return false;
            }
            *inner = with.clone();
            return true;
        }
        if replace_box(inner, location, with) {
            return true;
        }
    }
    false
}

/// The first box of an element in a fragment, with where it stands from
/// the fragment's top-left corner offset by `offset`.
pub(super) fn find_box(
    fragment: &Fragment,
    location: Location,
    offset: Point,
) -> Option<(Point, &Fragment)> {
    fragment.items.iter().find_map(|(pos, item)| {
        let FragmentItem::Group(inner) = item else {
            return None;
        };
        let at = Point::new(offset.x + pos.x, offset.y + pos.y);
        if inner.location() == location {
            return Some((at, inner));
        }
        find_box(inner, location, at)
    })
}

/// The region's own seed (SPEC §10.6): its `seed:`, an integer as it is
/// and a string by FNV-1a, else its label by FNV-1a, else its source
/// position by its node's identity, which lasts across edits.
fn region_seed(world: &World, site: &RegionSite) -> u64 {
    let fnv = |text: &str| {
        text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    };
    match (&site.seed, &site.label) {
        (Some(Value::Int(n)), _) => *n as u64,
        (Some(Value::Str(text)), _) => fnv(text),
        (_, Some(label)) => fnv(label),
        _ => match world.node_id(site.span) {
            Some(id) => id.into_raw().get(),
            None => site.span.into_raw().get(),
        },
    }
}

/// The number of a region: its node's identity, mixed with which
/// instance of the node it is where an earlier region took that number.
fn region_number(world: &World, site: &RegionSite, taken: &HashSet<u64>) -> u64 {
    let raw = match world.node_id(site.span) {
        Some(id) => id.into_raw().get(),
        None => site.span.into_raw().get(),
    };
    if !taken.contains(&raw) {
        return raw;
    }
    // FNV-1a of the node and the instance (SPEC §2.4).
    let bytes = raw
        .to_le_bytes()
        .into_iter()
        .chain(site.location.instance.to_le_bytes());
    let mut hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    while taken.contains(&hash) {
        hash = hash.wrapping_add(1);
    }
    hash
}
