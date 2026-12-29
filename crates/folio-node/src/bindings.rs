//! The Node bindings: the [`crate::host`] API as JavaScript classes,
//! through napi-rs.
//!
//! This module is the crate's one exception to `unsafe_code` (SPEC
//! §14.2): napi-rs's `#[napi]` attribute expands to the `extern "C"`
//! callbacks and raw N-API calls that Node's module interface needs. The
//! code written here is safe Rust; every `unsafe` block is in what the
//! macro generates, which napi-rs audits, and none is written by hand.
//!
//! Numbers cross as JavaScript numbers: slides, steps and widths as
//! `u32`, times in microseconds and coordinates as `f64`. Bytes cross as
//! `Buffer`s, and structured answers (outlines, views, build lists) as
//! plain objects.

// napi-rs's `Buffer` has no `Debug`, and these types are only what
// JavaScript sees.
#![allow(missing_debug_implementations)]

use napi::Env;
use napi::bindgen_prelude::{AbortSignal, Buffer, Error, PromiseRaw, Result};
use napi_derive::napi;

use crate::host::{self, HostError};

mod edit;
mod jobs;
mod version;

fn js(error: HostError) -> Error {
    Error::from_reason(error.0)
}

fn json<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|e| Error::from_reason(e.to_string()))
}

/// The glyph message of a deck's glyphs, for `Deck` and `PresentSession`.
pub(crate) fn glyph_message(
    deck: &host::Deck,
    font: u32,
    size: f64,
    glyphs: &[String],
) -> Result<Option<Buffer>> {
    let wanted = glyphs
        .iter()
        .map(|g| crate::glyphs::parse_glyph(g))
        .collect::<host::HostResult<Vec<_>>>()
        .map_err(js)?;
    Ok(deck
        .glyphs(font, size as f32, &wanted)
        .map_err(js)?
        .map(Buffer::from))
}

