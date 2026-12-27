//! The query database every stage runs in (SPEC §2.3).
//!
//! Compilation is a set of memoised queries in a demand-driven database built
//! on `salsa`. Queries record which inputs they read, so an edit re-runs only
//! the queries whose inputs changed, and a query that re-runs and returns an
//! equal value does not re-run the queries that depend on it (early cutoff).
//! A write to an input cancels the queries still running for the previous
//! revision.
//!
//! # Inputs
//!
//! - A [`Project`] holds what a build reads besides source text: the manifest
//!   and lockfile, the map from paths to files, fonts and the component
//!   registry, and how the build runs ([`BuildMode`]). Each field is tracked
//!   on its own, with a durability that says how often it changes: bundled
//!   fonts and the components compiled into the binary (the first-party
//!   ones, SPEC §2.2) are [`Durability::HIGH`], so after an edit the queries
//!   that depend only on them are validated without walking their
//!   dependencies; the manifest, lockfile, project and system fonts are
//!   [`Durability::MEDIUM`]; sources and data files are [`Durability::LOW`].
//! - A [`SourceFile`] holds one `.fol` or `.fsty` file as a parsed
//!   [`Source`]. The host edits it in place ([`Source::edit`]), which reparses
//!   only the smallest enclosing block, and sets the result.
//! - A [`DataFile`] holds the contents of an image or data file: bytes the
//!   host set, or a file on disk that is read the first time a build names
//!   it ([`FileContent`], SPEC §12.1).
//!
//! The variant and the target are not settable inputs but keys: a [`Build`]
//! interns a project with a target and an optional variant, and the
//! per-variant queries take it as their argument. A query that does not read
//! the variant therefore runs once for all variants, and every variant of a
//! revision can be compiled at the same time on its own database handle
//! (SPEC §2.1).
//!
//! # Diagnostics
//!
//! Queries report problems as they find them ([`diag::report`]) rather than
//! returning them, so a query whose result is unchanged after an edit is cut
//! off even when its diagnostics changed. The `folio` crate's compile query
//! runs a build through every stage (see [`crate::pipeline`]) and collects
//! the diagnostics of every query the build depends on.

// salsa generates the constructors, builders and setters of inputs and
// interned structs.
#![allow(missing_docs)]

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt::{self, Debug, Formatter};
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, OnceLock};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Location, Registry, Target};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::{DiagSpan, FileId, Source, Span, SyntaxKind, SyntaxNode};
pub use salsa::Durability;

use crate::component::ComponentHost;
use crate::diag::{self, Diagnostic, Fix};
use crate::eval::Limits;
use crate::project::{Date, Lockfile, Manifest, Name, ProjectPath};
pub use folio_fonts::{FontFile, SystemFont};

/// The database that the compile queries run in. The `folio` crate provides
/// the implementation; each stage extends it when it moves into its own
/// crate.
#[salsa::db]
pub trait Db: salsa::Database {
    /// The memoised shaped paragraphs and shaping fonts that every handle of
    /// the database shares (SPEC §2.3). Shaping is a pure function of a
    /// paragraph, so the cache holds no state that queries could observe
    /// besides its results.
    fn text_cache(&self) -> &crate::text::Cache;

    /// The memoised line breaks of paragraphs that every handle of the
    /// database shares (SPEC §2.3). Like shaping, breaking is a pure
    /// function of its key.
    fn layout_cache(&self) -> &crate::layout::Cache;

    /// The page cache (SPEC §2.3), shared by every handle of the database
    /// like the line-break cache.
    fn page_cache(&self) -> &crate::layout::PageCache;

    /// What the world has read of the system faces its documents use,
    /// shared by every handle of the database: each face is read at most
    /// once, so that the queries of a build agree on it.
    fn system_faces(&self) -> &crate::fonts::SystemFaces;

    /// The memoised font runs of text ([`crate::fonts::RunCache`]), shared
    /// by every handle of the database like the shaping cache.
    fn font_runs(&self) -> &crate::fonts::RunCache;

    /// The property groups and computed styles of earlier style runs
    /// ([`crate::style::StyleInterner`]), shared by every handle of the
    /// database, so that a run after an edit shares the unchanged ones.
    fn style_interner(&self) -> &crate::style::StyleInterner;
}

