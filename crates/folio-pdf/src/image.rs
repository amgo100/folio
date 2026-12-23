//! Images in PDF (SPEC §11.1): JPEG passed through, turned as its Exif
//! orientation says by the matrix it is drawn with; PNG, WebP and GIF
//! decoded and compressed by krilla, SVG drawn as vector paths through
//! `usvg`, and PDF figures placed as form XObjects; where a PDF/UA level
//! forbids embedded pages, a PDF figure is converted to SVG first (through
//! `hayro-svg`), so that it stays vector and its text becomes outlines.

use std::sync::Arc;

use ecow::{EcoString, eco_format};
use folio_component::{Image, ImageFormat, Orientation};
use krilla::Data;
use krilla::geom::{Size, Transform};
use krilla::image::Image as KImage;
use krilla::pdf::{Pdf, PdfDocument};
use krilla::surface::Surface;
use krilla_svg::{SurfaceExt, SvgSettings};

use crate::Standard;
use crate::svg_fonts::SvgFonts;

/// An image as krilla draws it.
#[derive(Clone)]
pub(crate) enum Drawable {
    /// Pixels, encoded once per image, and how they are turned to show
    /// them.
    Raster(KImage, Orientation),
    /// A drawing, as vector paths.
    Svg(Arc<usvg::Tree>),
    /// The first page of a PDF document, as a form XObject.
    Pdf(PdfDocument),
}

/// An image prepared, with the warning drawing it gives, or why it cannot
/// be drawn.
pub(crate) type Prepared = Result<(Drawable, Option<EcoString>), EcoString>;

