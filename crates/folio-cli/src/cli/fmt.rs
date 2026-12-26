//! `folio fmt` (SPEC §12.1): formats the `.fol` and `.fsty` files of a
//! project canonically ([`folio_syntax::fmt`]).
//!
//! It reads the project's files as `folio build` does and evaluates every
//! variant, in every version, to find the sources the builds read
//! (`folio::sources_read`), without styling or laying them out: it formats
//! those, as `folio check` reports on them, and leaves alone a `.fol` or
//! `.fsty` file that no build reads, such as a draft (D-601-2). Sources
//! are found from the text, past errors of evaluation; when a source does
//! not parse, or the compiler fails on a build, and a source is left
//! unread, a warning says so. A failure of the compiler is an error. It rewrites each source
//! that formatting changes, through a temporary file that takes the file's permissions and
//! keeps its byte order mark; a read-only file is an error. Like `folio
//! build`, it runs the compiler version that `folio.toml` pins (SPEC §2.4).
//! A file with syntax errors is left as it is and its errors are reported;
//! one that is not UTF-8, cannot be read or is a link out of the project
//! is left as it is with a warning.
//! With `--check`, no file changes: each file that is not formatted is
//! reported as an error with the code `unformatted` and a fix whose edits
//! format it. The exit status is 1 when there are errors, and with
//! `--check` when a file is not formatted. With `--diagnostics json`, the
//! JSON document lists the files it rewrote in `formatted`
//! (`docs/diagnostics-json.md`), in place of the `formatted …` lines.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use folio::loader::{LoadError, Loader};
use folio::{Diagnostic, FileKind, Fix, World};
use folio_syntax::fmt::{self, FormatError};
use folio_syntax::{DiagSpan, FileId, SyntaxNode};

use super::FmtArgs;
use super::build::{Report, error, replace};
use super::project;
use super::{FAILURE, toolchain};

/// The code of the error that `--check` reports for a file that is not
/// formatted.
const UNFORMATTED: &str = "unformatted";

/// Runs `folio fmt`.
pub(crate) fn fmt(args: &FmtArgs) -> ExitCode {
    let mut report = Report::fmt(args.color, args.diagnostics);
    let failed = run(args, &mut report);
    report.finish();
    if failed {
        ExitCode::from(FAILURE)
    } else {
        ExitCode::SUCCESS
    }
}