/// What a build reads besides source text, one field per kind of input.
#[salsa::input(debug)]
pub struct Project {
    /// `folio.toml`. [`Durability::MEDIUM`].
    #[returns(ref)]
    pub manifest: Manifest,
    /// `folio.lock`, or an empty lockfile when there is none.
    /// [`Durability::MEDIUM`].
    #[returns(ref)]
    pub lockfile: Lockfile,
    /// The project's `.fol` and `.fsty` files by path. Changes only when a
    /// file is added or removed. [`Durability::LOW`].
    #[returns(ref)]
    pub sources: BTreeMap<ProjectPath, SourceFile>,
    /// The project's other files (images, data) by path.
    /// [`Durability::LOW`].
    #[returns(ref)]
    pub files: BTreeMap<ProjectPath, DataFile>,
    /// The `.fol` and `.fsty` files the host found in the project but could
    /// not take as sources, with why, so that a build that names one says
    /// why rather than that it is not found. [`Durability::LOW`].
    #[returns(ref)]
    pub unreadable: BTreeMap<ProjectPath, Unreadable>,
    /// The fonts bundled with the compiler. [`Durability::HIGH`].
    #[returns(ref)]
    pub bundled_fonts: EcoVec<FontFile>,
    /// The fonts of the project's font directory and those the font cache
    /// has for `folio.lock`. [`Durability::MEDIUM`].
    #[returns(ref)]
    pub fonts: EcoVec<FontFile>,
    /// The faces installed on the machine, which are read only when a
    /// document uses them. [`Durability::MEDIUM`].
    #[returns(ref)]
    pub system_fonts: EcoVec<SystemFont>,
    /// How the build runs. [`Durability::MEDIUM`].
    pub mode: BuildMode,
    /// The components the compiler hosts. [`Durability::HIGH`].
    #[returns(ref)]
    pub components: Registry,
    /// The date scripts see as `today` when the host sets one, as a command
    /// line does; otherwise the manifest's `project.today` (SPEC §4.4).
    /// [`Durability::MEDIUM`].
    pub today: Option<Date>,
    /// The limits of evaluation. [`Durability::HIGH`].
    pub limits: Limits,
    /// In the world of a live presentation's runtime, the values it
    /// renders live regions at (SPEC §10.6): each region renders at those
    /// values alone, without samples or an overflow check, so that an
    /// input event evaluates, styles and lays out only what the region
    /// changes. `None`, the default, in every other world.
    /// [`Durability::LOW`].
    #[default]
    #[returns(ref)]
    pub live: Option<crate::live::RuntimeValues>,
    /// In the world of a live presentation's runtime, the slide whose live
    /// regions it renders, with what is frozen around them (SPEC §10.6,
    /// "Update path"): the document holds that slide alone, its regions
    /// rendered at the values of [`Project::live`] by their functions
    /// alone, and Resolve gives the deck's resolution as it was, so that a
    /// change of live values runs no stage over the rest of the deck.
    /// `None`, the default, in every other world. [`Durability::MEDIUM`]:
    /// it changes only when the runtime renders on another slide, so that a
    /// change of values alone ([`Project::live`]) leaves the evaluation as
    /// it was.
    #[default]
    #[returns(ref)]
    pub live_scope: Option<Arc<crate::live::RegionScope>>,
    /// Whether DOCX builds write the remarks in the sources as Word
    /// comments (SPEC §12.5), which a build asks for. `false`, the default,
    /// writes none. No other target reads it. [`Durability::LOW`].
    #[default]
    pub comments: bool,
    /// The first-party components the compiler carries as packages (SPEC
    /// §3.4, D-1588-1), whose files the host puts in the world under their
    /// roots ([`crate::package::served_root`]: `@exam`) and keeps there,
    /// each with the names of the elements its content files declare,
    /// which a project that does not declare it is told to declare it by
    /// without its files being parsed ([`crate::package::undeclared_bundled`],
    /// #1623). Empty, the default, in a world without them.
    /// [`Durability::HIGH`].
    #[default]
    #[returns(ref)]
    pub bundled: BTreeMap<crate::project::ComponentName, EcoVec<Name>>,
}

/// A content (`.fol`) or stylesheet (`.fsty`) file.
#[salsa::input(debug)]
pub struct SourceFile {
    /// Where the file is in the project. Never changes.
    #[returns(ref)]
    pub path: ProjectPath,
    /// The file's text and syntax tree. [`Durability::LOW`].
    #[returns(ref)]
    pub source: Source,
}

/// An image or data file.
#[salsa::input(debug)]
pub struct DataFile {
    /// Where the file is in the project. Never changes.
    #[returns(ref)]
    pub path: ProjectPath,
    /// The file id that diagnostics point into it by, for a text data file
    /// (CSV, JSON, TOML, YAML, BibTeX or plain text) while fewer than half
    /// the world's ids are taken. Never changes.
    #[returns(copy)]
    pub id: Option<FileId>,
    /// The file's contents, read on demand when they are on disk.
    /// [`Durability::LOW`].
    #[returns(ref)]
    pub content: FileContent,
}

impl DataFile {
    /// The file's contents, read from disk if no query has read them yet;
    /// empty when they cannot be read, which [`data_file`] reports.
    pub fn bytes(self, db: &dyn Db) -> &Bytes {
        static EMPTY: LazyLock<Bytes> = LazyLock::new(|| Bytes::from(Vec::new()));
        self.content(db).load().unwrap_or(&EMPTY)
    }
}

/// The contents of an image or data file: bytes the host set, or a file on
/// disk, read the first time a query asks for it and then kept, so that the
/// queries of a revision agree on it (SPEC §12.1). A file that changes on
/// disk is seen when the host sets a new content, as a watcher does on a
/// file-system event. Cheap to clone: clones share what was read.
#[derive(Clone)]
pub struct FileContent(Arc<Content>);

enum Content {
    Bytes(Bytes),
    Disk {
        path: PathBuf,
        /// The directory the file must still be in, by canonical path,
        /// when it is read.
        within: Option<PathBuf>,
        read: OnceLock<Result<Bytes, EcoString>>,
    },
}

impl FileContent {
    /// Contents the host has in memory.
    pub fn new(bytes: impl Into<Bytes>) -> Self {
        Self(Arc::new(Content::Bytes(bytes.into())))
    }

    /// The contents of a file on disk, not read until a query asks for
    /// them.
    pub fn on_disk(path: impl Into<PathBuf>) -> Self {
        Self(Arc::new(Content::Disk {
            path: path.into(),
            within: None,
            read: OnceLock::new(),
        }))
    }

    /// The contents of a file on disk, not read until a query asks for
    /// them, and then read only if the file, links resolved, is still
    /// inside `root`, a canonical path: a file of the project that was
    /// replaced by a link to somewhere else meanwhile is not read (SPEC
    /// §12.1, §14.3).
    pub fn in_project(path: impl Into<PathBuf>, root: impl Into<PathBuf>) -> Self {
        Self(Arc::new(Content::Disk {
            path: path.into(),
            within: Some(root.into()),
            read: OnceLock::new(),
        }))
    }

    /// The bytes, read from disk on the first call; `None` when the file
    /// cannot be read.
    pub fn load(&self) -> Option<&Bytes> {
        self.try_load().ok()
    }