/// Bytes shared with krilla and hayro, which take an `Arc` of something
/// sized.
struct Shared(Arc<[u8]>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

fn data(image: &Image) -> Data {
    let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(Shared(image.bytes().clone()));
    Data::from(shared)
}

/// The image ready to draw, or why it cannot be: a file broken in a way
/// that reading its size did not show. A PDF figure is embedded as it is
/// in a file written for the standard `embed`, and converted to vector
/// paths where that is `None`. One of a version newer than the file's, as
/// PDF 2.0 is than the PDF 1.7 of PDF/UA-1, is converted too, with
/// a warning, the second value (SPEC §11.1).
pub(crate) fn prepare(image: &Image, embed: Option<Standard>, fonts: &SvgFonts) -> Prepared {
    let broken = |why: &dyn std::fmt::Display| -> EcoString {
        eco_format!(
            "this {} image cannot be drawn: {why}",
            image.format().name()
        )
    };
    // Pixels are not interpolated: PDF/A forbids it, and viewers smooth
    // scaled images themselves.
    let raster = match image.format() {
        ImageFormat::Jpeg => Some(KImage::from_jpeg(data(image), false)),
        ImageFormat::Png => Some(KImage::from_png(data(image), false)),
        ImageFormat::Webp => Some(KImage::from_webp(data(image), false)),
        // A GIF's first frame on its screen, as page images and the preview
        // show it (#775); krilla would draw the frame alone over the screen.
        ImageFormat::Gif => {
            Some(gif_canvas(image.bytes()).and_then(|c| KImage::from_custom(c, false)))
        }
        ImageFormat::Svg | ImageFormat::Pdf => None,
    };
    if let Some(raster) = raster {
        return raster
            .map(|r| (Drawable::Raster(r, image.orientation()), None))
            .map_err(|e| broken(&e));
    }
    if image.format() == ImageFormat::Svg {
        return svg(image.bytes(), fonts)
            .map(|d| (d, None))
            .map_err(|e| broken(&e));
    }
    // Within the limits `folio_core::image::read_image` read it in: an
    // embedded page also brings objects that reading it did not need.
    let pdf = Pdf::new_limited(Arc::new(Shared(image.bytes().clone())))
        .map_err(|e| broken(&format_args!("{e:?}")))?;
    let pdf = Arc::new(pdf);
    let newer =
        embed == Some(Standard::Ua1) && pdf.version() > hayro_svg::hayro_syntax::PdfVersion::Pdf17;
    if embed.is_some() && !newer {
        settle(&pdf);
        if pdf.limit_reached().is_some() {
            return Err(broken(&"it takes more to read than Folio does"));
        }
        // The embedding reads the same again, and would leave out what it
        // could not read without saying so.
        pdf.lift_limits();
        return Ok((Drawable::Pdf(PdfDocument::new(pdf)), None));
    }
    let note = newer.then(|| {
        EcoString::from(
            "this PDF image is of a newer PDF version than the output (1.7), \
             so it is converted to vector paths and its text to outlines",
        )
    });
    let Some(page) = pdf.pages().first() else {
        return Err(broken(&"it has no pages"));
    };
    let converted = hayro_svg::convert(
        page,
        &hayro_svg::RenderCache::new(),
        &hayro_svg::hayro_interpret::InterpreterSettings::default(),
        &hayro_svg::SvgRenderSettings::default(),
    );
    // A converted PDF figure has its text as outlines already.
    svg(converted.as_bytes(), &SvgFonts::none())
        .map(|d| (d, note))
        .map_err(|e| broken(&e))
}

/// Reads what krilla's embedding of a PDF figure's first page reads, so
/// that a broken cross-reference table is repaired now, before the
/// embedding (#415). The reader repairs a table at most once, the first
/// time an object it names cannot be read where it says, and an object read
/// before then may not be found after. The embedding (`hayro-write`, as a
/// form XObject) checks that an object exists and then copies it: a repair
/// between the two left a reference to an object it never copied, on which
/// krilla's writer panicked. Once every object the embedding reads has been
/// read here, any repair has happened, and every object reads the same
/// throughout the embedding; the order of reading does not matter.
///
/// It reads what the embedding reads, no more, so that a file whose page
/// reads cleanly keeps its table: the page's content stream and its
/// resources, merged as the embedding merges them (a page's own entry over
/// an inherited one of the same name), and what they refer to, but for the
/// keys the embedding leaves out (`IGNORE_KEYS` of `hayro-write` 0.7, and a
/// stream's `Length`). Revisit the list with each `hayro-write` upgrade.
fn settle(pdf: &Pdf) {
    use std::collections::HashSet;

    use hayro_svg::hayro_syntax::object::dict::keys;
    use hayro_svg::hayro_syntax::object::{Dict, MaybeRef, ObjRef, Object};

    /// The keys `hayro-write` 0.7 does not copy.
    const LEFT_OUT: &[&[u8]] = &[
        keys::METADATA,
        keys::STRUCT_PARENT,
        keys::OC,
        keys::AF,
        keys::PT_DATA,
        keys::REF,
        keys::LAST_MODIFIED,
        keys::PIECE_INFO,
        keys::STRUCT_PARENTS,
        keys::OPI,
    ];
    fn push<'a>(dict: &Dict<'a>, stream: bool, out: &mut Vec<MaybeRef<Object<'a>>>) {
        for (name, value) in dict.entries() {
            let key: &[u8] = &name;
            if !LEFT_OUT.contains(&key) && !(stream && key == keys::LENGTH) {
                out.push(value);
            }
        }
    }

    let Some(page) = pdf.pages().first() else {
        return;
    };
    let _ = page.page_stream();
    let mut todo = Vec::new();
    // Each kind of resource by name, the page's own first: an inherited
    // entry of a name already taken is not read.
    let mut taken: HashSet<(usize, Vec<u8>)> = HashSet::new();
    let mut resources = Some(page.resources());
    while let Some(r) = resources {
        for (kind, dict) in [
            &r.ext_g_states,
            &r.shadings,
            &r.patterns,
            &r.x_objects,
            &r.color_spaces,
            &r.fonts,
            &r.properties,
        ]
        .into_iter()
        .enumerate()
        {
            for (name, value) in dict.entries() {
                if taken.insert((kind, name.to_vec())) {
                    todo.push(value);
                }
            }
        }
        resources = r.parent();
    }
    let mut seen: HashSet<ObjRef> = HashSet::new();
    while let Some(value) = todo.pop() {
        let object = match value {
            MaybeRef::Ref(r) => {
                if !seen.insert(r) {
                    continue;
                }
                match pdf.xref().get::<Object<'_>>(r.into()) {
                    Some(object) => object,
                    None => continue,
                }
            }
            MaybeRef::NotRef(object) => object,
        };
        match object {
            Object::Dict(dict) => push(&dict, false, &mut todo),
            Object::Array(array) => todo.extend(array.raw_iter()),
            Object::Stream(stream) => push(stream.dict(), true, &mut todo),
            _ => {}
        }
    }
}

