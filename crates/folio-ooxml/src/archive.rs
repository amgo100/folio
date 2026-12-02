//! Deterministic zip files (SPEC §2.4).
//!
//! Every entry gets the same timestamp, the same permissions and the same
//! "made by" system, whatever the platform and the clock: the zip crate
//! would otherwise mark entries written on Windows as made by DOS. Parts
//! that are already compressed (PNG, JPEG) are stored; the others are
//! deflated at a fixed level.

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipWriter};

use crate::opc::Error;

/// The time stamped on every entry of every package: 1980-01-01 00:00:00,
/// the earliest time a zip file can hold. It is fixed: no clock's time
/// and no `SOURCE_DATE_EPOCH` reaches an Office file (SPEC §2.4, D-893-1);
/// a document's own dates go in its metadata from `#doc`.
const TIMESTAMP: (u16, u8, u8, u8, u8, u8) = (1980, 1, 1, 0, 0, 0);

fn timestamp() -> DateTime {
    let (year, month, day, hour, minute, second) = TIMESTAMP;
    DateTime::from_date_and_time(year, month, day, hour, minute, second).unwrap_or_default()
}

/// How a package's zip file is written.
///
/// Reserved for later choices; none exists yet. Every package carries the
/// same fixed time, system, permissions and compression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct ZipOptions {}

/// The Deflate level: the zip crate's default, written out so that a
/// change of default cannot change output.
const DEFLATE_LEVEL: i64 = 6;

/// A zip file being written into memory.
pub(crate) struct Writer {
    zip: ZipWriter<Cursor<Vec<u8>>>,
    options: SimpleFileOptions,
}

impl Writer {
    pub(crate) fn new(_options: &ZipOptions) -> Self {
        let options = SimpleFileOptions::default()
            .last_modified_time(timestamp())
            .system(System::Unix)
            .unix_permissions(0o644)
            .large_file(false);
        Self {
            zip: ZipWriter::new(Cursor::new(Vec::new())),
            options,
        }
    }

    /// Adds an entry.
    pub(crate) fn add(&mut self, name: &str, data: &[u8]) -> Result<(), Error> {
        let stored = [".png", ".jpeg", ".jpg"]
            .iter()
            .any(|ext| name.to_ascii_lowercase().ends_with(ext));
        let options = if stored {
            self.options.compression_method(CompressionMethod::Stored)
        } else {
            self.options
                .compression_method(CompressionMethod::Deflated)
                .compression_level(Some(DEFLATE_LEVEL))
        };
        let zip_err = |e: zip::result::ZipError| Error::Zip(e.to_string());
        self.zip.start_file(name, options).map_err(zip_err)?;
        self.zip
            .write_all(data)
            .map_err(|e| Error::Zip(e.to_string()))
    }

    pub(crate) fn finish(self) -> Result<Vec<u8>, Error> {
        self.zip
            .finish()
            .map(Cursor::into_inner)
            .map_err(|e| Error::Zip(e.to_string()))
    }
}
