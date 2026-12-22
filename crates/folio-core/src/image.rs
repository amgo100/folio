//! Images (SPEC §7.2, §11.1): the file an `image` element names, read as
//! an [`Image`] of its format, with the size it has of itself.
//!
//! - **Formats**: JPEG, PNG, WebP and GIF (its first frame), SVG, and PDF
//!   (its first page), told by the file's first bytes, not its name.
//! - **Natural size**: a raster image is as large as its pixels at 96 per
//!   inch (a CSS pixel, ¾ pt), an SVG drawing as its `width` and `height`
//!   (or its `viewBox`) in CSS pixels, a PDF page as its crop box,
//!   turned as the page is. A JPEG photograph is turned as its Exif
//!   orientation says ([`folio_component::Orientation`]), so one a phone
//!   stored sideways is as wide as it is shown. Layout scales it from
//!   there (SPEC §7.2, §11.1).
//!
//! Each file is read once per content: [`load_image`] is a query on the
//! file, so an edit elsewhere reads no image again.

use std::collections::HashMap;
use std::sync::Arc;

use ecow::{EcoString, eco_format};
use folio_component::{Abs, Image, ImageFormat, Size};

use crate::db::{DataFile, Db};

/// How many points a CSS pixel is: 96 pixels to the inch.
pub const PIXEL: f64 = 0.75;

/// An image file read: the image, and the size it has of itself.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct LoadedImage {
    /// The image.
    pub image: Image,
    /// Its natural size (see the module's documentation).
    pub size: Size,
    /// Whether it is an SVG drawing with text, which the PDF writer and
    /// `folio-render` set in the fonts the project pins, never the
    /// machine's others, so that output does not depend on the machine
    /// (SPEC §11.1, §2.4).
    pub text: bool,
    /// Whether it is an SVG drawing that paints in `currentColor`, which
    /// the text stage gives the colour of its text ([`recolour`], SPEC
    /// §7.2, #1642).
    pub current_color: bool,
}

/// The image in a file, or why it cannot be read: a format Folio does not
/// read, or a file of a format it reads that is broken.
#[salsa::tracked(returns(ref))]
pub fn load_image(db: &dyn Db, file: DataFile) -> Result<LoadedImage, EcoString> {
    let bytes = file.bytes(db);
    read_image(bytes.shared())
}

/// The most pixels an image may have: 8,192 × 8,192. A larger one is
/// refused before it is decoded, as decoding it could take more memory than
/// the machine has.
pub const MAX_PIXELS: u64 = 8_192 * 8_192;

/// The most memory the rasters of one image may take decoded: 256 MB,
/// 8,192 × 8,192 pixels at four bytes each (RGBA). A pixel takes four bytes
/// or more: a 16-bit RGBA PNG takes eight. The rasters an SVG or PDF figure
/// holds count together, so that a figure cannot bring in a raster larger
/// than a raster file may be. It is the limit the PDF reader applies to the
/// images it decodes (`hayro_syntax::MAX_IMAGE_BYTES`).
pub const MAX_IMAGE_BYTES: u64 = MAX_PIXELS * 4;

/// The longest side of an image's natural size, in points: the most any
/// length may be (SPEC §5.1), so that layout and the PDF stay in range.
pub const MAX_SIDE: f64 = 1_000_000.0;

