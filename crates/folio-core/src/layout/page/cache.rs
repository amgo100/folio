//! The page cache ([`PageCache`]): pages broken and assembled, memoised.

use std::collections::HashMap;
use std::fmt::{self, Debug, Formatter};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ecow::EcoVec;
use folio_component::{Abs, Size};

use super::super::container::ContainerRead;
use super::super::flow::{Beside, Boundary, Float, Flow, FlowStats, Item, Leaf, Part, Shared};
use super::super::footnote::Carried;
use super::super::master::BaselineGrid;
use super::floats::{Limits, Waiting};
use super::lookahead::{Frame, Start};
use super::run::{PageRequest, Run, SlideAlign, layout_page};
use super::{Aligned, LayoutPart, MAX_AGE, PageOut, State};
use crate::hash::Fx;

/// The bodies of pages broken and assembled, memoised.
///
/// The key is what decides a page: the size of its master's body (not
/// where the master places it, so a page whose master is mirrored is found
/// and only dressed again; SPEC §2.3), the width of the page's region, the
/// layout part of the flow state coming into the page (whether it is the
/// first page, whose leading spaces are kept except in a deck, and where in
/// the flow it starts: at a leaf, or at a line of a paragraph broken at a
/// width), and the leaves and boundaries its builder read, from its first leaf to the boundary
/// after the last line it considered, with what those lines reserve at the
/// page's foot. Pages are found by their body size, region width, first-page
/// flag, first leaf and line, then checked against the rest of the key.
/// Shared by every handle of the database.
#[derive(Default)]
pub struct PageCache {
    entries: Mutex<HashMap<PageKey, Vec<Entry>>>,
    /// The pages of the last few runs of the page builder, in order: a run
    /// that finds a page of one follows it, trying that run's next page
    /// first (the convergence short-circuit; SPEC §2.3).
    runs: Mutex<Vec<Arc<[RunPage]>>>,
    /// What the search over the pages ahead chose for pages, found as pages
    /// are, each with the clock when it was last asked for.
    windows: Mutex<HashMap<PageKey, Vec<KeptWindow>>>,
    /// The paragraphs and blocks of recent flows, shared so that the same
    /// one in the next flow is the same `Arc`.
    pub(super) shared: Shared,
    /// Counts the calls of `pages`.
    clock: AtomicU64,
    /// The clock when the cache last forgot pages.
    swept: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
    searches: AtomicU64,
}

/// A window, with the clock when it was last asked for.
type KeptWindow = (Arc<Window>, u64);

/// What a page is found by: its body's size, its region's width, whether it is
/// the first page, and a fingerprint of the leaf and line it starts at.
pub(super) type PageKey = (Size, Abs, bool, u64);

/// A page of a run of the page builder: what it was found by, its body, and
/// the window its end was chosen in, where a search chose it.
#[derive(Clone)]
pub(super) struct RunPage {
    pub(super) key: PageKey,
    pub(super) out: Arc<PageOut>,
    pub(super) window: Option<Arc<Window>>,
}

/// What of its flow a page read, or the pages of a window did, from the leaf
/// it starts at.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub(super) struct Extent {
    /// How many leaves.
    pub(super) len: usize,
    /// Whether it read the boundary after the flow's last leaf.
    end: bool,
    /// Whether it ends at a forced break before the last of them, of which
    /// it read only the boundary before it, holding no floats (#1383): that
    /// leaf is compared by [`same_at_break`], so that a page is kept when
    /// what follows the break changes, as when a host reorders the sources
    /// of a deck.
    at_break: bool,
    /// The layout container leaves among them that it read only in part, by
    /// their index, with what their layout read of their child flows
    /// (#1195): such a leaf is compared in that part only, so that an edit
    /// elsewhere in a long container keeps the page.
    views: EcoVec<(usize, ContainerRead)>,
}

