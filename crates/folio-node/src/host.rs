//! The host API in safe Rust: what the Node bindings (`bindings` module)
//! expose, usable and tested without Node (SPEC §12.4).
//!
//! A [`Host`] holds one project in memory: its manifest, lockfile,
//! sources, files and fonts, which the host application sets and changes
//! as it likes, with no folder on disk. Each build compiles in memory and
//! answers with its output's bytes and its diagnostics as a JSON array,
//! each as `docs/diagnostics-json.md` writes one. A [`Deck`] is a variant's
//! slides for the live target at the host's revision when it was made:
//! each step's display lists in the wire format of `folio-render`, a PNG
//! of any step at a given width, the deck's outline, and a session of its
//! dynamic elements that takes the host's events.
//!
//! A deck holds a handle on the project's database only until the project
//! changes: every edit through the [`Host`] first takes the handles of the
//! decks it made, since an edit waits for every other handle to go
//! (`World`'s documentation). A deck made before an edit keeps its
//! session and the step layouts it holds, and answers anything that needs
//! the project again (its outline, thumbnails, fonts and painted pages)
//! with an error that asks for the deck to be opened again.

use std::sync::{Arc, Mutex, Weak};

use folio::live::{Animations, Dynamics, LiveSlide, Outline, Presentation};
use folio::{
    Abs, BuildKey, Diagnostic, FontFile, FontOrigin, Name, Point, Target, World, WorldBuilder,
};
use folio_component::{Key, PointerKind, SessionTime, Value, View};
use folio_render::DisplayList;
use folio_runtime::{ElementId, Session};
use serde::Serialize;

/// A host error: a message for the host application.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct HostError(pub String);

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HostError {}

/// What a host call answers.
pub type HostResult<T> = Result<T, HostError>;

fn error(message: impl Into<String>) -> HostError {
    HostError(message.into())
}

/// The error of a compilation an edit cancelled. The host's calls run one
/// at a time, so it is seen only when the host edits from another thread.
fn cancelled() -> HostError {
    error("the compilation was cancelled by an edit")
}

/// A name as Folio writes variants and versions, checked.
fn name(text: &str, what: &str) -> HostResult<Name> {
    Name::new(text).ok_or_else(|| error(format!("`{text}` is not a valid {what} name")))
}

fn optional_name(text: Option<&str>, what: &str) -> HostResult<Option<Name>> {
    text.map(|text| name(text, what)).transpose()
}

/// A target as the manifest writes it: `pdf`, `docx`, `pptx` or `live`.
pub fn target(text: &str) -> HostResult<Target> {
    Target::from_name(text)
        .ok_or_else(|| error(format!("`{text}` is not a target: pdf, docx, pptx or live")))
}

/// A project held in memory, compiled on request.
///
/// The world is long-lived ([`WorldBuilder::long_lived`]): a bug in the
/// compiler is an `internal-error` diagnostic, not the end of the host's
/// process, and the build answers with its last output.
#[derive(Debug)]
pub struct Host {
    world: World,
    /// The world handles of the decks this host made, taken back before
    /// each edit.
    decks: Vec<Weak<Mutex<Option<World>>>>,
}

/// One build of a project: its variant, version and target.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct BuildInfo {
    /// The variant, or `None` for a project without variants.
    pub variant: Option<String>,
    /// The version of a shuffled paper, or `None`.
    pub version: Option<String>,
    /// The target: `pdf`, `docx`, `pptx` or `live`.
    pub target: &'static str,
}

impl From<&BuildKey> for BuildInfo {
    fn from(key: &BuildKey) -> Self {
        Self {
            variant: key.variant.as_ref().map(|n| n.to_string()),
            version: key.version.as_ref().map(|n| n.to_string()),
            target: key.target.as_str(),
        }
    }
}

