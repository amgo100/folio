//! The binary wire format of display lists (SPEC §12.2): one compact,
//! versioned encoding, used unchanged by the preview's websocket, Folio
//! Studio's `MessagePort` and live clients.
//!
//! # Layout
//!
//! A message starts with the four bytes `F`, `D`, `L` and the format
//! [`VERSION`], then a kind byte: [`Message::List`] (`0`), a whole display
//! list, or [`Message::Spans`] (`1`), only its span map, for a page that
//! looks the same after an edit but whose sources moved. Integers are
//! unsigned LEB128 varints, signed ones zigzag-encoded first; lengths are
//! little-endian IEEE 754 `f32`s and must be finite; text is a varint byte
//! length and UTF-8.
//!
//! A list is its width, height and span, the number of items, and each
//! item as a tag, the byte length of its body, and the body: the item's
//! span, then its command. A glyph stores its id, advance and offsets
//! (offsets only when not zero, as flagged), its range of the run's text
//! as the distance from the previous glyph's end and a length, and its
//! span-map entry as a difference from the previous glyph's node and the
//! same pair for the node's bytes. A span map holds the same spans in the
//! same order, without the drawing.
//!
//! # Compatibility
//!
//! Every item's body starts with its span, in every version. A decoder
//! keeps an item whose tag it does not know as [`Command::Unknown`], with
//! its span and nothing to draw, so that the items keep the indices a span
//! map names them by; and it skips the bytes at the end of an item's body
//! that it does not read. A later version of the format may therefore add
//! commands, and fields at the end of an item, without a new version: the
//! image command (tag 4: its box, a format byte and the file's bytes) came
//! that way, and so did its two last fields, the image's content hash
//! (`Image::content_hash`, eight bytes, little-endian) and a byte that says
//! whether the bytes were left out (`1`) because the receiver already has
//! the image, by that hash and the format byte ([`Images`]). A sender leaves them out only for an image it
//! sent whole on the same channel before ([`encode_with`]); a decoder of a
//! version before them reads such an item as an empty image. A last byte
//! came after them the same way: the image's orientation as its Exif value,
//! 1 to 8 (`Image::orientation`), so that a client that decodes the file
//! itself, such as a browser, need not read Exif data to turn the image as
//! the PDF writer does; a decoder takes it from the bytes itself and checks
//! that the two agree. Last came how the image is cropped and clipped
//! (`ImageItem::clip`), only where it does not fill its box as it is: a
//! byte `1`, the box the whole image fills and the four radii of its
//! corners, each a 32-bit float; a decoder before it stretches the image
//! over its box.
//! Every other change raises [`VERSION`], and a decoder rejects a version
//! it does not know. Version 2 widened a span's instance from 32 to 64
//! bits, a key of the instance's origin (SPEC §2.3). Version 3 added the
//! kind [`Message::Overlay`] (`2`), an editor's marks over a page
//! ([`Overlay`]); its lists and span maps are those of version 2, so a
//! decoder of version 3 reads messages of version 2 too.
//!
//! An overlay is the number of its marks and each mark as a tag, the byte
//! length of its body, and the body: the caret (tag 0) its `x`, `y` and
//! height; a selection's rectangle (1) its box; a handle (2) a byte for its
//! kind (block, breadcrumb, drag, snap), its box, its span and its
//! element's name; an override marker (3) its box and span; a diagnostic's
//! mark (4) its box and a severity byte (error, warning, info); a
//! misspelling's mark (5, added within version 3: a decoder of version 3
//! without it skips it, as below) its box. As with a
//! list's items, a decoder keeps a mark whose tag it does not know as
//! [`Mark::Unknown`] and skips the bytes at the end of a body it does not
//! read.
//!
//! [`Overlay`]: crate::Overlay
//! [`Mark::Unknown`]: crate::Mark::Unknown
//!
//! [`Command::Unknown`]: crate::Command::Unknown

use std::collections::HashMap;
use std::fmt::{self, Display, Formatter};
use std::ops::Range;
use std::sync::Arc;

use folio_component::{Color, FillRule, FontId, Image, ImageFormat, LineCap, LineJoin, SourceRef};

