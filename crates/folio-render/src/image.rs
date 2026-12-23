//! Images in display lists (SPEC §11.1, §12.2): decoded once into pixels
//! or a vector drawing, and drawn scaled to their boxes. JPEG, PNG, WebP
//! and GIF (its first frame) are decoded to pixels, a JPEG's turned as its
//! Exif orientation says, as the PDF writer shows it; SVG is drawn by
//! `resvg`, and a PDF figure's first page is converted to SVG first, as
//! the PDF writer converts it under PDF/UA. Text in SVG is set in the
//! fonts the font table gives for it ([`Fonts::svg_fonts`]), as the PDF
//! writer sets it (SPEC §11.1), and not drawn without them.
//!
//! [`Fonts::svg_fonts`]: crate::Fonts::svg_fonts

use std::fmt::Write;
use std::sync::Arc;

use folio_component::{Image, ImageFormat, Orientation};
use tiny_skia as sk;

/// An image ready to draw.
pub(crate) enum Decoded {
    /// Pixels, premultiplied.
    Pixels(sk::Pixmap),
    /// A drawing.
    Vector(Arc<usvg::Tree>),
}

impl std::fmt::Debug for Decoded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pixels(p) => write!(f, "Pixels({}x{})", p.width(), p.height()),
            Self::Vector(tree) => write!(f, "Vector({:?})", tree.size()),
        }
    }
}

/// Decodes an image, or `None` when its file is broken; the text of an
/// SVG drawing is set in `fonts`.
pub(crate) fn decode(image: &Image, fonts: Option<Arc<usvg::fontdb::Database>>) -> Option<Decoded> {
    let bytes: &[u8] = image.bytes();
    match image.format() {
        ImageFormat::Png => pixels(png_rgba(bytes)?),
        ImageFormat::Jpeg => pixels(turned(jpeg_rgba(bytes)?, image.orientation())?),
        ImageFormat::Webp => pixels(webp_rgba(bytes)?),
        ImageFormat::Gif => pixels(gif_rgba(bytes)?),
        ImageFormat::Svg => svg_tree(bytes, fonts).map(Decoded::Vector),
        // A converted PDF figure draws its text as outlines.
        ImageFormat::Pdf => svg_tree(pdf_svg(image)?.as_bytes(), None).map(Decoded::Vector),
    }
}

/// The most pixels an image is decoded with, as the core reads images
/// (`folio_core::image::MAX_PIXELS`): a larger one is not drawn, as
/// decoding it could take more memory than the machine has. Every pixel is
/// decoded to RGBA, four bytes. The rasters in SVG and PDF figures are
/// limited by the core, which refuses a figure whose rasters take more
/// than `folio_core::image::MAX_IMAGE_BYTES`, and by the PDF reader, which
/// decodes no more than that for one page. The patched resvg decodes the
/// rasters SVG figures embed within the same limit (its own `MAX_PIXELS`,
/// #766); keep the two in step.
const MAX_PIXELS: u64 = 8_192 * 8_192;

/// Whether an image of a size may be decoded.
fn fits(width: u32, height: u32) -> bool {
    u64::from(width) * u64::from(height) <= MAX_PIXELS
}

/// Straight RGBA pixels and their size.
struct Rgba {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

fn pixels(rgba: Rgba) -> Option<Decoded> {
    let mut pixmap = sk::Pixmap::new(rgba.width, rgba.height)?;
    if rgba.data.len() != pixmap.data().len() {
        return None;
    }
    for (pixel, c) in pixmap
        .pixels_mut()
        .iter_mut()
        .zip(rgba.data.chunks_exact(4))
    {
        *pixel = sk::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
    }
    Some(Decoded::Pixels(pixmap))
}

/// Pixels turned as `orientation` says, to show them, or `None` when
/// there are not as many as their size says.
fn turned(rgba: Rgba, orientation: Orientation) -> Option<Rgba> {
    let (width, height) = (rgba.width, rgba.height);
    if orientation == Orientation::Normal {
        return Some(rgba);
    }
    if rgba.data.len() != width as usize * height as usize * 4 {
        return None;
    }
    let shown = if orientation.swaps_sides() {
        height
    } else {
        width
    };
    let mut data = vec![0; rgba.data.len()];
    for (i, pixel) in rgba.data.chunks_exact(4).enumerate() {
        let (x, y) = (i as u32 % width, i as u32 / width);
        let (sx, sy) = orientation.pixel(x, y, width, height);
        let at = (sy as usize * shown as usize + sx as usize) * 4;
        data[at..at + 4].copy_from_slice(pixel);
    }
    let (width, height) = if orientation.swaps_sides() {
        (height, width)
    } else {
        (width, height)
    };
    Some(Rgba {
        width,
        height,
        data,
    })
}

fn png_rgba(bytes: &[u8]) -> Option<Rgba> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if !fits(info.width, info.height) {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let buf = &buf[..info.buffer_size()];
    let data = match info.color_type {
        png::ColorType::Rgba => buf.to_vec(),
        png::ColorType::Rgb => buf
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf
            .chunks_exact(2)
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some(Rgba {
        width: info.width,
        height: info.height,
        data,
    })
}

fn jpeg_rgba(bytes: &[u8]) -> Option<Rgba> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    if !fits(width as u32, height as u32) {
        return None;
    }
    let data = decoder.decode().ok()?;
    let info = decoder.info()?;
    Some(Rgba {
        width: u32::from(info.width),
        height: u32::from(info.height),
        data,
    })
}

fn webp_rgba(bytes: &[u8]) -> Option<Rgba> {
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    if !fits(width, height) {
        return None;
    }
    let mut buf = vec![0; decoder.output_buffer_size()?];
    decoder.read_image(&mut buf).ok()?;
    let data = if decoder.has_alpha() {
        buf
    } else {
        buf.chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect()
    };
    Some(Rgba {
        width,
        height,
        data,
    })
}

fn gif_rgba(bytes: &[u8]) -> Option<Rgba> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        std::num::NonZeroU64::new(MAX_PIXELS * 4).expect("not zero"),
    ));
    let mut decoder = options.read_info(std::io::Cursor::new(bytes)).ok()?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    if !fits(width, height) {
        return None;
    }
    let frame = decoder.read_next_frame().ok()??;
    // The first frame, on a transparent canvas of the image's size.
    let mut data = vec![0; width as usize * height as usize * 4];
    let (fw, fh) = (usize::from(frame.width), usize::from(frame.height));
    let (left, top) = (usize::from(frame.left), usize::from(frame.top));
    for row in 0..fh {
        let y = top + row;
        if y >= height as usize {
            break;
        }
        for col in 0..fw {
            let x = left + col;
            if x >= width as usize {
                break;
            }
            let from = (row * fw + col) * 4;
            let to = (y * width as usize + x) * 4;
            if let (Some(src), Some(dst)) =
                (frame.buffer.get(from..from + 4), data.get_mut(to..to + 4))
            {
                dst.copy_from_slice(src);
            }
        }
    }
    Some(Rgba {
        width,
        height,
        data,
    })
}

