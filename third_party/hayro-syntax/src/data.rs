use crate::limits::MAX_OBJECTS;
use crate::object::ObjectIdentifier;
use crate::object::Stream;
use crate::object::dict::keys::{FIRST, N};
use crate::reader::{Reader, ReaderContext, ReaderExt};
use crate::sync::HashMap;
use crate::sync::{Arc, Mutex, MutexExt};
use crate::util::SegmentList;
use alloc::borrow::Cow;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter};

/// A container for the bytes of a PDF file.
#[derive(Clone)]
pub struct PdfData {
    #[cfg(feature = "std")]
    inner: Arc<dyn AsRef<[u8]> + Send + Sync>,
    #[cfg(not(feature = "std"))]
    inner: Arc<dyn AsRef<[u8]>>,
}

impl Debug for PdfData {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        write!(f, "PdfData {{ ... }}")
    }
}

impl AsRef<[u8]> for PdfData {
    fn as_ref(&self) -> &[u8] {
        (*self.inner).as_ref()
    }
}

#[cfg(feature = "std")]
impl<T: AsRef<[u8]> + Send + Sync + 'static> From<Arc<T>> for PdfData {
    fn from(data: Arc<T>) -> Self {
        Self { inner: data }
    }
}

#[cfg(not(feature = "std"))]
impl<T: AsRef<[u8]> + 'static> From<Arc<T>> for PdfData {
    fn from(data: Arc<T>) -> Self {
        Self { inner: data }
    }
}

impl From<Vec<u8>> for PdfData {
    fn from(data: Vec<u8>) -> Self {
        Self {
            inner: Arc::new(data),
        }
    }
}

/// A structure for storing the data of the PDF.
// To explain further: This crate uses a zero-parse approach, meaning that objects like
// dictionaries or arrays always store the underlying data and parse objects lazily as needed,
// instead of allocating the data and storing it in an owned way. However, the problem is that
// not all data is readily available in the original data of the PDF: Objects can also be
// stored in an object streams, in which case we first need to decode the stream before we can
// access the data.
//
// The purpose of `Data` is to allow us to access the original data as well as maybe decoded data
// by faking the same lifetime, so that we don't run into lifetime issues when dealing with
// PDF objects that actually stem from different data sources.
pub(crate) struct Data {
    data: PdfData,
    // 32 segments are more than enough as we can't have more objects than this.
    // Folio: each with the numbers and offsets of its objects, read once
    // rather than for each object looked up.
    decoded: SegmentList<Option<(Vec<u8>, ObjectOffsets)>, 32>,
    map: Mutex<HashMap<ObjectIdentifier, usize>>,
}

impl Debug for Data {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        write!(f, "Data {{ ... }}")
    }
}

impl Data {
    /// Create a new `Data` structure.
    pub(crate) fn new(data: PdfData) -> Self {
        Self {
            data,
            decoded: SegmentList::new(),
            map: Mutex::new(HashMap::new()),
        }
    }

    /// Get access to the original data of the PDF.
    pub(crate) fn get(&self) -> &PdfData {
        &self.data
    }

    /// Whether an object stream has been read (Folio).
    pub(crate) fn has(&self, id: ObjectIdentifier) -> bool {
        self.map.get().contains_key(&id)
    }

    /// Get access to the data of a decoded object stream, and the numbers and
    /// offsets of its objects.
    pub(crate) fn get_with(
        &self,
        id: ObjectIdentifier,
        ctx: &ReaderContext<'_>,
    ) -> Option<(&[u8], &[(u32, usize)])> {
        if let Some(&idx) = self.map.get().get(&id) {
            let (data, offsets) = self.decoded.get(idx)?.as_ref()?;
            Some((data, offsets))
        } else {
            // Block scope to keep the lock short-lived.
            let idx = {
                let mut locked = self.map.get();
                let idx = locked.len();
                locked.insert(id, idx);
                idx
            };
            let (data, offsets) = self
                .decoded
                .get_or_init(idx, || {
                    let stream = ctx.xref().get_with::<Stream<'_>>(id, ctx)?;
                    let data = stream.decoded().ok().map(Cow::into_owned)?;
                    let offsets = object_offsets(&stream, &data)?;
                    Some((data, offsets))
                })
                .as_ref()?;
            Some((data, offsets))
        }
    }
}

/// The numbers and offsets of the objects in an object stream (Folio).
pub(crate) type ObjectOffsets = Vec<(u32, usize)>;

/// Reads the numbers and offsets of the objects in an object stream, of
/// which there may be at most [`MAX_OBJECTS`] (Folio).
pub(crate) fn object_offsets(stream: &Stream<'_>, data: &[u8]) -> Option<ObjectOffsets> {
    let num_objects = stream.dict().get::<usize>(N)?;
    let first_offset = stream.dict().get::<usize>(FIRST)?;
    if num_objects > MAX_OBJECTS {
        return None;
    }
    // An object takes four bytes or more here.
    let most = num_objects.min(data.len() / 4 + 1) as u64;
    if !stream
        .dict()
        .charge(most * size_of::<(u32, usize)>() as u64)
    {
        return None;
    }

    let mut r = Reader::new(data);
    let mut offsets = Vec::new();

    for _ in 0..num_objects {
        r.skip_white_spaces_and_comments();
        let obj_num = r.read_without_context::<u32>()?;
        r.skip_white_spaces_and_comments();
        let relative_offset = r.read_without_context::<usize>()?;
        offsets.push((obj_num, first_offset.checked_add(relative_offset)?));
    }

    Some(offsets)
}
