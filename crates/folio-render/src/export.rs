//! Drawings exported as images for Office files (SPEC §9.4, §5.3): a
//! fragment, such as a laid-out drawing or a template's nested layout, as
//! a standalone SVG file and a PNG fallback, with its alternative text.

use folio_component::Fragment;

use crate::list::{Command, DisplayList, Item};
use crate::raster::{Fonts, MAX_SIDE, Outlines, RenderError, render_png, size};
use crate::svg::{Style, write};

/// How [`export`] exports a fragment.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct ExportOptions {
    /// The resolution of the PNG fallback, in pixels per inch. A fallback
    /// that would be more than [`MAX_SIDE`] pixels a side is made at the
    /// resolution that fits it.
    pub dpi: f32,
    /// Whether a fragment without alternative text is an error rather
    /// than exported without it: what `--strict-a11y` asks for (SPEC
    /// §9.4, §11.1).
    pub require_alt: bool,
}

impl Default for ExportOptions {
    /// 300 dpi, enough for print, and alternative text not required.
    fn default() -> Self {
        Self {
            dpi: 300.0,
            require_alt: false,
        }
    }
}

/// A fragment exported as an image.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Exported {
    /// The SVG file: one unit per point, glyphs as outlines, so that it
    /// draws the same without the document's fonts, in the SVG 1.1 that
    /// Office reads.
    pub svg: Vec<u8>,
    /// The PNG fallback, on a transparent background.
    pub png: Vec<u8>,
    /// The fallback's width in pixels.
    pub png_width: u32,
    /// The fallback's height in pixels.
    pub png_height: u32,
    /// The alternative text, or `None` when the fragment has none.
    pub alt: Option<String>,
}

