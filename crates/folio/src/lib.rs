//! The Folio compiler library: the memoised compile pipeline
//! ([`compile`]) and the [`World`] that supplies sources, fonts, files and
//! components (SPEC §2.2).
//!
//! A host builds a [`World`] from the project's manifest and lockfile, sets
//! the sources and files it reads from disk, and compiles a variant for a
//! target, or only checks it ([`check`]): every stage but Emit, with the
//! same diagnostics and no output. Every stage is a memoised query (SPEC
//! §2.3): after an edit, compiling again re-runs only the queries the edit
//! affects, and stops early where a re-run query returns what it returned
//! before. An edit cancels compilations still running on other handles of
//! the world.
//!
//! ```
//! use folio::{Name, Target, World};
//!
//! let mut world = World::new(
//!     "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
//!      [variants.exam]\ntargets = [\"pdf\"]\n",
//! )
//! .unwrap();
//! world.set_source("main.fol", "= Forces\n\nA ball is thrown.\n").unwrap();
//!
//! let exam = Name::new("exam").unwrap();
//! let compiled = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
//! assert!(!compiled.has_errors());
//! assert!(compiled.output.unwrap().starts_with(b"%PDF-"));
//! ```

#![forbid(unsafe_code)]

pub mod affordance;
pub mod bundled;
pub mod caret;
pub mod choose;
pub mod comments;
pub mod complete;
pub mod contributions;
pub mod deck_manifest;
pub mod definition;
pub mod definitions;
pub mod diag;
mod docx;
pub mod docx_outline;
pub mod drag;
mod dynamic;
pub mod edit;
pub mod editable;
pub mod explain;
pub mod export_json;
mod first_party_sheets;
pub mod float_drag;
mod formulas;
pub mod ghosts;
pub mod graphic;
mod grid;
pub mod handles;
pub mod hover;
pub mod inspect;
pub mod labels;
pub mod leaks;
pub mod live;
pub mod loader;
pub mod manifest_edit;
pub mod margin_note;
pub mod mirror;
mod missing;
mod off_slides;
mod office_backdrops;
mod office_pictures;
mod office_shapes;
mod one_column;
pub mod outline;
pub mod outputs;
pub mod pin;
mod pipeline;
pub mod portable;
mod pptx;
mod pptx_template;
pub mod promote;
pub mod query;
pub mod regions;
pub mod rename;
mod scope;
pub mod served;
pub mod span_map;
pub mod spell;
pub mod step_edit;
pub mod store;
pub mod style_edit;
mod switches;
pub mod table_columns;
pub mod templates;
pub mod toolchain;
pub mod typing;
mod world;

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fmt::{self, Display, Formatter};
use std::panic::{self, AssertUnwindSafe};
use std::time::Duration;

use ecow::{EcoString, EcoVec, eco_format};
use folio_core::db::Read;
use folio_core::diag::{Reported, ReportedShown};
use rayon::prelude::*;

pub use folio_component::{
    Abs, Fragment, FragmentItem, GlyphRun, Name, Point, Ratio, Registry, Size, SourceRef, Target,
};
pub use folio_core::db::{BuildMode, Bytes, FileKind, FileRead, Unreadable};
pub use folio_core::diag::{Diagnostic, Edit, Fix, Related, Severity};
pub use folio_core::eval;
pub use folio_core::eval::Limits;
pub use folio_core::fonts::{Face, FontRun, Fonts, Pin};
pub use folio_core::layout;
pub use folio_core::layout::{
    Line, LineRef, Lines, Page, PageMaster, Pages, ParagraphLayout, Stats,
};
pub use folio_core::locate;
pub use folio_core::model;
pub use folio_core::pipeline::slides::{
    Area, DeckSection, Placeholder, Slide, SlideLayout, SlideMaster, SlideSheet, Slides, StepState,
};
pub use folio_core::pipeline::steps::{
    ControlKind, Effect, Effects, SlideSteps, StepControl, StepSet, StepStyle, StepStyles,
};
pub use folio_core::project::{
    Date, FormattingMode, Lockfile, Manifest, OfficeMode, OutputPattern, ProjectError, ProjectPath,
};
pub use folio_core::resolve::{
    Entry, Labelled, Marker, Number, Query, QueryResult, Reference, Resolution,
    Target as ResolveTarget,
};
pub use folio_core::style;
pub use folio_core::text::{SegmentStyle, Text, TextBlock, TextFlow, TextParagraph, TextSource};
pub use folio_fonts::{
    BUNDLED_FAMILIES, FaceKey, FontCache, FontFile, FontHash, FontOrigin, FontSettings, FontStyle,
    FontVariant, PROJECT_FONT_DIR, SystemFont, bundled as bundled_fonts, is_font_path,
    project_fonts, system_fonts,
};
pub use folio_pdf::SvgFonts;
pub use folio_syntax::{FileId, NodeId, Source, Span};
pub use folio_text::{
    Break, BreakKind, Feature, Glyph, Item, ItemKind, Lang, Paragraph, Segment, SegmentKind,
    Shaped, mark_breaks,
};

pub use self::deck_manifest::{DeckManifest, deck_manifest};
pub use self::grid::{GridOverlay, grid_overlay};
pub use self::world::{Canceller, Event, Snapshot, World, WorldBuilder, WorldError};

/// The version of this compiler, which `folio.toml` pins for byte-identical
/// output (SPEC §2.4).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// This compiler as people name it when they report a problem: its
/// version and, when its build named one ([`portable::COMMIT`]), the first
/// twelve digits of its commit, `0.1.0-alpha.1 (0123456789ab)`.
pub fn version_with_commit() -> &'static str {
    static TEXT: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| match portable::COMMIT {
            Some(commit) => format!("{VERSION} ({})", commit.get(..12).unwrap_or(commit)),
            None => VERSION.to_owned(),
        });
    &TEXT
}

