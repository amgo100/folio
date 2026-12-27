//! What the PDF writer and this crate's page images must read alike, or the
//! screen would show something else than the PDF (SPEC §11.1): the face
//! text in an SVG drawing is set in, and the pixels a GIF is shown as.

use std::sync::Arc;

use usvg::fontdb;

use crate::image::{MAX_PIXELS, fits};

/// Straight RGBA pixels, row by row from the top, and their size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    /// The pixels in a row.
    pub width: u32,
    /// The rows.
    pub height: u32,
    /// Four bytes a pixel.
    pub data: Vec<u8>,
}

/// A GIF's first frame, placed at its offset on a transparent canvas the
/// size of the GIF's screen, or why it cannot be decoded: a broken file, or
/// a screen of no pixels or of more than Folio draws.
pub fn gif_frame(bytes: &[u8]) -> Result<Rgba, String> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        std::num::NonZeroU64::new(MAX_PIXELS * 4).expect("not zero"),
    ));
    let mut decoder = options
        .read_info(std::io::Cursor::new(bytes))
        .map_err(|e| e.to_string())?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    if width == 0 || height == 0 {
        return Err("its screen has no pixels".into());
    }
    if !fits(width, height) {
        return Err(format!(
            "its screen of {width} × {height} pixels is larger than Folio draws"
        ));
    }
    let frame = decoder
        .read_next_frame()
        .map_err(|e| e.to_string())?
        .ok_or("it has no frames")?;
    let (w, h) = (width as usize, height as usize);
    let mut data = vec![0; w * h * 4];
    let (fw, fh) = (usize::from(frame.width), usize::from(frame.height));
    let (left, top) = (usize::from(frame.left), usize::from(frame.top));
    for row in 0..fh {
        let y = top + row;
        if y >= h {
            break;
        }
        for col in 0..fw {
            let x = left + col;
            if x >= w {
                break;
            }
            let from = (row * fw + col) * 4;
            let to = (y * w + x) * 4;
            if let (Some(src), Some(dst)) =
                (frame.buffer.get(from..from + 4), data.get_mut(to..to + 4))
            {
                dst.copy_from_slice(src);
            }
        }
    }
    Ok(Rgba {
        width,
        height,
        data,
    })
}

/// A family name folded as font lookup folds it: trimmed and in lower
/// case.
pub fn fold_family(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The face `usvg` sets a span of an SVG drawing's text in, as its default
/// selector chooses it, but with the families the drawing names compared
/// with the faces' names as font lookup compares them, without regard to
/// case or the spaces around them (#682): each family folded
/// ([`fold_family`]), which every face answers to as well in the database
/// the PDF writer makes (`folio_pdf::SvgFonts`), so that the closest
/// weight, style and stretch is chosen among all the faces of the family
/// however their names are spelt, then as the drawing writes it (which
/// matters only to a database whose faces lack their folded names, as
/// [`Fonts::svg_fonts`] may give); the document's font follows them all.
///
/// [`Fonts::svg_fonts`]: crate::Fonts::svg_fonts
pub fn select_svg_font(font: &usvg::Font, db: &Arc<fontdb::Database>) -> Option<fontdb::ID> {
    // The folded names of the drawing's families, in order.
    let folded: Vec<String> = font
        .families()
        .iter()
        .map(|family| match family {
            usvg::FontFamily::Named(name) => fold_family(name),
            _ => String::new(),
        })
        .collect();
    let mut families: Vec<fontdb::Family<'_>> = Vec::new();
    for (family, folded) in font.families().iter().zip(&folded) {
        match family {
            usvg::FontFamily::Serif => families.push(fontdb::Family::Serif),
            usvg::FontFamily::SansSerif => families.push(fontdb::Family::SansSerif),
            usvg::FontFamily::Cursive => families.push(fontdb::Family::Cursive),
            usvg::FontFamily::Fantasy => families.push(fontdb::Family::Fantasy),
            usvg::FontFamily::Monospace => families.push(fontdb::Family::Monospace),
            usvg::FontFamily::Named(name) => {
                families.push(fontdb::Family::Name(folded));
                if name != folded {
                    families.push(fontdb::Family::Name(name));
                }
            }
        }
    }
    families.push(fontdb::Family::Serif);
    let stretch = match font.stretch() {
        usvg::FontStretch::UltraCondensed => fontdb::Stretch::UltraCondensed,
        usvg::FontStretch::ExtraCondensed => fontdb::Stretch::ExtraCondensed,
        usvg::FontStretch::Condensed => fontdb::Stretch::Condensed,
        usvg::FontStretch::SemiCondensed => fontdb::Stretch::SemiCondensed,
        usvg::FontStretch::Normal => fontdb::Stretch::Normal,
        usvg::FontStretch::SemiExpanded => fontdb::Stretch::SemiExpanded,
        usvg::FontStretch::Expanded => fontdb::Stretch::Expanded,
        usvg::FontStretch::ExtraExpanded => fontdb::Stretch::ExtraExpanded,
        usvg::FontStretch::UltraExpanded => fontdb::Stretch::UltraExpanded,
    };
    let style = match font.style() {
        usvg::FontStyle::Normal => fontdb::Style::Normal,
        usvg::FontStyle::Italic => fontdb::Style::Italic,
        usvg::FontStyle::Oblique => fontdb::Style::Oblique,
    };
    db.query(&fontdb::Query {
        families: &families,
        weight: fontdb::Weight(font.weight()),
        stretch,
        style,
    })
}
