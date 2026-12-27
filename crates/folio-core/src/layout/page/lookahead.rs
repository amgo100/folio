//! Page ends chosen by looking a few pages ahead (SPEC §7.1, D-2103-1).
//!
//! The cheapest end of a page alone, its *forward* end, may leave the pages
//! after it badly broken: a figure that just misses the foot of the next
//! page leaves it half empty. So the page builder looks at the pages after
//! a page too, [`WINDOW`] of them with it, and ends the page where the
//! cheapest path over them does.
//!
//! **The forward path** is laid out first, through the page cache: each page
//! at its forward end, to the end of the window, a forced break or the end
//! of the flow. Where its pages cost no more than [`GAIN`] in all, no path
//! can be better by that much, and the page takes its forward end: most
//! pages do, and their forward pages are those the next pages need.
//!
//! **The search** breaks a page once for each state it may start from, which
//! gives every place it may end at with what that costs and the state it
//! leaves ([`tries`]), and goes on with the cheapest path so far until none
//! left can be cheaper than the best one through the window. A path is
//! allowed where the constraints it goes against cost no more in all than
//! those of the forward path, and it is taken where it costs at least
//! [`GAIN`] less. Of paths that cost the same, one whose first page takes
//! its forward end is taken first, then the one whose first page ends
//! latest.
//!
//! **What it depends on** is the layout part of the flow state coming into
//! the page, the setups of the pages of the window and what they read of the
//! flow: never on what an earlier run chose, so that two runs that reach
//! equal states over the same flow break the rest alike (SPEC §2.3). The
//! page cache keeps each end chosen by a search with those
//! ([`Window`](super::cache::Window)). What the search tried is kept for the
//! run of the page builder alone, by the page and the state.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::hash::Hasher;
use std::rc::Rc;
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Size};

use super::super::flow::{Caches, Flow};
use super::super::master::{BaselineGrid, Extend, PageMaster};
use super::cache::{Extent, FlowRead, PageCache, RunPage, Window};
use super::floats::Limits;
use super::run::{self, End, Known, PageRequest, Toll};
use super::{LayoutPart, PageOut, State};
use crate::hash::Fx;

/// How many pages a page's end is chosen over, the page among them.
const WINDOW: usize = 4;

/// How much less than the forward path a path must cost to be taken: with
/// less to gain, pages stay where they are, those before an edit too.
const GAIN: f64 = 10.0;

/// What each page of a path costs beside its break, its paper: the share of
/// it that a page leaves empty counts again ([`Toll`]). It counts whole where
/// paths end after different numbers of pages, at a forced break or the end
/// of the flow.
pub(super) const PAGE: f64 = 100.0;

/// How many states a search breaks a page from at the most. It then takes
/// the best path it has.
const MOST: usize = 1_000;

/// The setup of a page: what its master gives its body, and its side.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Frame {
    pub(super) region: Size,
    pub(super) width: Abs,
    pub(super) body: Abs,
    pub(super) limits: Limits,
    pub(super) margin: Option<Abs>,
    pub(super) margin_right: bool,
    pub(super) margin_gap: Abs,
    pub(super) margin_outer: bool,
    pub(super) grid: Option<BaselineGrid>,
    pub(super) note_grid: Option<Abs>,
    pub(super) outer_right: bool,
    pub(super) ends_spread: bool,
}

impl Frame {
    /// The page that starts at `part` of `flow`.
    pub(super) fn request<'a>(
        &self,
        flow: &'a Flow,
        caches: Caches<'a>,
        known: Option<&'a Known>,
        part: &'a LayoutPart,
    ) -> PageRequest<'a> {
        PageRequest {
            flow,
            caches,
            region: self.region,
            full: self.region.height,
            state: part.state.clone(),
            queue: &part.queue,
            width: self.width,
            body: self.body,
            reserve: None,
            floats: &part.floats,
            limits: self.limits,
            margin: self.margin,
            margin_right: self.margin_right,
            margin_gap: self.margin_gap,
            margin_outer: self.margin_outer,
            grid: self.grid,
            note_grid: self.note_grid,
            note: false,
            sought: None,
            places_notes: true,
            in_container: false,
            in_note: false,
            outer_right: self.outer_right,
            ends_spread: self.ends_spread,
            drops_start: false,
            container_floats: None,
            column_breaks: false,
            row_breaks: true,
            until: None,
            end: None,
            taller: None,
            align: None,
            area_grid: None,
            area_tops: Default::default(),
            known,
        }
    }

    /// Whether the two are the same, but for the side of the page where
    /// what it holds does not depend on it.
    pub(super) fn same(&self, other: &Self, sided: bool) -> bool {
        if sided {
            return self == other;
        }
        *self
            == Self {
                margin_right: self.margin_right,
                outer_right: self.outer_right,
                ..other.clone()
            }
    }
}

