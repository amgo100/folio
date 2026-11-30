//! Images as layout places them and writers draw them (SPEC §7.2, §11.1):
//! the bytes of an image file and its format, shared, with a hash of the
//! bytes taken once, so that fragments that hold an image compare and hash
//! cheaply, and its orientation as a photograph's Exif data gives it,
//! read once too.

use std::fmt::{self, Debug, Formatter};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// The format of an image file, as its first bytes tell it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum ImageFormat {
    /// A JPEG image, which PDF shows as it is.
    Jpeg,
    /// A PNG image.
    Png,
    /// A WebP image.
    Webp,
    /// A GIF image (its first frame).
    Gif,
    /// An SVG drawing, which stays vector.
    Svg,
    /// A page of a PDF document: the first.
    Pdf,
}

impl ImageFormat {
    /// The format of a file from its first bytes, or `None` for a file of a
    /// format Folio does not read. An SVG file is told by an `<svg` element
    /// near its start, after an XML declaration, comments or a doctype.
    pub fn detect(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if bytes.starts_with(b"%PDF-") {
            Some(Self::Pdf)
        } else if is_svg(bytes) {
            Some(Self::Svg)
        } else {
            None
        }
    }

    /// Whether images of the format are drawings rather than pixels.
    pub fn is_vector(self) -> bool {
        matches!(self, Self::Svg | Self::Pdf)
    }

    /// The format's name, for messages: `PNG`, `SVG`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Webp => "WebP",
            Self::Gif => "GIF",
            Self::Svg => "SVG",
            Self::Pdf => "PDF",
        }
    }
}

/// Whether a file looks like SVG: after a byte order mark, white space,
/// and the XML prologue (declaration, processing instructions, comments
/// and a doctype, with its internal subset), its first element is `svg`,
/// with or without a prefix. Gzip-compressed SVG is not read.
fn is_svg(bytes: &[u8]) -> bool {
    let mut rest = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    loop {
        rest = rest.trim_ascii_start();
        if rest.starts_with(b"<?") {
            rest = after(rest, b"?>");
        } else if rest.starts_with(b"<!--") {
            rest = after(rest, b"-->");
        } else if rest.starts_with(b"<!") {
            // A doctype, whose internal subset in brackets may hold `>`.
            let mut depth = 0usize;
            let end = rest.iter().position(|&b| {
                match b {
                    b'[' => depth += 1,
                    b']' => depth = depth.saturating_sub(1),
                    b'>' if depth == 0 => return true,
                    _ => {}
                }
                false
            });
            rest = end.map_or(&[], |i| &rest[i + 1..]);
        } else {
            break;
        }
    }
    let Some(tag) = rest.strip_prefix(b"<") else {
        return false;
    };
    let name_end = tag
        .iter()
        .position(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
        .unwrap_or(tag.len());
    let name = &tag[..name_end];
    let local = name.rsplit(|&b| b == b':').next().unwrap_or(name);
    local == b"svg"
}

/// The bytes after the first `end` in `bytes`, or none.
fn after<'a>(bytes: &'a [u8], end: &[u8]) -> &'a [u8] {
    bytes
        .windows(end.len())
        .position(|w| w == end)
        .map_or(&[], |i| &bytes[i + end.len()..])
}

/// An image file, cheap to clone: its bytes and format. Two images are
/// equal when their bytes are; they hash by a hash of their bytes, taken
/// when the image is made.
#[derive(Clone)]
pub struct Image(Arc<Repr>);

struct Repr {
    bytes: Arc<[u8]>,
    format: ImageFormat,
    hash: u64,
    orientation: Orientation,
}

/// How an image's pixels are turned or mirrored to show it, as the Exif
/// `Orientation` tag of a photograph says: a phone stores a photograph as
/// its sensor read it and records how to turn it (SPEC §11.1). Layout,
/// the PDF writer and the preview show the image turned, as the phone
/// did, its natural size that of the image turned.
#[non_exhaustive]
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum Orientation {
    /// As stored (Exif 1).
    #[default]
    Normal,
    /// Mirrored left to right (Exif 2).
    FlipHorizontal,
    /// Turned half a turn (Exif 3).
    Rotate180,
    /// Mirrored top to bottom (Exif 4).
    FlipVertical,
    /// Mirrored along the diagonal from the top left (Exif 5).
    Transpose,
    /// Turned a quarter turn clockwise (Exif 6), as a photograph taken
    /// with the phone upright usually is.
    Rotate90,
    /// Mirrored along the diagonal from the top right (Exif 7).
    Transverse,
    /// Turned a quarter turn anticlockwise (Exif 8).
    Rotate270,
}