/// What a build gave.
#[derive(Debug, Clone)]
pub struct Built {
    /// The build.
    pub build: BuildInfo,
    /// The file its target writes, in memory; `None` for the live target
    /// and where nothing could be produced.
    pub output: Option<Vec<u8>>,
    /// Whether any diagnostic is an error.
    pub has_errors: bool,
    /// Its diagnostics as a JSON array, each as `docs/diagnostics-json.md`
    /// writes one.
    pub diagnostics: String,
}

impl Host {
    /// A project from the text of its `folio.toml` and, if it has one, its
    /// `folio.lock`, with the first-party components and the bundled
    /// fonts. Fails with every error in either file, one per line.
    pub fn new(manifest: &str, lockfile: Option<&str>) -> HostResult<Self> {
        let world = WorldBuilder::default()
            .long_lived(true)
            .build(manifest, lockfile)
            .map_err(project_errors)?;
        Ok(Self {
            world,
            decks: Vec::new(),
        })
    }

    /// A host on a world built elsewhere, such as from a store
    /// ([`crate::store`]).
    pub(crate) fn from_world(world: World) -> Self {
        Self {
            world,
            decks: Vec::new(),
        }
    }

    /// The world, to change: the decks made before are released first.
    pub(crate) fn world_mut(&mut self) -> &mut World {
        self.release_decks();
        &mut self.world
    }

    /// Takes the world handles of the decks made before an edit, which
    /// would otherwise wait for them for ever, and forgets the decks.
    fn release_decks(&mut self) {
        for deck in self.decks.drain(..) {
            if let Some(deck) = deck.upgrade() {
                deck.lock().unwrap_or_else(|e| e.into_inner()).take();
            }
        }
    }

    /// The world, for embedders in Rust.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Replaces the manifest. Fails with its errors, keeping the old one.
    pub fn set_manifest(&mut self, text: &str) -> HostResult<()> {
        self.release_decks();
        self.world.set_manifest(text).map_err(project_errors)
    }

    /// Replaces the lockfile, or removes it with `None`.
    pub fn set_lockfile(&mut self, text: Option<&str>) -> HostResult<()> {
        self.release_decks();
        self.world.set_lockfile(text).map_err(project_errors)
    }

    /// Sets the text of a source file (`.fol` or `.fsty`) at a path in the
    /// project, such as `main.fol`.
    pub fn set_source(&mut self, path: &str, text: &str) -> HostResult<()> {
        self.release_decks();
        self.world
            .set_source(path, text)
            .map(drop)
            .map_err(|e| error(e.to_string()))
    }

    /// Removes a source file; whether there was one.
    pub fn remove_source(&mut self, path: &str) -> bool {
        self.release_decks();
        self.world.remove_source(path)
    }

    /// Sets the bytes of another file of the project, such as an image or
    /// a data file.
    pub fn set_file(&mut self, path: &str, bytes: Vec<u8>) -> HostResult<()> {
        self.release_decks();
        self.world
            .set_file(path, bytes)
            .map_err(|e| error(e.to_string()))
    }

    /// Removes a file; whether there was one.
    pub fn remove_file(&mut self, path: &str) -> bool {
        self.release_decks();
        self.world.remove_file(path)
    }

    /// Sets the project's own fonts, each by its path in the project (as
    /// `fonts/Serif-Regular.otf`) and its bytes, in place of those set
    /// before. The bundled fonts stay.
    pub fn set_fonts(&mut self, fonts: Vec<(String, Vec<u8>)>) {
        self.release_decks();
        self.world.set_fonts(
            fonts
                .into_iter()
                .map(|(path, bytes)| FontFile::new(FontOrigin::Project(path.into()), bytes)),
        );
    }

    /// The paths of the project's sources, in the world's order.
    pub fn sources(&self) -> Vec<String> {
        self.world.source_paths().map(|p| p.to_string()).collect()
    }

    /// Every build the manifest declares, in every version.
    pub fn builds(&self) -> Vec<BuildInfo> {
        self.world
            .versioned_builds()
            .iter()
            .map(BuildInfo::from)
            .collect()
    }

