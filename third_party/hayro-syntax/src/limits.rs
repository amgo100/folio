//! What reading one untrusted file may take (Folio #376, #382; see
//! FOLIO.md).

use crate::object::ObjectIdentifier;
use crate::object::stream::DecodeFailure;
use crate::reader::Reader;
use crate::sync::{Arc, HashMap, Mutex, MutexExt};
use alloc::vec::Vec;
use core::cell::Cell;

/// The most a file's streams other than images may take decompressed, in
/// bytes: together, each counted once however often it is read, and the
/// most any one filter may write.
pub const MAX_STREAM_BYTES: u64 = crate::MAX_IMAGE_BYTES;

/// The most that reading a file may decompress and build, in bytes, with
/// each stream counted as often as it is read.
pub const MAX_READ_BYTES: u64 = 2 << 30;

/// The most steps that evaluating a file's functions may take, a step being
/// some ten nanoseconds: enough for an image of 8,192 × 8,192 pixels in four
/// inks, whose color each pixel takes from a table of samples.
pub(crate) const MAX_STEPS: u64 = 3 << 30;

/// The most objects a file may have: the limit of PDF 1.7, annex C.
pub(crate) const MAX_OBJECTS: usize = 8_388_607;

/// A limit that reading a file reached.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Limit {
    /// The streams take more than [`MAX_STREAM_BYTES`] decompressed.
    Stream,
    /// Reading the file takes more than [`MAX_READ_BYTES`], or its functions
    /// too many steps.
    Read,
}

/// What one filter may write, and what it wrote, whether it then failed or
/// not.
pub(crate) struct Room {
    pub(crate) max: usize,
    wrote: Cell<u64>,
}

impl Room {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            max,
            wrote: Cell::new(0),
        }
    }

    /// Records that a filter wrote `bytes`.
    pub(crate) fn write(&self, bytes: usize) {
        self.wrote
            .set(self.wrote.get().saturating_add(bytes as u64));
    }

    /// The data a filter wrote, unless it is longer than it may be.
    pub(crate) fn fit(&self, data: Vec<u8>) -> Result<Vec<u8>, DecodeFailure> {
        if data.len() > self.max {
            return Err(DecodeFailure::StreamTooLarge);
        }
        Ok(data)
    }

    pub(crate) fn wrote(&self) -> u64 {
        self.wrote.get()
    }
}

#[derive(Default)]
struct Meter {
    /// What was decompressed and built, counted every time.
    read: u64,
    /// The steps that functions took.
    steps: u64,
    /// The bytes of the streams in `seen`.
    streams: u64,
    seen: HashMap<ObjectIdentifier, ()>,
    /// The first limit reached.
    reached: Option<Limit>,
    /// Whether nothing is counted any more.
    lifted: bool,
}

/// The limits of one file, shared by all that reads it ([`Limits::charge`]);
/// without a meter, nothing is limited.
#[derive(Clone, Default)]
pub struct Limits(Option<Arc<Mutex<Meter>>>);

impl core::fmt::Debug for Limits {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Limits {{ .. }}")
    }
}

impl Limits {
    pub(crate) const NONE: Self = Self(None);

    pub(crate) fn new() -> Self {
        Self(Some(Arc::default()))
    }

    /// Whether anything is limited: a file read with `Pdf::new_limited`.
    pub fn is_limited(&self) -> bool {
        self.0.is_some()
    }

    /// The first limit reached, if any.
    pub(crate) fn reached(&self) -> Option<Limit> {
        self.0.as_ref()?.get().reached
    }

    /// Counts nothing more, unless a limit has been reached.
    pub(crate) fn lift(&self) {
        if let Some(meter) = &self.0 {
            let mut meter = meter.get();
            meter.lifted = meter.reached.is_none();
        }
    }

    /// Records that something took more than it may.
    pub fn reach(&self, limit: Limit) {
        if let Some(meter) = &self.0 {
            meter.get().reached.get_or_insert(limit);
        }
    }

    /// The most bytes a filter may write.
    pub(crate) fn filter_bytes(&self) -> usize {
        match &self.0 {
            Some(_) => MAX_STREAM_BYTES as usize,
            None => usize::MAX,
        }
    }

    /// Counts `bytes` decompressed or built; `false` when that is more than
    /// the file may take.
    pub fn charge(&self, bytes: u64) -> bool {
        let Some(meter) = &self.0 else {
            return true;
        };
        let mut meter = meter.get();
        if meter.lifted {
            return true;
        }
        if meter.reached.is_some() {
            return false;
        }
        meter.read = meter.read.saturating_add(bytes);
        if meter.read > MAX_READ_BYTES {
            meter.reached.get_or_insert(Limit::Read);
            return false;
        }
        true
    }

    /// Reads with `f`, and counts what `r` read, whether `f` then failed or
    /// not; past a limit, nothing is read.
    pub(crate) fn read<'a, T>(
        &self,
        r: &mut Reader<'a>,
        f: impl FnOnce(&mut Reader<'a>) -> Option<T>,
    ) -> Option<T> {
        if self.0.is_none() {
            return f(r);
        }
        if self.reached().is_some() {
            return None;
        }
        let before = r.scanned();
        let value = f(r);
        self.charge(r.scanned().saturating_sub(before));
        value
    }

    /// Counts `steps` of evaluating functions; `false` when that is more than
    /// the file may take.
    pub fn step(&self, steps: u64) -> bool {
        let Some(meter) = &self.0 else {
            return true;
        };
        let mut meter = meter.get();
        if meter.lifted {
            return true;
        }
        if meter.reached.is_some() {
            return false;
        }
        meter.steps = meter.steps.saturating_add(steps);
        if meter.steps > MAX_STEPS {
            meter.reached = Some(Limit::Read);
            return false;
        }
        true
    }

    /// Counts a stream's `bytes` once; `false` when the file's streams then
    /// take more than they may.
    pub(crate) fn stream(&self, id: ObjectIdentifier, bytes: u64) -> bool {
        let Some(meter) = &self.0 else {
            return true;
        };
        let mut meter = meter.get();
        if meter.lifted {
            return true;
        }
        if meter.seen.insert(id, ()).is_none() {
            meter.streams = meter.streams.saturating_add(bytes);
        }
        if meter.streams > MAX_STREAM_BYTES {
            meter.reached.get_or_insert(Limit::Stream);
            return false;
        }
        true
    }
}
