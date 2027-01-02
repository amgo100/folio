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

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use folio::live::{
    Animations, Dynamics, LiveSlide, Outline, Position, Presentation, Regions, SlideEffects,
};
use folio::{
    Abs, BuildKey, Diagnostic, Failed, FileKind, FileRead, FontFile, FontOrigin, Name, Point,
    ProjectPath, Target, World, WorldBuilder,
};
use folio_component::{Image, SessionTime, View};
use folio_render::{Command, DisplayList};
use folio_runtime::Session;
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
pub(crate) fn cancelled() -> HostError {
    error("the compilation was cancelled, by an edit or by its caller")
}

/// A name as Folio writes variants and versions, checked.
fn name(text: &str, what: &str) -> HostResult<Name> {
    Name::new(text).ok_or_else(|| error(format!("`{text}` is not a valid {what} name")))
}

pub(crate) fn optional_name(text: Option<&str>, what: &str) -> HostResult<Option<Name>> {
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
    /// The world handles of the decks and the jobs ([`crate::jobs`]) this
    /// host made, taken back before each edit.
    decks: Vec<Weak<Mutex<Slot>>>,
    /// How many times the project changed ([`Host::revision`]).
    revision: u64,
}

/// One build of a project: its variant, version and target.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct BuildInfo {
    /// The variant, or `None` for a project without variants.
    pub variant: Option<String>,
    /// The shuffled version, or `None`.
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
    /// The export report of a DOCX or PPTX build that wrote its file, as
    /// a JSON object: its `items` and a deck's `coverage`, as the JSON
    /// document's `export` writes them (`docs/diagnostics-json.md`);
    /// `None` for other targets and for a build with errors.
    pub report: Option<String>,
    /// Every file the build read, or tried to read, for a host that must
    /// not write an output over one ([`Host::files_read`] has those of the
    /// other builds; #1826).
    pub files: Vec<ReadFile>,
}

/// A file of the project a build read, or tried to read.
#[derive(Debug, Clone, Eq, PartialEq, Hash, Serialize)]
pub struct ReadFile {
    /// Its path in the project.
    pub path: String,
    /// What it was read as: `content`, `stylesheet`, `data`, `image` or
    /// `template`, a Word or PowerPoint template.
    pub kind: &'static str,
}

