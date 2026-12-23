//! A build's pages for editing (`crate::pages`) as `Project.pages`,
//! `Project.pagesAsync` and the `Pages` class.

use napi::Env;
use napi::Task;
use napi::bindgen_prelude::{AbortSignal, Buffer, Error, PromiseRaw, Result};
use napi_derive::napi;

use folio::caret::{CaretPlace, CaretRange, CaretRequest};

use super::jobs::{Cancellable, job_error, spawn};
use super::{JsFontBytes, JsProject, js};
use crate::jobs::Cancel;
use crate::pages::{EditPages, OverlayRequest, PagesJob};

/// An element of the pages (`pages::PageElement`).
#[napi(object, js_name = "PageElement")]
pub struct JsPageElement {
    /// Its name, qualified for a component's (`exam.question`).
    pub name: String,
    /// The element around it, by index; `null` for the document's root.
    pub parent: Option<u32>,
    /// The elements around it from the nearest out, without the root.
    pub ancestors: Vec<u32>,
    /// Its instance as display lists and overlays name it, `node:instance`
    /// in decimal (the overlay SVG's `data-span`).
    pub span: String,
}

/// A diagnostic to mark on a page, at bytes of a project file.
#[napi(object, js_name = "OverlayDiagnostic")]
pub struct JsOverlayDiagnostic {
    /// The file's project path.
    pub path: String,
    /// The first byte it points at.
    pub start: u32,
    /// The byte after the last.
    pub end: u32,
    /// `error`, or anything else for a warning.
    pub severity: String,
}

/// What to mark over a page (`pages::OverlayRequest`).
#[napi(object, js_name = "OverlayRequest")]
pub struct JsOverlayRequest {
    /// The active block's element, by index: its outline and name, its
    /// ancestors' breadcrumb anchors and its drag grip.
    pub block: Option<u32>,
    /// The element being dragged: where it may be dropped.
    pub dragged: Option<u32>,
    /// Whether to mark what the build's local overrides style.
    pub overrides: Option<bool>,
    /// Diagnostics to mark under what they point at.
    pub diagnostics: Option<Vec<JsOverlayDiagnostic>>,
    /// Misspelled words to mark with a squiggle: what `spelling` answers,
    /// or any `{ path, start, end }`.
    pub misspellings: Option<Vec<JsOverlayPlace>>,
}

/// Bytes of a project file.
#[napi(object, js_name = "OverlayPlace")]
pub struct JsOverlayPlace {
    /// The file's project path.
    pub path: String,
    /// The first byte.
    pub start: u32,
    /// The byte after the last.
    pub end: u32,
}

impl From<JsOverlayRequest> for OverlayRequest {
    fn from(request: JsOverlayRequest) -> Self {
        let index = |i: u32| i as usize;
        Self {
            block: request.block.map(index),
            dragged: request.dragged.map(index),
            overrides: request.overrides.unwrap_or(false),
            diagnostics: request
                .diagnostics
                .unwrap_or_default()
                .into_iter()
                .map(|d| {
                    (
                        d.path,
                        d.start as usize..d.end as usize,
                        d.severity == "error",
                    )
                })
                .collect(),
            misspellings: request
                .misspellings
                .unwrap_or_default()
                .into_iter()
                .map(|m| (m.path, m.start as usize..m.end as usize))
                .collect(),
        }
    }
}

/// The pages whose caret maps to answer (`folio::caret::CaretRequest`):
/// each field adds pages.
#[napi(object, js_name = "CaretRequest")]
pub struct JsCaretRequest {
    /// These pages.
    pub pages: Option<Vec<u32>>,
    /// The page of the stop at a byte offset of a file, or of the nearest.
    pub at: Option<JsCaretPlace>,
    /// Every page that shows text between two bytes of a file.
    pub range: Option<JsOverlayPlace>,
    /// This page and the nearest page with a stop on each side of it.
    pub around: Option<u32>,
    /// The page of the first stop of the file at this path.
    pub file: Option<String>,
    /// The first page with a stop.
    pub first: Option<bool>,
    /// The last page with a stop.
    pub last: Option<bool>,
    /// Pages to leave out, as the editor has their maps.
    pub have: Option<Vec<u32>>,
}

/// A byte offset in a project file.
#[napi(object, js_name = "CaretPlace")]
pub struct JsCaretPlace {
    /// The file's project path.
    pub path: String,
    /// The byte offset in its text.
    pub offset: u32,
}

impl From<JsCaretRequest> for CaretRequest {
    fn from(request: JsCaretRequest) -> Self {
        let indices = |pages: Option<Vec<u32>>| {
            let pages = pages.unwrap_or_default();
            pages.into_iter().map(|page| page as usize).collect()
        };
        Self {
            pages: indices(request.pages),
            at: request.at.map(|at| CaretPlace {
                path: at.path,
                offset: at.offset as usize,
            }),
            range: request.range.map(|range| CaretRange {
                path: range.path,
                start: range.start as usize,
                end: range.end as usize,
            }),
            around: request.around.map(|page| page as usize),
            file: request.file,
            first: request.first.unwrap_or(false),
            last: request.last.unwrap_or(false),
            have: indices(request.have),
        }
    }
}

/// A build's pages laid out for editing (`pages::EditPages`).
#[napi(js_name = "Pages")]
pub struct JsPages {
    pub(super) pages: EditPages,
}

impl JsPages {
    /// The pages, for the calls other modules add.
    pub(crate) fn pages(&self) -> &EditPages {
        &self.pages
    }
}

#[napi]
impl JsPages {
    /// The project's revision they were made at: an edit raises it.
    #[napi(getter)]
    pub fn revision(&self) -> f64 {
        self.pages.revision as f64
    }

