//! The world: everything a compilation reads, held in the query database.

use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Debug, Display, Formatter};
use std::io;
use std::num::NonZeroU16;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use ecow::{EcoString, EcoVec};
use folio_component::{Component, Name, Registry, Target};
use folio_core::db::{
    BuildMode, Bytes, DataFile, Durability, FileContent, FileRead, Project, SourceFile, Unreadable,
};
use folio_core::eval::Limits;
use folio_core::project::{
    Date, FormattingMode, Lockfile, Manifest, OfficeMode, ProjectError, ProjectPath, Spanned,
};
use folio_fonts::{FontCache, FontFile, FontHash, FontSettings, SystemFont};
use folio_syntax::{FileId, Lines, NodeId, NodeIds, Source, Span};
use salsa::Setter;

use crate::diag::Files;

/// Everything a compilation reads: the manifest and lockfile, sources, data
/// files, fonts and components (SPEC §2.2). It owns the query database that
/// memoises the compile stages, so compiling again after an edit re-runs only
/// what the edit affects (SPEC §2.3).
///
/// A clone is a handle on the same database, cheap to make, which can compile
/// on another thread while this one waits for edits. An edit (any method
/// that takes `&mut self`) first cancels the compilations still running on
/// other handles, which then return [`Cancelled`](crate::Cancelled), and
/// waits until every other handle is dropped. A host that keeps a handle
/// must drop it once its compilation returns, or the next edit waits for
/// ever.
///
/// A source's file id is assigned when its path is set, and freed when the
/// source is removed. A text data file (CSV, JSON, TOML, YAML, BibTeX or
/// plain text) gets one too when it is added, so that errors can point into
/// it, while fewer than half the ids are taken. Ids are new until about 65,000 have been given out,
/// and then freed ones are given out again, so a world that sees any number
/// of paths over its life never runs out of them. The
/// diagnostics of a compilation therefore stay valid until a source is
/// removed: resolve them first, or against a [`Snapshot`], which keeps the
/// files as they were and holds no handle on the database.
/// [`World::MANIFEST`] and [`World::LOCKFILE`] are reserved.
///
/// The world also gives every node of its sources a [`NodeId`] that lasts
/// across edits ([`World::node_id`], SPEC §12.4). Node ids are kept beside
/// the query database, not in it, so no compilation reads them.
#[derive(Clone)]
pub struct World {
    db: Database,
    project: Project,
    ids: Arc<FileIds>,
    /// The identities of the sources' nodes: made the first time a host
    /// asks for one, and kept up by every edit from then on, so that a world
    /// nobody asks, as in a one-shot build, pays nothing for them (#358).
    nodes: Arc<OnceLock<NodeIds>>,
    /// The text of `folio.toml` and of `folio.lock`, which diagnostics
    /// point into.
    manifest_text: Lines<String>,
    lockfile_text: Option<Lines<String>>,
    /// The content file built in place of `project.entry`, if one was
    /// chosen ([`World::set_entry`]).
    entry: Option<ProjectPath>,
    /// The bytes before the text of each source read from disk that start
    /// with some: a byte order mark, which the loader leaves out of the
    /// text ([`Files::text_start`]). A data file's mark is not kept here:
    /// it is read from the file's contents, which the readers took it out
    /// of (#623).
    text_starts: Arc<BTreeMap<FileId, usize>>,
    /// In a long-lived world, what the last compilation of each build that
    /// did not panic gave, shared by every handle.
    kept: Option<Arc<Kept>>,
    /// Whether alt text is required, as `--strict-a11y` asks (SPEC §9.4,
    /// §11.1); [`World::set_strict_a11y`].
    strict_a11y: bool,
    /// Where the world takes fonts from besides the bundled and project
    /// fonts ([`WorldBuilder::font_settings`]).
    font_settings: FontSettings,
    /// The roots of the packages the host served through
    /// [`crate::served::serve`], each until a store or folder holds files
    /// under it: the files there are the host's, not a store's or a
    /// folder's (#1466).
    served_roots: Arc<BTreeSet<String>>,
    /// The roots of the first-party components the compiler carries as
    /// packages ([`WorldBuilder::bundled_packages`]), whose files nothing
    /// changes.
    bundled_roots: Arc<BTreeSet<String>>,
}

/// What a long-lived world keeps of each build ([`WorldBuilder::long_lived`]),
/// to answer with when compiling it panics, and what the first panic in a
/// query of the current revision said.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    builds: Mutex<HashMap<KeptBuild, Last>>,
    /// The revision of the first panic in a query recorded, and what it
    /// said: salsa tells the builds that waited for the query only that it
    /// panicked, so they name the cause from here.
    panic: Mutex<Option<(salsa::Revision, EcoString)>>,
    /// Notified when a panic is recorded.
    panicked: Condvar,
}

/// The build [`Kept`] keeps what it gave: its variant, its shuffled version and its target.
pub(crate) type KeptBuild = (Option<Name>, Option<Name>, Target);

/// What the last compilation or check of a build that did not panic gave.
#[derive(Debug, Clone, Default)]
pub(crate) struct Last {
    /// Its sources, as [`Compiled::sources`](crate::Compiled::sources).
    pub sources: EcoVec<ProjectPath>,
    /// Its files, as [`Compiled::files`](crate::Compiled::files).
    pub files: EcoVec<FileRead>,
    /// The last output it compiled to: kept across compilations without
    /// output.
    pub output: Option<Bytes>,
}

impl Kept {
    /// What the last compilation or check of a build that did not panic
    /// gave.
    pub(crate) fn get(&self, build: &KeptBuild) -> Last {
        self.lock().get(build).cloned().unwrap_or_default()
    }

    /// Updates what is kept of a build, and forgets the builds of variants
    /// and versions that the manifest no longer declares, given the builds
    /// it declares now. A build without a variant or version is kept, as is
    /// a target the manifest does not declare, since a host may compile it
    /// all the same; there are few of them.
    pub(crate) fn update(
        &self,
        build: KeptBuild,
        builds: &[crate::BuildKey],
        f: impl FnOnce(&mut Last),
    ) {
        let mut kept = self.lock();
        let last = kept.remove(&build).unwrap_or_default();
        retain(&mut kept, builds);
        f(kept.entry(build).or_insert(last));
    }

    /// Forgets the builds of variants and versions that the manifest no
    /// longer declares, given the builds it declares now.
    pub(crate) fn forget(&self, builds: &[crate::BuildKey]) {
        retain(&mut self.lock(), builds);
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<KeptBuild, Last>> {
        // Each update is one call that does not panic.
        self.builds.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records what a panic in a query of a revision said, unless a panic
    /// of that revision was recorded already.
    pub(crate) fn record_panic(&self, revision: salsa::Revision, message: &str) {
        let mut panic = self.panic.lock().unwrap_or_else(|e| e.into_inner());
        if panic.as_ref().is_none_or(|(r, _)| *r != revision) {
            *panic = Some((revision, message.into()));
            self.panicked.notify_all();
        }
    }

    /// What the first panic recorded for a revision said, waiting up to
    /// `timeout` for one to be recorded. A build that waited for a query
    /// that panicked can get there before the build that ran it, which
    /// records it once it has unwound.
    pub(crate) fn panic_of(
        &self,
        revision: salsa::Revision,
        timeout: Duration,
    ) -> Option<EcoString> {
        let panic = self.panic.lock().unwrap_or_else(|e| e.into_inner());
        let (panic, _) = self
            .panicked
            .wait_timeout_while(panic, timeout, |p| {
                p.as_ref().is_none_or(|(r, _)| *r != revision)
            })
            .unwrap_or_else(|e| e.into_inner());
        panic
            .as_ref()
            .filter(|(r, _)| *r == revision)
            .map(|(_, message)| message.clone())
    }
}

/// Keeps the builds whose variant and version are each none or among
/// `builds`.
fn retain(kept: &mut HashMap<KeptBuild, Last>, builds: &[crate::BuildKey]) {
    kept.retain(|(variant, version, _), _| {
        (variant.is_none() || builds.iter().any(|b| &b.variant == variant))
            && (version.is_none() || builds.iter().any(|b| &b.version == version))
    });
}

/// What a world reports to the hook set with [`WorldBuilder::on_event`], for
/// tests and profiling.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Event {
    /// A query is about to run, because it has no memoised result or an
    /// input it read has changed. `query` is its name, such as `compile`.
    Execute {
        /// The query's name.
        query: EcoString,
    },
    /// An edit has asked the queries still running on other handles to
    /// stop.
    Cancel,
    /// A query is about to wait for one that another handle is running, on
    /// the thread that calls the hook. The hook must not use the world: the
    /// query database is locked until it returns.
    Block,
}

type Hook = Arc<dyn Fn(&Event) + Send + Sync>;

/// Sets up a [`World`]: the components and fonts that come with the
/// compiler, how it builds, and an event hook.
pub struct WorldBuilder {
    components: Registry,
    bundled_fonts: EcoVec<FontFile>,
    mode: BuildMode,
    limits: Limits,
    hook: Option<Hook>,
    long_lived: bool,
    font_settings: Option<FontSettings>,
    entry: Option<ProjectPath>,
    bundled: Vec<crate::bundled::BundledPackage>,
}

/// The first-party components ([`WorldBuilder::first_party`]), the bundled
/// fonts ([`folio_fonts::bundled`]), a build that writes output, and the
/// default limits.
impl Default for WorldBuilder {
    fn default() -> Self {
        Self {
            components: Self::first_party(),
            bundled_fonts: folio_fonts::bundled(),
            mode: BuildMode::default(),
            limits: Limits::default(),
            hook: None,
            long_lived: false,
            font_settings: None,
            entry: None,
            bundled: crate::bundled::PACKAGES.to_vec(),
        }
    }
}

impl WorldBuilder {
    /// The native first-party components (SPEC §13), registered in the
    /// order their default stylesheets apply: the plot
    /// (`folio-component-plot`), the inputs (`folio-component-inputs`), multicol (`folio-component-multicol`),
    /// physics (`folio-component-physics`), citations
    /// (`folio-component-citations`), units (`folio-component-units`),
    /// media (`folio-component-media`) and 3D drawings
    /// (`folio-component-draw3d`).
    /// A project uses each of them only where its `[components]` declares
    /// it (`units = {}`,
    /// SPEC §3.6). Their default stylesheets, compiled ahead of time, are
    /// handed to the core (#438, #1558). The exam is not among them: the
    /// compiler carries it as a package ([`crate::bundled`], #1588).
    pub fn first_party() -> Registry {
        Self::first_party_but(None)
    }