impl From<&FileRead> for ReadFile {
    fn from(read: &FileRead) -> Self {
        Self {
            path: read.path.as_str().to_owned(),
            kind: match read.kind {
                FileKind::Content => "content",
                FileKind::Stylesheet => "stylesheet",
                FileKind::Data => "data",
                FileKind::Image => "image",
                FileKind::Template => "template",
            },
        }
    }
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
            revision: 0,
        })
    }

    /// A host on a world built elsewhere, such as from a store
    /// ([`crate::store`]).
    pub(crate) fn from_world(world: World) -> Self {
        Self {
            world,
            decks: Vec::new(),
            revision: 0,
        }
    }

    /// The world, to change: the decks made before are released first.
    pub(crate) fn world_mut(&mut self) -> &mut World {
        self.release_decks();
        &mut self.world
    }

    /// Takes the world handles of the decks made before an edit, which
    /// would otherwise wait for them for ever, and forgets the decks. A
    /// deck still being made in the background ([`crate::jobs`]) is told
    /// too, and gives its handle up when it is done.
    fn release_decks(&mut self) {
        // Every change of the project comes through here first.
        self.revision += 1;
        for deck in self.decks.drain(..) {
            if let Some(deck) = deck.upgrade() {
                deck.lock().unwrap_or_else(|e| e.into_inner()).release();
            }
        }
    }

    /// A new slot for a deck's or a job's world handle, which the next
    /// edit empties, holding `world` until then, if given.
    pub(crate) fn slot(&mut self, world: Option<World>) -> Arc<Mutex<Slot>> {
        let slot = Arc::new(Mutex::new(Slot {
            world,
            released: false,
        }));
        self.decks.retain(|d| d.strong_count() > 0);
        self.decks.push(Arc::downgrade(&slot));
        slot
    }

    /// The project's revision: how many times the host changed it, so
    /// that what was made from it, such as pages ([`Host::pages`]), can be
    /// told from what a later revision makes.
    ///
    /// [`Host::pages`]: crate::pages
    pub fn revision(&self) -> u64 {
        self.revision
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

    /// Builds another content file of the project than the one its
    /// `folio.toml` names as `project.entry`, or that one again with `None`
    /// ([`World::set_entry`]): one document of a project that holds several.
    /// It stays chosen when the manifest is replaced. Fails, changing
    /// nothing, for a path that is not a content file's, and where the
    /// output path does not keep the documents' outputs apart.
    pub fn set_entry(&mut self, path: Option<&str>) -> HostResult<()> {
        let entry = path
            .map(ProjectPath::content_file)
            .transpose()
            .map_err(|e| error(e.to_string()))?;
        self.release_decks();
        self.world.set_entry(entry).map_err(project_errors)
    }

    /// The content file the project's builds start from: the one chosen
    /// with [`Host::set_entry`], or the one `folio.toml` names.
    pub fn entry(&self) -> &str {
        self.world.manifest().project.entry.v.as_str()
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
        let key = Self::build_key(variant, target_name, version)?;
        let compiled = folio::compile_versioned(
            &self.world,
            key.target,
            key.variant.as_ref(),
            key.version.as_ref(),
        )
        .map_err(|_| cancelled())?;
        Ok(built(
            &self.world,
            &key,
            compiled.output.map(|b| b.to_vec()),
            &compiled.diagnostics,
            &compiled.files,
        ))
    }

    /// A build named as [`Host::compile`] takes it, checked.
    pub(crate) fn build_key(
        variant: Option<&str>,
        target_name: &str,
        version: Option<&str>,
    ) -> HostResult<BuildKey> {
        Ok(BuildKey {
            variant: optional_name(variant, "variant")?,
            version: optional_name(version, "version")?,
            target: target(target_name)?,
        })
    }

    /// Compiles every build the manifest declares, in every version, in
    /// parallel, in the order of [`Host::builds`].
    pub fn compile_all(&self) -> HostResult<Vec<Built>> {
        let keys = self.world.versioned_builds();
        folio::compile_versioned_builds(&self.world, keys)
            .into_iter()
            .map(|out| {
                let compiled = out.result.map_err(|_| cancelled())?;
                Ok(built(
                    &self.world,
                    &out.build,
                    compiled.output.map(|b| b.to_vec()),
                    &compiled.diagnostics,
                    &compiled.files,
                ))
            })
            .collect()
    }

    /// The files that evaluating any build the manifest declares reads, or
    /// tries to read, each once: the sources, and the data files and
    /// images its content names ([`folio::sources_read`]), with the
    /// overrides sheet. A host exports one build at a time, and its output
    /// must not replace what only another build reads, as `folio build`
    /// refuses it (#1826). The images and Office templates that only a
    /// stylesheet names are not among them, as finding them takes a whole
    /// compile: a build's own [`Built::files`] has them.
    pub fn files_read(&self) -> HostResult<Vec<ReadFile>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        // Evaluation does not depend on the target.
        let mut evaluated = HashSet::new();
        for build in self.world.versioned_builds() {
            if !evaluated.insert((build.variant.clone(), build.version.clone())) {
                continue;
            }
            let files = match folio::sources_read(&self.world, &build) {
                Ok((files, _)) => files,
                // A build that fails inside the compiler writes nothing and
                // must not keep the others from being exported.
                Err(Failed::Internal(_)) => continue,
                Err(Failed::Cancelled) => return Err(cancelled()),
            };
            for file in files.iter().map(ReadFile::from) {
                if seen.insert(file.path.clone()) {
                    out.push(file);
                }
            }
        }
        if let Some(sheet) = &self.world.manifest().formatting.overrides_sheet {
            let path = sheet.v.as_str().to_owned();
            if seen.insert(path.clone()) {
                out.push(ReadFile {
                    path,
                    kind: "stylesheet",
                });
            }
        }
        Ok(out)
    }

    /// The deck of a variant for the live target, at the project as it
    /// stands; `None` when nothing in it starts a slide. After an edit,
    /// open the deck again: the page cache serves the slides the edit left
    /// as they were.
    pub fn deck(&mut self, variant: Option<&str>) -> HostResult<Option<Deck>> {
        let variant = optional_name(variant, "variant")?;
        let slot = self.slot(None);
        Deck::new(self.world.clone(), variant, slot)
    }

    /// Opens `deck` again at the project as it stands, in place, keeping
    /// its session (SPEC §10.5, #1383): the dynamic elements an edit keeps,
    /// known by node identity, keep their state (a score its points, a
    /// slider its value), the timelines of `#animate` an edit keeps keep
    /// where they stand, and the session stays on the slide it showed,
    /// found by its element's node identity, at the same step where the
    /// slide still has it (else the slide's first step), or on the slide
    /// at the same place where that slide is gone. What an edit adds
    /// starts afresh. The page cache serves the slides the edit left as
    /// they were. Fails as [`Host::deck`] does, and where nothing in the
    /// deck's variant starts a slide any longer, leaving `deck` as it was.
    pub fn reopen(&mut self, deck: &mut Deck) -> HostResult<()> {
        let variant = deck.presentation.variant().cloned();
        let slot = self.slot(None);
        let mut fresh = Deck::new(self.world.clone(), variant, slot)?
            .ok_or_else(|| error("nothing in the deck's variant starts a slide any longer"))?;
        fresh.carry(deck);
        *deck = fresh;
        Ok(())
    }

    /// The manifest of a variant's deck in a target's build (#1382): its
    /// pages in order with their slides, steps and labels, and its slides
    /// and sections, as a JSON object; `None` when
    /// nothing in it starts a slide.
    pub fn deck_manifest(
        &self,
        target_name: &str,
        variant: Option<&str>,
    ) -> HostResult<Option<String>> {
        let target = target(target_name)?;
        let variant = optional_name(variant, "variant")?;
        let manifest =
            folio::deck_manifest(&self.world, target, variant.as_ref()).map_err(failed)?;
        Ok(manifest.map(|m| crate::manifest::to_json(&m)))
    }
}