impl Extent {
    /// What `run`, which started at leaf `start` of its flow and read up to
    /// its leaf `read`, read with the attempts at the page before it;
    /// `at_break` says whether it ends at a forced break before that leaf.
    pub(super) fn of(run: &Run<'_>, read: usize, at_break: bool, start: usize) -> Self {
        let items = &run.flow.items;
        let (before, past) = run.before;
        let stop = (run.leaves.get(read)).map_or(items.len(), |leaf| before.max(leaf.item + 1));
        Self {
            len: stop - start,
            end: past || run.leaves.get(read).is_none(),
            at_break: at_break && stop > start && breaks_before(&items[stop - 1]),
            views: container_views(&run.leaves, &run.dropped, start, stop),
        }
    }

    /// With what a page that starts `by` leaves later read too.
    pub(super) fn add(&mut self, by: usize, other: &Self) {
        let len = by + other.len;
        let there = |views: &[(usize, ContainerRead)], k: usize| {
            views.iter().find(|(i, _)| *i == k).map(|(_, view)| *view)
        };
        // A leaf that one of them read whole is compared whole.
        let mut views = EcoVec::new();
        for (k, view) in &self.views {
            match k.checked_sub(by).filter(|k| *k < other.len) {
                None => views.push((*k, *view)),
                Some(i) => {
                    views.extend(there(&other.views, i).map(|with| (*k, view.merge(with))));
                }
            }
        }
        for (i, view) in &other.views {
            if by + i >= self.len {
                views.push((by + i, *view));
            }
        }
        self.at_break = match self.len.cmp(&len) {
            std::cmp::Ordering::Less => other.at_break,
            std::cmp::Ordering::Equal => self.at_break && other.at_break,
            std::cmp::Ordering::Greater => self.at_break,
        };
        self.len = self.len.max(len);
        self.end |= other.end;
        self.views = views;
    }
}

/// The part of a flow that a page or a window read, to tell whether another
/// flow has the same there.
struct Stretch {
    items: Vec<Item>,
    read: Extent,
    /// The boundary after the last leaf, with the floats anchored there
    /// (SPEC §7.5), when it was read.
    end: Option<(Boundary, EcoVec<Arc<Float>>, EcoVec<Beside>)>,
}

impl Stretch {
    /// What `read` says of `flow` from its leaf `start` on.
    fn of(flow: &Flow, start: usize, read: Extent) -> Self {
        Self {
            items: flow.items[start..start + read.len].to_vec(),
            end: (read.end).then(|| (flow.end.clone(), flow.floats.clone(), flow.beside.clone())),
            read,
        }
    }

    /// Whether `flow` has the same from its leaf `start` on.
    fn matches(&self, flow: &Flow, start: usize) -> bool {
        let stop = start + self.items.len();
        if stop > flow.items.len() {
            return false;
        }
        let read = &flow.items[start..stop];
        let at_break = self.read.at_break;
        let (read, own, tail) = match (at_break, read.split_last(), self.items.split_last()) {
            (true, Some((a, read)), Some((b, own))) => (read, own, same_at_break(a, b)),
            _ => (read, &self.items[..], true),
        };
        let views = &self.read.views;
        let same = tail
            && if views.is_empty() {
                read.iter().zip(own).all(|(a, b)| a.same(b))
            } else {
                read.iter().zip(own).enumerate().all(|(k, (a, b))| {
                    match views.iter().find(|(i, _)| *i == k) {
                        Some(&(_, view)) => same_within(a, b, view),
                        None => a.same(b),
                    }
                })
            };
        same && self.end.as_ref().is_none_or(|(end, floats, beside)| {
            stop == flow.items.len()
                && flow.end == *end
                && flow.floats == *floats
                && flow.beside == *beside
        })
    }
}

