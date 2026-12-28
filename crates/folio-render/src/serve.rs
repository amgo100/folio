//! What a host answers a viewer that draws display lists itself, as
//! `@folio/viewer` does (SPEC §12.2, §12.4): the glyphs of a font
//! rasterised at a size, and the vector figures of a list as SVG. The
//! preview's server, `folio present` and `folio-node` all answer with
//! these, so that a viewer draws the same from each.

use std::fmt;

use folio_component::{FontId, ImageFormat};

use crate::list::{Command, DisplayList, ImageItem, Item, Rect, Span};
use crate::raster::{Fonts, Outlines, rasterize_glyph};

/// The largest size in pixels that [`glyph_message`] rasterises glyphs at.
pub const MAX_GLYPH_SIZE: f32 = 2048.0;

/// The most glyphs one [`glyph_message`] may be asked for.
pub const MAX_GLYPHS: usize = 4096;

/// The most bytes of coverage one message holds: the glyphs past it are
/// left out, and the viewer asks for them again.
const MAX_GLYPH_BYTES: usize = 32 << 20;

/// Why [`glyph_message`] refuses a request.
#[derive(Debug, Copy, Clone, PartialEq)]
#[non_exhaustive]
pub enum GlyphsRefused {
    /// The size is not a number above 0 and at most [`MAX_GLYPH_SIZE`].
    Size(f32),
    /// More than [`MAX_GLYPHS`] glyphs, this many, were asked for.
    Count(usize),
}

impl fmt::Display for GlyphsRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size(size) => write!(
                f,
                "glyphs are rasterised at more than 0 and at most {MAX_GLYPH_SIZE} pixels, not {size}"
            ),
            Self::Count(count) => write!(
                f,
                "at most {MAX_GLYPHS} glyphs are rasterised at once, not {count}"
            ),
        }
    }
}

impl std::error::Error for GlyphsRefused {}

/// A glyph a viewer asks for, written `id.sub`: its id in its font, and
/// `sub`, 0 to 3, the quarters of a pixel its origin stands right of a
/// pixel's edge. `id` alone is `id.0`. `None` for any other text.
pub fn parse_glyph(text: &str) -> Option<(u16, u8)> {
    let (id, sub) = text.split_once('.').unwrap_or((text, "0"));
    let sub = sub.parse::<u8>().ok().filter(|s| *s < 4)?;
    Some((id.parse::<u16>().ok()?, sub))
}

/// The glyph message of `wanted` glyphs ([`parse_glyph`]) of a font at
/// `size` pixels: a little-endian u32 count, then per glyph its u16 id, u8
/// offset, a pad byte, i32 left and top, u32 width and height (all 0 for a
/// glyph with no outline), and width × height coverage bytes. `None` where
/// the table has no such font.
pub fn glyph_message(
    fonts: &dyn Fonts,
    font: FontId,
    size: f32,
    wanted: &[(u16, u8)],
) -> Result<Option<Vec<u8>>, GlyphsRefused> {
    if !(size.is_finite() && size > 0.0 && size <= MAX_GLYPH_SIZE) {
        return Err(GlyphsRefused::Size(size));
    }
    if wanted.len() > MAX_GLYPHS {
        return Err(GlyphsRefused::Count(wanted.len()));
    }
    if fonts.font(font).is_none() {
        return Ok(None);
    }
    let mut outlines = Outlines::new();
    let mut out = vec![0; 4];
    let mut count = 0u32;
    for &(id, sub) in wanted {
        if out.len() > MAX_GLYPH_BYTES {
            break;
        }
        count += 1;
        let bitmap = rasterize_glyph(fonts, &mut outlines, font, id, size, f32::from(sub) / 4.0);
        out.extend_from_slice(&id.to_le_bytes());
        out.push(sub);
        out.push(0);
        match bitmap {
            Some(b) => {
                out.extend_from_slice(&b.left.to_le_bytes());
                out.extend_from_slice(&b.top.to_le_bytes());
                out.extend_from_slice(&b.width.to_le_bytes());
                out.extend_from_slice(&b.height.to_le_bytes());
                out.extend_from_slice(&b.coverage);
            }
            None => out.extend_from_slice(&[0; 16]),
        }
    }
    out[..4].copy_from_slice(&count.to_le_bytes());
    Ok(Some(out))
}

/// The content hash that names a figure (`Image::content_hash`), read from
/// 16 lower-case hexadecimal digits; `None` for any other text.
pub fn figure_hash(text: &str) -> Option<u64> {
    let digits = |s: &str| s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (text.len() == 16 && digits(text))
        .then(|| u64::from_str_radix(text, 16).ok())
        .flatten()
}

impl DisplayList {
    /// The list's first vector figure (an SVG or PDF image) with a content
    /// hash.
    pub fn figure(&self, hash: u64) -> Option<&ImageItem> {
        self.items.iter().find_map(|item| match &item.command {
            Command::Image(image)
                if image.image.content_hash() == hash
                    && matches!(image.image.format(), ImageFormat::Svg | ImageFormat::Pdf) =>
            {
                Some(image)
            }
            _ => None,
        })
    }
}

/// A figure as SVG, as [`svg`](crate::svg) draws it at the size of its box.
/// Its root does not keep the aspect ratio, so that a viewer may stretch it
/// to any other box, as the figure is stretched to its box. A cropped
/// figure is converted whole: the viewer clips it.
pub fn figure_svg(image: ImageItem, fonts: &dyn Fonts) -> String {
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        ..image.clip.map_or(image.rect, |clip| clip.view)
    };
    let list = DisplayList {
        width: rect.width,
        height: rect.height,
        span: Span::DETACHED,
        items: vec![Item {
            command: Command::Image(ImageItem {
                rect,
                clip: None,
                ..image
            }),
            span: Span::DETACHED,
        }],
    };
    let svg = crate::svg(&list, fonts, &mut Outlines::new());
    match svg.strip_prefix("<svg ") {
        Some(rest) => format!("<svg preserveAspectRatio=\"none\" {rest}"),
        None => svg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs_are_read_as_viewers_write_them() {
        assert_eq!(parse_glyph("12.3"), Some((12, 3)));
        assert_eq!(parse_glyph("12"), Some((12, 0)));
        for bad in ["12.4", "70000.0", "a.1", "12.", ""] {
            assert_eq!(parse_glyph(bad), None, "{bad}");
        }
    }

    #[test]
    fn requests_past_the_limits_are_refused() {
        let fonts: Vec<crate::FontBytes<'_>> = Vec::new();
        let ask = |size, wanted: &[_]| glyph_message(&fonts, FontId(0), size, wanted);
        for size in [0.0, -1.0, 2049.0, f32::INFINITY] {
            assert_eq!(ask(size, &[]), Err(GlyphsRefused::Size(size)));
        }
        assert!(ask(f32::NAN, &[]).is_err());
        let many = vec![(1, 0); MAX_GLYPHS + 1];
        assert_eq!(ask(10.0, &many), Err(GlyphsRefused::Count(many.len())));
        assert_eq!(ask(10.0, &many[1..]), Ok(None), "no such font");
    }

    #[test]
    fn a_figure_is_named_by_sixteen_lower_case_digits() {
        assert_eq!(figure_hash("00000000000000ff"), Some(255));
        for bad in ["ff", "00000000000000FF", "+0000000000000ff", "not a hash"] {
            assert_eq!(figure_hash(bad), None, "{bad}");
        }
    }
}