fn index(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// A project held in memory (`host::Host`).
#[napi(js_name = "Project")]
pub struct JsProject {
    pub(crate) host: host::Host,
}

/// What one build gave (`host::Built`).
#[napi(object, js_name = "Built")]
pub struct JsBuilt {
    /// The variant, or `null` for a project without variants.
    pub variant: Option<String>,
    /// The version, or `null`.
    pub version: Option<String>,
    /// The target.
    pub target: String,
    /// The file the target writes, or `null`.
    pub output: Option<Buffer>,
    /// Whether any diagnostic is an error.
    pub has_errors: bool,
    /// The diagnostics as a JSON array, each as `docs/diagnostics-json.md`
    /// writes one.
    pub diagnostics: String,
    /// The export report of a DOCX or PPTX build that wrote its file, as
    /// a JSON object (`items` and a deck's `coverage`), or `null`.
    pub report: Option<String>,
    /// Every file the build read, or tried to read (API 0.2.52, #1826).
    pub files: Vec<JsReadFile>,
}

/// A file a build read, or tried to read (`host::ReadFile`).
#[napi(object, js_name = "ReadFile")]
pub struct JsReadFile {
    /// Its path in the project.
    pub path: String,
    /// What it was read as: `content`, `stylesheet`, `data`, `image` or
    /// `template`, a Word or PowerPoint template.
    pub kind: String,
}

impl From<host::ReadFile> for JsReadFile {
    fn from(file: host::ReadFile) -> Self {
        Self {
            path: file.path,
            kind: file.kind.to_owned(),
        }
    }
}

impl From<host::Built> for JsBuilt {
    fn from(built: host::Built) -> Self {
        Self {
            variant: built.build.variant,
            version: built.build.version,
            target: built.build.target.to_owned(),
            output: built.output.map(Buffer::from),
            has_errors: built.has_errors,
            diagnostics: built.diagnostics,
            report: built.report,
            files: built.files.into_iter().map(JsReadFile::from).collect(),
        }
    }
}

/// A project font: its path in the project and its bytes.
#[napi(object, js_name = "FontInput")]
pub struct JsFontInput {
    /// Its path in the project, as `fonts/Serif-Regular.otf`.
    pub path: String,
    /// The font file.
    pub bytes: Buffer,
}

#[napi]
impl JsProject {
    /// The version of the compiler inside the addon, which a host compares
    /// with a project's pin (SPEC §2.4).
    #[napi(getter)]
    pub fn compiler_version(&self) -> &'static str {
        folio::VERSION
    }

    /// The project's compiler pin against the addon's compiler. Where they
    /// differ, the addon still builds, and every build carries a
    /// `compiler-pin` warning (SPEC §2.4).
    #[napi]
    pub fn pin(&self) -> version::JsPin {
        version::pin(self)
    }

    /// A project from its `folio.toml` and, if it has one, its
    /// `folio.lock`.
    #[napi(constructor)]
    pub fn new(manifest: String, lockfile: Option<String>) -> Result<Self> {
        host::Host::new(&manifest, lockfile.as_deref())
            .map(|host| Self { host })
            .map_err(js)
    }

    /// Replaces the manifest.
    #[napi]
    pub fn set_manifest(&mut self, text: String) -> Result<()> {
        self.host.set_manifest(&text).map_err(js)
    }

    /// Builds another content file of the project than the one `folio.toml`
    /// names as `project.entry`, or that one again with `null`: one
    /// document of a project that holds several, such as one per lesson.
    #[napi]
    pub fn set_entry(&mut self, path: Option<String>) -> Result<()> {
        self.host.set_entry(path.as_deref()).map_err(js)
    }

    /// The content file the builds start from: the one `setEntry` chose, or
    /// the one `folio.toml` names.
    #[napi]
    pub fn entry(&self) -> String {
        self.host.entry().to_owned()
    }

    /// Replaces the lockfile, or removes it with `null`.
    #[napi]
    pub fn set_lockfile(&mut self, text: Option<String>) -> Result<()> {
        self.host.set_lockfile(text.as_deref()).map_err(js)
    }

    /// Sets a source file's text.
    #[napi]
    pub fn set_source(&mut self, path: String, text: String) -> Result<()> {
        self.host.set_source(&path, &text).map_err(js)
    }

    /// Removes a source file; whether there was one.
    #[napi]
    pub fn remove_source(&mut self, path: String) -> bool {
        self.host.remove_source(&path)
    }

    /// Sets another file's bytes, such as an image's.
    #[napi]
    pub fn set_file(&mut self, path: String, bytes: Buffer) -> Result<()> {
        self.host.set_file(&path, bytes.to_vec()).map_err(js)
    }

    /// Removes a file; whether there was one.
    #[napi]
    pub fn remove_file(&mut self, path: String) -> bool {
        self.host.remove_file(&path)
    }

    /// Sets the project's own fonts, in place of those set before.
    #[napi]
    pub fn set_fonts(&mut self, fonts: Vec<JsFontInput>) {
        self.host.set_fonts(
            fonts
                .into_iter()
                .map(|f| (f.path, f.bytes.to_vec()))
                .collect(),
        );
    }

    /// The paths of the project's sources.
    #[napi]
    pub fn sources(&self) -> Vec<String> {
        self.host.sources()
    }

    /// Every build the manifest declares: `{ variant, version, target }`.
    #[napi]
    pub fn builds(&self) -> Result<serde_json::Value> {
        json(&self.host.builds())
    }

    /// Compiles one build in memory.
    #[napi]
    pub fn compile(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<JsBuilt> {
        self.host
            .compile(variant.as_deref(), &target, version.as_deref())
            .map(JsBuilt::from)
            .map_err(js)
    }

    /// Compiles every build the manifest declares, in parallel.
    #[napi]
    pub fn compile_all(&self) -> Result<Vec<JsBuilt>> {
        self.host
            .compile_all()
            .map(|all| all.into_iter().map(JsBuilt::from).collect())
            .map_err(js)
    }

    /// Compiles one build off the JavaScript thread: a promise of what
    /// `compile` answers. An abort of `signal`, or an edit of the project
    /// before it is done, rejects it as cancelled.
    #[napi(ts_return_type = "Promise<Built>")]
    pub fn compile_async<'env>(
        &mut self,
        env: &'env Env,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        signal: Option<AbortSignal>,
    ) -> Result<PromiseRaw<'env, JsBuilt>> {
        let job = self
            .host
            .compile_job(variant.as_deref(), &target, version.as_deref())
            .map_err(js)?;
        jobs::spawn(env, jobs::Compile(Some(job)), signal)
    }

    /// Compiles every build off the JavaScript thread, in parallel: a
    /// promise of what `compileAll` answers, cancelled as `compileAsync`.
    #[napi(ts_return_type = "Promise<Array<Built>>")]
    pub fn compile_all_async<'env>(
        &mut self,
        env: &'env Env,
        signal: Option<AbortSignal>,
    ) -> Result<PromiseRaw<'env, Vec<JsBuilt>>> {
        let job = self.host.compile_all_job();
        jobs::spawn(env, jobs::CompileAll(Some(job)), signal)
    }

    /// The deck of a variant, made off the JavaScript thread: a promise of
    /// what `deck` answers, cancelled as `compileAsync`.
    #[napi(ts_return_type = "Promise<Deck | null>")]
    pub fn deck_async<'env>(
        &mut self,
        env: &'env Env,
        variant: Option<String>,
        signal: Option<AbortSignal>,
    ) -> Result<PromiseRaw<'env, Option<JsDeck>>> {
        let job = self.host.deck_job(variant.as_deref()).map_err(js)?;
        jobs::spawn(env, jobs::MakeDeck(Some(job)), signal)
    }

    /// The manifest of a variant's deck in a target's build: its pages
    /// with their slides, steps and labels, and its slides and sections;
    /// `null` when nothing in it starts a slide.
    #[napi]
    pub fn deck_manifest(
        &self,
        target: String,
        variant: Option<String>,
    ) -> Result<Option<serde_json::Value>> {
        let manifest = self
            .host
            .deck_manifest(&target, variant.as_deref())
            .map_err(js)?;
        manifest
            .map(|m| serde_json::from_str(&m).map_err(|e| Error::from_reason(e.to_string())))
            .transpose()
    }

    /// The deck of a variant for the live target, or `null` when nothing
    /// in it starts a slide.
    ///
    /// A deck made before an edit keeps its session, but what needs the
    /// project again fails until it is opened again (`isStale`).
    #[napi]
    pub fn deck(&mut self, variant: Option<String>) -> Result<Option<JsDeck>> {
        self.host
            .deck(variant.as_deref())
            .map(|deck| deck.map(|deck| JsDeck { deck }))
            .map_err(js)
    }

    /// What may be written at byte `byte` of the source at `path`, for
    /// an editor's completion: `{ range, items }`, or `null`
    /// (`host::Host::complete`).
    #[napi]
    pub fn complete(&self, path: String, byte: u32) -> Option<serde_json::Value> {
        self.host.complete(&path, index(byte))
    }

    /// What hovering byte `byte` of the source at `path` shows: `{ range,
    /// text }` in Markdown, or `null` (`host::Host::hover`).
    #[napi]
    pub fn hover(&self, path: String, byte: u32) -> Option<serde_json::Value> {
        self.host.hover(&path, index(byte))
    }

    /// The element of a build at byte `byte` of the source at `path`, or
    /// innermost around bytes `byte` to `end`, for an inspector: its fields as written, classes, body and the
    /// elements around it, or `null` (`host::Host::inspect`).
    #[napi]
    pub fn inspect(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
    ) -> Result<Option<serde_json::Value>> {
        self.host
            .inspect(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
            )
            .map_err(js)
    }

    /// The computed style of the element `inspect` answers for, with the declaration that sets each property and
    /// those it overrides, or `null` (`host::Host::styles`).
    #[napi]
    pub fn styles(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
    ) -> Result<Option<serde_json::Value>> {
        self.host
            .styles(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
            )
            .map_err(js)
    }

    /// The elements a call can make in the project, for an insert menu
    /// (`host::Host::insertable`).
    #[napi]
    pub fn insertable(&self) -> serde_json::Value {
        self.host.insertable()
    }
}

