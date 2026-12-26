//! `folio query` (SPEC §12.1): prints the elements of a project's builds
//! that a selector matches, with their fields and resolved numbers, as one
//! JSON document on standard output (`docs/query-json.md`).
//!
//! It reads the project as `folio check` does and chooses builds alike,
//! but queries each variant once, at its first target, since the elements
//! and their numbers do not depend on the target (decision recorded:
//! D-74-1 = A). Diagnostics go to standard error with source excerpts, as
//! `folio check` writes them, or with `--diagnostics json` only into the
//! document. The exit status is 1 when any build has errors, and 2 when
//! the selector is not one.

use std::collections::HashSet;
use std::fs;
use std::process::ExitCode;

use clap::Args;
use folio::diag::{self, Files, Resolved, TextFiles};
use folio::query::{self, Match, Query, QueryError};
use folio::{BuildKey, Diagnostic, Failed, FontCache, World};
use serde::Serialize;

use super::build::{error, print, select};
use super::project::{self, LOCKFILE, MANIFEST};
use super::{DiagnosticsFormat, FAILURE, ProjectArgs, USAGE, toolchain};

/// The arguments of `folio query`.
#[derive(Debug, Args)]
pub(crate) struct QueryArgs {
    /// The elements to find, as a stylesheet selector: `question`,
    /// `exam.part[marks>=2]`, `heading:first`
    #[arg(value_name = "SELECTOR")]
    pub(crate) selector: String,

    #[command(flatten)]
    pub(crate) project: ProjectArgs,
}

/// The document `folio query` prints, which `docs/query-json.md`
/// describes.
#[derive(Debug, Serialize)]
struct Document {
    /// The version of the document's shape.
    version: u32,
    /// The query, as given.
    query: String,
    /// The problems found before any build was queried: in the manifest,
    /// the lockfile or the project's files.
    diagnostics: Vec<Resolved>,
    /// Each build queried, in the manifest's order.
    builds: Vec<Build>,
}

/// A build in the document, and what the query found in it.
#[derive(Debug, Serialize)]
struct Build {
    variant: Option<String>,
    version: Option<String>,
    target: &'static str,
    /// `"queried"`, or `"failed"` when the build's tree could not be made.
    status: &'static str,
    /// The build's diagnostics up to Resolve.
    diagnostics: Vec<Resolved>,
    /// The elements matched, in document order; empty when it failed.
    elements: Vec<Match>,
}

/// The version of [`Document`]'s shape.
const VERSION: u32 = 1;

/// Runs `folio query`.
pub(crate) fn query(args: &QueryArgs) -> ExitCode {
    let json = args.project.diagnostics == DiagnosticsFormat::Json;
    let color = args.project.color.enabled();
    let mut document = Document {
        version: VERSION,
        query: args.selector.clone(),
        diagnostics: Vec::new(),
        builds: Vec::new(),
    };
    let status = run(args, &mut document, json, color);
    if status != ExitCode::from(USAGE) {
        let text = serde_json::to_string_pretty(&document).expect("the document serialises");
        outln!("{text}");
    }
    status
}

/// Reports diagnostics: into `out`, and to standard error unless `json`.
fn report(
    out: &mut Vec<Resolved>,
    files: &dyn Files,
    diagnostics: &[Diagnostic],
    json: bool,
    color: bool,
) {
    out.extend(diagnostics.iter().map(|d| diag::resolve_in_file(files, d)));
    if !json {
        print(files, diagnostics, color);
    }
}

/// Reports a selector that is not one: an error of the command line.
fn usage(error: &QueryError) -> ExitCode {
    errln!("error: {error}");
    if let Some(hint) = &error.hint {
        errln!("  = hint: {hint}");
    }
    ExitCode::from(USAGE)
}