/// The image in a file's bytes, as [`load_image`] reads it. A raster image
/// is decoded once here, so that a file the PDF writer and the renderer
/// could not decode is reported by every build, `folio check` included.
pub fn read_image(bytes: Arc<[u8]>) -> Result<LoadedImage, EcoString> {
    let Some(format) = ImageFormat::detect(&bytes) else {
        return Err(
            "this file is not an image Folio can read: JPEG, PNG, WebP, GIF, SVG or PDF".into(),
        );
    };
    let broken = |why: &dyn std::fmt::Display| -> EcoString {
        eco_format!("this {} file cannot be read: {why}", format.name())
    };
    let mut text = false;
    let (width, height) = match format {
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Webp | ImageFormat::Gif => {
            let size = imagesize::blob_size(&bytes).map_err(|e| broken(&e))?;
            let decoded = raster_bytes(format, &bytes).map_err(|e| broken(&e))?;
            let pixels = (size.width as u64).saturating_mul(size.height as u64);
            if pixels > MAX_PIXELS || decoded > MAX_IMAGE_BYTES {
                return Err(eco_format!(
                    "this {} image is too large: {} × {} pixels, {} decoded, more than the {} Folio reads",
                    format.name(),
                    size.width,
                    size.height,
                    megabytes(decoded),
                    megabytes(MAX_IMAGE_BYTES)
                ));
            }
            decodes(format, &bytes).map_err(|e| broken(&e))?;
            let (width, height) = (size.width as f64 * PIXEL, size.height as f64 * PIXEL);
            let image = Image::new(bytes.clone(), format);
            // The size shown: the stored one's sides swapped for a quarter
            // turn, a swap that is its own inverse.
            let shown = image.orientation().stored_size(width, height);
            return finish(image, shown, false);
        }
        ImageFormat::Svg => {
            let tree = usvg::Tree::from_data(&bytes, &svg_options()).map_err(|e| broken(&e))?;
            svg_filters_fit(&tree).map_err(|e| broken(&e))?;
            svg_rasters_fit(&tree).map_err(|e| broken(&e))?;
            text = svg_has_text(&bytes);
            let size = tree.size();
            (
                f64::from(size.width()) * PIXEL,
                f64::from(size.height()) * PIXEL,
            )
        }
        ImageFormat::Pdf => {
            // Within the reader's limits, and a panic in it is the file's
            // fault, as in `pdf_page_fits`.
            let pdf = std::panic::catch_unwind(|| {
                hayro_syntax::Pdf::new_limited(Arc::new(Shared(bytes.clone())))
            })
            .map_err(|_| broken(&"the PDF reader failed on it"))?
            .map_err(|e| broken(&format_args!("{e:?}")))?;
            // Pages past a limit are missing.
            let first = pdf.pages().first();
            pdf_within_limits(&pdf).map_err(|e| broken(&e))?;
            let Some(page) = first else {
                return Err(broken(&"it has no pages"));
            };
            let (width, height) = page.render_dimensions();
            let (width, height) = (f64::from(width), f64::from(height));
            // The size is checked first, as reading the page takes longer.
            natural_size_fits(format, width, height)?;
            pdf_page_fits(&pdf, page).map_err(|e| broken(&e))?;
            (width, height)
        }
    };
    finish(Image::new(bytes, format), (width, height), text)
}

/// An image read, with its natural size in points, checked.
fn finish(image: Image, (width, height): (f64, f64), text: bool) -> Result<LoadedImage, EcoString> {
    natural_size_fits(image.format(), width, height)?;
    let current_color = image.format() == ImageFormat::Svg && uses_current_color(image.bytes());
    Ok(LoadedImage {
        image,
        size: Size::new(Abs::pt(width), Abs::pt(height)),
        text,
        current_color,
    })
}

/// Checks an image's natural size, in points: positive, finite and at most
/// [`MAX_SIDE`] on each side.
fn natural_size_fits(format: ImageFormat, width: f64, height: f64) -> Result<(), EcoString> {
    if !(width > 0.0 && height > 0.0 && width.is_finite() && height.is_finite()) {
        return Err(eco_format!(
            "this {} file cannot be read: it has no size",
            format.name()
        ));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(eco_format!(
            "this {} image is too large: {width:.0} × {height:.0} pt, more than the {MAX_SIDE:.0} pt Folio lays out",
            format.name()
        ));
    }
    Ok(())
}