use crate::list::{
    Command, DisplayList, GlyphItem, Glyphs, ImageClip, ImageItem, Item, PathShape, Point, Rect,
    Segment, Span, SpanMap, Stroke, Unknown,
};
use crate::overlay::{Handle, HandleKind, Mark, Overlay, Severity};

/// The byte that names an image's format.
fn format_byte(format: ImageFormat) -> u8 {
    match format {
        ImageFormat::Jpeg => 0,
        ImageFormat::Png => 1,
        ImageFormat::Webp => 2,
        ImageFormat::Gif => 3,
        ImageFormat::Svg => 4,
        ImageFormat::Pdf => 5,
    }
}

/// The id by which a viewer finds the file of an image that a list names
/// alone: its content hash as 16 hexadecimal digits and its format byte,
/// as `<hash>/<format>` (`Pictures` in `@folio/viewer`).
pub fn picture_id(image: &Image) -> String {
    let format = format_byte(image.format());
    format!("{:016x}/{format}", image.content_hash())
}

/// The magic bytes every message starts with.
pub const MAGIC: [u8; 3] = *b"FDL";

/// The version of the format this crate writes and reads.
pub const VERSION: u8 = 3;

/// The oldest version this crate still reads: its messages are those of
/// [`VERSION`] without overlays.
pub const OLDEST_VERSION: u8 = 2;

const KIND_LIST: u8 = 0;
const KIND_SPANS: u8 = 1;
const KIND_OVERLAY: u8 = 2;

const MARK_CARET: u64 = 0;
const MARK_SELECTION: u64 = 1;
const MARK_HANDLE: u64 = 2;
const MARK_OVERRIDE: u64 = 3;
const MARK_DIAGNOSTIC: u64 = 4;
const MARK_MISSPELLING: u64 = 5;

const TAG_GLYPHS: u64 = 0;
const TAG_PATH: u64 = 1;
const TAG_FRAME: u64 = 2;
const TAG_BOX: u64 = 3;
const TAG_IMAGE: u64 = 4;

const SEG_MOVE: u8 = 0;
const SEG_LINE: u8 = 1;
const SEG_CUBIC: u8 = 2;
const SEG_CLOSE: u8 = 3;

const PAINT_SOLID: u8 = 0;

/// How many elements of a list the decoder reserves room for before it
/// reads them: a count only bounds how many elements the bytes left could
/// hold, and an element takes more memory than its fewest bytes, so a
/// longer list grows as it is read.
const PREALLOCATE: usize = 256;

/// A decoded message.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// A whole display list.
    List(DisplayList),
    /// The span map of a list the receiver already has
    /// ([`DisplayList::set_spans`]).
    Spans(SpanMap),
    /// An editor's marks over a page whose list the receiver has.
    Overlay(Overlay),
}

/// Encodes a whole display list, with the bytes of every image.
///
/// Its lengths must be finite, as those of a list made from a fragment
/// are: [`decode`] refuses a message with one that is not.
pub fn encode(list: &DisplayList) -> Vec<u8> {
    encode_with(list, |_| false)
}

/// Encodes a whole display list, leaving out the bytes of the images that
/// `known` says the receiver has: images this channel carried whole
/// before, which the receiver's [`Images`] holds.
pub fn encode_with(list: &DisplayList, known: impl Fn(&Image) -> bool) -> Vec<u8> {
    let mut w = Writer::header(KIND_LIST);
    w.f32(list.width);
    w.f32(list.height);
    w.span(list.span);
    w.uint(list.items.len() as u64);
    let mut body = Writer::default();
    for item in &list.items {
        body.buf.clear();
        body.span(item.span);
        let tag = match &item.command {
            Command::Glyphs(run) => {
                body.glyphs(run, item.span.source);
                TAG_GLYPHS
            }
            Command::Path(shape) => {
                body.path(shape);
                TAG_PATH
            }
            Command::Frame(rect) => {
                body.rect(*rect);
                TAG_FRAME
            }
            Command::Box(rect) => {
                body.rect(*rect);
                TAG_BOX
            }
            Command::Image(image) => {
                body.rect(image.rect);
                body.buf.push(format_byte(image.image.format()));
                let left_out = known(&image.image);
                let bytes: &[u8] = if left_out { &[] } else { image.image.bytes() };
                body.uint(bytes.len() as u64);
                body.buf.extend_from_slice(bytes);
                body.buf
                    .extend_from_slice(&image.image.content_hash().to_le_bytes());
                body.buf.push(u8::from(left_out));
                body.buf.push(image.image.orientation().exif() as u8);
                if let Some(clip) = &image.clip {
                    body.buf.push(1);
                    body.rect(clip.view);
                    for radius in clip.radii {
                        body.f32(radius);
                    }
                }
                TAG_IMAGE
            }
            Command::Unknown(unknown) => unknown.tag,
        };
        w.uint(tag);
        w.uint(body.buf.len() as u64);
        w.buf.extend_from_slice(&body.buf);
    }
    w.buf
}