    /// Compiles one build in memory.
    pub fn compile(
        &self,
        variant: Option<&str>,
        target_name: &str,
        version: Option<&str>,
    ) -> HostResult<Built> {
        let key = BuildKey {
            variant: optional_name(variant, "variant")?,
            version: optional_name(version, "version")?,
            target: target(target_name)?,
        };
        let compiled = folio::compile_versioned(
            &self.world,
            key.target,
            key.variant.as_ref(),
            key.version.as_ref(),
        )
        .map_err(|_| cancelled())?;
        Ok(self.built(
            &key,
            compiled.output.map(|b| b.to_vec()),
            &compiled.diagnostics,
        ))
    }

    /// Compiles every build the manifest declares, in every version, in
    /// parallel, in the order of [`Host::builds`].
    pub fn compile_all(&self) -> HostResult<Vec<Built>> {
        let keys = self.world.versioned_builds();
        folio::compile_versioned_builds(&self.world, keys)
            .into_iter()
            .map(|out| {
                let compiled = out.result.map_err(|_| cancelled())?;
                Ok(self.built(
                    &out.build,
                    compiled.output.map(|b| b.to_vec()),
                    &compiled.diagnostics,
                ))
            })
            .collect()
    }

    fn built(&self, key: &BuildKey, output: Option<Vec<u8>>, diagnostics: &[Diagnostic]) -> Built {
        Built {
            build: BuildInfo::from(key),
            output,
            has_errors: diagnostics.iter().any(Diagnostic::is_error),
            diagnostics: folio::diag::to_json(
                &self.world,
                &crate::version::with_pin_warning(&self.world, diagnostics),
            ),
        }
    }

    /// The deck of a variant for the live target, at the project as it
    /// stands; `None` when nothing in it starts a slide. After an edit,
    /// open the deck again: the page cache serves the slides the edit left
    /// as they were.
    pub fn deck(&mut self, variant: Option<&str>) -> HostResult<Option<Deck>> {
        let variant = optional_name(variant, "variant")?;
        let deck = Deck::new(self.world.clone(), variant)?;
        if let Some(deck) = &deck {
            self.decks.retain(|d| d.strong_count() > 0);
            self.decks.push(Arc::downgrade(&deck.world));
        }
        Ok(deck)
    }
}

fn project_errors(errors: Vec<folio::ProjectError>) -> HostError {
    let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
    error(lines.join("\n"))
}

fn failed(failed: folio::Failed) -> HostError {
    error(failed.to_string())
}

/// A slide of a deck as [`Deck::outline`] gives it.
#[derive(Debug, Clone, Serialize)]
pub struct SlideInfo {
    /// How many steps it has, at least 1.
    pub steps: u32,
    /// Its title's text, if it has one.
    pub title: Option<String>,
    /// Its speaker notes, a paragraph each.
    pub notes: Vec<String>,
}

/// A deck section as [`Deck::outline`] gives it.
#[derive(Debug, Clone, Serialize)]
pub struct SectionInfo {
    /// Its heading's text.
    pub title: String,
    /// Its heading's level.
    pub level: i64,
    /// Its first slide, counted from 0.
    pub first: usize,
}

/// What [`Deck::outline`] answers.
#[derive(Debug, Clone, Serialize)]
pub struct DeckOutline {
    /// The slides, in order.
    pub slides: Vec<SlideInfo>,
    /// The deck sections, in order.
    pub sections: Vec<SectionInfo>,
}

/// A step of a slide laid out: one display list per page in the wire
/// format of `folio_render::wire`, usually one.
#[derive(Debug, Clone)]
pub struct StepLists {
    /// The width of its pages in points.
    pub width: f32,
    /// The height of its pages in points.
    pub height: f32,
    /// The encoded display list of each page.
    pub lists: Vec<Vec<u8>>,
}