/// What a build gave, with its diagnostics and export report as JSON.
pub(crate) fn built(
    world: &World,
    key: &BuildKey,
    output: Option<Vec<u8>>,
    diagnostics: &[Diagnostic],
    files: &[FileRead],
) -> Built {
    let has_errors = diagnostics.iter().any(Diagnostic::is_error);
    // The report comes from the write that made the output, so it costs
    // nothing here; a build with errors wrote no file and has none.
    let report = match key.target {
        Target::Docx | Target::Pptx if !has_errors && output.is_some() => {
            folio::export_report(world, [key.clone()])
                .ok()
                .and_then(|reports| reports.into_iter().next())
                .and_then(|r| {
                    serde_json::to_string(&folio::export_json::report_json(world, &r)).ok()
                })
        }
        _ => None,
    };
    Built {
        build: BuildInfo::from(key),
        output,
        has_errors,
        diagnostics: folio::diag::to_json(
            world,
            &crate::version::with_pin_warning(world, diagnostics),
        ),
        report,
        files: files.iter().map(ReadFile::from).collect(),
    }
}

/// Where a deck keeps its handle on the project's database: the world it
/// was made at, until the host changes the project.
#[derive(Debug, Default)]
pub(crate) struct Slot {
    world: Option<World>,
    /// Whether the host changed the project since the slot was made.
    released: bool,
}

impl Slot {
    /// Takes the world, for a job that starts: `None` where the project
    /// changed since the slot was made.
    pub(crate) fn take(&mut self) -> Option<World> {
        self.world.take()
    }

    /// Lets the world go: the project changes.
    fn release(&mut self) {
        self.world = None;
        self.released = true;
    }

    /// Keeps a deck's world, unless the project changed while the deck
    /// was made; whether it kept it.
    pub(crate) fn keep(&mut self, world: World) -> bool {
        if self.released {
            return false;
        }
        self.world = Some(world);
        true
    }
}

fn project_errors(errors: Vec<folio::ProjectError>) -> HostError {
    let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
    error(lines.join("\n"))
}

pub(crate) fn failed(failed: Failed) -> HostError {
    match failed {
        // One error for a cancellation, whatever stage it stopped, so that
        // a host can tell it from a failure ([`crate::jobs::is_cancelled`]).
        Failed::Cancelled => cancelled(),
        failed => error(failed.to_string()),
    }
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
    /// The same notes one by one, each with the steps it holds on.
    pub staged_notes: Vec<NoteInfo>,
    /// Its black steps (`#blackout`), ranges as in [`NoteInfo::steps`].
    pub black: Vec<(u32, Option<u32>)>,
}