/// Encodes the span map of a display list alone.
pub fn encode_spans(spans: &SpanMap) -> Vec<u8> {
    let mut w = Writer::header(KIND_SPANS);
    w.span(spans.span);
    w.uint(spans.items.len() as u64);
    for (span, glyphs) in &spans.items {
        w.span(*span);
        w.uint(glyphs.len() as u64);
        let mut prev = (span.source, 0);
        for source in glyphs {
            w.glyph_source(source, &mut prev);
        }
    }
    w.buf
}

/// Encodes an editor's overlay of a page.
///
/// Its lengths must be finite: [`decode`] refuses a message with one that
/// is not.
pub fn encode_overlay(overlay: &Overlay) -> Vec<u8> {
    let mut w = Writer::header(KIND_OVERLAY);
    w.uint(overlay.marks.len() as u64);
    let mut body = Writer::default();
    for mark in &overlay.marks {
        body.buf.clear();
        let tag = match mark {
            Mark::Caret { x, y, height } => {
                body.f32(*x);
                body.f32(*y);
                body.f32(*height);
                MARK_CARET
            }
            Mark::Selection(rect) => {
                body.rect(*rect);
                MARK_SELECTION
            }
            Mark::Handle(handle) => {
                body.buf.push(match handle.kind {
                    HandleKind::Block => 0,
                    HandleKind::Breadcrumb => 1,
                    HandleKind::Drag => 2,
                    HandleKind::Snap => 3,
                });
                body.rect(handle.rect);
                body.span(handle.span);
                body.uint(handle.element.len() as u64);
                body.buf.extend_from_slice(handle.element.as_bytes());
                MARK_HANDLE
            }
            Mark::Override { rect, span } => {
                body.rect(*rect);
                body.span(*span);
                MARK_OVERRIDE
            }
            Mark::Diagnostic { rect, severity } => {
                body.rect(*rect);
                body.buf.push(match severity {
                    Severity::Error => 0,
                    Severity::Warning => 1,
                    Severity::Info => 2,
                });
                MARK_DIAGNOSTIC
            }
            Mark::Misspelling { rect } => {
                body.rect(*rect);
                MARK_MISSPELLING
            }
            Mark::Unknown(unknown) => unknown.tag,
        };
        w.uint(tag);
        w.uint(body.buf.len() as u64);
        w.buf.extend_from_slice(&body.buf);
    }
    w.buf
}

/// The images a receiver has been sent whole, by content hash and format,
/// which the lists sent after them on the same channel name without their
/// bytes ([`decode_with`], [`encode_with`]).
#[derive(Debug, Clone, Default)]
pub struct Images(HashMap<(u64, ImageFormat), Image>);

impl Images {
    /// No images.
    pub fn new() -> Self {
        Self::default()
    }

    /// The image with the content hash and format, if it was received.
    pub fn get(&self, hash: u64, format: ImageFormat) -> Option<&Image> {
        self.0.get(&(hash, format))
    }

    /// Keeps only the images `keep` accepts, as a receiver that drops the
    /// images its sender no longer names alone.
    pub fn retain(&mut self, mut keep: impl FnMut(&Image) -> bool) {
        self.0.retain(|_, image| keep(image));
    }

