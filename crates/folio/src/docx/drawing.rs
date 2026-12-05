//! Pictures (SPEC §9.4, §11.2): images in the line, and the boxes of
//! Folio's layout drawn as pictures (drawings, display formulas, and an
//! element whose mapping falls back to a picture), each an SVG drawing
//! with a PNG fallback. Anchored floats and wrap floats are #982's.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use folio_component::{
    Fragment, FragmentItem, ImageBox, ImageFormat, Location, Orientation, Point, Size,
};
use folio_core::db::{Build, Db};
use folio_core::text::TextImage;
use folio_ooxml::content::{EMU_PER_PT, Picture};
use folio_ooxml::media::Image;
use folio_ooxml::provenance::ProvenanceId;

/// EMU of a length in points.
fn emu(pt: f64) -> i64 {
    (pt * EMU_PER_PT as f64).round() as i64
}

/// What exports boxes and images as pictures, in the build's fonts.
pub(super) struct Render<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    fonts: &'a folio_core::fonts::Fonts,
    faces: Vec<OnceCell<Option<folio_fonts::Font>>>,
    svg: OnceCell<Option<std::sync::Arc<folio_render::fontdb::Database>>>,
    outlines: folio_render::Outlines,
    /// The boxes exported as pictures, in order, for the leak check
    /// (SPEC §6.4).
    pub(super) exported: Vec<Fragment>,
}

impl<'a> Render<'a> {
    pub(super) fn new(db: &'a dyn Db, build: Build<'a>) -> Self {
        let fonts = folio_core::fonts::fonts(db, build.project(db));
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

    fn svg_of(&mut self, fragment: &Fragment, alt: Option<&str>) -> Option<Image> {
        // The outlines cache leaves `self` while the fonts are borrowed.
        let mut outlines = std::mem::take(&mut self.outlines);
        let exported = folio_render::export(
            fragment,
            alt,
            &RenderFonts(&*self),
            &mut outlines,
            &folio_render::ExportOptions::default(),
        );
        self.outlines = outlines;
        let exported = exported.ok()?;
        Some(Image::Svg {
            svg: exported.svg,
            fallback: exported.png,
        })
    }

    /// A box of Folio's layout as a picture of its size, with its
    /// description.
    pub(super) fn export(&mut self, fragment: &Fragment, alt: &str, provenance: ProvenanceId) -> Option<Picture> {
        let image = self.svg_of(fragment, Some(alt))?;
        self.exported.push(fragment.clone());
        Some(Picture {
            image,
            width: emu(fragment.size.width.to_pt()),
            height: emu(fragment.size.height.to_pt()),
            alt: alt.to_owned(),
            provenance,
        })
    }

    /// An image as a picture at its natural size: PNG and upright JPEG as
    /// they are, any other (WebP, GIF, SVG, PDF, a JPEG to turn) as an SVG
    /// drawing with a PNG fallback, its SVG text in the project's fonts as
    /// in PDF. `None` where it cannot be converted.
    pub(super) fn picture(&mut self, image: &TextImage, provenance: ProvenanceId) -> Option<Picture> {
        let loaded = &image.loaded;
        let bytes = loaded.image.bytes().to_vec();
        let upright = loaded.image.orientation() == Orientation::Normal;
        let size = loaded.size;
        let stored = match loaded.image.format() {
            ImageFormat::Png => Image::Png(bytes),
            ImageFormat::Jpeg if upright => Image::Jpeg(bytes),
            _ => {
                let mut fragment = Fragment::new(size);
                fragment.items.push((
                    Point::zero(),
                    FragmentItem::Image(ImageBox::new(
                        size,
                        loaded.image.clone(),
                        Location::DETACHED,
                    )),
                ));
                self.svg_of(&fragment, None)?
            }
        };
        Some(Picture {
            image: stored,
            width: emu(size.width.to_pt()),
            height: emu(size.height.to_pt()),
            alt: image.alt.as_deref().unwrap_or("").to_owned(),
            provenance,
        })
    }
}

/// The fonts of a [`Render`], as `folio-render` reads them.
struct RenderFonts<'r, 'a>(&'r Render<'a>);

impl folio_render::Fonts for RenderFonts<'_, '_> {
    fn font(&self, id: folio_component::FontId) -> Option<folio_render::FontBytes<'_>> {
        let index = usize::try_from(id.0).ok()?;
        let font = self
            .0
            .faces
            .get(index)?
            .get_or_init(|| self.0.fonts.faces().get(index)?.font());
        let font = font.as_ref()?;
        Some(folio_render::FontBytes {
            data: font.data(),
            index: font.index(),
        })
    }

    fn svg_fonts(&self) -> Option<std::sync::Arc<folio_render::fontdb::Database>> {
        self.0
            .svg
            .get_or_init(|| {
                let fonts = crate::pipeline::build_svg_fonts(self.0.db, self.0.build);
                (!fonts.is_empty()).then(|| fonts.database())
            })
            .clone()
    }
}

/// The first box of each wanted location in a build's pages, as a
/// fragment of its own size: a block's or object's fragment, or an image's
/// box.
pub(super) fn boxes(
    pages: &folio_core::layout::Pages,
    wanted: &HashSet<Location>,
) -> HashMap<Location, Fragment> {
    fn walk(fragment: &Fragment, wanted: &HashSet<Location>, out: &mut HashMap<Location, Fragment>) {
        let location = fragment.location();
        if wanted.contains(&location) {
            out.entry(location).or_insert_with(|| fragment.clone());
        }
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, wanted, out),
                FragmentItem::Image(image) if wanted.contains(&image.location) => {
                    out.entry(image.location).or_insert_with(|| {
                        let mut boxed = Fragment::new(image.size);
                        boxed.items.push((Point::zero(), item.clone()));
                        boxed
                    });
                }
                _ => {}
            }
        }
    }
    let mut out = HashMap::new();
    for page in &pages.pages {
        walk(&page.fragment, wanted, &mut out);
    }
    out
}

/// A size that is not empty, for a picture Word can show.
pub(super) fn shown(size: Size) -> bool {
    size.width.to_pt() > 0.0 && size.height.to_pt() > 0.0
}