/// A speaker note of a [`SlideInfo`].
#[derive(Debug, Clone, Serialize)]
pub struct NoteInfo {
    /// The steps it holds on: each range its first step and its last, or
    /// `null` for one that goes on to the end; `null` for a note of the
    /// whole slide.
    pub steps: Option<Vec<(u32, Option<u32>)>>,
    /// Its text, a paragraph each.
    pub paragraphs: Vec<String>,
    /// The same text in blocks that keep its format, its formulas as MathML
    /// and without their sources.
    pub blocks: Vec<folio::live::NoteBlock>,
    /// Its path and its bytes there.
    pub source: Option<folio::live::NoteSource>,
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
    /// Whether it is out of sight: the step shown hides it, or it stands on
    /// another page of the step than the one shown.
    pub hidden: bool,
    /// Whether it has the focus.
    pub focused: bool,
    /// The states it is in.
    pub states: Vec<String>,
    /// Its published values, by name, as JSON values: numbers, booleans,
    /// strings, and durations in seconds.
    pub values: serde_json::Map<String, serde_json::Value>,
    /// What a window shows in its box, for an element that is more than
    /// drawn (`folio::live::Dynamic::embed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embed: Option<serde_json::Value>,
    /// Why its package could not answer the last event, for the presenter:
    /// the element is as it was before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// The views of the slide shown ([`Deck::views`]).
#[derive(Debug, Clone, Serialize)]
pub struct Views {
    /// The slide shown, counted from 0.
    pub slide: usize,
    /// Its step, counted from 1.
    pub step: u32,
    /// The page of the step on screen, counted from 0.
    pub part: usize,
    /// Whether the step is black (`#blackout`): the page shows nothing.
    pub black: bool,
    /// The session's time in microseconds.
    pub now: u64,
    /// Its dynamic elements, in document order.
    pub elements: Vec<ElementView>,
}

/// A variant's slides for the live target, made at one revision of a
/// [`Host`]'s project, with a session of its dynamic elements (SPEC
/// §10.5, §11.4). The session starts at the deck's first step.
///
/// A deck lays its slides out on demand (SPEC §11.4): when it opens, the
/// first slide and the one after it, and the slides its dynamic elements,
/// animations and live regions stand on, which it needs to place them;
/// as the session moves, the slide shown and the slides beside it, letting
/// go of the others; and any slide a host asks for ([`Deck::step`],
/// [`Deck::thumbnail`]), kept until the session moves again. The page
/// cache serves a slide laid out again as it was.
#[derive(Debug)]
pub struct Deck {
    /// The project at the revision the deck was made in, until the host
    /// changes it.
    world: Arc<Mutex<Slot>>,
    presentation: Presentation,
    dynamics: Dynamics,
    session: Session,
    /// What paints the slide shown beyond its dynamic elements: its
    /// animations and live regions.
    paint: crate::paint::Painter,
    /// The fonts the display lists name, read once.
    fonts: std::sync::OnceLock<Arc<FontTable>>,
    /// The node identity of each slide's element, with how many slides
    /// before it share that identity (slides a loop or a closure makes,
    /// or a source included twice), by which a deck opened again finds
    /// the slide its session showed ([`Host::reopen`]).
    nodes: Vec<Option<(folio::NodeId, usize)>>,
    /// The `#animate` timelines, which the session is given again when
    /// the deck is opened again.
    timelines: Vec<(folio_runtime::ElementId, folio_runtime::Timeline)>,
    /// The pictures that lists encoded by [`Naming::Named`] name.
    pictures: Pictures,
}

/// Whether an encoded display list holds its pictures' files.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Naming {
    /// It does, each time it draws one.
    Whole,
    /// It names them by content hash, and [`Deck::picture`] gives the
    /// files: for a host that sends its windows each picture once (#2121).
    Named,
}

impl Naming {
    /// [`Naming::Named`] where a caller asks for it.
    pub fn named(named: bool) -> Self {
        if named { Self::Named } else { Self::Whole }
    }
}

/// The pictures a deck's lists have named, by picture id.
#[derive(Debug, Default)]
struct Pictures(HashMap<String, Image>);

impl Pictures {
    /// Encodes a list, keeping the pictures it names.
    fn encode(&mut self, list: &DisplayList, naming: Naming) -> Vec<u8> {
        if naming == Naming::Whole {
            return folio_render::wire::encode(list);
        }
        for item in &list.items {
            if let Command::Image(item) = &item.command {
                let id = folio_render::wire::picture_id(&item.image);
                self.0.entry(id).or_insert_with(|| item.image.clone());
            }
        }
        folio_render::wire::encode_with(list, |_| true)
    }
}

impl Deck {
    /// The deck of a variant at `world`, which it keeps in `slot` until
    /// the host changes the project; `None` when nothing in it starts a
    /// slide. Fails as the stages do, and as cancelled where the project
    /// changed while it was made.
    pub(crate) fn new(
        world: World,
        variant: Option<Name>,
        slot: Arc<Mutex<Slot>>,
    ) -> HostResult<Option<Self>> {
        let Some(mut presentation) = Presentation::new(&world, variant.as_ref()).map_err(failed)?
        else {
            return Ok(None);
        };
        let variant = variant.as_ref();
        // The slides that hold dynamic elements, animations and live
        // regions are laid out to place them, through the presentation,
        // which keeps them until the session moves.
        let dynamics = Dynamics::new(&world, variant, |i| lay_out(&mut presentation, &world, i))
            .map_err(failed)?;
        let animations = Animations::new(&world, variant, &dynamics, |i| {
            lay_out(&mut presentation, &world, i)
        })
        .map_err(failed)?;
        // A deck whose live regions cannot be found shows them as laid
        // out, as `folio present` does.
        let regions = Regions::new(&world, variant, &dynamics, |i| {
            lay_out(&mut presentation, &world, i)
        })
        .unwrap_or_default();
        let mut session = dynamics.session();
        // The timelines of `#animate`, so that their start conditions and
        // the presenter's keys reach them.
        let timelines = animations.timelines();
        session.set_timelines(timelines.clone());
        session.start();
        let paint = crate::paint::Painter::new(&world, animations, regions);
        // The first slide and the one after it, ready to show.
        presentation
            .prepare(&world, 0)
            .map_err(|mut slides| failed(slides.remove(0).1))?;
        let first = presentation.at_slide(0);
        session.go_to_part(first.slide, first.step, first.part);
        // The fonts the lists name, read now so that a deck an edit made
        // stale still draws what it holds.
        let fonts = std::sync::OnceLock::new();
        let _ = fonts.set(font_table(&world, presentation.variant())?);
        let mut seen: HashMap<folio::NodeId, usize> = HashMap::new();
        let nodes = presentation
            .slides()
            .slides
            .iter()
            .map(|slide| {
                let id = world.node_id(slide.span)?;
                let n = seen.entry(id).or_default();
                *n += 1;
                Some((id, *n - 1))
            })
            .collect();
        let kept = slot.lock().unwrap_or_else(|e| e.into_inner()).keep(world);
        if !kept {
            return Err(cancelled());
        }
        Ok(Some(Self {
            world: slot,
            presentation,
            dynamics,
            session,
            paint,
            fonts,
            nodes,
            timelines,
            pictures: Pictures::default(),
        }))
    }

