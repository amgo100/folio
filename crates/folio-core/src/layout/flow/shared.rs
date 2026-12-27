//! What flows share with earlier ones, kept with the page cache (#831).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use super::band::Band;
use super::builder::segment::{Segment, SegmentKey};
use super::paragraph::ParagraphInfo;
use crate::hash::Fx;
use crate::layout::cache::Cache;
use crate::layout::container::Containers;
use crate::layout::master::BlockBox;

/// The paragraphs, blocks and bands of recent flows, so that one equal to a
/// paragraph, block or band of an earlier flow is the same `Arc`. A flow is built
/// anew after every edit; with its unchanged parts shared, the page cache
/// compares the leaves and boundaries a page read by pointer rather than
/// by content. Kept with the page cache, by its clock.
#[derive(Default)]
pub(in crate::layout) struct Shared {
    paragraphs: Interned<ParagraphInfo>,
    blocks: Interned<BlockBox>,
    bands: Interned<Band>,
    /// What the build's flow made of each top-level block (#831), by a
    /// fingerprint of what it read.
    segments: Interned<Segment>,
    /// How many top-level blocks flows took from earlier ones, and how
    /// many they built.
    reused: AtomicU64,
    built: AtomicU64,
}

/// Values by a hash of their content, each with the clock when a flow last
/// used it.
type Interned<T> = Mutex<HashMap<u64, Vec<(Arc<T>, u64)>>>;

/// The caches a flow is built with.
#[derive(Copy, Clone)]
pub(in crate::layout) struct Caches<'a> {
    /// Memoises the hyphens that lines need.
    pub cache: &'a Cache,
    /// Shares paragraphs and blocks with earlier flows.
    pub shared: &'a Shared,
    /// The page cache's clock, for `shared`.
    pub now: u64,
    /// The layout containers of the components in use (SPEC §3.3).
    pub containers: &'a Containers,
}

impl Shared {
    /// A paragraph, as the `Arc` of an equal one from a recent flow if
    /// there is one. `now` is the page cache's clock.
    pub(in crate::layout) fn paragraph(&self, info: ParagraphInfo, now: u64) -> Arc<ParagraphInfo> {
        // The shaped paragraph and its lines are shared by their caches,
        // so they are keyed by pointer, with where the paragraph is; the
        // rest is compared only among paragraphs with that key. Equality
        // still compares the shared parts by content where the pointers
        // differ.
        let mut hasher = Fx::default();
        (Arc::as_ptr(&info.shaped) as usize).hash(&mut hasher);
        (Arc::as_ptr(&info.layout) as usize).hash(&mut hasher);
        info.slot.hash(&mut hasher);
        info.span.hash(&mut hasher);
        intern(&self.paragraphs, hasher.finish(), info, now)
    }

    /// A band of a grid, as the `Arc` of an equal one from a recent flow if
    /// there is one.
    pub(super) fn band(&self, band: Band, now: u64) -> Arc<Band> {
        intern(&self.bands, band.hash, band, now)
    }

    /// A block's box, as the `Arc` of an equal one from a recent flow if
    /// there is one.
    pub(in crate::layout) fn block(&self, block: Arc<BlockBox>, now: u64) -> Arc<BlockBox> {
        let mut hasher = Fx::default();
        block.hash(&mut hasher);
        let key = hasher.finish();
        let mut map = lock(&self.blocks);
        let bucket = map.entry(key).or_default();
        if let Some((shared, used)) = bucket.iter_mut().find(|(b, _)| *b == block) {
            *used = (*used).max(now);
            return shared.clone();
        }
        bucket.push((block.clone(), now));
        block
    }

    /// Forgets what no flow has used in the last `age` ticks of the clock.
    pub(in crate::layout) fn sweep(&self, now: u64, age: u64) {
        fn sweep<T>(map: &Interned<T>, now: u64, age: u64) {
            let mut map = lock(map);
            for bucket in map.values_mut() {
                bucket.retain(|(_, used)| used + age >= now);
            }
            map.retain(|_, bucket| !bucket.is_empty());
        }
        sweep(&self.paragraphs, now, age);
        sweep(&self.blocks, now, age);
        sweep(&self.bands, now, age);
        sweep(&self.segments, now, age);
    }

    /// What a recent flow made of a top-level block that read what `key`
    /// holds, if one did.
    pub(super) fn segment(&self, key: &SegmentKey, now: u64) -> Option<Arc<Segment>> {
        let mut map = lock(&self.segments);
        let (segment, used) = map
            .get_mut(&key.fingerprint())?
            .iter_mut()
            .find(|(s, _)| s.key == *key)?;
        *used = (*used).max(now);
        self.reused.fetch_add(1, Ordering::Relaxed);
        Some(segment.clone())
    }

    /// How many top-level blocks flows took from earlier flows, and how
    /// many they built (#831).
    pub(in crate::layout) fn stats(&self) -> FlowStats {
        FlowStats {
            reused: self.reused.load(Ordering::Relaxed),
            built: self.built.load(Ordering::Relaxed),
        }
    }

    /// Keeps what a flow made of a top-level block.
    pub(super) fn keep_segment(&self, segment: Segment, now: u64) {
        self.built.fetch_add(1, Ordering::Relaxed);
        let fingerprint = segment.key.fingerprint();
        let mut map = lock(&self.segments);
        let bucket = map.entry(fingerprint).or_default();
        bucket.retain(|(s, _)| s.key != segment.key);
        bucket.push((Arc::new(segment), now));
    }
}

/// The `Arc` of a value equal to `value` in `map` under `key`, or of
/// `value`, now kept there.
fn intern<T: Eq>(map: &Interned<T>, key: u64, value: T, now: u64) -> Arc<T> {
    let mut map = lock(map);
    let bucket = map.entry(key).or_default();
    if let Some((shared, used)) = bucket.iter_mut().find(|(v, _)| **v == value) {
        *used = (*used).max(now);
        return shared.clone();
    }
    let value = Arc::new(value);
    bucket.push((value.clone(), now));
    value
}

/// Locks a mutex. A thread that panicked while holding it left its map
/// whole: each insertion or removal is one call.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// How many top-level blocks of the build's flows the page cache's flows
/// took from earlier flows, and how many they built (#831).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct FlowStats {
    /// Top-level blocks taken from an earlier flow.
    pub reused: u64,
    /// Top-level blocks built.
    pub built: u64,
}
