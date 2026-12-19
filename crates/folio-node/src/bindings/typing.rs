//! The typing fast path of [`crate::typing`] as the JavaScript class
//! `Typing`, whose calls take the `Project` they read or edit.

// napi-rs registers the class with Node only outside unit tests, so that
// there it is never called.
#![cfg_attr(test, allow(dead_code))]

use folio::layout::SystemClock;
use napi::bindgen_prelude::{Buffer, Error, Result};
use napi_derive::napi;

use super::{JsProject, js};
use crate::typing::Typing;

/// The typing fast path of one build of a project (`typing::Typing`).
#[napi(js_name = "Typing")]
pub struct JsTyping {
    typing: Typing,
    /// The process's clock, which the typing budget is measured by.
    clock: SystemClock,
}

/// What a keystroke gave (`typing::Keystroke`).
#[napi(object, js_name = "Keystroke")]
pub struct JsKeystroke {
    /// The page set again, or `null` where the edit takes the full path.
    pub page: Option<u32>,
    /// Its display list, encoded for `@folio/viewer`.
    pub list: Option<Buffer>,
    /// Whether its paragraph was broken by total fit.
    pub optimal: bool,
    /// Why the edit takes the full path, or `null`.
    pub slow: Option<String>,
}

/// A range of a source's text, in bytes.
#[napi(object, js_name = "TypedRange")]
pub struct JsTypedRange {
    /// Where it starts.
    pub start: u32,
    /// Where it ends.
    pub end: u32,
}

/// A byte offset from JavaScript.
fn offset(at: f64) -> Result<usize> {
    if at.fract() == 0.0 && (0.0..4_294_967_296.0).contains(&at) {
        Ok(at as usize)
    } else {
        Err(Error::from_reason(format!("`{at}` is not a byte offset")))
    }
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[napi]
impl JsTyping {
    /// The fast path of a build: a target (`pdf` or `live`) and a variant,
    /// left out for a project without variants.
    #[napi(constructor)]
    pub fn new(target: String, variant: Option<String>) -> Result<Self> {
        Ok(Self {
            typing: Typing::new(&target, variant.as_deref()).map_err(js)?,
            clock: SystemClock::new(),
        })
    }

    /// Takes the project's layout of the build, after its full compile:
    /// whether the build was laid out.
    #[napi]
    pub fn settle(&mut self, project: &JsProject) -> Result<bool> {
        self.typing.settle(&project.host).map_err(js)
    }

    /// Reads a keystroke that replaces the bytes `start..end` of the
    /// source at `path` with `text`; answers the page the fast path set
    /// again, without changing the project.
    #[napi]
    pub fn type_text(
        &mut self,
        project: &JsProject,
        path: String,
        start: f64,
        end: f64,
        text: String,
    ) -> Result<JsKeystroke> {
        let range = offset(start)?..offset(end)?;
        let keystroke = self
            .typing
            .type_text(&project.host, &path, range, &text, &self.clock)
            .map_err(js)?;
        Ok(JsKeystroke {
            page: keystroke.page.map(to_u32),
            list: keystroke.list.map(Buffer::from),
            optimal: keystroke.optimal,
            slow: keystroke.slow.map(str::to_owned),
        })
    }

    /// The caret map of the page the fast path set again for the last
    /// keystroke read, as `Pages.caret` gives one, its stops at page 0 and
    /// at offsets of the source with the edit made; `null` where there is
    /// none. Asked for once the page is shown.
    #[napi]
    pub fn caret(&self, project: &JsProject) -> Option<serde_json::Value> {
        self.typing.caret(&project.host)
    }

    /// Makes the last keystroke read to the project, for a host that does
    /// not make it through an `Editor`; answers the range reparsed, or
    /// `null` when there is none to make or the source changed since it
    /// was read.
    #[napi]
    pub fn commit(&mut self, project: &mut JsProject) -> Result<Option<JsTypedRange>> {
        Ok(self
            .typing
            .commit(&mut project.host)
            .map_err(js)?
            .map(|range| JsTypedRange {
                start: to_u32(range.start),
                end: to_u32(range.end),
            }))
    }

    /// Drops the last keystroke read without making it, as when the host
    /// cancels it; the next `settle` takes the layout again.
    #[napi]
    pub fn discard(&mut self) {
        self.typing.discard();
    }
}