    /// Runs `f` on the deck's world, or fails when the project changed
    /// since the deck was made.
    pub(crate) fn with_world<T>(&self, f: impl FnOnce(&World) -> HostResult<T>) -> HostResult<T> {
        let slot = self.world.lock().unwrap_or_else(|e| e.into_inner());
        match &slot.world {
            Some(world) => f(world),
            None => Err(stale()),
        }
    }

    /// Takes over the session of `old`, the same deck at an earlier
    /// revision ([`Host::reopen`]).
    fn carry(&mut self, old: &mut Deck) {
        let shown = old
            .session
            .current()
            .and_then(|(slide, _)| old.nodes.get(slide).copied().flatten())
            .and_then(|node| self.nodes.iter().position(|n| *n == Some(node)));
        let mut session = std::mem::replace(&mut old.session, Session::new(Vec::new()));
        let entries: Vec<folio_runtime::Entry> = self
            .dynamics
            .elements()
            .iter()
            .map(|d| {
                folio_runtime::Entry::new(
                    d.id,
                    d.behaviour().clone(),
                    d.fields().clone(),
                    d.placement.clone(),
                )
            })
            .collect();
        session.recompile(self.dynamics.slides(), entries, shown);
        session.set_timelines(self.timelines.clone());
        self.session = session;
        self.follow();
        // The edit may have moved what the page shown held to another.
        if let Some(at) = self.position() {
            let at = self.presentation.settled(at);
            self.session.go_to_part(at.slide, at.step, at.part);
        }
    }

    /// Moves the session to the first place of the slide a label names: a
    /// `#slide` with the label or holding the element that has it, or the
    /// heading of a deck section, whose header slide or first slide it
    /// moves to (`folio::live::labelled_slide`, #1383); whether it moved.
    /// Fails when no element the deck shows on a slide, or heading of a
    /// deck section, has the label, or when the project changed since the
    /// deck was opened.
    pub fn go_to_label(&mut self, label: &str) -> HostResult<bool> {
        let variant = self.presentation.variant().cloned();
        let slide = self.with_world(|world| {
            folio::live::labelled_slide(world, variant.as_ref(), label).map_err(failed)
        })?;
        match slide {
            Some(slide) => Ok(self.go_to(slide, 1, 0)),
            None => Err(error(format!(
                "no slide or deck section of the deck has the label <{}>",
                label.trim_start_matches('<').trim_end_matches('>')
            ))),
        }
    }

    /// Whether the project changed since the deck was made, so that what
    /// needs the project fails until the deck is opened again.
    pub fn is_stale(&self) -> bool {
        self.world
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .world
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
                    staged_notes: (s.staged_notes.into_iter())
                        .map(folio::live::StagedNote::for_clients)
                        .map(|note| NoteInfo {
                            steps: note.steps,
                            paragraphs: note.paragraphs,
                            blocks: note.blocks,
                            source: note.source,
                        })
                        .collect(),
                    black: s.black,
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

    /// Slide `slide` with its step layouts, laid out now where it is not
    /// yet: which needs the project as the deck was made.
    fn laid(&mut self, slide: usize) -> HostResult<Arc<LiveSlide>> {
        if let Some(laid) = self.presentation.slide(slide) {
            return Ok(laid.clone());
        }
        if slide >= self.slide_count() {
            return Err(no_slide(slide));
        }
        let slot = self.world.lock().unwrap_or_else(|e| e.into_inner());
        let world = slot.world.as_ref().ok_or_else(stale)?;
        self.presentation
            .prepare_one(world, slide)
            .map_err(failed)?;
        drop(slot);
        self.presentation
            .slide(slide)
            .cloned()
            .ok_or_else(|| no_slide(slide))
    }

    /// Whether slide `slide` is laid out now, so that [`Deck::step`] and
    /// [`Deck::thumbnail`] answer without laying it out.
    pub fn is_laid_out(&self, slide: usize) -> bool {
        self.presentation.slide(slide).is_some()
    }

    /// Lays out the slide the session shows and the slides beside it,
    /// where they are not laid out yet, and lets go of the others: what
    /// the session moving asks for. A stale deck keeps what it holds.
    fn follow(&mut self) {
        if let Some((slide, _)) = self.session.current() {
            self.lay_out_around(slide);
        }
    }

    fn lay_out_around(&mut self, slide: usize) {
        let slot = self.world.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(world) = &slot.world {
            // A slide that cannot be laid out stays without its layouts,
            // and the calls that need it say why.
            let _ = self.presentation.prepare(world, slide);
        }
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
    pub fn step(&mut self, slide: usize, step: u32) -> HostResult<StepLists> {
        self.step_with(slide, step, Naming::Whole)
    }

    /// [`Self::step`], its lists with their pictures' files or naming them.
    pub fn step_with(&mut self, slide: usize, step: u32, naming: Naming) -> HostResult<StepLists> {
        let laid = self.laid(slide)?;
        self.check_step(&laid, step)?;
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
                .map(|l| self.pictures.encode(l, naming))
                .collect(),
        })
    }

