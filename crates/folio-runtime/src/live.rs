//! The live-region sub-pipeline, as the runtime sees it (SPEC §10.6).
//!
//! A live region reads inputs and values that other dynamic elements
//! publish. On every change the runtime renders it again at what it reads
//! now, through the sub-pipeline the `folio` library injects
//! ([`LiveRegions`]): Evaluate, Style and Layout of the region's subtree
//! with the rest of the document frozen. [`LiveRegionSet`] keeps the
//! regions of a presentation, reads their values from a [`Session`] as
//! their binders see them ([`Session::seen_value`]), and keeps each
//! region's renderings in a bounded cache ([`RENDER_CACHE`]), keyed by the
//! values and the step, so that dragging a slider back over values it
//! passed costs nothing.

use std::collections::{BTreeSet, HashMap};

use ecow::EcoVec;
use folio_component::{Name, Value};

use crate::{ElementId, Session};

/// A `#live` region of the presentation, as the host numbers them.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct RegionId(pub u64);

/// The live-region sub-pipeline, which the `folio` library injects into the
/// runtime: it evaluates a `#live` region with its values, styles it and
/// lays it out in its reserved box at a step of its slide (SPEC §10.6),
/// sealed from the rest of the document.
///
/// The runtime depends on no core crate, so that it compiles to
/// WebAssembly (SPEC §2.2); what a rendering is, such as a display list,
/// is the host's choice. A closure from a region, a step and its values
/// to an optional rendering is one.
pub trait LiveRegions {
    /// What a region renders to.
    type Rendering;

    /// The region rendered at a step of its slide, counted from 1, with
    /// its values, each by the name of the region's parameter that reads
    /// it. A parameter left out takes its default, as one that reads an
    /// input the variant hides does. `None` where it cannot be rendered,
    /// which is tried again the next time it is asked for.
    fn render(
        &mut self,
        region: RegionId,
        step: u32,
        values: &[(Name, Value)],
    ) -> Option<Self::Rendering>;
}

impl<R, F> LiveRegions for F
where
    F: FnMut(RegionId, u32, &[(Name, Value)]) -> Option<R>,
{
    type Rendering = R;

    fn render(&mut self, region: RegionId, step: u32, values: &[(Name, Value)]) -> Option<R> {
        self(region, step, values)
    }
}

/// How many renderings of each region a [`LiveRegionSet`] keeps by
/// default (SPEC §10.6).
pub const RENDER_CACHE: usize = 256;

/// A live region of a presentation: the slide it stands on, the steps of
/// that slide that hide it, and where each parameter of its function
/// reads its value.
///
/// It is `#[non_exhaustive]`: build one with [`Region::new`].
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub struct Region {
    /// Its number.
    pub id: RegionId,
    /// The slide it stands on, counted from 0.
    pub slide: usize,
    /// The steps of its slide that hide it or leave it out, which render
    /// nothing.
    pub hidden: BTreeSet<u32>,
    /// Its parameters, in order, each with the element and value it
    /// reads: an input's value, or a value `bind:` names. `None` for one
    /// whose element the variant hides, which keeps its default.
    pub params: EcoVec<(Name, Option<(ElementId, Name)>)>,
}

impl Region {
    /// A region on a slide that reads nothing yet.
    pub fn new(id: RegionId, slide: usize) -> Self {
        Self {
            id,
            slide,
            hidden: BTreeSet::new(),
            params: EcoVec::new(),
        }
    }

    /// The region with the steps of its slide that hide it.
    pub fn hidden_on(mut self, steps: impl IntoIterator<Item = u32>) -> Self {
        self.hidden.extend(steps);
        self
    }

    /// The region with a parameter that reads value `value` of element
    /// `source`, or keeps its default where `source` is `None`.
    pub fn param(mut self, name: Name, source: Option<(ElementId, Name)>) -> Self {
        self.params.push((name, source));
        self
    }

    /// Whether a step of its slide hides it.
    pub fn is_hidden_on(&self, step: u32) -> bool {
        self.hidden.contains(&step)
    }
}

/// What a region was rendered at: the step and its values.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct RenderKey {
    /// The step of its slide, counted from 1.
    pub step: u32,
    /// The values, by parameter, in the order of its parameters; a
    /// parameter whose element publishes no such value, which takes its
    /// default, is left out.
    pub values: EcoVec<(Name, Value)>,
}

/// The renderings of one region, the least recently used forgotten first.
#[derive(Debug, Clone)]
struct Kept<R> {
    entries: HashMap<RenderKey, (R, u64)>,
    clock: u64,
}