/// An SVG drawing parsed, unless its filters, those on its text among them,
/// take more work than Folio does (SPEC §14.3), which the PDF writer
/// reports.
fn svg_tree(bytes: &[u8], fonts: Option<Arc<usvg::fontdb::Database>>) -> Option<Arc<usvg::Tree>> {
    usvg::Tree::from_data(bytes, &svg_options(fonts))
        .ok()
        .filter(resvg::TreeFilterWork::fits)
        .map(Arc::new)
}

/// The first page of a PDF figure as SVG, or `None` when it cannot be
/// read.
pub(crate) fn pdf_svg(image: &Image) -> Option<String> {
    struct Shared(Arc<[u8]>);
    impl AsRef<[u8]> for Shared {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }
    let pdf =
        hayro_svg::hayro_syntax::Pdf::new_limited(Arc::new(Shared(image.bytes().clone()))).ok()?;
    let page = pdf.pages().first()?;
    Some(hayro_svg::convert(
        page,
        &hayro_svg::RenderCache::new(),
        &hayro_svg::hayro_interpret::InterpreterSettings::default(),
        &hayro_svg::SvgRenderSettings::default(),
    ))
}

/// Draws an image to fill a box at `(x, y)`, `width` by `height`, in the
/// pixmap's pixels.
pub(crate) fn draw(
    pixmap: &mut sk::Pixmap,
    decoded: &Decoded,
    (x, y, width, height): (f32, f32, f32, f32),
) {
    match decoded {
        Decoded::Pixels(image) => {
            let sx = width / image.width() as f32;
            let sy = height / image.height() as f32;
            let paint = sk::PixmapPaint {
                quality: sk::FilterQuality::Bilinear,
                ..sk::PixmapPaint::default()
            };
            let transform = sk::Transform::from_row(sx, 0.0, 0.0, sy, x, y);
            pixmap.draw_pixmap(0, 0, image.as_ref(), &paint, transform, None);
        }
        Decoded::Vector(tree) => {
            let size = tree.size();
            let sx = width / size.width();
            let sy = height / size.height();
            let transform = sk::Transform::from_row(sx, 0.0, 0.0, sy, x, y);
            // Filters, layers and pattern tiles that would take more work or
            // memory than Folio allows at this size (SPEC §14.3) are drawn
            // with fewer pixels: all that falls on the pixmap, on a smaller
            // one that is then scaled up.
            let (w, h) = (pixmap.width() as f32, pixmap.height() as f32);
            let most = resvg::TreeFilterWork::on_canvas(tree, w / sx, h / sy).tree_scale() as f32;
            if sx.max(sy) > most {
                let fewer = most / sx.max(sy);
                // A side has at least one pixel; the other then has fewer.
                let area = w * h * fewer * fewer;
                let pixels = |side: f32, other: f32| {
                    let other = (other * fewer).max(1.0);
                    (side * fewer).min(area / other).max(1.0) as u32
                };
                if let Some(mut small) = sk::Pixmap::new(pixels(w, h), pixels(h, w)) {
                    let (fx, fy) = (small.width() as f32 / w, small.height() as f32 / h);
                    // One pixel a side is still too many: a pattern tile
                    // millions of times as large as the drawing.
                    if sx * fx * sy * fy > most * most * 1.001 && area < 1.0 {
                        return;
                    }
                    let transform = transform.post_scale(fx, fy);
                    resvg::render(tree, transform, &mut small.as_mut());
                    draw(pixmap, &Decoded::Pixels(small), (0.0, 0.0, w, h));
                }
                return;
            }
            resvg::render(tree, transform, &mut pixmap.as_mut());
        }
    }
}