    /// The bytes, read from disk on the first call, or why the file cannot
    /// be read.
    pub fn try_load(&self) -> Result<&Bytes, &EcoString> {
        match &*self.0 {
            Content::Bytes(bytes) => Ok(bytes),
            Content::Disk { path, within, read } => read
                .get_or_init(|| {
                    if let Some(root) = within {
                        let canonical = path.canonicalize().map_err(|e| eco_format!("{e}"))?;
                        if !canonical.starts_with(root) {
                            return Err("it leads outside the project".into());
                        }
                    }
                    std::fs::read(path)
                        .map(Bytes::from)
                        .map_err(|e| eco_format!("{e}"))
                })
                .as_ref(),
        }
    }

    /// What reading gave, without reading: `None` when the contents are on
    /// disk and nothing has asked for them yet.
    pub fn loaded(&self) -> Option<Result<&Bytes, &EcoString>> {
        match &*self.0 {
            Content::Bytes(bytes) => Some(Ok(bytes)),
            Content::Disk { read, .. } => read.get().map(Result::as_ref),
        }
    }

    /// The file on disk the contents come from, if they do.
    pub fn disk_path(&self) -> Option<&PathBuf> {
        match &*self.0 {
            Content::Bytes(_) => None,
            Content::Disk { path, .. } => Some(path),
        }
    }
}

impl Debug for FileContent {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match &*self.0 {
            Content::Bytes(bytes) => bytes.fmt(f),
            Content::Disk { path, read, .. } => match read.get() {
                Some(Ok(bytes)) => write!(f, "{bytes:?} from {}", path.display()),
                Some(Err(e)) => write!(f, "unreadable {}: {e}", path.display()),
                None => write!(f, "unread {}", path.display()),
            },
        }
    }
}

/// One output of a project: its target, its variant, or none when the
/// manifest declares no variants, and its shuffled version, or
/// none when the manifest declares no versions (SPEC §6.4).
///
/// A build may also be a layout pass of the page-number fixpoint (SPEC
/// §2.3): the same output, with its page-number references set to the
/// page numbers of the pass before ([`crate::resolve::page_refs`]). The
/// build itself is made with [`Build::new`] and has no pass.
///
/// A build of slides may also be one step of its deck (SPEC §10.1, §10.4):
/// the same output with each slide at that step ([`Build::step`]), which
/// the PDF writer lays out for its step pages. Every stage before Step
/// styling is the build's own ([`Build::base`]).
#[salsa::interned(debug, constructor = with_all)]
pub struct Build<'db> {
    #[returns(copy)]
    pub project: Project,
    #[returns(copy)]
    pub target: Target,
    #[returns(ref)]
    pub variant: Option<Name>,
    /// The shuffled version; `None` for a project without
    /// versions.
    #[returns(ref)]
    pub version: Option<Name>,
    /// For a layout pass, the page numbers it sets its page-number
    /// references with; `None` for the build itself. For a deck of a
    /// handout ([`Build::deck`]), the handout's numbers of what its slides
    /// refer to, which it shows without settling any of its own
    /// ([`Build::handout_deck_step`]).
    #[returns(ref)]
    pub pass: Option<crate::resolve::PageNumbers>,
    /// For a step of a deck, the step each slide is at: that of the step
    /// number, or the slide's last where it has fewer; [`HANDOUT`] for the
    /// last step of every slide as a handout shows it (SPEC §10.4).
    /// `None` for the build itself.
    #[returns(copy)]
    pub step: Option<u32>,
    /// For a sample page of a deck, the sample each live region shows
    /// (SPEC §10.6): the slide's sample of that number, counted across its
    /// regions from 1, or the defaults where it has fewer. Unlike a step,
    /// it is part of the build's own identity ([`Build::base`] keeps it):
    /// Select keeps the region's rendering at the sample, so every stage
    /// after Style is the sample's own. `None` for the defaults.
    #[returns(copy)]
    pub sample: Option<u32>,
    /// Whether the build is styled without its target's overlays: `@target`
    /// blocks and content's target-scoped rules, overrides and hints apply
    /// to no target (SPEC §6.1). A numbering group's common tree is counted
    /// on such builds of its variants ([`Build::without_target_overlays`]);
    /// every other build has its target's overlays.
    #[returns(copy)]
    pub untargeted: bool,
    /// Whether the build is the deck of a handout (SPEC §10.4, §11.3): a
    /// build whose `presentation` is `handout`, split into its slides as a
    /// deck is, so that the handout can show a picture of each
    /// ([`Build::deck_of_handout`]). It is styled as a deck, and counts as
    /// the handout does. `false` for every other build.
    #[returns(copy)]
    pub deck: bool,
    /// Whether the build shows, for an editor, what its variant hides
    /// (SPEC §12.4, D-153-1): Select keeps what `display: none`, `display:
    /// hidden`, `display: space` and variant conditions leave out
    /// and lists it
    /// ([`crate::pipeline::Selected::ghosts`]), and the build is counted
    /// and its references resolved as the build without it is
    /// ([`Build::without_ghosts`]). No output is written from such a build,
    /// and the leak check never reads one. `false` for every other build.
    #[returns(copy)]
    pub ghosts: bool,
    /// For the deck of a PPTX build, the dynamic elements PowerPoint plays
    /// by time ([`Played`], SPEC §10.5): each starts in its first state, and
    /// its slide has a step for each moment its states restyle others.
    /// `None` for every other build, whose dynamic elements are all in their
    /// static states.
    #[returns(ref)]
    pub played: Option<Played>,
}

/// What of a deck's dynamic elements PowerPoint plays by time (SPEC §10.5,
/// §11.3, D-1712-2).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Played {
    /// The dynamic elements it plays, in document order.
    pub plays: EcoVec<Location>,
    /// The elements that their states restyle in a way it does not play,
    /// which are as the elements' static states have them.
    pub still: EcoVec<Location>,
}

