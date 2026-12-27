//! Glyph masks for hosts that draw display lists themselves, as
//! `@folio/viewer` does (SPEC §12.2, §12.4): the glyphs of a font
//! rasterised at a size, in the message the preview's `/glyphs/` answers
//! with (`folio_render::glyph_message`), so that a viewer draws from the
//! addon as it draws from the preview.

use folio_component::FontId;
use folio_render::Fonts;
pub use folio_render::{MAX_GLYPH_SIZE, MAX_GLYPHS};

use crate::host::{HostError, HostResult};

/// A glyph a host asks for, written `id.sub`: its id in its font, and
/// `sub`, 0 to 3, the quarters of a pixel its origin stands right of a
/// pixel's edge. `id` alone is `id.0`.
pub fn parse_glyph(text: &str) -> HostResult<(u16, u8)> {
    folio_render::parse_glyph(text)
        .ok_or_else(|| HostError(format!("`{text}` is not a glyph: id.sub, sub 0 to 3")))
}

/// The glyph message of `wanted` glyphs of font `font` at `size` pixels.
/// `None` where the table has no such font.
pub(crate) fn message(
    fonts: &dyn Fonts,
    font: u32,
    size: f32,
    wanted: &[(u16, u8)],
) -> HostResult<Option<Vec<u8>>> {
    folio_render::glyph_message(fonts, FontId(font), size, wanted)
        .map_err(|refused| HostError(refused.to_string()))
}
