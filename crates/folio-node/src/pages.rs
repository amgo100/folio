//! A build's pages for editing (SPEC §12.4): each page's display list in
//! `folio-render`'s wire format, its span map with it, and the caret maps
//! of the pages it asks for as data, so that an editor draws the pages
//! through `@folio/viewer` and moves the caret on its own side at every key
//! ([`folio::caret::CaretPages`]).
//!
//! The pages are made at the project's revision ([`Host::revision`]): an
//! editor that sends an edit asks for them again and keeps the answer with
//! the later revision. They keep the fonts their lists name, so glyphs
//! are still rasterised for them after the project changed.

use std::sync::Arc;

use folio::caret::{Bodies, CaretMap, CaretPages, CaretRequest};
use folio::handles::Handles;
use folio::span_map::Index;
use folio::{BuildKey, Name, Override, Target, World};
use folio_component::{Abs, Point};
use folio_render::{DisplayList, Mark, Overlay};

use crate::host::{FontTable, Host, HostError, HostResult, build_fonts, failed};
use crate::jobs::{Cancel, Waiting};

/// The pages of one build, laid out for editing.
#[derive(Debug, Clone)]
pub struct EditPages {
    /// The revision of the project they were made at.
    pub revision: u64,
    /// Each page's display list with its span map, encoded.
    pub lists: Vec<Vec<u8>>,
    /// Each page's width and height in points.
    pub sizes: Vec<(f32, f32)>,
    fonts: Arc<FontTable>,
    /// The elements and their boxes, for handles.
    handles: Arc<Handles>,
    /// Where the pages show each file's bytes, for diagnostics' marks.
    index: Arc<Index>,
    /// The build's local overrides, for their markers.
    overrides: Arc<Vec<Override>>,
    /// Each page's body and margin column, for dragging floats.
    frames: Arc<Vec<folio::float_drag::Frame>>,
    /// Each page's fragment as laid out, for finding the boxes of dynamic
    /// elements when a click asks (`crate::choose`).
    fragments: Arc<Vec<folio_component::Fragment>>,
    /// The caret maps of the pages, each made when it is first asked for.
    carets: Arc<CaretPages>,
    /// The build they are of.
    key: BuildKey,
}

/// What an editor asks [`EditPages::overlay`] to mark on a page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OverlayRequest {
    /// The element whose block is active, by its index among the pages'
    /// elements ([`EditPages::block_at`]): outlined with its name, with its
    /// ancestors' breadcrumb anchors and its drag grip.
    pub block: Option<usize>,
    /// The element being dragged: the places it may be dropped are marked.
    pub dragged: Option<usize>,
    /// Whether to mark the boxes the build's local overrides style.
    pub overrides: bool,
    /// Diagnostics to mark under what they point at: each a project path,
    /// a byte range of the file and whether it is an error (else a
    /// warning).
    pub diagnostics: Vec<(String, std::ops::Range<usize>, bool)>,
    /// Misspelled words to mark with a squiggle, as
    /// [`crate::spelling`] finds them: each a project path and a byte
    /// range of the file.
    pub misspellings: Vec<(String, std::ops::Range<usize>)>,
}

/// An element of the pages, as [`EditPages::element`] answers.
#[derive(Debug, Clone, PartialEq)]
pub struct PageElement {
    /// Its name, qualified for a component's (`exam.question`).
    pub name: String,
    /// The element around it, by index; `None` for the document's root.
    pub parent: Option<usize>,
    /// The elements around it from the nearest out, without the root: a
    /// breadcrumb's entries in reverse.
    pub ancestors: Vec<usize>,
    /// Its instance, as the display lists' spans and the overlay's marks
    /// name it: its node and instance number.
    pub span: (u64, u64),
}

/// A part of a page that shows bytes of a source ([`EditPages::find`]).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Area {
    /// The page, by index.
    pub page: usize,
    /// The left edge, in points from the page's left edge.
    pub x: f64,
    /// The top edge, in points from the page's top edge.
    pub y: f64,
    /// The width in points.
    pub width: f64,
    /// The height in points.
    pub height: f64,
    /// Whether it is the area of glyphs that show the bytes, rather than
    /// the box of the element that holds them.
    pub glyphs: bool,
}

impl EditPages {
    /// The parts of the pages that show bytes `start..end` of the source
    /// at `path`, in page order ([`folio::span_map::Index::find`]): where a
    /// comment on them is drawn (SPEC §12.5), or a diagnostic marked.
    pub fn find(&self, path: &str, start: usize, end: usize) -> Vec<Area> {
        self.index
            .find(path, start..end.max(start))
            .into_iter()
            .map(|f| Area {
                page: f.page,
                x: f.pos.x.to_pt(),
                y: f.pos.y.to_pt(),
                width: f.size.width.to_pt(),
                height: f.size.height.to_pt(),
                glyphs: f.glyphs,
            })
            .collect()
    }