/// Draws an image that fills `clip.view` where it falls inside `rect`
/// within its rounded corners, scaled by `scale` ([`ImageItem::clip`]).
///
/// [`ImageItem::clip`]: crate::ImageItem::clip
pub(crate) fn draw_clipped(
    pixmap: &mut sk::Pixmap,
    decoded: &Decoded,
    rect: crate::Rect,
    clip: &crate::ImageClip,
    scale: f32,
) {
    let Some(path) = clip_path(rect, clip.radii, scale) else {
        return;
    };
    let Some(mut mask) = sk::Mask::new(pixmap.width(), pixmap.height()) else {
        return;
    };
    mask.fill_path(
        &path,
        sk::FillRule::Winding,
        true,
        sk::Transform::identity(),
    );
    // The image drawn whole on a page-sized layer, then the layer drawn
    // through the mask: resvg draws vector images with no mask of its own.
    let Some(mut layer) = sk::Pixmap::new(pixmap.width(), pixmap.height()) else {
        return;
    };
    let v = clip.view;
    draw(
        &mut layer,
        decoded,
        (v.x * scale, v.y * scale, v.width * scale, v.height * scale),
    );
    pixmap.draw_pixmap(
        0,
        0,
        layer.as_ref(),
        &sk::PixmapPaint::default(),
        sk::Transform::identity(),
        Some(&mask),
    );
}

/// `radii`, top left first, fitted to a box `w` by `h` as CSS fits them:
/// none negative, and all scaled down by one factor where two corners of a
/// side would together be longer than it, so that radii layout fitted are
/// kept and any others, as a display list from elsewhere may hold, still
/// make an outline.
pub(crate) fn fit_radii(w: f32, h: f32, radii: [f32; 4]) -> [f32; 4] {
    let r = radii.map(|r| if r.is_finite() { r.max(0.0) } else { 0.0 });
    let side = |length: f32, a: f32, b: f32| {
        if a + b > length && a + b > 0.0 {
            length.max(0.0) / (a + b)
        } else {
            1.0
        }
    };
    let f = side(w, r[0], r[1])
        .min(side(h, r[1], r[2]))
        .min(side(w, r[2], r[3]))
        .min(side(h, r[3], r[0]));
    r.map(|r| r * f)
}

/// The outline of a box with rounded corners in pixels: its radii, top left
/// first, already fitted to the box.
fn clip_path(rect: crate::Rect, radii: [f32; 4], scale: f32) -> Option<sk::Path> {
    // The circle's control-point distance for a quarter arc.
    const K: f32 = 0.552_284_8;
    let (x, y) = (rect.x * scale, rect.y * scale);
    let (w, h) = (rect.width * scale, rect.height * scale);
    let [tl, tr, br, bl] = fit_radii(w, h, radii.map(|r| r * scale));
    let mut b = sk::PathBuilder::new();
    b.move_to(x + tl, y);
    b.line_to(x + w - tr, y);
    b.cubic_to(
        x + w - tr + K * tr,
        y,
        x + w,
        y + tr - K * tr,
        x + w,
        y + tr,
    );
    b.line_to(x + w, y + h - br);
    b.cubic_to(
        x + w,
        y + h - br + K * br,
        x + w - br + K * br,
        y + h,
        x + w - br,
        y + h,
    );
    b.line_to(x + bl, y + h);
    b.cubic_to(
        x + bl - K * bl,
        y + h,
        x,
        y + h - bl + K * bl,
        x,
        y + h - bl,
    );
    b.line_to(x, y + tl);
    b.cubic_to(x, y + tl - K * tl, x + tl - K * tl, y, x + tl, y);
    b.close();
    b.finish()
}

/// The media type of an image in SVG output and its bytes: a PDF figure
/// as the SVG it converts to, and an SVG drawing with text, when there are
/// `fonts` for it, as `usvg` reads it, with its text as outlines in them.
pub(crate) fn data_uri(
    image: &Image,
    fonts: Option<Arc<usvg::fontdb::Database>>,
) -> Option<String> {
    let (mime, converted);
    let bytes: &[u8] = match image.format() {
        ImageFormat::Jpeg => {
            mime = "image/jpeg";
            image.bytes()
        }
        ImageFormat::Png => {
            mime = "image/png";
            image.bytes()
        }
        ImageFormat::Webp => {
            mime = "image/webp";
            image.bytes()
        }
        ImageFormat::Gif => {
            mime = "image/gif";
            image.bytes()
        }
        ImageFormat::Svg => {
            mime = "image/svg+xml";
            // A drawing that cannot be read is left out, as it is when
            // drawn; only one with text, set in `fonts`, is written again.
            let has_fonts = fonts.is_some();
            let tree = svg_tree(image.bytes(), fonts)?;
            if has_fonts && tree.has_text_nodes() {
                converted = tree.to_string(&usvg::WriteOptions::default());
                converted.as_bytes()
            } else {
                image.bytes()
            }
        }
        ImageFormat::Pdf => {
            mime = "image/svg+xml";
            converted = pdf_svg(image)?;
            converted.as_bytes()
        }
    };
    let mut out = String::with_capacity(bytes.len() / 3 * 4 + 40);
    let _ = write!(out, "data:{mime};base64,");
    base64(bytes, &mut out);
    Some(out)
}