/// Where a page starts, in the flow of its master's body, and its setup.
#[derive(Clone)]
pub(super) struct Start {
    /// The index of the flow, and the flow.
    pub(super) at: usize,
    pub(super) flow: Rc<Flow>,
    pub(super) part: LayoutPart,
    /// The page's master, and what it gives its body.
    pub(super) master: PageMaster,
    pub(super) frame: Frame,
}

impl Start {
    /// The page, for the search over the pages ahead.
    fn request<'s>(&'s self, caches: Caches<'s>, known: &'s Known) -> PageRequest<'s> {
        (self.frame).request(&self.flow, caches, Some(known), &self.part)
    }
}

/// What prepares a page, by its index, that starts at a state of the flow
/// with an index: it finds the state in the flow of the page's master. An edit
/// stops it (SPEC §2.3).
pub(super) type Prepare<'p> = dyn FnMut(usize, usize, LayoutPart) -> Start + 'p;

/// The runs of the page builder before this one, to follow: a page found
/// there is followed by the page after it in that run, tried first (SPEC
/// §2.3).
pub(super) struct Runs {
    runs: Vec<Arc<[RunPage]>>,
    /// Where each page is among them.
    places: HashMap<*const PageOut, (usize, usize)>,
}

impl Runs {
    pub(super) fn new(runs: Vec<Arc<[RunPage]>>) -> Self {
        let places = runs
            .iter()
            .enumerate()
            .flat_map(|(r, run)| {
                run.iter()
                    .enumerate()
                    .map(move |(p, page)| (Arc::as_ptr(&page.out), (r, p)))
            })
            .collect();
        Self { runs, places }
    }

    /// The page after `out`.
    pub(super) fn after(&self, out: &Arc<PageOut>) -> Option<&RunPage> {
        let &(r, p) = self.places.get(&Arc::as_ptr(out))?;
        self.runs[r].get(p + 1)
    }
}

/// A page of the forward path.
struct Step {
    start: Start,
    page: RunPage,
    /// Whether the path ends with it.
    closes: bool,
}

/// Where a page may end, from one state.
struct Tries {
    /// The forward end first, as `None`, then the others by how many leaves
    /// the page takes.
    ways: Vec<Way>,
    read: Extent,
    /// Whether the page may depend on its side.
    sided: bool,
}

struct Way {
    end: Option<usize>,
    toll: Toll,
    next: LayoutPart,
    closes: bool,
}

/// A path to a state.
#[derive(Debug, Copy, Clone)]
struct Path {
    /// What a path that goes on from it costs at least.
    least: f64,
    /// What its pages cost, without the constraints they go against.
    total: f64,
    /// What the constraints its pages go against cost.
    hard: f64,
    /// Where its first page ends.
    end: Option<usize>,
    /// The state, by its index in [`Nodes`].
    node: usize,
}

impl Path {
    /// Whether it is as good as `other`, to the same state, in every way.
    fn beats(&self, other: &Self) -> bool {
        self.hard <= other.hard
            && (self.total < other.total
                || self.total == other.total && rank(self.end) >= rank(other.end))
    }

    /// Whether it is that, and better in one.
    fn better(&self, other: &Self) -> bool {
        self.beats(other) && !other.beats(self)
    }
}