fn run(args: &QueryArgs, document: &mut Document, json: bool, color: bool) -> ExitCode {
    let project_args = &args.project;
    // Its form first, whatever the project holds; its names once the
    // project is read.
    if let Err(e) = Query::check(&args.selector) {
        return usage(&e);
    }
    let fail = |document: &mut Document, message: String| {
        report(
            &mut document.diagnostics,
            &TextFiles::new(),
            &[error(message)],
            json,
            color,
        );
        ExitCode::from(FAILURE)
    };
    let root = match project::find_root(project_args.root.as_deref()) {
        Ok(root) => root,
        Err(message) => return fail(document, message),
    };
    let manifest = match fs::read_to_string(root.join(MANIFEST)) {
        Ok(text) => text,
        Err(e) => return fail(document, format!("cannot read {MANIFEST}: {e}")),
    };
    let lockfile = match project::read_lockfile(&root) {
        Ok(text) => text,
        Err(e) => return fail(document, format!("cannot read {LOCKFILE}: {e}")),
    };
    let entry = match project::entry(&root, project_args.entry.as_deref()) {
        Ok(entry) => entry,
        Err(message) => return fail(document, message),
    };
    let mut world = match World::builder()
        .entry(entry)
        .build(&manifest, lockfile.as_deref())
    {
        Ok(world) => world,
        Err(errors) => {
            let mut files = TextFiles::new();
            files.insert(World::MANIFEST, MANIFEST, manifest);
            if let Some(lockfile) = lockfile {
                files.insert(World::LOCKFILE, LOCKFILE, lockfile);
            }
            let errors: Vec<Diagnostic> = errors.into_iter().map(Diagnostic::from).collect();
            report(&mut document.diagnostics, &files, &errors, json, color);
            return ExitCode::from(FAILURE);
        }
    };
    let builds = match select(world.manifest(), &world.versioned_builds(), project_args) {
        Ok(builds) => once_per_variant(builds),
        Err(error) => {
            report(&mut document.diagnostics, &world, &[error], json, color);
            return ExitCode::from(FAILURE);
        }
    };
    let mut diagnostics = Vec::new();
    diagnostics.extend(toolchain::check(
        world.manifest(),
        project_args.compiler.is_some(),
    ));
    if let Err(message) = project::load(&root, &mut world, &mut diagnostics) {
        return fail(document, message);
    }
    let cache = FontCache::default_dir().map(FontCache::new);
    if let Err(e) = world.load_fonts(&root, cache.as_ref()) {
        return fail(document, format!("cannot read the project's fonts: {e}"));
    }
    world.set_system_fonts(folio::system_fonts());
    if let Some(today) = project_args.today {
        world.set_today(Some(today));
    }
    // The selector names elements of the project's components and those
    // the project declares with `#element`, so it is read once the
    // project's files are; an error in it is one of the command line,
    // unless the project's elements could not be hosted.
    let query = match Query::new(&world, &args.selector) {
        Ok(query) => Some(query),
        Err(e) if e.project.is_empty() => return usage(&e),
        Err(e) => {
            diagnostics.extend(e.project);
            None
        }
    };
    let mut failed = diagnostics.iter().any(Diagnostic::is_error);
    report(&mut document.diagnostics, &world, &diagnostics, json, color);
    let Some(query) = query.filter(|_| !failed) else {
        return ExitCode::from(FAILURE);
    };

    // A diagnostic that several builds report is shown once on standard
    // error; each build's entry lists all of its own.
    let mut seen: HashSet<Diagnostic> = diagnostics.iter().cloned().collect();
    for key in builds {
        let (status, found, elements) = match query::run(&world, &key, &query) {
            Ok(queried) => {
                let status = if queried.matches.is_some() {
                    "queried"
                } else {
                    "failed"
                };
                (
                    status,
                    queried.diagnostics.to_vec(),
                    queried.matches.unwrap_or_default(),
                )
            }
            Err(Failed::Internal(diagnostic)) => ("failed", vec![diagnostic], Vec::new()),
            Err(Failed::Cancelled) => {
                let message = format!("the query of {} was cancelled", name(&key));
                ("failed", vec![error(message)], Vec::new())
            }
        };
        failed |= status == "failed" || found.iter().any(Diagnostic::is_error);
        let new: Vec<Diagnostic> = found
            .iter()
            .filter(|d| seen.insert((*d).clone()))
            .cloned()
            .collect();
        if !json {
            print(&world, &new, color);
        }
        document.builds.push(Build {
            variant: key.variant.as_ref().map(|v| v.as_str().to_owned()),
            version: key.version.as_ref().map(|v| v.as_str().to_owned()),
            target: key.target.as_str(),
            status,
            diagnostics: found
                .iter()
                .map(|d| diag::resolve_in_file(&world, d))
                .collect(),
            elements,
        });
    }
    if failed {
        ExitCode::from(FAILURE)
    } else {
        ExitCode::SUCCESS
    }
}

/// The builds to query: of those chosen, the first of each variant and
/// version, in the manifest's order. A variant's elements and numbers do
/// not depend on its target.
fn once_per_variant(builds: Vec<BuildKey>) -> Vec<BuildKey> {
    let mut seen = HashSet::new();
    builds
        .into_iter()
        .filter(|b| seen.insert((b.variant.clone(), b.version.clone())))
        .collect()
}

/// A build as messages name it: `exam (pdf)`.
fn name(build: &BuildKey) -> String {
    let variant = build
        .variant
        .as_ref()
        .map_or("the document", |v| v.as_str());
    match &build.version {
        Some(version) => format!("{variant}, version {version} ({})", build.target),
        None => format!("{variant} ({})", build.target),
    }
}
