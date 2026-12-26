//! `folio watch` (SPEC §12.2): rebuilds incrementally and serves the
//! preview until the process is stopped.
//!
//! It prints the preview's address, with its session token, to standard
//! output, and the diagnostics of each revision to standard error when
//! they differ from the last ones shown. Once the project has been
//! unchanged for a second, it writes the outputs of every build without
//! errors, as `folio build` does; of those it does not write, it prints
//! first the diagnostics the preview did not show, such as another
//! variant's or the leak check's, and counts them. An output that cannot
//! be written, on a full disk or while another program holds the file, is
//! tried again while the project stays quiet, after a second and then at
//! doubling intervals up to 32 seconds, until it is written or an edit
//! makes a new revision.
//!
//! When the project pins another compiler version, `folio` hands the
//! command to it before this runs (SPEC §2.4, `toolchain::dispatch`), so
//! the pinned version previews and writes the outputs. This version runs
//! the command when it is the pinned one, or with `--compiler current`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use clap::Args;
use folio::diag::TextFiles;
use folio::{Date, Diagnostic, FileRead, Manifest, World};
use folio_preview::{Event, Options, Outputs, Preview};
use semver::Version;

use super::build::{Written, build_name_text, declares, error, print, try_write};
use super::{Color, FAILURE, parse_date, project, toolchain};

/// The arguments of `folio watch`.
#[derive(Debug, Args)]
pub(crate) struct WatchArgs {
    /// The variant to preview [default: the first the manifest builds for
    /// PDF]
    #[arg(long, value_name = "VARIANT")]
    variant: Option<String>,

    /// The shuffled version to preview [default: the first the
    /// manifest declares]; the diagnostics shown are those of every version.
    /// Spelled as for `folio build` and `folio check`
    #[arg(long = "versions", value_name = "VERSION")]
    version: Option<String>,

    /// The content file to build, in place of `project.entry` of
    /// folio.toml: one document of a project that holds several, such as
    /// lessons/forces/slides.fol
    #[arg(long, value_name = "FILE")]
    entry: Option<String>,

    /// The project directory, which holds folio.toml [default: the current
    /// directory or the nearest one above it that holds folio.toml]
    #[arg(long, value_name = "DIR")]
    root: Option<PathBuf>,

    /// The port to serve the preview on, on 127.0.0.1 [default: any free
    /// one]
    #[arg(
        long,
        value_name = "PORT",
        default_value_t = 0,
        hide_default_value = true
    )]
    port: u16,

    /// The date that scripts see as `today`, such as 2026-11-24; it
    /// replaces `project.today` of folio.toml
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    today: Option<Date>,

    /// Use this compiler instead of the version folio.toml pins; `current`
    /// is the running one
    #[arg(long, value_name = "VERSION", value_parser = ["current"])]
    compiler: Option<String>,

    /// When to colour diagnostics
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = Color::Auto)]
    color: Color,
}

/// Runs `folio watch`.
pub(crate) fn watch(args: &WatchArgs) -> ExitCode {
    let color = args.color.enabled();
    let fail = |message: String| {
        print(&TextFiles::new(), &[error(message)], color);
        ExitCode::from(FAILURE)
    };
    let root = match project::find_root(args.root.as_deref()) {
        Ok(root) => root,
        Err(message) => return fail(message),
    };
    let entry = match project::entry(&root, args.entry.as_deref()) {
        Ok(entry) => entry,
        Err(message) => return fail(message),
    };
    let current = args.compiler.is_some();
    let Ok(pin) = check_pin(&root, current, color) else {
        return ExitCode::from(FAILURE);
    };
    // A variant or version the manifest does not declare is an error, as
    // for `folio build`. A manifest with errors is the preview's to report.
    if let Ok(text) = std::fs::read_to_string(root.join(project::MANIFEST))
        && let Ok(manifest) = Manifest::parse_for(&text, World::MANIFEST, entry.as_ref())
        && let Err(error) = declares(&manifest, args.variant.as_slice(), args.version.as_slice())
    {
        print(&TextFiles::new(), &[error], color);
        return ExitCode::from(FAILURE);
    }
    // Whether writing has stopped; held while a revision's outputs are
    // checked and written, since quiet revisions write on threads that may
    // overlap.
    let stopped = Mutex::new(false);
    let pin = Mutex::new(pin);
    // The revision whose outputs were last handed over, with the builds
    // whose outputs could not be written.
    let failed: Mutex<Option<(u64, HashMap<String, String>)>> = Mutex::new(None);

    let shown: Arc<Mutex<Option<Shown>>> = Arc::default();
    let mut options = Options::new(&root)
        .port(args.port)
        .today(args.today)
        .entry(entry.clone())
        .on_event({
            let shown = shown.clone();
            move |event| updated(event, &shown, color)
        })
        .on_outputs({
            let root = root.clone();
            move |outputs| {
                // Once the pin changes, this version no longer writes what
                // `folio build` would.
                let mut stopped = stopped.lock().unwrap_or_else(|e| e.into_inner());
                // The errors of the builds are shown all the same, as the
                // preview shows them.
                unwritten(outputs, &shown, color);
                if *stopped {
                    return;
                }
                let mut pin = pin.lock().unwrap_or_else(|e| e.into_inner());
                if !current && pin_changed(&root, &mut pin, color) {
                    *stopped = true;
                    return;
                }
                // The outputs of the revision that failed to be written,
                // tried again after each quiet period while they fail.
                let mut failed = failed.lock().unwrap_or_else(|e| e.into_inner());
                let again = failed
                    .as_ref()
                    .filter(|(revision, _)| *revision == outputs.revision)
                    .map(|(_, names)| names);
                let names = write_outputs(&root, outputs, again, color);
                if !names.is_empty() {
                    outputs.retry();
                }
                *failed = Some((outputs.revision, names));
            }
        });
    if let Some(variant) = &args.variant {
        options = options.variant(variant);
    }
    if let Some(version) = &args.version {
        options = options.version(version);
    }
    let preview = match Preview::start(options) {
        Ok(preview) => preview,
        Err(e) => return fail(e.to_string()),
    };
    outln!("Preview at {}", preview.url());
    outln!("Press Ctrl-C to stop.");
    match preview.wait() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e.to_string()),
    }
}