/// The end that a search over the pages ahead chose for a page
/// ([`super::lookahead`]), with everything it was chosen by: the layout part
/// of the flow state coming into the page, the setup of the pages it looked
/// at, and what they read of the flow.
pub(super) struct Window {
    /// Where the page starts, but for its leaf.
    part: LayoutPart,
    /// The setups of the pages it looked at, in order.
    frames: Vec<Frame>,
    /// Whether one of them may depend on the side its page is on
    /// ([`PageOut::sided`]).
    sided: bool,
    /// What they read of the flow, and of the flows of masters whose bodies
    /// have other sizes, each with a page of the window that is on such a
    /// master, 0 for the first page's own flow.
    stretches: Vec<(usize, Stretch)>,
    /// Where the page ends ([`PageRequest::end`]).
    pub(super) end: Option<usize>,
}

/// What the pages of a window read of one flow: a page of the window that
/// starts in it at the leaf where the window does, by its index, and the
/// extent from that leaf on.
pub(super) type FlowRead = (usize, Start, Extent);

impl Window {
    pub(super) fn new(
        part: &LayoutPart,
        frames: Vec<Frame>,
        sided: bool,
        reads: Vec<FlowRead>,
        end: Option<usize>,
    ) -> Self {
        let mut part = part.clone();
        part.state.item = 0;
        let stretches = (reads.into_iter())
            .map(|(page, start, read)| {
                let stretch = Stretch::of(&start.flow, start.part.state.item, read);
                (page, stretch)
            })
            .collect();
        Self {
            part,
            frames,
            sided,
            stretches,
            end,
        }
    }

    /// Whether the page that starts at `part` has this window, `setup` giving
    /// each page from it on, by its index, as it would start at the same leaf.
    fn matches(&self, part: &LayoutPart, setup: &mut dyn FnMut(usize) -> Start) -> bool {
        same_state(&self.part.state, &part.state)
            && self.part.queue == part.queue
            && self.part.floats == part.floats
            && (self.frames.iter().enumerate())
                .all(|(i, own)| own.same(&setup(i).frame, self.sided))
            && (self.stretches.iter()).all(|(i, stretch)| {
                let start = setup(*i);
                stretch.matches(&start.flow, start.part.state.item)
            })
    }
}

/// Whether the two are equal but for their leaves.
fn same_state(a: &State, b: &State) -> bool {
    a.line == b.line
        && a.width == b.width
        && a.start == b.start
        && a.band == b.band
        && a.container == b.container
        && a.slots == b.slots
        && a.sets == b.sets
}

/// How many runs of the page builder the cache remembers to follow.
const RUNS: usize = 8;

/// What each line a page's builder read reserves at the page's foot, by
/// its leaf counted from the page's first and its line.
pub(super) type Reserves = Arc<[(usize, usize, Abs)]>;

pub(super) struct Entry {
    /// The state the page started at, but for its leaf.
    state: State,
    /// The notes carried over to the page (SPEC §7.8).
    queue: EcoVec<Carried>,
    /// The floats waiting for the page (SPEC §7.5), and what its master
    /// gives them.
    floats: EcoVec<Waiting>,
    limits: Limits,
    /// The width of the page's margin column (SPEC §7.6), its gap from
    /// the body and whether it is in the outer margin, which the blocks
    /// that reach into it take in (SPEC §7.1).
    margin: Option<Abs>,
    margin_gap: Abs,
    margin_outer: bool,
    /// The body's baseline grid (SPEC §7.3).
    grid: Option<BaselineGrid>,
    /// The step of its notes' grid.
    note_grid: Option<Abs>,
    /// Where the page's layout depends on its side, the side its outer
    /// margin and its margin column are on (SPEC §7.6, §7.7): a page that
    /// places a `wrap` float against its inner or outer side, or a margin
    /// figure that reaches into the body. A page that does not is found
    /// on either side, so that a mirrored page keeps its body (§2.3).
    sided: Option<(bool, bool)>,
    /// Whether it ends its spread ([`PageRequest::ends_spread`]).
    ends_spread: bool,
    /// Whether it dropped the spaces before the flow's first leaf
    /// ([`PageRequest::drops_start`]).
    drops_start: bool,
    /// The width of the body the page's flow was built for
    /// ([`PageRequest::body`]).
    body: Abs,
    /// How it aligned its slide ([`PageRequest::align`]).
    align: Option<SlideAlign>,
    /// Where it set the content of its slide's areas
    /// ([`PageRequest::area_tops`]).
    area_tops: EcoVec<Aligned>,
    /// The end it was told to take ([`PageRequest::end`]).
    told: Option<usize>,
    /// What the builder read of the flow.
    stretch: Stretch,
    /// What each line the builder read reserves at the page's foot, by its
    /// leaf counted from the page's first and its line, when a test hook
    /// reserved space.
    reserves: Option<Reserves>,
    out: Arc<PageOut>,
    /// The clock when it was last asked for.
    used: u64,
}