impl Orientation {
    /// The orientation of an Exif `Orientation` value, 1 to 8.
    pub fn from_exif(value: u16) -> Option<Self> {
        Some(match value {
            1 => Self::Normal,
            2 => Self::FlipHorizontal,
            3 => Self::Rotate180,
            4 => Self::FlipVertical,
            5 => Self::Transpose,
            6 => Self::Rotate90,
            7 => Self::Transverse,
            8 => Self::Rotate270,
            _ => return None,
        })
    }

    /// Its Exif `Orientation` value, 1 to 8.
    pub fn exif(self) -> u16 {
        match self {
            Self::Normal => 1,
            Self::FlipHorizontal => 2,
            Self::Rotate180 => 3,
            Self::FlipVertical => 4,
            Self::Transpose => 5,
            Self::Rotate90 => 6,
            Self::Transverse => 7,
            Self::Rotate270 => 8,
        }
    }

    /// Whether the image shown is as wide as the stored one is tall: a
    /// quarter turn, or a mirror along a diagonal.
    pub fn swaps_sides(self) -> bool {
        matches!(
            self,
            Self::Transpose | Self::Rotate90 | Self::Transverse | Self::Rotate270
        )
    }

    /// The stored image's size for a shown size: the sides swapped where
    /// [`Self::swaps_sides`].
    pub fn stored_size(self, width: f64, height: f64) -> (f64, f64) {
        if self.swaps_sides() {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// The affine map `[a, b, c, d, e, f]` (`x' = a x + c y + e`,
    /// `y' = b x + d y + f`, the y axis pointing down) that takes the stored
    /// image, drawn at [`Self::stored_size`] with its top-left corner at the
    /// origin, to the image shown, `width` × `height` from the origin.
    pub fn transform(self, width: f64, height: f64) -> [f64; 6] {
        // `w` and `h` are the stored image's size as drawn.
        let (w, h) = self.stored_size(width, height);
        match self {
            Self::Normal => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            Self::FlipHorizontal => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
            Self::Rotate180 => [-1.0, 0.0, 0.0, -1.0, w, h],
            Self::FlipVertical => [1.0, 0.0, 0.0, -1.0, 0.0, h],
            Self::Transpose => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
            Self::Rotate90 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
            Self::Transverse => [0.0, -1.0, -1.0, 0.0, h, w],
            Self::Rotate270 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
        }
    }

    /// Where the stored pixel at column `x` and row `y` of an image
    /// `width` × `height` pixels as stored goes in the image shown. The
    /// pixel must be in the image: `x < width` and `y < height`.
    pub fn pixel(self, x: u32, y: u32, width: u32, height: u32) -> (u32, u32) {
        debug_assert!(x < width && y < height, "a pixel outside the image");
        let (rx, ry) = (
            width.saturating_sub(1).saturating_sub(x),
            height.saturating_sub(1).saturating_sub(y),
        );
        match self {
            Self::Normal => (x, y),
            Self::FlipHorizontal => (rx, y),
            Self::Rotate180 => (rx, ry),
            Self::FlipVertical => (x, ry),
            Self::Transpose => (y, x),
            Self::Rotate90 => (ry, x),
            Self::Transverse => (ry, rx),
            Self::Rotate270 => (y, rx),
        }
    }

    /// The orientation a JPEG file's Exif data gives: the `Orientation`
    /// tag of the first image directory of its first Exif segment, or
    /// [`Self::Normal`] without one or with a value that is not 1 to 8.
    /// Only JPEG is read, the format of phones' photographs.
    fn of_jpeg(bytes: &[u8]) -> Self {
        exif_tiff(bytes)
            .and_then(tiff_orientation)
            .and_then(Self::from_exif)
            .unwrap_or_default()
    }
}

/// The TIFF data of a JPEG file's first Exif segment (APP1 that starts
/// with `Exif\0\0`), among the segments before the scan.
fn exif_tiff(bytes: &[u8]) -> Option<&[u8]> {
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        match marker {
            // Fill bytes before a marker.
            0xFF => {
                at += 1;
                continue;
            }
            // Markers without a length.
            0x01 | 0xD0..=0xD7 => {
                at += 2;
                continue;
            }
            // The start of the scan, or the end of the image.
            0xDA | 0xD9 => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([
            *bytes.get(at + 2)?,
            *bytes.get(at + 3)?,
        ]));
        let data = bytes.get(at + 4..at + 2 + len.max(2))?;
        if marker == 0xE1
            && let Some(tiff) = data.strip_prefix(b"Exif\0\0")
        {
            return Some(tiff);
        }
        at += 2 + len.max(2);
    }
}

/// The value of the `Orientation` tag (0x0112, a SHORT) in the first image
/// directory of TIFF data.
fn tiff_orientation(tiff: &[u8]) -> Option<u16> {
    let big = match tiff.get(..2)? {
        b"II" => false,
        b"MM" => true,
        _ => return None,
    };
    // Offsets are the file's, so every sum is checked.
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = tiff.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let count = usize::from(u16_at(ifd)?);
    (0..count).find_map(|i| {
        let entry = ifd.checked_add(2 + 12 * i)?;
        let at = |offset: usize| entry.checked_add(offset);
        // A SHORT, of which there is one.
        (u16_at(entry)? == 0x0112 && u16_at(at(2)?)? == 3 && u32_at(at(4)?)? == 1)
            .then(|| u16_at(at(8)?))
            .flatten()
    })
}

impl Image {
    /// An image of a format from its bytes. The format is not checked
    /// against the bytes ([`ImageFormat::detect`] tells it).
    pub fn new(bytes: Arc<[u8]>, format: ImageFormat) -> Self {
        let hash = hash_bytes(&bytes);
        let orientation = match format {
            ImageFormat::Jpeg => Orientation::of_jpeg(&bytes),
            _ => Orientation::Normal,
        };
        Self(Arc::new(Repr {
            bytes,
            format,
            hash,
            orientation,
        }))
    }