/// An element of the slide shown, as [`Deck::views`] gives it.
#[derive(Debug, Clone, Serialize)]
pub struct ElementView {
    /// Its number, as a string: numbers past 2^53 do not survive
    /// JavaScript's.
    pub id: String,
    /// Its label in the source, if it has one.
    pub label: Option<String>,
    /// Its reserved box on the slide in points: x, y, width, height.
    pub rect: [f64; 4],
    /// Whether the step shown hides it.
    pub hidden: bool,
    /// Whether it has the focus.
    pub focused: bool,
    /// The states it is in.
    pub states: Vec<String>,
    /// Its published values, by name, as JSON values: numbers, booleans,
    /// strings, and durations in seconds.
    pub values: serde_json::Map<String, serde_json::Value>,
}

/// The views of the slide shown ([`Deck::views`]).
#[derive(Debug, Clone, Serialize)]
pub struct Views {
    /// The slide shown, counted from 0.
    pub slide: usize,
    /// Its step, counted from 1.
    pub step: u32,
    /// The session's time in microseconds.
    pub now: u64,
    /// Its dynamic elements, in document order.
    pub elements: Vec<ElementView>,
}

/// A variant's slides for the live target, made at one revision of a
/// [`Host`]'s project, with a session of its dynamic elements (SPEC
/// §10.5, §11.4). The session starts at the deck's first step.
#[derive(Debug)]
pub struct Deck {
    /// The project at the revision the deck was made in, until the host
    /// changes it.
    world: Arc<Mutex<Option<World>>>,
    presentation: Presentation,
    dynamics: Dynamics,
    session: Session,
}

impl Deck {
    fn new(world: World, variant: Option<Name>) -> HostResult<Option<Self>> {
        let Some(mut presentation) = Presentation::new(&world, variant.as_ref()).map_err(failed)?
        else {
            return Ok(None);
        };
        // Every slide is laid out once, which `Dynamics` needs to place
        // the elements, and which the host's thumbnails read.
        presentation.prepare_all(&world).map_err(failed)?;
        let dynamics = Dynamics::new(&world, variant.as_ref(), |i| {
            Ok(presentation.slide(i).cloned())
        })
        .map_err(failed)?;
        let animations = Animations::new(&world, variant.as_ref(), &dynamics, |i| {
            Ok(presentation.slide(i).cloned())
        })
        .map_err(failed)?;
        let mut session = dynamics.session();
        // The timelines of `#animate`, so that their start conditions and
        // the presenter's keys reach them.
        session.set_timelines(animations.timelines());
        session.start();
        Ok(Some(Self {
            world: Arc::new(Mutex::new(Some(world))),
            presentation,
            dynamics,
            session,
        }))
    }

    /// Runs `f` on the deck's world, or fails when the project changed
    /// since the deck was made.
    pub(crate) fn with_world<T>(&self, f: impl FnOnce(&World) -> HostResult<T>) -> HostResult<T> {
        let world = self.world.lock().unwrap_or_else(|e| e.into_inner());
        match &*world {
            Some(world) => f(world),
            None => Err(error(
                "the project changed since the deck was opened: open the deck again",
            )),
        }
    }

    /// Whether the project changed since the deck was made, so that what
    /// needs the project fails until the deck is opened again.
    pub fn is_stale(&self) -> bool {
        self.world
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
    }

    /// How many slides the deck has.
    pub fn slide_count(&self) -> usize {
        self.presentation.slides().slides.len()
    }

