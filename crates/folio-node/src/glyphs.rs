//! Glyph masks for hosts that draw display lists themselves, as
//! `@folio/viewer` does (SPEC §12.2, §12.4): the glyphs of a font
//! rasterised at a size, in the message the preview's `/glyphs/` answers
//! with, so that a viewer draws from the addon as it draws from the
//! preview.

use folio_component::FontId;
use folio_render::{Fonts, Outlines};

use crate::host::{HostError, HostResult};

/// The largest size in pixels glyphs are rasterised at, as the preview's.
pub const MAX_GLYPH_SIZE: f32 = 2048.0;

/// The most glyphs one call may ask for, as the preview's.
pub const MAX_GLYPHS: usize = 4096;

/// The most bytes of coverage one answer holds: the glyphs past it are
/// left out, and the host asks for them again, as of the preview.
const MAX_GLYPH_BYTES: usize = 32 << 20;

/// A glyph a host asks for, written `id.sub`: its id in its font, and
/// `sub`, 0 to 3, the quarters of a pixel its origin stands right of a
/// pixel's edge. `id` alone is `id.0`.
pub fn parse_glyph(text: &str) -> HostResult<(u16, u8)> {
    let (id, sub) = text.split_once('.').unwrap_or((text, "0"));
    let sub = sub.parse::<u8>().ok().filter(|s| *s < 4);
    match (id.parse::<u16>().ok(), sub) {
        (Some(id), Some(sub)) => Ok((id, sub)),
        _ => Err(HostError(format!(
            "`{text}` is not a glyph: id.sub, sub 0 to 3"
        ))),
    }
}

/// The glyph message of `wanted` glyphs of font `font` at `size` pixels:
/// a little-endian u32 count, then per glyph its u16 id, u8 offset, a pad
/// byte, i32 left and top, u32 width and height (all 0 for a glyph with
/// no outline), and width × height coverage bytes. `None` where the table
/// has no such font.
pub(crate) fn message(
    fonts: &dyn Fonts,
    font: u32,
    size: f32,
    wanted: &[(u16, u8)],
) -> HostResult<Option<Vec<u8>>> {
    if !(size.is_finite() && size > 0.0 && size <= MAX_GLYPH_SIZE) {
        return Err(HostError(format!(
            "glyphs are rasterised at more than 0 and at most {MAX_GLYPH_SIZE} pixels, not {size}"
        )));
    }
    if wanted.len() > MAX_GLYPHS {
        return Err(HostError(format!(
            "at most {MAX_GLYPHS} glyphs are rasterised at once, not {}",
            wanted.len()
        )));
    }
    let font = FontId(font);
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
        let bitmap = folio_render::rasterize_glyph(
            fonts,
            &mut outlines,
            font,
            id,
            size,
            f32::from(sub) / 4.0,
        );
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