/// Compiles a variant of the world's document for a target, through
/// every stage of SPEC §2.1. The variant is `None` only for a project that
/// declares no variants.
///
/// Problems in the document are diagnostics in the result. Compilation is
/// partial (SPEC §12.2): a construct that fails becomes an error marker in
/// place and the rest still compiles, so a target that writes a file has
/// output unless nothing could be produced, as when the entry file is
/// missing ([`Compiled::output`] says which targets write none yet). Fails
/// only when an edit to the world cancels the compilation.
///
/// A panic in a query, a bug in the compiler, unwinds out of it; in a
/// long-lived world ([`WorldBuilder::long_lived`]) it is instead an error
/// with the code `internal-error`, which stands in place of the build's
/// diagnostics, with the last output the build was compiled to, if any.
/// Its sources and files are then what a watcher should watch: those the
/// build last read, and every other source and file of the world.
pub fn compile(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Compiled, Cancelled> {
    kept_compile(world, (variant.cloned(), None, target), || {
        compile_now(world, target, variant)
    })
}

/// Runs `now`, a compilation of `build`: in a long-lived world, keeps what
/// it gave, or answers a panic in a query with what was kept, as
/// [`compile`] says.
fn kept_compile(
    world: &World,
    build: world::KeptBuild,
    now: impl FnOnce() -> Compiled,
) -> Result<Compiled, Cancelled> {
    let Some(kept) = world.kept() else {
        return catch(world, now);
    };
    match isolate(world, now)? {
        Ok(compiled) => {
            kept.update(build, &world.versioned_builds(), |last| {
                last.sources = compiled.sources.clone();
                last.files = compiled.files.clone();
                if compiled.output.is_some() {
                    last.output = compiled.output.clone();
                }
            });
            Ok(compiled)
        }
        Err(panic) => {
            let last = kept.get(&build);
            let kept_output = last.output.is_some();
            let (sources, files) = watched(world, last.sources, last.files);
            Ok(Compiled {
                sources,
                files,
                output: last.output,
                packages: EcoVec::new(),
                diagnostics: EcoVec::from([internal_error(
                    &panic,
                    kept_output.then_some("the last output this build was compiled to is kept"),
                )]),
            })
        }
    }
}

/// Compiles a build, letting panics unwind.
fn compile_now(world: &World, target: Target, variant: Option<&Name>) -> Compiled {
    let db = world.db();
    let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
    let built = pipeline::compile_build(db, build);
    let mut diagnostics = own(
        world,
        build,
        collect(pipeline::compile_build::accumulated::<Reported>(db, build)),
    );
    let found = pipeline::compile_build::accumulated::<ReportedShown>(db, build);
    add_shown(db, build, found, &mut diagnostics);
    diagnostics.extend(pairing(world, variant));
    let off_slides = off_slides::check(world, build, &diagnostics);
    diagnostics.extend(off_slides.warning);
    diagnostics.extend(default_leaks(world, build, true));
    strict_a11y(world, build, &mut diagnostics);
    let mut read = pipeline::compile_build::accumulated::<Read>(db, build);
    read.extend(leak_reads(world, build, true));
    read.extend(pairing_reads(world, variant));
    read.extend(off_slides.reads);
    let key = BuildKey {
        variant: variant.cloned(),
        version: None,
        target,
    };
    let found = outputs::package_files(
        world,
        build,
        &key,
        built.output.is_some(),
        &diagnostics,
        runs_leak_check(world, true),
    );
    diagnostics.extend(found.diagnostics);
    read.extend(found.reads);
    let packages = found.files;
    let files = files(world, read);
    Compiled {
        sources: built.sources.clone(),
        files,
        output: built.output.clone(),
        packages,
        diagnostics,
    }
}

/// Checks a variant of the world's document for a target without
/// emitting it: runs every stage of SPEC §2.1 up to Emit, lays out the
/// pages of a fixed-layout target, and for PDF runs the writer's check of
/// the pages, but writes nothing. The variant is `None` only for a
/// project that declares no variants.
///
/// The diagnostics are those that [`compile`] reports for the build, but
/// for the few that only writing the file finds: an error of the writer
/// itself, such as a font it cannot subset, and a reason for a PDF not to
/// claim PDF/UA-1 that the writer's check does not foresee. After an edit,
/// checking again re-runs only what the edit affects; compiling the same
/// build afterwards reuses the check and only emits. Fails only when an
/// edit to the world cancels the check.
///
/// A panic in a query unwinds out of it, or in a long-lived world is an
/// error with the code `internal-error`, as [`compile`] says.
pub fn check(world: &World, target: Target, variant: Option<&Name>) -> Result<Checked, Cancelled> {
    kept_check(world, (variant.cloned(), None, target), || {
        check_now(world, target, variant)
    })
}

/// Runs `now`, a check of `build`: in a long-lived world, keeps what it
/// gave, or answers a panic in a query with what was kept, as [`check`]
/// says.
fn kept_check(
    world: &World,
    build: world::KeptBuild,
    now: impl FnOnce() -> Checked,
) -> Result<Checked, Cancelled> {
    let Some(kept) = world.kept() else {
        return catch(world, now);
    };
    match isolate(world, now)? {
        Ok(checked) => {
            kept.update(build, &world.versioned_builds(), |last| {
                last.sources = checked.sources.clone();
                last.files = checked.files.clone();
            });
            Ok(checked)
        }
        Err(panic) => {
            let last = kept.get(&build);
            // Compiling now would panic alike, and answer with the kept
            // output.
            let writes = last.output.is_some();
            let (sources, files) = watched(world, last.sources, last.files);
            Ok(Checked {
                sources,
                files,
                writes,
                diagnostics: EcoVec::from([internal_error(
                    &panic,
                    writes.then_some(
                        "compiling this build answers with the last output it was compiled to",
                    ),
                )]),
            })
        }
    }
}

/// Checks a variant of the world's document for a target, as [`check`]
/// does, and keeps the diagnostics that `layout` shows.
pub fn check_with(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    layout: LayoutDiagnostics,
) -> Result<Checked, Cancelled> {
    let mut checked = check(world, target, variant)?;
    checked.diagnostics = layout.filter(checked.diagnostics);
    Ok(checked)
}

/// Which layout diagnostics a front end shows (SPEC §7.9).
///
/// [`compile`] and [`check`] report every diagnostic. Content that runs
/// off its line or page (`overfull-line`, `page-overflow`) is always
/// shown; underfull lines and relaxed widow, orphan, keep and unbreakable
/// constraints ([`layout::DETAIL_CODES`]) only when asked for, as `folio
/// check --layout` asks. `folio build` and plain `folio check` show
/// [`LayoutDiagnostics::Serious`]; the language server and the preview
/// apply the same rule through [`check_with`] or
/// [`LayoutDiagnostics::filter`].
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum LayoutDiagnostics {
    /// Only the layout diagnostics of content that runs off its line or
    /// page; every other diagnostic is kept.
    #[default]
    Serious,
    /// Every diagnostic.
    All,
}

impl LayoutDiagnostics {
    /// Whether a diagnostic is shown.
    pub fn shows(self, diagnostic: &Diagnostic) -> bool {
        self == Self::All
            || !diagnostic
                .code
                .as_deref()
                .is_some_and(|code| layout::DETAIL_CODES.contains(&code))
    }

    /// The diagnostics that are shown, in their order.
    pub fn filter(self, diagnostics: EcoVec<Diagnostic>) -> EcoVec<Diagnostic> {
        if diagnostics.iter().all(|d| self.shows(d)) {
            return diagnostics;
        }
        diagnostics.into_iter().filter(|d| self.shows(d)).collect()
    }
}

/// Checks a build, letting panics unwind.
fn check_now(world: &World, target: Target, variant: Option<&Name>) -> Checked {
    let db = world.db();
    let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
    let checked = pipeline::check_build(db, build);
    let mut diagnostics = own(
        world,
        build,
        collect(pipeline::check_build::accumulated::<Reported>(db, build)),
    );
    let found = pipeline::check_build::accumulated::<ReportedShown>(db, build);
    add_shown(db, build, found, &mut diagnostics);
    diagnostics.extend(pairing(world, variant));
    let off_slides = off_slides::check(world, build, &diagnostics);
    diagnostics.extend(off_slides.warning);
    diagnostics.extend(default_leaks(world, build, false));
    strict_a11y(world, build, &mut diagnostics);
    // A check computes the packages' files as the build would, to report
    // their problems, but does not search them for leaks.
    let key = BuildKey {
        variant: variant.cloned(),
        version: None,
        target,
    };
    let found = outputs::package_files(world, build, &key, checked.writes, &diagnostics, false);
    diagnostics.extend(found.diagnostics);
    Checked {
        sources: checked.sources.clone(),
        files: files(world, {
            let mut read = pipeline::check_build::accumulated::<Read>(db, build);
            read.extend(leak_reads(world, build, false));
            read.extend(pairing_reads(world, variant));
            read.extend(off_slides.reads);
            read.extend(found.reads);
            read
        }),
        writes: checked.writes,
        diagnostics,
    }
}

/// Adds to a build's diagnostics, where the world requires alt text
/// ([`World::set_strict_a11y`]), an error at each image and drawing it
/// shows without one (SPEC §9.4, §11.1), in place of the PDF writer's
/// warning that such an image keeps the file from claiming PDF/UA-1.
fn strict_a11y(
    world: &World,
    build: folio_core::db::Build<'_>,
    diagnostics: &mut EcoVec<Diagnostic>,
) {
    if !world.strict_a11y() {
        return;
    }
    // A template label that shows a field read nowhere is an error
    // (SPEC §5.3, D-960-1).
    for d in diagnostics.make_mut() {
        if d.severity == Severity::Warning && d.code.as_deref() == Some(style::UNREAD_LABEL) {
            d.severity = Severity::Error;
        }
    }
    let found = pipeline::missing_alt(world.db(), build);
    if found.errors.is_empty() {
        return;
    }
    // A template's image is warned of at each element it is shown for.
    let spans: HashSet<_> = found
        .errors
        .iter()
        .map(|e| e.span)
        .chain(found.shown.iter().copied())
        .collect();
    diagnostics.retain(|d| {
        !(d.severity == Severity::Warning
            && d.message.ends_with("has no alt text")
            && spans.contains(&d.span))
    });
    diagnostics.extend(found.errors.iter().cloned());
}

/// The diagnostics of a build without those that only the other variants
/// of its numbering group report. Its shared counters and totals are
/// counted on the group's common tree (SPEC §6.1, §4.5), so the build
/// selects each of the group's variants when it has either, and
/// collects what evaluating, styling and selecting them reports; that
/// belongs to their own builds. Without either, it still evaluates their
/// documents for computed fields (D-794-1), and what that reports is left
/// out likewise. A diagnostic the build's own variant also reports up to
/// the same stage stays.
fn own(
    world: &World,
    build: folio_core::db::Build<'_>,
    diagnostics: EcoVec<Diagnostic>,
) -> EcoVec<Diagnostic> {
    let db = world.db();
    let Some(variant_name) = build.variant(db) else {
        return diagnostics;
    };
    if world
        .manifest()
        .numbering_group(variant_name.as_str())
        .is_none()
    {
        return diagnostics;
    }
    let project = world.project();
    let target = build.target(db);
    let variant = build.variant(db).clone();
    // A build that reads the common tree selects every variant of the
    // group; one that does not still reads their documents, for the
    // computed fields of its components' elements (D-794-1).
    let common = reads_common_tree(world, build);
    let version = build.version(db).clone();
    let build_of = |name: Option<Name>| {
        folio_core::db::Build::versioned(db, project, target, name, version.clone())
    };
    // What the build's own variant reports up to Select (or evaluation,
    // without the common tree).
    let mine: HashSet<&Diagnostic> = if common {
        folio_core::pipeline::select::accumulated::<Reported>(db, build_of(variant.clone()))
    } else {
        model::document::accumulated::<Reported>(db, project, variant.clone(), version.clone())
    }
    .into_iter()
    .map(|r| &r.0)
    .collect();
    // The common tree selects each variant of the group, its own included,
    // through the build `common_build` picks: the variant's build for this
    // target, its PDF build, or one styled without target overlays (SPEC
    // §6.1). What those report and the build's own variant does not belongs
    // to their builds, or to none: a token that only `@target` blocks
    // define, say.
    let names = world
        .manifest()
        .numbering_group(variant.as_ref().map_or("", Name::as_str))
        .map(|g| g.variants.iter().map(|v| v.v.clone()).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut foreign: HashSet<&Diagnostic> = HashSet::new();
    for name in names {
        let own_variant = Some(&name) == variant.as_ref();
        let reported = if common {
            let each = folio_core::variants::common::common_build(db, build_of(Some(name)));
            if own_variant && each == build_of(variant.clone()) {
                continue;
            }
            folio_core::pipeline::select::accumulated::<Reported>(db, each)
        } else if own_variant {
            continue;
        } else {
            model::document::accumulated::<Reported>(db, project, Some(name), version.clone())
        };
        foreign.extend(
            reported
                .into_iter()
                .map(|r| &r.0)
                .filter(|d| !mine.contains(d)),
        );
    }
    // A build with generated drawings styles the group's other variants
    // without them, to find which children each shows (SPEC §3.2): what
    // those first walks report belongs to their builds.
    let drawn = style::styles(db, build)
        .as_ref()
        .is_some_and(|s| s.document.is_some());
    let first_walks: Vec<_> = if drawn {
        let own_first: HashSet<&Diagnostic> =
            style::pre_pass::accumulated::<Reported>(db, build_of(variant.clone()))
                .into_iter()
                .map(|r| &r.0)
                .collect();
        world
            .manifest()
            .numbering_group(variant.as_ref().map_or("", Name::as_str))
            .map(|g| g.variants.iter().map(|v| v.v.clone()).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|name| Some(name) != variant.as_ref())
            .flat_map(|name| style::pre_pass::accumulated::<Reported>(db, build_of(Some(name))))
            .map(|r| &r.0)
            .filter(|d| !own_first.contains(d))
            .collect()
    } else {
        Vec::new()
    };
    foreign.extend(first_walks);
    if foreign.is_empty() {
        return diagnostics;
    }
    diagnostics
        .into_iter()
        .filter(|d| !foreign.contains(d))
        .collect()
}

/// Whether a build read its numbering group's common tree: it shares
/// counters, or shows a total (SPEC §6.1, §4.5).
fn reads_common_tree(world: &World, build: folio_core::db::Build<'_>) -> bool {
    let db = world.db();
    let Some(variant) = build.variant(db) else {
        return false;
    };
    let Some(group) = world.manifest().numbering_group(variant.as_str()) else {
        return false;
    };
    !group.shared_counters.is_empty()
        || folio_core::pipeline::resolution(db, build).is_some_and(|r| {
            r.queries
                .iter()
                .any(|q| matches!(q.result, QueryResult::Total(_)))
        })
}

/// The problems of pairing a variant's instances with those of the other
/// variants of its numbering group (SPEC §6.1). The check reads the other
/// variants' documents, so it runs beside the build, not in it: what
/// evaluating them reports belongs to their own builds.
///
/// It also checks that each shuffle reorders as many items in every variant
/// of the group (SPEC §6.4).
fn pairing(world: &World, variant: Option<&Name>) -> EcoVec<Diagnostic> {
    let mut out =
        folio_core::variants::check_pairing(world.db(), world.project(), variant.cloned()).clone();
    out.extend(folio_core::variants::check_shuffles(
        world.db(),
        world.project(),
        variant,
        None,
    ));
    out
}

/// The files the pairing check read for the other variants of the group,
/// so that a watcher checks the build again when one of them changes.
fn pairing_reads<'a>(world: &'a World, variant: Option<&Name>) -> Vec<&'a Read> {
    let mut read = folio_core::variants::check_pairing::accumulated::<Read>(
        world.db(),
        world.project(),
        variant.cloned(),
    );
    read.extend(folio_core::variants::shuffle_reads(
        world.db(),
        world.project(),
        variant,
        None,
    ));
    read
}