/// How often the cache had a page.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct PageStats {
    /// Pages that were in the cache.
    pub hits: u64,
    /// Pages that were broken and assembled.
    pub misses: u64,
    /// Searches over the pages ahead for where a page ends (SPEC §7.1).
    pub searches: u64,
}

impl PageCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a call of `pages`.
    pub(super) fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// The clock of the last call of `pages`.
    pub(super) fn now(&self) -> u64 {
        self.clock.load(Ordering::Relaxed)
    }

    /// Forgets the pages that no call has asked for in a while: at the
    /// first call to end past each multiple of four calls, so that a call
    /// that a cancellation cut short at one does not skip it, and builds
    /// that run in parallel sweep at the same points whichever ends first.
    pub(super) fn sweep(&self, now: u64) {
        let last = self.swept.load(Ordering::Relaxed);
        if now / 4 > last / 4
            && self
                .swept
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let mut entries = lock(&self.entries);
            for bucket in entries.values_mut() {
                bucket.retain(|e| e.used + MAX_AGE >= now);
            }
            entries.retain(|_, bucket| !bucket.is_empty());
            drop(entries);
            let mut windows = lock(&self.windows);
            for bucket in windows.values_mut() {
                bucket.retain(|(_, used)| used + MAX_AGE >= now);
            }
            windows.retain(|_, bucket| !bucket.is_empty());
            drop(windows);
            self.shared.sweep(now, MAX_AGE);
        }
    }

    /// The runs to follow, newest last.
    pub(super) fn runs(&self) -> Vec<Arc<[RunPage]>> {
        lock(&self.runs).clone()
    }

    /// Remembers a run of the page builder, to follow.
    pub(super) fn record(&self, run: Vec<RunPage>) {
        let mut runs = lock(&self.runs);
        runs.push(run.into());
        let n = runs.len().saturating_sub(RUNS);
        runs.drain(..n);
    }

    /// A page's body: memoised, or made now; with what it is found by.
    /// `follow` is the page an earlier run made after the page before this
    /// one, which is tried first: once a run reaches a state an earlier
    /// run had, with the same flow after it, its pages are those of the
    /// earlier run, found without a key's fingerprint.
    pub(super) fn page(&self, page: &PageRequest<'_>, follow: Option<&RunPage>) -> RunPage {
        let (flow, state, now) = (page.flow, &page.state, page.caches.now);
        if let Some(RunPage { key, out, .. }) = follow
            && page.reserve.is_none()
            && key.0 == page.region
            && key.1 == page.width
            && key.2 == (*state == State::START)
            && let Some(hit) = self.find_out(key, out, page)
        {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return RunPage::new(*key, hit);
        }
        let key = key_of(page);
        if let Some(hit) = self.find(&key, page) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return RunPage::new(key, hit);
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        let (mut out, run, read, at_break) = layout_page(page);
        out.read = Extent::of(&run, read, at_break, state.item);
        let out = Arc::new(out);
        let reserves = page.reserve.map(|f| {
            run.leaves[..read]
                .iter()
                .filter_map(|leaf| {
                    let line = leaf.line.as_ref()?.1;
                    Some((leaf.item - state.item, line, f(leaf.item, line)))
                })
                .collect()
        });
        let entry = Entry {
            state: State {
                item: 0,
                ..state.clone()
            },
            queue: page.queue.iter().cloned().collect(),
            floats: page.floats.iter().cloned().collect(),
            limits: page.limits,
            margin: page.margin,
            margin_gap: page.margin_gap,
            margin_outer: page.margin_outer,
            grid: page.grid,
            note_grid: page.note_grid,
            sided: out.sided.then_some((page.outer_right, page.margin_right)),
            ends_spread: page.ends_spread,
            drops_start: page.drops_start,
            body: page.body,
            align: page.align,
            area_tops: page.area_tops.clone(),
            told: page.end,
            stretch: Stretch::of(flow, state.item, out.read.clone()),
            reserves,
            out: out.clone(),
            used: now,
        };
        lock(&self.entries).entry(key).or_default().push(entry);
        RunPage::new(key, out)
    }

    /// The window of the page asked for, if the cache has it: `follow`, the
    /// one an earlier run had there, or else any, where `any` asks for it.
    pub(super) fn window(
        &self,
        page: &PageRequest<'_>,
        part: &LayoutPart,
        follow: Option<&RunPage>,
        any: bool,
        setup: &mut dyn FnMut(usize) -> Start,
    ) -> Option<Arc<Window>> {
        let now = page.caches.now;
        let mut windows = lock(&self.windows);
        if any {
            let (window, used) = (windows.get_mut(&key_of(page))?.iter_mut())
                .find(|(window, _)| window.matches(part, setup))?;
            *used = (*used).max(now);
            return Some(window.clone());
        }
        let follow = follow?;
        let wanted = follow.window.as_ref()?;
        let key = &follow.key;
        if key.0 != page.region
            || key.1 != page.width
            || key.2 != (page.state == State::START)
            || !wanted.matches(part, setup)
        {
            return None;
        }
        let (window, used) =
            (windows.get_mut(key)?.iter_mut()).find(|(window, _)| Arc::ptr_eq(window, wanted))?;
        *used = (*used).max(now);
        Some(window.clone())
    }

    /// Counts a search over the pages ahead.
    pub(super) fn searched(&self) {
        self.searches.fetch_add(1, Ordering::Relaxed);
    }

    /// Keeps the window of the page asked for.
    pub(super) fn keep(&self, page: &PageRequest<'_>, window: Arc<Window>) {
        let mut windows = lock(&self.windows);
        let bucket = windows.entry(key_of(page)).or_default();
        bucket.push((window, page.caches.now));
    }

    /// The page asked for, if the cache has it. The reserve hook is called
    /// without the cache locked, so that it may build pages with the same
    /// cache.
    fn find(&self, key: &PageKey, page: &PageRequest<'_>) -> Option<Arc<PageOut>> {
        let now = page.caches.now;
        let take = |entry: &mut Entry| {
            // The first pages are laid out on the clock of the last call of
            // `pages`, which a call since may have passed.
            entry.used = entry.used.max(now);
            entry.out.clone()
        };
        let Some(f) = page.reserve else {
            let mut entries = lock(&self.entries);
            let entry = entries
                .get_mut(key)?
                .iter_mut()
                .find(|e| e.reserves.is_none() && e.matches(page))?;
            return Some(take(entry));
        };
        let candidates: Vec<(Arc<PageOut>, Reserves)> = lock(&self.entries)
            .get(key)?
            .iter()
            .filter(|e| e.matches(page))
            .filter_map(|e| Some((e.out.clone(), e.reserves.clone()?)))
            .collect();
        let item = page.state.item;
        let (out, _) = candidates.into_iter().find(|(_, reserves)| {
            reserves
                .iter()
                .all(|&(k, line, reserve)| f(item + k, line) == reserve)
        })?;
        let mut entries = lock(&self.entries);
        let entry = entries
            .get_mut(key)?
            .iter_mut()
            .find(|e| Arc::ptr_eq(&e.out, &out))?;
        Some(take(entry))
    }

    /// The page `out` under `key`, if the cache has it and it is the page
    /// asked for.
    fn find_out(
        &self,
        key: &PageKey,
        out: &Arc<PageOut>,
        page: &PageRequest<'_>,
    ) -> Option<Arc<PageOut>> {
        let mut entries = lock(&self.entries);
        let entry = entries
            .get_mut(key)?
            .iter_mut()
            .find(|e| Arc::ptr_eq(&e.out, out) && e.reserves.is_none() && e.matches(page))?;
        entry.used = entry.used.max(page.caches.now);
        Some(entry.out.clone())
    }

    /// How many top-level blocks the flows of its runs took from earlier
    /// flows, and how many they built (#831).
    pub fn flow_stats(&self) -> FlowStats {
        self.shared.stats()
    }

    /// How often the cache had a page since it was made.
    pub fn stats(&self) -> PageStats {
        PageStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            searches: self.searches.load(Ordering::Relaxed),
        }
    }

    /// The number of pages held.
    pub fn len(&self) -> usize {
        lock(&self.entries).values().map(Vec::len).sum()
    }

    /// Whether no page is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Entry {
    /// Whether the page asked for starts where this one did, and its flow
    /// has, from there on, what this page's builder read, but for what its
    /// lines reserve.
    fn matches(&self, page: &PageRequest<'_>) -> bool {
        let (flow, state) = (page.flow, &page.state);
        let same =
            self.body == page.body && self.told == page.end && same_state(&self.state, state);
        if !same
            || self.queue[..] != *page.queue
            || self.floats[..] != *page.floats
            || self.limits != page.limits
            || self.margin != page.margin
            || self.margin_gap != page.margin_gap
            || self.margin_outer != page.margin_outer
            || self.ends_spread != page.ends_spread
            || self.drops_start != page.drops_start
            || self.grid != page.grid
            || self.align != page.align
            || self.area_tops != page.area_tops
            || self.note_grid != page.note_grid
            || self
                .sided
                .is_some_and(|sides| sides != (page.outer_right, page.margin_right))
        {
            return false;
        }
        self.stretch.matches(flow, state.item)
    }
}