/// An SVG drawing parsed, with its text set in `fonts` (see
/// [`SvgFonts`]): text no face can set is not drawn. The core has checked
/// the work its filters take without text.
fn svg(bytes: &[u8], fonts: &SvgFonts) -> Result<Drawable, String> {
    let tree = usvg::Tree::from_data(bytes, &fonts.options()).map_err(|e| e.to_string())?;
    if !resvg::TreeFilterWork::fits(&tree) {
        return Err(resvg::TOO_MUCH_WORK.into());
    }
    Ok(Drawable::Svg(Arc::new(tree)))
}

/// Draws an image to fill `size` (in points), with its top-left corner at
/// `(x, y)`, where the surface's y axis points down.
pub(crate) fn draw(surface: &mut Surface<'_>, drawable: &Drawable, x: f32, y: f32, size: Size) {
    surface.push_transform(&Transform::from_translate(x, y));
    match drawable {
        Drawable::Raster(image, Orientation::Normal) => surface.draw_image(image.clone(), size),
        Drawable::Raster(image, orientation) => {
            // The stored pixels, drawn at their size, are turned into the
            // box shown.
            let [a, b, c, d, e, f] =
                orientation.transform(f64::from(size.width()), f64::from(size.height()));
            let (w, h) = orientation.stored_size(f64::from(size.width()), f64::from(size.height()));
            surface.push_transform(&Transform::from_row(
                a as f32, b as f32, c as f32, d as f32, e as f32, f as f32,
            ));
            if let Some(stored) = Size::from_wh(w as f32, h as f32) {
                surface.draw_image(image.clone(), stored);
            }
            surface.pop();
        }
        Drawable::Svg(tree) => {
            let settings = SvgSettings {
                embed_text: false,
                ..SvgSettings::default()
            };
            let _ = surface.draw_svg(tree, size, settings);
        }
        Drawable::Pdf(pdf) => surface.draw_pdf_page(pdf, size, 0),
    }
    surface.pop();
}

/// The most pixels a GIF is decoded with, as `folio_render` and the core
/// decode it (`folio_core::image::MAX_PIXELS`).
const MAX_GIF_PIXELS: u64 = 8_192 * 8_192;

/// A GIF's first frame on a canvas the size of the GIF's screen, for
/// krilla: its colours and, unless every pixel is opaque, its alpha, as
/// krilla splits a GIF itself. It hashes its size with its pixels, as
/// krilla tells images apart by their hashes alone and two canvases of
/// other sizes can have the same pixels.
#[derive(Clone, Hash)]
pub(crate) struct GifCanvas {
    width: u32,
    height: u32,
    rgb: Arc<[u8]>,
    alpha: Option<Arc<[u8]>>,
}

impl krilla::image::CustomImage for GifCanvas {
    fn color_channel(&self) -> &[u8] {
        &self.rgb
    }

    fn alpha_channel(&self) -> Option<&[u8]> {
        self.alpha.as_deref()
    }