/// How every stage parses SVG: without fonts, so that output does not
/// depend on the machine's, and with images only from `data:` URLs, so
/// that a drawing reads no file, inside the project or out of it.
pub fn svg_options() -> usvg::Options<'static> {
    usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    }
}

/// Megabytes of 2²⁰ bytes, rounded to the nearest, for messages.
fn megabytes(bytes: u64) -> EcoString {
    eco_format!("{} MB", bytes.saturating_add(1 << 19) >> 20)
}

/// The memory a raster file takes decoded: its pixels at four bytes each,
/// or more for a PNG of more channels or bits (a 16-bit RGBA PNG takes
/// eight), which the PDF writer keeps. Reads only the file's header.
fn raster_bytes(format: ImageFormat, bytes: &[u8]) -> Result<u64, String> {
    let size = imagesize::blob_size(bytes).map_err(|e| e.to_string())?;
    let mut per_pixel = 4;
    if format == ImageFormat::Png {
        let reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .map_err(|e| e.to_string())?;
        per_pixel = per_pixel.max(reader.info().bytes_per_pixel() as u64);
    }
    Ok((size.width as u64)
        .saturating_mul(size.height as u64)
        .saturating_mul(per_pixel))
}

/// The side, in pixels, that an SVG drawing with filters is drawn at least
/// at: the PDF writer and the renderer draw its filters with fewer pixels
/// where they would take more than [`resvg::MAX_FILTER_WORK`], and a
/// drawing whose filters take more even at this size is unreadable.
const FILTER_SIDE: f64 = 256.0;

/// Checks that the filters of an SVG drawing, which every target but a
/// vector one draws as pixels, take a bounded amount of work with its longer
/// side at [`FILTER_SIDE`] pixels. A drawing whose masks, patterns or
/// filters draw each other again and again fails too, so this check comes
/// before any other walk of the tree.
fn svg_filters_fit(tree: &usvg::Tree) -> Result<(), String> {
    let side = f64::from(tree.size().width().max(tree.size().height()));
    let work = resvg::TreeFilterWork::of(tree).total();
    // Not `>`, so that work that is no number fails too.
    if work.at(FILTER_SIDE / side) <= resvg::MAX_FILTER_WORK {
        return Ok(());
    }
    Err("its filters, masks or patterns take more work to draw than Folio does; make the filter regions smaller or use fewer filters".into())
}

/// Checks the rasters an SVG drawing holds (as `data:` URLs, in it or in
/// the SVG drawings it holds): together they take at most
/// [`MAX_IMAGE_BYTES`] decoded, by their headers, each counted once by its
/// bytes however often it is drawn; drawn as often as they are, at most
/// [`MAX_DRAWN_BYTES`], as a renderer decodes a raster where it is drawn.
/// Then each decodes, one at a time, so that a raster the PDF writer could
/// not decode is reported by every build, as a raster file is.
fn svg_rasters_fit(tree: &usvg::Tree) -> Result<(), String> {
    let rasters = svg_rasters(tree);
    let (mut total, mut drawn) = (0u64, 0u64);
    for raster in &rasters {
        let bytes = raster_bytes(raster.format, &raster.data)
            .map_err(|e| format!("a {} image in it cannot be read: {e}", raster.format.name()))?;
        total = total.saturating_add(bytes);
        drawn = drawn.saturating_add(bytes.saturating_mul(raster.uses));
    }
    too_large(total)?;
    if drawn > MAX_DRAWN_BYTES {
        return Err(format!(
            "its images are drawn so often that drawing them decodes {}, more than the {} Folio draws",
            megabytes(drawn),
            megabytes(MAX_DRAWN_BYTES)
        ));
    }
    for raster in &rasters {
        decodes(raster.format, &raster.data)
            .map_err(|e| format!("a {} image in it cannot be read: {e}", raster.format.name()))?;
    }
    Ok(())
}

/// The most bytes the rasters of an SVG drawing may take decoded, counted
/// as often as they are drawn: four times [`MAX_IMAGE_BYTES`].
pub const MAX_DRAWN_BYTES: u64 = MAX_IMAGE_BYTES * 4;