impl RunPage {
    fn new(key: PageKey, out: Arc<PageOut>) -> Self {
        Self {
            key,
            out,
            window: None,
        }
    }
}

/// What a page is found by.
fn key_of(page: &PageRequest<'_>) -> PageKey {
    let state = &page.state;
    let mut start = Fx::default();
    // A page of notes carried over past the end of the flow starts at no
    // leaf.
    let first = page.flow.items.get(state.item);
    start.write_u64(first.map_or(0, |i| i.leaf.fingerprint()));
    start.write_usize(state.line);
    state.band.hash(&mut start);
    state.container.hash(&mut start);
    start.write_usize(page.queue.len());
    start.write_usize(page.floats.len());
    // The body the flow was built for, where a band continues from a page of
    // another width.
    page.body.hash(&mut start);
    (
        page.region,
        page.width,
        *state == State::START,
        start.finish(),
    )
}

/// Whether a page that ends at a forced break before `item` reads of it no
/// more than [`same_at_break`] compares: the boundary before it and the
/// kind of its leaf, a paragraph, a box or an empty block, with no floats
/// anchored there (#1383).
fn breaks_before(item: &Item) -> bool {
    item.floats.is_empty()
        && item.beside.is_empty()
        && !item
            .before
            .parts
            .iter()
            .any(|p| matches!(p, Part::Float(..)))
        && matches!(item.leaf, Leaf::Paragraph(_) | Leaf::Empty | Leaf::Box(_))
}