    fn bits_per_component(&self) -> krilla::image::BitsPerComponent {
        krilla::image::BitsPerComponent::Eight
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn icc_profile(&self) -> Option<&[u8]> {
        None
    }

    fn color_space(&self) -> krilla::image::ImageColorspace {
        krilla::image::ImageColorspace::Rgb
    }
}

/// A GIF's first frame placed at its offset on a transparent canvas the
/// size of the GIF's screen, as `folio_render` draws it (#775), or why it
/// cannot be decoded within [`MAX_GIF_PIXELS`].
pub(crate) fn gif_canvas(bytes: &[u8]) -> Result<GifCanvas, String> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        std::num::NonZeroU64::new(MAX_GIF_PIXELS * 4).expect("not zero"),
    ));
    let mut decoder = options
        .read_info(std::io::Cursor::new(bytes))
        .map_err(|e| e.to_string())?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    if width == 0 || height == 0 {
        return Err("its screen has no pixels".into());
    }
    if u64::from(width) * u64::from(height) > MAX_GIF_PIXELS {
        return Err(format!(
            "its screen of {width} × {height} pixels is larger than Folio draws"
        ));
    }
    let frame = decoder
        .read_next_frame()
        .map_err(|e| e.to_string())?
        .ok_or("it has no frames")?;
    let (w, h) = (width as usize, height as usize);
    let mut canvas = vec![0; w * h * 4];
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
                (frame.buffer.get(from..from + 4), canvas.get_mut(to..to + 4))
            {
                dst.copy_from_slice(src);
            }
        }
    }
    let rgb: Vec<u8> = canvas
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let alpha: Vec<u8> = canvas.chunks_exact(4).map(|p| p[3]).collect();
    let opaque = alpha.iter().all(|&a| a == 255);
    Ok(GifCanvas {
        width,
        height,
        rgb: rgb.into(),
        alpha: (!opaque).then(|| alpha.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GIF's first frame is placed at its offset on a canvas the size of
    /// its screen, as page images show it (#775): a 2 × 2 red frame at
    /// (2, 2) on a 4 × 4 screen fills the bottom right quarter alone.
    #[test]
    fn a_gif_frame_sits_on_its_screen() {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 4, 4, &[255, 0, 0, 0, 0, 0]).unwrap();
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
        let canvas = gif_canvas(&bytes).unwrap();
        assert_eq!((canvas.width, canvas.height), (4, 4));
        let alpha = canvas.alpha.as_deref().expect("transparent pixels");
        for y in 0..4 {
            for x in 0..4 {
                let at = y * 4 + x;
                let inside = x >= 2 && y >= 2;
                let rgb: &[u8] = if inside { &[255, 0, 0] } else { &[0, 0, 0] };
                assert_eq!(&canvas.rgb[at * 3..at * 3 + 3], rgb, "({x}, {y})");
                assert_eq!(alpha[at], if inside { 255 } else { 0 }, "({x}, {y})");
            }
        }
        // Canvases of other sizes with the same pixels are other images.
        let shaped = |w: u32, h: u32| GifCanvas {
            width: w,
            height: h,
            rgb: vec![255; 24].into(),
            alpha: None,
        };
        assert_ne!(
            KImage::from_custom(shaped(4, 2), false).unwrap(),
            KImage::from_custom(shaped(2, 4), false).unwrap()
        );
        let image = Image::new(bytes.into(), ImageFormat::Gif);
        let (drawable, _) = prepare(&image, None, &SvgFonts::none()).unwrap();
        let Drawable::Raster(raster, _) = drawable else {
            panic!("a raster");
        };
        assert_eq!(raster.size(), (4, 4));
    }

    /// A PDF figure whose form XObject draws itself, twice, is converted
    /// without it, in bounded time (#333): the PDF reader does not draw a
    /// form inside itself.
    #[test]
    fn a_form_that_draws_itself_ends() {
        let bytes = include_bytes!("../../folio-core/tests/untrusted/form-cycle.pdf");
        let image = Image::new(bytes.as_slice().into(), ImageFormat::Pdf);
        let (drawable, _) = prepare(&image, None, &SvgFonts::none()).unwrap();
        assert!(matches!(drawable, Drawable::Svg(_)));
    }
}