/// An image as a data URI that SVG readers older than browsers', such as
/// Office's, draw (SPEC §9.4): a PNG, or a JPEG without an Exif turn, as
/// it is; any other image rendered, as it is drawn, to a PNG of `width` by
/// `height` pixels, an SVG drawing's text in `fonts` or left out without
/// them. `None` when its file is broken.
pub(crate) fn raster_data_uri(
    image: &Image,
    fonts: Option<Arc<usvg::fontdb::Database>>,
    (width, height): (u32, u32),
) -> Option<String> {
    // Decoded first, so that a broken file is left out of the SVG as it is
    // of the fallback.
    let decoded = decode(image, fonts)?;
    match image.format() {
        ImageFormat::Png => return data_uri(image, None),
        ImageFormat::Jpeg if image.orientation() == Orientation::Normal => {
            return data_uri(image, None);
        }
        _ => {}
    }
    let mut pixmap = sk::Pixmap::new(width, height)?;
    draw(
        &mut pixmap,
        &decoded,
        (0.0, 0.0, width as f32, height as f32),
    );
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    let png = crate::raster::Image {
        width,
        height,
        rgba,
    }
    .png()
    .ok()?;
    let mut out = String::with_capacity(png.len() / 3 * 4 + 40);
    out.push_str("data:image/png;base64,");
    base64(&png, &mut out);
    Some(out)
}

/// Standard base64 with padding.
fn base64(bytes: &[u8], out: &mut String) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
}

/// How SVG is parsed, as the PDF writer parses it
/// (`folio_pdf::SvgFonts`): its text set in `fonts`, with text that names
/// no family in the family every generic family is set to, or without
/// text when there are none; and with images only from `data:` URLs, so
/// that a drawing reads no file.
fn svg_options(fonts: Option<Arc<usvg::fontdb::Database>>) -> usvg::Options<'static> {
    let mut options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    };
    if let Some(fonts) = fonts {
        options.font_family = fonts.family_name(&usvg::fontdb::Family::Serif).to_owned();
        options.fontdb = fonts;
        options.font_resolver.select_font = Box::new(|font, db| select_font(font, db));
    }
    options
}

