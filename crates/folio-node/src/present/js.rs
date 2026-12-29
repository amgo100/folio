//! The Node bindings of [`super::Present`], through napi-rs, under the
//! same rule as `crate::bindings`: safe Rust, every `unsafe` block in what
//! the `#[napi]` macro generates.

#![allow(missing_debug_implementations)]

use napi::bindgen_prelude::{Buffer, Error, Result};
use napi_derive::napi;

use super::{Present, Viewport};
use crate::bindings::{JsProject, JsStepLists};
use crate::host::{HostError, Naming};

fn js(error: HostError) -> Error {
    Error::from_reason(error.0)
}

fn json<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|e| Error::from_reason(e.to_string()))
}

fn index(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

fn micros(value: f64) -> u64 {
    // A negative or non-finite time is the start.
    if value.is_finite() && value > 0.0 {
        value as u64
    } else {
        0
    }
}

/// The box a window draws the slide in, in the window's own units.
#[napi(object, js_name = "Viewport")]
pub struct JsViewport {
    /// The left edge.
    pub x: f64,
    /// The top edge.
    pub y: f64,
    /// The width.
    pub width: f64,
    /// The height.
    pub height: f64,
}

/// What the leak check of the live build found.
#[napi(object, js_name = "LeakCheck")]
pub struct JsLeakCheck {
    /// Whether any diagnostic is an error: then no audience window opens.
    pub has_errors: bool,
    /// The diagnostics as a JSON array.
    pub diagnostics: String,
}

/// A presentation session a host drives (`present::Present`).
#[napi(js_name = "PresentSession")]
pub struct JsPresent {
    present: Present,
}

#[napi]
impl JsPresent {
    /// A session of a variant's deck, at its first step; an error where
    /// nothing in the variant starts a slide.
    #[napi(constructor)]
    pub fn new(project: &mut JsProject, variant: Option<String>) -> Result<Self> {
        let deck = project
            .host
            .deck(variant.as_deref())
            .map_err(js)?
            .ok_or_else(|| Error::from_reason("nothing in the variant starts a slide"))?;
        Ok(Self {
            present: Present::new(deck),
        })
    }

    /// Whether the project changed since the session was opened.
    #[napi(getter)]
    pub fn is_stale(&self) -> bool {
        self.present.deck().is_stale()
    }

    /// How many slides the deck has.
    #[napi(getter)]
    pub fn slide_count(&self) -> u32 {
        u32::try_from(self.present.deck().slide_count()).unwrap_or(u32::MAX)
    }

    /// Each slide's steps, title and speaker notes, and the deck
    /// sections: for presenter windows only.
    #[napi]
    pub fn outline(&self) -> Result<serde_json::Value> {
        json(&self.present.deck().outline().map_err(js)?)
    }

    /// The display lists of a step (slides from 0, steps from 1). With
    /// `named` they name their pictures instead of holding their files,
    /// which `picture` gives.
    #[napi]
    pub fn step(&mut self, slide: u32, step: u32, named: Option<bool>) -> Result<JsStepLists> {
        let lists = self
            .present
            .deck_mut()
            .step_with(index(slide), step, Naming::named(named.unwrap_or(false)))
            .map_err(js)?;
        Ok(JsStepLists {
            width: f64::from(lists.width),
            height: f64::from(lists.height),
            lists: lists.lists.into_iter().map(Buffer::from).collect(),
        })
    }

    /// The effects of a slide's step changes and its transition, which
    /// `<folio-slide>` plays.
    #[napi]
    pub fn effects(&mut self, slide: u32) -> Result<serde_json::Value> {
        json(&self.present.deck_mut().effects(index(slide)).map_err(js)?)
    }

    /// Glyphs of a font the display lists name, as `Deck.glyphs` gives
    /// them.
    #[napi]
    pub fn glyphs(&self, font: u32, size: f64, glyphs: Vec<String>) -> Result<Option<Buffer>> {
        crate::bindings::glyph_message(self.present.deck(), font, size, &glyphs)
    }

    /// The page shown painted at the session's time, or `null`; with
    /// `named`, as for `step`.
    #[napi]
    pub fn painted(&mut self, named: Option<bool>) -> Result<Option<Buffer>> {
        Ok(self
            .present
            .deck_mut()
            .painted_with(Naming::named(named.unwrap_or(false)))
            .map_err(js)?
            .map(Buffer::from))
    }

    /// The file of a picture that a list given with `named` names, by its
    /// id, `<content hash>/<format>`; `null` for one no list has named.
    #[napi]
    pub fn picture(&self, id: String) -> Option<Buffer> {
        self.present.deck().picture(&id).map(Buffer::from)
    }

    /// Moves to a step of a slide, at its first page or at `part`, a page of
    /// it counted from 0; whether it moved.
    #[napi]
    pub fn go_to(&mut self, slide: u32, step: u32, part: Option<u32>) -> bool {
        self.present.go_to(index(slide), step, part.map(index))
    }

    /// Moves to the first place of the slide a label names (a `#slide`, an
    /// element on one, or a deck section's heading); whether it moved.
    /// Throws when nothing on a slide has the label.
    #[napi]
    pub fn go_to_label(&mut self, label: String) -> Result<bool> {
        self.present.go_to_label(&label).map_err(js)
    }

    /// Opens the deck again at the project as it stands, keeping the
    /// session: what a host calls after it edits or recomposes the
    /// project while it presents. Throws where nothing in the variant
    /// starts a slide any longer.
    #[napi]
    pub fn reopen(&mut self, project: &mut JsProject) -> Result<()> {
        self.present.reopen(&mut project.host).map_err(js)
    }

    /// The next place: the next step, or the next page of a slide longer
    /// than its page; whether it moved.
    #[napi]
    pub fn next(&mut self) -> bool {
        self.present.next_step()
    }

    /// The place before; whether it moved.
    #[napi]
    pub fn previous(&mut self) -> bool {
        self.present.previous_step()
    }

    /// The presenter's start key.
    #[napi]
    pub fn start(&mut self) {
        self.present.start();
    }

    /// The presenter's pause key.
    #[napi]
    pub fn pause(&mut self) {
        self.present.pause();
    }

    /// A tick of the host's clock, in microseconds since the session
    /// started.
    #[napi]
    pub fn tick(&mut self, micros_since_start: f64) {
        self.present.tick(micros(micros_since_start));
    }

    /// Pointer input (`down`, `move`, `up`, `click`) at a point of a
    /// window that draws the slide in `viewport`.
    #[napi]
    pub fn pointer(&mut self, kind: String, x: f64, y: f64, viewport: JsViewport) -> Result<()> {
        let viewport =
            Viewport::new(viewport.x, viewport.y, viewport.width, viewport.height).map_err(js)?;
        self.present.pointer(&kind, x, y, viewport).map_err(js)
    }

    /// A key for the focused element, as `KeyboardEvent.key` names it.
    #[napi]
    pub fn key(&mut self, name: String) -> Result<()> {
        self.present.key(&name).map_err(js)
    }

    /// Tab, or Shift+Tab with `backwards`.
    #[napi]
    pub fn tab(&mut self, backwards: Option<bool>) {
        self.present.tab(backwards.unwrap_or(false));
    }

    /// Escape: the focus leaves the focused element.
    #[napi]
    pub fn blur(&mut self) {
        self.present.blur();
    }

    /// A window says what became of what it shows in an element's box, in a
    /// word of the embed's kind, such as `ended` for a video.
    #[napi]
    pub fn embed_event(&mut self, id: String, word: String) -> Result<()> {
        self.present.embed_event(&id, &word).map_err(js)
    }

    /// Reports how long the host took to paint the last update in
    /// microseconds, and whether it painted it; whether it was in time.
    #[napi]
    pub fn frame(&mut self, took_micros: f64, painted: bool) -> bool {
        self.present.frame(micros(took_micros), painted)
    }

    /// What an audience window is sent, or `null` before the session
    /// starts.
    #[napi]
    pub fn audience(&self) -> Result<Option<serde_json::Value>> {
        self.present.audience().as_ref().map(json).transpose()
    }

    /// What a presenter window is sent, or `null` before the session
    /// starts.
    #[napi]
    pub fn presenter(&self) -> Result<Option<serde_json::Value>> {
        self.present.presenter().as_ref().map(json).transpose()
    }

    /// The leak check of the live build.
    #[napi]
    pub fn check_leaks(&self) -> Result<JsLeakCheck> {
        let (diagnostics, has_errors) = self.present.check_leaks().map_err(js)?;
        Ok(JsLeakCheck {
            has_errors,
            diagnostics,
        })
    }
}
