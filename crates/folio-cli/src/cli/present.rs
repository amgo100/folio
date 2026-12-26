//! `folio present` (SPEC §10.5, §11.4, §12.1): presents a deck live in
//! browser windows until the process is stopped.
//!
//! It checks the presented build first and prints its diagnostics; with
//! errors, or without slides, it presents nothing. Otherwise it prints the
//! audience view's address, with its session token, to standard output.
//!
//! When the project pins another compiler version, `folio` hands the
//! command to it before this runs (SPEC §2.4, `toolchain::dispatch`).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;
use folio::diag::TextFiles;
use folio::{Date, Manifest, World};
use folio_preview::present::{PresentOptions, Presenter};

use super::build::{declares, error, print};
use super::{Color, FAILURE, parse_date, project, toolchain};

/// The arguments of `folio present`.
#[derive(Debug, Args)]
pub(crate) struct PresentArgs {
    /// The variant to present [default: the first the manifest builds for
    /// the live target, else the first it builds for PDF]
    #[arg(long, value_name = "VARIANT")]
    variant: Option<String>,

    /// The content file to build, in place of `project.entry` of
    /// folio.toml: one document of a project that holds several, such as
    /// lessons/forces/slides.fol
    #[arg(long, value_name = "FILE")]
    entry: Option<String>,

    /// The project directory, which holds folio.toml [default: the current
    /// directory or the nearest one above it that holds folio.toml]
    #[arg(long, value_name = "DIR")]
    root: Option<PathBuf>,

    /// The port to serve the presentation on, on 127.0.0.1 [default: any
    /// free one]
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

/// Runs `folio present`.
pub(crate) fn present(args: &PresentArgs) -> ExitCode {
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
    // Another pin than this version, without `--compiler current`, is an
    // error here: `folio` hands the command to an installed pinned version
    // before this runs.
    if let Ok(text) = std::fs::read_to_string(root.join(project::MANIFEST))
        && let Some(pin) = Manifest::compiler_pin(&text, World::MANIFEST)
        && let Some(diagnostic) = toolchain::check_version(&pin, args.compiler.is_some())
    {
        let failed = diagnostic.is_error();
        let mut files = TextFiles::new();
        files.insert(World::MANIFEST, project::MANIFEST, text);
        print(&files, &[diagnostic], color);
        if failed {
            return ExitCode::from(FAILURE);
        }
    }
    if let Ok(text) = std::fs::read_to_string(root.join(project::MANIFEST))
        && let Ok(manifest) = Manifest::parse_for(&text, World::MANIFEST, entry.as_ref())
        && let Err(error) = declares(&manifest, args.variant.as_slice(), &[])
    {
        print(&TextFiles::new(), &[error], color);
        return ExitCode::from(FAILURE);
    }
    let mut options = PresentOptions::new(&root)
        .port(args.port)
        .today(args.today)
        .entry(entry.clone());
    if let Some(variant) = &args.variant {
        options = options.variant(variant);
    }
    let presenter = match Presenter::start(options) {
        Ok(presenter) => presenter,
        Err(e) => {
            print(&*e.files, &e.diagnostics, color);
            return ExitCode::from(FAILURE);
        }
    };
    if !presenter.diagnostics().is_empty() {
        print(&**presenter.files(), presenter.diagnostics(), color);
    }
    let what = match presenter.variant() {
        Some(variant) => format!("{variant}: "),
        None => String::new(),
    };
    let slides = presenter.slides();
    outln!(
        "Presenting {what}{slides} slide{} at {}",
        if slides == 1 { "" } else { "s" },
        presenter.url()
    );
    outln!("Open it in a browser and press F for full screen. Press Ctrl-C to stop.");
    outln!(
        "The presenter view, with the notes, the next step and the time: {}",
        presenter.presenter_url()
    );
    match presenter.wait() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e.to_string()),
    }
}