/// The order in which paths are gone on with: the one that may cost the
/// least first, then the one whose first page is taken first, then the one
/// that breaks the fewest constraints, then the one whose state was reached
/// first.
impl Ord for Path {
    fn cmp(&self, other: &Self) -> Ordering {
        (other.least.total_cmp(&self.least))
            .then_with(|| rank(self.end).cmp(&rank(other.end)))
            .then_with(|| other.hard.total_cmp(&self.hard))
            .then_with(|| other.node.cmp(&self.node))
            .then_with(|| other.total.total_cmp(&self.total))
    }
}

impl PartialOrd for Path {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Path {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Path {}

/// The states that the paths of a search have reached.
#[derive(Default)]
struct Nodes {
    all: Vec<Node>,
    places: HashMap<u64, Vec<usize>>,
}

struct Node {
    /// How many pages lead to it.
    depth: usize,
    /// The state, in the flow with this index, as the page before left it.
    at: usize,
    part: LayoutPart,
    /// The page that starts at it, once a path has gone on from it.
    start: Option<Rc<Start>>,
    /// The best paths to it: none beats another.
    paths: Vec<Path>,
}

impl Nodes {
    /// The state `part` of flow `at` after `depth` pages.
    fn reach(&mut self, depth: usize, at: usize, part: LayoutPart) -> usize {
        let Self { all, places } = self;
        let bucket = places.entry(digest(depth, &part)).or_default();
        let known = bucket.iter().find(|&&i| {
            let node = &all[i];
            node.depth == depth && node.at == at && node.part == part
        });
        if let Some(&known) = known {
            return known;
        }
        bucket.push(all.len());
        all.push(Node {
            depth,
            at,
            part,
            start: None,
            paths: Vec::new(),
        });
        all.len() - 1
    }

    fn start(
        &mut self,
        node: usize,
        prepare: impl FnOnce(usize, LayoutPart) -> Start,
    ) -> Rc<Start> {
        let node = &mut self.all[node];
        (node.start)
            .get_or_insert_with(|| Rc::new(prepare(node.at, node.part.clone())))
            .clone()
    }
}

/// A quick hash of a state after `depth` pages: of its place in the flow and
/// how much waits, not of the notes and floats that do.
fn digest(depth: usize, part: &LayoutPart) -> u64 {
    let mut hash = Fx::default();
    hash.write_usize(depth);
    hash.write_usize(part.state.item);
    hash.write_usize(part.state.line);
    hash.write_usize(part.state.start);
    hash.write_usize(part.queue.len());
    hash.write_usize(part.floats.len());
    hash.finish()
}

/// Which first page is taken of paths that cost the same: the highest.
fn rank(end: Option<usize>) -> usize {
    end.unwrap_or(usize::MAX)
}

/// The search over the pages ahead, in one run of the page builder.
pub(super) struct Lookahead<'a> {
    cache: &'a PageCache,
    caches: Caches<'a>,
    runs: &'a Runs,
    /// The bands read and the floats laid out on the pages tried.
    known: &'a Known,
    /// The forward path from the page asked for last.
    chain: VecDeque<Step>,
    /// What each page tried gave, by its index and where it starts.
    tries: HashMap<usize, HashMap<u64, Vec<Tried>>>,
}

/// What a page gave, with the flow and the state it started from.
type Tried = (usize, LayoutPart, Rc<Tries>);

/// Page `i` after page `n`, which starts at `start`, as it would start at the
/// same leaf: its setup, and that leaf in the flow of its master.
fn setup(n: usize, start: &Start, i: usize, prepare: &mut Prepare<'_>) -> Start {
    if i == 0 {
        return start.clone();
    }
    let state = State {
        item: start.part.state.item,
        ..State::START
    };
    let part = LayoutPart {
        state,
        queue: EcoVec::new(),
        floats: EcoVec::new(),
    };
    prepare(n + i, start.at, part)
}

/// What the pages of a window read of each flow they stand in.
struct Reads {
    flows: Vec<FlowRead>,
    /// Whether a page stands in a flow that no page of the window starts in
    /// at the window's leaf: then what they read is not known by the leaf.
    lost: bool,
}

impl Reads {
    /// Page `i` of the window, which starts at `from`, read `read`; `setup`
    /// gives it as it would start at the window's leaf.
    fn add(&mut self, i: usize, from: &Start, read: &Extent, setup: impl FnOnce() -> Start) {
        let known = self.flows.iter().position(|(_, own, _)| own.at == from.at);
        let known = known.or_else(|| {
            let start = setup();
            (start.at == from.at).then(|| {
                self.flows.push((i, start, Extent::default()));
                self.flows.len() - 1
            })
        });
        let Some((_, start, extent)) = known.map(|k| &mut self.flows[k]) else {
            self.lost = true;
            return;
        };
        match from.part.state.item.checked_sub(start.part.state.item) {
            Some(by) => extent.add(by, read),
            None => self.lost = true,
        }
    }
}

impl<'a> Lookahead<'a> {
    pub(super) fn new(
        cache: &'a PageCache,
        caches: Caches<'a>,
        runs: &'a Runs,
        known: &'a Known,
    ) -> Self {
        Self {
            cache,
            caches,
            runs,
            known,
            chain: VecDeque::new(),
            tries: HashMap::new(),
        }
    }