impl<R> Default for Kept<R> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
        }
    }
}

/// The live regions of a presentation, rendered through the sub-pipeline
/// `L` at what they read in a session, each region's renderings cached.
#[derive(Debug)]
pub struct LiveRegionSet<L: LiveRegions> {
    pipeline: L,
    regions: Vec<Region>,
    capacity: usize,
    kept: HashMap<RegionId, Kept<L::Rendering>>,
    renders: u64,
}

impl<L: LiveRegions> LiveRegionSet<L>
where
    L::Rendering: Clone,
{
    /// The regions, in document order, rendered through `pipeline`, with
    /// [`RENDER_CACHE`] renderings kept per region.
    pub fn new(pipeline: L, regions: impl IntoIterator<Item = Region>) -> Self {
        Self::with_capacity(pipeline, regions, RENDER_CACHE)
    }

    /// The regions with `capacity` renderings kept per region, at least
    /// one.
    pub fn with_capacity(
        pipeline: L,
        regions: impl IntoIterator<Item = Region>,
        capacity: usize,
    ) -> Self {
        Self {
            pipeline,
            regions: regions.into_iter().collect(),
            capacity: capacity.max(1),
            kept: HashMap::new(),
            renders: 0,
        }
    }

    /// The regions, in document order.
    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// The sub-pipeline.
    pub fn pipeline(&self) -> &L {
        &self.pipeline
    }

    /// The sub-pipeline, to change.
    pub fn pipeline_mut(&mut self) -> &mut L {
        &mut self.pipeline
    }

    /// How many times the sub-pipeline has run: a rendering the cache
    /// had does not count.
    pub fn renders(&self) -> u64 {
        self.renders
    }

    /// How many renderings of a region the cache keeps now.
    pub fn cached(&self, region: RegionId) -> usize {
        self.kept.get(&region).map_or(0, |k| k.entries.len())
    }

    /// What a region reads where the session stands, at a step: each
    /// parameter's value as the region's binders see it, its default
    /// while its element is hidden ([`Session::seen_value`]); a parameter
    /// whose element publishes no such value is left out, at its default.
    pub fn key(&self, session: &Session, region: &Region, step: u32) -> RenderKey {
        let values = region
            .params
            .iter()
            .filter_map(|(name, source)| {
                let (id, value) = source.as_ref()?;
                Some((name.clone(), session.seen_value(*id, value.as_str())?))
            })
            .collect();
        RenderKey { step, values }
    }

    /// The renderings of the regions on the slide the session shows that
    /// its step does not hide, in document order, each with what it was
    /// rendered at: from the cache, or through the sub-pipeline; `None`
    /// for one that could not be rendered.
    pub fn shown(&mut self, session: &Session) -> Vec<(RegionId, RenderKey, Option<L::Rendering>)> {
        let Some((slide, step)) = session.current() else {
            return Vec::new();
        };
        let keys: Vec<(RegionId, RenderKey)> = self
            .regions
            .iter()
            .filter(|r| r.slide == slide && !r.is_hidden_on(step))
            .map(|r| (r.id, self.key(session, r, step)))
            .collect();
        keys.into_iter()
            .map(|(id, key)| {
                let rendering = self.render(id, &key);
                (id, key, rendering)
            })
            .collect()
    }

    /// A region rendered at `key`: from its cache, or through the
    /// sub-pipeline, kept in the cache, which forgets the rendering used
    /// least recently once it holds as many as it may. `None` where the
    /// sub-pipeline cannot render it, which the cache does not keep.
    pub fn render(&mut self, region: RegionId, key: &RenderKey) -> Option<L::Rendering> {
        let kept = self.kept.entry(region).or_default();
        kept.clock += 1;
        let now = kept.clock;
        if let Some((rendering, used)) = kept.entries.get_mut(key) {
            *used = now;
            return Some(rendering.clone());
        }
        let rendering = self.pipeline.render(region, key.step, &key.values);
        self.renders += 1;
        let rendering = rendering?;
        let kept = self.kept.entry(region).or_default();
        if kept.entries.len() >= self.capacity
            && let Some(oldest) = kept
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| key.clone())
        {
            kept.entries.remove(&oldest);
        }
        kept.entries.insert(key.clone(), (rendering.clone(), now));
        Some(rendering)
    }

    /// Forgets every rendering, as after a recompile.
    pub fn clear(&mut self) {
        self.kept.clear();
    }
}