    /// The first-party components but the one named `but`, for a host that
    /// registers its own copy of that one beside the others, as the
    /// conformance suite's does (SPEC §3.5).
    pub fn first_party_but(but: Option<&str>) -> Registry {
        fn add(registry: &mut Registry, but: Option<&str>, component: impl Component + 'static) {
            if but != Some(component.manifest().name.as_str()) {
                registry
                    .register(component)
                    .expect("the first-party components register cleanly");
            }
        }
        folio_core::style::register_precompiled(crate::first_party_sheets::SHEETS);
        let mut registry = Registry::new();
        add(&mut registry, but, folio_component_plot::Plot::new());
        add(&mut registry, but, folio_component_inputs::Inputs::new());
        add(
            &mut registry,
            but,
            folio_component_multicol::Multicol::new(),
        );
        add(&mut registry, but, folio_component_physics::Physics::new());
        add(
            &mut registry,
            but,
            folio_component_citations::Citations::new(),
        );
        add(&mut registry, but, folio_component_units::Units::new());
        add(&mut registry, but, folio_component_media::Media::new());
        add(&mut registry, but, folio_component_draw3d::Draw3d::new());
        registry
    }

    /// The first-party components the compiler carries as packages (SPEC
    /// §3.4, D-1588-1), in place of those it comes with
    /// ([`crate::bundled::PACKAGES`]). The world keeps each one's files under
    /// its root (`@exam`), where nothing else can change them, and a
    /// project that declares one without a source (`exam = {}`) uses it.
    /// A native component of the same name in [`Self::components`] stands
    /// for it.
    pub fn bundled_packages(
        mut self,
        packages: impl IntoIterator<Item = crate::bundled::BundledPackage>,
    ) -> Self {
        self.bundled = packages.into_iter().collect();
        self
    }

    /// The components the compiler hosts, in place of the first-party
    /// ones. Marked as rarely changing.
    pub fn components(mut self, registry: Registry) -> Self {
        self.components = registry;
        self
    }

    /// The fonts bundled with the compiler, in place of the families that
    /// come with it ([`folio_fonts::bundled`]). Marked as rarely changing.
    pub fn bundled_fonts(mut self, fonts: impl IntoIterator<Item = FontFile>) -> Self {
        self.bundled_fonts = fonts.into_iter().collect();
        self
    }

    /// Where the world takes fonts from besides the bundled families and
    /// the project's font directory (SPEC §2.5): the font cache that
    /// `folio.lock`'s fonts are found in, and whether system fonts are
    /// discovered. Without it, the world has the command line's settings
    /// ([`FontSettings::default`]), which [`World::load_all_fonts`] reads.
    ///
    /// A host that embeds the compiler sets its own: a cache in its own
    /// data folder and no system fonts, so that a document looks the same
    /// on every machine that runs it. A [`Loader`](crate::loader::Loader)
    /// whose world is built with settings given here takes its font cache
    /// from them.
    pub fn font_settings(mut self, settings: FontSettings) -> Self {
        self.font_settings = Some(settings);
        self
    }

    /// The font settings given to [`Self::font_settings`], if any.
    pub fn font_settings_given(&self) -> Option<&FontSettings> {
        self.font_settings.as_ref()
    }

    /// How the world builds: in watch mode, a build that writes output (the
    /// default), or a CI build. It decides whether an unpinned system font
    /// is allowed, a warning or an error (SPEC §2.4).
    pub fn mode(mut self, mode: BuildMode) -> Self {
        self.mode = mode;
        self
    }

    /// The limits of evaluation: steps, memory and call depth (SPEC §4.4).
    /// The defaults suit any document; a host that runs scripts it does not
    /// trust as far, or a test, can lower them.
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Whether the world serves a long-lived process, such as `folio
    /// watch` or the language server (SPEC §12.2, §12.3); by default it
    /// serves one build and exits.
    ///
    /// A panic in a query is a bug in the compiler. In a long-lived world,
    /// [`compile`](crate::compile) and [`check`](crate::check), and so
    /// [`compile_builds`](crate::compile_builds) and
    /// [`check_builds`](crate::check_builds), turn it into an error with
    /// the code `internal-error` and answer with the last output the build
    /// was compiled to, and with every source and file to watch. The
    /// process lives on, and the next edit compiles again. Otherwise the
    /// panic unwinds out of them, as it does out of the other functions in
    /// either kind of world.
    pub fn long_lived(mut self, long_lived: bool) -> Self {
        self.long_lived = long_lived;
        self
    }

    /// Calls `hook` on every [`Event`], on the thread where it happens.
    ///
    /// The hook runs inside the database, during a query or an edit, so it
    /// must not compile or edit the world itself: that deadlocks.
    pub fn on_event(mut self, hook: impl Fn(&Event) + Send + Sync + 'static) -> Self {
        self.hook = Some(Arc::new(hook));
        self
    }

    /// Builds another content file of the project than the one
    /// `project.entry` names, if one is given ([`World::set_entry`]).
    pub fn entry(mut self, entry: Option<ProjectPath>) -> Self {
        self.entry = entry;
        self
    }

    /// Builds the world from the text of `folio.toml` and of `folio.lock`,
    /// if the project has one. Fails with every error in either file.
    ///
    /// The errors point into the two files by byte range; to show them,
    /// resolve them against a [`TextFiles`](crate::diag::TextFiles) that
    /// holds both texts under [`World::MANIFEST`] and [`World::LOCKFILE`].
    pub fn build(self, manifest: &str, lockfile: Option<&str>) -> Result<World, Vec<ProjectError>> {
        let (manifest_text, lockfile_text) = (manifest, lockfile);
        let manifest = Manifest::parse_for(manifest, World::MANIFEST, self.entry.as_ref());
        let lockfile = parse_lockfile(lockfile);
        let (manifest, lockfile) = match (manifest, lockfile) {
            (Ok(m), Ok(l)) => (m, l),
            (m, l) => {
                return Err(m
                    .err()
                    .into_iter()
                    .flatten()
                    .chain(l.err().into_iter().flatten())
                    .collect());
            }
        };

        let db = Database::new(self.hook);
        let project = Project::builder(
            manifest,
            lockfile,
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            self.bundled_fonts,
            EcoVec::new(),
            EcoVec::new(),
            self.mode,
            self.components,
            None,
            self.limits,
        )
        .manifest_durability(Durability::MEDIUM)
        .lockfile_durability(Durability::MEDIUM)
        .sources_durability(Durability::LOW)
        .files_durability(Durability::LOW)
        .unreadable_durability(Durability::LOW)
        .bundled_fonts_durability(Durability::HIGH)
        .fonts_durability(Durability::MEDIUM)
        .system_fonts_durability(Durability::MEDIUM)
        .mode_durability(Durability::MEDIUM)
        .components_durability(Durability::HIGH)
        .today_durability(Durability::MEDIUM)
        .limits_durability(Durability::HIGH)
        .new(&db);
        let mut world = World {
            db,
            project,
            ids: Arc::default(),
            nodes: Arc::default(),
            manifest_text: Lines::new(manifest_text.to_owned()),
            lockfile_text: lockfile_text.map(|text| Lines::new(text.to_owned())),
            entry: self.entry,
            text_starts: Arc::default(),
            kept: self.long_lived.then(Arc::default),
            strict_a11y: false,
            font_settings: self.font_settings.unwrap_or_default(),
            served_roots: Arc::default(),
            bundled_roots: Arc::default(),
        };
        world.bundle(&self.bundled);
        Ok(world)
    }
}

/// A bundled package's source file, shared by every world in the process
/// that gives it the same id and kind (#1623) and parsed the first time a
/// query of any of them asks for its tree ([`Source::deferred`]), so a
/// project that does not declare the package never parses it. Parsing is
/// a function of the id, the kind and the text, so a shared source is the
/// one each world would parse.
fn parsed_bundle_source(id: FileId, stylesheet: bool, text: &'static str) -> Source {
    type Parsed = HashMap<(FileId, bool, &'static str), Source>;
    static PARSED: std::sync::LazyLock<Mutex<Parsed>> = std::sync::LazyLock::new(Default::default);
    let key = (id, stylesheet, text);
    // A poisoned lock still holds whole sources: each is inserted at once.
    let mut parsed = PARSED.lock().unwrap_or_else(|e| e.into_inner());
    parsed
        .entry(key)
        .or_insert_with(|| Source::deferred(id, stylesheet, text.to_owned()))
        .clone()
}

impl Debug for WorldBuilder {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorldBuilder")
            .field("components", &self.components)
            .field("bundled_fonts", &self.bundled_fonts)
            .field("mode", &self.mode)
            .field("limits", &self.limits)
            .field("hook", &self.hook.is_some())
            .field("long_lived", &self.long_lived)
            .field("font_settings", &self.font_settings)
            .field("entry", &self.entry)
            .field("bundled", &self.bundled)
            .finish()
    }
}

impl World {
    /// The file id of `folio.toml`, which manifest errors point into.
    pub const MANIFEST: FileId = FileId::from_raw(NonZeroU16::MIN);

    /// The file id of `folio.lock`, which lockfile errors point into.
    pub const LOCKFILE: FileId = FileId::from_raw(NonZeroU16::MIN.saturating_add(1));

    /// Sets up a world with components, fonts or an event hook.
    pub fn builder() -> WorldBuilder {
        WorldBuilder::default()
    }

    /// A world with the first-party components, the bundled fonts and no
    /// lockfile, from the text of `folio.toml`.
    pub fn new(manifest: &str) -> Result<Self, Vec<ProjectError>> {
        Self::builder().build(manifest, None)
    }

    /// The manifest.
    pub fn manifest(&self) -> &Manifest {
        self.project.manifest(&self.db)
    }

    /// The lockfile; empty when the project has none.
    pub fn lockfile(&self) -> &Lockfile {
        self.project.lockfile(&self.db)
    }

