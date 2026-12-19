//! A document's pages for an editor's page view (SPEC §12.4; #140, #145):
//! the pages a variant shows in PDF as display lists in the wire format of
//! SPEC §12.2, with the diagnostics of the build they come from, the glyphs
//! and fonts the lists name and the vector figures they show as SVG, so
//! that Folio Studio's renderer draws them with `@folio/viewer` as the
//! preview's viewer does.
//!
//! [`Host::pages`] lays the pages out at the project as it stands and keeps
//! them in a [`Document`], which needs nothing of the project after: an
//! edit leaves it as it was, and the host asks for the pages again, which
//! the page cache serves for the pages the edit left alone. Each page's
//! content hash ([`PageInfo::hash`]) tells the host which pages to draw
//! again.

use std::sync::Arc;

use folio::{Name, Target};
use folio_render::DisplayList;
use serde::Serialize;

use crate::host::{FontTable, Host, HostError, HostResult, failed, optional_name};

/// The pages of a variant as PDF shows them, at one revision of the
/// project.
#[derive(Debug)]
pub struct Document {
    variant: Option<Name>,
    pages: Vec<Page>,
    has_errors: bool,
    diagnostics: String,
    /// The fonts the lists name; `None` where they could not be read, and
    /// then the document has no pages.
    fonts: Option<Arc<FontTable>>,
}

#[derive(Debug)]
struct Page {
    list: DisplayList,
    hash: u64,
    label: Option<PageLabel>,
}

/// What [`Document::info`] says of a page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageInfo {
    /// Its width in points.
    pub width: f32,
    /// Its height in points.
    pub height: f32,
    /// Its content hash (`folio::layout::Pages::hashes`) as 16 hexadecimal
    /// digits: two pages that look the same have the same hash, so a host
    /// draws again only the pages whose hash changed.
    pub hash: String,
    /// For a page of a deck shown step by step, its slide and step;
    /// `None` for a page labelled with its number.
    pub label: Option<PageLabel>,
}

/// The label of a page of a deck shown step by step (SPEC §10.1): `4b`,
/// `4-s1` or `4b-f1`, as numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PageLabel {
    /// The slide, counted from 1.
    pub slide: u32,
    /// The step, counted from 1, for a slide shown step by step.
    pub step: Option<u32>,
    /// For a sample page of a live region, the sample, counted from 1.
    pub sample: Option<u32>,
    /// For a frame page of a continuous animation, the frame, counted
    /// from 1.
    pub frame: Option<u32>,
}

/// A page's display list in the wire format, with every image's bytes.
#[derive(Debug, Clone)]
pub struct PageList {
    /// Its width in points.
    pub width: f32,
    /// Its height in points.
    pub height: f32,
    /// The list, with its span map (`folio_render::wire::encode`).
    pub list: Vec<u8>,
}