    /// The effects of a slide's step changes and its transition, which a
    /// host's windows play (SPEC §11.4, #2119): they name the items of the
    /// slide's display lists as [`Self::step`] gives them.
    pub fn effects(&mut self, slide: usize) -> HostResult<SlideEffects> {
        Ok(SlideEffects::of(&*self.laid(slide)?))
    }

    /// A PNG of a page of a step, counted from 0, `width` pixels wide (at
    /// most [`MAX_THUMBNAIL`]), on white: a thumbnail of the page as the live
    /// target lays it out.
    pub fn thumbnail(
        &mut self,
        slide: usize,
        step: u32,
        part: usize,
        width: u32,
    ) -> HostResult<Vec<u8>> {
        let laid = self.laid(slide)?;
        self.check_step(&laid, step)?;
        let list = laid
            .at(step)
            .lists
            .get(part)
            .ok_or_else(|| error(format!("the step has no page {part}")))?;
        self.png(list, width)
    }

    fn png(&self, list: &DisplayList, width: u32) -> HostResult<Vec<u8>> {
        if width == 0 || width > MAX_THUMBNAIL || list.width <= 0.0 {
            return Err(error(format!(
                "a thumbnail is 1 to {MAX_THUMBNAIL} pixels wide, not {width}"
            )));
        }
        let table = self.font_table()?;
        let options = folio_render::Options {
            scale: width as f32 / list.width,
            // The default background: white.
            ..folio_render::Options::default()
        };
        let mut outlines = folio_render::Outlines::new();
        folio_render::render(list, &*table, &mut outlines, &options)
            .and_then(|image| image.png())
            .map_err(|e| error(e.to_string()))
    }

    /// The fonts the deck's display lists name, read when it was made, so
    /// that a stale deck still draws.
    fn font_table(&self) -> HostResult<Arc<FontTable>> {
        match self.fonts.get() {
            Some(table) => Ok(table.clone()),
            None => self.with_world(|world| font_table(world, self.presentation.variant())),
        }
    }

    /// Glyphs of a font the display lists name, rasterised at `size`
    /// pixels, each `(id, sub)` with `sub` the quarter-pixel offset of its
    /// origin, as the glyph message of [`crate::glyphs`]; `None` where the
    /// deck has no such font.
    pub fn glyphs(
        &self,
        font: u32,
        size: f32,
        wanted: &[(u16, u8)],
    ) -> HostResult<Option<Vec<u8>>> {
        let table = self.font_table()?;
        crate::glyphs::message(&*table, font, size, wanted)
    }