    /// Each slide's steps, title and speaker notes, and the deck sections.
    pub fn outline(&self) -> HostResult<DeckOutline> {
        let Outline { slides, sections } =
            self.with_world(|world| self.presentation.outline(world).map_err(failed))?;
        let steps = |i: usize| {
            self.presentation
                .slides()
                .slides
                .get(i)
                .map_or(1, |s| s.steps.max(1))
        };
        Ok(DeckOutline {
            slides: slides
                .into_iter()
                .enumerate()
                .map(|(i, s)| SlideInfo {
                    steps: steps(i),
                    title: s.title,
                    notes: s.notes,
                })
                .collect(),
            sections: sections
                .into_iter()
                .map(|s| SectionInfo {
                    title: s.title,
                    level: s.level,
                    first: s.first,
                })
                .collect(),
        })
    }

    fn laid(&self, slide: usize) -> HostResult<&Arc<LiveSlide>> {
        self.presentation.slide(slide).ok_or_else(|| {
            error(format!(
                "the deck has no slide {slide} that can be laid out"
            ))
        })
    }

    fn check_step(&self, slide: &LiveSlide, step: u32) -> HostResult<()> {
        if step == 0 || step > slide.step_count() {
            return Err(error(format!(
                "slide {} has steps 1 to {}, not {step}",
                slide.index,
                slide.step_count()
            )));
        }
        Ok(())
    }

    /// The display lists of a step of a slide (slides counted from 0,
    /// steps from 1), as the live target lays it out.
    pub fn step(&self, slide: usize, step: u32) -> HostResult<StepLists> {
        let laid = self.laid(slide)?;
        self.check_step(laid, step)?;
        let layout = laid.at(step);
        let (width, height) = layout
            .lists
            .first()
            .map_or((0.0, 0.0), |l| (l.width, l.height));
        Ok(StepLists {
            width,
            height,
            lists: layout
                .lists
                .iter()
                .map(|l| folio_render::wire::encode(l))
                .collect(),
        })
    }

    /// A PNG of the first page of a step, `width` pixels wide (at most
    /// [`MAX_THUMBNAIL`]), on white: a thumbnail of the step as the live
    /// target lays it out.
    pub fn thumbnail(&self, slide: usize, step: u32, width: u32) -> HostResult<Vec<u8>> {
        let laid = self.laid(slide)?;
        self.check_step(laid, step)?;
        let list = laid
            .at(step)
            .lists
            .first()
            .ok_or_else(|| error("the step has no page"))?;
        self.png(list, width)
    }

    fn png(&self, list: &DisplayList, width: u32) -> HostResult<Vec<u8>> {
        if width == 0 || width > MAX_THUMBNAIL || list.width <= 0.0 {
            return Err(error(format!(
                "a thumbnail is 1 to {MAX_THUMBNAIL} pixels wide, not {width}"
            )));
        }
        let (fonts, svg) = self.with_world(|world| {
            let fonts = folio::fonts(world).map_err(failed)?;
            let svg = folio::svg_fonts(world, Target::Live, self.presentation.variant())
                .map_err(failed)?;
            Ok((fonts, svg))
        })?;
        let table = FontTable::new(&fonts, svg);
        let options = folio_render::Options {
            scale: width as f32 / list.width,
            // The default background: white.
            ..folio_render::Options::default()
        };
        let mut outlines = folio_render::Outlines::new();
        folio_render::render(list, &table, &mut outlines, &options)
            .and_then(|image| image.png())
            .map_err(|e| error(e.to_string()))
    }

    /// The bytes of the font a display list names by id, with its index in
    /// its file, so that a host can draw glyph runs itself.
    pub fn font(&self, id: u32) -> HostResult<Option<(Vec<u8>, u32)>> {
        let fonts = self.with_world(|world| folio::fonts(world).map_err(failed))?;
        let Some(face) = usize::try_from(id).ok().and_then(|i| fonts.faces().get(i)) else {
            return Ok(None);
        };
        Ok(face.font().map(|font| (font.data().to_vec(), font.index())))
    }

    // ---- What `crate::present` reads ----

    /// The session of the deck's dynamic elements.
    pub(crate) fn session(&self) -> &Session {
        &self.session
    }

    /// The deck's variant.
    pub(crate) fn variant(&self) -> Option<&Name> {
        self.presentation.variant()
    }