/// Whether the item `a` after a forced page break is, for the page before
/// the break, the item `b` an earlier page read there (#1383). The page
/// reads the boundary before the item: the padding, borders, spaces and
/// leading of the blocks that end and start there, and whether and how a
/// break there is forced; and whether the item opens a layout container
/// or anchors floats. It does not read the item's leaf, which the next
/// page sets, nor which blocks start there, which the next page draws: so
/// the boxes the boundary opens are compared by their place among its
/// parts, not by what they hold. A break that is not forced reads more,
/// and its page compares the item whole.
fn same_at_break(a: &Item, b: &Item) -> bool {
    let (x, y) = (&a.before, &b.before);
    breaks_before(a)
        && std::mem::discriminant(&a.leaf) == std::mem::discriminant(&b.leaf)
        && a.clears == b.clears
        && a.blank == b.blank
        && x.forced
        && y.forced
        && x.column == y.column
        && x.parity == y.parity
        && x.parts.len() == y.parts.len()
        && x.parts.iter().zip(&y.parts).all(|pair| match pair {
            (Part::Open(..), Part::Open(..)) => true,
            (p, q) => p == q,
        })
}

/// The layout container leaves of the flow from leaf `first` to `stop`
/// that the leaves of a run laid out only in part, by their index from
/// `first`, with what each read of its child flow, its reads merged with
/// those of its layouts the run `dropped`, and of those that found no room
/// for it: a leaf read whole once is compared whole (#1195).
fn container_views(
    leaves: &[super::run::Placed],
    dropped: &[(usize, Option<ContainerRead>)],
    first: usize,
    stop: usize,
) -> EcoVec<(usize, ContainerRead)> {
    let mut views: Vec<(usize, Option<ContainerRead>)> = Vec::new();
    let laid = leaves.iter().filter_map(|leaf| match &leaf.container {
        Some(laid) => Some((leaf.item, laid.read)),
        None => leaf.blocked.map(|read| (leaf.item, Some(read))),
    });
    for (item, read) in laid.chain(dropped.iter().copied()) {
        if item < first || item >= stop {
            continue;
        }
        let k = item - first;
        match views.iter_mut().find(|(i, _)| *i == k) {
            Some((_, view)) => *view = view.zip(read).map(|(a, b)| a.merge(b)),
            None => views.push((k, read)),
        }
    }
    views
        .into_iter()
        .filter_map(|(k, view)| Some((k, view?)))
        .collect()
}