    /// Records whether the host serves the files under `root`
    /// ([`crate::served::serve`]).
    pub(crate) fn set_served_root(&mut self, root: &str, served: bool) {
        if served != self.served_roots.contains(root) {
            let roots = Arc::make_mut(&mut self.served_roots);
            if served {
                roots.insert(root.to_owned());
            } else {
                roots.remove(root);
            }
        }
    }

    /// The roots the host serves files under.
    pub(crate) fn served_root_list(&self) -> impl Iterator<Item = String> + use<> {
        self.served_roots.as_ref().clone().into_iter()
    }

    /// Whether the host serves the files under `root`.
    pub(crate) fn is_served_root(&self, root: &str) -> bool {
        self.served_roots.contains(root)
    }

    /// Puts the files of the first-party components the compiler carries
    /// as packages in the world, each under its root (D-1588-1), and keeps
    /// them there: from then on nothing sets or removes a file under those
    /// roots ([`Self::is_bundled`]). A package whose name is no first-party
    /// component's, or whose files the world cannot take, is a bug in the
    /// compiler.
    fn bundle(&mut self, packages: &[crate::bundled::BundledPackage]) {
        let mut names = BTreeMap::new();
        for package in packages {
            let name = folio_core::project::ComponentName::new(package.name)
                .filter(folio_core::project::is_first_party)
                .unwrap_or_else(|| panic!("`{}` is no first-party component", package.name));
            let root = folio_core::package::served_root(&name)
                .expect("a component's name gives a root")
                .as_str()
                .to_owned();
            for (path, bytes) in package.files {
                let path = format!("{root}/{path}");
                let set = match crate::loader::is_source(&path) {
                    true => std::str::from_utf8(bytes)
                        .map_err(|_| WorldError::InvalidPath(path.as_str().into()))
                        .and_then(|text| self.bundle_source(&path, text)),
                    false => self.set_file(&path, bytes.to_vec()),
                };
                set.unwrap_or_else(|e| panic!("cannot bundle `{path}`: {e}"));
            }
            Arc::make_mut(&mut self.bundled_roots).insert(root);
            let elements = package
                .elements
                .iter()
                .map(|e| Name::new(e).unwrap_or_else(|| panic!("`{e}` is no element name")));
            names.insert(name, elements.collect());
        }
        self.project
            .set_bundled(&mut self.db)
            .with_durability(Durability::HIGH)
            .to(names);
    }

    /// Adds a bundled package's source file. Its nodes get no identities
    /// ([`Self::node_id`]): nothing edits the file, so they need none to
    /// last across edits, and a world is built without giving every node
    /// of the package's files one.
    ///
    /// The file is parsed when a query first reads its tree, once per
    /// process, and shared by every world that gives it the same id
    /// (#1623): its text is the compiler's own, and a
    /// world bundles its packages first, so every world built with the same
    /// packages numbers their files alike.
    fn bundle_source(&mut self, path: &str, text: &'static str) -> Result<(), WorldError> {
        let path = project_path(path)?;
        let id = self.assign_id(&path)?;
        let stylesheet = path.extension() == Some("fsty");
        let source = parsed_bundle_source(id, stylesheet, text);
        let file = SourceFile::builder(path.clone(), source)
            .durability(Durability::HIGH)
            .new(&self.db);
        self.edit_sources(|sources| sources.insert(path, file));
        Ok(())
    }