/// The diagnostics a query and the queries it depends on reported, each
/// once.
fn collect(reported: Vec<&Reported>) -> EcoVec<Diagnostic> {
    // A diagnostic that two queries report alike, such as a missing
    // imported file that both the file search and evaluation find, is kept
    // once.
    let mut seen = HashSet::new();
    reported
        .into_iter()
        .filter(|reported| seen.insert(&reported.0))
        .map(|reported| reported.0.clone())
        .collect()
}

/// Adds to a build's diagnostics those about what it shows, each once: of
/// all that were `found`, only those of the build whose slides its deck
/// has, as making a deck looks at others too ([`ReportedShown`]). They are
/// the build's own, whatever other variants report ([`own`]).
fn add_shown(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    found: Vec<&ReportedShown>,
    diagnostics: &mut EcoVec<Diagnostic>,
) {
    if found.is_empty() {
        return;
    }
    let made = pipeline::pptx_build(db, build).shown_id(db);
    for shown in found.into_iter().filter(|s| s.build == made) {
        if !diagnostics.contains(&shown.diagnostic) {
            diagnostics.push(shown.diagnostic.clone());
        }
    }
}

/// The files a query and the queries it depends on read, each once: a
/// file read twice, or read as a source and as data, is listed where it
/// was first read.
fn files(world: &World, read: Vec<&Read>) -> EcoVec<FileRead> {
    let mut seen = HashSet::new();
    // A bundled package's files are the compiler's, not the project's
    // (D-1588-4): nothing watches or lists them.
    read.into_iter()
        .filter(|r| !world.is_bundled(r.0.path.as_str()))
        .filter(|r| seen.insert(&r.0.path))
        .map(|r| r.0.clone())
        .collect()
}

/// What checking a build finds ([`check`]): its diagnostics, without
/// output.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Checked {
    /// The source files the build read, in the order they were found. A
    /// watcher checks again when one of them changes.
    pub sources: EcoVec<ProjectPath>,
    /// Every file the build read or tried to read, with how it read it, as
    /// [`Compiled::files`] lists them.
    pub files: EcoVec<FileRead>,
    /// Whether compiling the build would give a file
    /// ([`Compiled::output`]): its target has a writer, which only PDF has
    /// yet, and the document could be styled. An error of the writer
    /// itself may still leave it without one.
    pub writes: bool,
    /// Every problem found, errors and warnings, in the order the queries
    /// that reported them first ran.
    pub diagnostics: EcoVec<Diagnostic>,
}

impl Checked {
    /// Whether any diagnostic is an error.
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

/// What compiling a build produces: its output and its diagnostics.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Compiled {
    /// The source files the build read, in the order they were found. A
    /// watcher recompiles when one of them changes.
    pub sources: EcoVec<ProjectPath>,
    /// Every file the build read or tried to read, with how it read it, in
    /// the order they were first read: its sources, and the data files and
    /// images that evaluation read. A file named but missing is listed too.
    /// A watcher rebuilds when one of them is added, changed or removed.
    pub files: EcoVec<FileRead>,
    /// The file the target writes: a PDF for [`Target::Pdf`]. `None` when
    /// the document could not be styled, or the target writes no file or
    /// has no writer yet (DOCX and PPTX until M4 and M5, live until M7).
    pub output: Option<Bytes>,
    /// The files packages write beside a PDF where its variant asks for
    /// them (`outputs`, D-1645-1), in the order the variant names them:
    /// none when the PDF is not written.
    pub packages: EcoVec<outputs::PackageFile>,
    /// Every problem found, errors and warnings, in the order the queries
    /// that reported them first ran.
    pub diagnostics: EcoVec<Diagnostic>,
}

impl Compiled {
    /// Whether any diagnostic is an error.
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

/// Evaluates a variant of the world's document into its content tree
/// (SPEC §2.1), or `None` when it could not be evaluated. The variant is
/// `None` only for a project that declares no variants.
///
/// The problems found are the diagnostics that [`compile`] reports for the
/// variant. Evaluation does not depend on the target, so every target of a
/// variant shares it. Fails when an edit to the world cancels it, or a query
/// panics in a long-lived world ([`Failed`]).
pub fn evaluate(world: &World, variant: Option<&Name>) -> Result<Option<eval::Content>, Failed> {
    stage(world, || {
        eval::evaluate(world.db(), world.project(), variant.cloned(), None).clone()
    })
}

/// The files a build reads to evaluate its document, without styling,
/// laying out or writing it, for a front end that needs only them, as
/// `folio fmt` does (#731): the entry file, the stylesheets of the project
/// and of the variant, every file they name literally, and every file
/// evaluation reads, each once, with how it is read. Its second part is
/// the diagnostics of finding and evaluating them, which [`compile`]
/// reports too. Sources are named literally, so every one a build reaches
/// is found from the sources' text, past errors of evaluation, though a
/// syntax error can hide an include, as an unclosed raw block does; a data
/// file that a script names may not be read when an error stops the
/// script first.
///
/// The stylesheet that `[formatting] overrides-sheet` names is read by
/// the cascade, so it is not among them. Fails when an edit to the world
/// cancels it, or a query panics in a long-lived world ([`Failed`]).
pub fn sources_read(
    world: &World,
    build: &BuildKey,
) -> Result<(EcoVec<FileRead>, EcoVec<Diagnostic>), Failed> {
    stage(world, || {
        let db = world.db();
        let project = world.project();
        let (variant, version) = (build.variant.clone(), build.version.clone());
        let key = folio_core::db::Build::versioned(
            db,
            project,
            build.target,
            variant.clone(),
            version.clone(),
        );
        folio_core::db::build_files(db, key);
        eval::evaluate(db, project, variant.clone(), version.clone());
        let mut read = folio_core::db::build_files::accumulated::<Read>(db, key);
        read.extend(eval::evaluate::accumulated::<Read>(
            db,
            project,
            variant.clone(),
            version.clone(),
        ));
        let mut reported = folio_core::db::build_files::accumulated::<Reported>(db, key);
        reported.extend(eval::evaluate::accumulated::<Reported>(
            db, project, variant, version,
        ));
        (files(world, read), collect(reported))
    })
}

/// Builds the document tree of a variant of the world's document (SPEC
/// §4.2), or `None` when it could not be evaluated. The variant is `None`
/// only for a project that declares no variants.
///
/// The problems found are the diagnostics that [`compile`] reports for the
/// variant. Like evaluation, it does not depend on the target. Fails
/// when an edit to the world cancels it, or a query
/// panics in a long-lived world ([`Failed`]).
pub fn document(world: &World, variant: Option<&Name>) -> Result<Option<model::Document>, Failed> {
    stage(world, || {
        model::document(world.db(), world.project(), variant.cloned(), None).clone()
    })
}

/// The document tree of a version of a variant (SPEC §6.2), as [`document`]
/// builds a variant's: the tree [`pages_versioned`] lays out. Without a
/// version it is [`document`].
pub fn document_versioned(
    world: &World,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Option<model::Document>, Failed> {
    stage(world, || {
        model::document(
            world.db(),
            world.project(),
            variant.cloned(),
            version.cloned(),
        )
        .clone()
    })
}

/// Styles a variant of the world's document for a target (SPEC §2.1,
/// §5): the document tree with a computed style for every node, or `None`
/// when the document could not be built. The variant is `None` only for a
/// project that declares no variants.
///
/// The problems found are the diagnostics that [`compile`] reports for the
/// build. Fails when an edit to the world cancels it, or a query
/// panics in a long-lived world ([`Failed`]).
pub fn styles(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<style::Styled>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        style::styles(db, build).clone()
    })
}

