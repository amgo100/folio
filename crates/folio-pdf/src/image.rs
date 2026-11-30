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
/// that reading its size did not show. `embed` says whether a PDF figure
/// may be embedded as it is; else it is converted to vector paths. A PDF
/// figure of a version newer than the output's (PDF 1.7) is converted too,
/// with a warning, the second value (SPEC §11.1).
pub(crate) fn prepare(image: &Image, embed: bool, fonts: &SvgFonts) -> Prepared {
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
        ImageFormat::Gif => Some(KImage::from_gif(data(image), false)),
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
    let pdf = Pdf::new(Arc::new(Shared(image.bytes().clone())))
        .map_err(|e| broken(&format_args!("{e:?}")))?;
    let pdf = Arc::new(pdf);
    let newer = pdf.version() > hayro_svg::hayro_syntax::PdfVersion::Pdf17;
    if embed && !newer {
        settle(&pdf);
        return Ok((Drawable::Pdf(PdfDocument::new(pdf)), None));
    }
    let note = (embed && newer).then(|| {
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
/// [`SvgFonts`]): text no face can set is not drawn.
fn svg(bytes: &[u8], fonts: &SvgFonts) -> Result<Drawable, usvg::Error> {
    let tree = usvg::Tree::from_data(bytes, &fonts.options())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A PDF figure whose form XObject draws itself, twice, is converted
    /// without it, in bounded time (#333): the PDF reader does not draw a
    /// form inside itself.
    #[test]
    fn a_form_that_draws_itself_ends() {
        let bytes = include_bytes!("../../folio-core/tests/untrusted/form-cycle.pdf");
        let image = Image::new(bytes.as_slice().into(), ImageFormat::Pdf);
        let (drawable, _) = prepare(&image, false, &SvgFonts::none()).unwrap();
        assert!(matches!(drawable, Drawable::Svg(_)));
    }
}