    /// Whether a path is under the root of a first-party component the
    /// compiler carries as a package (D-1588-1), where the world keeps that
    /// package's files and takes no other.
    pub fn is_bundled(&self, path: &str) -> bool {
        self.bundled_roots.iter().any(|root| {
            path.strip_prefix(root.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    }

    /// Refuses to change a file under a bundled package's root.
    fn check_not_bundled(&self, path: &ProjectPath) -> Result<(), WorldError> {
        match self.is_bundled(path.as_str()) {
            true => Err(WorldError::Bundled(path.clone())),
            false => Ok(()),
        }
    }

    /// The text of `folio.toml` that the manifest was read from.
    pub fn manifest_text(&self) -> &str {
        self.manifest_text.text()
    }

    /// The text of `folio.lock` that the lockfile was read from, or `None`
    /// for a project without one.
    pub fn lockfile_text(&self) -> Option<&str> {
        self.lockfile_text.as_ref().map(Lines::text)
    }

    /// Replaces the manifest with the text of `folio.toml`. Fails with every
    /// error in it and keeps the old manifest. A manifest equal to the
    /// current one changes nothing. A content file chosen in place of its
    /// `project.entry` ([`World::set_entry`]) stays chosen.
    ///
    /// The errors point into the new text by byte range, which the world
    /// does not keep: resolve them against a
    /// [`TextFiles`](crate::diag::TextFiles) that holds it under
    /// [`World::MANIFEST`], not against the world.
    pub fn set_manifest(&mut self, text: &str) -> Result<(), Vec<ProjectError>> {
        let manifest = Manifest::parse_for(text, Self::MANIFEST, self.entry.as_ref())?;
        if self.manifest_text.text() != text {
            self.manifest_text = Lines::new(text.to_owned());
        }
        if &manifest != self.manifest() {
            self.project
                .set_manifest(&mut self.db)
                .with_durability(Durability::MEDIUM)
                .to(manifest);
            if let Some(kept) = &self.kept {
                kept.forget(&self.versioned_builds());
            }
        }
        Ok(())
    }

    /// Builds another content file of the project than the one
    /// `project.entry` names, as `folio build --entry` does, or that one
    /// again with `None` (SPEC §4.1, D-2097-1): a project may hold several
    /// documents that share its stylesheets, fonts, components and
    /// content. [`World::manifest`] then has the chosen file as its entry,
    /// and the outputs are named after it. Reads `folio.toml`'s text again,
    /// so it undoes [`World::set_formatting_mode`] and
    /// [`World::set_office_mode`], and fails, changing nothing, where the
    /// output path does not keep the documents' outputs apart; the errors
    /// point into [`World::manifest_text`].
    ///
    /// A file the project does not have is an error of the builds, as for
    /// `project.entry`.
    pub fn set_entry(&mut self, entry: Option<ProjectPath>) -> Result<(), Vec<ProjectError>> {
        if self.entry == entry {
            return Ok(());
        }
        let before = std::mem::replace(&mut self.entry, entry);
        let text = self.manifest_text.text().to_owned();
        if let Err(errors) = self.set_manifest(&text) {
            self.entry = before;
            return Err(errors);
        }
        // Where a store or folder marked the outputs, those are the new
        // document's now.
        if self
            .unreadable_sources()
            .any(|(_, why)| matches!(why, Unreadable::Output(_)))
        {
            let outputs = crate::loader::output_builds(self);
            crate::store::mark_outputs(self, &outputs);
        }
        Ok(())
    }

    /// The content file chosen in place of `project.entry`, if any
    /// ([`World::set_entry`]).
    pub fn entry(&self) -> Option<&ProjectPath> {
        self.entry.as_ref()
    }

    /// Replaces the lockfile with the text of `folio.lock`, or removes it.
    /// Fails with every error in it and keeps the old lockfile.
    ///
    /// The errors point into the new text by byte range, which the world
    /// does not keep: resolve them against a
    /// [`TextFiles`](crate::diag::TextFiles) that holds it under
    /// [`World::LOCKFILE`], not against the world.
    pub fn set_lockfile(&mut self, text: Option<&str>) -> Result<(), Vec<ProjectError>> {
        let lockfile = parse_lockfile(text)?;
        self.lockfile_text = text.map(|text| Lines::new(text.to_owned()));
        if &lockfile != self.lockfile() {
            self.project
                .set_lockfile(&mut self.db)
                .with_durability(Durability::MEDIUM)
                .to(lockfile);
        }
        Ok(())
    }

    /// Forces a formatting mode for this world's builds, as `folio build
    /// --strict` does, and whether strict mode's violations are only listed,
    /// as warnings, as `--strict=report` does (SPEC §5.5). It replaces the
    /// manifest's `formatting.mode`, with no source location, until the
    /// manifest is set again.
    pub fn set_formatting_mode(&mut self, mode: FormattingMode, report: bool) {
        let formatting = &self.manifest().formatting;
        if formatting.mode.v == mode && formatting.report == report {
            return;
        }
        let mut manifest = self.manifest().clone();
        if manifest.formatting.mode.v != mode {
            manifest.formatting.mode = Spanned::detached(mode);
        }
        manifest.formatting.report = report;
        self.project
            .set_manifest(&mut self.db)
            .with_durability(Durability::MEDIUM)
            .to(manifest);
        if let Some(kept) = &self.kept {
            kept.forget(&self.versioned_builds());
        }
    }

    /// Forces how this world's builds write DOCX and PPTX outputs, as
    /// `folio build --office` does (D-2031-1). It replaces the manifest's
    /// `office`, the project's and every variant's, with no source
    /// location, until the manifest is set again.
    pub fn set_office_mode(&mut self, mode: OfficeMode) {
        let now = self.manifest();
        if now.output.office.v == mode && now.variants.iter().all(|v| v.office.is_none()) {
            return;
        }
        let mut manifest = now.clone();
        manifest.output.office = Spanned::detached(mode);
        for variant in &mut manifest.variants {
            variant.office = None;
        }
        self.project
            .set_manifest(&mut self.db)
            .with_durability(Durability::MEDIUM)
            .to(manifest);
        if let Some(kept) = &self.kept {
            kept.forget(&self.versioned_builds());
        }
    }

    /// Requires alt text, as `folio build --strict-a11y` does (SPEC §9.4,
    /// §11.1): each image and drawing a build shows without `alt` is then
    /// an error of the build in every target, which a compile or check
    /// reports beside the build's own diagnostics. A compile still gives
    /// its output; `folio build` writes no file for a build with errors.
    /// PPTX builds are checked the same way, so the PPTX writer needs no
    /// option of its own; the DOCX writer (M5) will be too.
    pub fn set_strict_a11y(&mut self, strict: bool) {
        self.strict_a11y = strict;
    }

    /// Whether alt text is required ([`World::set_strict_a11y`]).
    pub fn strict_a11y(&self) -> bool {
        self.strict_a11y
    }

    /// Sets the date scripts see as `today`, as `folio build --today` does,
    /// or removes it, so that the manifest's `project.today` applies. With
    /// neither, reading `today` is an error: there is no clock (SPEC §4.4).
    pub fn set_today(&mut self, today: Option<Date>) {
        if *self.project.today(&self.db) != today {
            self.project
                .set_today(&mut self.db)
                .with_durability(Durability::MEDIUM)
                .to(today);
        }
    }

    /// Replaces the font files besides the bundled ones: those of the
    /// project's font directory, and those the font cache has for
    /// `folio.lock`. [`Self::load_fonts`] finds both.
    pub fn set_fonts(&mut self, fonts: impl IntoIterator<Item = FontFile>) {
        let fonts: EcoVec<FontFile> = fonts.into_iter().collect();
        if &fonts != self.project.fonts(&self.db) {
            self.project
                .set_fonts(&mut self.db)
                .with_durability(Durability::MEDIUM)
                .to(fonts);
            // Runs keyed by the old faces would only hold their files.
            self.db.font_runs = Arc::default();
        }
    }

    /// The font files besides the bundled ones, as [`Self::set_fonts`] set
    /// them.
    pub fn font_files(&self) -> &EcoVec<FontFile> {
        self.project.fonts(&self.db)
    }

    /// Where the world takes fonts from besides the bundled and project
    /// fonts ([`WorldBuilder::font_settings`]).
    pub fn font_settings(&self) -> &FontSettings {
        &self.font_settings
    }

    /// Reads every font the world's [`font settings`](Self::font_settings)
    /// allow: the project's font directory and the fonts that `folio.lock`
    /// locks from the settings' font cache, as [`Self::load_fonts`] reads
    /// them, and the system fonts when the settings discover them, which
    /// [`Self::set_system_fonts`] sets; with discovery off, the world has
    /// none, and a family only a system font has is unknown.
    pub fn load_all_fonts(&mut self, root: &Path) -> io::Result<()> {
        let settings = self.font_settings.clone();
        let loaded = self.load_fonts(root, settings.cache());
        self.set_system_fonts(settings.discover());
        loaded
    }

    /// The system fonts, as [`Self::set_system_fonts`] set them.
    pub fn system_fonts(&self) -> &EcoVec<SystemFont> {
        self.project.system_fonts(&self.db)
    }

    /// Reads the fonts of the project's font directory (`fonts/` next to
    /// `folio.toml`, which is in `root`) and takes the fonts that
    /// `folio.lock` locks from the font cache, if one is given, and sets
    /// them as [`Self::set_fonts`] does. A locked font that neither has is
    /// reported when compiling.
    pub fn load_fonts(&mut self, root: &Path, cache: Option<&FontCache>) -> io::Result<()> {
        let mut fonts = folio_fonts::project_fonts(root)?;
        if let Some(cache) = cache {
            for locked in &self.lockfile().fonts {
                let hash = FontHash(locked.hash.v.0);
                if fonts.iter().any(|f| f.hash() == hash) {
                    continue;
                }
                if let Some(file) = cache.get(hash)? {
                    fonts.push(file);
                }
            }
        }
        self.set_fonts(fonts);
        Ok(())
    }

    /// Replaces the faces installed on the machine, as
    /// [`folio_fonts::system_fonts`] finds them. Their files are read only
    /// when a document uses them, and each at most once until the system
    /// fonts change, so a file that changes on disk meanwhile is not seen.
    pub fn set_system_fonts(&mut self, fonts: impl IntoIterator<Item = SystemFont>) {
        let fonts: EcoVec<SystemFont> = fonts.into_iter().collect();
        if &fonts != self.project.system_fonts(&self.db) {
            self.project
                .set_system_fonts(&mut self.db)
                .with_durability(Durability::MEDIUM)
                .to(fonts);
            // No other handle is left, and every query that read a face
            // re-runs.
            self.db.system_faces = Arc::default();
            self.db.font_runs = Arc::default();
        }
    }

    /// Sets how the world builds (SPEC §2.4); see [`WorldBuilder::mode`].
    pub fn set_mode(&mut self, mode: BuildMode) {
        if *self.project.mode(&self.db) != mode {
            self.project
                .set_mode(&mut self.db)
                .with_durability(Durability::MEDIUM)
                .to(mode);
        }
    }

    /// Sets the text of a `.fol` or `.fsty` file, adding the file if it is
    /// new. A file that exists is reparsed only where its text changed. The
    /// text replaces a file at the path that the loader could not take
    /// ([`Self::unreadable_sources`]), as an editor's buffer does. New text
    /// no longer follows a byte order mark of the file on disk, so byte
    /// ranges in the file ([`Files::text_start`]) count from its start
    /// until the loader reads the file again.
    pub fn set_source(&mut self, path: &str, text: &str) -> Result<FileId, WorldError> {
        let path = project_path(path)?;
        self.check_not_bundled(&path)?;
        let stylesheet = match path.extension() {
            Some("fol") => false,
            Some("fsty") => true,
            _ => return Err(WorldError::NotSource(path)),
        };
        self.set_unreadable(path.as_str(), None);
        if let Some(file) = self.project.sources(&self.db).get(&path).copied() {
            let old = file.source(&self.db).clone();
            if old.text() != text {
                let mut source = old.clone();
                source.replace(text);
                set_source(&mut self.db, file, source.clone());
                self.update_node_ids(&old, &source);
                self.set_text_start(old.id(), 0);
            }
            return Ok(old.id());
        }

        let id = self.assign_id(&path)?;
        let text = text.to_owned();
        let source = if stylesheet {
            Source::stylesheet(id, text)
        } else {
            Source::new(id, text)
        };
        let file = SourceFile::builder(path.clone(), source.clone())
            .durability(Durability::LOW)
            .new(&self.db);
        self.edit_sources(|sources| sources.insert(path, file));
        // After the write, which waits for the other handles to drop: until
        // then one of them could make the ids, without this source's.
        if let Some(nodes) = self.made_node_ids() {
            nodes.insert(source.root());
        }
        Ok(id)
    }

    /// The `.fol` and `.fsty` files that the loader found but could not
    /// take as sources, in path order, with why. A build that names one
    /// reports why; a host that runs no build, such as `folio fmt`, can
    /// report them itself.
    pub fn unreadable_sources(&self) -> impl Iterator<Item = (&ProjectPath, &Unreadable)> {
        self.project.unreadable(&self.db).iter()
    }

    /// Records that the host found a `.fol` or `.fsty` file at `path` but
    /// could not take it as a source, and why, or with `None` that it no
    /// longer has such a file there; a build that names it then says why it
    /// was not taken. Returns whether this changed the world.
    pub(crate) fn set_unreadable(&mut self, path: &str, why: Option<Unreadable>) -> bool {
        let Some(path) = ProjectPath::new(path) else {
            return false;
        };
        if self.is_bundled(path.as_str()) {
            return false;
        }
        if self.project.unreadable(&self.db).get(&path) == why.as_ref() {
            return false;
        }
        let mut unreadable = self.project.unreadable(&self.db).clone();
        match why {
            Some(why) => unreadable.insert(path, why),
            None => unreadable.remove(&path),
        };
        self.project
            .set_unreadable(&mut self.db)
            .with_durability(Durability::LOW)
            .to(unreadable);
        true
    }

    /// Replaces a byte range of a source's text, reparsing only the smallest
    /// enclosing block. Returns the range of the new text that was reparsed.
    pub fn edit_source(
        &mut self,
        path: &str,
        range: Range<usize>,
        with: &str,
    ) -> Result<Range<usize>, WorldError> {
        let path = project_path(path)?;
        self.check_not_bundled(&path)?;
        let file = self
            .project
            .sources(&self.db)
            .get(&path)
            .copied()
            .ok_or_else(|| WorldError::NotFound(path.clone()))?;
        let mut source = file.source(&self.db).clone();
        let text = source.text();
        if range.start > range.end
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
        {
            return Err(WorldError::InvalidRange(range));
        }
        if &text[range.clone()] == with {
            return Ok(range);
        }
        let old = source.clone();
        let reparsed = source.edit(range, with);
        set_source(&mut self.db, file, source.clone());
        self.update_node_ids(&old, &source);
        // The text is no longer the file's, as in `set_source`.
        self.set_text_start(old.id(), 0);
        Ok(reparsed)
    }

    /// Sets the source at `path` to `new`, which [`Source::edit`] made from
    /// `old`, as [`Self::edit_source`] would have, without parsing it
    /// again: for an edit parsed before the world takes it, as the typing
    /// fast path parses one ([`crate::typing`]). Returns `false`, changing
    /// nothing, where the world's source is not `old`'s text.
    pub(crate) fn set_edited_source(
        &mut self,
        path: &str,
        old: &Source,
        new: Source,
    ) -> Result<bool, WorldError> {
        let path = project_path(path)?;
        self.check_not_bundled(&path)?;
        let file = self
            .project
            .sources(&self.db)
            .get(&path)
            .copied()
            .ok_or_else(|| WorldError::NotFound(path.clone()))?;
        let current = file.source(&self.db).clone();
        if current.text() != old.text() || current.id() != new.id() {
            return Ok(false);
        }
        if current.text() != new.text() {
            set_source(&mut self.db, file, new.clone());
            self.update_node_ids(&current, &new);
            self.set_text_start(current.id(), 0);
        }
        Ok(true)
    }

    /// Removes a source and frees its file id, which a source added much
    /// later may take. Returns whether there was one.
    pub fn remove_source(&mut self, path: &str) -> bool {
        let Some(path) = ProjectPath::new(path) else {
            return false;
        };
        if self.is_bundled(path.as_str()) {
            return false;
        }
        if !self.project.sources(&self.db).contains_key(&path) {
            return false;
        }
        let file = self
            .edit_sources(|sources| sources.remove(&path))
            .expect("the source is there");
        let id = file.source(&self.db).id();
        if let Some(nodes) = self.made_node_ids() {
            nodes.remove(id);
        }
        Arc::make_mut(&mut self.ids).release(&path);
        self.set_text_start(id, 0);
        true
    }

    /// Records how many bytes come before the text of a source in its file
    /// on disk: a byte order mark's three, which the loader leaves out of
    /// the text, or none.
    pub(crate) fn set_text_start(&mut self, id: FileId, bytes: usize) {
        if self.text_starts.get(&id).copied().unwrap_or(0) == bytes {
            return;
        }
        let starts = Arc::make_mut(&mut self.text_starts);
        if bytes == 0 {
            starts.remove(&id);
        } else {
            starts.insert(id, bytes);
        }
    }

    /// The paths of the project's sources, in path order: not a bundled
    /// package's, which are the compiler's (D-1588-4).
    pub fn source_paths(&self) -> impl Iterator<Item = &ProjectPath> {
        self.project
            .sources(&self.db)
            .keys()
            .filter(|path| !self.is_bundled(path.as_str()))
    }

    /// The paths of the project's image and data files, in path order: not
    /// a bundled package's (D-1588-4).
    pub fn file_paths(&self) -> impl Iterator<Item = &ProjectPath> {
        self.project
            .files(&self.db)
            .keys()
            .filter(|path| !self.is_bundled(path.as_str()))
    }

    /// The paths of the world's sources, image and data files and
    /// unreadable sources ([`Self::set_unreadable`]) that are
    /// `dir` or under it, every one when it is empty, without walking the
    /// others.
    pub(crate) fn paths_under(&self, dir: &str) -> Vec<String> {
        fn under<V>(map: &BTreeMap<ProjectPath, V>, dir: &str, out: &mut Vec<String>) {
            let paths: Box<dyn Iterator<Item = &ProjectPath>> = match ProjectPath::new(dir) {
                // The paths that start with `dir` follow it in path order.
                Some(start) => Box::new(
                    map.range(start..)
                        .map(|(path, _)| path)
                        .take_while(|path| path.as_str().starts_with(dir)),
                ),
                None => Box::new(map.keys()),
            };
            out.extend(
                paths
                    .map(ProjectPath::as_str)
                    .filter(|path| {
                        dir.is_empty()
                            || path
                                .strip_prefix(dir)
                                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                    })
                    .map(str::to_owned),
            );
        }
        let mut out = Vec::new();
        under(self.project.sources(&self.db), dir, &mut out);
        under(self.project.files(&self.db), dir, &mut out);
        under(self.project.unreadable(&self.db), dir, &mut out);
        out
    }

    /// The contents of an image or data file, if the world has one at the
    /// path and it can be read. A file on disk is read now if no build has
    /// read it yet ([`Self::set_file_on_disk`]).
    pub fn file(&self, path: &str) -> Option<Bytes> {
        self.file_content(path)?.load().cloned()
    }

    /// The contents the world has for an image or data file, read or not.
    pub(crate) fn file_content(&self, path: &str) -> Option<&FileContent> {
        let path = ProjectPath::new(path)?;
        let file = self.project.files(&self.db).get(&path)?;
        Some(file.content(&self.db))
    }

    /// The files that diagnostics point into as they are now: the sources,
    /// `folio.toml` and `folio.lock`. A snapshot is cheap to make, holds no
    /// handle on the database, so it does not hold up edits, and stays valid
    /// after them: a language server resolves a compilation's diagnostics
    /// against the snapshot taken with it while the next edit goes ahead.
    pub fn snapshot(&self) -> Snapshot {
        let sources = self
            .project
            .sources(&self.db)
            .values()
            .map(|file| {
                let source = file.source(&self.db);
                (source.id(), source.clone())
            })
            .collect();
        let data = self
            .project
            .files(&self.db)
            .values()
            .filter_map(|file| Some((file.id(&self.db)?, file.content(&self.db).clone())))
            .collect();
        Snapshot {
            ids: self.ids.clone(),
            sources: Arc::new(sources),
            data: Arc::new(data),
            manifest_text: self.manifest_text.clone(),
            lockfile_text: self.lockfile_text.clone(),
            text_starts: self.text_starts.clone(),
        }
    }

    /// A source, if the world has one at the path.
    pub fn source(&self, path: &str) -> Option<Source> {
        let path = ProjectPath::new(path)?;
        let file = self.project.sources(&self.db).get(&path)?;
        Some(file.source(&self.db).clone())
    }

    /// Sets the contents of an image or data file, adding it if it is new.
    /// Sources (`.fol` and `.fsty`) go through [`Self::set_source`].
    pub fn set_file(&mut self, path: &str, bytes: impl Into<Bytes>) -> Result<(), WorldError> {
        let path = file_path(path)?;
        self.check_not_bundled(&path)?;
        let bytes = bytes.into();
        if let Some(file) = self.project.files(&self.db).get(&path).copied()
            && file.content(&self.db).loaded() == Some(Ok(&bytes))
        {
            return Ok(());
        }
        self.set_contents([(path, FileContent::new(bytes))]);
        Ok(())
    }

    /// Adds an image or data file whose contents are those of `disk`, a
    /// file on disk, or points the world's file at it again. The file is
    /// read only when a build names it, and then once, so the world sees a
    /// later change on disk only when this is called again (SPEC §12.1).
    /// A file that cannot be read is reported by the builds that name it.
    pub fn set_file_on_disk(
        &mut self,
        path: &str,
        disk: impl Into<PathBuf>,
    ) -> Result<(), WorldError> {
        let path = file_path(path)?;
        self.check_not_bundled(&path)?;
        self.set_contents([(path, FileContent::on_disk(disk))]);
        Ok(())
    }

    /// Sets the contents of image and data files: the files the world has
    /// one by one, and the new ones all at once, so that adding n files
    /// takes time linear in n.
    pub(crate) fn set_contents(
        &mut self,
        contents: impl IntoIterator<Item = (ProjectPath, FileContent)>,
    ) {
        let mut new = Vec::new();
        for (path, content) in contents {
            if self.is_bundled(path.as_str()) {
                continue;
            }
            match self.project.files(&self.db).get(&path).copied() {
                Some(file) => {
                    file.set_content(&mut self.db)
                        .with_durability(Durability::LOW)
                        .to(content);
                }
                None => new.push((path, content)),
            }
        }
        if new.is_empty() {
            return;
        }
        let new: Vec<_> = new
            .into_iter()
            .map(|(path, content)| {
                let id = self.data_id(&path);
                let file = DataFile::builder(path.clone(), id, content)
                    .durability(Durability::LOW)
                    .new(&self.db);
                (path, file)
            })
            .collect();
        self.edit_files(|files| files.extend(new));
    }

    /// Removes an image or data file. Returns whether there was one.
    pub fn remove_file(&mut self, path: &str) -> bool {
        let Some(path) = ProjectPath::new(path) else {
            return false;
        };
        if self.is_bundled(path.as_str()) {
            return false;
        }
        if !self.project.files(&self.db).contains_key(&path) {
            return false;
        }
        let file = self
            .edit_files(|files| files.remove(&path))
            .expect("the file is there");
        if file.id(&self.db).is_some() {
            Arc::make_mut(&mut self.ids).release(&path);
        }
        true
    }

    /// The path of a file id: a source, a text data file, `folio.toml` or
    /// `folio.lock`.
    pub fn path(&self, id: FileId) -> Option<&str> {
        match id {
            Self::MANIFEST => Some("folio.toml"),
            Self::LOCKFILE => Some("folio.lock"),
            _ => self.ids.path(id).map(ProjectPath::as_str),
        }
    }

    /// The file id of a path, if the world has a source there, or a text
    /// data file with an id.
    pub fn id(&self, path: &str) -> Option<FileId> {
        self.ids.by_path.get(&ProjectPath::new(path)?).copied()
    }

    /// The identity of the node of a source that has a span in the current
    /// revision: an id that the node keeps across edits and reparses for
    /// as long as it lives (SPEC §12.4). A span from a fragment is
    /// [`span_map::span`](crate::span_map::span) of its reference.
    ///
    /// The world gives its nodes their ids when a host first asks for one,
    /// here, in [`Self::node_span`] or by [`Self::detached`], and keeps them
    /// up from then on.
    ///
    /// Node ids depend on the order of edits. They serve selections, the
    /// inspector and runtime state, never undo or anything saved. The nodes
    /// of a bundled package's files, which nothing edits, have none
    /// ([`Self::is_bundled`]).
    pub fn node_id(&self, span: Span) -> Option<NodeId> {
        self.node_ids().id(span)
    }

    /// The span of a node in the current revision of its source, if it
    /// still lives.
    pub fn node_span(&self, id: NodeId) -> Option<Span> {
        self.node_ids().span(id)
    }

    /// The identities of the sources' nodes, made now if no host asked for
    /// one before: in path order, so that they are the same whichever handle
    /// of the world makes them.
    fn node_ids(&self) -> &NodeIds {
        self.nodes.get_or_init(|| {
            let mut nodes = NodeIds::new();
            for (path, file) in self.project.sources(&self.db) {
                if !self.is_bundled(path.as_str()) {
                    nodes.insert(file.source(&self.db).root());
                }
            }
            nodes
        })
    }

    /// The identities of the sources' nodes to change, if they were made.
    fn made_node_ids(&mut self) -> Option<&mut NodeIds> {
        // Handles share the cell until one makes or changes them.
        self.nodes.get()?;
        Arc::make_mut(&mut self.nodes).get_mut()
    }

    /// Carries the identities of a source's nodes, if they were made, over a
    /// change of its text.
    fn update_node_ids(&mut self, old: &Source, new: &Source) {
        if let Some(nodes) = self.made_node_ids() {
            nodes.update(old.root(), new.root());
        }
    }

    /// How often the world's page cache had a page (SPEC §2.3): `hits` the
    /// pages it gave back, `misses` those it broke and assembled.
    pub fn page_stats(&self) -> folio_core::layout::PageStats {
        use folio_core::db::Db;
        self.db.page_cache().stats()
    }

    /// How many top-level blocks the flows the world's page cache built
    /// took from earlier flows, and how many they built anew (#831).
    pub fn flow_stats(&self) -> folio_core::layout::FlowStats {
        use folio_core::db::Db;
        self.db.page_cache().flow_stats()
    }

    /// How often the world's layout cache had a drawing laid out (SPEC
    /// §9.4): `hits` the drawings it reused, `misses` those it laid out.
    pub fn drawing_stats(&self) -> crate::Stats {
        use folio_core::db::Db;
        self.db.layout_cache().drawing_stats()
    }

    /// The variants and targets the manifest declares, in declaration order:
    /// every target of every variant. A project without variants is built
    /// once, for PDF.
    pub fn builds(&self) -> Vec<(Option<Name>, Target)> {
        let variants = &self.manifest().variants;
        if variants.is_empty() {
            return vec![(None, Target::Pdf)];
        }
        variants
            .iter()
            .flat_map(|v| v.targets.iter().map(|t| (Some(v.name.v.clone()), t.v)))
            .collect()
    }

    /// Every build the manifest declares, each in every version it declares
    /// (SPEC §6.4): [`World::builds`] once per version, the versions in
    /// declaration order, or once without a version for a project without
    /// versions.
    pub fn versioned_builds(&self) -> Vec<crate::BuildKey> {
        let builds = self.builds();
        self.manifest()
            .version_keys()
            .into_iter()
            .flat_map(|version| {
                builds.iter().map(move |(variant, target)| crate::BuildKey {
                    variant: variant.clone(),
                    version: version.clone(),
                    target: *target,
                })
            })
            .collect()
    }

    /// A world of its own with what this one holds now: the same sources,
    /// files, fonts, manifest and settings, file ids and node ids, in a
    /// database that no handle of this world shares, so that changing
    /// one leaves the other alone and neither waits for the other's
    /// queries. Nothing of it is computed yet. The live runtime renders
    /// live regions in one (SPEC §10.6, "Update path";
    /// [`World::set_live_values`]): since nothing else of it changes,
    /// what it holds is set as durable, and a change of values checks
    /// again only what depends on them. The world's event hook is not
    /// carried over.
    pub fn detached(&self) -> World {
        // Made before the two part, so that both know a node by one id.
        self.node_ids();
        let old = &self.db;
        let project = self.project;
        let db = Database::new(None);
        let sources = project
            .sources(old)
            .iter()
            .map(|(path, file)| {
                let file = SourceFile::builder(path.clone(), file.source(old).clone())
                    .durability(Durability::HIGH)
                    .new(&db);
                (path.clone(), file)
            })
            .collect();
        let files = project
            .files(old)
            .iter()
            .map(|(path, file)| {
                let file = DataFile::builder(path.clone(), file.id(old), file.content(old).clone())
                    .durability(Durability::HIGH)
                    .new(&db);
                (path.clone(), file)
            })
            .collect();
        let detached = Project::builder(
            project.manifest(old).clone(),
            project.lockfile(old).clone(),
            sources,
            files,
            project.unreadable(old).clone(),
            project.bundled_fonts(old).clone(),
            project.fonts(old).clone(),
            project.system_fonts(old).clone(),
            *project.mode(old),
            project.components(old).clone(),
            *project.today(old),
            *project.limits(old),
        )
        .durability(Durability::HIGH)
        .live(project.live(old).clone())
        .live_durability(Durability::LOW)
        .live_scope(project.live_scope(old).clone())
        .live_scope_durability(Durability::MEDIUM)
        .comments(*project.comments(old))
        .comments_durability(Durability::LOW)
        .bundled(project.bundled(old).clone())
        .bundled_durability(Durability::HIGH)
        .new(&db);
        World {
            db,
            project: detached,
            ids: self.ids.clone(),
            nodes: self.nodes.clone(),
            manifest_text: self.manifest_text.clone(),
            lockfile_text: self.lockfile_text.clone(),
            entry: self.entry.clone(),
            text_starts: self.text_starts.clone(),
            kept: self.kept.as_ref().map(|_| Arc::default()),
            strict_a11y: self.strict_a11y,
            font_settings: self.font_settings.clone(),
            served_roots: self.served_roots.clone(),
            bundled_roots: self.bundled_roots.clone(),
        }
    }

    /// Sets the values that the live regions of the world's documents
    /// render at, as the live runtime does in a world of its own
    /// ([`World::detached`]; SPEC §10.6): each region then renders at
    /// its values alone, its own at the defaults where `values` names no
    /// value of it, with no samples and no overflow check. `None`, as in
    /// every world the runtime does not render in, renders each region as
    /// the static targets show it.
    pub fn set_live_values(&mut self, values: Option<folio_core::live::RuntimeValues>) {
        if self.project.live(&self.db) == &values {
            return;
        }
        self.project
            .set_live(&mut self.db)
            .with_durability(Durability::LOW)
            .to(values);
    }

    /// Sets the slide whose live regions the live runtime renders in a
    /// world of its own ([`World::detached`]; SPEC §10.6, "Update path"),
    /// with what stays frozen around them: the world's documents then hold
    /// that slide alone, and Resolve gives the resolution `scope` carries,
    /// so that a change of live values ([`World::set_live_values`]) runs
    /// no stage over the rest of the deck. `None`, as in every world the
    /// runtime does not render in, keeps the whole document.
    pub fn set_live_scope(&mut self, scope: Option<Arc<folio_core::live::RegionScope>>) {
        if self.project.live_scope(&self.db) == &scope {
            return;
        }
        self.project
            .set_live_scope(&mut self.db)
            .with_durability(Durability::MEDIUM)
            .to(scope);
    }

    /// Sets whether DOCX builds write the remarks in the sources (SPEC
    /// §12.5, [`crate::comments`]) as Word comments; no world does unless
    /// a build asks. No other target reads it, so setting it changes no
    /// other output.
    pub fn set_export_comments(&mut self, comments: bool) {
        if *self.project.comments(&self.db) == comments {
            return;
        }
        self.project
            .set_comments(&mut self.db)
            .with_durability(Durability::LOW)
            .to(comments);
    }

    /// Whether the world serves a long-lived process
    /// ([`WorldBuilder::long_lived`]).
    pub fn is_long_lived(&self) -> bool {
        self.kept.is_some()
    }

    /// In a long-lived world, what it keeps of each build.
    pub(crate) fn kept(&self) -> Option<&Kept> {
        self.kept.as_deref()
    }

    /// What cancels the compilations running on this handle, and only on
    /// this one, from any thread: they return [`Cancelled`](crate::Cancelled)
    /// as an edit would make them, and nothing else changes. Other handles,
    /// such as the clones a build makes to run several builds in parallel,
    /// have cancellers of their own.
    ///
    /// A request that comes just as one of a compilation's stages ends can
    /// be missed, and the compilation then finishes:
    /// [`Canceller::is_requested`] still says it came, for a caller that
    /// must answer as if it had stopped.
    pub fn canceller(&self) -> Canceller {
        Canceller {
            token: salsa::Database::cancellation_token(&self.db),
            requested: Arc::default(),
        }
    }

    pub(crate) fn db(&self) -> &Database {
        &self.db
    }

    pub(crate) fn project(&self) -> Project {
        self.project
    }

    /// Changes the map of sources in place: it is taken out of the
    /// database and put back, rather than cloned, so that adding or removing
    /// a source takes time logarithmic in the number of sources, not linear.
    fn edit_sources<R>(
        &mut self,
        f: impl FnOnce(&mut BTreeMap<ProjectPath, SourceFile>) -> R,
    ) -> R {
        let mut sources = self.project.set_sources(&mut self.db).to(BTreeMap::new());
        let result = f(&mut sources);
        self.project
            .set_sources(&mut self.db)
            .with_durability(Durability::LOW)
            .to(sources);
        result
    }

    /// Changes the map of image and data files in place, as
    /// [`Self::edit_sources`] does the sources.
    fn edit_files<R>(&mut self, f: impl FnOnce(&mut BTreeMap<ProjectPath, DataFile>) -> R) -> R {
        let mut files = self.project.set_files(&mut self.db).to(BTreeMap::new());
        let result = f(&mut files);
        self.project
            .set_files(&mut self.db)
            .with_durability(Durability::LOW)
            .to(files);
        result
    }

    /// A file id for a new data file, if it is a text data file (one of
    /// the core's formats, or one a component's importer reads by its
    /// extension) and fewer
    /// than [`MAX_DATA_IDS`] ids, half of all, are taken, so that sources
    /// always get one.
    fn data_id(&mut self, path: &ProjectPath) -> Option<FileId> {
        // The core's text formats, and those its components' importers
        // read by extension (SPEC §3.2), whose errors point into the file.
        let text = path.extension().is_some_and(|ext| {
            ["csv", "tsv", "json", "toml", "yaml", "yml", "txt"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
                || self.project.components(&self.db).components().any(|c| {
                    c.declarations
                        .importers
                        .iter()
                        .flat_map(|i| &i.extensions)
                        .any(|known| ext.eq_ignore_ascii_case(known))
                })
        });
        if !text || self.ids.by_path.len() >= MAX_DATA_IDS {
            return None;
        }
        Arc::make_mut(&mut self.ids).assign(path).ok()
    }

    /// The text of a data file with an id, as a build read it.
    fn data_lines(&self, id: FileId) -> Option<Lines<String>> {
        content_lines(self.data_content(id)?)
    }

    /// The contents of a data file with an id.
    fn data_content(&self, id: FileId) -> Option<&FileContent> {
        let file = self.project.files(&self.db).get(self.ids.path(id)?)?;
        Some(file.content(&self.db))
    }

    fn assign_id(&mut self, path: &ProjectPath) -> Result<FileId, WorldError> {
        if let Some(&id) = self.ids.by_path.get(path) {
            return Ok(id);
        }
        Arc::make_mut(&mut self.ids).assign(path)
    }
}

/// The sources the world has now, `folio.toml` and `folio.lock`. Resolve
/// the diagnostics of a compilation before editing the world: an edit can
/// renumber the spans of the text it changes.
impl Files for World {
    fn path(&self, id: FileId) -> Option<EcoString> {
        World::path(self, id).map(EcoString::from)
    }

    fn source(&self, id: FileId) -> Option<Source> {
        World::source(self, World::path(self, id)?)
    }

    fn lines(&self, id: FileId) -> Option<Lines<String>> {
        match id {
            Self::MANIFEST => Some(self.manifest_text.clone()),
            Self::LOCKFILE => self.lockfile_text.clone(),
            _ => Files::source(self, id)
                .map(|source| source.lines().clone())
                .or_else(|| self.data_lines(id)),
        }
    }

    fn text_start(&self, id: FileId) -> usize {
        match self.text_starts.get(&id) {
            Some(&start) => start,
            None if Files::source(self, id).is_none() => {
                self.data_content(id).map_or(0, content_text_start)
            }
            None => 0,
        }
    }
}

impl Debug for World {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("World")
            .field("manifest", self.manifest())
            .field("sources", &self.ids.by_path)
            .finish_non_exhaustive()
    }
}

/// The most file ids that may be taken when a data file is given one.
const MAX_DATA_IDS: usize = 32_768;

/// The text of a data file's contents as a build read them, if it read them
/// and they are UTF-8: what comes after a leading byte order mark, which the
/// readers leave out and their ranges do not count (SPEC §4.4, #623).
fn content_lines(content: &FileContent) -> Option<Lines<String>> {
    let bytes = content.loaded()?.ok()?;
    let text = bytes.get(content_text_start(content)..)?;
    Some(Lines::new(String::from_utf8(text.to_vec()).ok()?))
}

/// How many bytes of a data file's contents come before its text: the three
/// of a leading UTF-8 byte order mark, if it has one.
fn content_text_start(content: &FileContent) -> usize {
    const BOM: &[u8] = b"\xEF\xBB\xBF";
    match content.loaded() {
        Some(Ok(bytes)) if bytes.starts_with(BOM) => BOM.len(),
        _ => 0,
    }
}

/// The raw id of the first source; 1 and 2 are the manifest and lockfile.
const FIRST_SOURCE_ID: usize = 3;

/// The file ids of the world's sources.
#[derive(Debug, Clone, Default)]
struct FileIds {
    by_path: BTreeMap<ProjectPath, FileId>,
    /// The path of each id, from [`FIRST_SOURCE_ID`] on; `None` for an id
    /// that was freed.
    paths: Vec<Option<ProjectPath>>,
    /// The freed ids, by index into `paths`, which are given out again,
    /// lowest first, once every id has been given out once.
    free: BTreeSet<usize>,
}

impl FileIds {
    /// The path of an id.
    fn path(&self, id: FileId) -> Option<&ProjectPath> {
        let index = usize::from(id.into_raw().get()).checked_sub(FIRST_SOURCE_ID)?;
        self.paths.get(index)?.as_ref()
    }

    /// Gives a path an id: a new one while there are any, so that an id
    /// is not soon given to another path, and after that the lowest freed
    /// one.
    fn assign(&mut self, path: &ProjectPath) -> Result<FileId, WorldError> {
        let raw = |index: usize| {
            u16::try_from(FIRST_SOURCE_ID + index)
                .ok()
                .and_then(NonZeroU16::new)
                .filter(|&raw| FileId::from_raw(raw) != FileId::DETACHED)
        };
        let (index, raw) = match raw(self.paths.len()) {
            Some(raw) => (self.paths.len(), raw),
            None => {
                let index = *self.free.first().ok_or(WorldError::TooManyFiles)?;
                (index, raw(index).expect("a freed id was given out"))
            }
        };
        let id = FileId::from_raw(raw);
        if index == self.paths.len() {
            self.paths.push(Some(path.clone()));
        } else {
            self.free.remove(&index);
            self.paths[index] = Some(path.clone());
        }
        self.by_path.insert(path.clone(), id);
        Ok(id)
    }

    /// Frees the id of a path.
    fn release(&mut self, path: &ProjectPath) {
        if let Some(id) = self.by_path.remove(path)
            && let Some(index) = usize::from(id.into_raw().get()).checked_sub(FIRST_SOURCE_ID)
            && let Some(slot) = self.paths.get_mut(index)
        {
            *slot = None;
            self.free.insert(index);
        }
    }
}

/// The files that diagnostics point into, as they were when
/// [`World::snapshot`] took them: the sources, `folio.toml` and
/// `folio.lock`. It holds no handle on the database, so a host can keep it
/// while the world is edited.
#[derive(Clone)]
pub struct Snapshot {
    ids: Arc<FileIds>,
    sources: Arc<BTreeMap<FileId, Source>>,
    /// The data files with ids, which diagnostics can point into.
    data: Arc<BTreeMap<FileId, FileContent>>,
    manifest_text: Lines<String>,
    lockfile_text: Option<Lines<String>>,
    text_starts: Arc<BTreeMap<FileId, usize>>,
}

impl Snapshot {
    /// The path of a file id: a source, a text data file, `folio.toml` or
    /// `folio.lock`.
    pub fn path(&self, id: FileId) -> Option<&str> {
        match id {
            World::MANIFEST => Some("folio.toml"),
            World::LOCKFILE => Some("folio.lock"),
            _ => self.ids.path(id).map(ProjectPath::as_str),
        }
    }

    /// The source with a file id.
    pub fn source(&self, id: FileId) -> Option<&Source> {
        self.sources.get(&id)
    }
}

impl Files for Snapshot {
    fn path(&self, id: FileId) -> Option<EcoString> {
        Snapshot::path(self, id).map(EcoString::from)
    }

    fn source(&self, id: FileId) -> Option<Source> {
        Snapshot::source(self, id).cloned()
    }

    fn lines(&self, id: FileId) -> Option<Lines<String>> {
        match id {
            World::MANIFEST => Some(self.manifest_text.clone()),
            World::LOCKFILE => self.lockfile_text.clone(),
            _ => Files::source(self, id)
                .map(|source| source.lines().clone())
                .or_else(|| content_lines(self.data.get(&id)?)),
        }
    }

    fn text_start(&self, id: FileId) -> usize {
        match self.text_starts.get(&id) {
            Some(&start) => start,
            None if !self.sources.contains_key(&id) => {
                self.data.get(&id).map_or(0, content_text_start)
            }
            None => 0,
        }
    }
}

impl Debug for Snapshot {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("sources", &self.ids.by_path)
            .finish_non_exhaustive()
    }
}

/// Why a world could not take a file or an edit.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum WorldError {
    /// The path is not a path inside the project.
    InvalidPath(EcoString),
    /// A source must be a `.fol` or `.fsty` file.
    NotSource(ProjectPath),
    /// There is no source at the path.
    NotFound(ProjectPath),
    /// A source was given as a data file.
    IsSource(ProjectPath),
    /// The range is reversed, outside the text, or splits a character.
    InvalidRange(Range<usize>),
    /// Every file id has been given out.
    TooManyFiles,
    /// The path is under the root of a first-party component the compiler
    /// carries as a package, whose files nothing changes (D-1588-1).
    Bundled(ProjectPath),
}

impl Display for WorldError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(path) => write!(f, "`{path}` is not a path in the project"),
            Self::NotSource(path) => {
                write!(
                    f,
                    "`{path}` is not a source: sources are `.fol` and `.fsty` files"
                )
            }
            Self::NotFound(path) => write!(f, "there is no source `{path}`"),
            Self::Bundled(path) => write!(
                f,
                "`{path}` is a file of a first-party component, which comes with the compiler"
            ),
            Self::IsSource(path) => {
                write!(f, "`{path}` is a source: set it with `set_source`")
            }
            Self::InvalidRange(range) => {
                write!(
                    f,
                    "{}..{} is not a range of the text",
                    range.start, range.end
                )
            }
            Self::TooManyFiles => f.write_str("too many files"),
        }
    }
}