/// What a variant of the world's document shows for a target (SPEC §2.1,
/// §6.2, §6.3): its document tree after Select, with the content the
/// variant does not show left out (`display: none`, `#in-variant` of
/// another variant, `#except-variant` of this one, what `show-only` leaves
/// out) and placeholders in place of the content they replace; or `None`
/// when the document could not be styled. The variant is `None` only for a
/// project that declares no variants.
///
/// The problems found are diagnostics that [`compile`] reports for the
/// build. Fails when an edit to the world cancels it, or a query panics in
/// a long-lived world ([`Failed`]).
pub fn select(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<model::Document>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        // What the document before Select uses: a superset of what the
        // selected tree uses.
        let uses = model::uses(
            db,
            world.project(),
            build.variant(db).clone(),
            build.version(db).clone(),
        )
        .clone()
        .unwrap_or_default();
        folio_core::pipeline::selected_root(db, build)
            .map(|root| model::Document::new(root.clone(), uses))
    })
}

/// The slides of a variant of the world's document for a target (SPEC
/// §2.1, §10.1, §11.3): what the Sequence stage split its selected tree
/// into, in document order, each with its blocks, layout, title, pictures
/// and speaker notes; or `None` when nothing in it starts a slide, or the
/// document could not be styled.
///
/// The problems found are diagnostics that [`compile`] reports for the
/// build. Fails when an edit to the world cancels it, or a query panics in
/// a long-lived world ([`Failed`]).
pub fn slides(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<std::sync::Arc<Slides>>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        folio_core::pipeline::sequence(db, build)
            .as_ref()
            .and_then(|sequenced| sequenced.slides.clone())
    })
}

/// The style of each step of each slide of a variant of the world's
/// document for a target (SPEC §2.1, §10.2): what the Step styling stage
/// gives, for the slides of [`slides`] in their order; or `None` when the
/// build is not split into slides, or the document could not be styled.
///
/// Fails when an edit to the world cancels it, or a query panics in a
/// long-lived world ([`Failed`]).
pub fn steps(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<std::sync::Arc<StepStyles>>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        folio_core::pipeline::step_styles(db, build).clone()
    })
}

/// The elements that the rules on component states (SPEC §3.2, §3.5)
/// match in a variant of the world's document for a target, with the
/// rules each matches and when they apply; or `None` when the
/// document could not be styled. Static outputs show no element in a
/// state; [`state_styles`] gives their styles in some, and
/// [`repaint`] a page for them.
///
/// Fails when an edit to the world cancels it, or a query panics in a
/// long-lived world ([`Failed`]).
pub fn states(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<std::sync::Arc<style::StateStyles>>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        style::state_styles(db, build).clone()
    })
}

pub use folio_core::runtime::InputSite;

/// An input of a build (SPEC §10.6) with the number a live presentation
/// keeps its value by across recompiles ([`inputs`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Input {
    /// The input, its name and its scope.
    pub site: InputSite,
    /// Its number in the live runtime: made from the node identity of its
    /// scope ([`World::node_id`]), which instance of that node the scope
    /// is, and its name, so that an edit that keeps the scope and the name
    /// keeps the number, wherever in the scope the input moves and however
    /// its call is rewritten ("Values persist across recompiles, keyed by
    /// scope and name"). Its top bit is set, so that it is never the raw
    /// node id ([`NodeId::into_raw`]) that numbers another dynamic element.
    pub key: u64,
}

/// The inputs of a variant of the world's document for a target (SPEC
/// §10.6), in document order, each with the number that a live
/// presentation keeps its value by: what `folio present` hands the
/// runtime's `Session::recompile` for them. The variant's hidden inputs
/// are not among them, so live regions see their defaults; an input
/// outside every slide, without a name, or named as an earlier one of its
/// scope, which the build reports, is left out.
///
/// Fails when an edit to the world cancels it, or a query panics in a
/// long-lived world ([`Failed`]).
pub fn inputs(world: &World, target: Target, variant: Option<&Name>) -> Result<Vec<Input>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        folio_core::runtime::inputs(db, build)
            .into_iter()
            .map(|site| {
                // A scope made by no node of a source, as no slide is, keys
                // by its span for as long as the span lives.
                let scope = match world.node_id(site.scope) {
                    Some(id) => (0, id.into_raw().get()),
                    None => (1, site.scope.into_raw().get()),
                };
                let key = input_key(scope, site.scope_instance, &site.name);
                Input { site, key }
            })
            .collect()
    })
}

/// FNV-1a of an input's scope (a node id, tagged 0, or a span, tagged 1),
/// its instance and its name, with the top bit set: a key that hash-map
/// order and platform leave alone (SPEC §2.4).
fn input_key((tag, scope): (u8, u64), instance: u64, name: &str) -> u64 {
    let bytes = std::iter::once(tag)
        .chain(scope.to_le_bytes())
        .chain(instance.to_le_bytes())
        .chain(name.bytes());
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    hash | 1 << 63
}

/// Dynamic elements, each with the states its view reports, in any order.
pub type InStates<'a> = [(folio_component::Location, &'a [&'a str])];

/// The names of some elements' states, by location; a text that is no name
/// is no state.
fn state_names(states: &InStates<'_>) -> HashMap<folio_component::Location, Vec<Name>> {
    states
        .iter()
        .map(|(element, names)| {
            (
                *element,
                names.iter().filter_map(|name| Name::new(name)).collect(),
            )
        })
        .collect()
}

/// What the rules on component states make of a variant of the world's
/// document for a target while elements are in some states (SPEC §3.2,
/// §10.5): the style of each group of elements that a rule which then
/// applies matches ([`style::state_style`]), in document order. Empty where
/// none does, or the document could not be styled.
///
/// Fails when an edit to the world cancels it, or a query panics in a
/// long-lived world ([`Failed`]).
pub fn state_styles(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    states: &InStates<'_>,
) -> Result<Vec<style::StateStyle>, Failed> {
    let states = state_names(states);
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        let Some(matched) = style::state_styles(db, build) else {
            return Vec::new();
        };
        let states = states.iter().map(|(l, names)| (*l, &names[..])).collect();
        let styled = matched.groups.iter().filter_map(|group| {
            let active = group.active(&states);
            if active.is_empty() {
                return None;
            }
            style::state_style(db, build, group.root, active).clone()
        });
        styled.collect()
    })
}

/// A page of a variant of the world's document for a target repainted while
/// elements are in some states, as their views report them (SPEC §3.5,
/// §10.5): the page as [`deck_pages`] shows it, with what the rules on
/// those states change painted anew, and the box on the page of what the
/// rules on these elements' states match, which covers what any change of
/// them repaints ([`style::repaint`]). A change of state runs no layout
/// query: it reads the pages laid out before, and styles what the rules
/// match once for each set of them that applies ([`style::state_style`]),
/// so that coming back to states styled before runs no query at all. A page
/// that no rule on their states reaches is unchanged, with no box. `None`
/// when the page does not exist or the document could not be laid out.
///
/// Fails when an edit to the world cancels it, or a query panics in a
/// long-lived world ([`Failed`]).
pub fn repaint(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    page: usize,
    states: &InStates<'_>,
) -> Result<Option<style::Repainted>, Failed> {
    let states = state_names(states);
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        let fragment = &layout::deck_pages(db, build)?.pages.get(page)?.fragment;
        let mut out = style::Repainted {
            fragment: fragment.clone(),
            area: None,
        };
        let states: HashMap<_, _> = states.iter().map(|(l, names)| (*l, &names[..])).collect();
        for group in style::state_styles(db, build)
            .iter()
            .flat_map(|matched| matched.groups.iter())
            .filter(|group| states.keys().any(|element| group.reads(*element)))
        {
            let active = group.active(&states);
            let state = match active.is_empty() {
                true => None,
                false => style::state_style(db, build, group.root, active).as_ref(),
            };
            let painted = style::repaint(&out.fragment, group, state);
            out.fragment = painted.fragment;
            out.area = match (out.area, painted.area) {
                (Some(a), Some(b)) => Some(a.union(b)),
                (a, b) => a.or(b),
            };
        }
        Some(out)
    })
}

/// The value of a component's aggregate (SPEC §3.2) in a variant of the
/// world's document for a target, named qualified (`exam.total-marks`):
/// computed over the numbering group's common tree when the variant is in
/// a group, and over the variant's own tree otherwise; or `None` when the
/// component or aggregate is unknown, the document could not be styled,
/// or the component gives no value. Fails when an edit to the world cancels
/// it, or a query panics in a long-lived world ([`Failed`]).
pub fn aggregate(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    name: &str,
) -> Result<Option<folio_component::Value>, Failed> {
    stage(world, || {
        let db = world.db();
        let (Some(namespace), Some(name)) = name
            .split_once('.')
            .map(|(n, a)| (Name::new(n), Name::new(a)))
            .unwrap_or((None, None))
        else {
            return None;
        };
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        folio_core::aggregate::aggregate(db, build, namespace, name).clone()
    })
}

