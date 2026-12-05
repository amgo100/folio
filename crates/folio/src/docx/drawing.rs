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
    pub(super) fn export(
        &mut self,
        fragment: &Fragment,
        alt: &str,
        provenance: ProvenanceId,
    ) -> Option<Picture> {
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
    pub(super) fn picture(
        &mut self,
        image: &TextImage,
        provenance: ProvenanceId,
    ) -> Option<Picture> {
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

/// The box of each wanted location in a build's pages, as a fragment of
/// its own size: the innermost fragment of the first page that shows it,
/// such as a display formula's own box rather than its block's, or an
/// image's box.
pub(super) fn boxes(
    pages: &folio_core::layout::Pages,
    wanted: &HashSet<Location>,
) -> HashMap<Location, Fragment> {
    type Found = HashMap<Location, (usize, usize, Fragment)>;
    fn walk(
        fragment: &Fragment,
        depth: usize,
        page: usize,
        wanted: &HashSet<Location>,
        out: &mut Found,
    ) {
        let found = |out: &mut Found, location: Location, make: &dyn Fn() -> Fragment| {
            if !wanted.contains(&location) {
                return;
            }
            match out.get(&location) {
                // A later page's box, or one no deeper on the same page,
                // does not replace it.
                Some((p, d, _)) if *p < page || *d >= depth => {}
                _ => {
                    out.insert(location, (page, depth, make()));
                }
            }
        };
        found(out, fragment.location(), &|| fragment.clone());
        for (at, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, depth + 1, page, wanted, out),
                FragmentItem::Image(image) => found(out, image.location, &|| {
                    let mut boxed = Fragment::new(image.size);
                    boxed.items.push((Point::zero(), item.clone()));
                    boxed
                }),
                // The box of a formula, whose glyphs and rules its
                // fragment holds beside it: the fragment's other items
                // seen through the box.
                FragmentItem::Object(object) => {
                    found_deeper(out, object.location, depth + 1, page, wanted, &|| {
                        let mut boxed = Fragment::new(object.size);
                        for (p, i) in &fragment.items {
                            if !matches!(i, FragmentItem::Object(_)) {
                                boxed
                                    .items
                                    .push((Point::new(p.x - at.x, p.y - at.y), i.clone()));
                            }
                        }
                        boxed
                    });
                }
                _ => {}
            }
        }
    }
    fn found_deeper(
        out: &mut Found,
        location: Location,
        depth: usize,
        page: usize,
        wanted: &HashSet<Location>,
        make: &dyn Fn() -> Fragment,
    ) {
        if !wanted.contains(&location) {
            return;
        }
        match out.get(&location) {
            Some((p, d, _)) if *p < page || *d >= depth => {}
            _ => {
                out.insert(location, (page, depth, make()));
            }
        }
    }
    let mut out = Found::new();
    for (page, laid) in pages.pages.iter().enumerate() {
        walk(&laid.fragment, 0, page, wanted, &mut out);
    }
    out.into_iter().map(|(l, (_, _, f))| (l, f)).collect()
}

/// A fragment cut to the width its items span, from the start of the
/// first to the end of the last: a display formula without the rest of
/// its line.
pub(super) fn crop_width(fragment: &Fragment) -> Fragment {
    let mut span: Option<(f64, f64)> = None;
    for (at, item) in &fragment.items {
        let width = match item {
            FragmentItem::Group(group) => group.size.width,
            FragmentItem::Text(run) => run.width(),
            FragmentItem::Object(object) => object.size.width,
            FragmentItem::Image(image) => image.size.width,
            // A shape's extent is its path's; its origin is taken.
            _ => folio_component::Abs::zero(),
        };
        let (from, to) = (at.x.to_pt(), at.x.to_pt() + width.to_pt());
        span = Some(match span {
            Some((a, b)) => (a.min(from), b.max(to)),
            None => (from, to),
        });
    }
    let Some((from, to)) = span else {
        return fragment.clone();
    };
    let from = from.max(0.0);
    let to = to.min(fragment.size.width.to_pt()).max(from);
    let mut cropped = Fragment::new(Size::new(
        folio_component::Abs::pt(to - from),
        fragment.size.height,
    ));
    for (at, item) in &fragment.items {
        cropped.items.push((
            Point::new(at.x - folio_component::Abs::pt(from), at.y),
            item.clone(),
        ));
    }
    cropped
}

/// A size that is not empty, for a picture Word can show.
pub(super) fn shown(size: Size) -> bool {
    size.width.to_pt() > 0.0 && size.height.to_pt() > 0.0
}