    /// How many steps a slide has, at least 1; `None` past the last.
    pub(crate) fn steps_of(&self, slide: usize) -> Option<u32> {
        self.presentation
            .slides()
            .slides
            .get(slide)
            .map(|s| s.steps.max(1))
    }

    /// The size of a slide's pages in points.
    pub(crate) fn slide_size(&self, slide: usize) -> Option<(f32, f32)> {
        let laid = self.presentation.slide(slide)?;
        let layout = laid.at(1);
        layout.lists.first().map(|l| (l.width, l.height))
    }

    // ---- The session (SPEC §10.5) ----

    /// Moves the session to a step of a slide; whether it moved.
    pub fn go_to(&mut self, slide: usize, step: u32) -> bool {
        self.session.go_to(slide, step)
    }

    /// The next step; whether it moved.
    pub fn forward(&mut self) -> bool {
        self.session.forward()
    }

    /// The step before; whether it moved.
    pub fn back(&mut self) -> bool {
        self.session.back()
    }

    /// Moves the session clock on to a time in microseconds since the
    /// session started, delivering the ticks due. An earlier time is
    /// ignored: the clock never goes back.
    pub fn advance_to(&mut self, micros: u64) {
        self.session.advance_to(SessionTime::from_micros(micros));
    }

    /// Pointer input at a point of the slide shown, in points: `kind` is
    /// `down`, `move`, `up` or `click`.
    pub fn pointer(&mut self, kind: &str, x: f64, y: f64) -> HostResult<()> {
        let kind = pointer_kind(kind)
            .ok_or_else(|| error(format!("`{kind}` is not down, move, up or click")))?;
        self.session
            .pointer(kind, Point::new(Abs::pt(x), Abs::pt(y)));
        Ok(())
    }

    /// A key for the focused element, named as the DOM's
    /// `KeyboardEvent.key` names it (`Enter`, `ArrowLeft`, `a`, …).
    pub fn key(&mut self, name: &str) -> HostResult<()> {
        let key = key(name).ok_or_else(|| error(format!("`{name}` is not a key Folio takes")))?;
        self.session.key(key);
        Ok(())
    }

    /// Moves the focus to the next element, or the one before with
    /// `backwards`.
    pub fn tab(&mut self, backwards: bool) {
        self.session.tab(backwards);
    }

    /// The focus leaves the focused element.
    pub fn blur(&mut self) {
        self.session.blur();
    }

    /// The presenter's start key: starts what waits for it.
    pub fn start_key(&mut self) {
        self.session.start_key();
    }

    /// The presenter's pause key.
    pub fn pause_key(&mut self) {
        self.session.pause_key();
    }

    /// Where the session stands and the views of the dynamic elements on
    /// the slide shown.
    pub fn views(&self) -> Option<Views> {
        let (slide, step) = self.session.current()?;
        let runtime = self.session.runtime();
        let elements = self
            .dynamics
            .on_slide(slide)
            .map(|d| {
                let view = runtime.view(d.id);
                let rect = d.placement.rect;
                ElementView {
                    id: d.id.0.to_string(),
                    label: d.label().map(ToString::to_string),
                    rect: [
                        rect.origin.x.to_pt(),
                        rect.origin.y.to_pt(),
                        rect.size.width.to_pt(),
                        rect.size.height.to_pt(),
                    ],
                    hidden: d.placement.is_hidden_on(step),
                    focused: self.session.focus() == Some(d.id),
                    states: view
                        .as_ref()
                        .map(|v| v.states.iter().map(ToString::to_string).collect())
                        .unwrap_or_default(),
                    values: view.as_ref().map(values).unwrap_or_default(),
                }
            })
            .collect();
        Some(Views {
            slide,
            step,
            now: runtime.now().as_micros(),
            elements,
        })
    }