/// Resolves the counters, markers, labels and cross-references of a variant
/// of the world's document for a target (SPEC §2.1, §4.5): each numbered
/// element's values and number, the marker set before its content, what
/// each label names, and the text each `@label` shows; or `None` when the
/// document could not be styled. Everything is keyed by location. The
/// variant is `None` only for a project that declares no variants.
///
/// The problems found (references that do not resolve, counters that do
/// not exist) are diagnostics that [`compile`] reports for the build. Fails
/// when an edit to the world cancels it, or a query panics in a long-lived
/// world ([`Failed`]).
pub fn resolve(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<Resolution>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        folio_core::pipeline::resolution(db, build).cloned()
    })
}

/// The faces the world's project can use (SPEC §2.5): the bundled
/// families, the project's and locked fonts, and the system fonts, each with
/// what pins it.
///
/// The problems found (files that hold no font, locked fonts that are
/// missing or changed) are diagnostics that [`compile`] reports. Fails
/// when an edit to the world cancels it, or a query
/// panics in a long-lived world ([`Failed`]).
pub fn fonts(world: &World) -> Result<Fonts, Failed> {
    stage(world, || {
        folio_core::fonts::fonts(world.db(), world.project()).clone()
    })
}

/// Shapes the paragraphs of a variant of the world's document for a target
/// (SPEC §7.2): each itemised by script and direction, set in its fonts by
/// fallback, shaped, and with its line-break opportunities and hyphenation
/// points; or `None` when the document could not be styled. The variant
/// is `None` only for a project that declares no variants.
///
/// Paragraphs equal to ones shaped before in this world share their shaped
/// form, so after an edit only the changed paragraphs are shaped again. The
/// problems found are diagnostics that [`compile`] reports. Fails when
/// an edit to the world cancels it, or a query
/// panics in a long-lived world ([`Failed`]).
pub fn text(world: &World, target: Target, variant: Option<&Name>) -> Result<Option<Text>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        folio_core::text::text(db, build).clone()
    })
}

/// Breaks the paragraphs of a variant of the world's document into lines
/// for a target (SPEC §7.2), by Knuth–Plass total fit at the width of the
/// default page master's body; or `None` when the document could not be
/// styled. The variant is `None` only for a project that declares no
/// variants.
///
/// Paragraphs whose content, style and widths are equal to ones broken
/// before in this world share their lines, so after an edit only the
/// changed paragraphs are broken again. Overfull and underfull lines are
/// diagnostics that [`compile`] reports. Fails when an edit to the
/// world cancels it, or a query
/// panics in a long-lived world ([`Failed`]).
pub fn lines(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<Lines>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        layout::lines(db, build).clone()
    })
}

/// [`lines`] in a region `width` wide other than the default page master's
/// body, with each grid as wide as its block is there
/// (`folio_core::layout::lines_in`).
pub fn lines_in(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    width: Abs,
) -> Result<Option<Lines>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        layout::lines_in(db, build, width).cloned()
    })
}

/// Lays out a variant of the world's document for a target into pages
/// (SPEC §7.1): its blocks and lines broken into pages of the default page
/// master, front to back, each page a fragment holding nested
/// fragments for its blocks, with their glyph runs, backgrounds, borders,
/// baselines and keep data; or `None` when the document could not be
/// styled. The variant is `None` only for a project that declares no
/// variants.
///
/// Pages whose content is equal to pages laid out before in this world are
/// taken from the page cache. Constraints that a page break had to relax
/// (widows, orphans, keeps) and content that does not fit on a page are
/// diagnostics that [`compile`] reports. Fails when an edit to the
/// world cancels it, or a query
/// panics in a long-lived world ([`Failed`]).
pub fn pages(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<Pages>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        layout::pages(db, build).clone()
    })
}

/// The pages a variant of the world's document shows in PDF (SPEC §10.1,
/// §10.4): those of [`pages`], except that a deck with steps shows each
/// slide once per step, and a handout each slide once at its last step,
/// each page with its label ([`Pages::labels`]). Fails as [`pages`] does.
pub fn deck_pages(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<Pages>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        layout::deck_pages(db, build).cloned()
    })
}

/// The fonts that text in the SVG images of a variant of the world's
/// document for a target is set in, as the PDF writer sets it (SPEC
/// §11.1), for a front end to give `folio-render`
/// (`folio_render::Fonts::svg_fonts` through
/// [`SvgFonts::database`]): none when no
/// SVG image has text. It reports no diagnostics. Fails when an edit to the
/// world cancels it, or as the other stage functions fail ([`Failed`]).
pub fn svg_fonts(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<SvgFonts, Failed> {
    svg_fonts_versioned(world, target, variant, None)
}

/// [`svg_fonts`] for a version of a variant (SPEC §6.6).
pub fn svg_fonts_versioned(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<SvgFonts, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        pipeline::build_svg_fonts(db, build).clone()
    })
}

/// Lays out the pages of a variant of the world's document for a target
/// through the page with index `last`, or all of them when there are no
/// more ([`layout::pages_through`]): what the preview shows first (SPEC
/// §12.2). Each page is the page [`pages`] gives, and [`pages`] finds the
/// pages laid out here in the page cache afterwards. `None` when the
/// document could not be styled. It reports no diagnostics. Fails when an
/// edit to the world cancels it, or as the other stage functions fail
/// ([`Failed`]).
pub fn pages_through(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    last: usize,
) -> Result<Option<layout::FirstPages>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        layout::pages_through(db, build, last)
    })
}

/// [`pages_through`] for a shuffled version (SPEC §6.4): the
/// first pages that [`pages_versioned`] gives. Without a version it is
/// [`pages_through`].
pub fn pages_through_versioned(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
    last: usize,
) -> Result<Option<layout::FirstPages>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        layout::pages_through(db, build, last)
    })
}

/// Compiles every build the manifest declares, each variant and target in
/// each shuffled version ([`World::versioned_builds`]), in
/// parallel, each on its own handle of the world. Queries that do not read
/// the variant, version or target run once and are shared.
pub fn compile_all(world: &World) -> Vec<Output> {
    compile_versioned_builds(world, world.versioned_builds())
        .into_iter()
        .map(|output| Output {
            variant: output.build.variant,
            version: output.build.version,
            target: output.build.target,
            result: output.result,
        })
        .collect()
}

/// Compiles builds of the world's document, each a variant (`None` only
/// for a project without variants) and a target, as [`compile_all`] does:
/// in parallel, each on its own handle of the world. The outputs are in
/// the order of the builds.
pub fn compile_builds(
    world: &World,
    builds: impl IntoIterator<Item = (Option<Name>, Target)>,
) -> Vec<Output> {
    run_builds(world, builds, compile)
}

/// Checks builds of the world's document without emitting them
/// ([`check`]), as [`compile_builds`] compiles them: in parallel, each on
/// its own handle of the world, the results in the order of the builds.
pub fn check_builds(
    world: &World,
    builds: impl IntoIterator<Item = (Option<Name>, Target)>,
) -> Vec<Output<Checked>> {
    run_builds(world, builds, check)
}

/// Runs `run` on builds in parallel, each on its own handle of the world.
fn run_builds<T: Send>(
    world: &World,
    builds: impl IntoIterator<Item = (Option<Name>, Target)>,
    run: fn(&World, Target, Option<&Name>) -> Result<T, Cancelled>,
) -> Vec<Output<T>> {
    // A handle is not `Sync`, so each build takes its own.
    let builds: Vec<_> = builds
        .into_iter()
        .map(|build| (world.clone(), build))
        .collect();
    builds
        .into_par_iter()
        .map(|(world, (variant, target))| {
            let result = run(&world, target, variant.as_ref());
            Output {
                variant,
                version: None,
                target,
                result,
            }
        })
        .collect()
}

/// The result of one build of [`compile_all`] or [`compile_builds`]
/// (what it compiled to), or of [`check_builds`] (what checking it found).
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Output<T = Compiled> {
    /// The variant, or `None` for a project without variants.
    pub variant: Option<Name>,
    /// The shuffled version: `None` for a project without
    /// versions, and for every build of [`compile_builds`] and
    /// [`check_builds`], which keep the source order.
    pub version: Option<Name>,
    /// The target.
    pub target: Target,
    /// What compiling or checking it produced.
    pub result: Result<T, Cancelled>,
}

/// A compilation was stopped by an edit to the world, so its result would
/// have been stale. Compile again to get a current one.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Cancelled;

impl Display for Cancelled {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("the compilation was cancelled by an edit")
    }
}

impl std::error::Error for Cancelled {}

/// Why a stage function ([`evaluate`], [`document`], [`styles`],
/// [`select`], [`aggregate`], [`resolve`], [`fonts`], [`text`],
/// [`lines`], [`pages`], [`pages_through`], [`pages_versioned`], and
/// [`query::run`]) gave no result.
///
/// A panic in a query, a bug in the compiler, unwinds out of a stage
/// function, as out of [`compile`]; in a long-lived world
/// ([`WorldBuilder::long_lived`]) it is [`Failed::Internal`] instead, so
/// that a language server or a preview that asks for one stage stays up.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Failed {
    /// An edit to the world cancelled it, as [`Cancelled`] says: run it
    /// again for a current result.
    Cancelled,
    /// In a long-lived world, a query panicked. The diagnostic is the
    /// `internal-error` that [`compile`] reports for it, naming what the
    /// panic said. When the query panicked in another build that this one
    /// waited for, salsa does not say which query it was, so the diagnostic
    /// names the first panic of the world's revision.
    Internal(Diagnostic),
}