/// A step's display lists (`host::StepLists`).
#[napi(object, js_name = "StepLists")]
pub struct JsStepLists {
    /// The width of its pages in points.
    pub width: f64,
    /// The height of its pages in points.
    pub height: f64,
    /// Each page's display list in `folio-render`'s wire format.
    pub lists: Vec<Buffer>,
}

/// A font named by a display list.
#[napi(object, js_name = "FontBytes")]
pub struct JsFontBytes {
    /// The font file.
    pub data: Buffer,
    /// The font's index in its file.
    pub index: u32,
}

/// A variant's slides for the live target with a session of its dynamic
/// elements (`host::Deck`).
#[napi(js_name = "Deck")]
pub struct JsDeck {
    pub(crate) deck: host::Deck,
}

#[napi]
impl JsDeck {
    /// How many slides the deck has.
    #[napi(getter)]
    pub fn slide_count(&self) -> u32 {
        u32::try_from(self.deck.slide_count()).unwrap_or(u32::MAX)
    }

    /// Whether the project changed since the deck was opened.
    #[napi(getter)]
    pub fn is_stale(&self) -> bool {
        self.deck.is_stale()
    }

    /// Each slide's steps, title and speaker notes, and the deck sections.
    #[napi]
    pub fn outline(&self) -> Result<serde_json::Value> {
        json(&self.deck.outline().map_err(js)?)
    }