/// The [`Build::step`] of a deck as a handout shows it: every slide at its
/// last step, with what `handout: keep` keeps (SPEC §10.4).
pub const HANDOUT: u32 = u32::MAX;

impl<'db> Build<'db> {
    /// The path of the project file a span is in, or the entry file's.
    pub(crate) fn file_of(self, db: &dyn Db, span: Span) -> ProjectPath {
        let project = self.project(db);
        path_of(db, project, span).unwrap_or_else(|| project.manifest(db).project.entry.v.clone())
    }

    /// The build of a project's output for a target and a variant.
    /// It has no version; see [`Build::versioned`].
    pub fn new(db: &'db dyn Db, project: Project, target: Target, variant: Option<Name>) -> Self {
        Self::with_pass(db, project, target, variant, None, None)
    }

    /// The build of a layout pass of the page-number fixpoint (SPEC §2.3),
    /// or with no pass, the build itself.
    pub fn with_pass(
        db: &'db dyn Db,
        project: Project,
        target: Target,
        variant: Option<Name>,
        version: Option<Name>,
        pass: Option<crate::resolve::PageNumbers>,
    ) -> Self {
        Self::with_all(
            db, project, target, variant, version, pass, None, None, false, false, false, None,
        )
    }

    /// The build of one step of the deck of `self`, a build itself
    /// ([`Build::step`]).
    pub fn with_step(self, db: &'db dyn Db, step: u32) -> Self {
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            None,
            Some(step),
            self.sample(db),
            self.untargeted(db),
            self.deck(db),
            self.ghosts(db),
            self.played(db).clone(),
        )
    }

    /// The build of a layout pass of `self` (SPEC §2.3), which keeps its
    /// sample ([`Build::sample`]).
    pub fn pass_of(self, db: &'db dyn Db, pass: crate::resolve::PageNumbers) -> Self {
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            Some(pass),
            None,
            self.sample(db),
            self.untargeted(db),
            self.deck(db),
            self.ghosts(db),
            self.played(db).clone(),
        )
    }

    /// The build of one sample page of the deck of `self` (SPEC §10.6), a
    /// build itself ([`Build::sample`]), at no step.
    pub fn with_sample(self, db: &'db dyn Db, sample: u32) -> Self {
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            None,
            None,
            Some(sample),
            self.untargeted(db),
            self.deck(db),
            self.ghosts(db),
            self.played(db).clone(),
        )
    }

    /// The build with no sample: the defaults, which a sample's build is
    /// styled as, since every rendering is in the document it styles.
    pub fn without_sample(self, db: &'db dyn Db) -> Self {
        if self.sample(db).is_none() {
            return self;
        }
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            self.pass(db).clone(),
            self.step(db),
            None,
            self.untargeted(db),
            self.deck(db),
            self.ghosts(db),
            self.played(db).clone(),
        )
    }

    /// The build of a deck that plays some of its dynamic elements by time
    /// ([`Build::played`]), or, with `None`, none of them.
    pub fn with_played(self, db: &'db dyn Db, played: Option<Played>) -> Self {
        if *self.played(db) == played {
            return self;
        }
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            self.pass(db).clone(),
            self.step(db),
            self.sample(db),
            self.untargeted(db),
            self.deck(db),
            self.ghosts(db),
            played,
        )
    }

    /// The build of one shuffled version (SPEC §6.4): a
    /// project's output for a target, a variant and a version.
    pub fn versioned(
        db: &'db dyn Db,
        project: Project,
        target: Target,
        variant: Option<Name>,
        version: Option<Name>,
    ) -> Self {
        Self::with_pass(db, project, target, variant, version, None)
    }

    /// The build that a layout pass or a step is of, or the build itself;
    /// a sample's build keeps its sample.
    pub fn base(self, db: &'db dyn Db) -> Self {
        if self.pass(db).is_none() && self.step(db).is_none() {
            return self;
        }
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            None,
            None,
            self.sample(db),
            self.untargeted(db),
            self.deck(db),
            self.ghosts(db),
            self.played(db).clone(),
        )
    }

    /// What tells the builds of one deck from those of another that plays
    /// more or less ([`Build::played`]): the build with no pass, step or
    /// sample, for [`crate::diag::ReportedShown`].
    pub fn shown_id(self, db: &'db dyn Db) -> salsa::Id {
        use salsa::plumbing::AsId;
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            None,
            None,
            None,
            self.untargeted(db),
            false,
            self.ghosts(db),
            self.played(db).clone(),
        )
        .as_id()
    }

    /// The build styled without its target's overlays (SPEC §6.1), as a
    /// numbering group's common tree is: its base build ([`Build::base`])
    /// with [`Build::untargeted`] set. Nothing of it may depend on a
    /// format, so its target is fixed, PDF, and every target of a variant
    /// whose common tree needs it shares it, but for a live build, whose
    /// Select keeps what `visibility: hidden` hides
    /// ([`crate::variants::common::common_build`]).
    pub fn without_target_overlays(self, db: &'db dyn Db) -> Self {
        let base = self.base(db);
        if base.untargeted(db) {
            return base;
        }
        Self::with_all(
            db,
            base.project(db),
            match base.target(db) {
                Target::Live => Target::Live,
                _ => Target::Pdf,
            },
            base.variant(db).clone(),
            base.version(db).clone(),
            None,
            None,
            base.sample(db),
            true,
            base.deck(db),
            false,
            None,
        )
    }

    /// The deck of a handout ([`Build::deck`]): the build itself, or that
    /// of its pass or step, split into its slides as a deck is, at no pass
    /// and no step.
    pub fn deck_of_handout(self, db: &'db dyn Db) -> Self {
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            None,
            None,
            self.sample(db),
            self.untargeted(db),
            true,
            self.ghosts(db),
            self.played(db).clone(),
        )
    }

    /// The step `step` of the deck of a handout ([`Build::deck_of_handout`])
    /// whose page-number references show `pages`, the handout's own
    /// numbers: a slide's reference shows the handout's page, and the deck
    /// settles none of its own.
    pub fn handout_deck_step(
        self,
        db: &'db dyn Db,
        pages: Option<crate::resolve::PageNumbers>,
        step: u32,
    ) -> Self {
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            pages,
            Some(step),
            self.sample(db),
            self.untargeted(db),
            true,
            self.ghosts(db),
            self.played(db).clone(),
        )
    }

    /// The build a deck of a handout is of ([`Build::deck`]), or the build
    /// itself: the handout, at the deck's pass and step.
    pub fn without_deck(self, db: &'db dyn Db) -> Self {
        if !self.deck(db) {
            return self;
        }
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            self.pass(db).clone(),
            self.step(db),
            self.sample(db),
            self.untargeted(db),
            false,
            self.ghosts(db),
            self.played(db).clone(),
        )
    }

    /// The build that shows, for an editor, what `self` hides
    /// ([`Build::ghosts`]).
    pub fn with_ghosts(self, db: &'db dyn Db) -> Self {
        self.ghosted(db, true)
    }

    /// The build without what [`Build::with_ghosts`] shows, or the build
    /// itself.
    pub fn without_ghosts(self, db: &'db dyn Db) -> Self {
        if !self.ghosts(db) {
            return self;
        }
        self.ghosted(db, false)
    }

    fn ghosted(self, db: &'db dyn Db, ghosts: bool) -> Self {
        Self::with_all(
            db,
            self.project(db),
            self.target(db),
            self.variant(db).clone(),
            self.version(db).clone(),
            self.pass(db).clone(),
            self.step(db),
            self.sample(db),
            self.untargeted(db),
            self.deck(db),
            ghosts,
            self.played(db).clone(),
        )
    }

    /// Whether the build is a layout pass of the page-number fixpoint, a
    /// step of a deck or a sample page's, whose diagnostics are those of
    /// the build it is of ([`Build::base`], [`Build::without_sample`]). The
    /// stages whose diagnostics depend on the text of page-number
    /// references, on the step or on the sample, the paragraph and page
    /// builders, report nothing for such a build.
    pub fn is_pass(self, db: &'db dyn Db) -> bool {
        self.pass(db).is_some() || self.step(db).is_some() || self.sample(db).is_some()
    }
}