    /// Page `n` of the document, which starts at `start`, broken where the
    /// cheapest path over the pages of its window ends it; `follow` is the
    /// page an earlier run had there. `prepare` prepares the pages after it.
    pub(super) fn page(
        &mut self,
        n: usize,
        start: &Start,
        follow: Option<&RunPage>,
        prepare: &mut Prepare<'_>,
    ) -> RunPage {
        let (cache, caches, known) = (self.cache, self.caches, self.known);
        known.forget(start.part.state.item);
        self.tries.retain(|at, _| *at >= n);
        let front = self.chain.front().map(|step| &step.start);
        if front.is_some_and(|front| {
            front.at != start.at || front.part != start.part || front.frame != start.frame
        }) {
            self.chain.clear();
        }
        let request = start.request(caches, known);
        let mut window = cache.window(&request, &start.part, follow, false, &mut |i| {
            setup(n, start, i, prepare)
        });
        if window.is_none() {
            self.extend(n, start, follow, prepare);
            let soft: f64 = self
                .chain
                .iter()
                .map(|s| s.page.out.toll.soft(s.closes))
                .sum();
            if soft > GAIN {
                let found = cache.window(&request, &start.part, None, true, &mut |i| {
                    setup(n, start, i, prepare)
                });
                window = Some(found.unwrap_or_else(|| self.search(n, start, prepare)));
            }
        }
        let end = window.as_ref().and_then(|window| window.end);
        let forward = self.chain.pop_front().filter(|_| end.is_none());
        let page = match forward {
            Some(step) => step.page,
            None => {
                self.chain.clear();
                cache.page(&PageRequest { end, ..request }, follow)
            }
        };
        // A page the search broke ends as it found.
        debug_assert!(self.found(n, start, end).is_none_or(|(toll, next)| {
            toll == page.out.toll && next == after(&start.part, &page.out)
        }));
        RunPage { window, ..page }
    }

    /// What the search found of page `n`, which starts at `start`, where it
    /// takes `end`: what it costs and what it leaves.
    fn found(&self, n: usize, start: &Start, end: Option<usize>) -> Option<(Toll, LayoutPart)> {
        let known = self.tries.get(&n)?.get(&digest(0, &start.part))?;
        let (.., tries) =
            (known.iter()).find(|(at, part, _)| *at == start.at && *part == start.part)?;
        let way = tries.ways.iter().find(|way| way.end == end)?;
        Some((way.toll, way.next.clone()))
    }

    /// Lays out the forward path from page `n` on, as far as the window
    /// goes, where it is not laid out yet.
    fn extend(
        &mut self,
        n: usize,
        start: &Start,
        follow: Option<&RunPage>,
        prepare: &mut Prepare<'_>,
    ) {
        while self.chain.len() < WINDOW {
            let (start, follow) = match self.chain.back() {
                None => (start.clone(), follow),
                Some(step) if step.closes => break,
                Some(step) => {
                    let next = after(&step.start.part, &step.page.out);
                    let start = prepare(n + self.chain.len(), step.start.at, next);
                    (start, self.runs.after(&step.page.out))
                }
            };
            let request = start.request(self.caches, self.known);
            let page = self.cache.page(&request, follow);
            let next = after(&start.part, &page.out);
            // A page that leaves everything as it was is followed by no
            // other (#836).
            let closes = closes(&start.flow, page.out.stops, &next) || next == start.part;
            self.chain.push_back(Step {
                start,
                page,
                closes,
            });
        }
    }