impl std::error::Error for WorldError {}

fn project_path(path: &str) -> Result<ProjectPath, WorldError> {
    ProjectPath::new(path).ok_or_else(|| WorldError::InvalidPath(path.into()))
}

/// The path of an image or data file: a project path that is not a
/// source's.
fn file_path(path: &str) -> Result<ProjectPath, WorldError> {
    let path = project_path(path)?;
    if matches!(path.extension(), Some("fol" | "fsty")) {
        return Err(WorldError::IsSource(path));
    }
    Ok(path)
}

fn parse_lockfile(text: Option<&str>) -> Result<Lockfile, Vec<ProjectError>> {
    text.map_or(Ok(Lockfile::default()), |text| {
        Lockfile::parse(text, World::LOCKFILE)
    })
}

fn set_source(db: &mut Database, file: SourceFile, source: Source) {
    file.set_source(db)
        .with_durability(Durability::LOW)
        .to(source);
}

/// The query database.
#[salsa::db]
#[derive(Clone)]
pub(crate) struct Database {
    storage: salsa::Storage<Self>,
    /// Shared by every handle of the world.
    text: Arc<folio_core::text::Cache>,
    /// Shared by every handle of the world.
    layout: Arc<folio_core::layout::Cache>,
    /// Shared by every handle of the world.
    pages: Arc<folio_core::layout::PageCache>,
    /// Shared by every handle of the world, and replaced when the system
    /// fonts are.
    system_faces: Arc<folio_core::fonts::SystemFaces>,
    /// Shared by every handle of the world.
    font_runs: Arc<folio_core::fonts::RunCache>,
    /// Shared by every handle of the world.
    style_interner: Arc<folio_core::style::StyleInterner>,
}