/// The contents of a file, cheap to clone.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct Bytes(Arc<[u8]>);

impl Bytes {
    /// The bytes, shared rather than copied.
    pub fn shared(&self) -> Arc<[u8]> {
        self.0.clone()
    }
}

impl Deref for Bytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl From<Vec<u8>> for Bytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes.into())
    }
}

impl From<&[u8]> for Bytes {
    fn from(bytes: &[u8]) -> Self {
        Self(bytes.into())
    }
}

impl Debug for Bytes {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Bytes({})", self.0.len())
    }
}

/// How the host runs a build, which decides what an unpinned input costs:
/// a system font that `folio.lock` does not lock is allowed while
/// watching, a warning in a build, and an error in a CI build or with
/// strict formatting (SPEC §2.4).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum BuildMode {
    /// Watch mode and previews: output is not kept.
    Watch,
    /// A build that writes output.
    #[default]
    Build,
    /// A build on a CI server, which must be reproducible.
    Ci,
}

/// A file that a source names literally, by an import, an include or a
/// stylesheet `@import`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Dependency {
    /// The file, resolved against the importing file's directory.
    pub path: ProjectPath,
    /// The path's string in the importing file.
    pub span: Span,
}

/// What the build query ([`build_output`]) produces: what a build reads,
/// checked. The stages that turn it into output are queries of their own
/// (see [`crate::pipeline`]).
///
/// Every file a build reads, sources and the data files and images that
/// evaluation reads too, is reported as a [`Read`] by the query that reads
/// it; collect them with `accumulated::<Read>` on the query that compiles
/// the build.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct BuildOutput {
    /// The source files the build read, in the order they were found. A
    /// watcher recompiles when one of them changes.
    pub sources: EcoVec<ProjectPath>,
}

/// How a build reads a file.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum FileKind {
    /// A content file (`.fol`): the entry file, or one imported or
    /// included.
    Content,
    /// A stylesheet (`.fsty`): the project's, a variant's, or one imported.
    Stylesheet,
    /// A file read as data or text, by `read`, `json`, `csv` or `toml`.
    Data,
    /// An image, named by an `image` element.
    Image,
    /// A PowerPoint template, named by a slide master's `pptx-template`
    /// (SPEC §11.3), or a Word template, named by the document's
    /// `docx-template` (SPEC §11.2).
    Template,
}

/// A file that a build read, or tried to read: a file named but missing is
/// listed too, so that a watcher rebuilds when it appears.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct FileRead {
    /// Where the file is in the project.
    pub path: ProjectPath,
    /// How the build reads it.
    pub kind: FileKind,
}

/// A file read as reported by a query: the salsa accumulator that
/// [`report_read`] adds to. Like diagnostics, reads are stored with the
/// memo of the query that made them, so a query that is not re-run keeps
/// them.
#[salsa::accumulator]
#[derive(Debug)]
pub struct Read(pub FileRead);

/// Reports that the running query read, or tried to read, a file.
///
/// # Panics
///
/// Panics when no query is running.
pub fn report_read(db: &dyn Db, path: ProjectPath, kind: FileKind) {
    use salsa::Accumulator;
    Read(FileRead { path, kind }).accumulate(db);
}

/// Why the host could not take a `.fol` or `.fsty` file of the project as
/// a source ([`Project::unreadable`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Unreadable {
    /// Its bytes are not UTF-8 text.
    NotUtf8,
    /// It is a symbolic link that leads out of the project.
    LinkOutOfProject,
    /// It could not be read; the system's reason.
    Io(EcoString),
    /// It is the output of a build of the project, which the build names
    /// (`markscheme, pdf`): no build reads a file that a build writes
    /// over (SPEC §12.1).
    Output(EcoString),
}