    /// Each page's display list, with its span map, in `folio-render`'s
    /// wire format.
    #[napi(getter)]
    pub fn lists(&self) -> Vec<Buffer> {
        self.pages
            .lists
            .iter()
            .map(|l| Buffer::from(l.clone()))
            .collect()
    }

    /// Each page's `[width, height]` in points.
    #[napi(getter)]
    pub fn sizes(&self) -> Vec<Vec<f64>> {
        self.pages
            .sizes
            .iter()
            .map(|&(w, h)| vec![f64::from(w), f64::from(h)])
            .collect()
    }

    /// The caret map of the pages: `{ paths, lines, stops, segments }`,
    /// lengths in points (`folio::caret::CaretMap::to_json`). Made at each
    /// read, which is slow for a long document: `caretPages` answers for
    /// the pages an editor shows.
    #[napi(getter)]
    pub fn caret(&self) -> serde_json::Value {
        self.pages.caret()
    }

    /// The caret maps of the pages `request` asks for, as JSON text: one
    /// map of them all as `caret` gives it, with `pages`, the indices of
    /// the pages it is of.
    #[napi]
    pub fn caret_pages(&self, request: JsCaretRequest) -> String {
        self.pages.caret_pages(&request.into())
    }

    /// The font a display list names by id, or `null`.
    #[napi]
    pub fn font(&self, id: u32) -> Option<JsFontBytes> {
        self.pages.font(id).map(|(data, index)| JsFontBytes {
            data: Buffer::from(data),
            index,
        })
    }

    /// Glyphs of a font the display lists name, rasterised at `size`
    /// pixels, each written `id.sub`, as `Deck.glyphs` answers; `null`
    /// where the lists name no such font.
    #[napi]
    pub fn glyphs(&self, font: u32, size: f64, glyphs: Vec<String>) -> Result<Option<Buffer>> {
        let wanted = glyphs
            .iter()
            .map(|g| crate::glyphs::parse_glyph(g))
            .collect::<crate::host::HostResult<Vec<_>>>()
            .map_err(js)?;
        Ok(self
            .pages
            .glyphs(font, size as f32, &wanted)
            .map_err(js)?
            .map(Buffer::from))
    }

    /// The innermost element whose box on page `page` holds the point
    /// `x`, `y` (points from the page's top-left corner), by index, or
    /// `null`: the block a click makes active.
    #[napi]
    pub fn block_at(&self, page: u32, x: f64, y: f64) -> Option<u32> {
        self.pages
            .block_at(page as usize, x, y)
            .and_then(|i| u32::try_from(i).ok())
    }

    /// The element at `index`, or `null`.
    #[napi]
    pub fn element(&self, index: u32) -> Option<JsPageElement> {
        let small = |i: usize| u32::try_from(i).unwrap_or(u32::MAX);
        self.pages
            .element(index as usize)
            .map(|element| JsPageElement {
                name: element.name,
                parent: element.parent.map(small),
                ancestors: element.ancestors.into_iter().map(small).collect(),
                span: format!("{}:{}", element.span.0, element.span.1),
            })
    }

    /// The marks to draw over page `page` for `request`, as an overlay
    /// message of `folio-render`'s wire format, which `@folio/viewer`
    /// decodes and draws over the page.
    #[napi]
    pub fn overlay(&self, page: u32, request: JsOverlayRequest) -> Result<Buffer> {
        let overlay = self
            .pages
            .overlay(page as usize, &request.into())
            .map_err(js)?;
        Ok(Buffer::from(folio_render::wire::encode_overlay(&overlay)))
    }

    /// The same marks as an SVG document as large as the page, to stack
    /// over it (`folio_render::overlay_svg`).
    #[napi]
    pub fn overlay_svg(&self, page: u32, request: JsOverlayRequest) -> Result<String> {
        let overlay = self
            .pages
            .overlay(page as usize, &request.into())
            .map_err(js)?;
        let (width, height) = self.pages.sizes[page as usize];
        Ok(folio_render::overlay_svg(&overlay, width, height))
    }
}

#[napi]
impl JsProject {
    /// The pages of a build (`pdf`, or `live`) laid out for editing, with
    /// their caret map. Throws as `compile` fails before layout, and for
    /// `docx` and `pptx`.
    #[napi]
    pub fn pages(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<JsPages> {
        self.host
            .pages(&target, variant.as_deref(), version.as_deref())
            .map(|pages| JsPages { pages })
            .map_err(js)
    }

    /// The pages of a build, laid out off the JavaScript thread: a promise
    /// of what `pages` answers, cancelled as `compileAsync`.
    #[napi(ts_return_type = "Promise<Pages>")]
    pub fn pages_async<'env>(
        &mut self,
        env: &'env Env,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        signal: Option<AbortSignal>,
    ) -> Result<PromiseRaw<'env, JsPages>> {
        let job = self
            .host
            .pages_job(&target, variant.as_deref(), version.as_deref())
            .map_err(js)?;
        spawn(env, LayOut(Some(job)), signal)
    }
}

/// [`PagesJob`] as a task; `None` once it ran.
pub(super) struct LayOut(pub(super) Option<PagesJob>);

impl Cancellable for LayOut {
    fn cancel(&self) -> Option<Cancel> {
        self.0.as_ref().map(PagesJob::cancel)
    }
}

impl Task for LayOut {
    type Output = EditPages;
    type JsValue = JsPages;

    fn compute(&mut self) -> Result<Self::Output> {
        let job = self
            .0
            .take()
            .ok_or_else(|| Error::from_reason("the pages were laid out already"))?;
        job.run().map_err(job_error)
    }

    fn resolve(&mut self, _env: Env, pages: Self::Output) -> Result<Self::JsValue> {
        Ok(JsPages { pages })
    }
}