impl Database {
    fn new(hook: Option<Hook>) -> Self {
        let callback = hook.map(|hook| {
            Box::new(move |event: salsa::Event| {
                let event = match event.kind {
                    salsa::EventKind::WillExecute { database_key } => {
                        // The key prints as `query(Id(..))` while a database
                        // is attached, which it is during a query.
                        let key = format!("{database_key:?}");
                        let query = key.split_once('(').map_or(&*key, |(name, _)| name);
                        Event::Execute {
                            query: query.into(),
                        }
                    }
                    salsa::EventKind::DidSetCancellationFlag => Event::Cancel,
                    salsa::EventKind::WillBlockOn { .. } => Event::Block,
                    _ => return,
                };
                hook(&event);
            }) as Box<dyn Fn(salsa::Event) + Send + Sync>
        });
        Self {
            storage: salsa::Storage::new(callback),
            text: Arc::default(),
            layout: Arc::default(),
            pages: Arc::default(),
            system_faces: Arc::default(),
            font_runs: Arc::default(),
            style_interner: Arc::default(),
        }
    }
}

#[salsa::db]
impl salsa::Database for Database {}

#[salsa::db]
impl folio_core::db::Db for Database {
    fn text_cache(&self) -> &folio_core::text::Cache {
        &self.text
    }