    /// The elements and their boxes.
    pub(crate) fn frames(&self) -> &[folio::float_drag::Frame] {
        &self.frames
    }

    /// Each page's fragment as laid out.
    pub(crate) fn fragments(&self) -> &[folio_component::Fragment] {
        &self.fragments
    }

    /// The caret map of all the pages, as
    /// [`folio::caret::CaretMap::to_json`] writes it: made at each call,
    /// which takes over a second for a hundred pages. An editor asks for
    /// the pages it shows ([`Self::caret_pages`]).
    pub fn caret(&self) -> serde_json::Value {
        self.carets.to_json()
    }

    /// The caret maps of the pages `request` asks for, as JSON text
    /// ([`CaretPages::answer`]).
    pub fn caret_pages(&self, request: &CaretRequest) -> String {
        self.carets.answer(request)
    }

    /// The caret map of page `page`.
    pub(crate) fn caret_map(&self, page: usize) -> Option<&CaretMap> {
        self.carets.page(page)
    }

    pub(crate) fn key(&self) -> &BuildKey {
        &self.key
    }

    pub(crate) fn handles(&self) -> &Handles {
        &self.handles
    }

    /// The fonts the display lists name.
    pub(crate) fn font_table(&self) -> &Arc<FontTable> {
        &self.fonts
    }

    /// Glyphs of a font the display lists name, rasterised at `size`
    /// pixels, as [`crate::host::Deck::glyphs`] answers; `None` where the
    /// lists name no such font.
    pub fn glyphs(
        &self,
        font: u32,
        size: f32,
        wanted: &[(u16, u8)],
    ) -> HostResult<Option<Vec<u8>>> {
        crate::glyphs::message(&*self.fonts, font, size, wanted)
    }

    /// The bytes of the font a display list names by id, with its index in
    /// its file.
    pub fn font(&self, id: u32) -> Option<(Vec<u8>, u32)> {
        folio_render::Fonts::font(&*self.fonts, folio_component::FontId(id))
            .map(|font| (font.data.to_vec(), font.index))
    }

    /// The innermost element whose box on page `page` holds the point
    /// `x`, `y` (points from the page's top-left corner), by its index:
    /// the block a click makes active.
    pub fn block_at(&self, page: usize, x: f64, y: f64) -> Option<usize> {
        self.handles
            .block_at(page, Point::new(Abs::pt(x), Abs::pt(y)))
    }

    /// The element at `index` among the pages' elements.
    pub fn element(&self, index: usize) -> Option<PageElement> {
        (index < self.handles.len()).then(|| {
            let location = self.handles.location(index);
            PageElement {
                name: self.handles.name(index).to_owned(),
                parent: self.handles.parent(index),
                ancestors: self.handles.ancestors(index),
                span: (location.source.0, location.instance),
            }
        })
    }

    /// The marks an editor draws over page `page` for what it asks
    /// ([`OverlayRequest`]), in painting order: override markers, then
    /// misspellings' and diagnostics' marks, snap targets and the active
    /// block's handles.
    pub fn overlay(&self, page: usize, request: &OverlayRequest) -> HostResult<Overlay> {
        let known = |element: Option<usize>| match element {
            Some(i) if i >= self.handles.len() => {
                Err(HostError(format!("the pages have no element {i}")))
            }
            _ => Ok(element),
        };
        let (block, dragged) = (known(request.block)?, known(request.dragged)?);
        if page >= self.lists.len() {
            return Err(HostError(format!("the build has no page {page}")));
        }
        let mut marks: Vec<Mark> = Vec::new();
        if request.overrides {
            marks.extend(self.handles.override_marks(page, &self.overrides));
        }
        let misspellings: Vec<folio::spell::Misspelling> = request
            .misspellings
            .iter()
            .map(|(path, bytes)| folio::spell::Misspelling {
                path: path.as_str().into(),
                bytes: bytes.clone(),
                word: Default::default(),
                lang: Default::default(),
            })
            .collect();
        marks.extend(folio::spell::marks(&self.index, &misspellings, page));
        for (path, bytes, error) in &request.diagnostics {
            let severity = if *error {
                folio_render::Severity::Error
            } else {
                folio_render::Severity::Warning
            };
            marks.extend(
                self.index
                    .find(path, bytes.clone())
                    .into_iter()
                    .filter(|found| found.page == page)
                    .map(|found| Mark::Diagnostic {
                        rect: folio_render::Rect {
                            x: found.pos.x.to_pt() as f32,
                            y: found.pos.y.to_pt() as f32,
                            width: found.size.width.to_pt() as f32,
                            height: found.size.height.to_pt() as f32,
                        },
                        severity,
                    }),
            );
        }
        if let Some(dragged) = dragged {
            marks.extend(self.handles.snap_targets(page, dragged));
        }
        if let Some(block) = block {
            marks.extend(self.handles.handles(page, block));
        }
        Ok(Overlay { marks })
    }
}

