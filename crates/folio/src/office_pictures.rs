//! Pictures for Office files (SPEC §9.4): boxes of Folio's layout and
//! images drawn as SVG drawings with a PNG fallback. The Word and the
//! PowerPoint writers export through the one [`Exporter`].

use std::cell::OnceCell;
use std::sync::Arc;

use folio_component::{FontId, Fragment, FragmentItem, ImageBox, Location, Point, Size};
use folio_core::db::{Build, Db};
use folio_core::layout::ExportKey;
use folio_ooxml::media::Image;

/// Exports laid-out boxes and images as pictures, in the build's fonts:
/// each face read the first time a glyph run names it, and the fonts of
/// text in SVG images only when one is drawn.
pub(crate) struct Exporter<'a> {
    pub(crate) db: &'a dyn Db,
    pub(crate) build: Build<'a>,
    pub(crate) fonts: &'a folio_core::fonts::Fonts,
    faces: Vec<OnceCell<Option<folio_fonts::Font>>>,
    svg: OnceCell<Option<Arc<folio_render::fontdb::Database>>>,
    outlines: folio_render::Outlines,
    /// The boxes exported as pictures, in order, for the leak check
    /// (SPEC §6.4).
    pub(crate) exported: Vec<Fragment>,
}

#[cfg(test)]
thread_local! {
    /// How many boxes [`export_box`] has exported on this thread, for the
    /// tests.
    pub(crate) static EXPORTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a> Exporter<'a> {
    pub(crate) fn new(db: &'a dyn Db, build: Build<'a>) -> Self {
        let fonts = folio_core::fonts::fonts(db, build.project(db));
        db.layout_cache().exporting();
        Self {
            db,
            build,
            fonts,
            faces: (0..fonts.faces().len()).map(|_| OnceCell::new()).collect(),
            svg: OnceCell::new(),
            outlines: folio_render::Outlines::default(),
            exported: Vec::new(),
        }
    }

    /// Exports a box, with its description.
    pub(crate) fn export(&mut self, fragment: &Fragment, alt: &str) -> Option<Image> {
        let image = self.svg_of(fragment, Some(alt))?;
        self.exported.push(fragment.clone());
        Some(image)
    }

    /// A box as an SVG drawing with a PNG fallback, and its description,
    /// through the world's export cache ([`export_box`]).
    pub(crate) fn svg_of(&mut self, fragment: &Fragment, alt: Option<&str>) -> Option<Image> {
        // The outlines cache leaves `self` while the fonts are borrowed.
        let mut outlines = std::mem::take(&mut self.outlines);
        let this = &*self;
        let image = export_box(
            this.db,
            fragment,
            alt,
            &ExporterFonts(this),
            &|id| this.face(id).cloned(),
            &mut outlines,
        );
        self.outlines = outlines;
        image
    }

    /// The face of a font id, read the first time it is asked for: the
    /// face exports draw and are keyed by.
    fn face(&self, id: FontId) -> Option<&folio_fonts::Font> {
        let index = usize::try_from(id.0).ok()?;
        self.faces
            .get(index)?
            .get_or_init(|| self.fonts.faces().get(index)?.font())
            .as_ref()
    }

    /// An image Office does not read as it is (WebP, GIF, SVG, PDF, or a
    /// JPEG to turn), as an SVG drawing with a PNG fallback of `size`: an
    /// SVG image without text as itself, any other drawn, its SVG text in
    /// the project's fonts as in PDF. `None` where it cannot be converted.
    pub(crate) fn image(&mut self, image: &folio_component::Image, size: Size) -> Option<Image> {
        let mut fragment = Fragment::new(size);
        fragment.items.push((
            Point::zero(),
            FragmentItem::Image(ImageBox::new(size, image.clone(), Location::DETACHED)),
        ));
        let exported = self.svg_of(&fragment, None)?;
        Some(vector(exported, image))
    }
}

/// An image's picture for an Office file with the SVG drawing itself,
/// recoloured and written again, in place of the SVG of Folio's
/// rendering, where it has no text, keeping the rendering's PNG fallback
/// (SPEC §11.2, §11.3, #1642), so that Word and PowerPoint draw it as
/// vectors.
fn vector(exported: Image, image: &folio_component::Image) -> Image {
    match (exported, folio_core::image::office_svg(image)) {
        (Image::Svg { fallback, .. }, Some(svg)) => Image::Svg { svg, fallback },
        (exported, _) => exported,
    }
}