impl From<Cancelled> for Failed {
    fn from(Cancelled: Cancelled) -> Self {
        Self::Cancelled
    }
}

impl Display for Failed {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => Display::fmt(&Cancelled, f),
            Self::Internal(diagnostic) => f.write_str(&diagnostic.message),
        }
    }
}

impl std::error::Error for Failed {}

// ---- shuffled versions (SPEC §6.4) ----

/// One build of a project: a variant (`None` only for a project without
/// variants), a shuffled version (`None` for a project without
/// versions, or a build that keeps the source order) and a target.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct BuildKey {
    /// The variant.
    pub variant: Option<Name>,
    /// The version.
    pub version: Option<Name>,
    /// The target.
    pub target: Target,
}

/// The result of one build of [`compile_versioned_builds`] or
/// [`check_versioned_builds`].
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct VersionedOutput<T = Compiled> {
    /// The build.
    pub build: BuildKey,
    /// What compiling or checking it produced.
    pub result: Result<T, Cancelled>,
}

/// Compiles a version of a variant of the world's document for a target,
/// as [`compile`] compiles a variant: the build sees `version` as the
/// version, and shares numbering only with the same version's variants.
/// Without a version it is [`compile`]. In a long-lived world, a panic in
/// a query is an `internal-error` with the version's last output, as
/// [`compile`] says.
pub fn compile_versioned(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Compiled, Cancelled> {
    let Some(version) = version else {
        return compile(world, target, variant);
    };
    let now = || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            Some(version.clone()),
        );
        let built = pipeline::compile_build(db, build);
        let mut diagnostics = own(
            world,
            build,
            collect(pipeline::compile_build::accumulated::<Reported>(db, build)),
        );
        let found = pipeline::compile_build::accumulated::<ReportedShown>(db, build);
        add_shown(db, build, found, &mut diagnostics);
        diagnostics.extend(version_pairing(world, variant, version));
        let off_slides = off_slides::check(world, build, &diagnostics);
        diagnostics.extend(off_slides.warning);
        diagnostics.extend(default_leaks(world, build, true));
        strict_a11y(world, build, &mut diagnostics);
        let mut read = pipeline::compile_build::accumulated::<Read>(db, build);
        read.extend(leak_reads(world, build, true));
        read.extend(version_pairing_reads(world, variant, version));
        read.extend(off_slides.reads);
        let key = BuildKey {
            variant: variant.cloned(),
            version: Some(version.clone()),
            target,
        };
        let found = outputs::package_files(
            world,
            build,
            &key,
            built.output.is_some(),
            &diagnostics,
            runs_leak_check(world, true),
        );
        diagnostics.extend(found.diagnostics);
        read.extend(found.reads);
        let packages = found.files;
        Compiled {
            sources: built.sources.clone(),
            files: files(world, read),
            output: built.output.clone(),
            packages,
            diagnostics,
        }
    };
    kept_compile(
        world,
        (variant.cloned(), Some(version.clone()), target),
        now,
    )
}

/// Checks a version of a variant of the world's document for a target
/// without emitting it, as [`check`] checks a variant. Without a version it
/// is [`check`].
pub fn check_versioned(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Checked, Cancelled> {
    let Some(version) = version else {
        return check(world, target, variant);
    };
    let now = || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            Some(version.clone()),
        );
        let checked = pipeline::check_build(db, build);
        let mut diagnostics = own(
            world,
            build,
            collect(pipeline::check_build::accumulated::<Reported>(db, build)),
        );
        let found = pipeline::check_build::accumulated::<ReportedShown>(db, build);
        add_shown(db, build, found, &mut diagnostics);
        diagnostics.extend(version_pairing(world, variant, version));
        let off_slides = off_slides::check(world, build, &diagnostics);
        diagnostics.extend(off_slides.warning);
        diagnostics.extend(default_leaks(world, build, false));
        strict_a11y(world, build, &mut diagnostics);
        let key = BuildKey {
            variant: variant.cloned(),
            version: Some(version.clone()),
            target,
        };
        let found = outputs::package_files(world, build, &key, checked.writes, &diagnostics, false);
        diagnostics.extend(found.diagnostics);
        let mut read = pipeline::check_build::accumulated::<Read>(db, build);
        read.extend(leak_reads(world, build, false));
        read.extend(version_pairing_reads(world, variant, version));
        read.extend(off_slides.reads);
        read.extend(found.reads);
        Checked {
            sources: checked.sources.clone(),
            files: files(world, read),
            writes: checked.writes,
            diagnostics,
        }
    };
    kept_check(
        world,
        (variant.cloned(), Some(version.clone()), target),
        now,
    )
}

/// Compiles builds with their versions, as [`compile_builds`] does: in
/// parallel, each on its own handle of the world, the outputs in the order
/// of the builds. [`World::versioned_builds`] lists every build declared.
pub fn compile_versioned_builds(
    world: &World,
    builds: impl IntoIterator<Item = BuildKey>,
) -> Vec<VersionedOutput> {
    run_versioned_builds(world, builds, compile_versioned)
}

/// Checks builds with their versions without emitting them, as
/// [`check_builds`] does.
pub fn check_versioned_builds(
    world: &World,
    builds: impl IntoIterator<Item = BuildKey>,
) -> Vec<VersionedOutput<Checked>> {
    run_versioned_builds(world, builds, check_versioned)
}

/// Compiles or checks one versioned build: [`compile_versioned`] or
/// [`check_versioned`].
type VersionedRun<T> = fn(&World, Target, Option<&Name>, Option<&Name>) -> Result<T, Cancelled>;

/// Runs `run` on builds in parallel, each on its own handle of the world.
fn run_versioned_builds<T: Send>(
    world: &World,
    builds: impl IntoIterator<Item = BuildKey>,
    run: VersionedRun<T>,
) -> Vec<VersionedOutput<T>> {
    let builds: Vec<_> = builds
        .into_iter()
        .map(|build| (world.clone(), build))
        .collect();
    builds
        .into_par_iter()
        .map(|(world, build)| {
            let result = run(
                &world,
                build.target,
                build.variant.as_ref(),
                build.version.as_ref(),
            );
            VersionedOutput { build, result }
        })
        .collect()
}

// ---- The leak check (SPEC §6.4) ----

/// Checks that what a version of a variant does not show reaches none of
/// its output for a target (SPEC §6.4, [`leaks`]): by the provenance of
/// everything the writer is given, and by searching the written file's
/// text, as a reader sees it, for the text of what the variant does not
/// show. The result is the leaks found, each an error with the code
/// [`leaks::LEAK`] or [`leaks::LEAK_TEXT`] at the hidden node; it holds
/// none of the build's other diagnostics, which [`check_versioned`] and
/// [`compile_versioned`] report. A build whose document cannot be styled
/// or written, and a target without a writer yet, has nothing to check.
///
/// `folio check --leaks` runs it after checking each build, and compiling
/// and checking run it on every build where [`checks_leaks_by_default`]
/// holds: CI builds, strict mode, and projects with two or more variants in
/// a numbering group unless `[leaks] check` says otherwise. Fails only when
/// an edit to the world cancels the check; in a long-lived world a panic in a query is an
/// `internal-error`, as [`compile`] says.
pub fn check_leaks(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<EcoVec<Diagnostic>, Cancelled> {
    let now = || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        leaks::leaks(db, build).clone()
    };
    if world.kept().is_none() {
        return catch(world, now);
    }
    Ok(isolate(world, now)?.unwrap_or_else(|panic| EcoVec::from([internal_error(&panic, None)])))
}

/// Checks builds for leaks ([`check_leaks`]) as [`check_versioned_builds`]
/// checks them: in parallel, each on its own handle of the world, the
/// results in the order of the builds.
pub fn check_leaks_builds(
    world: &World,
    builds: impl IntoIterator<Item = BuildKey>,
) -> Vec<VersionedOutput<EcoVec<Diagnostic>>> {
    run_versioned_builds(world, builds, check_leaks)
}

/// Whether every build of the world's project is checked for leaks
/// without being asked (SPEC §6.4): in a CI build ([`BuildMode::Ci`],
/// `--ci`), in strict mode (`[formatting] mode = "strict"`, SPEC §5.5), and
/// as `[leaks] check` in `folio.toml` says, which is on by default for a
/// project with two or more variants in a numbering group, such as an exam
/// and its mark scheme (D-602-1). Then [`compile`] and its kin add the
/// leaks of each build ([`check_leaks`]) to its diagnostics, so a build
/// that leaks has errors and its output is not written; [`check`] and its
/// kin do too, except in watch mode and in a long-lived world
/// ([`WorldBuilder::long_lived`]), where checks run on every edit; the
/// outputs that `folio watch` writes are checked when they are compiled.
/// Other builds are checked when `folio check --leaks` asks.
pub fn checks_leaks_by_default(world: &World) -> bool {
    let db = world.db();
    let project = world.project();
    // Strict mode as the manifest sets it or the command line forces it
    // (`folio build --strict`): one source of truth (SPEC §5.5).
    *project.mode(db) == BuildMode::Ci
        || strict_mode(world) == FormattingMode::Strict
        || leaks_by_manifest(world.manifest())
}