/// Checks the compiler version that the manifest pins, as `folio build`
/// does when it runs the build itself (`toolchain::check`), and prints the
/// result. It is an error, `Err`, for another pin without `--compiler
/// current`, which `folio` hands to the pinned version when it is
/// installed. Otherwise returns the pin, or `None` for a manifest without a
/// valid one, which the preview reports.
fn check_pin(root: &Path, current: bool, color: bool) -> Result<Option<Version>, ()> {
    let Ok(text) = std::fs::read_to_string(root.join(project::MANIFEST)) else {
        return Ok(None);
    };
    let Some(pin) = Manifest::compiler_pin(&text, World::MANIFEST) else {
        return Ok(None);
    };
    if let Some(diagnostic) = toolchain::check_version(&pin, current) {
        let failed = diagnostic.is_error();
        let mut files = TextFiles::new();
        files.insert(World::MANIFEST, project::MANIFEST, text);
        print(&files, &[diagnostic], color);
        if failed {
            return Err(());
        }
    }
    Ok(Some(pin.v))
}

/// Whether the manifest on disk pins another compiler version than it did
/// when the command started (or, without a valid pin then, another than this
/// version); if so, prints an error that the outputs are no longer written.
/// A pin moved to a pre-release stops nothing: it becomes `started`, with
/// the warning of `folio build` once (D-2029-1), unless the toolchain cache
/// holds that version, to which `folio build` would hand over.
/// A manifest without a valid pin has not changed it: the preview keeps the
/// last valid manifest and reports the new one's errors.
///
/// It reads the manifest on disk, which may be newer than the one the
/// outputs were compiled with: what matters is that the project no longer
/// asks for this version, and writing stops at the first revision that
/// sees so.
fn pin_changed(root: &Path, started: &mut Option<Version>, color: bool) -> bool {
    let Ok(text) = std::fs::read_to_string(root.join(project::MANIFEST)) else {
        return false;
    };
    let Some(pin) = Manifest::compiler_pin(&text, World::MANIFEST) else {
        return false;
    };
    if started.as_ref() == Some(&pin.v) || pin.v.to_string() == folio::VERSION {
        return false;
    }
    let mut files = TextFiles::new();
    files.insert(World::MANIFEST, project::MANIFEST, text);
    if !toolchain::is_installed(&pin.v)
        && let Some(warning) = folio::pin::prerelease_warning(&pin)
    {
        print(&files, &[warning], color);
        *started = Some(pin.v);
        return false;
    }
    let error = Diagnostic::error(
        pin.span,
        format!(
            "the project now pins compiler {}, but this is Folio {}: the outputs are no \
         longer written",
            pin.v,
            folio::VERSION
        ),
    )
    .with_hint(match folio::toolchain::can_install() {
        true => format!(
            "restart `folio watch` to run Folio {} (`folio toolchain install {}` installs it), \
             or with `--compiler current` to keep this version",
            pin.v, pin.v
        ),
        // Releases are paused (D-75-6): there is nothing to install.
        false => format!(
            "restart `folio watch` with `--compiler current` to keep this version; Folio {} \
             cannot be installed, as releases are paused and no version of Folio has been \
             released",
            pin.v
        ),
    });
    print(&files, &[error], color);
    true
}

/// What the terminal last showed of a revision.
struct Shown {
    revision: u64,
    pages: usize,
    /// The diagnostics of the check of the revision.
    checked: Vec<Diagnostic>,
    /// The diagnostics of the builds not written that followed them
    /// ([`Outputs::unshown`]).
    added: Vec<Diagnostic>,
    banner: Option<String>,
}