/// Whether leaf `a` of a flow is leaf `b` of a page's, a container's child
/// flow compared only where its layout read it.
fn same_within(a: &Item, b: &Item, view: ContainerRead) -> bool {
    let (Leaf::Container(x), Leaf::Container(y)) = (&a.leaf, &b.leaf) else {
        return a.same(b);
    };
    a.before == b.before
        && a.stack == b.stack
        && a.inside == b.inside
        && a.floats == b.floats
        && a.wraps == b.wraps
        && a.beside == b.beside
        && a.clears == b.clears
        && a.blank == b.blank
        && a.blank_top == b.blank_top
        && a.over == b.over
        && a.closed == b.closed
        && a.fewest == b.fewest
        && (Arc::ptr_eq(x, y) || x.same_within(y, view))
}

impl Debug for PageCache {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageCache")
            .field("pages", &self.len())
            .field("stats", &self.stats())
            .finish()
    }
}

/// Locks a mutex. A thread that panicked while holding it left its map
/// whole: each insertion or removal is one call.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sweep_cut_short_is_made_by_the_next_call() {
        let cache = PageCache::new();
        let swept = |cache: &PageCache| cache.swept.load(Ordering::Relaxed);
        cache.sweep(3);
        assert_eq!(swept(&cache), 0);
        // The call at 4 was cut short before it swept: the next sweeps.
        cache.sweep(5);
        assert_eq!(swept(&cache), 5);
        cache.sweep(7);
        assert_eq!(swept(&cache), 5);
        cache.sweep(8);
        assert_eq!(swept(&cache), 8);
    }
}