/// Whether the manifest asks every build to run the leak check: `[leaks]
/// check`, or, when it is not given, whether a numbering group has two or
/// more variants, which share numbers and so can leak into each other
/// (D-602-1).
fn leaks_by_manifest(manifest: &Manifest) -> bool {
    match &manifest.leaks.check {
        Some(check) => check.v,
        None => manifest
            .numbering_groups
            .iter()
            .any(|group| group.variants.len() >= 2),
    }
}

/// Whether a build of the world is checked for leaks without being asked
/// ([`checks_leaks_by_default`]); `emitting` for a build that is compiled
/// rather than checked.
fn runs_leak_check(world: &World, emitting: bool) -> bool {
    // A check on every edit, as watch mode and a long-lived world such as
    // the language server's make, does not write the PDF to search it.
    let per_edit = *world.project().mode(world.db()) == BuildMode::Watch || world.kept().is_some();
    checks_leaks_by_default(world) && (emitting || !per_edit)
}

/// The leaks of a build that is checked for leaks without being asked.
fn default_leaks(
    world: &World,
    build: folio_core::db::Build<'_>,
    emitting: bool,
) -> EcoVec<Diagnostic> {
    if !runs_leak_check(world, emitting) {
        return EcoVec::new();
    }
    leaks::leaks(world.db(), build).clone()
}

/// The files that the leak check of a build read, such as those of the
/// other variants it selects, when it runs without being asked.
fn leak_reads<'db>(
    world: &'db World,
    build: folio_core::db::Build<'db>,
    emitting: bool,
) -> Vec<&'db Read> {
    if !runs_leak_check(world, emitting) {
        return Vec::new();
    }
    leaks::leaks::accumulated::<Read>(world.db(), build)
}

/// The pages of a version of a variant of the world's document for a
/// target, as [`pages`] lays out a variant, and fails as it does. Without
/// a version it is [`pages`].
pub fn pages_versioned(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Option<Pages>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        layout::pages(db, build).clone()
    })
}

/// [`text`] for a shuffled version (SPEC §6.4): the paragraphs
/// of a variant of the world's document for a target, as the version sets
/// them; `version` is `None` for a project without versions, as in
/// [`World::versioned_builds`]. Fails as [`text`] does.
pub fn text_versioned(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Option<Text>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        folio_core::text::text(db, build).clone()
    })
}

/// The faces, as indices into [`fonts`]' faces, that a build would set its
/// text, its formulas and the labels of its page backdrops in if
/// `folio.lock` locked none of their families: what `folio fonts lock` locks
/// (SPEC §2.5). A face the lock lacks is among them where this machine has
/// one closer to the look a text asks for than the locked ones. `None` when
/// the document could not be styled.
pub fn faces_to_lock(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Option<std::collections::BTreeSet<usize>>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        folio_core::fonts::faces_to_lock(db, build)
    })
}

/// [`pairing`] for a version: the version's variants pair with each other.
fn version_pairing(world: &World, variant: Option<&Name>, version: &Name) -> EcoVec<Diagnostic> {
    let mut out = folio_core::variants::check_version_pairing(
        world.db(),
        world.project(),
        variant.cloned(),
        Some(version.clone()),
    )
    .clone();
    out.extend(folio_core::variants::check_shuffles(
        world.db(),
        world.project(),
        variant,
        Some(version),
    ));
    out
}

/// [`pairing_reads`] for a version.
fn version_pairing_reads<'a>(
    world: &'a World,
    variant: Option<&Name>,
    version: &Name,
) -> Vec<&'a Read> {
    let mut read = folio_core::variants::check_version_pairing::accumulated::<Read>(
        world.db(),
        world.project(),
        variant.cloned(),
        Some(version.clone()),
    );
    read.extend(folio_core::variants::shuffle_reads(
        world.db(),
        world.project(),
        variant,
        Some(version),
    ));
    read
}

/// Runs the queries of a stage function: as [`catch`] does, or, in a
/// long-lived world, as [`isolate`] does, with a panic as
/// [`Failed::Internal`].
fn stage<T>(world: &World, f: impl FnOnce() -> T) -> Result<T, Failed> {
    if world.kept().is_none() {
        return Ok(catch(world, f)?);
    }
    isolate(world, f)?.map_err(|panic| Failed::Internal(internal_error(&panic, None)))
}

/// Runs queries, turning salsa's cancellation unwind into [`Cancelled`].
/// A panic in a query unwinds on, recorded first in a long-lived world
/// ([`record_panic`]).
fn catch<T>(world: &World, f: impl FnOnce() -> T) -> Result<T, Cancelled> {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => Ok(value),
        Err(payload) => match payload.downcast::<salsa::Cancelled>() {
            Ok(cancelled) => match *cancelled {
                salsa::Cancelled::PropagatedPanic => {
                    let message = propagated_panic(world);
                    panic!("{message}")
                }
                _ => Err(Cancelled),
            },
            Err(payload) => {
                record_panic(world, &panic_message(&*payload));
                panic::resume_unwind(payload)
            }
        },
    }
}

/// Whether an edit has cancelled the world's revision. The edit waits for
/// this handle, so the revision stays cancelled while it is asked.
fn cancelled_by_edit(world: &World) -> bool {
    salsa::Cancelled::catch(AssertUnwindSafe(|| {
        salsa::Database::unwind_if_revision_cancelled(world.db())
    }))
    .is_err()
}

/// Runs queries for a long-lived world, turning salsa's cancellation
/// unwind into [`Cancelled`] and a panic in a query, on this thread or
/// another, into what it said.
fn isolate<T>(world: &World, f: impl FnOnce() -> T) -> Result<Result<T, EcoString>, Cancelled> {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => Ok(Ok(value)),
        Err(payload) => match payload.downcast::<salsa::Cancelled>() {
            Ok(cancelled) => match *cancelled {
                salsa::Cancelled::PropagatedPanic => Ok(Err(propagated_panic(world))),
                _ => Err(Cancelled),
            },
            Err(payload) => {
                let message = panic_message(&*payload);
                record_panic(world, &message);
                Ok(Err(message))
            }
        },
    }
}

/// In a long-lived world, records what a panic in a query of the current
/// revision said, for the builds that waited for the query
/// ([`propagated_panic`]).
fn record_panic(world: &World, message: &str) {
    if let Some(kept) = world.kept() {
        kept.record_panic(salsa::plumbing::current_revision(world.db()), message);
    }
}

/// How long a build that waited for a query that panicked waits, at most,
/// for the build that ran it to record what the panic said. That build
/// records it once it has unwound, which takes no longer than the parallel
/// work it waits for on the way, such as shaping the paragraphs in hand.
const PANIC_WAIT: Duration = Duration::from_secs(2);

/// What a query that this thread waited for and that panicked said: salsa
/// gives the waiting thread no payload, so it is the first panic recorded
/// in the current revision ([`record_panic`]), when there is one in time,
/// or else a message that says only that a query panicked. A query that an
/// edit stopped tells the queries waiting for it that it was cancelled
/// (the patched salsa of `third_party/salsa`, D-486-1), so they see the
/// edit's cancellation themselves and never come here: this is always a
/// panic, an edit pending or not.
fn propagated_panic(world: &World) -> EcoString {
    const UNKNOWN: &str = "a query panicked earlier or on another thread";
    let Some(kept) = world.kept() else {
        return UNKNOWN.into();
    };
    let revision = salsa::plumbing::current_revision(world.db());
    // In slices, so that an edit that waits for this handle waits little:
    // once one is pending, the record is taken if it is there already.
    const SLICE: Duration = Duration::from_millis(10);
    let mut waited = Duration::ZERO;
    loop {
        if let Some(message) = kept.panic_of(revision, SLICE) {
            return message;
        }
        waited += SLICE;
        if waited >= PANIC_WAIT || cancelled_by_edit(world) {
            return UNKNOWN.into();
        }
    }
}

/// What a panic said, when it said it with a string.
fn panic_message(payload: &(dyn Any + Send)) -> EcoString {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).into()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.as_str().into()
    } else {
        "a query panicked".into()
    }
}

/// What a watcher watches after a build panicked: the sources and files
/// that its last compilation or check that did not panic read, and then
/// every other source and file of the world, since the build that panicked
/// may have read more (SPEC §12.2). The kind of a file that the build is
/// not known to have read is told by its extension. A file that the build
/// that panicked named but the world lacks is not listed: a watcher that
/// needs it watches the project's directory. `folio.toml`, `folio.lock`
/// and the fonts are not listed either; a watcher always watches them.
fn watched(
    world: &World,
    mut sources: EcoVec<ProjectPath>,
    mut files: EcoVec<FileRead>,
) -> (EcoVec<ProjectPath>, EcoVec<FileRead>) {
    let mut seen: HashSet<ProjectPath> = files.iter().map(|f| f.path.clone()).collect();
    let listed: HashSet<ProjectPath> = sources.iter().cloned().collect();
    for path in world.source_paths() {
        if !listed.contains(path) {
            sources.push(path.clone());
        }
        if seen.insert(path.clone()) {
            let kind = match extension(path).as_deref() {
                Some("fsty") => FileKind::Stylesheet,
                _ => FileKind::Content,
            };
            files.push(FileRead {
                path: path.clone(),
                kind,
            });
        }
    }
    for path in world.file_paths() {
        if seen.insert(path.clone()) {
            let kind = match extension(path).as_deref() {
                Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg") => FileKind::Image,
                Some("potx" | "pptx") => FileKind::Template,
                _ => FileKind::Data,
            };
            files.push(FileRead {
                path: path.clone(),
                kind,
            });
        }
    }
    (sources, files)
}