    fn layout_cache(&self) -> &folio_core::layout::Cache {
        &self.layout
    }

    fn page_cache(&self) -> &folio_core::layout::PageCache {
        &self.pages
    }

    fn system_faces(&self) -> &folio_core::fonts::SystemFaces {
        &self.system_faces
    }

    fn font_runs(&self) -> &folio_core::fonts::RunCache {
        &self.font_runs
    }

    fn style_interner(&self) -> &folio_core::style::StyleInterner {
        &self.style_interner
    }
}

/// Cancels the compilations running on one handle of a world
/// ([`World::canceller`]). A clone is the same canceller.
#[derive(Clone)]
pub struct Canceller {
    token: salsa::CancellationToken,
    requested: Arc<std::sync::atomic::AtomicBool>,
}

impl Canceller {
    /// Asks the compilations running on the handle to stop: each returns
    /// [`Cancelled`](crate::Cancelled) at its next query. A compilation
    /// that starts on the handle later stops at its first query, so a
    /// canceller is for a handle made for one job and dropped after it.
    pub fn cancel(&self) {
        self.requested
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.token.cancel();
    }

    /// Whether [`Canceller::cancel`] was called.
    pub fn is_requested(&self) -> bool {
        self.requested.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Debug for Canceller {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Canceller")
            .field("requested", &self.is_requested())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use folio_component::{Name, Target};
    use folio_core::db::Build;
    use folio_core::style::{Origin, Rule, cascade, component_sheets_from_source};
    use folio_syntax::Source;

    use super::World;

    /// A rule as the cascade compares it, sources aside.
    fn shape(rule: &Rule) -> String {
        let decls: Vec<String> = rule
            .declarations
            .iter()
            .map(|d| format!("{:?} {:?}", d.prop, d.value))
            .collect();
        format!("{:?} {:?} {decls:?}", rule.priority, rule.selector)
    }

    /// The first-party sheets handed to the core (#1558) give a build's
    /// cascade exactly the rules compiling their text gives, in the blocks
    /// that apply to it, their order following the base sheet's.
    #[test]
    fn handed_sheets_are_the_compiled_ones() {
        // Every native first-party component, each a sheet of its own; a
        // bundled package's sheet is compiled from its text, as any
        // package's is.
        let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\n\n[components]\ninputs = {}\n\
                        multicol = {}\nplot = {}\n";
        let mut world = World::new(manifest).unwrap();
        world.set_source("main.fol", "Text.\n").unwrap();
        let (db, project) = (world.db(), world.project());
        let sheets = component_sheets_from_source(db, project);
        assert!(!sheets.is_empty());
        for sheet in sheets {
            assert!(
                folio_core::style::is_precompiled(&sheet.component, &sheet.text),
                "{}",
                sheet.component
            );
        }
        for variant in [None, Some("markscheme"), Some("other")] {
            for target in [Target::Pdf, Target::Docx, Target::Pptx] {
                let variant = variant.map(|v| Name::new(v).unwrap());
                let build = Build::new(db, project, target, variant.clone());
                let mut got: Vec<String> = cascade(db, build)
                    .rules
                    .iter()
                    .filter(|r| r.priority.origin == Origin::ComponentDefault)
                    .map(shape)
                    .collect();
                let applies = |kind: &str, names: &[ecow::EcoString]| match kind {
                    "variant" => variant
                        .as_ref()
                        .is_some_and(|v| names.iter().any(|n| n == v.as_str())),
                    "target" => names.iter().any(|n| Target::from_name(n) == Some(target)),
                    _ => false,
                };
                let mut expected = Vec::new();
                let mut offset = folio_core::style::base_items();
                for sheet in sheets {
                    for (blocks, rule) in &sheet.rules {
                        if blocks.iter().all(|(kind, names)| applies(kind, names)) {
                            let mut rule = rule.clone();
                            rule.priority.order += offset;
                            expected.push(shape(&rule));
                        }
                    }
                    offset += sheet.items;
                }
                got.sort();
                expected.sort();
                assert_eq!(got, expected, "{variant:?} {target:?}");
            }
        }
    }

    /// Two worlds share the bundled packages' parsed sources, parsed once
    /// per process (#1623), each the source the world would parse.
    #[test]
    fn worlds_share_the_bundled_packages_parsed_sources() {
        let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\n";
        let (a, b) = (World::new(manifest).unwrap(), World::new(manifest).unwrap());
        let mut shared = 0;
        for package in crate::bundled::PACKAGES {
            let root = format!("@{}", package.name);
            for (path, _) in package.files {
                let path = format!("{root}/{path}");
                let (Some(x), Some(y)) = (a.source(&path), b.source(&path)) else {
                    continue;
                };
                assert!(std::ptr::eq(x.text(), y.text()), "{path}");
                let fresh = match path.ends_with(".fsty") {
                    true => Source::stylesheet(x.id(), x.text().to_owned()),
                    false => Source::new(x.id(), x.text().to_owned()),
                };
                assert_eq!(fresh.root(), x.root(), "{path}");
                shared += 1;
            }
        }
        assert!(shared > 0);
    }

    #[test]
    fn a_bundled_package_lists_the_elements_its_files_declare() {
        use folio_syntax::ast;
        for package in crate::bundled::PACKAGES {
            let mut declared = Vec::new();
            for (path, bytes) in package.files {
                if !path.ends_with(".fol") || path.contains('/') {
                    continue;
                }
                let source = Source::detached(std::str::from_utf8(bytes).unwrap());
                let markup = source.root().cast::<ast::Markup<'_>>().unwrap();
                for expr in markup.exprs() {
                    if let ast::Expr::ElementDecl(decl) = expr {
                        declared.push(decl.name().get().to_string());
                    }
                }
            }
            assert_eq!(declared, package.elements, "{}", package.name);
        }
    }

    #[test]
    fn a_bundled_package_a_project_does_not_declare_is_never_parsed() {
        // Texts of their own, so that no other test's world parses the
        // sources this one shares (#1623).
        const PACKAGE: crate::bundled::BundledPackage = crate::bundled::BundledPackage {
            name: "exam",
            elements: &["never-parsed"],
            files: &[
                (
                    "folio-package.toml",
                    b"[package]\nname = \"exam\"\nversion = \"0.0.0\"\n\
                      folio-component = \"1\"\nedition = \"2027\"\n\
                      style = \"never-parsed.fsty\"\n",
                ),
                ("lib.fol", b"#element never-parsed() { kind: block }\n"),
                ("never-parsed.fsty", b"never-parsed { margin: 1pt; }\n"),
            ],
        };
        let manifest = |components: &str| {
            format!(
                "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                 compiler = \"0.0.0\"\nlang = \"en\"\n\n[components]\n{components}"
            )
        };
        let parsed = |world: &World| {
            ["@exam/lib.fol", "@exam/never-parsed.fsty"]
                .map(|path| world.source(path).unwrap().is_parsed())
        };
        let build = |components: &str, main: &str| {
            let mut world = World::builder()
                .components(folio_component::Registry::new())
                .bundled_packages([PACKAGE])
                .build(&manifest(components), None)
                .unwrap();
            world.set_source("main.fol", main).unwrap();
            let compiled = crate::compile(&world, Target::Pdf, None).unwrap();
            (world, compiled.diagnostics)
        };
        // Undeclared, its names come from the list, even where one is used.
        let (world, diagnostics) = build("", "#never-parsed[A block.]\n");
        assert_eq!(parsed(&world), [false, false]);
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some("component-undeclared")
                    && d.message.contains("`never-parsed`")),
            "{diagnostics:?}"
        );
        // Declared, its content files are read, and its stylesheet, a file
        // of the cascade (D-2048-1).
        let (world, _) = build("exam = {}\n", "#never-parsed[A block.]\n");
        assert_eq!(parsed(&world), [true, true]);
    }