    /// How many images there are.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Decodes a message that holds every image's bytes.
///
/// # Errors
///
/// As [`decode_with`], and [`DecodeError::UnknownImage`] for a list that
/// leaves out an image's bytes.
pub fn decode(bytes: &[u8]) -> Result<Message, DecodeError> {
    decode_with(bytes, &mut Images::new())
}

/// Decodes a message of a channel whose images are kept in `images`: the
/// images it holds whole are added, and those it names by content hash
/// alone are taken from there.
///
/// # Errors
///
/// When the bytes are not a message of this version of the format, or are
/// cut short, or hold a length that is not finite or text that is not
/// UTF-8, or name an image by a content hash that `images` does not hold,
/// or one that is not that of the bytes they hold. Decoding never panics,
/// whatever the bytes, and allocates memory in proportion to the elements
/// it has read, which the input's size bounds, never to a count the input
/// claims. On an error, `images` may have gained images the message held.
pub fn decode_with(bytes: &[u8], images: &mut Images) -> Result<Message, DecodeError> {
    let mut r = Reader { bytes, pos: 0 };
    if r.take(3)? != MAGIC {
        return Err(DecodeError::Magic);
    }
    let version = r.u8()?;
    if !(OLDEST_VERSION..=VERSION).contains(&version) {
        return Err(DecodeError::Version(version));
    }
    let message = match r.u8()? {
        KIND_LIST => Message::List(r.list(images)?),
        KIND_SPANS => Message::Spans(r.spans()?),
        KIND_OVERLAY if version >= 3 => Message::Overlay(r.overlay()?),
        kind => return Err(DecodeError::Kind(kind)),
    };
    if r.pos != bytes.len() {
        return Err(DecodeError::Trailing);
    }
    Ok(message)
}

/// Why bytes could not be decoded.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum DecodeError {
    /// The bytes do not start with [`MAGIC`].
    Magic,
    /// The message is of a version this decoder does not read.
    Version(u8),
    /// The message is of a kind this version does not have.
    Kind(u8),
    /// The bytes end in the middle of a value.
    Truncated,
    /// A varint is longer than its type, or a count larger than the bytes
    /// left could hold.
    Overflow,
    /// A length is not finite.
    NotFinite,
    /// Text is not UTF-8, or a glyph's range of it is out of bounds,
    /// reversed or not on character boundaries.
    Text,
    /// A value of an enumeration this version does not have.
    Invalid,
    /// Bytes follow the message.
    Trailing,
    /// A list names an image by its content hash alone, and the receiver
    /// was not sent it whole before.
    UnknownImage,
}