    /// The bytes of the font a display list names by id, with its index in
    /// its file, so that a host can draw glyph runs itself.
    pub fn font(&self, id: u32) -> HostResult<Option<(Vec<u8>, u32)>> {
        let table = self.font_table()?;
        Ok(
            folio_render::Fonts::font(&*table, folio_component::FontId(id))
                .map(|font| (font.data.to_vec(), font.index)),
        )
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

    /// Where the session stands: the slide, step and page shown.
    pub(crate) fn position(&self) -> Option<Position> {
        let (slide, step) = self.session.current()?;
        Some(Position {
            slide,
            step,
            part: self.session.part(),
        })
    }

    /// The place the next press shows, or `None` at the deck's last.
    pub(crate) fn next(&self) -> Option<Position> {
        let at = self.position()?;
        let next = self.presentation.forward(at);
        (next != self.presentation.settled(at)).then_some(next)
    }

    /// The size of a slide's pages in points.
    pub(crate) fn slide_size(&mut self, slide: usize) -> Option<(f32, f32)> {
        let laid = self.laid(slide).ok()?;
        let layout = laid.at(1);
        layout.lists.first().map(|l| (l.width, l.height))
    }

    // ---- The session (SPEC §10.5) ----

    /// Moves the session to a page of a step of a slide, the pages of a step
    /// counted from 0; whether it moved. A page that the presentation does
    /// not stop at on that step gives the last place before that shows it
    /// ([`LiveSlide::showing`]); without a page, the step's first place.
    pub fn go_to(&mut self, slide: usize, step: u32, part: impl Into<Option<usize>>) -> bool {
        let slides = self.presentation.slides();
        let steps = slides.slides.get(slide).map(|s| s.steps.max(1));
        if !steps.is_some_and(|steps| (1..=steps).contains(&step)) {
            return false;
        }
        self.lay_out_around(slide);
        let part = part.into();
        let at = part.and_then(|part| Some(self.presentation.slide(slide)?.showing(step, part)));
        self.move_to(at.unwrap_or(Position {
            slide,
            step,
            part: part.unwrap_or(0),
        }))
    }

    /// The next place (SPEC §11.4, D-2044-1): the next step, or the next page
    /// of a slide longer than its page; whether it moved.
    pub fn forward(&mut self) -> bool {
        match self.position() {
            Some(at) => self.move_to(self.presentation.forward(at)),
            None => false,
        }
    }

    /// The place before; whether it moved.
    pub fn back(&mut self) -> bool {
        match self.position() {
            Some(at) => self.move_to(self.presentation.back(at)),
            None => false,
        }
    }

    /// Lays out the slides around the one moved to, which says where on it
    /// the presentation stops, and moves there.
    fn move_to(&mut self, at: Position) -> bool {
        self.lay_out_around(at.slide);
        let at = self.presentation.settled(at);
        // A slide that cannot be laid out shows its first page, if any.
        let part = match self.presentation.slide(at.slide) {
            Some(_) => at.part,
            None => 0,
        };
        self.session.go_to_part(at.slide, at.step, part)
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
        let kind = folio_runtime::pointer_named(kind)
            .ok_or_else(|| error(format!("`{kind}` is not down, move, up or click")))?;
        self.session
            .pointer(kind, Point::new(Abs::pt(x), Abs::pt(y)));
        Ok(())
    }

    /// A key for the focused element, named as the DOM's
    /// `KeyboardEvent.key` names it (`Enter`, `ArrowLeft`, `a`, …).
    pub fn key(&mut self, name: &str) -> HostResult<()> {
        let key = folio_runtime::key_named(name)
            .ok_or_else(|| error(format!("`{name}` is not a key Folio takes")))?;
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

    /// A window says what became of an element's embed (SPEC §10.5), in a
    /// word of the embed's kind, such as `ended` for a video.
    pub fn embed_event(&mut self, id: &str, word: &str) -> HostResult<()> {
        let id = id
            .parse()
            .map_err(|_| error(format!("`{id}` is not an element's number")))?;
        self.session.deliver(
            folio_runtime::ElementId(id),
            folio_component::Event::Embed(word.into()),
        );
        Ok(())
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
        let Position { slide, step, part } = self.position()?;
        let runtime = self.session.runtime();
        let elements = self
            .dynamics
            .on_slide(slide)
            .map(|d| {
                let view = runtime.view(d.id);
                let on = d.placement.on_page(step, part);
                let rect = on.unwrap_or_else(|| {
                    d.placement
                        .on_step(step)
                        .map_or(d.placement.rect, |(_, rect)| rect)
                });
                ElementView {
                    id: d.id.0.to_string(),
                    label: d.label().map(ToString::to_string),
                    rect: [
                        rect.origin.x.to_pt(),
                        rect.origin.y.to_pt(),
                        rect.size.width.to_pt(),
                        rect.size.height.to_pt(),
                    ],
                    hidden: on.is_none(),
                    focused: self.session.focus() == Some(d.id),
                    states: view
                        .as_ref()
                        .map(|v| v.states.iter().map(ToString::to_string).collect())
                        .unwrap_or_default(),
                    values: view.as_ref().map(values).unwrap_or_default(),
                    embed: d.embed(),
                    problem: view
                        .as_ref()
                        .and_then(|v| v.problem.as_ref().map(ToString::to_string)),
                }
            })
            .collect();
        Some(Views {
            slide,
            step,
            part,
            black: (self.presentation.slides().slides.get(slide)).is_some_and(|s| s.is_black(step)),
            now: runtime.now().as_micros(),
            elements,
        })
    }

    /// The display list of the page shown, painted for what changes on
    /// it at the session's time, encoded: its dynamic elements' views (their
    /// states and published values in their reserved boxes), its `#animate`
    /// drawings where their timelines stand (SPEC §10.3), and its live
    /// regions rendered at what their inputs and bound values are now (SPEC
    /// §10.6). `None` where none of these changes anything on it, so that
    /// the step's own list from [`Deck::step`] stands.
    ///
    /// A live region renders again at most as often as SPEC §10.6 allows
    /// (each input change once a frame, bound values ten times a second):
    /// [`Deck::regions_due`] says when a change it holds back is due, and
    /// the host paints again then.
    pub fn painted(&mut self) -> HostResult<Option<Vec<u8>>> {
        self.painted_with(Naming::Whole)
    }

    /// The file of a picture that a list given with [`Naming::Named`]
    /// names, by picture id (`folio_render::wire::picture_id`); `None` for
    /// one no list of the deck has named.
    pub fn picture(&self, id: &str) -> Option<&[u8]> {
        self.pictures.0.get(id).map(|image| &**image.bytes())
    }

    /// [`Self::painted`], its list with its pictures' files or naming them.
    pub fn painted_with(&mut self, naming: Naming) -> HostResult<Option<Vec<u8>>> {
        let Some(at) = self.position() else {
            return Ok(None);
        };
        let laid = self.laid(at.slide)?;
        let Some(page) = laid.at(at.step).pages.get(at.part) else {
            return Ok(None);
        };
        let slot = self.world.lock().unwrap_or_else(|e| e.into_inner());
        let world = slot.world.as_ref().ok_or_else(stale)?;
        let painted = self
            .paint
            .paint(world, &self.dynamics, &self.session, page, at)?;
        Ok(painted.map(|page| {
            let list = DisplayList::from_fragment(&page.fragment);
            self.pictures.encode(&list, naming)
        }))
    }

    /// When a live region of the slide shown holds back a change that is
    /// due, in microseconds of the session's time: paint again then. `None`
    /// where none waits.
    pub fn regions_due(&self) -> Option<u64> {
        self.paint.due().map(SessionTime::as_micros)
    }

    /// Where the timelines of the slide shown's animations that move stand
    /// (SPEC §10.3), in document order, for a host that draws their
    /// frames itself ([`Deck::animation_frames`]).
    pub fn animations(&self) -> Vec<crate::paint::AnimationInfo> {
        self.session
            .current()
            .map(|(slide, _)| self.paint.animations(&self.session, slide))
            .unwrap_or_default()
    }

    /// The page shown with one of its slide's animations drawn at each of
    /// `times` (microseconds of the animation's own time, from its `from`
    /// to its `to`), each the page as an encoded display list: a
    /// table of frames a host samples once and draws itself as its clock
    /// runs, as `folio present`'s windows do. At most
    /// [`crate::paint::MAX_FRAMES`] times. The dynamic elements and live
    /// regions are as laid out in each frame.
    pub fn animation_frames(&mut self, id: &str, times: &[u64]) -> HostResult<Vec<Vec<u8>>> {
        let Some(Position { slide, step, part }) = self.position() else {
            return Ok(Vec::new());
        };
        let laid = self.laid(slide)?;
        let Some(page) = laid.at(step).pages.get(part) else {
            return Ok(Vec::new());
        };
        let id = crate::paint::element_id(id)?;
        let slot = self.world.lock().unwrap_or_else(|e| e.into_inner());
        let world = slot.world.as_ref().ok_or_else(stale)?;
        self.paint.frames(world, page, slide, step, id, times)
    }
}

/// The fonts a variant's live display lists name.
fn font_table(world: &World, variant: Option<&Name>) -> HostResult<Arc<FontTable>> {
    build_fonts(world, Target::Live, variant)
}

/// The fonts the display lists of a build for `target` name.
pub(crate) fn build_fonts(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> HostResult<Arc<FontTable>> {
    let fonts = folio::fonts(world).map_err(failed)?;
    let svg = folio::svg_fonts(world, target, variant).map_err(failed)?;
    Ok(Arc::new(FontTable::new(&fonts, svg)))
}

/// The error of a call that needs the project after it changed.
fn stale() -> HostError {
    error("the project changed since the deck was opened: open the deck again")
}

fn no_slide(slide: usize) -> HostError {
    error(format!(
        "the deck has no slide {slide} that can be laid out"
    ))
}

/// Lays out slide `i` of a presentation for the stages that place what
/// stands on it, keeping it laid out.
fn lay_out(
    presentation: &mut Presentation,
    world: &World,
    i: usize,
) -> Result<Option<Arc<LiveSlide>>, Failed> {
    presentation.prepare_one(world, i)?;
    Ok(presentation.slide(i).cloned())
}

/// The widest thumbnail [`Deck::thumbnail`] makes, in pixels.
pub const MAX_THUMBNAIL: u32 = 4096;

/// A view's published values as JSON.
fn values(view: &View) -> serde_json::Map<String, serde_json::Value> {
    folio::live::plain_values(&view.values)
}

/// The fonts a build's display lists name, read on first use.
pub(crate) struct FontTable {
    faces: Vec<(folio::Face, std::sync::OnceLock<Option<folio_fonts::Font>>)>,
    svg: Option<folio::SvgFonts>,
}

impl std::fmt::Debug for FontTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontTable")
            .field("faces", &self.faces.len())
            .finish()
    }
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

    /// The faces, by font id.
    pub(crate) fn faces(&self) -> impl Iterator<Item = &folio::Face> {
        self.faces.iter().map(|(face, _)| face)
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