    const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                            compiler = \"0.0.0\"\nlang = \"en\"\n";

    /// The span of the first text node of `main.fol` that reads `text`.
    fn text(world: &World, text: &str) -> folio_syntax::Span {
        let source = world.source("main.fol").unwrap();
        let at = source.text().find(text).unwrap();
        folio_syntax::LinkedNode::new(source.root())
            .leaf_at(at, folio_syntax::Side::After)
            .unwrap()
            .span()
    }

    /// Edits and builds give no node an id until a host asks for one
    /// (#358); from then on every change of the sources keeps them up.
    #[test]
    fn node_ids_are_made_when_first_asked_for() {
        let mut world = World::new(MANIFEST).unwrap();
        world.set_source("main.fol", "One.\n\n*Two*.\n").unwrap();
        world.set_source("other.fol", "Other.\n").unwrap();
        world.edit_source("main.fol", 0..3, "First").unwrap();
        world.set_source("other.fol", "Another.\n").unwrap();
        world.remove_source("other.fol");
        let compiled = crate::compile(&world, Target::Pdf, None).unwrap();
        assert!(compiled.output.is_some(), "{:?}", compiled.diagnostics);
        assert!(world.nodes.get().is_none(), "a build made node ids");

        // A handle that asks makes them for every handle.
        let two = world.clone().node_id(text(&world, "Two")).expect("an id");
        assert!(world.nodes.get().is_some());
        world.edit_source("main.fol", 0..5, "1").unwrap();
        world.set_source("new.fol", "New.\n").unwrap();
        assert_eq!(world.node_id(text(&world, "Two")), Some(two));
        assert_eq!(world.node_span(two), Some(text(&world, "Two")));
        let new = world.source("new.fol").unwrap().root().span();
        assert!(world.node_id(new).is_some());
        world.remove_source("new.fol");
        assert_eq!(world.node_id(new), None);
    }

    /// A detached world knows each node by the id this one does, though
    /// nobody had asked for one when it was made.
    #[test]
    fn a_detached_world_has_the_same_node_ids() {
        let mut world = World::new(MANIFEST).unwrap();
        world.set_source("main.fol", "One.\n\n*Two*.\n").unwrap();
        let detached = world.detached();
        world
            .edit_source("main.fol", 0..0, "*New* text.\n\n")
            .unwrap();
        let id = world.node_id(text(&world, "Two"));
        assert!(id.is_some());
        assert_eq!(detached.node_id(text(&detached, "Two")), id);
    }
}
