//! Memoised, parallel shaping (SPEC §2.3).

use std::collections::HashMap;
use std::fmt::{self, Debug, Formatter};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, mpsc};

use rayon::prelude::*;
use rayon::{ThreadPool, ThreadPoolBuilder};

use crate::paragraph::{Paragraph, Shaped, shape};
use crate::shape::TextFont;

/// How many calls of [`Cache::shape_all`] a shaped paragraph is kept
/// without being asked for.
const MAX_AGE: u64 = 32;

/// The hasher of the maps keyed by paragraphs: their text is long, and
/// the keys come from the document, not from an attacker of the process.
type Fast = foldhash::fast::RandomState;

/// How long a call waits for another call's paragraph before it checks
/// for cancellation again (SPEC §2.3).
const WAIT_SLICE: std::time::Duration = std::time::Duration::from_millis(5);

/// The most results of [`Cache::parallel`] that a thread sends back at
/// once: few enough that the caller, which checks for cancellation as it
/// takes them, is not kept waiting for long (SPEC §2.3).
const CHUNK: usize = 8;

/// The threads that shape paragraphs and run the other work handed to
/// [`Cache::parallel`], shared by every cache of the process. They run
/// nothing else, so a caller waiting for them never runs other work of its
/// own thread pool meanwhile.
static POOL: LazyLock<Option<ThreadPool>> = LazyLock::new(|| {
    ThreadPoolBuilder::new()
        .thread_name(|i| format!("folio-shape-{i}"))
        .build()
        .ok()
});

/// Shaped paragraphs, memoised by their [`Paragraph`], and the fonts they
/// are shaped in.
///
/// Shaping is a pure function of a paragraph, so a paragraph that is equal
/// to one shaped before, in any compile, gets the earlier result. A
/// compile hands every paragraph of its document to
/// [`shape_all`](Self::shape_all), which shapes the new ones (in parallel
/// when the shaping pool has several threads) and forgets those that no
/// call asked for in a while; an edit therefore re-shapes only the
/// paragraphs it changed.
///
/// Calls may run at once, as the builds of several variants do. A
/// paragraph that another call is shaping is not shaped again: the call
/// waits for that call's result once it has shaped its own (#859). Shaping
/// is pure, so a result is the same whichever call shaped it.
#[derive(Default)]
pub struct Cache {
    paragraphs: Mutex<HashMap<Paragraph, Entry, Fast>>,
    /// The paragraphs a call of `shape_all` is shaping, which other calls
    /// wait for. Locked only while `paragraphs` is, so the two agree.
    pending: Mutex<HashMap<Paragraph, Arc<Pending>, Fast>>,
    fonts: Mutex<HashMap<(usize, usize, u32), TextFont>>,
    /// Counts the calls of `shape_all`.
    clock: AtomicU64,
    /// The clock when the cache last forgot paragraphs.
    evicted: AtomicU64,
}

/// A paragraph a call is shaping, which other calls wait for.
#[derive(Default)]
struct Pending {
    state: Mutex<Shaping>,
    done: Condvar,
}

/// How a pending paragraph stands.
#[derive(Default)]
enum Shaping {
    /// Its call is shaping it.
    #[default]
    Running,
    /// Shaped.
    Done(Arc<Shaped>),
    /// Its call stopped before shaping it, by unwinding: whoever waits for
    /// it shapes it.
    Abandoned,
}

impl Pending {
    /// Ends the wait with `state`, waking every waiter.
    fn finish(&self, state: Shaping) {
        *lock(&self.state) = state;
        self.done.notify_all();
    }

    /// Waits until the paragraph is shaped, or abandoned (`None`), calling
    /// `check` every few milliseconds meanwhile, which may unwind.
    fn wait(&self, check: &mut dyn FnMut()) -> Option<Arc<Shaped>> {
        let mut state = lock(&self.state);
        loop {
            match &*state {
                Shaping::Running => {
                    let (next, timeout) = self
                        .done
                        .wait_timeout(state, WAIT_SLICE)
                        .unwrap_or_else(|e| e.into_inner());
                    state = next;
                    if timeout.timed_out() && matches!(*state, Shaping::Running) {
                        // Not while holding the state's lock: `check` may
                        // unwind.
                        drop(state);
                        check();
                        state = lock(&self.state);
                    }
                }
                Shaping::Done(shaped) => return Some(shaped.clone()),
                Shaping::Abandoned => return None,
            }
        }
    }
}

/// The paragraphs a call has entered as pending and not yet shaped. When
/// the call stops early, by unwinding, they are abandoned, so that no
/// other call waits for them for ever.
struct Claimed<'a> {
    cache: &'a Cache,
    claims: HashMap<Paragraph, Arc<Pending>, Fast>,
}