    /// The file's bytes.
    pub fn bytes(&self) -> &Arc<[u8]> {
        &self.0.bytes
    }

    /// Its format.
    pub fn format(&self) -> ImageFormat {
        self.0.format
    }

    /// How its pixels are turned to show it: a JPEG's Exif orientation,
    /// else [`Orientation::Normal`].
    pub fn orientation(&self) -> Orientation {
        self.0.orientation
    }

    /// A hash of its bytes, the same on every platform and in every run.
    pub fn content_hash(&self) -> u64 {
        self.0.hash
    }
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.0.hash == other.0.hash
                && self.0.format == other.0.format
                && (Arc::ptr_eq(&self.0.bytes, &other.0.bytes) || self.0.bytes == other.0.bytes))
    }
}

impl Eq for Image {}

impl Hash for Image {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.format.hash(state);
        state.write_u64(self.0.hash);
    }
}

impl Debug for Image {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Image({}, {} bytes, {:016x})",
            self.0.format.name(),
            self.0.bytes.len(),
            self.0.hash
        )
    }
}

/// A hash of bytes that does not depend on the platform or the run: each
/// word of eight bytes, little-endian, is mixed in by a rotation, an
/// exclusive or and a multiplication by an odd constant, after the length.
fn hash_bytes(bytes: &[u8]) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut state: u64 = 0x243f_6a88_85a3_08d3;
    let mut mix = |word: u64| state = (state.rotate_left(5) ^ word).wrapping_mul(K);
    mix(bytes.len() as u64);
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        mix(u64::from_le_bytes(chunk.try_into().expect("eight bytes")));
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        let mut word = [0; 8];
        word[..rest.len()].copy_from_slice(rest);
        mix(u64::from_le_bytes(word));
    }
    // A final avalanche, so that close inputs give distant hashes.
    let mut h = state;
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_formats() {
        assert_eq!(
            ImageFormat::detect(b"\xFF\xD8\xFF\xE0..."),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(
            ImageFormat::detect(b"\x89PNG\r\n\x1a\n...."),
            Some(ImageFormat::Png)
        );
        assert_eq!(
            ImageFormat::detect(b"RIFF\0\0\0\0WEBPVP8 "),
            Some(ImageFormat::Webp)
        );
        assert_eq!(ImageFormat::detect(b"GIF89a.."), Some(ImageFormat::Gif));
        assert_eq!(ImageFormat::detect(b"%PDF-1.7\n"), Some(ImageFormat::Pdf));
        assert_eq!(
            ImageFormat::detect(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"\"/>"),
            Some(ImageFormat::Svg)
        );
        let long = format!(
            "<?xml version=\"1.0\"?>\n<!-- {} -->\n<!DOCTYPE svg [<!ENTITY a \"<b>\">]>\n<svg:svg xmlns:svg=\"\"/>",
            "licence ".repeat(400)
        );
        assert_eq!(ImageFormat::detect(long.as_bytes()), Some(ImageFormat::Svg));
        assert_eq!(ImageFormat::detect(b"<html><body><svg/>"), None);
        assert_eq!(ImageFormat::detect(b"<svgx/>"), None);
        assert_eq!(ImageFormat::detect(b"<html><body>"), None);
        assert_eq!(ImageFormat::detect(b"hello"), None);
        assert_eq!(ImageFormat::detect(b""), None);
    }

    /// A JPEG's start with an Exif segment whose first image directory
    /// holds `entries` (tag, type, count, value), in either byte order.
    fn jpeg_with_exif(big: bool, entries: &[(u16, u16, u32, u16)]) -> Vec<u8> {
        let u16b = |v: u16| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let u32b = |v: u32| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let mut tiff = Vec::new();
        tiff.extend_from_slice(if big { b"MM" } else { b"II" });
        tiff.extend_from_slice(&u16b(42));
        tiff.extend_from_slice(&u32b(8));
        tiff.extend_from_slice(&u16b(entries.len() as u16));
        for &(tag, kind, count, value) in entries {
            tiff.extend_from_slice(&u16b(tag));
            tiff.extend_from_slice(&u16b(kind));
            tiff.extend_from_slice(&u32b(count));
            tiff.extend_from_slice(&u16b(value));
            tiff.extend_from_slice(&[0, 0]);
        }
        tiff.extend_from_slice(&u32b(0));
        let mut jpeg = vec![0xFF, 0xD8];
        // An APP0 (JFIF) segment first, as cameras often write.
        jpeg.extend_from_slice(&[0xFF, 0xE0, 0, 4, b'J', b'F']);
        jpeg.extend_from_slice(&[0xFF, 0xE1]);
        jpeg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xDA, 0, 2, 0xFF, 0xD9]);
        jpeg
    }

    fn orientation(bytes: Vec<u8>) -> Orientation {
        Image::new(bytes.into(), ImageFormat::Jpeg).orientation()
    }

    #[test]
    fn reads_exif_orientation() {
        for big in [false, true] {
            let other = (0x010F, 2, 4, 0);
            assert_eq!(
                orientation(jpeg_with_exif(big, &[other, (0x0112, 3, 1, 6)])),
                Orientation::Rotate90
            );
            assert_eq!(
                orientation(jpeg_with_exif(big, &[(0x0112, 3, 1, 8)])),
                Orientation::Rotate270
            );
            // Out of range, of another type, or absent: as stored.
            for entries in [
                &[(0x0112, 3, 1, 9)][..],
                &[(0x0112, 4, 1, 6)],
                &[(0x0112, 3, 2, 6)],
                &[other],
                &[],
            ] {
                assert_eq!(
                    orientation(jpeg_with_exif(big, entries)),
                    Orientation::Normal
                );
            }
        }
        // Only a JPEG's Exif data counts.
        let bytes: Arc<[u8]> = jpeg_with_exif(false, &[(0x0112, 3, 1, 6)]).into();
        assert_eq!(
            Image::new(bytes, ImageFormat::Png).orientation(),
            Orientation::Normal
        );
        // Truncated anywhere, a file reads as stored, without panicking.
        let whole = jpeg_with_exif(true, &[(0x0112, 3, 1, 3)]);
        for end in 0..whole.len() {
            let _ = orientation(whole[..end].to_vec());
        }
        assert_eq!(orientation(whole), Orientation::Rotate180);
    }

    /// Each orientation moves the centre of each pixel where its
    /// transform moves it, and its transform keeps the stored image in
    /// the box shown.
    #[test]
    fn pixels_follow_the_transform() {
        let (w, h) = (3u32, 2u32);
        for value in 1..=8 {
            let o = Orientation::from_exif(value).unwrap();
            assert_eq!(o.exif(), value);
            let (sw, sh) = if o.swaps_sides() { (h, w) } else { (w, h) };
            let [a, b, c, d, e, f] = o.transform(f64::from(sw), f64::from(sh));
            assert_eq!(o.stored_size(f64::from(sw), f64::from(sh)), (3.0, 2.0));
            for y in 0..h {
                for x in 0..w {
                    let (cx, cy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                    let (tx, ty) = (a * cx + c * cy + e, b * cx + d * cy + f);
                    let (px, py) = o.pixel(x, y, w, h);
                    assert!(px < sw && py < sh, "{o:?}");
                    assert_eq!(
                        (f64::from(px) + 0.5, f64::from(py) + 0.5),
                        (tx, ty),
                        "{o:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn equal_by_bytes() {
        let a = Image::new(Arc::from(&b"abc"[..]), ImageFormat::Png);
        let b = Image::new(Arc::from(&b"abc"[..]), ImageFormat::Png);
        let c = Image::new(Arc::from(&b"abd"[..]), ImageFormat::Png);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a.content_hash(), c.content_hash());
        assert_eq!(a.content_hash(), b.content_hash());
    }
}