    /// The display list of the slide shown, painted for its elements'
    /// views (their states and published values in their reserved boxes),
    /// encoded; `None` where the views change nothing on it, so that the
    /// step's own list from [`Deck::step`] stands. Live regions (SPEC
    /// §10.6) and `#animate` frames are not painted yet: they show as laid
    /// out.
    pub fn painted(&self) -> HostResult<Option<Vec<u8>>> {
        let Some((slide, step)) = self.session.current() else {
            return Ok(None);
        };
        let laid = self.laid(slide)?;
        let Some(page) = laid.at(step).pages.first() else {
            return Ok(None);
        };
        let runtime = self.session.runtime();
        let painted = self.with_world(|world| {
            self.dynamics
                .paint(world, page, slide, step, |id: ElementId| runtime.view(id))
                .map_err(failed)
        })?;
        Ok(painted
            .map(|page| folio_render::wire::encode(&DisplayList::from_fragment(&page.fragment))))
    }
}

/// The largest integer JavaScript's numbers hold exactly: 2^53 − 1.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The widest thumbnail [`Deck::thumbnail`] makes, in pixels.
pub const MAX_THUMBNAIL: u32 = 4096;

/// A view's published values as JSON.
fn values(view: &View) -> serde_json::Map<String, serde_json::Value> {
    view.values
        .iter()
        .filter_map(|(name, value)| {
            let json = match value {
                Value::Number(n) => serde_json::Value::from(n.get()),
                Value::Duration(s) => serde_json::Value::from(s.get()),
                // An integer JavaScript's numbers hold exactly, else as a
                // string, as element ids are.
                Value::Int(n) if n.unsigned_abs() <= MAX_SAFE_INTEGER => {
                    serde_json::Value::from(*n)
                }
                Value::Int(n) => serde_json::Value::from(n.to_string()),
                Value::Bool(b) => serde_json::Value::from(*b),
                Value::Str(s) => serde_json::Value::from(s.as_str()),
                _ => return None,
            };
            Some((name.to_string(), json))
        })
        .collect()
}

/// A key named as the DOM names it (`KeyboardEvent.key`).
fn key(name: &str) -> Option<Key> {
    Some(match name {
        "Enter" => Key::Enter,
        "Escape" => Key::Escape,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "ArrowLeft" => Key::Left,
        "ArrowRight" => Key::Right,
        "ArrowUp" => Key::Up,
        "ArrowDown" => Key::Down,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        _ => {
            let mut chars = name.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            Key::Char(c)
        }
    })
}

fn pointer_kind(name: &str) -> Option<PointerKind> {
    Some(match name {
        "down" => PointerKind::Down,
        "move" => PointerKind::Move,
        "up" => PointerKind::Up,
        "click" => PointerKind::Click,
        _ => return None,
    })
}

/// The fonts a build's display lists name, read on first use.
struct FontTable {
    faces: Vec<(folio::Face, std::sync::OnceLock<Option<folio_fonts::Font>>)>,
    svg: Option<folio::SvgFonts>,
}

impl FontTable {
    fn new(fonts: &folio::Fonts, svg: folio::SvgFonts) -> Self {
        Self {
            faces: fonts
                .faces()
                .iter()
                .map(|face| (face.clone(), std::sync::OnceLock::new()))
                .collect(),
            svg: (!svg.is_empty()).then_some(svg),
        }
    }
}

impl folio_render::Fonts for FontTable {
    fn font(&self, id: folio_component::FontId) -> Option<folio_render::FontBytes<'_>> {
        let (face, read) = self.faces.get(usize::try_from(id.0).ok()?)?;
        let font = read.get_or_init(|| face.font()).as_ref()?;
        Some(folio_render::FontBytes {
            data: font.data(),
            index: font.index(),
        })
    }

    fn svg_fonts(&self) -> Option<Arc<folio_render::fontdb::Database>> {
        self.svg.as_ref().map(folio::SvgFonts::database)
    }
}
