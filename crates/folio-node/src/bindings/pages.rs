//! A build's pages for editing (`crate::pages`) as `Project.pages`,
//! `Project.pagesAsync` and the `Pages` class.

use napi::Env;
use napi::Task;
use napi::bindgen_prelude::{AbortSignal, Buffer, Error, PromiseRaw, Result};
use napi_derive::napi;

use super::jobs::{Cancellable, job_error, spawn};
use super::{JsFontBytes, JsProject, js};
use crate::jobs::Cancel;
use crate::pages::{EditPages, PagesJob};

/// A build's pages laid out for editing (`pages::EditPages`).
#[napi(js_name = "Pages")]
pub struct JsPages {
    pages: EditPages,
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
    /// lengths in points (`folio::caret::CaretMap::to_json`).
    #[napi(getter)]
    pub fn caret(&self) -> serde_json::Value {
        self.pages.caret.clone()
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
struct LayOut(Option<PagesJob>);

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