/// Why a fragment cannot be exported.
#[derive(Debug, Clone, PartialEq)]
pub enum ExportError {
    /// It has no alternative text, which [`ExportOptions::require_alt`]
    /// requires.
    NoAlt,
    /// Its fallback cannot be rendered or encoded.
    Render(RenderError),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAlt => f.write_str("the drawing has no alternative text"),
            Self::Render(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<RenderError> for ExportError {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}

/// Exports a fragment, such as a laid-out drawing, as an SVG file with a
/// PNG fallback (SPEC §9.4): what the DOCX and PPTX writers place as a
/// picture, at the fragment's size, with `alt` as its description.
///
/// The SVG draws what [`crate::svg`] draws, standalone: each glyph as a
/// path, no `<use>`, and the alternative text as its `<title>`. The PNG is
/// what [`render`](crate::render) draws at `options.dpi`, without a background. Both
/// depend only on the fragment, the fonts' bytes and the options, so the
/// same drawing gives the same bytes on every platform (SPEC §2.4), and a
/// writer may keep them by the fragment, which is `Hash`, for as long as
/// its font table names the same fonts. `alt` is trimmed; an empty one is
/// none.
///
/// # Errors
///
/// [`ExportError::NoAlt`] when `options.require_alt` is set and there is
/// no alternative text; [`ExportError::Render`] when its fallback cannot
/// be encoded. A fragment with no area exports, its fallback one
/// transparent pixel.
pub fn export(
    fragment: &Fragment,
    alt: Option<&str>,
    fonts: &dyn Fonts,
    outlines: &mut Outlines,
    options: &ExportOptions,
) -> Result<Exported, ExportError> {
    let (svg, fallback) = export_svg(fragment, alt, fonts, outlines, options)?;
    Ok(Exported {
        svg,
        png: fallback.png(fonts, outlines)?,
        png_width: fallback.width,
        png_height: fallback.height,
        alt: fallback.alt,
    })
}

/// The PNG fallback of an exported fragment, not yet drawn
/// ([`export_svg`]).
#[derive(Debug, Clone)]
pub struct Fallback {
    list: DisplayList,
    scale: f32,
    width: u32,
    height: u32,
    alt: Option<String>,
}

impl Fallback {
    /// How many pixels it has, each of which takes four bytes and more
    /// while it is drawn.
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// Whether it shows an image, which is decoded to draw it: at up to
    /// four bytes for each of the image's own pixels, however small it is
    /// drawn, and kept in the [`Outlines`] for the next that shows it.
    pub fn shows_image(&self) -> bool {
        let image = |item: &Item| matches!(item.command, Command::Image(_));
        self.list.items.iter().any(image)
    }

    /// Draws and compresses the fallback: [`Exported::png`]. `fonts` are
    /// those the SVG file was written with.
    ///
    /// # Errors
    ///
    /// When the encoder fails, which it does not for the image drawn here:
    /// [`export_svg`] has checked its size.
    pub fn png(&self, fonts: &dyn Fonts, outlines: &mut Outlines) -> Result<Vec<u8>, RenderError> {
        render_png(&self.list, fonts, outlines, self.scale)
    }
}

/// The SVG file of [`export`], and what makes its PNG fallback, which
/// takes most of an export's time and which a writer may leave to another
/// thread.
///
/// # Errors
///
/// As [`export`], a fallback that cannot be drawn among them.
pub fn export_svg(
    fragment: &Fragment,
    alt: Option<&str>,
    fonts: &dyn Fonts,
    outlines: &mut Outlines,
    options: &ExportOptions,
) -> Result<(Vec<u8>, Fallback), ExportError> {
    let alt = alt.map(str::trim).filter(|alt| !alt.is_empty());
    if alt.is_none() && options.require_alt {
        return Err(ExportError::NoAlt);
    }
    let mut list = DisplayList::from_fragment(fragment);
    let scale = scale(&list, options.dpi);
    let style = Style {
        standalone: true,
        title: alt,
        raster_scale: scale,
    };
    let svg = write(&list, fonts, outlines, &style).into_bytes();
    // A drawing with no area, such as an empty one, has a fallback of one
    // transparent pixel, so that every drawing exports.
    list.width = list.width.max(1.0 / scale);
    list.height = list.height.max(1.0 / scale);
    let (width, height) = size(&list, scale)?;
    let fallback = Fallback {
        list,
        scale,
        width,
        height,
        alt: alt.map(str::to_owned),
    };
    Ok((svg, fallback))
}

/// The most pixels a fallback has, about: 256 MB of RGBA, the most the
/// core decodes for one image.
pub const MAX_FALLBACK_PIXELS: f32 = 8_192.0 * 8_192.0;

/// Pixels per point at a resolution, lowered so that neither side is more
/// than [`MAX_SIDE`] pixels and the whole about [`MAX_FALLBACK_PIXELS`].
/// A resolution that is not a positive number is 72 dpi.
fn scale(list: &DisplayList, dpi: f32) -> f32 {
    let mut scale = if dpi.is_finite() && dpi > 0.0 {
        dpi / 72.0
    } else {
        1.0
    };
    let side = list.width.max(list.height);
    let limit = MAX_SIDE as f32;
    if side > 0.0 && (side * scale).ceil() > limit {
        // The largest scale whose rounded-up side still fits.
        scale = limit.floor() / side;
    }
    let area = list.width * list.height;
    if area > 0.0 && area * scale * scale > MAX_FALLBACK_PIXELS {
        // `sqrt` is correctly rounded on every platform (IEEE 754).
        scale = (MAX_FALLBACK_PIXELS / area).sqrt();
    }
    scale
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_component::{Abs, Color, FragmentItem, Path, Point, Shape, Size, SourceRef};

    fn square(side: f64) -> Fragment {
        let mut fragment = Fragment::new(Size::new(Abs::pt(side), Abs::pt(side)));
        let shape = Shape::filled(Path::rect(Abs::pt(side), Abs::pt(side)), Color::BLACK);
        fragment.push(
            Point::new(Abs::zero(), Abs::zero()),
            FragmentItem::shape(shape, SourceRef::DETACHED),
        );
        fragment
    }

    fn fonts() -> Vec<crate::FontBytes<'static>> {
        Vec::new()
    }

    #[test]
    fn exports_svg_and_png() {
        let options = ExportOptions {
            dpi: 144.0,
            require_alt: false,
        };
        let out = export(
            &square(10.0),
            Some("  A <square> & more "),
            &fonts(),
            &mut Outlines::new(),
            &options,
        )
        .unwrap();
        assert_eq!((out.png_width, out.png_height), (20, 20));
        assert_eq!(out.alt.as_deref(), Some("A <square> & more"));
        let svg = String::from_utf8(out.svg).unwrap();
        assert!(svg.contains("xmlns:xlink"), "{svg}");
        assert!(
            svg.contains("<title>A &lt;square&gt; &amp; more</title>"),
            "{svg}"
        );
        let png = crate::Image::from_png(&out.png).unwrap();
        assert_eq!(&png.rgba[..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn alt_text_when_required() {
        let strict = ExportOptions {
            require_alt: true,
            ..ExportOptions::default()
        };
        let mut outlines = Outlines::new();
        for alt in [None, Some(""), Some("  ")] {
            assert_eq!(
                export(&square(1.0), alt, &fonts(), &mut outlines, &strict),
                Err(ExportError::NoAlt)
            );
        }
        let lax = export(
            &square(1.0),
            Some(" "),
            &fonts(),
            &mut outlines,
            &ExportOptions::default(),
        )
        .unwrap();
        assert_eq!(lax.alt, None);
        assert!(!String::from_utf8(lax.svg).unwrap().contains("<title>"));
    }

    #[test]
    fn a_large_fallback_fits() {
        let list =
            DisplayList::from_fragment(&Fragment::new(Size::new(Abs::pt(10_000.0), Abs::pt(20.0))));
        let scale = scale(&list, 300.0);
        assert!((list.width * scale).ceil() <= MAX_SIDE as f32);
        assert!(scale > 1.6);
        assert_eq!(super::scale(&list, f32::NAN), 1.0);
        let square = DisplayList::from_fragment(&Fragment::new(Size::new(
            Abs::pt(5_000.0),
            Abs::pt(5_000.0),
        )));
        let scale = super::scale(&square, 300.0);
        assert!(square.width * square.width * scale * scale <= MAX_FALLBACK_PIXELS * 1.001);
    }

    #[test]
    fn an_empty_drawing_exports() {
        let empty = Fragment::new(Size::new(Abs::zero(), Abs::pt(5.4)));
        let out = export(
            &empty,
            None,
            &fonts(),
            &mut Outlines::new(),
            &ExportOptions::default(),
        )
        .unwrap();
        assert_eq!((out.png_width, out.png_height), (1, 23));
        let png = crate::Image::from_png(&out.png).unwrap();
        assert!(png.rgba.chunks_exact(4).all(|p| p[3] == 0));
    }

    #[test]
    fn images_other_than_png_and_jpeg_become_png() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#ff0000"/></svg>"##;
        let image = folio_component::Image::new(
            std::sync::Arc::from(svg.as_bytes()),
            folio_component::ImageFormat::Svg,
        );
        let size = Size::new(Abs::pt(4.0), Abs::pt(4.0));
        let mut fragment = Fragment::new(size);
        fragment.push(
            Point::new(Abs::zero(), Abs::zero()),
            FragmentItem::Image(folio_component::ImageBox::new(
                size,
                image,
                folio_component::Location::DETACHED,
            )),
        );
        let options = ExportOptions {
            dpi: 144.0,
            require_alt: false,
        };
        let out = export(&fragment, None, &fonts(), &mut Outlines::new(), &options).unwrap();
        let svg = String::from_utf8(out.svg).unwrap();
        assert!(svg.contains("xlink:href=\"data:image/png;base64,"), "{svg}");
        assert!(!svg.contains("image/svg+xml"), "{svg}");
        let png = crate::Image::from_png(&out.png).unwrap();
        assert_eq!(&png.rgba[..4], &[255, 0, 0, 255]);
    }
}