impl Drop for Claimed<'_> {
    fn drop(&mut self) {
        if self.claims.is_empty() {
            return;
        }
        let _paragraphs = lock(&self.cache.paragraphs);
        let mut pending = lock(&self.cache.pending);
        for (paragraph, claim) in self.claims.drain() {
            if pending
                .get(&paragraph)
                .is_some_and(|p| Arc::ptr_eq(p, &claim))
            {
                pending.remove(&paragraph);
            }
            claim.finish(Shaping::Abandoned);
        }
    }
}

struct Entry {
    shaped: Arc<Shaped>,
    /// The clock when it was last asked for.
    used: u64,
}

impl Cache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// The handle of the face at `index` in a font file's bytes, made once
    /// for as long as the cache holds it. `None` when the bytes hold no
    /// font the shaper reads at that index.
    ///
    /// The handle keeps a clone of `data`. A clone that shares the bytes, as
    /// a reference-counted buffer's does, lets later calls with the same
    /// bytes find the handle; a clone that copies them gets a new handle
    /// each time.
    pub fn font<D>(&self, data: &D, index: u32) -> Option<TextFont>
    where
        D: AsRef<[u8]> + Clone + Send + Sync + 'static,
    {
        let bytes = data.as_ref();
        let key = (bytes.as_ptr() as usize, bytes.len(), index);
        let mut fonts = lock(&self.fonts);
        // Only a handle whose own bytes are at that address is the font:
        // bytes the cache does not hold may have been freed, and others
        // loaded at their address since.
        if let Some(font) = fonts.get(&key)
            && font.addr() == key.0
        {
            return Some(font.clone());
        }
        let font = TextFont::new(Arc::new(data.clone()), index)?;
        fonts.insert(key, font.clone());
        Some(font)
    }

    /// The shaped form of a paragraph: memoised, or shaped now. Unlike
    /// [`shape_all`](Self::shape_all), it does not wait for a call that is
    /// shaping the paragraph: it shapes it too, and keeps the first result.
    ///
    /// # Panics
    ///
    /// When the paragraph's segments do not cover its text at character
    /// boundaries.
    pub fn shape(&self, paragraph: &Paragraph) -> Arc<Shaped> {
        let now = self.clock.load(Ordering::Relaxed);
        if let Some(entry) = lock(&self.paragraphs).get_mut(paragraph) {
            entry.used = now;
            return entry.shaped.clone();
        }
        let shaped = Arc::new(shape(paragraph));
        lock(&self.paragraphs)
            .entry(paragraph.clone())
            .or_insert(Entry { shaped, used: now })
            .shaped
            .clone()
    }

    /// Shapes paragraphs, each memoised, and then forgets the paragraphs
    /// that no call has asked for in a while.
    ///
    /// A paragraph that another call is shaping is waited for, after this
    /// call has shaped its own; if that call stops first, by unwinding, the
    /// paragraph is shaped here, in a further round.
    ///
    /// The paragraphs not in the cache are shaped in parallel on threads of
    /// the cache's own, which share no state with the caller's thread. The
    /// caller waits for them without running other work, so it may hold
    /// thread-local state, as a thread running a database query does, and
    /// may itself be a thread of another `rayon` pool. When the shaping
    /// pool has one thread (as with `RAYON_NUM_THREADS=1`), the caller
    /// shapes them itself, in order.
    ///
    /// # Panics
    ///
    /// When a paragraph's segments do not cover its text at character
    /// boundaries.
    pub fn shape_all(&self, paragraphs: &[Paragraph]) -> Vec<Arc<Shaped>> {
        self.shape_all_checked(paragraphs, &mut || {})
    }

    /// Shapes paragraphs as [`shape_all`](Self::shape_all) does, calling
    /// `check` on the caller's thread after each paragraph it shapes or
    /// waited for, and every few milliseconds while it waits for another
    /// call.
    ///
    /// `check` may unwind, as a database query that its revision has
    /// cancelled does (SPEC §2.3): the paragraphs whose shapes it has not
    /// yet been handed are then dropped, and those it has are kept in the
    /// cache for the next call.
    ///
    /// # Panics
    ///
    /// When a paragraph's segments do not cover its text at character
    /// boundaries, or `check` panics.
    pub fn shape_all_checked(
        &self,
        paragraphs: &[Paragraph],
        check: &mut dyn FnMut(),
    ) -> Vec<Arc<Shaped>> {
        let now = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        let mut out: Vec<Option<Arc<Shaped>>> = vec![None; paragraphs.len()];
        // The paragraphs not yet had, by index: all at first, then those
        // whose shaping another call abandoned.
        let mut left: Vec<usize> = (0..paragraphs.len()).collect();
        while !left.is_empty() {
            left = self.round(paragraphs, &left, &mut out, now, check);
        }

        // Every eighth call, counted from the last that forgot: a call that
        // a cancelled query left unfinished does not skip it.
        let last = self.evicted.load(Ordering::Relaxed);
        if now >= last + 8
            && self
                .evicted
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            self.evict(now);
        }
        out.into_iter()
            .map(|s| s.expect("every paragraph is shaped"))
            .collect()
    }

    /// Runs `f` on each item, in parallel on the threads that shape
    /// paragraphs when there are several items and several threads (else
    /// on the caller's thread, in order), and hands each result to
    /// `each` on the caller's thread with the item's index and the item,
    /// as the results come in, a few at a time.
    ///
    /// The order in which `each` sees the results depends on scheduling;
    /// the index says where each belongs. The caller blocks on a channel,
    /// which runs no other work, rather than in a `rayon` join, which may,
    /// so it may hold thread-local state, as a thread running a database
    /// query does, and may itself be a thread of another `rayon` pool.
    ///
    /// `each` may unwind, as a database query that its revision has
    /// cancelled does (SPEC §2.3): the items not yet started are then
    /// skipped, and the threads drop the items they were working on when
    /// they finish them.
    ///
    /// # Panics
    ///
    /// When `f` panics on an item (with its panic, on the caller's thread),
    /// or `each` panics.
    pub fn parallel<I, O, F>(items: Vec<I>, f: F, each: &mut dyn FnMut(usize, &I, O))
    where
        I: Send + Sync + 'static,
        O: Send + 'static,
        F: Fn(&I) -> O + Send + Sync + 'static,
    {
        // With a single thread in the pool (`RAYON_NUM_THREADS=1`),
        // handing the work over gains nothing, so the caller runs it in
        // order itself; this also keeps it on the thread that the
        // instruction-count benchmarks measure.
        let pool = POOL
            .as_ref()
            .filter(|pool| items.len() > 1 && pool.current_num_threads() > 1);
        let Some(pool) = pool else {
            for (i, item) in items.iter().enumerate() {
                each(i, item, f(item));
            }
            return;
        };
        let items = Arc::new(items);
        let stop = Arc::new(AtomicBool::new(false));
        // Tells the job to start no more items when the caller is done
        // with it, by unwinding too.
        let _stop = Stop(stop.clone());
        // The results go back a few at a time, so that the caller wakes
        // less often than once per item, and enough chunks are left to
        // balance the threads' load.
        let size = (items.len() / (pool.current_num_threads() * 4)).clamp(1, CHUNK);
        let (tx, rx) = mpsc::channel();
        let job = items.clone();
        pool.spawn(move || {
            // The job shares its items and drops them after a panic; the
            // shared state that shaping touches, the plans of its fonts,
            // tolerates a panic while their lock is held.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                job.par_chunks(size)
                    .enumerate()
                    .for_each_with(tx.clone(), |tx, (c, chunk)| {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let start = c * size;
                        let mut out = Vec::with_capacity(chunk.len());
                        for (j, item) in chunk.iter().enumerate() {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(item)));
                            match result {
                                Ok(result) => out.push((start + j, result)),
                                // The caller gets the panic at once, and
                                // the other threads stop.
                                Err(panic) => {
                                    stop.store(true, Ordering::Relaxed);
                                    let _ = tx.send(Err(panic));
                                    return;
                                }
                            }
                        }
                        // The caller may have stopped listening.
                        let _ = tx.send(Ok(out));
                    });
            }));
            if let Err(panic) = result {
                let _ = tx.send(Err(panic));
            }
        });
        let mut left = items.len();
        while left > 0 {
            match rx.recv() {
                Ok(Ok(out)) => {
                    left -= out.len();
                    for (i, out) in out {
                        each(i, &items[i], out);
                    }
                }
                Ok(Err(panic)) => std::panic::resume_unwind(panic),
                Err(_) => unreachable!("the job sends every result or its panic"),
            }
        }
    }

    /// One round of [`shape_all_checked`](Self::shape_all_checked) over
    /// the paragraphs at `left`: takes those in the cache, claims and
    /// shapes those that no call is shaping, then waits for those that
    /// another call is. Returns the paragraphs whose call stopped before
    /// shaping them, for the next round.
    fn round(
        &self,
        paragraphs: &[Paragraph],
        left: &[usize],
        out: &mut [Option<Arc<Shaped>>],
        now: u64,
        check: &mut dyn FnMut(),
    ) -> Vec<usize> {
        // The paragraphs to shape, each once, with where their results go;
        // and those another call is shaping, to wait for.
        let mut misses: Vec<Paragraph> = Vec::new();
        let mut targets: Vec<Vec<usize>> = Vec::new();
        let mut waits: Vec<(Arc<Pending>, Vec<usize>)> = Vec::new();
        let mut claimed = Claimed {
            cache: self,
            claims: HashMap::default(),
        };
        {
            let mut cached = lock(&self.paragraphs);
            let mut pending = lock(&self.pending);
            let mut missing: HashMap<&Paragraph, usize, Fast> = HashMap::default();
            let mut waiting: HashMap<&Paragraph, usize, Fast> = HashMap::default();
            for &i in left {
                let paragraph = &paragraphs[i];
                if let Some(entry) = cached.get_mut(paragraph) {
                    entry.used = now;
                    out[i] = Some(entry.shaped.clone());
                } else if let Some(&m) = missing.get(paragraph) {
                    targets[m].push(i);
                } else if let Some(&w) = waiting.get(paragraph) {
                    waits[w].1.push(i);
                } else if let Some(other) = pending.get(paragraph) {
                    waiting.insert(paragraph, waits.len());
                    waits.push((other.clone(), vec![i]));
                } else {
                    let claim = Arc::new(Pending::default());
                    pending.insert(paragraph.clone(), claim.clone());
                    claimed.claims.insert(paragraph.clone(), claim);
                    missing.insert(paragraph, misses.len());
                    misses.push(paragraph.clone());
                    targets.push(vec![i]);
                }
            }
        }

        Self::parallel(misses, shape, &mut |m, paragraph, shaped| {
            let claim = claimed.claims.remove(paragraph);
            let shaped = self.store(paragraph, shaped, claim.as_ref(), now);
            if let Some(claim) = claim {
                claim.finish(Shaping::Done(shaped.clone()));
            }
            for &i in &targets[m] {
                out[i] = Some(shaped.clone());
            }
            check();
        });

        // The paragraphs other calls were shaping: their results, or, where
        // a call stopped before shaping one, another round. They are waited
        // for in order, so one abandoned early is noticed after the waits
        // before it.
        let mut abandoned = Vec::new();
        for (other, at) in waits {
            match other.wait(check) {
                Some(shaped) => {
                    // Asked for now, by this call.
                    if let Some(entry) = lock(&self.paragraphs).get_mut(&paragraphs[at[0]]) {
                        entry.used = entry.used.max(now);
                    }
                    for i in at {
                        out[i] = Some(shaped.clone());
                    }
                }
                None => abandoned.extend(at),
            }
            check();
        }
        abandoned
    }

    /// Keeps a shaped paragraph, unless a call kept it first, and ends its
    /// pending entry where it is `claim`; returns what the cache holds.
    fn store(
        &self,
        paragraph: &Paragraph,
        shaped: Shaped,
        claim: Option<&Arc<Pending>>,
        now: u64,
    ) -> Arc<Shaped> {
        let mut cached = lock(&self.paragraphs);
        let entry = cached.entry(paragraph.clone()).or_insert(Entry {
            shaped: Arc::new(shaped),
            used: now,
        });
        entry.used = entry.used.max(now);
        let shaped = entry.shaped.clone();
        let mut pending = lock(&self.pending);
        if let Some(claim) = claim
            && pending
                .get(paragraph)
                .is_some_and(|p| Arc::ptr_eq(p, claim))
        {
            pending.remove(paragraph);
        }
        shaped
    }

    /// The number of paragraphs that calls are shaping now.
    pub fn shaping(&self) -> usize {
        let _paragraphs = lock(&self.paragraphs);
        lock(&self.pending).len()
    }

    /// Forgets paragraphs not asked for in the last [`MAX_AGE`] calls, and
    /// fonts that no handle outside the cache refers to.
    fn evict(&self, now: u64) {
        lock(&self.paragraphs).retain(|_, entry| entry.used + MAX_AGE >= now);
        lock(&self.fonts).retain(|_, font| font.is_shared());
    }

    /// The number of paragraphs held.
    pub fn len(&self) -> usize {
        lock(&self.paragraphs).len()
    }

    /// Whether no paragraph is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Debug for Cache {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cache")
            .field("paragraphs", &self.len())
            .field("fonts", &lock(&self.fonts).len())
            .finish()
    }
}

/// Sets its flag when dropped, even by unwinding.
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Locks a mutex. A thread that panicked while holding it left its map
/// whole: each insertion or removal is one call.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