/// A distinct raster of an SVG drawing.
struct SvgRaster {
    format: ImageFormat,
    data: Arc<Vec<u8>>,
    /// How many images draw it.
    uses: u64,
}

/// The distinct rasters of an SVG drawing and of the SVG drawings it holds,
/// in document order. Images that share their data (as `use` elements
/// copy them) are told apart without reading it; others by their bytes.
fn svg_rasters(tree: &usvg::Tree) -> Vec<SvgRaster> {
    #[derive(Default)]
    struct Seen {
        by_pointer: HashMap<*const Vec<u8>, usize>,
        by_bytes: HashMap<Arc<Vec<u8>>, usize>,
        out: Vec<SvgRaster>,
    }
    fn walk(group: &usvg::Group, seen: &mut Seen) {
        for node in group.children() {
            if let usvg::Node::Image(image) = node {
                let (format, data) = match image.kind() {
                    usvg::ImageKind::JPEG(data) => (ImageFormat::Jpeg, data),
                    usvg::ImageKind::PNG(data) => (ImageFormat::Png, data),
                    usvg::ImageKind::GIF(data) => (ImageFormat::Gif, data),
                    usvg::ImageKind::WEBP(data) => (ImageFormat::Webp, data),
                    usvg::ImageKind::SVG(tree) => {
                        walk(tree.root(), seen);
                        continue;
                    }
                };
                let index = match seen.by_pointer.get(&Arc::as_ptr(data)) {
                    Some(&index) => index,
                    None => {
                        let next = seen.out.len();
                        let index = *seen.by_bytes.entry(data.clone()).or_insert(next);
                        if index == next {
                            seen.out.push(SvgRaster {
                                format,
                                data: data.clone(),
                                uses: 0,
                            });
                        }
                        seen.by_pointer.insert(Arc::as_ptr(data), index);
                        index
                    }
                };
                seen.out[index].uses += 1;
            }
            if let usvg::Node::Group(group) = node {
                walk(group, seen);
            }
            node.subroots(|root| walk(root, seen));
        }
    }
    let mut seen = Seen::default();
    walk(tree.root(), &mut seen);
    seen.out
}

/// The error for rasters in a figure that take more than
/// [`MAX_IMAGE_BYTES`] decoded.
fn too_large(total: u64) -> Result<(), String> {
    if total > MAX_IMAGE_BYTES {
        return Err(format!(
            "the images in it take {} decoded, more than the {} Folio reads",
            megabytes(total),
            megabytes(MAX_IMAGE_BYTES)
        ));
    }
    Ok(())
}

/// Checks that what was read of a PDF file so far took no more than a file
/// may.
fn pdf_within_limits(pdf: &hayro_syntax::Pdf) -> Result<(), String> {
    match pdf.limit_reached() {
        Some(hayro_syntax::Limit::Stream) => Err(format!(
            "its streams take more than the {} decompressed that Folio reads",
            megabytes(hayro_syntax::MAX_STREAM_BYTES)
        )),
        Some(hayro_syntax::Limit::Read) => {
            Err("its page takes more work to draw than Folio does".into())
        }
        None => Ok(()),
    }
}

