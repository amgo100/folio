//! The page cache ([`PageCache`]): pages broken and assembled, memoised.

use std::collections::HashMap;
use std::fmt::{self, Debug, Formatter};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ecow::EcoVec;
use folio_component::{Abs, Fragment, Location};

use super::super::flow::{Boundary, Item, Shared};
use super::super::footnote::Carried;
use super::super::master::PageMaster;
use super::run::{PageRequest, layout_page};
use super::{MAX_AGE, PageOut, State, dress};
use crate::hash::Fx;

/// Pages broken and assembled, memoised.
///
/// The key is what decides a page: the master, the width of the page's
/// region, the state coming into the page (whether it is the first page,
/// whose leading spaces are kept, and where in the flow it starts: at a
/// leaf, or at a line of a paragraph broken at a width), and the leaves
/// and boundaries its builder read, from its first leaf to the boundary
/// after the last line it considered, with what those lines reserve at the
/// page's foot. Pages are found by their master, region width, first-page
/// flag, first leaf and line, then checked against the rest of the key.
/// Shared by every handle of the database.
#[derive(Default)]
pub struct PageCache {
    entries: Mutex<HashMap<PageKey, Vec<Entry>>>,
    /// The paragraphs and blocks of recent flows, shared so that the same
    /// one in the next flow is the same `Arc`.
    pub(super) shared: Shared,
    /// Counts the calls of `pages`.
    clock: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
}

/// What a page is found by: its master, its region's width, whether it is
/// the first page, and a fingerprint of the leaf and line it starts at.
pub(super) type PageKey = (PageMaster, Abs, bool, u64);

/// What each line a page's builder read reserves at the page's foot, by
/// its leaf counted from the page's first and its line.
pub(super) type Reserves = Arc<[(usize, usize, Abs)]>;

pub(super) struct Entry {
    /// The state the page started at, but for its leaf.
    state: State,
    /// The notes carried over to the page (SPEC §7.8).
    queue: EcoVec<Carried>,
    /// The leaves of the flow the builder read.
    items: Vec<Item>,
    /// The boundary after the last leaf, when the builder read it.
    end: Option<Boundary>,
    /// What each line the builder read reserves at the page's foot, by its
    /// leaf counted from the page's first and its line, when a test hook
    /// reserved space.
    reserves: Option<Reserves>,
    out: Arc<PageOut>,
    /// The page as last dressed, and the root it was dressed for.
    dressed: (Location, Fragment),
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

    /// Forgets the pages that no call has asked for in a while.
    pub(super) fn sweep(&self, now: u64) {
        if now.is_multiple_of(4) {
            let mut entries = lock(&self.entries);
            for bucket in entries.values_mut() {
                bucket.retain(|e| e.used + MAX_AGE >= now);
            }
            entries.retain(|_, bucket| !bucket.is_empty());
            drop(entries);
            self.shared.sweep(now, MAX_AGE);
        }
    }

    /// A page: memoised, or made now; with its fragment dressed as a box
    /// of `root`.
    pub(super) fn page(&self, page: &PageRequest<'_>, root: Location) -> (Arc<PageOut>, Fragment) {
        let (flow, state, now) = (page.flow, &page.state, page.caches.now);
        let mut start = Fx::default();
        // A page of notes carried over past the end of the flow starts at
        // no leaf.
        start.write_u64(
            flow.items
                .get(state.item)
                .map_or(0, |i| i.leaf.fingerprint()),
        );
        start.write_usize(state.line);
        state.band.hash(&mut start);
        start.write_usize(page.queue.len());
        // The body the flow was built for, where a band continues from a
        // page of another width.
        page.body.hash(&mut start);
        let key = (
            page.master,
            page.width,
            *state == State::START,
            start.finish(),
        );
        if let Some(hit) = self.find(&key, page, root) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return hit;
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        let (out, run, read) = layout_page(page);
        let out = Arc::new(out);
        let dressed = dress(&out.fragment, root);
        let n = flow.items.len();
        let stop = run.leaves.get(read).map_or(n, |leaf| leaf.item + 1);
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
            items: flow.items[state.item..stop].to_vec(),
            end: run.leaves.get(read).is_none().then(|| flow.end.clone()),
            reserves,
            out: out.clone(),
            dressed: (root, dressed.clone()),
            used: now,
        };
        lock(&self.entries).entry(key).or_default().push(entry);
        (out, dressed)
    }

    /// The page asked for, if the cache has it, dressed as a box of
    /// `root`. The reserve hook is called without the cache locked, so
    /// that it may build pages with the same cache.
    fn find(
        &self,
        key: &PageKey,
        page: &PageRequest<'_>,
        root: Location,
    ) -> Option<(Arc<PageOut>, Fragment)> {
        let now = page.caches.now;
        let take = |entry: &mut Entry| {
            // The first pages are laid out on the clock of the last call of
            // `pages`, which a call since may have passed.
            entry.used = entry.used.max(now);
            if entry.dressed.0 != root {
                entry.dressed = (root, dress(&entry.out.fragment, root));
            }
            (entry.out.clone(), entry.dressed.1.clone())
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

    /// How often the cache had a page since it was made.
    pub fn stats(&self) -> PageStats {
        PageStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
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
        let same = self.state.line == state.line
            && self.state.width == state.width
            && self.state.band == state.band;
        if !same || self.queue[..] != *page.queue {
            return false;
        }
        let stop = state.item + self.items.len();
        if stop > flow.items.len() || flow.items[state.item..stop] != self.items[..] {
            return false;
        }
        self.end
            .as_ref()
            .is_none_or(|end| stop == flow.items.len() && flow.end == *end)
    }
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