/// Formats or checks the project's files; whether there were errors.
fn run(args: &FmtArgs, report: &mut Report) -> bool {
    let mut fail = |message: String| {
        report.diagnostics(&folio::diag::TextFiles::new(), &[error(message)]);
        true
    };
    let root = match project::find_root(args.root.as_deref()) {
        Ok(root) => root,
        Err(message) => return fail(message),
    };
    let mut loader = match Loader::new(&root) {
        Ok(loader) => loader,
        Err(e) => return fail(e.to_string()),
    };
    let entry = match project::entry(&root, args.entry.as_deref()) {
        Ok(entry) => entry,
        Err(message) => return fail(message),
    };
    // A world that turns a panic of the evaluations below into an error,
    // so that formatting, which needs no build, still runs.
    let mut world = match loader.world(World::builder().long_lived(true).entry(entry)) {
        Ok(world) => world,
        Err(LoadError::Project(errors)) => {
            report.diagnostics(&errors.files, &errors.diagnostics);
            return true;
        }
        Err(e) => return fail(e.to_string()),
    };
    // The pinned compiler formats, as it builds (SPEC §2.4); a project
    // that pins another version was handed to it before the arguments were
    // parsed (`toolchain::dispatch`).
    let mut diagnostics: Vec<Diagnostic> =
        toolchain::check(world.manifest(), args.compiler.is_some())
            .into_iter()
            .collect();
    if diagnostics.iter().any(Diagnostic::is_error) {
        report.diagnostics(&world, &diagnostics);
        return true;
    }
    if let Err(e) = loader.load(&mut world, &mut diagnostics) {
        return fail(e.to_string());
    }
    // The sources the builds read, under every path they name them by: a
    // file no build reads is left alone, as `folio check` leaves it
    // (D-601-2). Sources are named literally and found from the sources'
    // text, past errors of evaluation. A syntax error can hide an include,
    // as an unclosed raw block does, and a failure of the compiler leaves
    // the list unknown: that is said below, once, when it leaves a source
    // unformatted.
    let mut read: HashSet<String> = HashSet::new();
    let mut incomplete = false;
    // Evaluation does not depend on the target: each variant and version
    // once (#731). Finding the files needs no styling or layout.
    let mut seen = HashSet::new();
    for build in world.versioned_builds() {
        if !seen.insert((build.variant.clone(), build.version.clone())) {
            continue;
        }
        match folio::sources_read(&world, &build) {
            Ok((files, _)) => {
                read.extend(
                    files
                        .iter()
                        .filter(|f| matches!(f.kind, FileKind::Content | FileKind::Stylesheet))
                        .map(|f| f.path.as_str().to_owned()),
                );
            }
            // A query that panicked read files it does not say; the error
            // says the compiler failed.
            Err(folio::Failed::Internal(error)) => {
                incomplete = true;
                // Builds that waited on one panic report it alike.
                if !diagnostics.contains(&error) {
                    diagnostics.push(error);
                }
            }
            Err(folio::Failed::Cancelled) => incomplete = true,
        }
    }
    // The overrides sheet, which the cascade reads without listing it
    // among a build's files, and which `folio promote` writes to.
    if let Some(sheet) = &world.manifest().formatting.overrides_sheet {
        read.insert(sheet.v.as_str().to_owned());
    }
    // A package outside the project is not the project's to rewrite.
    let outside = |path: &str| {
        loader.package_dirs().any(|(root, _)| {
            path.strip_prefix(root)
                .is_some_and(|rest| rest.starts_with('/'))
        })
    };
    read.retain(|path| !outside(path));
    // A source that does not parse may hide what it names.
    incomplete |= read.iter().any(|path| {
        world
            .source(path)
            .is_some_and(|source| !source.root().errors_and_warnings().0.is_empty())
    });
    // Each file once, however many links in the project lead to it.
    let unread: HashSet<_> = world
        .source_paths()
        .filter(|p| !read.contains(p.as_str()) && !world.is_bundled(p.as_str()))
        .filter(|p| !outside(p.as_str()))
        .map(|p| {
            root.join(p.as_str())
                .canonicalize()
                .unwrap_or_else(|_| root.join(p.as_str()))
        })
        .collect();
    if incomplete && !unread.is_empty() {
        diagnostics.push(
            Diagnostic::warning(
                DiagSpan::detached(),
                format!(
                    "a source does not parse, or the compiler failed, so the files the builds \
                     read are not all known: {} file(s) that no build read are left as they are",
                    unread.len()
                ),
            )
            .with_hint(
                "once the sources parse, `folio fmt` finds every file they include; a draft \
                 that nothing includes stays as it is",
            ),
        );
    }
    let read_by_builds = |path: &str| read.contains(path);
    // A source the loader could not take is not formatted. A build that
    // names it reports why; this command reports no build's diagnostics,
    // so it says so itself. An output is no source of the project: nothing
    // to say of it.
    for (path, why) in world
        .unreadable_sources()
        .filter(|(_, why)| !matches!(why, folio::Unreadable::Output(_)))
        .filter(|(path, _)| read_by_builds(path.as_str()))
    {
        let mut warning = Diagnostic::warning(
            DiagSpan::detached(),
            format!("cannot read `{}`: {why}", path.as_str()),
        )
        .with_hint("`folio fmt` leaves it as it is");
        if let Some(hint) = why.hint() {
            warning = warning.with_hint(hint);
        }
        diagnostics.push(warning);
    }
    let canonical = match root.canonicalize() {
        Ok(path) => path,
        Err(e) => return fail(format!("cannot read the project directory: {e}")),
    };

    let mut paths: Vec<String> = world
        .source_paths()
        .map(|p| p.as_str().to_owned())
        .filter(|p| read_by_builds(p))
        // A first-party component's files come with the compiler
        // (D-1588-1).
        .filter(|p| !world.is_bundled(p))
        .collect();
    paths.sort();
    let mut formatted = Vec::new();
    // A file that several links inside the project lead to is a source
    // under each of their paths; it is formatted, or reported, once.
    let mut seen = HashSet::new();
    for path in paths {
        let Some(source) = world.source(&path) else {
            continue;
        };
        if let Ok(file) = root.join(&path).canonicalize() {
            if file.extension() != Path::new(&path).extension() {
                diagnostics.push(Diagnostic::warning(
                    DiagSpan::from_range(source.id(), 0..0),
                    format!("{path} is a link to a file of another kind, which is not formatted"),
                ));
                continue;
            }
            if !seen.insert(file) {
                continue;
            }
        }
        let id = source.id();
        let edits = match fmt::format(source.root()) {
            Ok(edits) => edits,
            Err(FormatError::Syntax) => {
                let (errors, _) = source.root().errors_and_warnings();
                // The first error says what becomes of the file.
                diagnostics.extend(errors.into_iter().enumerate().map(|(n, e)| {
                    let error = Diagnostic::from(e);
                    match n {
                        0 => error.with_hint(format!(
                            "`folio fmt` leaves {path} as it is until it parses"
                        )),
                        _ => error,
                    }
                }));
                continue;
            }
            Err(FormatError::Unsound) => {
                diagnostics.push(unsound(id, &path, source.root()));
                continue;
            }
        };
        if edits.is_empty() {
            continue;
        }
        if args.check {
            let first = edits.iter().next().expect("not empty");
            let mut unformatted = Diagnostic::error(
                DiagSpan::from_range(id, first.range.clone()),
                format!("{path} is not formatted"),
            )
            .with_code(UNFORMATTED)
            .with_hint("run `folio fmt` to format it");
            // Byte ranges count in the file, past a byte order mark
            // (`diag::resolve_in_file`), so the fix applies to it as it is.
            let mut fix = Fix::new("Format the file");
            for edit in &edits {
                fix = fix.with_edit(
                    DiagSpan::from_range(id, edit.range.clone()),
                    edit.text.clone(),
                );
            }
            unformatted = unformatted.with_fix(fix);
            diagnostics.push(unformatted);
            continue;
        }
        let text = edits.apply(source.text());
        match write(&canonical, &root.join(&path), source.text(), &text) {
            Ok(()) => formatted.push(path),
            Err(message) => diagnostics.push(error(format!("cannot write {path}: {message}"))),
        }
    }

    report.diagnostics(&world, &diagnostics);
    for path in &formatted {
        report.formatted(path);
    }
    diagnostics.iter().any(Diagnostic::is_error)
}

