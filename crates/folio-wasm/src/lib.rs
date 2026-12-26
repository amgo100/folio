//! Folio's compiler as WebAssembly, for hosts without Node (#1390, SPEC
//! §12.4, §16.1).
//!
//! The classes here are `folio-node`'s host API ([`folio_node::host`])
//! exported through wasm-bindgen in the shape `@folio/client` describes
//! (`ProjectLike`, `DeckLike` in `packages/client/src/project.ts`): the
//! same methods and getters, with bytes as `Uint8Array`s and structured
//! answers as plain objects. A host runs it in a Web Worker and serves it
//! with `serveWorker` (`packages/client/src/worker.ts`); `@folio/client`'s
//! `openWorker` is the host's end, as for the native addon.
//!
//! The module runs on one thread: shaping and `compileAll` fall back to
//! the calling thread where WebAssembly has none, and the line breaker
//! reads no clock (`tests/wasm/README.md`). There are no system fonts and
//! no font cache: the bundled fonts are compiled in and a project's own
//! come as bytes (`setFonts`). The asynchronous calls of the addon
//! (`compileAsync` and the rest) are not here: in a worker every call is
//! already off the page's thread.

#![deny(unsafe_code)]

use folio_node::host::{self, HostError};
use js_sys::{JSON, Object, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;

fn js(error: HostError) -> JsError {
    JsError::new(&error.0)
}

/// A value as the plain object its JSON reads as.
fn json<T: serde::Serialize>(value: &T) -> Result<JsValue, JsError> {
    let text = serde_json::to_string(value).map_err(|e| JsError::new(&e.to_string()))?;
    JSON::parse(&text).map_err(|_| JsError::new("the answer is not JSON"))
}

/// Sets `key` of `object` to `value`.
fn set(object: &Object, key: &str, value: impl Into<JsValue>) {
    // Setting a property of a plain object made here cannot fail.
    let _ = Reflect::set(object, &JsValue::from_str(key), &value.into());
}

fn optional_string(text: Option<String>) -> JsValue {
    text.map_or(JsValue::NULL, |t| JsValue::from_str(&t))
}

fn bytes(data: &[u8]) -> Uint8Array {
    Uint8Array::from(data)
}

fn index(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// A time in microseconds from JavaScript: a negative or non-finite one
/// is the start.
fn micros(t: f64) -> u64 {
    if t.is_finite() && t > 0.0 {
        t as u64
    } else {
        0
    }
}

/// What one build gave, as `@folio/client`'s `Built`.
fn built(built: host::Built) -> JsValue {
    let object = Object::new();
    set(&object, "variant", optional_string(built.build.variant));
    set(&object, "version", optional_string(built.build.version));
    set(&object, "target", built.build.target);
    set(
        &object,
        "output",
        built.output.map_or(JsValue::NULL, |o| bytes(&o).into()),
    );
    set(&object, "hasErrors", built.has_errors);
    set(&object, "diagnostics", built.diagnostics);
    set(&object, "report", optional_string(built.report));
    // Paths and names, which always serialise.
    if let Ok(files) = json(&built.files) {
        set(&object, "files", files);
    }
    object.into()
}

/// A project held in memory (`folio_node::host::Host`).
#[wasm_bindgen]
pub struct Project {
    host: host::Host,
}

#[wasm_bindgen]
impl Project {
    /// A project from its `folio.toml` and, if it has one, its
    /// `folio.lock`.
    #[wasm_bindgen(constructor)]
    pub fn new(manifest: &str, lockfile: Option<String>) -> Result<Project, JsError> {
        host::Host::new(manifest, lockfile.as_deref())
            .map(|host| Self { host })
            .map_err(js)
    }

    /// The version of the compiler inside the module (SPEC §2.4).
    #[wasm_bindgen(getter, js_name = compilerVersion)]
    pub fn compiler_version(&self) -> String {
        folio::VERSION.to_owned()
    }

    /// The project's compiler pin against the module's compiler:
    /// `{ pinned, compiler, matches, movable }`.
    pub fn pin(&self) -> Result<JsValue, JsError> {
        json(&folio_node::version::pin(self.host.world()))
    }

    /// Replaces the manifest.
    #[wasm_bindgen(js_name = setManifest)]
    pub fn set_manifest(&mut self, text: &str) -> Result<(), JsError> {
        self.host.set_manifest(text).map_err(js)
    }

    /// Builds another content file of the project than the one `folio.toml`
    /// names as `project.entry`, or that one again with `null`.
    #[wasm_bindgen(js_name = setEntry)]
    pub fn set_entry(&mut self, path: Option<String>) -> Result<(), JsError> {
        self.host.set_entry(path.as_deref()).map_err(js)
    }

    /// The content file the builds start from.
    pub fn entry(&self) -> String {
        self.host.entry().to_owned()
    }

    /// Replaces the lockfile, or removes it with `null`.
    #[wasm_bindgen(js_name = setLockfile)]
    pub fn set_lockfile(&mut self, text: Option<String>) -> Result<(), JsError> {
        self.host.set_lockfile(text.as_deref()).map_err(js)
    }

    /// Sets a source file's text.
    #[wasm_bindgen(js_name = setSource)]
    pub fn set_source(&mut self, path: &str, text: &str) -> Result<(), JsError> {
        self.host.set_source(path, text).map_err(js)
    }

    /// Removes a source file; whether there was one.
    #[wasm_bindgen(js_name = removeSource)]
    pub fn remove_source(&mut self, path: &str) -> bool {
        self.host.remove_source(path)
    }

    /// Sets another file's bytes, such as an image's.
    #[wasm_bindgen(js_name = setFile)]
    pub fn set_file(&mut self, path: &str, bytes: Vec<u8>) -> Result<(), JsError> {
        self.host.set_file(path, bytes).map_err(js)
    }

    /// Removes a file; whether there was one.
    #[wasm_bindgen(js_name = removeFile)]
    pub fn remove_file(&mut self, path: &str) -> bool {
        self.host.remove_file(path)
    }

    /// Sets the project's own fonts, in place of those set before: an
    /// array of `{ path, bytes }`.
    #[wasm_bindgen(js_name = setFonts)]
    pub fn set_fonts(&mut self, fonts: Vec<JsValue>) -> Result<(), JsError> {
        let mut read = Vec::with_capacity(fonts.len());
        for font in fonts {
            let path = Reflect::get(&font, &JsValue::from_str("path"))
                .ok()
                .and_then(|p| p.as_string())
                .ok_or_else(|| JsError::new("a font needs a `path` string"))?;
            let data = Reflect::get(&font, &JsValue::from_str("bytes"))
                .ok()
                .filter(|b| b.is_instance_of::<Uint8Array>())
                .ok_or_else(|| JsError::new("a font needs its `bytes` as a Uint8Array"))?;
            read.push((path, Uint8Array::new(&data).to_vec()));
        }
        self.host.set_fonts(read);
        Ok(())
    }

    /// The paths of the project's sources.
    pub fn sources(&self) -> Vec<String> {
        self.host.sources()
    }

    /// Every build the manifest declares: `{ variant, version, target }`.
    pub fn builds(&self) -> Result<JsValue, JsError> {
        json(&self.host.builds())
    }

    /// Compiles one build in memory: `{ variant, version, target, output,
    /// hasErrors, diagnostics, report }`.
    pub fn compile(
        &self,
        target: &str,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<JsValue, JsError> {
        self.host
            .compile(variant.as_deref(), target, version.as_deref())
            .map(built)
            .map_err(js)
    }

    /// Compiles every build the manifest declares, one after another.
    #[wasm_bindgen(js_name = compileAll)]
    pub fn compile_all(&self) -> Result<Vec<JsValue>, JsError> {
        self.host
            .compile_all()
            .map(|all| all.into_iter().map(built).collect())
            .map_err(js)
    }

    /// The manifest of a variant's deck in a target's build, or `null`
    /// when nothing in it starts a slide.
    #[wasm_bindgen(js_name = deckManifest)]
    pub fn deck_manifest(&self, target: &str, variant: Option<String>) -> Result<JsValue, JsError> {
        match self
            .host
            .deck_manifest(target, variant.as_deref())
            .map_err(js)?
        {
            Some(text) => JSON::parse(&text).map_err(|_| JsError::new("the manifest is not JSON")),
            None => Ok(JsValue::NULL),
        }
    }

    /// What may be written at byte `byte` of the source at `path`:
    /// `{ range, items }`, or `null`.
    pub fn complete(&self, path: &str, byte: u32) -> Result<JsValue, JsError> {
        json(&self.host.complete(path, byte as usize))
    }

    /// What hovering byte `byte` of the source at `path` shows: `{ range,
    /// text }`, or `null`.
    pub fn hover(&self, path: &str, byte: u32) -> Result<JsValue, JsError> {
        json(&self.host.hover(path, byte as usize))
    }

    /// The element of a build at byte `byte` of the source at `path`, for
    /// an inspector, or `null`.
    pub fn inspect(
        &self,
        target: &str,
        variant: Option<String>,
        path: &str,
        byte: u32,
        end: Option<u32>,
    ) -> Result<JsValue, JsError> {
        let found = self
            .host
            .inspect(
                target,
                variant.as_deref(),
                path,
                byte as usize,
                end.map(|e| e as usize),
            )
            .map_err(js)?;
        json(&found)
    }

    /// The computed style of the element of a build at byte `byte` of the
    /// source at `path`, or `null`.
    pub fn styles(
        &self,
        target: &str,
        variant: Option<String>,
        path: &str,
        byte: u32,
        end: Option<u32>,
    ) -> Result<JsValue, JsError> {
        let found = self
            .host
            .styles(
                target,
                variant.as_deref(),
                path,
                byte as usize,
                end.map(|e| e as usize),
            )
            .map_err(js)?;
        json(&found)
    }

    /// The elements a call can make in the project, for an insert menu.
    pub fn insertable(&self) -> Result<JsValue, JsError> {
        json(&self.host.insertable())
    }

    /// The form an inspector shows for the element of a build at byte
    /// `byte` of the source at `path`, its words in language `lang`, or
    /// `null`, as the addon's `Project.inspectorForm` answers.
    #[wasm_bindgen(js_name = inspectorForm)]
    pub fn inspector_form(
        &self,
        target: &str,
        variant: Option<String>,
        path: &str,
        byte: u32,
        end: Option<u32>,
        lang: Option<String>,
    ) -> Result<JsValue, JsError> {
        let found = self
            .host
            .inspector_form(
                target,
                variant.as_deref(),
                path,
                byte as usize,
                end.map(|e| e as usize),
                lang.as_deref(),
            )
            .map_err(js)?;
        json(&found)
    }

    /// What the insert menu offers in language `lang`, as the addon's
    /// `Project.insertMenu` answers.
    #[wasm_bindgen(js_name = insertMenu)]
    pub fn insert_menu(&self, lang: Option<String>) -> Result<JsValue, JsError> {
        json(&self.host.insert_menu(lang.as_deref()))
    }

    /// Where what is written at byte `byte` of the source at `path` is
    /// defined, as the addon's `Project.definition` answers.
    pub fn definition(&self, path: &str, byte: u32) -> Result<JsValue, JsError> {
        json(&self.host.definition(path, byte as usize))
    }

    /// The edits that rename the label written at byte `byte` of the
    /// source at `path` to `to`, as the addon's `Project.rename` answers.
    pub fn rename(&self, path: &str, byte: u32, to: &str) -> Result<JsValue, JsError> {
        json(&self.host.rename(path, byte as usize, to).map_err(js)?)
    }

    /// Each slide of a build with its steps and step controls, or `null`,
    /// as the addon's `Project.deckSteps` answers.
    #[wasm_bindgen(js_name = deckSteps)]
    pub fn deck_steps(&self, target: &str, variant: Option<String>) -> Result<JsValue, JsError> {
        json(
            &self
                .host
                .deck_steps(target, variant.as_deref())
                .map_err(js)?,
        )
    }

    /// The change that moves a step control to start at step `to`, as the
    /// addon's `Project.moveStep` answers.
    #[wasm_bindgen(js_name = moveStep)]
    pub fn move_step(
        &self,
        target: &str,
        variant: Option<String>,
        path: &str,
        byte: u32,
        end: Option<u32>,
        to: u32,
    ) -> Result<JsValue, JsError> {
        let found = self
            .host
            .move_step(
                target,
                variant.as_deref(),
                path,
                byte as usize,
                end.map(|e| e as usize),
                to,
            )
            .map_err(js)?;
        json(&found)
    }

    /// The change that writes a step control's steps, as the addon's
    /// `Project.setSteps` answers.
    #[wasm_bindgen(js_name = setSteps)]
    pub fn set_steps(
        &self,
        target: &str,
        variant: Option<String>,
        path: &str,
        byte: u32,
        end: Option<u32>,
        steps: &str,
    ) -> Result<JsValue, JsError> {
        let found = self
            .host
            .set_steps(
                target,
                variant.as_deref(),
                path,
                byte as usize,
                end.map(|e| e as usize),
                steps,
            )
            .map_err(js)?;
        json(&found)
    }

    /// A live region's samples, as the addon's `Project.liveSamples`
    /// answers.
    #[wasm_bindgen(js_name = liveSamples)]
    pub fn live_samples(
        &self,
        target: &str,
        variant: Option<String>,
        path: &str,
        byte: u32,
        end: Option<u32>,
    ) -> Result<JsValue, JsError> {
        let found = self
            .host
            .live_samples(
                target,
                variant.as_deref(),
                path,
                byte as usize,
                end.map(|e| e as usize),
            )
            .map_err(js)?;
        json(&found)
    }

    /// The change that writes a live region's samples, given as an array
    /// of arrays of `[name, value]` pairs, as the addon's
    /// `Project.setSamples` takes and answers them.
    #[wasm_bindgen(js_name = setSamples)]
    pub fn set_samples(
        &self,
        target: &str,
        variant: Option<String>,
        path: &str,
        byte: u32,
        end: Option<u32>,
        samples: JsValue,
    ) -> Result<JsValue, JsError> {
        // The array itself, as the addon takes it, read through its JSON.
        let text = JSON::stringify(&samples)
            .ok()
            .and_then(|t| t.as_string())
            .ok_or_else(|| JsError::new("samples are an array of arrays of [name, value] pairs"))?;
        let samples: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| JsError::new(&e.to_string()))?;
        let found = self
            .host
            .set_samples(
                target,
                variant.as_deref(),
                path,
                byte as usize,
                end.map(|e| e as usize),
                &samples,
            )
            .map_err(js)?;
        json(&found)
    }

    /// What a page of a build shows at `x`, `y` (points), with where *Edit
    /// source* jumps, or `null`, as the addon's `Project.sourceAt` answers.
    #[wasm_bindgen(js_name = sourceAt)]
    pub fn source_at(
        &self,
        target: &str,
        variant: Option<String>,
        version: Option<String>,
        page: u32,
        x: f64,
        y: f64,
    ) -> Result<JsValue, JsError> {
        let found = self
            .host
            .source_at(
                target,
                variant.as_deref(),
                version.as_deref(),
                page as usize,
                x,
                y,
            )
            .map_err(js)?;
        json(&found)
    }

    /// A build's diagnostics without writing its output: `{ hasErrors,
    /// diagnostics }`, the diagnostics a JSON array as `folio check` shows
    /// them, as the addon's `Project.check` answers.
    pub fn check(
        &self,
        target: &str,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<JsValue, JsError> {
        let checked = self
            .host
            .check(target, variant.as_deref(), version.as_deref())
            .map_err(js)?;
        json(&serde_json::json!({
            "hasErrors": checked.has_errors,
            "diagnostics": checked.diagnostics,
        }))
    }

    /// The misspelled words of a build's text, as the addon's
    /// `Project.spelling` answers: `[{ path, start, end, word, lang }]`,
    /// checked with the dictionaries `loadDictionary` loaded (D-1587-1).
    pub fn spelling(
        &self,
        target: &str,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<JsValue, JsError> {
        let found = self
            .host
            .spelling(target, variant.as_deref(), version.as_deref())
            .map_err(js)?;
        let found: Vec<_> = found
            .into_iter()
            .map(|m| {
                serde_json::json!({
                    "path": m.path,
                    "start": m.bytes.start,
                    "end": m.bytes.end,
                    "word": m.word,
                    "lang": m.lang,
                })
            })
            .collect();
        json(&found)
    }

    /// The suggestions for a word in a language, best first, as the
    /// addon's `Project.suggest` answers.
    pub fn suggest(&self, lang: &str, word: &str) -> Vec<String> {
        folio_node::spelling::suggest(lang, word)
    }

    /// The deck of a variant for the live target, or `null` when nothing
    /// in it starts a slide.
    pub fn deck(&mut self, variant: Option<String>) -> Result<Option<Deck>, JsError> {
        self.host
            .deck(variant.as_deref())
            .map(|deck| deck.map(|deck| Deck { deck }))
            .map_err(js)
    }

    /// Opens a deck again at the project as it stands, keeping its
    /// session.
    pub fn reopen(&mut self, deck: &mut Deck) -> Result<(), JsError> {
        self.host.reopen(&mut deck.deck).map_err(js)
    }
}

/// A variant's slides for the live target with a session of its dynamic
/// elements (`folio_node::host::Deck`).
#[wasm_bindgen]
pub struct Deck {
    deck: host::Deck,
}

#[wasm_bindgen]
impl Deck {
    /// How many slides the deck has.
    #[wasm_bindgen(getter, js_name = slideCount)]
    pub fn slide_count(&self) -> u32 {
        u32::try_from(self.deck.slide_count()).unwrap_or(u32::MAX)
    }

    /// Whether the project changed since the deck was opened.
    #[wasm_bindgen(getter, js_name = isStale)]
    pub fn is_stale(&self) -> bool {
        self.deck.is_stale()
    }

    /// Each slide's steps, title and speaker notes, and the deck sections.
    pub fn outline(&self) -> Result<JsValue, JsError> {
        json(&self.deck.outline().map_err(js)?)
    }

    /// The display lists of a step (slides from 0, steps from 1):
    /// `{ width, height, lists }`.
    pub fn step(&mut self, slide: u32, step: u32) -> Result<JsValue, JsError> {
        let lists = self.deck.step(index(slide), step).map_err(js)?;
        let object = Object::new();
        set(&object, "width", f64::from(lists.width));
        set(&object, "height", f64::from(lists.height));
        let array = js_sys::Array::new();
        for list in &lists.lists {
            array.push(&bytes(list));
        }
        set(&object, "lists", array);
        Ok(object.into())
    }

    /// A PNG of a step, `width` pixels wide: of its first page, or of
    /// `part`, a page of it counted from 0.
    pub fn thumbnail(
        &mut self,
        slide: u32,
        step: u32,
        width: u32,
        part: Option<u32>,
    ) -> Result<Vec<u8>, JsError> {
        self.deck
            .thumbnail(index(slide), step, index(part.unwrap_or(0)), width)
            .map_err(js)
    }

    /// The font a display list names by id, `{ data, index }`, or `null`.
    pub fn font(&self, id: u32) -> Result<JsValue, JsError> {
        Ok(match self.deck.font(id).map_err(js)? {
            Some((data, index)) => {
                let object = Object::new();
                set(&object, "data", bytes(&data));
                set(&object, "index", index);
                object.into()
            }
            None => JsValue::NULL,
        })
    }

    /// Glyphs of a font the display lists name, rasterised at `size`
    /// pixels, each written `id.sub`, as `@folio/viewer`'s glyph message;
    /// `null` where the deck has no such font.
    pub fn glyphs(&self, font: u32, size: f64, glyphs: Vec<String>) -> Result<JsValue, JsError> {
        let wanted = glyphs
            .iter()
            .map(|g| folio_node::glyphs::parse_glyph(g))
            .collect::<host::HostResult<Vec<_>>>()
            .map_err(js)?;
        Ok(self
            .deck
            .glyphs(font, size as f32, &wanted)
            .map_err(js)?
            .map_or(JsValue::NULL, |m| bytes(&m).into()))
    }

    /// Moves to a step of a slide, at its first page or at `part`, a page of
    /// it counted from 0; whether it moved.
    #[wasm_bindgen(js_name = goTo)]
    pub fn go_to(&mut self, slide: u32, step: u32, part: Option<u32>) -> bool {
        self.deck.go_to(index(slide), step, part.map(index))
    }

    /// Moves to the first step of the slide a label names; fails for a
    /// label on no slide.
    #[wasm_bindgen(js_name = goToLabel)]
    pub fn go_to_label(&mut self, label: &str) -> Result<bool, JsError> {
        self.deck.go_to_label(label).map_err(js)
    }

    /// The next place: the next step, or the next page of a slide longer
    /// than its page; whether it moved.
    pub fn forward(&mut self) -> bool {
        self.deck.forward()
    }

    /// The place before; whether it moved.
    pub fn back(&mut self) -> bool {
        self.deck.back()
    }

    /// Moves the session clock to a time in microseconds since the session
    /// started.
    #[wasm_bindgen(js_name = advanceTo)]
    pub fn advance_to(&mut self, micros_since_start: f64) {
        self.deck.advance_to(micros(micros_since_start));
    }

    /// Pointer input (`down`, `move`, `up`, `click`) at a point in points.
    pub fn pointer(&mut self, kind: &str, x: f64, y: f64) -> Result<(), JsError> {
        self.deck.pointer(kind, x, y).map_err(js)
    }

    /// A key for the focused element, as `KeyboardEvent.key` names it.
    pub fn key(&mut self, name: &str) -> Result<(), JsError> {
        self.deck.key(name).map_err(js)
    }

    /// Tab, or Shift+Tab with `backwards`.
    pub fn tab(&mut self, backwards: Option<bool>) {
        self.deck.tab(backwards.unwrap_or(false));
    }

    /// Escape: the focus leaves the focused element.
    pub fn blur(&mut self) {
        self.deck.blur();
    }

    /// The presenter's start key.
    #[wasm_bindgen(js_name = startKey)]
    pub fn start_key(&mut self) {
        self.deck.start_key();
    }

    /// The presenter's pause key.
    #[wasm_bindgen(js_name = pauseKey)]
    pub fn pause_key(&mut self) {
        self.deck.pause_key();
    }

    /// Where the session stands and the views of the slide's elements, or
    /// `null` before it starts.
    pub fn views(&self) -> Result<JsValue, JsError> {
        self.deck.views().as_ref().map_or(Ok(JsValue::NULL), json)
    }

    /// The slide shown painted at the session's time, or `null` where its
    /// dynamic parts change nothing on it.
    pub fn painted(&mut self) -> Result<JsValue, JsError> {
        Ok(self
            .deck
            .painted()
            .map_err(js)?
            .map_or(JsValue::NULL, |p| bytes(&p).into()))
    }

    /// When a live region of the slide shown holds back a change that is
    /// due, in microseconds of the session's time, or `null`.
    #[wasm_bindgen(js_name = regionsDue)]
    pub fn regions_due(&self) -> Option<f64> {
        self.deck.regions_due().map(|t| t as f64)
    }

    /// Whether a slide is laid out now.
    #[wasm_bindgen(js_name = isLaidOut)]
    pub fn is_laid_out(&self, slide: u32) -> bool {
        self.deck.is_laid_out(index(slide))
    }

    /// The animations of the slide shown that move, with where their
    /// timelines stand.
    pub fn animations(&self) -> Result<JsValue, JsError> {
        json(&self.deck.animations())
    }

    /// The step shown with one of its animations drawn at each time (in
    /// microseconds of its time parameter), each the page's display list.
    #[wasm_bindgen(js_name = animationFrames)]
    pub fn animation_frames(&mut self, id: &str, times: Vec<f64>) -> Result<Vec<JsValue>, JsError> {
        let times: Vec<u64> = times.into_iter().map(micros).collect();
        Ok(self
            .deck
            .animation_frames(id, &times)
            .map_err(js)?
            .iter()
            .map(|f| bytes(f).into())
            .collect())
    }
}

/// Loads the dictionary of a language (a BCP 47 tag such as `en-GB`) for
/// every project of the module, from its affix file and its word list,
/// plain or compressed with zlib, as the addon's `loadDictionary` does
/// (D-1587-1): the module carries no dictionaries, and a host fetches those
/// it wants.
#[wasm_bindgen(js_name = loadDictionary)]
pub fn load_dictionary(name: &str, aff: &[u8], dic: &[u8]) -> Result<(), JsError> {
    folio_node::spelling::load_dictionary(name, aff, dic).map_err(js)
}

/// The names of the dictionaries loaded, in order.
#[wasm_bindgen]
pub fn dictionaries() -> Vec<String> {
    folio_node::spelling::dictionaries()
}