    /// Finds the cheapest path from page `n`, which starts at `start`, and
    /// keeps where it ends the page in the page cache.
    fn search(&mut self, n: usize, start: &Start, prepare: &mut Prepare<'_>) -> Arc<Window> {
        self.cache.searched();
        let (mut most, mut total) = (0.0, 0.0);
        let mut reads = Reads {
            flows: vec![(0, start.clone(), Extent::default())],
            lost: false,
        };
        let mut sided = false;
        let mut frames = Vec::new();
        for (i, step) in self.chain.iter().enumerate() {
            let out = &step.page.out;
            most += out.toll.hard();
            total += out.toll.soft(step.closes) + PAGE;
            sided |= out.sided;
            frames.push(step.start.frame.clone());
            reads.add(i, &step.start, &out.read, || setup(n, start, i, prepare));
        }
        // The fewest pages a path may take, as no path is expected to end two
        // pages before the forward one.
        let least = match self.chain.back() {
            Some(step) if step.closes => self.chain.len() - 1,
            _ => WINDOW,
        };
        // The best path so far: at least `GAIN` cheaper than the forward one.
        let mut best = total - GAIN;
        let mut found: Option<Option<usize>> = None;
        let mut nodes = Nodes::default();
        let mut paths = BinaryHeap::new();
        paths.push(Path {
            least: 0.0,
            total: 0.0,
            hard: 0.0,
            end: None,
            node: nodes.reach(0, start.at, start.part.clone()),
        });
        let mut tried = 0;
        while let Some(path) = paths.pop() {
            if path.least > best || tried == MOST {
                break;
            }
            let Node {
                depth,
                paths: known,
                ..
            } = &nodes.all[path.node];
            let depth = *depth;
            // One as good has come here since.
            if known.iter().any(|known| known.better(&path)) {
                continue;
            }
            tried += 1;
            let from = nodes.start(path.node, |at, part| match depth {
                0 => start.clone(),
                _ => prepare(n + depth, at, part),
            });
            let tries = self.tries(n + depth, &from);
            sided |= tries.sided;
            if frames.len() <= depth {
                frames.push(from.frame.clone());
            }
            reads.add(depth, &from, &tries.read, || {
                setup(n, start, depth, prepare)
            });
            for way in &tries.ways {
                let total = path.total + way.toll.soft(way.closes) + PAGE;
                let hard = path.hard + way.toll.hard();
                let end = if depth == 0 { way.end } else { path.end };
                let last = way.closes || depth + 1 == WINDOW;
                // The pages after it cost that much at least.
                let more = if last {
                    0
                } else {
                    least.saturating_sub(depth + 1).max(1)
                };
                let least = total + more as f64 * PAGE;
                if hard > most || least > best {
                    continue;
                }
                if last {
                    if total < best || found.is_none_or(|known| rank(end) > rank(known)) {
                        best = total;
                        found = Some(end);
                    }
                    continue;
                }
                let node = nodes.reach(depth + 1, from.at, way.next.clone());
                let path = Path {
                    least,
                    total,
                    hard,
                    end,
                    node,
                };
                let known = &mut nodes.all[node].paths;
                if !known.iter().any(|known| known.beats(&path)) {
                    known.retain(|known| !path.beats(known));
                    known.push(path);
                    paths.push(path);
                }
            }
        }
        let end = found.flatten();
        let lost = reads.lost;
        let window = Window::new(&start.part, frames, sided, reads.flows, end);
        let window = Arc::new(window);
        if !lost {
            let request = start.request(self.caches, self.known);
            self.cache.keep(&request, window.clone());
        }
        window
    }