/// Checks that a PDF figure's page can be drawn within the PDF reader's
/// limits, by converting it to SVG as the PDF writer and the renderer do:
/// no form XObject that draws itself, no more work than the reader does,
/// images that take at most [`MAX_IMAGE_BYTES`] decoded together, and
/// other streams that decompress to at most as much together, or to
/// [`hayro_syntax::MAX_READ_BYTES`] counted as often as they are read.
fn pdf_page_fits(
    pdf: &hayro_syntax::Pdf,
    page: &hayro_syntax::page::Page<'_>,
) -> Result<(), String> {
    use hayro_svg::hayro_interpret::{InterpreterSettings, InterpreterWarning};
    use std::sync::Mutex;
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let sink = warnings.clone();
    let settings = InterpreterSettings {
        warning_sink: Arc::new(move |warning| {
            if let Ok(mut warnings) = sink.lock() {
                warnings.push(warning);
            }
        }),
        ..InterpreterSettings::default()
    };
    // A panic in the reader, on a file it does not expect, is the file's
    // fault: it is reported as the file not read, as the writers would not
    // read it either.
    let svg = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        hayro_svg::convert(
            page,
            &hayro_svg::RenderCache::new(),
            &settings,
            &hayro_svg::SvgRenderSettings::default(),
        )
    }))
    .map_err(|_| "the PDF reader failed on its page".to_string())?;
    let warnings = warnings.lock().map_err(|e| e.to_string())?;
    for warning in warnings.iter() {
        match warning {
            InterpreterWarning::FormCycle => {
                return Err("a form XObject in it draws itself".into());
            }
            InterpreterWarning::TooComplex => {
                return Err("its page takes more work to draw than Folio does".into());
            }
            InterpreterWarning::ImageTooLarge => {
                return Err(format!(
                    "the images in it take more than the {} decoded that Folio reads",
                    megabytes(MAX_IMAGE_BYTES)
                ));
            }
            _ => {}
        }
    }
    pdf_within_limits(pdf)?;
    // The writers parse the page converted as an SVG drawing, which holds a
    // copy of an image for each time it is drawn: the drawing is checked as
    // an SVG file is, so that one the writers could not parse, or whose
    // copies take too much to draw, is reported here too.
    let tree = usvg::Tree::from_data(svg.as_bytes(), &svg_options())
        .map_err(|e| format!("its page converts to a drawing that cannot be read: {e}"))?;
    svg_rasters_fit(&tree)
}

/// Whether an SVG drawing names `currentColor`, in any case: a keyword of
/// CSS, which an attribute, a `style` or a style sheet may write. A
/// drawing that only mentions it, in a comment or its text, is recoloured
/// too, which changes nothing it draws.
fn uses_current_color(bytes: &[u8]) -> bool {
    const WORD: &[u8] = b"currentcolor";
    bytes
        .windows(WORD.len())
        .any(|window| window.eq_ignore_ascii_case(WORD))
}

/// An SVG drawing that paints in `currentColor`, with that colour set to
/// `color` (SPEC §7.2, #1642): a `color` declaration in its root
/// element's `style` attribute, which every element inherits unless it
/// sets its own, and which outranks the root's `color` attribute and the
/// drawing's style sheets, as the text's colour wins over the drawing's
/// own (D-1642-2). The root's own `color` declarations are left out of the
/// attribute, and the rest of the file is kept byte for byte, so that the
/// same drawing in the same colour is always the same bytes, which each
/// writer stores once. `None` for an image that is no such drawing, or
/// that already has that colour.
pub fn recolour(image: &Image, color: folio_component::Color) -> Option<Image> {
    if image.format() != ImageFormat::Svg || !uses_current_color(image.bytes()) {
        return None;
    }
    let source = std::str::from_utf8(image.bytes()).ok()?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    let document = roxmltree::Document::parse_with_options(source, options).ok()?;
    let root = document.root_element();
    let declaration = format!("color:{}", css_color(color));
    let mut out = String::with_capacity(source.len() + 24);
    match root
        .attributes()
        .find(|a| a.name() == "style" && a.namespace().is_none())
    {
        Some(attribute) => {
            let range = attribute.range_value();
            // Read decoded, so that an entity's `;` divides nothing, and
            // written back escaped.
            let written = attribute.value();
            // The declarations other than `color`, then the text's.
            let mut kept: Vec<&str> = written
                .split(';')
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .filter(|d| {
                    let property = d.split(':').next().unwrap_or_default().trim();
                    !property.eq_ignore_ascii_case("color")
                })
                .collect();
            kept.push(&declaration);
            let style = kept.join(";");
            if style == written {
                return None;
            }
            out.push_str(source.get(..range.start)?);
            for c in style.chars() {
                match c {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '"' => out.push_str("&quot;"),
                    '\'' => out.push_str("&apos;"),
                    c => out.push(c),
                }
            }
            out.push_str(source.get(range.end..)?);
        }
        None => {
            // After the root's tag name: `<svg`, or `<s:svg` with a prefix.
            let start = root.range().start;
            let tag = source.get(start..)?;
            let name = tag
                .char_indices()
                .skip(1)
                .find(|(_, c)| c.is_whitespace() || *c == '/' || *c == '>')
                .map(|(i, _)| start + i)?;
            out.push_str(&source[..name]);
            out.push_str(" style=\"");
            out.push_str(&declaration);
            out.push('"');
            out.push_str(&source[name..]);
        }
    }
    Some(Image::new(Arc::from(out.into_bytes()), ImageFormat::Svg))
}