impl Display for DecodeError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Magic => f.write_str("not a display list: the magic bytes are missing"),
            Self::Version(v) => write!(
                f,
                "display list format version {v} is not supported (this reads versions {OLDEST_VERSION} to {VERSION})"
            ),
            Self::Kind(k) => write!(f, "unknown display list message kind {k}"),
            Self::Truncated => f.write_str("the display list ends early"),
            Self::Overflow => f.write_str("a number in the display list is out of range"),
            Self::NotFinite => f.write_str("a length in the display list is not finite"),
            Self::Text => f.write_str("text in the display list is not valid"),
            Self::Invalid => f.write_str("an unknown value in the display list"),
            Self::Trailing => f.write_str("bytes follow the display list"),
            Self::UnknownImage => {
                f.write_str("the display list names an image that was not sent before")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

#[derive(Default)]
struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn header(kind: u8) -> Self {
        let mut buf = MAGIC.to_vec();
        buf.push(VERSION);
        buf.push(kind);
        Self { buf }
    }

    fn uint(&mut self, mut value: u64) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                self.buf.push(byte);
                return;
            }
            self.buf.push(byte | 0x80);
        }
    }

    fn int(&mut self, value: i64) {
        self.uint(((value << 1) ^ (value >> 63)) as u64);
    }

    fn f32(&mut self, value: f32) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    fn point(&mut self, p: Point) {
        self.f32(p.x);
        self.f32(p.y);
    }

    fn rect(&mut self, rect: Rect) {
        self.f32(rect.x);
        self.f32(rect.y);
        self.f32(rect.width);
        self.f32(rect.height);
    }

    fn color(&mut self, color: Color) {
        self.buf
            .extend_from_slice(&[color.r, color.g, color.b, color.a]);
    }

    fn paint(&mut self, color: Color) {
        self.buf.push(PAINT_SOLID);
        self.color(color);
    }

    fn span(&mut self, span: Span) {
        self.uint(span.source.0);
        self.uint(span.instance);
    }

    /// A glyph's span-map entry, as differences from the previous glyph's
    /// node and the end of its bytes.
    fn glyph_source(
        &mut self,
        (source, bytes): &(SourceRef, Range<u32>),
        prev: &mut (SourceRef, u32),
    ) {
        if *source != prev.0 {
            prev.1 = 0;
        }
        self.int(source.0.wrapping_sub(prev.0.0) as i64);
        self.int(i64::from(bytes.start) - i64::from(prev.1));
        self.int(i64::from(bytes.end) - i64::from(bytes.start));
        *prev = (*source, bytes.end);
    }

    fn glyphs(&mut self, run: &Glyphs, node: SourceRef) {
        self.point(run.origin);
        self.uint(u64::from(run.font.0));
        self.f32(run.size);
        self.paint(run.fill);
        self.uint(run.text.len() as u64);
        self.buf.extend_from_slice(run.text.as_bytes());
        self.uint(run.glyphs.len() as u64);
        let mut text_end = 0u32;
        let mut prev = (node, 0);
        for glyph in &run.glyphs {
            self.uint(u64::from(glyph.id));
            self.f32(glyph.advance);
            // An offset is left out when it is `0.0`, by its bits, so that
            // `-0.0` survives the round trip.
            let (dx, dy) = (glyph.dx.to_bits() != 0, glyph.dy.to_bits() != 0);
            self.buf.push(u8::from(dx) | (u8::from(dy) << 1));
            if dx {
                self.f32(glyph.dx);
            }
            if dy {
                self.f32(glyph.dy);
            }
            self.int(i64::from(glyph.text.start) - i64::from(text_end));
            self.int(i64::from(glyph.text.end) - i64::from(glyph.text.start));
            text_end = glyph.text.end;
            self.glyph_source(&glyph.source, &mut prev);
        }
    }

    fn path(&mut self, shape: &PathShape) {
        self.uint(shape.segments.len() as u64);
        for segment in &shape.segments {
            match *segment {
                Segment::MoveTo(p) => {
                    self.buf.push(SEG_MOVE);
                    self.point(p);
                }
                Segment::LineTo(p) => {
                    self.buf.push(SEG_LINE);
                    self.point(p);
                }
                Segment::CubicTo(a, b, c) => {
                    self.buf.push(SEG_CUBIC);
                    self.point(a);
                    self.point(b);
                    self.point(c);
                }
                Segment::Close => self.buf.push(SEG_CLOSE),
            }
        }
        match shape.fill {
            Some(color) => {
                self.buf.push(1);
                self.paint(color);
            }
            None => self.buf.push(0),
        }
        self.buf.push(match shape.fill_rule {
            FillRule::NonZero => 0,
            FillRule::EvenOdd => 1,
        });
        match &shape.stroke {
            Some(stroke) => {
                self.buf.push(1);
                self.paint(stroke.color);
                self.f32(stroke.thickness);
                self.buf.push(match stroke.cap {
                    LineCap::Butt => 0,
                    LineCap::Round => 1,
                    LineCap::Square => 2,
                });
                self.buf.push(match stroke.join {
                    LineJoin::Miter => 0,
                    LineJoin::Round => 1,
                    LineJoin::Bevel => 2,
                });
                self.f32(stroke.miter_limit);
                match &stroke.dash {
                    Some((array, phase)) => {
                        self.buf.push(1);
                        self.uint(array.len() as u64);
                        for &d in array {
                            self.f32(d);
                        }
                        self.f32(*phase);
                    }
                    None => self.buf.push(0),
                }
            }
            None => self.buf.push(0),
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if n > self.remaining() {
            return Err(DecodeError::Truncated);
        }
        let slice = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    fn uint(&mut self) -> Result<u64, DecodeError> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.u8()?;
            let bits = u64::from(byte & 0x7f);
            if shift == 63 && bits > 1 {
                return Err(DecodeError::Overflow);
            }
            value |= bits << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(DecodeError::Overflow)
    }

    fn int(&mut self) -> Result<i64, DecodeError> {
        let value = self.uint()?;
        Ok(((value >> 1) as i64) ^ -((value & 1) as i64))
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        u32::try_from(self.uint()?).map_err(|_| DecodeError::Overflow)
    }

    /// A count of things that each take at least `min` bytes, checked
    /// against the bytes left so that no allocation exceeds the input.
    fn count(&mut self, min: usize) -> Result<usize, DecodeError> {
        let count = usize::try_from(self.uint()?).map_err(|_| DecodeError::Overflow)?;
        if count.saturating_mul(min) > self.remaining() {
            return Err(DecodeError::Overflow);
        }
        Ok(count)
    }

    fn f32(&mut self) -> Result<f32, DecodeError> {
        let bytes = self.take(4)?;
        let value = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if value.is_finite() {
            Ok(value)
        } else {
            Err(DecodeError::NotFinite)
        }
    }

    fn point(&mut self) -> Result<Point, DecodeError> {
        Ok(Point {
            x: self.f32()?,
            y: self.f32()?,
        })
    }

    fn rect(&mut self) -> Result<Rect, DecodeError> {
        Ok(Rect {
            x: self.f32()?,
            y: self.f32()?,
            width: self.f32()?,
            height: self.f32()?,
        })
    }

    fn color(&mut self) -> Result<Color, DecodeError> {
        let c = self.take(4)?;
        Ok(Color::rgba(c[0], c[1], c[2], c[3]))
    }

    fn paint(&mut self) -> Result<Color, DecodeError> {
        match self.u8()? {
            PAINT_SOLID => self.color(),
            _ => Err(DecodeError::Invalid),
        }
    }

    fn image(&mut self, images: &mut Images) -> Result<ImageItem, DecodeError> {
        let rect = self.rect()?;
        let format = match self.u8()? {
            0 => ImageFormat::Jpeg,
            1 => ImageFormat::Png,
            2 => ImageFormat::Webp,
            3 => ImageFormat::Gif,
            4 => ImageFormat::Svg,
            5 => ImageFormat::Pdf,
            _ => return Err(DecodeError::Invalid),
        };
        let len = self.count(1)?;
        let bytes = self.take(len)?;
        // The content hash and whether the bytes were left out, unless an
        // encoder before them wrote the item.
        let named = if self.remaining() >= 9 {
            let hash = self.take(8)?;
            let hash = u64::from_le_bytes(hash.try_into().expect("eight bytes"));
            Some((hash, self.flag()?))
        } else {
            None
        };
        // Its orientation, unless an encoder before it wrote the item.
        let orientation = match named {
            Some(_) if self.remaining() >= 1 => Some(u16::from(self.u8()?)),
            _ => None,
        };
        let image = match named {
            Some((hash, true)) => {
                if !bytes.is_empty() {
                    return Err(DecodeError::Invalid);
                }
                images
                    .get(hash, format)
                    .ok_or(DecodeError::UnknownImage)?
                    .clone()
            }
            Some((hash, false)) => {
                let image = Image::new(Arc::from(bytes), format);
                // The orientation must be the one the image's bytes give,
                // checked before the image is kept.
                if image.content_hash() != hash
                    || orientation.is_some_and(|o| o != image.orientation().exif())
                {
                    return Err(DecodeError::Invalid);
                }
                images.0.insert((hash, format), image.clone());
                image
            }
            None => Image::new(Arc::from(bytes), format),
        };
        // An image named alone was checked when it was kept.
        if matches!(named, Some((_, true)))
            && orientation.is_some_and(|o| o != image.orientation().exif())
        {
            return Err(DecodeError::Invalid);
        }
        // How it is cropped and clipped, unless an encoder before it wrote
        // the item or the image fills its box as it is.
        let clip = match orientation {
            Some(_) if self.remaining() >= 1 => {
                if !self.flag()? {
                    return Err(DecodeError::Invalid);
                }
                let view = self.rect()?;
                let mut radii = [0.0; 4];
                for radius in &mut radii {
                    *radius = self.f32()?;
                }
                Some(ImageClip { view, radii })
            }
            _ => None,
        };
        Ok(ImageItem { rect, image, clip })
    }

    fn flag(&mut self) -> Result<bool, DecodeError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError::Invalid),
        }
    }

    fn span(&mut self) -> Result<Span, DecodeError> {
        Ok(Span {
            source: SourceRef(self.uint()?),
            instance: self.uint()?,
        })
    }

    /// A range given as the distance of its start from `base` and the
    /// distance of its end from its start.
    fn range(&mut self, base: u32) -> Result<Range<u32>, DecodeError> {
        let start = i64::from(base)
            .checked_add(self.int()?)
            .ok_or(DecodeError::Overflow)?;
        let end = start
            .checked_add(self.int()?)
            .ok_or(DecodeError::Overflow)?;
        let start = u32::try_from(start).map_err(|_| DecodeError::Overflow)?;
        let end = u32::try_from(end).map_err(|_| DecodeError::Overflow)?;
        Ok(start..end)
    }

    fn glyph_source(
        &mut self,
        prev: &mut (SourceRef, u32),
    ) -> Result<(SourceRef, Range<u32>), DecodeError> {
        let source = SourceRef(prev.0.0.wrapping_add(self.int()? as u64));
        if source != prev.0 {
            prev.1 = 0;
        }
        let bytes = self.range(prev.1)?;
        *prev = (source, bytes.end);
        Ok((source, bytes))
    }

    fn list(&mut self, images: &mut Images) -> Result<DisplayList, DecodeError> {
        let width = self.f32()?;
        let height = self.f32()?;
        let span = self.span()?;
        // A tag, a length and a span of two varints at least.
        let count = self.count(4)?;
        let mut items = Vec::with_capacity(count.min(PREALLOCATE));
        for _ in 0..count {
            let tag = self.uint()?;
            let len = usize::try_from(self.uint()?).map_err(|_| DecodeError::Overflow)?;
            let mut body = Reader {
                bytes: self.take(len)?,
                pos: 0,
            };
            let span = body.span()?;
            let command = match tag {
                TAG_GLYPHS => Command::Glyphs(body.glyphs(span.source)?),
                TAG_PATH => Command::Path(body.path()?),
                TAG_FRAME => Command::Frame(body.rect()?),
                TAG_BOX => Command::Box(body.rect()?),
                TAG_IMAGE => Command::Image(body.image(images)?),
                // A command of a later version of the format: its span is
                // kept, the rest of its body skipped.
                tag => Command::Unknown(Unknown { tag }),
            };
            items.push(Item { command, span });
        }
        Ok(DisplayList {
            width,
            height,
            span,
            items,
        })
    }

    fn overlay(&mut self) -> Result<Overlay, DecodeError> {
        // A tag and a length.
        let count = self.count(2)?;
        let mut marks = Vec::with_capacity(count.min(PREALLOCATE));
        for _ in 0..count {
            let tag = self.uint()?;
            let len = usize::try_from(self.uint()?).map_err(|_| DecodeError::Overflow)?;
            let mut body = Reader {
                bytes: self.take(len)?,
                pos: 0,
            };
            marks.push(match tag {
                MARK_CARET => Mark::Caret {
                    x: body.f32()?,
                    y: body.f32()?,
                    height: body.f32()?,
                },
                MARK_SELECTION => Mark::Selection(body.rect()?),
                MARK_HANDLE => {
                    let kind = match body.u8()? {
                        0 => HandleKind::Block,
                        1 => HandleKind::Breadcrumb,
                        2 => HandleKind::Drag,
                        3 => HandleKind::Snap,
                        _ => return Err(DecodeError::Invalid),
                    };
                    let rect = body.rect()?;
                    let span = body.span()?;
                    let len = body.count(1)?;
                    let element =
                        std::str::from_utf8(body.take(len)?).map_err(|_| DecodeError::Text)?;
                    Mark::Handle(Handle {
                        kind,
                        rect,
                        span,
                        element: element.into(),
                    })
                }
                MARK_OVERRIDE => Mark::Override {
                    rect: body.rect()?,
                    span: body.span()?,
                },
                MARK_DIAGNOSTIC => Mark::Diagnostic {
                    rect: body.rect()?,
                    severity: match body.u8()? {
                        0 => Severity::Error,
                        1 => Severity::Warning,
                        2 => Severity::Info,
                        _ => return Err(DecodeError::Invalid),
                    },
                },
                MARK_MISSPELLING => Mark::Misspelling { rect: body.rect()? },
                // A mark of a later version: its body is skipped.
                tag => Mark::Unknown(Unknown { tag }),
            });
        }
        Ok(Overlay { marks })
    }

    fn spans(&mut self) -> Result<SpanMap, DecodeError> {
        let span = self.span()?;
        let count = self.count(3)?;
        let mut items = Vec::with_capacity(count.min(PREALLOCATE));
        for _ in 0..count {
            let span = self.span()?;
            let glyphs = self.count(3)?;
            let mut prev = (span.source, 0);
            let glyphs = (0..glyphs)
                .map(|_| self.glyph_source(&mut prev))
                .collect::<Result<Vec<_>, _>>()?;
            items.push((span, glyphs));
        }
        Ok(SpanMap { span, items })
    }

    fn glyphs(&mut self, node: SourceRef) -> Result<Glyphs, DecodeError> {
        let origin = self.point()?;
        let font = FontId(self.u32()?);
        let size = self.f32()?;
        let fill = self.paint()?;
        let len = self.count(1)?;
        let text = std::str::from_utf8(self.take(len)?).map_err(|_| DecodeError::Text)?;
        // An id, an advance, flags, a range and a source: 10 bytes at least.
        let count = self.count(10)?;
        let mut glyphs = Vec::with_capacity(count.min(PREALLOCATE));
        let mut text_end = 0u32;
        let mut prev = (node, 0);
        for _ in 0..count {
            let id = u16::try_from(self.uint()?).map_err(|_| DecodeError::Overflow)?;
            let advance = self.f32()?;
            let flags = self.u8()?;
            if flags & !0b11 != 0 {
                return Err(DecodeError::Invalid);
            }
            let dx = if flags & 1 != 0 { self.f32()? } else { 0.0 };
            let dy = if flags & 2 != 0 { self.f32()? } else { 0.0 };
            let range = self.range(text_end)?;
            if range.start > range.end
                || !text.is_char_boundary(range.start as usize)
                || !text.is_char_boundary(range.end as usize)
            {
                return Err(DecodeError::Text);
            }
            text_end = range.end;
            let source = self.glyph_source(&mut prev)?;
            glyphs.push(GlyphItem {
                id,
                advance,
                dx,
                dy,
                text: range,
                source,
            });
        }
        Ok(Glyphs {
            origin,
            font,
            size,
            fill,
            text: text.into(),
            glyphs,
        })
    }

    fn path(&mut self) -> Result<PathShape, DecodeError> {
        let count = self.count(1)?;
        let mut segments = Vec::with_capacity(count.min(PREALLOCATE));
        for _ in 0..count {
            segments.push(match self.u8()? {
                SEG_MOVE => Segment::MoveTo(self.point()?),
                SEG_LINE => Segment::LineTo(self.point()?),
                SEG_CUBIC => Segment::CubicTo(self.point()?, self.point()?, self.point()?),
                SEG_CLOSE => Segment::Close,
                _ => return Err(DecodeError::Invalid),
            });
        }
        let fill = if self.flag()? {
            Some(self.paint()?)
        } else {
            None
        };
        let fill_rule = match self.u8()? {
            0 => FillRule::NonZero,
            1 => FillRule::EvenOdd,
            _ => return Err(DecodeError::Invalid),
        };
        let stroke = if self.flag()? {
            let color = self.paint()?;
            let thickness = self.f32()?;
            let cap = match self.u8()? {
                0 => LineCap::Butt,
                1 => LineCap::Round,
                2 => LineCap::Square,
                _ => return Err(DecodeError::Invalid),
            };
            let join = match self.u8()? {
                0 => LineJoin::Miter,
                1 => LineJoin::Round,
                2 => LineJoin::Bevel,
                _ => return Err(DecodeError::Invalid),
            };
            let miter_limit = self.f32()?;
            let dash = if self.flag()? {
                let count = self.count(4)?;
                let array = (0..count)
                    .map(|_| self.f32())
                    .collect::<Result<Vec<_>, _>>()?;
                Some((array, self.f32()?))
            } else {
                None
            };
            Some(Stroke {
                color,
                thickness,
                cap,
                join,
                miter_limit,
                dash,
            })
        } else {
            None
        };
        Ok(PathShape {
            segments,
            fill,
            fill_rule,
            stroke,
        })
    }
}