/// A path's extension, in lower case.
fn extension(path: &ProjectPath) -> Option<String> {
    let (_, extension) = path.as_str().rsplit_once('.')?;
    (!extension.contains('/')).then(|| extension.to_ascii_lowercase())
}

/// The error that stands for a panic in a query in a long-lived world: a
/// bug in the compiler, not in the document, so it points at no source.
/// `kept` is a hint on the output kept, when there is one.
fn internal_error(message: &str, kept: Option<&str>) -> Diagnostic {
    let mut error = Diagnostic::error(
        folio_syntax::DiagSpan::detached(),
        eco_format!("internal error: the compiler panicked: {message}"),
    );
    error.code = Some("internal-error".into());
    error.hints.push(
        "this is a bug in Folio, not in the document; editing the document may work around it"
            .into(),
    );
    error.hints.extend(kept.map(EcoString::from));
    error
}

// ---- Local overrides (SPEC §5.4) ----

pub use folio_core::style::{OVERRIDE_LITERAL, Override, OverrideForm};

/// The local overrides that builds of the world's document read (SPEC
/// §5.4), for `folio check --report overrides` and the language server:
/// the id rules of the overrides stylesheet, and the scoped rules, layout
/// hints, `override` fields and `styled` spans of the content each build
/// evaluates. Each override is listed once, however many builds read it,
/// in the order of the builds and then of the document, the id rules of a
/// build first.
///
/// What evaluating and styling the builds finds is reported by [`check`]
/// and [`compile`], not here. Fails when an edit to the world cancels it,
/// and, in a long-lived world, when a query panics: then with the
/// `internal-error` diagnostic, as the stage functions fail (D-492-1).
pub fn overrides(
    world: &World,
    builds: impl IntoIterator<Item = BuildKey>,
) -> Result<Vec<Override>, Failed> {
    let builds: Vec<BuildKey> = builds.into_iter().collect();
    let now = || {
        let db = world.db();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for key in &builds {
            let build = folio_core::db::Build::versioned(
                db,
                world.project(),
                key.target,
                key.variant.clone(),
                key.version.clone(),
            );
            for item in style::local_overrides(db, build) {
                if seen.insert((
                    item.form,
                    item.span,
                    item.scope.clone(),
                    item.subject.clone(),
                )) {
                    out.push(item.clone());
                }
            }
        }
        out
    };
    stage(world, now)
}

// ---- The export report (SPEC §2.5, §11.2) ----

pub use folio_ooxml::report::{
    Coverage, DirectReason, EffectCount, ReportItem, ReportStyleKind, Split, SplitReason, Still,
    StillReason, StyleOrigin,
};

/// The export report of one DOCX or PPTX build ([`export_report`]): what
/// its file could not say as Office says it (SPEC §2.5, §11.2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExportReport {
    /// The build.
    pub build: BuildKey,
    /// Its items, in the order the writer first reported them: the
    /// properties left out and written as direct formatting, the fonts
    /// the file uses, and for DOCX where each style landed (the mapping
    /// report); then, for PPTX, the animation coverage of each slide that
    /// has steps or animates ([`ReportItem::Animation`], #127).
    pub items: Vec<ExportItem>,
}

impl ExportReport {
    /// The animation coverage of the report's deck in sum (#127), or
    /// `None` where no slide has steps or animates, as in every DOCX
    /// build.
    pub fn coverage_summary(&self) -> Option<CoverageSummary> {
        let mut sum = CoverageSummary::default();
        for item in &self.items {
            let ReportItem::Animation(c) = &item.item else {
                continue;
            };
            sum.slides += 1;
            sum.powerpoint_slides += c.slides;
            sum.steps += c.steps;
            sum.clicks += c.clicks;
            let effects = c.effect_count();
            sum.effects += effects;
            sum.slides_with_effects += u32::from(effects > 0);
            sum.swaps += c.swaps;
            sum.splits += c.splits.len() as u32;
            sum.motions += c.motions;
            sum.flipbooks += c.flipbooks;
            sum.timed += c.timed;
            sum.interactive += c.interactive;
            sum.frame_slides += c.frame_slides;
            sum.samples += c.samples;
            sum.transitions += u32::from(c.transition.is_some());
            sum.still += c.still.len() as u32;
        }
        (sum.slides > 0).then_some(sum)
    }
}

/// The animation coverage of a deck in sum ([`ExportReport::coverage_summary`]):
/// the totals of its slides' [`Coverage`] entries, over the slides that
/// have steps or animate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CoverageSummary {
    /// The slides with an entry.
    pub slides: u32,
    /// The PowerPoint slides they make.
    pub powerpoint_slides: u32,
    /// Their steps.
    pub steps: u32,
    /// The clicks of their build sequences.
    pub clicks: u32,
    /// Their native effects, the halves of swaps included.
    pub effects: u32,
    /// The slides with a native effect.
    pub slides_with_effects: u32,
    /// The swaps among the effects.
    pub swaps: u32,
    /// The step changes that start a PowerPoint slide.
    pub splits: u32,
    /// The motion paths.
    pub motions: u32,
    /// The flipbooks played on one slide.
    pub flipbooks: u32,
    /// The dynamic elements played on one slide.
    pub timed: u32,
    /// The dynamic elements that clicks on them play on one slide.
    pub interactive: u32,
    /// The slides of flipbooks' frames.
    pub frame_slides: u32,
    /// The slides of live regions' samples.
    pub samples: u32,
    /// The slides with a transition.
    pub transitions: u32,
    /// What PowerPoint does not play.
    pub still: u32,
}

/// One item of an [`ExportReport`], with where in the source it was
/// first met.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExportItem {
    /// What the writer reported.
    pub item: ReportItem,
    /// The source node of the first instance of a property left out or
    /// written directly, when the writer knows it; `None` for a style or
    /// a font, which no one place in the source gives.
    pub span: Option<Span>,
}

/// The export reports of those of `builds` whose target is DOCX or PPTX
/// (SPEC §2.5, §11.2), for `folio build --report export`, `folio check
/// --report export` and the editors: one per build whose file the Office
/// writer wrote, in the order given, whether or not the build has errors
/// that stop [`compile`] from giving it as output (the command line lists
/// only builds without errors). A build of another target, and one whose
/// document could not be styled or written, has none; [`check`] and
/// [`compile`] report why.
///
/// The report comes from the same write as the build's output, so after
/// [`compile`] or [`check`] of a build it costs nothing to read. Fails as
/// [`overrides`] does.
pub fn export_report(
    world: &World,
    builds: impl IntoIterator<Item = BuildKey>,
) -> Result<Vec<ExportReport>, Failed> {
    let builds: Vec<BuildKey> = builds.into_iter().collect();
    let now = || {
        let db = world.db();
        let mut out = Vec::new();
        for key in &builds {
            let build = folio_core::db::Build::versioned(
                db,
                world.project(),
                key.target,
                key.variant.clone(),
                key.version.clone(),
            );
            let (report, provenance) = match key.target {
                Target::Docx => {
                    let office = pipeline::docx_package(db, build);
                    if office.written.is_none() {
                        continue;
                    }
                    let made = pipeline::docx_made(db, build).as_ref();
                    (&office.report, made.map(|m| &m.provenance[..]))
                }
                Target::Pptx => {
                    let office = pipeline::pptx_written(db, build);
                    if office.written.is_none() {
                        continue;
                    }
                    let made = pipeline::pptx_made(db, build).as_ref();
                    (&office.report, made.map(|m| &m.provenance[..]))
                }
                Target::Pdf | Target::Live => continue,
            };
            let span_of = |first: &Option<folio_ooxml::provenance::ProvenanceId>| {
                let id = (*first)?;
                let (span, _) = provenance?.get(id.0 as usize)?;
                (!span.is_detached()).then_some(*span)
            };
            let mut items: Vec<ExportItem> = report
                .items()
                .iter()
                .map(|item| ExportItem {
                    span: match item {
                        ReportItem::Unsupported { first, .. }
                        | ReportItem::Direct { first, .. }
                        | ReportItem::Picture { first, .. }
                        | ReportItem::FromPages { first, .. }
                        | ReportItem::FixedLines { first, .. }
                        | ReportItem::Grid { first, .. }
                        | ReportItem::Placed { first, .. }
                        | ReportItem::OverText { first, .. } => span_of(first),
                        _ => None,
                    },
                    item: item.clone(),
                })
                .collect();
            // The animation coverage of a deck, slide by slide (#127).
            if key.target == Target::Pptx {
                items.extend(pptx::coverage::coverage(db, build).into_iter().map(
                    |(coverage, span)| ExportItem {
                        item: ReportItem::Animation(coverage),
                        span: (!span.is_detached()).then_some(span),
                    },
                ));
                if pptx::on_template(db, build) {
                    items.extend(pipeline::line_heights(db, build));
                }
            }
            out.push(ExportReport {
                build: key.clone(),
                items,
            });
        }
        out
    };
    stage(world, now)
}

// ---- Strict mode (SPEC §5.5) ----

pub use folio_core::lint::{PRESENTATIONAL_CLASS, STRICT_MODE};

/// The formatting mode of the world's builds: the manifest's
/// `formatting.mode`, or the mode [`World::set_formatting_mode`] forced, as
/// `folio build --strict` does. It is the one source of truth for what
/// strict builds do, such as checking content for local overrides and
/// leaks. `--strict=report` leaves it as it is and only lists the
/// violations (`formatting.report` of [`World::manifest`]).
pub fn strict_mode(world: &World) -> FormattingMode {
    world.manifest().formatting.mode.v
}