/// An icon's SVG drawing as Word and PowerPoint are given it (SPEC §11.2,
/// §11.3, #1642): a drawing that paints in `currentColor`, as Folio reads
/// it, written again by `usvg`, with `currentColor` resolved to the colour
/// it was given, styles as attributes and nothing it would fetch, so that
/// Office draws what PDF draws, as vectors. `None` for a drawing with
/// text, which the writers export from Folio's rendering in the project's
/// fonts, and for any other image, which they give as a picture of
/// Folio's rendering.
pub fn office_svg(image: &Image) -> Option<Vec<u8>> {
    if image.format() != ImageFormat::Svg
        || !uses_current_color(image.bytes())
        || svg_has_text(image.bytes())
    {
        return None;
    }
    let tree = usvg::Tree::from_data(image.bytes(), &svg_options()).ok()?;
    Some(tree.to_string(&usvg::WriteOptions::default()).into_bytes())
}

/// A colour as SVG writes it: `#rrggbb`, or `rgba(..)` where it is not
/// opaque.
fn css_color(color: folio_component::Color) -> String {
    if color.a == 255 {
        format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
    } else {
        // An alpha in thousandths, so that the bytes are the same on
        // every platform.
        let alpha = u32::from(color.a) * 1000 / 255;
        format!(
            "rgba({},{},{},{}.{:03})",
            color.r,
            color.g,
            color.b,
            alpha / 1000,
            alpha % 1000
        )
    }
}

/// Whether an SVG drawing has a `text` element.
fn svg_has_text(bytes: &[u8]) -> bool {
    const SVG: &str = "http://www.w3.org/2000/svg";
    let Ok(source) = std::str::from_utf8(bytes) else {
        return false;
    };
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    let Ok(document) = roxmltree::Document::parse_with_options(source, options) else {
        return false;
    };
    document.descendants().any(|node| {
        let name = node.tag_name();
        node.is_element() && name.name() == "text" && name.namespace().is_none_or(|ns| ns == SVG)
    })
}

/// Decodes a raster image's first frame whole, or says why it cannot be.
fn decodes(format: ImageFormat, bytes: &[u8]) -> Result<(), String> {
    use std::io::Cursor;
    match format {
        ImageFormat::Png => {
            let mut reader = png::Decoder::new(Cursor::new(bytes))
                .read_info()
                .map_err(|e| e.to_string())?;
            let size = reader
                .output_buffer_size()
                .ok_or("its size does not fit in memory")?;
            let mut buf = vec![0; size];
            reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        }
        ImageFormat::Jpeg => {
            let cursor = zune_jpeg::zune_core::bytestream::ZCursor::new(bytes);
            zune_jpeg::JpegDecoder::new(cursor)
                .decode()
                .map_err(|e| format!("{e:?}"))?;
        }
        ImageFormat::Webp => {
            let mut decoder =
                image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
            let size = decoder
                .output_buffer_size()
                .ok_or("its size does not fit in memory")?;
            let mut buf = vec![0; size];
            decoder.read_image(&mut buf).map_err(|e| e.to_string())?;
        }
        ImageFormat::Gif => {
            let mut options = gif::DecodeOptions::new();
            options.set_color_output(gif::ColorOutput::RGBA);
            options.set_memory_limit(gif::MemoryLimit::Bytes(
                std::num::NonZeroU64::new(MAX_IMAGE_BYTES).expect("not zero"),
            ));
            let mut decoder = options
                .read_info(Cursor::new(bytes))
                .map_err(|e| e.to_string())?;
            decoder
                .read_next_frame()
                .map_err(|e| e.to_string())?
                .ok_or("it has no frames")?;
        }
        ImageFormat::Svg | ImageFormat::Pdf => {}
    }
    Ok(())
}