/// The build's key from its names, checked.
pub(crate) fn names(
    target: &str,
    variant: Option<&str>,
    version: Option<&str>,
) -> HostResult<(Target, Option<Name>, Option<Name>)> {
    let key = Host::build_key(variant, target, version)?;
    if matches!(key.target, Target::Docx | Target::Pptx) {
        return Err(HostError(format!(
            "a {} build is not laid out in pages: edit the PDF build",
            key.target.as_str()
        )));
    }
    Ok((key.target, key.variant, key.version))
}

/// Lays the build out on `world`; with `ghosts`, with what its variant
/// hides faded in ([`folio::ghosts`]).
pub(crate) fn lay_out(
    world: &World,
    revision: u64,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
    ghosts: bool,
) -> HostResult<EditPages> {
    let mut ghost_text = None;
    let pages = if ghosts {
        folio::ghosts::ghost_pages(world, target, variant, version)
            .map_err(failed)?
            .map(|ghosts| {
                ghost_text = Some(ghosts.text);
                ghosts.pages
            })
    } else {
        folio::pages_versioned(world, target, variant, version).map_err(failed)?
    };
    let pages =
        pages.ok_or_else(|| HostError("the build has no pages: it fails before layout".into()))?;
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let document = folio::document_versioned(world, variant, version)
        .map_err(failed)?
        .ok_or_else(|| HostError("the document could not be evaluated".into()))?;
    let mut handles = Handles::new(&document, &fragments);
    if handles.has_declared_notes() {
        let text = match ghost_text {
            Some(text) => Some(text),
            None => folio::text_versioned(world, target, variant, version).map_err(failed)?,
        };
        if let Some(text) = text {
            handles.set_in_text(&text);
        }
    }
    let key = BuildKey {
        variant: variant.cloned(),
        version: version.cloned(),
        target,
    };
    let key_of = key.clone();
    let overrides = folio::overrides(world, [key]).map_err(failed)?;
    let fonts = folio::fonts(world).map_err(failed)?;
    let lists: Vec<DisplayList> = fragments
        .iter()
        .map(|f| DisplayList::from_fragment(f))
        .collect();
    let index = Arc::new(Index::new(world, &fragments));
    let kept = Arc::new(pages.pages.iter().map(|p| p.fragment.clone()).collect());
    Ok(EditPages {
        revision,
        sizes: lists.iter().map(|l| (l.width, l.height)).collect(),
        lists: lists.iter().map(folio_render::wire::encode).collect(),
        fonts: build_fonts(world, target, variant)?,
        handles: Arc::new(handles),
        carets: Arc::new(CaretPages::new(
            Arc::clone(&kept),
            Arc::clone(&index),
            fonts,
            Bodies::new(world, target, variant, version, ghosts).map_err(failed)?,
        )),
        index,
        overrides: Arc::new(overrides),
        frames: Arc::new(
            pages
                .pages
                .iter()
                .map(|p| folio::float_drag::Frame::of(&p.master))
                .collect(),
        ),
        fragments: kept,
        key: key_of,
    })
}

impl Host {
    /// The pages of a build (`pdf`, or `live`), with its caret map, for an
    /// editor ([`EditPages`]). Fails as the stages do, and for a target
    /// that is not laid out in pages.
    pub fn pages(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<EditPages> {
        let (target, variant, version) = names(target, variant, version)?;
        lay_out(
            self.world(),
            self.revision(),
            target,
            variant.as_ref(),
            version.as_ref(),
            false,
        )
    }

    /// A job that lays out a build's pages ([`Host::pages`]) on any thread,
    /// cancelled as [`crate::jobs`] describes.
    pub fn pages_job(
        &mut self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<PagesJob> {
        let (target, variant, version) = names(target, variant, version)?;
        Ok(PagesJob {
            revision: self.revision(),
            waiting: Waiting::new(self),
            target,
            variant,
            version,
            ghosts: false,
        })
    }
}

/// A build's pages, laid out off the host's thread ([`Host::pages_job`]).
#[derive(Debug)]
pub struct PagesJob {
    pub(crate) waiting: Waiting,
    pub(crate) revision: u64,
    pub(crate) target: Target,
    pub(crate) variant: Option<Name>,
    pub(crate) version: Option<Name>,
    /// Whether what the variant hides is faded in ([`folio::ghosts`]).
    pub(crate) ghosts: bool,
}

impl PagesJob {
    /// What cancels it.
    pub fn cancel(&self) -> Cancel {
        self.waiting.cancel()
    }

    /// Lays the pages out, as [`Host::pages`] does, and gives the
    /// project's handle up before it answers.
    pub fn run(self) -> HostResult<EditPages> {
        let world = self.waiting.start()?;
        let result = lay_out(
            &world,
            self.revision,
            self.target,
            self.variant.as_ref(),
            self.version.as_ref(),
            self.ghosts,
        );
        drop(world);
        self.waiting.answer(result)
    }
}