impl Host {
    /// The pages a variant shows in PDF (`folio::deck_pages`: a deck's
    /// slides once per step), laid out at the project as it stands, with
    /// the diagnostics of the variant's PDF build as `folio check` shows
    /// them. A document that cannot be laid out has no pages and keeps its
    /// diagnostics. Fails for a variant name that is not valid, and as
    /// cancelled where the project changes while it runs.
    pub fn pages(&self, variant: Option<&str>) -> HostResult<Document> {
        let variant = optional_name(variant, "variant")?;
        let world = self.world();
        let checked = folio::check_with(world, Target::Pdf, variant.as_ref(), Default::default())
            .map_err(|_| failed(folio::Failed::Cancelled))?;
        let has_errors = checked.diagnostics.iter().any(folio::Diagnostic::is_error);
        let diagnostics = folio::diag::to_json(
            world,
            &crate::version::with_pin_warning(world, &checked.diagnostics),
        );
        // Errors that stop layout leave the document without pages, not
        // the host without its diagnostics.
        let laid = match folio::deck_pages(world, Target::Pdf, variant.as_ref()) {
            Ok(laid) => laid,
            Err(folio::Failed::Cancelled) => return Err(failed(folio::Failed::Cancelled)),
            Err(_) => None,
        };
        let pages = laid
            .map(|laid| {
                laid.pages
                    .iter()
                    .enumerate()
                    .map(|(i, page)| Page {
                        list: DisplayList::from_fragment(&page.fragment),
                        hash: laid.hashes.get(i).copied().unwrap_or_default(),
                        label: laid.labels.get(i).map(|l| PageLabel {
                            slide: l.slide,
                            step: l.step,
                            sample: l.sample,
                            frame: l.frame,
                        }),
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Fonts that cannot be read leave a document without pages, which
        // keeps its diagnostics, as layout's failure does.
        let fonts = match (
            folio::fonts(world),
            folio::svg_fonts(world, Target::Pdf, variant.as_ref()),
        ) {
            (Ok(fonts), Ok(svg)) => Some(Arc::new(FontTable::new(&fonts, svg))),
            (Err(folio::Failed::Cancelled), _) | (_, Err(folio::Failed::Cancelled)) => {
                return Err(failed(folio::Failed::Cancelled));
            }
            _ => None,
        };
        Ok(Document {
            variant,
            pages: if fonts.is_some() { pages } else { Vec::new() },
            has_errors,
            diagnostics,
            fonts,
        })
    }
}

impl Document {
    /// The variant, or `None` for a project without variants.
    pub fn variant(&self) -> Option<&str> {
        self.variant.as_ref().map(Name::as_str)
    }

    /// How many pages it has; none where the document could not be laid
    /// out.
    pub fn count(&self) -> usize {
        self.pages.len()
    }

    /// Whether any diagnostic of its build is an error.
    pub fn has_errors(&self) -> bool {
        self.has_errors
    }

    /// The diagnostics of its build as a JSON array, each as
    /// `docs/diagnostics-json.md` writes one.
    pub fn diagnostics(&self) -> &str {
        &self.diagnostics
    }

    /// Each page's size, content hash and label, in order.
    pub fn info(&self) -> Vec<PageInfo> {
        self.pages
            .iter()
            .map(|page| PageInfo {
                width: page.list.width,
                height: page.list.height,
                hash: format!("{:016x}", page.hash),
                label: page.label,
            })
            .collect()
    }

    /// Page `index`'s display list, counted from 0.
    pub fn page(&self, index: usize) -> HostResult<PageList> {
        let page = self.get(index)?;
        Ok(PageList {
            width: page.list.width,
            height: page.list.height,
            list: folio_render::wire::encode(&page.list),
        })
    }

    /// A PNG of page `index`, `width` pixels wide (at most
    /// [`crate::host::MAX_THUMBNAIL`]), on white.
    pub fn thumbnail(&self, index: usize, width: u32) -> HostResult<Vec<u8>> {
        let page = self.get(index)?;
        let max = crate::host::MAX_THUMBNAIL;
        if width == 0 || width > max || page.list.width <= 0.0 {
            return Err(HostError(format!(
                "a thumbnail is 1 to {max} pixels wide, not {width}"
            )));
        }
        let options = folio_render::Options {
            scale: width as f32 / page.list.width,
            ..folio_render::Options::default()
        };
        let fonts = self.fonts()?;
        folio_render::render(
            &page.list,
            &**fonts,
            &mut folio_render::Outlines::new(),
            &options,
        )
        .and_then(|image| image.png())
        .map_err(|e| HostError(e.to_string()))
    }

    /// Glyphs of a font the lists name, rasterised at `size` pixels, as
    /// the glyph message of [`crate::glyphs`]; `None` where the document
    /// has no such font.
    pub fn glyphs(
        &self,
        font: u32,
        size: f32,
        wanted: &[(u16, u8)],
    ) -> HostResult<Option<Vec<u8>>> {
        match &self.fonts {
            Some(fonts) => crate::glyphs::message(&**fonts, font, size, wanted),
            None => Ok(None),
        }
    }

    /// The bytes of the font a list names by id, with its index in its
    /// file.
    pub fn font(&self, id: u32) -> Option<(Vec<u8>, u32)> {
        let fonts = self.fonts.as_ref()?;
        folio_render::Fonts::font(&**fonts, folio_component::FontId(id))
            .map(|font| (font.data.to_vec(), font.index))
    }

    /// A vector figure the pages show (an SVG or PDF image), found by its
    /// content hash as 16 hexadecimal digits (the key `@folio/viewer`'s
    /// figure loader is given), as SVG that `folio-render` draws at the
    /// size of the first box that holds it, its root not keeping its
    /// aspect ratio, as the preview's `/figure/` answers; `None` where no
    /// page shows such a figure.
    pub fn figure(&self, hash: &str) -> Option<String> {
        let digits = hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        let hash = u64::from_str_radix(hash, 16).ok().filter(|_| digits)?;
        let image = self.pages.iter().find_map(|page| {
            page.list.items.iter().find_map(|item| match &item.command {
                folio_render::Command::Image(image)
                    if image.image.content_hash() == hash
                        && matches!(
                            image.image.format(),
                            folio_component::ImageFormat::Svg | folio_component::ImageFormat::Pdf
                        ) =>
                {
                    Some(image.clone())
                }
                _ => None,
            })
        })?;
        let rect = folio_render::Rect {
            x: 0.0,
            y: 0.0,
            ..image.rect
        };
        let list = DisplayList {
            width: rect.width,
            height: rect.height,
            span: folio_render::Span::DETACHED,
            items: vec![folio_render::Item {
                command: folio_render::Command::Image(folio_render::ImageItem { rect, ..image }),
                span: folio_render::Span::DETACHED,
            }],
        };
        let fonts = self.fonts.as_ref()?;
        let svg = folio_render::svg(&list, &**fonts, &mut folio_render::Outlines::new());
        Some(match svg.strip_prefix("<svg ") {
            Some(rest) => format!("<svg preserveAspectRatio=\"none\" {rest}"),
            None => svg,
        })
    }

    fn fonts(&self) -> HostResult<&Arc<FontTable>> {
        self.fonts
            .as_ref()
            .ok_or_else(|| HostError("the document's fonts could not be read".to_owned()))
    }

    fn get(&self, index: usize) -> HostResult<&Page> {
        self.pages.get(index).ok_or_else(|| {
            HostError(format!(
                "the document has {} pages, not a page {index}",
                self.pages.len()
            ))
        })
    }
}