    /// Where page `n` may end from `start`, breaking it once.
    fn tries(&mut self, n: usize, start: &Start) -> Rc<Tries> {
        let page = self.tries.entry(n).or_default();
        let known = page.entry(digest(0, &start.part)).or_default();
        if let Some((.., tries)) = known
            .iter()
            .find(|(at, part, _)| *at == start.at && *part == start.part)
        {
            return tries.clone();
        }
        let request = start.request(self.caches, self.known);
        let tries = Rc::new(tries(&request, &start.part));
        // The forward end is that of the forward path's page.
        debug_assert!((self.chain.iter()).all(|step| step.start.part != start.part
            || step.start.at != start.at
            || step.start.frame != start.frame
            || after(&start.part, &step.page.out) == tries.ways[0].next),);
        known.push((start.at, start.part.clone(), tries.clone()));
        tries
    }
}

/// Where the page that starts at `part` may end: broken once, but where the
/// place of a float written among its lines depends on where it ends.
fn tries(page: &PageRequest<'_>, part: &LayoutPart) -> Tries {
    let start = page.state.item;
    let mut ends: Vec<End> = Vec::new();
    let forward = run::attempt(page, &[], run::is_first(page), Some(&mut ends));
    let taken = forward.found.end;
    // A `wrap` float stands beside a paragraph as a whole, whose lines may be
    // on both sides of an end: each end is then a page of its own.
    let wraps = forward.wraps;
    let mut read = Extent::of(&forward.run, forward.read(), forward.at_break(), start);
    let mut sided = wraps || !forward.run.bleeds.is_empty();
    let mut ways = Vec::new();
    let mut add = |end: Option<usize>, toll: Toll, stops: bool, next: LayoutPart| {
        // One that makes no progress goes nowhere.
        if end.is_none() || next != *part {
            let closes = closes(page.flow, stops, &next);
            ways.push(Way {
                end,
                toll,
                next,
                closes,
            });
        }
    };
    let stops = forward.stops();
    if forward.past.is_some() {
        let (settled, _) = run::settle(page);
        read.add(0, &Extent::of(&settled.run, settled.read(), false, start));
        add(
            None,
            settled.found.toll,
            settled.stops(),
            settled.next(page),
        );
    } else {
        add(None, forward.found.toll, stops, forward.next(page));
    }
    // A page that reaches a forced break ends there: another end would only
    // take a page more.
    if !stops {
        for End { end, toll, next } in ends {
            if wraps {
                let page = PageRequest {
                    end: Some(end),
                    state: page.state.clone(),
                    area_tops: page.area_tops.clone(),
                    ..*page
                };
                let (settled, _) = run::settle(&page);
                read.add(0, &Extent::of(&settled.run, settled.read(), false, start));
                add(
                    Some(end),
                    settled.found.toll,
                    settled.stops(),
                    settled.next(&page),
                );
            } else if end != taken {
                add(Some(end), toll, false, next);
            }
        }
    }
    let items = &page.flow.items[start..start + read.len];
    sided |= (items.iter()).any(|item| item.stack.iter().any(|(b, _)| b.extend != Extend::None));
    Tries { ways, read, sided }
}

/// What the page after `out`, which starts at `part`, starts from.
pub(super) fn after(part: &LayoutPart, out: &PageOut) -> LayoutPart {
    LayoutPart {
        state: State {
            item: part.state.item + out.next.item,
            ..out.next.clone()
        },
        queue: out.queue.clone(),
        floats: out.floats.clone(),
    }
}

/// Whether a path ends with a page that leaves `next`: at a forced break of
/// the flow, which `stops` says it is at, or once the flow has ended and
/// nothing waits. A page of floats that waited past a forced break ends at it
/// too: what follows may be a blank page, or a page of another master.
fn closes(flow: &Flow, stops: bool, next: &LayoutPart) -> bool {
    let state = &next.state;
    if state.item < flow.items.len() {
        let starts = state.line == 0 && state.band.is_empty() && state.container.is_none();
        stops || starts && flow.boundary(state.item).forced
    } else {
        next.queue.is_empty() && next.floats.is_empty()
    }
}