/// The error for a file that formatting would change the meaning of
/// ([`FormatError::Unsound`]), at an edit of the formatter's at which the
/// meaning starts to change, so the reader sees where (#432). Byte ranges
/// count in the file past a byte order mark, as for `unformatted`.
fn unsound(id: FileId, path: &str, root: &SyntaxNode) -> Diagnostic {
    let at = fmt::unsound_at(root);
    let error = Diagnostic::error(
        DiagSpan::from_range(id, at.as_ref().map_or(0..0, |at| at.range.clone())),
        format!(
            "formatting {path} would change what it means, so it is left as it is; this is a \
             bug in Folio"
        ),
    );
    match at {
        Some(at) if at.cause => error.with_hint(
            "the meaning changes with the formatting of the whitespace here; without it, the \
             rest of the formatting keeps the meaning",
        ),
        Some(_) => error.with_hint(
            "the meaning changes with the formatting of the whitespace here; other formatting \
             changes it too, alone or together with this",
        ),
        None => error,
    }
}

/// The byte order mark, which the loader leaves out of a source's text.
const BOM: &str = "\u{FEFF}";

/// Replaces the file at `path`, or the file a link there leads to, with
/// `text`, the formatted `old`, through a temporary file beside it that
/// takes the file's permissions. Keeps a byte order mark the file starts
/// with. Refuses a file that cannot be written to, and one that no longer
/// holds `old`, which another program changed since it was read.
pub(super) fn write(root: &Path, path: &Path, old: &str, text: &str) -> Result<(), String> {
    let file = path.canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(root) {
        return Err("it leads out of the project".into());
    }
    let permissions = fs::metadata(&file)
        .map_err(|e| e.to_string())?
        .permissions();
    if permissions.readonly() {
        return Err("it is read-only".into());
    }
    // Whether this process may write it, which the permissions alone do not
    // tell.
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .map_err(|e| e.to_string())?;
    let now = fs::read(&file).map_err(|e| e.to_string())?;
    let (bom, now) = match now.strip_prefix(BOM.as_bytes()) {
        Some(rest) => (BOM, rest),
        None => ("", &now[..]),
    };
    if now != old.as_bytes() {
        return Err("it changed while it was being formatted".into());
    }
    let bytes = format!("{bom}{text}");
    replace(root, &file, bytes.as_bytes(), Some(permissions)).map_err(|e| e.to_string())
}