impl Unreadable {
    /// How to fix it, if there is a hint.
    pub fn hint(&self) -> Option<&'static str> {
        match self {
            Self::NotUtf8 => Some("save the file as UTF-8; Folio reads sources only in UTF-8"),
            Self::LinkOutOfProject => Some("Folio reads files only inside the project directory"),
            Self::Io(_) => None,
            Self::Output(_) => Some(
                "the project's builds write that file, replacing it each time: keep the file \
                 a build reads elsewhere, or change `[output] path` in folio.toml",
            ),
        }
    }
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotUtf8 => f.write_str("it is not UTF-8 text"),
            Self::LinkOutOfProject => f.write_str("it is a link that leads out of the project"),
            Self::Io(why) => f.write_str(why),
            Self::Output(build) => write!(f, "it is an output of this project ({build})"),
        }
    }
}

/// What to say of a source that a build names but the project does not
/// have: the message, and a hint if there is one. Says why when the host
/// found the file but could not take it ([`Project::unreadable`]).
pub fn missing_source(
    db: &dyn Db,
    project: Project,
    path: &ProjectPath,
) -> (EcoString, Option<&'static str>) {
    let Some(why) = project.unreadable(db).get(path) else {
        return (
            eco_format!("file `{}` not found", path.as_str()),
            Some("Folio reads `.fol` and `.fsty` files inside the project"),
        );
    };
    let message = match why {
        Unreadable::Output(build) => eco_format!(
            "`{}` is an output of this project ({build}), so no build can read it",
            path.as_str()
        ),
        _ => eco_format!("cannot read `{}`: {why}", path.as_str()),
    };
    (message, why.hint())
}

/// The source file at a path, if the project has one.
///
/// Re-runs when a file is added or removed, but returns the same file for
/// paths that still exist, so queries that look files up are cut off.
#[salsa::tracked(returns(copy))]
pub fn source_file(db: &dyn Db, project: Project, path: ProjectPath) -> Option<SourceFile> {
    project.sources(db).get(&path).copied()
}

/// The path of the project's file a span is in; `None` for a span in no
/// file of the project, such as one in a package.
pub(crate) fn path_of(db: &dyn Db, project: Project, span: Span) -> Option<ProjectPath> {
    let id = span.id()?;
    project
        .sources(db)
        .iter()
        .find(|(_, file)| file.source(db).id() == id)
        .map(|(path, _)| path.clone())
}

/// The data file at a path, if the project has one and it can be read.
/// Reads it if no query has yet (SPEC §12.1), and reports a file that
/// cannot be read, which is then not found.
#[salsa::tracked(returns(copy))]
pub fn data_file(db: &dyn Db, project: Project, path: ProjectPath) -> Option<DataFile> {
    let file = project.files(db).get(&path).copied()?;
    if let Err(why) = file.content(db).try_load() {
        diag::report(
            db,
            Diagnostic::error(
                DiagSpan::detached(),
                eco_format!("cannot read `{}`: {why}", path.as_str()),
            ),
        );
        return None;
    }
    Some(file)
}

/// The files a source names literally: string paths of `#import` and
/// `#include` in content, and of `@import` in stylesheets. These are all the
/// files it imports or includes, because evaluation accepts only literal
/// paths there (SPEC §4.4); packages (`@scope/name`) resolve through the
/// lockfile.
///
/// Spans are numbers in the syntax tree, not offsets, and an incremental
/// reparse renumbers only the block it reparses. An edit outside the blocks
/// that hold imports therefore gives an equal result, and the queries that
/// depend on it are not re-run.
#[salsa::tracked(returns(ref))]
pub fn dependencies(db: &dyn Db, file: SourceFile) -> EcoVec<Dependency> {
    let path = file.path(db);
    let mut deps = EcoVec::new();
    for_each_import(file.source(db).root(), &mut |text, span| {
        if let Some(path) = path.join(text) {
            deps.push(Dependency { path, span });
        }
    });
    deps
}

/// Reports the syntax errors and warnings of a source, and the literal
/// import paths in it that leave the project.
///
/// A language server collects them for one file with
/// `check_source::accumulated::<Reported>(db, file)`.
#[salsa::tracked]
pub fn check_source(db: &dyn Db, file: SourceFile) {
    let path = file.path(db);
    let root = file.source(db).root();
    let (errors, warnings) = root.errors_and_warnings();
    for diag in errors.into_iter().chain(warnings) {
        diag::report(db, diag.into());
    }
    // In stylesheets `/*{` is an ordinary comment.
    if path.extension() != Some("fsty") {
        report_unclosed_passages(db, file.source(db));
    }
    for_each_import(root, &mut |text, span| {
        if path.join(text).is_none() {
            diag::report(
                db,
                Diagnostic::error(span, eco_format!("`{text}` is not a path in the project"))
                    .with_hint("Folio reads files only inside the project directory"),
            );
        }
    });
}