    /// The display lists of a step (slides from 0, steps from 1).
    #[napi]
    pub fn step(&mut self, slide: u32, step: u32) -> Result<JsStepLists> {
        let lists = self.deck.step(index(slide), step).map_err(js)?;
        Ok(JsStepLists {
            width: f64::from(lists.width),
            height: f64::from(lists.height),
            lists: lists.lists.into_iter().map(Buffer::from).collect(),
        })
    }

    /// A PNG of a step, `width` pixels wide: of its first page, or of
    /// `part`, a page of it counted from 0.
    #[napi]
    pub fn thumbnail(
        &mut self,
        slide: u32,
        step: u32,
        width: u32,
        part: Option<u32>,
    ) -> Result<Buffer> {
        self.deck
            .thumbnail(index(slide), step, index(part.unwrap_or(0)), width)
            .map(Buffer::from)
            .map_err(js)
    }

    /// The font a display list names by id, or `null`.
    #[napi]
    pub fn font(&self, id: u32) -> Result<Option<JsFontBytes>> {
        Ok(self
            .deck
            .font(id)
            .map_err(js)?
            .map(|(data, index)| JsFontBytes {
                data: Buffer::from(data),
                index,
            }))
    }

    /// Glyphs of a font the display lists name, rasterised at `size`
    /// pixels, each written `id.sub` (`sub` the quarter-pixel offset, 0 to
    /// 3), as the glyph message `@folio/viewer`'s `GlyphRequest` takes;
    /// `null` where the deck has no such font.
    #[napi]
    pub fn glyphs(&self, font: u32, size: f64, glyphs: Vec<String>) -> Result<Option<Buffer>> {
        glyph_message(&self.deck, font, size, &glyphs)
    }

    /// Moves to a step of a slide, at its first page or at `part`, a page of
    /// it counted from 0; whether it moved.
    #[napi]
    pub fn go_to(&mut self, slide: u32, step: u32, part: Option<u32>) -> bool {
        self.deck.go_to(index(slide), step, part.map(index))
    }

    /// The next place: the next step, or the next page of a slide longer
    /// than its page; whether it moved.
    #[napi]
    pub fn forward(&mut self) -> bool {
        self.deck.forward()
    }

    /// The place before; whether it moved.
    #[napi]
    pub fn back(&mut self) -> bool {
        self.deck.back()
    }

    /// Moves the session clock to a time in microseconds since the session
    /// started.
    #[napi]
    pub fn advance_to(&mut self, micros: f64) {
        // A negative or non-finite time is the start; the clock never goes
        // back in any case.
        let micros = if micros.is_finite() && micros > 0.0 {
            micros as u64
        } else {
            0
        };
        self.deck.advance_to(micros);
    }

