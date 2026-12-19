//! Pages with what a variant hides faded in (`crate::ghosts`) as
//! `Project.ghostPages` and `Project.ghostPagesAsync`, and what they show
//! at a point as `Project.ghostSourceAt`.

use napi::Env;
use napi::bindgen_prelude::{AbortSignal, PromiseRaw, Result};
use napi_derive::napi;

use super::jobs::spawn;
use super::pages::{JsPages, LayOut};
use super::{JsProject, index, js};

#[napi]
impl JsProject {
    /// The pages of a build (`pdf`, or `live`) as `pages` lays them out,
    /// with what the variant hides faded in where it stands: what
    /// `display: none`, `display: hidden`, `display: answer-space` (its
    /// answer in place of its space) and variant conditions leave out,
    /// counted nowhere. For an editor only: no output is made from
    /// them. Throws as `pages` does.
    #[napi]
    pub fn ghost_pages(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<JsPages> {
        self.host
            .ghost_pages(&target, variant.as_deref(), version.as_deref())
            .map(|pages| JsPages { pages })
            .map_err(js)
    }

    /// `ghostPages` off the JavaScript thread: a promise of what it
    /// answers, cancelled as `compileAsync`.
    #[napi(ts_return_type = "Promise<Pages>")]
    pub fn ghost_pages_async<'env>(
        &mut self,
        env: &'env Env,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        signal: Option<AbortSignal>,
    ) -> Result<PromiseRaw<'env, JsPages>> {
        let job = self
            .host
            .ghost_pages_job(&target, variant.as_deref(), version.as_deref())
            .map_err(js)?;
        spawn(env, LayOut(Some(job)), signal)
    }

    /// What page `page` of `ghostPages` shows at `x`, `y` (points), as
    /// `sourceAt` answers for the build's own pages
    /// (`host::Host::ghost_source_at`).
    #[napi]
    pub fn ghost_source_at(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        page: u32,
        x: f64,
        y: f64,
    ) -> Result<Option<serde_json::Value>> {
        self.host
            .ghost_source_at(
                &target,
                variant.as_deref(),
                version.as_deref(),
                index(page),
                x,
                y,
            )
            .map_err(js)
    }
}