/// Warns at each `/*{` of a source that starts a remark's passage nothing
/// ends (SPEC §12.5, #1540). Since remarks (D-173-1), a block comment in
/// markup whose text starts with `{` reads so: its text becomes markup and
/// its `*/` an error. Where a `*/` follows in the same node with no `/*`
/// before it, the warning offers the fix that makes it a block comment
/// again, a space after `/*`. Not for stylesheets or code, where `/*{` is a
/// comment.
fn report_unclosed_passages(db: &dyn Db, source: &Source) {
    let text = source.text();
    if !text.contains("/*{") {
        return;
    }
    let found = folio_syntax::remark::remarks(source.root(), text);
    let root = folio_syntax::LinkedNode::new(source.root());
    for stray in &found.stray {
        if text.get(stray.clone()) != Some("/*{") {
            continue;
        }
        // In code `/*{` opens a block comment, which only the end of the
        // text leaves open, in a code block the parser reports unclosed:
        // the parser's errors speak for a `/*{` there.
        if stray.end == text.len() && !source.root().errors_and_warnings().0.is_empty() {
            continue;
        }
        let Some(opener) = root.leaf_at(stray.start + 1, folio_syntax::Side::After) else {
            continue;
        };
        let span = DiagSpan::from_range(source.id(), stray.clone());
        let mut warning =
            Diagnostic::warning(span, "`/*{` starts a remark's passage, and nothing ends it")
                .with_code("unclosed-passage")
                .with_hint(
                    "a passage ends with `}?`, `}!` or `}✓` and its remark's text, \
             or with `}<name>*/`; a block comment whose text starts with `{` \
             needs a space after `/*`",
                );
        // Only where the next `*/` would close the comment the fix makes: a
        // `/*` before it would nest and leave it open, and a `*/` in another
        // node (past a formula's `$` or a block's `]`) would take its end.
        let after = &text[stray.end..];
        let closes = after.find("*/").is_some_and(|close| {
            !after[..close].contains("/*")
                && root
                    .leaf_at(stray.end + close + 1, folio_syntax::Side::After)
                    .is_some_and(|end| {
                        end.range().start == stray.end + close
                            && end.parent().map(|p| p.range()) == opener.parent().map(|p| p.range())
                    })
        });
        if closes {
            let at = DiagSpan::from_range(source.id(), stray.start + 2..stray.start + 2);
            warning = warning.with_fix(Fix::replace("Make it a block comment: `/* {`", at, " "));
        }
        diag::report(db, warning);
    }
}

/// Calls `f` with the text and span of every literal import path in a tree.
fn for_each_import(node: &SyntaxNode, f: &mut impl FnMut(&str, Span)) {
    let source = match node.kind() {
        SyntaxKind::ModuleImport => node.cast::<ast::ModuleImport<'_>>().map(|i| i.source()),
        SyntaxKind::ModuleInclude => node.cast::<ast::ModuleInclude<'_>>().map(|i| i.source()),
        SyntaxKind::StyleImport => node
            .cast::<ast::StyleImport<'_>>()
            .and_then(|i| i.path())
            .map(ast::Expr::Str),
        _ => None,
    };
    if let Some(ast::Expr::Str(path)) = source {
        // `@scope/name` is a package, which the lockfile resolves.
        let text = path.get();
        if !text.starts_with('@') {
            f(&text, path.span());
        }
        return;
    }
    for child in node.children() {
        for_each_import(child, f);
    }
}

/// The files of a build, found from its entry file and stylesheets (the
/// project's, then the variant's overlays), and every file they name
/// literally, in the order they were found. Reports the files that are named
/// but not in the project.
#[salsa::tracked(returns(ref))]
pub fn build_files(db: &dyn Db, build: Build<'_>) -> EcoVec<SourceFile> {
    let project = build.project(db);
    let manifest = project.manifest(db);
    let entry = &manifest.project.entry;
    let styles = crate::package::listed_styles(db, project, build.variant(db).clone());

    let mut out = EcoVec::new();
    let mut seen = HashSet::new();
    let mut queue: VecDeque<(ProjectPath, DiagSpan)> = [(entry.v.clone(), entry.span)]
        .into_iter()
        .chain(styles.iter().map(|s| (s.path.clone(), s.span)))
        .collect();
    while let Some((path, span)) = queue.pop_front() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let kind = match path.extension() {
            Some("fsty") => FileKind::Stylesheet,
            _ => FileKind::Content,
        };
        report_read(db, path.clone(), kind);
        let Some(file) = source_file(db, project, path.clone()) else {
            let (message, hint) = missing_source(db, project, &path);
            let mut error = Diagnostic::error(span, message);
            if let Some(hint) = hint {
                error = error.with_hint(hint);
            }
            diag::report(db, error);
            continue;
        };
        out.push(file);
        // A package's stylesheet imports nothing, which the cascade
        // reports (D-2046-1).
        if styles.iter().any(|s| s.package.is_some() && s.path == path) {
            continue;
        }
        for dep in dependencies(db, file) {
            // A package's files are its own (SPEC §3.4, D-1148-1): the
            // project reaches its elements by name, not by path.
            if let Some(package) = crate::package::package_or_bundled_of(db, project, &dep.path)
                && !package.contains(&path)
            {
                diag::report(
                    db,
                    Diagnostic::error(
                        dep.span,
                        eco_format!(
                            "`{}` is a file of package `{}`, which the project cannot import",
                            dep.path.as_str(),
                            package.name
                        ),
                    )
                    .with_hint(
                        "use the package's elements by name, as `callout` or `house.callout`",
                    ),
                );
                continue;
            }
            queue.push_back((dep.path.clone(), dep.span.into()));
        }
    }
    out
}

/// The files whose text a build styles its document by, and the content
/// it reads: [`build_files`], then the default stylesheets of the packages
/// in use, which are the packages' files and not the project's.
pub fn styling_files(db: &dyn Db, build: Build<'_>) -> Vec<SourceFile> {
    let project = build.project(db);
    let sheets = component_host(db, project)
        .iter()
        .flat_map(|host| host.package_sheets())
        .flat_map(|(_, sheets)| sheets)
        .filter_map(|path| source_file(db, project, path.clone()));
    build_files(db, build)
        .iter()
        .copied()
        .chain(sheets)
        .collect()
}