/// A box exported as a picture for an Office file (SPEC §9.4): an SVG
/// drawing with a PNG fallback, through the world's export cache, by the
/// box, its description, the export's options, the faces its glyph runs
/// name (`face`, which `fonts` draws) and, for a box with an SVG image,
/// the fonts of text in SVG images, which the export is given only then.
fn export_box(
    db: &dyn Db,
    fragment: &Fragment,
    alt: Option<&str>,
    fonts: &dyn folio_render::Fonts,
    face: &dyn Fn(FontId) -> Option<folio_fonts::Font>,
    outlines: &mut folio_render::Outlines,
) -> Option<Image> {
    let options = folio_render::ExportOptions::default();
    // Every option is part of the key.
    let folio_render::ExportOptions { dpi, require_alt } = options;
    let svg = ExportKey::reads_svg_fonts(fragment).then(|| fonts.svg_fonts());
    let read = svg
        .clone()
        .map(|svg| svg.map(|fonts| fonts as Arc<dyn std::any::Any + Send + Sync>));
    let key = ExportKey {
        fragment: fragment.clone(),
        alt: alt.map(Into::into),
        options: (dpi.to_bits(), require_alt),
        faces: ExportKey::faces_named(fragment)
            .into_iter()
            .map(|id| (id, face(id)))
            .collect(),
    };
    let faces = key.faces.clone();
    let exported = db.layout_cache().export(key, read, || {
        #[cfg(test)]
        EXPORTS.with(|n| n.set(n.get() + 1));
        // The export reads the fonts of text in SVG images it is keyed by
        // and no others, so that a hit and a miss read the same queries.
        let fonts = Keyed {
            faces,
            svg: svg.flatten(),
        };
        let (svg, fallback) =
            folio_render::export_svg(fragment, alt, &fonts, outlines, &options).ok()?;
        let ahead = rayon::current_num_threads() > 1
            && fallback.pixels() <= MAX_AHEAD
            && !fallback.shows_image();
        let png: folio_core::layout::LaterBytes = if ahead {
            make_ahead(move || {
                fallback
                    .png(&fonts, &mut folio_render::Outlines::default())
                    .expect("a fallback of a size checked is written")
            })
        } else {
            let png = fallback.png(&fonts, outlines).ok()?;
            Arc::new(std::sync::LazyLock::new(Box::new(move || Ok(png))))
        };
        Some(Arc::new((svg, png)))
    });
    exported.map(|exported| Image::Svg {
        svg: exported.0.clone(),
        fallback: exported.1.clone().into(),
    })
}

/// The most pixels of a fallback made ahead, a little more than an A4 page
/// has at 300 dpi: larger ones are made at once by the writer itself, so
/// that their pixels are never in memory together. So is one that shows an
/// image, which may be decoded to far more pixels than its own: the writer
/// keeps the images it decoded, so one shown twice is decoded once. With one
/// thread every fallback is, which also keeps the work on the thread that
/// the instruction-count benchmarks measure.
const MAX_AHEAD: u64 = 10_000_000;

/// Bytes made on another thread of the caller's `rayon` pool while the
/// caller goes on (D-1907-2). `make` must be pure and wait for nothing, so
/// that whoever reads the bytes waits for work that goes on; a panic of its
/// is for them, with its message.
fn make_ahead(make: impl FnOnce() -> Vec<u8> + Send + 'static) -> folio_core::layout::LaterBytes {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::LazyLock;
    let later: folio_core::layout::LaterBytes = Arc::new(LazyLock::new(Box::new(move || {
        catch_unwind(AssertUnwindSafe(make))
            .map_err(|payload| crate::panic_message(&*payload).into())
    })));
    let ahead = later.clone();
    rayon::spawn(move || {
        LazyLock::force(&ahead);
    });
    later
}

/// The faces and the fonts of text in SVG images that an export is keyed
/// by ([`export_box`]).
struct Keyed {
    faces: Vec<(FontId, Option<folio_fonts::Font>)>,
    svg: Option<Arc<folio_render::fontdb::Database>>,
}

impl folio_render::Fonts for Keyed {
    fn font(&self, id: FontId) -> Option<folio_render::FontBytes<'_>> {
        let at = self.faces.binary_search_by_key(&id, |(id, _)| *id).ok()?;
        let font = self.faces[at].1.as_ref()?;
        Some(folio_render::FontBytes {
            data: font.data(),
            index: font.index(),
        })
    }

    fn svg_fonts(&self) -> Option<Arc<folio_render::fontdb::Database>> {
        self.svg.clone()
    }
}

/// The fonts of an [`Exporter`], as `folio-render` reads them.
struct ExporterFonts<'r, 'a>(&'r Exporter<'a>);

impl folio_render::Fonts for ExporterFonts<'_, '_> {
    fn font(&self, id: FontId) -> Option<folio_render::FontBytes<'_>> {
        let font = self.0.face(id)?;
        Some(folio_render::FontBytes {
            data: font.data(),
            index: font.index(),
        })
    }

    fn svg_fonts(&self) -> Option<Arc<folio_render::fontdb::Database>> {
        self.0
            .svg
            .get_or_init(|| {
                let fonts = crate::pipeline::build_svg_fonts(self.0.db, self.0.build);
                (!fonts.is_empty()).then(|| fonts.database())
            })
            .clone()
    }
}
