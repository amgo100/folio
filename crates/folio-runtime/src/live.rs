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
//!
//! A region renders again at most once a frame for a change of its inputs
//! ([`INPUT_INTERVAL`]), so that a drag is coalesced to the display frame
//! rate, and at most ten times a second for a change of the values it
//! binds alone ([`BOUND_INTERVAL`]), such as a countdown's time left; a
//! change it waits for is shown once its time comes ([`Shown::next`]).
//! Its randomness is seeded by its own seed and the press counts it reads
//! ([`region_seed`]), so that a new press gives a new draw and its cached
//! renderings stay correct.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use ecow::EcoVec;
use folio_component::{Name, SessionTime, Value};

use crate::{ElementId, FRAME, Session};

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

    /// The region rendered at what `key` gives: a step of its slide,
    /// counted from 1, its values, each by the name of the region's
    /// parameter that reads it, and the seed of its randomness. A
    /// parameter left out takes its default, as one that reads an input
    /// the variant hides does. `None` where it cannot be rendered, which
    /// is tried again the next time it is asked for.
    fn render(&mut self, region: RegionId, key: &RenderKey) -> Option<Self::Rendering>;
}

impl<R, F> LiveRegions for F
where
    F: FnMut(RegionId, &RenderKey) -> Option<R>,
{
    type Rendering = R;

    fn render(&mut self, region: RegionId, key: &RenderKey) -> Option<R> {
        self(region, key)
    }
}

/// How long a region waits at least between two renderings for a change
/// of its inputs: a frame at 60 Hz, so that a drag is coalesced to the
/// display frame rate (SPEC §10.6).
pub const INPUT_INTERVAL: Duration = FRAME;

/// How long a region waits at least between two renderings for a change
/// of the values it binds alone: a tenth of a second (SPEC §10.6).
pub const BOUND_INTERVAL: Duration = Duration::from_millis(100);