/// Prints a revision's diagnostics and banner when they differ from the
/// last shown.
fn updated(event: &Event, shown: &Mutex<Option<Shown>>, color: bool) {
    let Event::Updated(update) = event else {
        return;
    };
    let mut shown = shown.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = shown.as_ref() {
        // The diagnostics of the builds not written, added to those of the
        // check once the outputs were written: already printed.
        if s.revision == update.revision
            && !s.added.is_empty()
            && update.diagnostics.len() == s.checked.len() + s.added.len()
            && update.diagnostics.starts_with(&s.checked)
            && update.diagnostics.ends_with(&s.added)
        {
            return;
        }
    }
    // A check that gives what the last one gave prints nothing; those of
    // the builds not written stay shown until the outputs are written
    // again.
    let mut added = Vec::new();
    match shown.take() {
        Some(s) if s.checked == update.diagnostics && s.banner == update.banner => {
            added = s.added;
        }
        _ => {
            print(&*update.files, &update.diagnostics, color);
            match &update.banner {
                Some(banner) => errln!("{banner}"),
                None => counts(update.pages, &update.diagnostics),
            }
        }
    }
    *shown = Some(Shown {
        revision: update.revision,
        pages: update.pages,
        checked: update.diagnostics.clone(),
        added,
        banner: update.banner.clone(),
    });
}

/// Prints the diagnostics of the builds that are not written which the
/// preview did not show ([`Outputs::unshown`]), when they differ from those
/// last printed, and the line that counts them with the preview's, before
/// the outputs are written. The preview then sends them in an update of
/// the same revision, which this has shown already. For a revision the
/// terminal does not show, which an edit has overtaken, it prints them
/// alone.
fn unwritten(outputs: &Outputs, shown: &Mutex<Option<Shown>>, color: bool) {
    let mut shown = shown.lock().unwrap_or_else(|e| e.into_inner());
    let Some(shown) = shown
        .as_mut()
        .filter(|shown| shown.revision == outputs.revision)
    else {
        print(&*outputs.files, &outputs.unshown, color);
        return;
    };
    if shown.added == outputs.unshown {
        return;
    }
    print(&*outputs.files, &outputs.unshown, color);
    shown.added.clone_from(&outputs.unshown);
    let all: Vec<Diagnostic> = shown.checked.iter().chain(&shown.added).cloned().collect();
    counts(shown.pages, &all);
}

/// Prints how many pages, errors and warnings a revision has.
fn counts(pages: usize, diagnostics: &[Diagnostic]) {
    let errors = diagnostics.iter().filter(|d| d.is_error()).count();
    let warnings = diagnostics.len() - errors;
    errln!("{pages} page(s), {errors} error(s), {warnings} warning(s)");
}

/// The name of a build in messages, as `folio build` names it.
fn name(output: &folio::Output) -> String {
    build_name_text(
        output.variant.as_ref().map(folio::Name::as_str),
        output.version.as_ref().map(folio::Name::as_str),
        output.target.as_str(),
    )
}

/// Writes the outputs of a quiet revision, as `folio build` does: only
/// those of builds without errors; it says which it did not write. Returns
/// the builds, by name, whose outputs could not be written for a reason
/// that may pass without an edit, such as a full disk, with the error.
///
/// `again` holds those of the same revision handed over before: only they
/// are written, and an error that repeats is not printed again.
fn write_outputs(
    root: &Path,
    outputs: &Outputs,
    again: Option<&HashMap<String, String>>,
    color: bool,
) -> HashMap<String, String> {
    let mut failed = HashMap::new();
    // No output replaces a file that any of the builds reads.
    let read: Vec<FileRead> = outputs
        .outputs
        .iter()
        .filter_map(|(output, _)| output.result.as_ref().ok())
        .flat_map(|compiled| compiled.files.iter().cloned())
        .collect();
    for (output, path) in &outputs.outputs {
        let Ok(compiled) = &output.result else {
            continue;
        };
        let build = name(output);
        if again.is_some_and(|names| !names.contains_key(&build)) {
            continue;
        }
        match try_write(root, path.as_deref(), compiled, &read) {
            Ok(Written::File(path)) => errln!("wrote {path}"),
            // Said as `folio build` says it: the build's errors are shown
            // with the preview's diagnostics, or printed just before
            // (`unwritten`).
            Ok(Written::Skipped(path)) => {
                errln!(
                    "did not write {path}: the build of {} has errors",
                    name(output)
                );
            }
            Ok(Written::Nothing) => {}
            Err(e) => {
                let before = again.and_then(|names| names.get(&build));
                if before != Some(&e.message) {
                    let mut error = error(e.message.clone());
                    if e.may_pass {
                        error = error.with_hint(
                            "it is tried again while the project is quiet, every second at first, then less often",
                        );
                    }
                    print(&*outputs.files, &[error], color);
                }
                if e.may_pass {
                    failed.insert(build, e.message);
                }
            }
        }
    }
    failed
}