/// A family name folded as font lookup folds it: trimmed and in lower
/// case.
fn fold(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The face `usvg` sets a span of text in, as its default selector
/// chooses it, but with the families a drawing names compared with the
/// faces' names as font lookup compares them, without regard to case or
/// the spaces around them (#682): each family folded, which every face
/// answers to as well (the PDF writer's `SvgFonts` gives the faces those
/// names), so that the closest weight, style
/// and stretch is chosen among all the faces of the family however their
/// names are spelt, then as the drawing writes it; the document's font
/// follows them all. A copy of the PDF writer's selector, kept alike, so
/// that the preview shows what the PDF shows.
fn select_font(font: &usvg::Font, db: &Arc<usvg::fontdb::Database>) -> Option<usvg::fontdb::ID> {
    // The folded names of the drawing's families, in order.
    let folded: Vec<String> = font
        .families()
        .iter()
        .map(|family| match family {
            usvg::FontFamily::Named(name) => fold(name),
            _ => String::new(),
        })
        .collect();
    let mut families: Vec<usvg::fontdb::Family<'_>> = Vec::new();
    for (family, folded) in font.families().iter().zip(&folded) {
        match family {
            usvg::FontFamily::Serif => families.push(usvg::fontdb::Family::Serif),
            usvg::FontFamily::SansSerif => families.push(usvg::fontdb::Family::SansSerif),
            usvg::FontFamily::Cursive => families.push(usvg::fontdb::Family::Cursive),
            usvg::FontFamily::Fantasy => families.push(usvg::fontdb::Family::Fantasy),
            usvg::FontFamily::Monospace => families.push(usvg::fontdb::Family::Monospace),
            usvg::FontFamily::Named(name) => {
                families.push(usvg::fontdb::Family::Name(folded));
                if name != folded {
                    families.push(usvg::fontdb::Family::Name(name));
                }
            }
        }
    }
    families.push(usvg::fontdb::Family::Serif);
    let stretch = match font.stretch() {
        usvg::FontStretch::UltraCondensed => usvg::fontdb::Stretch::UltraCondensed,
        usvg::FontStretch::ExtraCondensed => usvg::fontdb::Stretch::ExtraCondensed,
        usvg::FontStretch::Condensed => usvg::fontdb::Stretch::Condensed,
        usvg::FontStretch::SemiCondensed => usvg::fontdb::Stretch::SemiCondensed,
        usvg::FontStretch::Normal => usvg::fontdb::Stretch::Normal,
        usvg::FontStretch::SemiExpanded => usvg::fontdb::Stretch::SemiExpanded,
        usvg::FontStretch::Expanded => usvg::fontdb::Stretch::Expanded,
        usvg::FontStretch::ExtraExpanded => usvg::fontdb::Stretch::ExtraExpanded,
        usvg::FontStretch::UltraExpanded => usvg::fontdb::Stretch::UltraExpanded,
    };
    let style = match font.style() {
        usvg::FontStyle::Normal => usvg::fontdb::Style::Normal,
        usvg::FontStyle::Italic => usvg::fontdb::Style::Italic,
        usvg::FontStyle::Oblique => usvg::fontdb::Style::Oblique,
    };
    db.query(&usvg::fontdb::Query {
        families: &families,
        weight: usvg::fontdb::Weight(font.weight()),
        stretch,
        style,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Decoded, base64, decode, fit_radii, gif_rgba};
    use folio_component::{Image, ImageFormat};

    /// Radii layout fitted are kept, a corner larger than half the box's
    /// shorter side among them, as the PDF draws it; radii too long for a
    /// side are scaled down together, and bad ones dropped.
    #[test]
    fn radii_are_fitted_as_css_fits_them() {
        assert_eq!(
            fit_radii(200.0, 100.0, [70.0, 0.0, 0.0, 0.0]),
            [70.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(fit_radii(200.0, 100.0, [100.0; 4]), [50.0; 4]);
        assert_eq!(
            fit_radii(200.0, 100.0, [f32::NAN, -3.0, f32::INFINITY, 10.0]),
            [0.0, 0.0, 0.0, 10.0]
        );
    }

    /// A JPEG stored on its side, with Exif orientation 6, is decoded
    /// turned a quarter turn clockwise: its stored top-left pixel is at the
    /// top right (SPEC §11.1).
    #[test]
    fn a_turned_jpeg_is_decoded_turned() {
        let pixels = |bytes: &[u8]| {
            let image = Image::new(Arc::from(bytes), ImageFormat::Jpeg);
            match decode(&image, None) {
                Some(Decoded::Pixels(pixmap)) => pixmap,
                other => panic!("{other:?}"),
            }
        };
        let stored = pixels(include_bytes!(
            "../../../tests/corpus/figures/assets/photo.jpg"
        ));
        let turned = pixels(include_bytes!(
            "../../../tests/corpus/figures/assets/photo-turned.jpg"
        ));
        assert_eq!((stored.width(), stored.height()), (160, 120));
        assert_eq!((turned.width(), turned.height()), (120, 160));
        for (x, y) in [(0, 0), (159, 0), (0, 119), (37, 81)] {
            assert_eq!(
                stored.pixel(x, y),
                turned.pixel(119 - y, x),
                "the stored pixel ({x}, {y})"
            );
        }
    }

    /// A filter whose region is a thousand times as wide as the drawing
    /// makes no image larger than the canvas needs (#377): the flood, noise
    /// and merge that draw their whole region took 40 GB.
    #[test]
    fn a_region_far_past_the_canvas_is_cut() {
        for (primitive, painted) in [
            ("<feFlood flood-color=\"#f00\"/>", true),
            (
                "<feTurbulence baseFrequency=\"0.1\"/><feFlood flood-color=\"#f00\"/><feMerge><feMergeNode/></feMerge>",
                true,
            ),
            ("<feOffset dx=\"200\"/>", false),
            (
                "<feFlood x=\"-49950\" y=\"-49950\" width=\"20\" height=\"20\"/>",
                false,
            ),
        ] {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><filter id="f" filterUnits="userSpaceOnUse" x="-49950" y="-49950" width="100000" height="100000">{primitive}</filter><path d="M0 0h50v50H0z" fill="#f00" filter="url(#f)"/></svg>"##
            );
            let image = Image::new(Arc::from(svg.as_bytes()), ImageFormat::Svg);
            let decoded = decode(&image, None).unwrap();
            let mut drawn = tiny_skia::Pixmap::new(100, 100).unwrap();
            super::draw(&mut drawn, &decoded, (0.0, 0.0, 100.0, 100.0));
            let alpha = drawn.pixel(25, 25).unwrap().alpha();
            assert_eq!(alpha > 0, painted, "{primitive}: {alpha}");
        }
    }

    /// A tile that lies outside the canvas is still repeated over it, and
    /// two filters of one group with regions of two sizes are drawn, with
    /// primitives that need images of one size (#377).
    #[test]
    fn tiles_and_filters_of_two_sizes_are_drawn() {
        let drawn = |defs: &str, filters: &str| {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{defs}<path d="M0 0h50v50H0z" fill="#f00" style="filter:{filters}"/></svg>"##
            );
            let image = Image::new(Arc::from(svg.as_bytes()), ImageFormat::Svg);
            let decoded = decode(&image, None).unwrap();
            let mut drawn = tiny_skia::Pixmap::new(100, 100).unwrap();
            super::draw(&mut drawn, &decoded, (0.0, 0.0, 100.0, 100.0));
            drawn.pixel(25, 25).unwrap().alpha()
        };
        let filter = |id: &str, region: &str, primitives: &str| {
            format!(
                r#"<filter id="{id}" filterUnits="userSpaceOnUse" {region}>{primitives}</filter>"#
            )
        };
        let tile = filter(
            "t",
            r#"x="-450" y="-450" width="1000" height="1000""#,
            r#"<feFlood x="-450" y="-450" width="20" height="20"/><feTile/>"#,
        );
        assert_eq!(drawn(&tile, "url(#t)"), 255);

        let large = filter(
            "a",
            r#"x="0" y="0" width="100" height="100""#,
            r#"<feOffset dx="1"/>"#,
        );
        for primitives in [
            r#"<feFlood result="x"/><feComposite operator="arithmetic" in="SourceGraphic" in2="x" k2="1"/>"#,
            r#"<feFlood result="x"/><feDisplacementMap in="SourceGraphic" in2="x" scale="1"/>"#,
            r#"<feDiffuseLighting><feDistantLight elevation="60"/></feDiffuseLighting>"#,
        ] {
            let small = filter("b", r#"x="0" y="0" width="50" height="50""#, primitives);
            assert_eq!(
                drawn(&format!("{large}{small}"), "url(#a) url(#b)"),
                255,
                "{primitives}"
            );
        }
    }

    /// A drawing whose filters would take too much work at the size it is
    /// drawn at is drawn with fewer pixels, over the same box (#377).
    #[test]
    fn filters_of_much_work_are_drawn_with_fewer_pixels() {
        let offsets = r#"<feOffset dx="0.001"/>"#.repeat(60);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="100">{offsets}</filter><path d="M0 0h50v100H0z" fill="#f00" filter="url(#f)"/></svg>"##
        );
        let image = Image::new(Arc::from(svg.as_bytes()), ImageFormat::Svg);
        let decoded = decode(&image, None).unwrap();
        let start = std::time::Instant::now();
        let mut drawn = tiny_skia::Pixmap::new(3100, 3100).unwrap();
        super::draw(&mut drawn, &decoded, (100.0, 100.0, 3000.0, 3000.0));
        assert!(start.elapsed() < std::time::Duration::from_secs(60));
        let red = |x, y| {
            let p = drawn.pixel(x, y).unwrap();
            (p.red(), p.alpha())
        };
        assert_eq!(red(50, 1000), (0, 0));
        assert_eq!(red(500, 1000), (255, 255));
        assert_eq!(red(2500, 1000), (0, 0));
    }

    /// A drawing whose pattern tiles or layers would take too many pixels at
    /// the size it is drawn at is drawn with fewer, over the same box
    /// (#1821).
    #[test]
    fn tiles_and_layers_of_many_pixels_are_drawn_with_fewer() {
        let tile = include_str!("../../folio-core/tests/untrusted/tile-huge.svg").to_string();
        let shape = r##"<path d="M0 0h50v100H0z" fill="#f00"/>"##;
        let layers = |defs: &str, layer: &str, count: usize| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{defs}</defs>{}</svg>"#,
                format!("<g {layer}>{shape}</g>").repeat(count)
            )
        };
        let mask = r##"<mask id="m" maskUnits="userSpaceOnUse" width="100" height="100"><path d="M0 0h100v100H0z" fill="#fff"/></mask>"##;
        for svg in [
            tile,
            layers("", r#"opacity="0.99""#, 5000),
            layers(mask, r##"mask="url(#m)""##, 5000),
        ] {
            let image = Image::new(Arc::from(svg.as_bytes()), ImageFormat::Svg);
            let decoded = decode(&image, None).unwrap();
            let start = std::time::Instant::now();
            let mut drawn = tiny_skia::Pixmap::new(1200, 1200).unwrap();
            super::draw(&mut drawn, &decoded, (100.0, 100.0, 1000.0, 1000.0));
            assert!(start.elapsed() < std::time::Duration::from_secs(120));
            let at = |x, y| {
                let p = drawn.pixel(x, y).unwrap();
                (p.red(), p.green(), p.alpha())
            };
            assert_eq!(at(50, 500), (0, 0, 0));
            assert_eq!(at(900, 500), (0, 0, 0));
            let (red, green, alpha) = at(300, 500);
            assert!(red > 130 && green == 0 && alpha == red, "{red} {alpha}");
        }
    }

    /// A drawing with a pattern tile that takes too many pixels at any size
    /// is left out of page images: at one pixel a side, this one's tile
    /// would still take terabytes (#1821).
    #[test]
    fn a_tile_of_too_many_pixels_at_any_size_is_left_out() {
        let svg = include_str!("../../folio-core/tests/untrusted/tile-huge.svg")
            .replace("20000", "100000000");
        let image = Image::new(Arc::from(svg.as_bytes()), ImageFormat::Svg);
        let decoded = decode(&image, None).unwrap();
        let mut drawn = tiny_skia::Pixmap::new(1200, 1200).unwrap();
        super::draw(&mut drawn, &decoded, (100.0, 100.0, 1000.0, 1000.0));
        assert!(drawn.data().iter().all(|byte| *byte == 0));

        // One that takes too many only at its size is drawn on a thin page
        // too, of which one side has a single pixel.
        let svg = include_str!("../../folio-core/tests/untrusted/tile-huge.svg")
            .replace(r#" opacity="0.9""#, "");
        let image = Image::new(Arc::from(svg.as_bytes()), ImageFormat::Svg);
        let decoded = decode(&image, None).unwrap();
        let mut drawn = tiny_skia::Pixmap::new(1200, 2).unwrap();
        super::draw(&mut drawn, &decoded, (100.0, -500.0, 1000.0, 1000.0));
        let red = drawn.pixel(300, 1).unwrap().red();
        assert!(red > 100, "{red}");
    }

    /// A JPEG an SVG drawing embeds is drawn in page images (#766), turned
    /// by its Exif orientation as the PDF writer and the preview show it
    /// (D-708-1): at its natural size the drawing is 120 × 160 and its
    /// pixels are those of the JPEG decoded turned.
    #[test]
    fn a_jpeg_in_svg_is_drawn_turned() {
        let jpeg = include_bytes!("../../../tests/corpus/figures/assets/photo-turned.jpg");
        let mut href = String::from("data:image/jpeg;base64,");
        base64(jpeg, &mut href);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="120" height="160"><image xlink:href="{href}"/></svg>"#
        );
        let image = Image::new(Arc::from(svg.as_bytes()), ImageFormat::Svg);
        let Some(Decoded::Vector(tree)) = decode(&image, None) else {
            panic!("an SVG drawing");
        };
        let mut drawn = tiny_skia::Pixmap::new(120, 160).unwrap();
        resvg::render(&tree, tiny_skia::Transform::default(), &mut drawn.as_mut());
        let jpeg = Image::new(Arc::from(jpeg.as_slice()), ImageFormat::Jpeg);
        let Some(Decoded::Pixels(turned)) = decode(&jpeg, None) else {
            panic!("a JPEG");
        };
        for (x, y) in [(0, 0), (119, 0), (0, 159), (81, 37), (60, 80), (119, 159)] {
            let (a, b) = (drawn.pixel(x, y).unwrap(), turned.pixel(x, y).unwrap());
            let close = |p: u8, q: u8| p.abs_diff(q) <= 2;
            assert!(
                a.alpha() == 255
                    && close(a.red(), b.red())
                    && close(a.green(), b.green())
                    && close(a.blue(), b.blue()),
                "({x}, {y}): drawn {a:?}, the JPEG turned {b:?}"
            );
        }
    }

    /// A GIF an SVG drawing embeds is drawn as a plain GIF figure is: its
    /// first frame at its offset on a canvas the size of its screen, not
    /// stretched over it (#766).
    #[test]
    fn a_gif_in_svg_is_drawn_as_a_plain_one() {
        // A 4 × 4 screen whose first frame is 2 × 2 red at (2, 2).
        let mut gif = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut gif, 4, 4, &[255, 0, 0, 0, 0, 0]).unwrap();
            let frame = gif::Frame {
                left: 2,
                top: 2,
                width: 2,
                height: 2,
                buffer: std::borrow::Cow::Borrowed(&[0, 0, 0, 0]),
                ..gif::Frame::default()
            };
            encoder.write_frame(&frame).unwrap();
        }
        let mut href = String::from("data:image/gif;base64,");
        base64(&gif, &mut href);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="4"><image xlink:href="{href}" image-rendering="optimizeSpeed"/></svg>"#
        );
        let image = Image::new(Arc::from(svg.as_bytes()), ImageFormat::Svg);
        let Some(Decoded::Vector(tree)) = decode(&image, None) else {
            panic!("an SVG drawing");
        };
        let mut drawn = tiny_skia::Pixmap::new(4, 4).unwrap();
        resvg::render(&tree, tiny_skia::Transform::default(), &mut drawn.as_mut());
        let plain = Image::new(Arc::from(gif.as_slice()), ImageFormat::Gif);
        let Some(Decoded::Pixels(plain)) = decode(&plain, None) else {
            panic!("a GIF");
        };
        for y in 0..4 {
            for x in 0..4 {
                assert_eq!(drawn.pixel(x, y), plain.pixel(x, y), "({x}, {y})");
            }
        }
        assert_eq!(drawn.pixel(0, 0).unwrap().alpha(), 0);
        assert_eq!(drawn.pixel(3, 3).unwrap().red(), 255);
    }

    /// A GIF whose screen is 65535 × 65535 is not decoded, rather than
    /// sizing an allocation of 17 GB.
    #[test]
    fn a_huge_gif_screen_is_refused() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00]);
        gif.extend_from_slice(b",\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;");
        assert!(gif_rgba(&gif).is_none());
    }

    /// A PDF figure whose form XObject draws itself, twice, is drawn
    /// without it, in bounded time (#333): the PDF reader does not draw a
    /// form inside itself.
    #[test]
    fn a_form_that_draws_itself_ends() {
        let bytes = include_bytes!("../../folio-core/tests/untrusted/form-cycle.pdf");
        let image = Image::new(bytes.as_slice().into(), ImageFormat::Pdf);
        assert!(decode(&image, None).is_some());
    }

    /// The text of an SVG drawing is drawn in the fonts given for it, as
    /// outlines, and not without them (#293).
    #[test]
    fn svg_text_is_set_in_the_fonts_given() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="20"><text x="0" y="15" font-family="serif">Forces</text></svg>"#;
        let image = Image::new(svg.as_slice().into(), ImageFormat::Svg);
        let mut db = usvg::fontdb::Database::new();
        for family in folio_fonts::bundled() {
            for font in family.faces().map(<[_]>::to_vec).unwrap_or_default() {
                let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(font.data().clone());
                db.load_font_source(usvg::fontdb::Source::Binary(data));
            }
        }
        db.set_serif_family("Source Serif 4");
        let text = |fonts| match decode(&image, fonts) {
            Some(Decoded::Vector(tree)) => tree.has_text_nodes(),
            _ => panic!("the drawing decodes"),
        };
        let db = Arc::new(db);
        assert!(text(Some(db.clone())));
        assert!(!text(None));
        // SVG output embeds the drawing with its text as outlines.
        let uri = super::data_uri(&image, Some(db)).unwrap();
        let embedded = uri.strip_prefix("data:image/svg+xml;base64,").unwrap();
        let mut original = String::new();
        base64(svg, &mut original);
        assert_ne!(embedded, original);
        assert!(super::data_uri(&image, None).unwrap().ends_with(&original));
    }

    /// A family a drawing names in another case, or with spaces around
    /// it, is set in the faces of that family, as the PDF writer sets it
    /// (#682).
    #[test]
    fn svg_families_are_matched_without_regard_to_case() {
        let mut db = usvg::fontdb::Database::new();
        for family in folio_fonts::bundled() {
            for font in family.faces().map(<[_]>::to_vec).unwrap_or_default() {
                let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(font.data().clone());
                db.load_font_source(usvg::fontdb::Source::Binary(data));
            }
        }
        db.set_serif_family("Source Serif 4");
        let options = super::svg_options(Some(Arc::new(folded(db))));
        let face = |family: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="20"><text x="0" y="15" font-family="{family}">F</text></svg>"#
            );
            let tree = usvg::Tree::from_data(svg.as_bytes(), &options).unwrap();
            let usvg::Node::Text(text) = &tree.root().children()[0] else {
                panic!("the drawing has its text");
            };
            let id = text.layouted()[0].positioned_glyphs[0].font;
            options.fontdb.face(id).unwrap().post_script_name.clone()
        };
        assert_eq!(face("'Source Sans 3'"), "SourceSans3-Regular");
        assert_eq!(face("'source sans 3'"), "SourceSans3-Regular");
        assert_eq!(face("' SOURCE SANS 3 ', serif"), "SourceSans3-Regular");
        assert_eq!(face("Nope"), "SourceSerif4-Regular");

        // Faces that spell one family in two ways.
        let mut db = usvg::fontdb::Database::new();
        for (font, family) in folio_fonts::bundled()
            .iter()
            .flat_map(|family| family.faces().map(<[_]>::to_vec).unwrap_or_default())
            .filter(|font| font.info().postscript_name.starts_with("NewCM10-"))
            .filter(|font| font.info().variant.style == folio_fonts::FontStyle::Normal)
            .map(|font| {
                let bold = font.info().variant.weight > 400;
                (font, if bold { "FOO Sans" } else { "Foo Sans" })
            })
        {
            let mut scratch = usvg::fontdb::Database::new();
            let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(font.data().clone());
            scratch.load_font_source(usvg::fontdb::Source::Binary(data));
            let mut info = scratch.faces().next().unwrap().clone();
            info.families = vec![(family.into(), usvg::fontdb::Language::English_UnitedStates)];
            db.push_face_info(info);
        }
        db.set_serif_family("foo sans");
        let options = super::svg_options(Some(Arc::new(folded(db))));
        let face = |family: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="20"><text x="0" y="15" font-weight="bold" font-family="{family}">F</text></svg>"#
            );
            let tree = usvg::Tree::from_data(svg.as_bytes(), &options).unwrap();
            let usvg::Node::Text(text) = &tree.root().children()[0] else {
                panic!("the drawing has its text");
            };
            let id = text.layouted()[0].positioned_glyphs[0].font;
            options.fontdb.face(id).unwrap().post_script_name.clone()
        };
        // Faces that spell one family in two ways are one family: the
        // closest weight is chosen among them all.
        assert_eq!(face("FOO Sans"), "NewCM10-Bold");
        assert_eq!(face("Foo Sans"), "NewCM10-Bold");
        assert_eq!(face("foo sans"), "NewCM10-Bold");
    }

    /// A database whose faces also answer to their names folded, as the
    /// PDF writer's `SvgFonts` gives them.
    fn folded(db: usvg::fontdb::Database) -> usvg::fontdb::Database {
        let mut out = usvg::fontdb::Database::new();
        for face in db.faces() {
            let mut face = face.clone();
            let folded: Vec<_> = face
                .families
                .iter()
                .map(|(name, language)| (name.trim().to_lowercase(), *language))
                .collect();
            for name in folded {
                if !face.families.contains(&name) {
                    face.families.push(name);
                }
            }
            out.push_face_info(face);
        }
        out.set_serif_family(db.family_name(&usvg::fontdb::Family::Serif));
        out
    }

    #[test]
    fn base64_pads() {
        let encode = |b: &[u8]| {
            let mut s = String::new();
            base64(b, &mut s);
            s
        };
        assert_eq!(encode(b""), "");
        assert_eq!(encode(b"f"), "Zg==");
        assert_eq!(encode(b"fo"), "Zm8=");
        assert_eq!(encode(b"foo"), "Zm9v");
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
    }
}