/// The seed of a region's randomness (SPEC §10.6): its own seed, from its
/// label, its source position or its `seed:`, mixed with the press count
/// of each button it reads, in the order of its parameters, by SplitMix64,
/// so that each new press gives a new draw. Static targets use press
/// counts of 0.
pub fn region_seed(seed: u64, presses: impl IntoIterator<Item = u64>) -> u64 {
    let mix = |mut z: u64| {
        z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    presses
        .into_iter()
        .fold(mix(seed), |state, presses| mix(state ^ mix(presses)))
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
    /// The parameters that read a value `bind:` names, rather than an
    /// input's, which render again at most every [`BOUND_INTERVAL`].
    pub bound: BTreeSet<Name>,
    /// The parameters that read a press count, which seed the region's
    /// randomness.
    pub presses: BTreeSet<Name>,
    /// The region's own seed ([`region_seed`]).
    pub seed: u64,
}

impl Region {
    /// A region on a slide that reads nothing yet.
    pub fn new(id: RegionId, slide: usize) -> Self {
        Self {
            id,
            slide,
            hidden: BTreeSet::new(),
            params: EcoVec::new(),
            bound: BTreeSet::new(),
            presses: BTreeSet::new(),
            seed: 0,
        }
    }

    /// The region with a parameter that reads value `value` of element
    /// `source` as `bind:` names it, or keeps its default where `source`
    /// is `None`.
    pub fn bound_param(mut self, name: Name, source: Option<(ElementId, Name)>) -> Self {
        self.bound.insert(name.clone());
        self.param(name, source)
    }

    /// The region with its parameter `name` marked as reading a press
    /// count, which seeds its randomness.
    pub fn reads_presses(mut self, name: Name) -> Self {
        self.presses.insert(name);
        self
    }

    /// The region with its own seed.
    pub fn seeded(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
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

/// What a region was rendered at: the step, its values and its seed.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct RenderKey {
    /// The step of its slide, counted from 1.
    pub step: u32,
    /// The values, by parameter, in the order of its parameters; a
    /// parameter whose element publishes no such value, which takes its
    /// default, is left out.
    pub values: EcoVec<(Name, Value)>,
    /// The seed of its randomness ([`region_seed`]), which the press
    /// counts among the values give.
    pub seed: u64,
}

/// The renderings of the live regions shown ([`LiveRegionSet::shown`]).
#[derive(Debug, Clone)]
pub struct Shown<R> {
    /// The regions on the slide shown that its step does not hide, in
    /// document order, each with what it shows: its rendering, `None` for
    /// one that could not be rendered, and what that was rendered at.
    pub regions: Vec<(RegionId, RenderKey, Option<R>)>,
    /// When a change that a region waits to render is due, the earliest:
    /// the host asks again then.
    pub next: Option<SessionTime>,
}

/// What a region shows, and when it was rendered.
#[derive(Debug, Clone)]
struct Showing<R> {
    key: RenderKey,
    rendering: Option<R>,
    at: SessionTime,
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
    showing: HashMap<RegionId, Showing<L::Rendering>>,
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
            showing: HashMap::new(),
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
    ///
    /// The seed mixes the region's own with the press counts it reads, 0
    /// for one left out.
    pub fn key(&self, session: &Session, region: &Region, step: u32) -> RenderKey {
        let values: EcoVec<(Name, Value)> = region
            .params
            .iter()
            .filter_map(|(name, source)| {
                let (id, value) = source.as_ref()?;
                Some((name.clone(), session.seen_value(*id, value.as_str())?))
            })
            .collect();
        let presses = region
            .params
            .iter()
            .filter(|(name, _)| region.presses.contains(name))
            .map(|(name, _)| match values.iter().find(|(n, _)| n == name) {
                Some((_, Value::Int(n))) => u64::try_from(*n).unwrap_or(0),
                _ => 0,
            });
        let seed = region_seed(region.seed, presses);
        RenderKey { step, values, seed }
    }

    /// The renderings of the regions on the slide the session shows that
    /// its step does not hide, at session time `now` ([`Shown`]): each at
    /// what it reads now, from the cache or through the sub-pipeline,
    /// unless it changed too soon after it last rendered. A change of an
    /// input renders at most every [`INPUT_INTERVAL`], and a change of
    /// bound values alone at most every [`BOUND_INTERVAL`]; until then the
    /// region shows what it showed, and [`Shown::next`] says when to ask
    /// again. A region on a step other than the one it showed last
    /// renders at once, as does one at values its cache holds, and a
    /// rendering that failed is tried again at the same values after
    /// [`BOUND_INTERVAL`].
    pub fn shown(&mut self, session: &Session, now: SessionTime) -> Shown<L::Rendering> {
        let Some((slide, step)) = session.current() else {
            return Shown {
                regions: Vec::new(),
                next: None,
            };
        };
        let wanted: Vec<(RegionId, RenderKey, Duration)> = self
            .regions
            .iter()
            .filter(|r| r.slide == slide && !r.is_hidden_on(step))
            .map(|r| {
                let key = self.key(session, r, step);
                let interval = match self.showing.get(&r.id) {
                    // A rendering that failed is tried again at the slower
                    // rate, so that one that keeps failing does not lay
                    // its slide out every frame; a change waits a frame.
                    Some(showing)
                        if match showing.rendering {
                            None => showing.key == key,
                            Some(_) => inputs_alike(r, &showing.key, &key),
                        } =>
                    {
                        BOUND_INTERVAL
                    }
                    _ => INPUT_INTERVAL,
                };
                (r.id, key, interval)
            })
            .collect();
        let mut next: Option<SessionTime> = None;
        let mut regions = Vec::with_capacity(wanted.len());
        for (id, key, interval) in wanted {
            // What is shown stays while it is what is wanted, and a change
            // waits out its interval from the last rendering, unless it
            // is a new step or the cache holds it; a rendering that failed
            // is tried again once the interval is over.
            let cached = self
                .kept
                .get(&id)
                .is_some_and(|kept| kept.entries.contains_key(&key));
            if let Some(showing) = self.showing.get(&id)
                && showing.key.step == key.step
                && !(cached && showing.key != key)
            {
                let current = showing.key == key && showing.rendering.is_some();
                if current || now < showing.at.after(interval) {
                    if !current {
                        let due = showing.at.after(interval);
                        next = Some(next.map_or(due, |n| n.min(due)));
                    }
                    regions.push((id, showing.key.clone(), showing.rendering.clone()));
                    continue;
                }
            }
            let rendering = self.render(id, &key);
            // A rendering from the cache costs nothing, and does not start
            // the interval again.
            let at = match self.showing.get(&id) {
                Some(showing) if cached && showing.key.step == key.step => showing.at,
                _ => now,
            };
            self.showing.insert(
                id,
                Showing {
                    key: key.clone(),
                    rendering: rendering.clone(),
                    at,
                },
            );
            regions.push((id, key, rendering));
        }
        Shown { regions, next }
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
        let rendering = self.pipeline.render(region, key);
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
        self.showing.clear();
    }
}

/// Whether two keys of a region differ in the values it binds alone, if
/// at all: the same step, and the same value of each parameter that reads
/// an input.
fn inputs_alike(region: &Region, a: &RenderKey, b: &RenderKey) -> bool {
    let input = |key: &RenderKey| -> Vec<(Name, Value)> {
        key.values
            .iter()
            .filter(|(name, _)| !region.bound.contains(name))
            .cloned()
            .collect()
    };
    a.step == b.step && input(a) == input(b)
}