    /// Pointer input (`down`, `move`, `up`, `click`) at a point in points.
    #[napi]
    pub fn pointer(&mut self, kind: String, x: f64, y: f64) -> Result<()> {
        self.deck.pointer(&kind, x, y).map_err(js)
    }

    /// A key for the focused element, as `KeyboardEvent.key` names it.
    #[napi]
    pub fn key(&mut self, name: String) -> Result<()> {
        self.deck.key(&name).map_err(js)
    }

    /// Tab, or Shift+Tab with `backwards`.
    #[napi]
    pub fn tab(&mut self, backwards: Option<bool>) {
        self.deck.tab(backwards.unwrap_or(false));
    }

    /// Escape: the focus leaves the focused element.
    #[napi]
    pub fn blur(&mut self) {
        self.deck.blur();
    }

    /// A window says what became of what it shows in an element's box, in a
    /// word of the embed's kind, such as `ended` for a video.
    #[napi]
    pub fn embed_event(&mut self, id: String, word: String) -> Result<()> {
        self.deck.embed_event(&id, &word).map_err(js)
    }

    /// The presenter's start key.
    #[napi]
    pub fn start_key(&mut self) {
        self.deck.start_key();
    }

    /// The presenter's pause key.
    #[napi]
    pub fn pause_key(&mut self) {
        self.deck.pause_key();
    }

    /// Where the session stands and the views of the slide's elements, or
    /// `null` before it starts.
    #[napi]
    pub fn views(&self) -> Result<Option<serde_json::Value>> {
        self.deck.views().as_ref().map(json).transpose()
    }

    /// The slide shown painted at the session's time: its elements'
    /// views, its animations where their timelines stand and its live
    /// regions at their values; `null` where they change nothing on it.
    #[napi]
    pub fn painted(&mut self) -> Result<Option<Buffer>> {
        Ok(self.deck.painted().map_err(js)?.map(Buffer::from))
    }

    /// When a live region of the slide shown holds back a change that is
    /// due, in microseconds of the session's time, or `null`: paint again
    /// then.
    #[napi]
    pub fn regions_due(&self) -> Option<f64> {
        self.deck.regions_due().map(|t| t as f64)
    }

    /// Whether a slide is laid out now, so that `step` and `thumbnail`
    /// answer without laying it out.
    #[napi]
    pub fn is_laid_out(&self, slide: u32) -> bool {
        self.deck.is_laid_out(index(slide))
    }

    /// The animations of the slide shown that move, with where their
    /// timelines stand: `{ id, from, to, duration, run, elapsed, at }`,
    /// times in microseconds.
    #[napi]
    pub fn animations(&self) -> Result<serde_json::Value> {
        json(&self.deck.animations())
    }

    /// The step shown with one of its animations drawn at each time (in
    /// microseconds of its time parameter), each the page's display list.
    #[napi]
    pub fn animation_frames(&mut self, id: String, times: Vec<f64>) -> Result<Vec<Buffer>> {
        let times: Vec<u64> = times
            .into_iter()
            .map(|t| {
                if t.is_finite() && t > 0.0 {
                    t as u64
                } else {
                    0
                }
            })
            .collect();
        Ok(self
            .deck
            .animation_frames(&id, &times)
            .map_err(js)?
            .into_iter()
            .map(Buffer::from)
            .collect())
    }
}

// After `JsProject` and `JsEditor`, whose methods they add: napi-rs reads
// a class before the impl blocks that add to it. An impl block it reads
// first names the class by its Rust name (`JsProject`), and whichever of
// the two registers last at load names the class for JavaScript. So
// `pages`, which declares `JsPages`, comes before `check`, which adds to
// it, in a group of its own that rustfmt does not sort.
mod pages;

mod affordances;
mod check;
mod choose;
mod comments;
mod contributions;
mod deck;
mod definitions;
mod docx_outline;
mod drag;
mod float;
mod ghosts;
mod graphic;
mod labels;
mod math;
mod mirror;
mod notes;
mod outline;
mod portable;
mod served;
mod settings;
mod source_pane;
mod spelling;
mod step_edit;
mod store;
mod style_edit;
mod tables;
mod templates;
mod typing;
