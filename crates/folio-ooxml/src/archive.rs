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

/// The time stamped on every entry of a package, in the resolution zip
/// files keep (two seconds, from 1980 to 2107).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Timestamp {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

impl Timestamp {
    /// 1980-01-01 00:00:00, the earliest time a zip file can hold, and the
    /// default: no clock's time reaches output.
    pub const DEFAULT: Self = Self {
        year: 1980,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
    };

    /// The time `seconds` after the Unix epoch, in UTC, clamped to the
    /// range a zip file can hold and rounded down to an even second.
    pub fn from_unix(seconds: i64) -> Self {
        // 1980-01-01 and 2107-12-31 23:59:58.
        let seconds = seconds.clamp(315_532_800, 4_354_819_198);
        let days = seconds.div_euclid(86_400);
        let time = seconds.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        Self {
            year: year as u16,
            month: month as u8,
            day: day as u8,
            hour: (time / 3600) as u8,
            minute: (time / 60 % 60) as u8,
            second: (time % 60 / 2 * 2) as u8,
        }
    }

    /// The time a `SOURCE_DATE_EPOCH` value names: decimal seconds after
    /// the Unix epoch. `None` when the value is not such a number, as the
    /// reproducible-builds specification asks a tool to treat a malformed
    /// value as an error rather than to guess.
    pub fn from_source_date_epoch(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Digits too many for an `i64` name a time past 2107, which clamps.
        Some(Self::from_unix(value.parse::<i64>().unwrap_or(i64::MAX)))
    }

    /// The date and time, as (year, month, day, hour, minute, second).
    pub fn parts(&self) -> (u16, u8, u8, u8, u8, u8) {
        (
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
        )
    }

    fn to_zip(self) -> DateTime {
        DateTime::from_date_and_time(
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
        )
        .unwrap_or_default()
    }
}

impl Default for Timestamp {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The civil date of a day counted from 1970-01-01 (H. Hinnant's
/// algorithm, in integers).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// How a package's zip file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ZipOptions {
    /// The time stamped on every entry.
    pub timestamp: Timestamp,
}

/// The Deflate level: the zip crate's default, written out so that a
/// change of default cannot change output.
const DEFLATE_LEVEL: i64 = 6;

/// A zip file being written into memory.
pub(crate) struct Writer {
    zip: ZipWriter<Cursor<Vec<u8>>>,
    options: SimpleFileOptions,
}

impl Writer {
    pub(crate) fn new(options: &ZipOptions) -> Self {
        let options = SimpleFileOptions::default()
            .last_modified_time(options.timestamp.to_zip())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_times() {
        assert_eq!(Timestamp::from_unix(0), Timestamp::DEFAULT);
        // 2026-01-01 00:00:00 UTC.
        assert_eq!(
            Timestamp::from_unix(1_767_225_600).parts(),
            (2026, 1, 1, 0, 0, 0)
        );
        // 2000-02-29 12:34:57 rounds down to :56.
        assert_eq!(
            Timestamp::from_unix(951_827_697).parts(),
            (2000, 2, 29, 12, 34, 56)
        );
        assert_eq!(
            Timestamp::from_unix(i64::MAX).parts(),
            (2107, 12, 31, 23, 59, 58)
        );
        assert_eq!(
            Timestamp::from_source_date_epoch(" 1767225600\n"),
            Some(Timestamp::from_unix(1_767_225_600))
        );
        assert_eq!(
            Timestamp::from_source_date_epoch("99999999999999999999").map(|t| t.parts()),
            Some((2107, 12, 31, 23, 59, 58))
        );
        assert_eq!(Timestamp::from_source_date_epoch("-1"), None);
        assert_eq!(Timestamp::from_source_date_epoch("1e9"), None);
        assert_eq!(Timestamp::from_source_date_epoch(""), None);
    }
}