/// Bytes shared with a reader that takes an `Arc` of something sized.
struct Shared(Arc<[u8]>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(text: &str) -> Image {
        Image::new(Arc::from(text.as_bytes()), ImageFormat::Svg)
    }

    fn text(image: &Image) -> &str {
        std::str::from_utf8(image.bytes()).unwrap()
    }

    #[test]
    fn recolour_sets_the_root_colour() {
        let red = folio_component::Color::rgb(0xd6, 0x27, 0x28);
        let image = svg(
            r#"<s:svg xmlns:s="http://www.w3.org/2000/svg"><s:rect fill="CurrentColor"/></s:svg>"#,
        );
        let recoloured = recolour(&image, red).unwrap();
        assert_eq!(
            text(&recoloured),
            r##"<s:svg style="color:#d62728" xmlns:s="http://www.w3.org/2000/svg"><s:rect fill="CurrentColor"/></s:svg>"##
        );
        // Already that colour, and a drawing in its own colours: no change.
        assert!(recolour(&recoloured, red).is_none());
        assert!(recolour(&svg(r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#), red).is_none());
        // A colour that is not opaque, in thousandths.
        let half = folio_component::Color { a: 128, ..red };
        assert!(
            text(&recolour(&image, half).unwrap())
                .contains(r#"style="color:rgba(214,39,40,0.501)""#)
        );
        // A root's own colour in its style gives way; its other
        // declarations stay.
        let styled = svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" style="opacity: 0.5; COLOR: blue"><rect fill="currentColor"/></svg>"#,
        );
        assert!(
            text(&recolour(&styled, red).unwrap())
                .contains(r#"style="opacity: 0.5;color:#d62728""#)
        );
        // An entity in it stays one.
        let quoted = svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" style="font-family:&quot;Foo&quot;;color:red"><rect fill="currentColor"/></svg>"#,
        );
        assert!(
            text(&recolour(&quoted, red).unwrap())
                .contains(r#"style="font-family:&quot;Foo&quot;;color:#d62728""#)
        );
        // It still reads, in the size it had.
        let read = read_image(recoloured.bytes().clone()).unwrap();
        assert!(read.current_color);
    }

    #[test]
    fn svg_size_in_points() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"/>"#;
        let loaded = read_image(Arc::from(&svg[..])).unwrap();
        assert_eq!(loaded.image.format(), ImageFormat::Svg);
        assert_eq!(loaded.size, Size::new(Abs::pt(150.0), Abs::pt(75.0)));
    }

    #[test]
    fn svg_reads_no_files() {
        // A PNG that the default resolver would read from the disk.
        let png = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/corpus/figures/assets/wave.png"
        );
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="{png}" width="10" height="10"/></svg>"#
        );
        let read = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default()).unwrap();
        assert!(read.root().has_children(), "the default reads the file");
        let tree = usvg::Tree::from_data(svg.as_bytes(), &svg_options()).unwrap();
        assert!(!tree.root().has_children());
    }

    #[test]
    fn text_in_svg() {
        let with = |body: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{body}</svg>"#
            );
            svg_has_text(svg.as_bytes())
        };
        assert!(with("<text>Hi</text>"));
        assert!(!with(
            "<!-- <text> was here --><rect width='1' height='1'/>"
        ));
        assert!(!with("<textArea/>"));
    }

    /// The core's limit is the one the PDF reader applies.
    #[test]
    fn limit_matches_the_pdf_reader() {
        assert_eq!(MAX_IMAGE_BYTES, hayro_syntax::MAX_IMAGE_BYTES);
    }

    /// A form XObject that draws itself is refused, by its first `Do`
    /// (#333).
    #[test]
    fn a_form_that_draws_itself() {
        let bytes = include_bytes!("../tests/untrusted/form-cycle-once.pdf");
        let error = read_image(Arc::from(&bytes[..])).unwrap_err();
        assert_eq!(
            error,
            "this PDF file cannot be read: a form XObject in it draws itself"
        );
    }

    /// A PNG of a size, 8-bit RGBA, with a header and no pixels.
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8; 4], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        };
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(b"IHDR", &ihdr);
        chunk(b"IDAT", &[0x78, 0x01, 0x01, 0x00, 0x00, 0xff, 0xff]);
        chunk(b"IEND", &[]);
        out
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn svg_of(pngs: &[Vec<u8>]) -> usvg::Tree {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let base64 = |bytes: &[u8]| {
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let n = chunk
                    .iter()
                    .enumerate()
                    .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
                for i in 0..4 {
                    out.push(if i <= chunk.len() {
                        ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char
                    } else {
                        '='
                    });
                }
            }
            out
        };
        let images: String = pngs
            .iter()
            .enumerate()
            .map(|(i, png)| {
                format!(
                    r#"<image x="{i}" width="1" height="1" href="data:image/png;base64,{}"/>"#,
                    base64(png)
                )
            })
            .collect();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{images}</svg>"#
        );
        usvg::Tree::from_data(svg.as_bytes(), &svg_options()).unwrap()
    }

    /// A raster an SVG drawing repeats counts once, by its bytes; distinct
    /// ones count together (#333).
    #[test]
    fn svg_rasters_count_once_each() {
        let png = png_header(6_000, 6_000);
        let repeated = svg_of(&vec![png.clone(); 10]);
        let rasters = svg_rasters(&repeated);
        assert_eq!(rasters.len(), 1);
        assert_eq!(rasters[0].uses, 10);
        let error = svg_rasters_fit(&repeated).unwrap_err();
        assert!(error.contains("drawn so often"), "{error}");
        let distinct = svg_of(&[png, png_header(6_000, 6_001)]);
        assert_eq!(svg_rasters(&distinct).len(), 2);
        let error = svg_rasters_fit(&distinct).unwrap_err();
        assert!(error.contains("more than the 256 MB"), "{error}");
    }

    /// A raster in an SVG drawing that does not decode is reported, as the
    /// PDF writer would fail on it.
    #[test]
    fn a_broken_raster_in_an_svg() {
        let error = svg_rasters_fit(&svg_of(&[png_header(10, 10)])).unwrap_err();
        assert!(
            error.starts_with("a PNG image in it cannot be read"),
            "{error}"
        );
    }

    #[test]
    fn megabytes_round() {
        assert_eq!(megabytes(MAX_IMAGE_BYTES), "256 MB");
        assert_eq!(megabytes(0), "0 MB");
        assert_eq!(megabytes((1 << 20) + (1 << 19)), "2 MB");
        assert_eq!(megabytes(u64::MAX), "17592186044415 MB");
    }

    #[test]
    fn unknown_and_broken_files() {
        assert!(read_image(Arc::from(&b"hello"[..])).is_err());
        let broken = read_image(Arc::from(&b"\x89PNG\r\n\x1a\nxx"[..])).unwrap_err();
        assert!(
            broken.starts_with("this PNG file cannot be read"),
            "{broken}"
        );
    }
}