/// The components a project uses, with their templates parsed and names
/// resolved through the lockfile's bindings, or `None` after reporting why
/// they cannot be hosted. A declared component that is not registered is
/// reported as an error ([`crate::component::unhosted`]) while the others
/// are still hosted, so `Some` does not mean that nothing was reported.
///
/// Reads the registry (durable), the manifest and lockfile, and the element
/// declarations of the project's content files, which an edit outside a
/// declaration leaves equal, so such an edit does not re-run it.
/// Where `folio.toml` takes the declaration of a component: the place the
/// fix of a `component-undeclared` error inserts one (D-1557-1). A query
/// of its own, read only where such an error is made, so that the
/// manifest's layout never reaches [`component_host`].
#[salsa::tracked(returns(ref))]
pub fn component_insertion(db: &dyn Db, project: Project) -> Option<crate::project::Insertion> {
    project.manifest(db).components.insert_at.clone()
}

#[salsa::tracked(returns(ref))]
pub fn component_host(db: &dyn Db, project: Project) -> Option<ComponentHost> {
    let components = &project.manifest(db).components;
    for error in crate::component::unhosted(project.components(db), components) {
        // A package declared by version that the host serves (#1387).
        let served = components.declared.iter().any(|decl| {
            decl.name.span == error.span
                && matches!(decl.source, crate::project::ComponentSource::Version(_))
                && crate::package::is_served(db, project, &decl.name.v)
        });
        if !served {
            diag::report(db, error);
        }
    }
    let host = ComponentHost::new(
        project.components(db),
        &project.manifest(db).components,
        &project.lockfile(db).bindings,
    );
    match host {
        Ok(mut host) => {
            // The packages it declares by path (SPEC §3.4, D-1148-1).
            for error in host.with_packages(crate::package::packages(db, project)) {
                diag::report(db, error);
            }
            // The first-party packages it does not declare (D-1588-1).
            host.with_undeclared_packages(crate::package::undeclared_bundled(db, project));
            // The elements the project declares (SPEC §4.3).
            let elements = crate::eval::project_component(db, project);
            if let Some(error) = host.with_project(elements.as_ref()) {
                diag::report(db, error);
            }
            Some(host)
        }
        Err(errors) => {
            for error in errors {
                diag::report(db, error.into());
            }
            None
        }
    }
}

/// Checks what one variant for one target reads: that the manifest declares
/// the variant for the target, the build's files and their syntax, the
/// components, and the fonts its text is set in. Reports the problems it
/// finds.
#[salsa::tracked(returns(ref))]
pub fn build_output(db: &dyn Db, build: Build<'_>) -> BuildOutput {
    let project = build.project(db);
    for diagnostic in check_build(project.manifest(db), build.target(db), build.variant(db)) {
        diag::report(db, diagnostic);
    }
    if let Some(diagnostic) = check_version(project.manifest(db), build.version(db)) {
        diag::report(db, diagnostic);
    }
    for diagnostic in project
        .manifest(db)
        .not_implemented(build.variant(db).as_ref())
    {
        diag::report(db, diagnostic);
    }

    let files = build_files(db, build);
    for file in styling_files(db, build) {
        check_source(db, file);
    }
    component_host(db, project);
    // What the components in use find wrong in each other's declarations
    // (a unit registry's clashes), whether or not the build reads them.
    crate::components_cx::check_components(db, project);
    crate::fonts::check_fonts(db, build);
    crate::lint::check_lints(db, build);

    BuildOutput {
        sources: files.iter().map(|f| f.path(db).clone()).collect(),
    }
}

/// Checks that the manifest declares a build's version. A build without a
/// version is allowed in a project with versions: it keeps the source order
/// (`version` is `none`), as the editor's checks and preview build it.
fn check_version(manifest: &Manifest, version: &Option<Name>) -> Option<Diagnostic> {
    let name = version.as_ref()?;
    let versions = &manifest.project.versions;
    if versions.iter().any(|v| &v.v == name) {
        return None;
    }
    let diag = Diagnostic::error(
        DiagSpan::detached(),
        eco_format!("no version `{name}` is declared"),
    );
    Some(if versions.is_empty() {
        diag.with_hint("declare versions in `[project]`, as `versions = [\"A\", \"B\"]`")
    } else {
        let names: Vec<String> = versions.iter().map(|v| format!("`{}`", v.v)).collect();
        diag.with_hint(eco_format!("the manifest declares {}", names.join(", ")))
    })
}

/// The variant of a build, if the manifest declares it.
fn declared_variant<'a>(
    manifest: &'a Manifest,
    variant: Option<&Name>,
) -> Option<&'a crate::project::Variant> {
    let variant = variant?;
    manifest.variants.iter().find(|v| &v.name.v == variant)
}

/// Checks that the manifest declares a build's variant, and that the variant
/// is built for the target.
fn check_build(manifest: &Manifest, target: Target, variant: &Option<Name>) -> EcoVec<Diagnostic> {
    let declared = || -> EcoString {
        let names: Vec<String> = manifest
            .variants
            .iter()
            .map(|v| format!("`{}`", v.name.v))
            .collect();
        eco_format!("the manifest declares {}", names.join(", "))
    };
    let Some(name) = variant else {
        if manifest.variants.is_empty() {
            return EcoVec::new();
        }
        return EcoVec::from([Diagnostic::error(
            DiagSpan::detached(),
            "no variant was chosen, but the manifest declares variants",
        )
        .with_hint(declared())]);
    };
    let Some(decl) = declared_variant(manifest, Some(name)) else {
        let mut diag = Diagnostic::error(
            DiagSpan::detached(),
            eco_format!("no variant `{name}` is declared"),
        );
        if !manifest.variants.is_empty() {
            diag = diag.with_hint(declared());
        }
        return EcoVec::from([diag]);
    };
    if decl.targets.iter().any(|t| t.v == target) {
        return EcoVec::new();
    }
    let span = decl.targets.first().map_or(decl.name.span, |t| t.span);
    EcoVec::from([Diagnostic::error(
        span,
        eco_format!("variant `{name}` is not built for {target}"),
    )
    .with_hint(eco_format!("add `\"{target}\"` to its `targets`"))])
}
