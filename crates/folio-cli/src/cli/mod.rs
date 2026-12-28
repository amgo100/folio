//! The commands of SPEC §12.1 and their arguments. Every command is
//! implemented; the flags of `folio build` and `folio check` for later
//! features are parsed and rejected as not yet supported.

#[macro_use]
mod out;

mod build;
mod check;
mod components;
mod export;
mod fmt;
mod fonts;
mod lsp;
mod new;
mod present;
mod project;
mod promote;
mod query;
mod toolchain;
mod watch;

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use folio::{Date, OfficeMode, Target};

/// The exit code of a build or check that found errors.
const FAILURE: u8 = 1;
/// The exit code of a command line that cannot be run: arguments that do
/// not parse, or a command or flag that is not supported yet. clap exits
/// with it too.
const USAGE: u8 = 2;

/// Folio compiles one semantic source into PDF, DOCX, PPTX and live
/// presentations.
#[derive(Debug, Parser)]
#[command(name = "folio", version = folio::version_with_commit())]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Build outputs: every variant and target the manifest declares, or
    /// those chosen
    Build(BuildArgs),
    /// Create a project from a template: `exam` or `notes`
    New(new::NewArgs),
    /// Rebuild incrementally and serve the live preview
    Watch(watch::WatchArgs),
    /// Present a deck live in the browser
    Present(present::PresentArgs),
    /// Report diagnostics without writing output: every variant and target
    /// the manifest declares, or those chosen
    Check(CheckArgs),
    /// Format the project's `.fol` and `.fsty` files canonically
    Fmt(FmtArgs),
    /// Move a local override into a stylesheet
    Promote(promote::PromoteArgs),
    /// Print the elements a selector matches, with their fields and
    /// numbers, as JSON
    Query(query::QueryArgs),
    /// List the components available to a project, or lock its packages
    /// (`folio components update`)
    Components(components::ComponentsArgs),
    /// Run the language server over standard input and output
    Lsp(lsp::LspArgs),
    /// Manage the compiler versions that projects pin
    Toolchain(toolchain::ToolchainArgs),
    /// Lock the fonts a project uses (`folio fonts lock`)
    Fonts(fonts::FontsArgs),
}

/// The arguments that `folio build` and `folio check` share: which builds,
/// of which project, and how to report.
#[derive(Debug, Args)]
pub(crate) struct ProjectArgs {
    /// Only this variant; repeat for several
    #[arg(long = "variant", value_name = "VARIANT")]
    pub(crate) variants: Vec<String>,

    /// Only this shuffled version; repeat for several
    #[arg(long = "versions", value_name = "VERSION")]
    pub(crate) versions: Vec<String>,

    /// Only this target; repeat for several
    #[arg(long = "target", value_name = "TARGET", value_parser = parse_target)]
    pub(crate) targets: Vec<Target>,

    /// The date that scripts see as `today`, such as 2026-11-24; it
    /// replaces `project.today` of folio.toml
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    pub(crate) today: Option<Date>,

    /// The content file to build, in place of `project.entry` of
    /// folio.toml: one document of a project that holds several, such as
    /// lessons/forces/slides.fol
    #[arg(long, value_name = "FILE")]
    pub(crate) entry: Option<String>,

    /// The project directory, which holds folio.toml [default: the current
    /// directory or the nearest one above it that holds folio.toml]
    #[arg(long, value_name = "DIR")]
    pub(crate) root: Option<PathBuf>,

    /// Use this compiler instead of the version folio.toml pins; `current`
    /// is the running one
    #[arg(long, value_name = "VERSION", value_parser = ["current"])]
    pub(crate) compiler: Option<String>,

    /// When to colour diagnostics
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = Color::Auto)]
    pub(crate) color: Color,

    /// How to write diagnostics to standard error: `human` with source
    /// excerpts, or `json` as one document when the command ends
    #[arg(
        long,
        value_enum,
        value_name = "FORMAT",
        default_value_t = DiagnosticsFormat::Human
    )]
    pub(crate) diagnostics: DiagnosticsFormat,
}

/// The arguments of `folio build`.
#[derive(Debug, Args)]
pub(crate) struct BuildArgs {
    #[command(flatten)]
    pub(crate) project: ProjectArgs,

    /// Force strict mode for this build: formatting in content is an
    /// error; with `report`, the violations are listed as warnings and do
    /// not fail the build
    #[arg(
        long,
        value_name = "report",
        num_args = 0..=1,
        require_equals = true,
        value_parser = ["report"],
    )]
    pub(crate) strict: Option<Option<String>>,

    /// Build as on a CI server: unpinned system fonts are errors, and every
    /// build is checked for leaks
    #[arg(long)]
    pub(crate) ci: bool,

    /// Require alt text: an image or drawing without `alt` is an error
    #[arg(long)]
    pub(crate) strict_a11y: bool,

    /// Write the remarks in the sources (/*? … */) into each DOCX build as
    /// Word comments, those on what its variant shows
    #[arg(long)]
    pub(crate) comments: bool,

    /// How to write DOCX and PPTX outputs: `editable` with Office's
    /// standard formatting, or `match-pdf` as close to the PDF as Office
    /// allows; it replaces `office` of folio.toml
    #[arg(long, value_name = "MODE", value_parser = parse_office)]
    pub(crate) office: Option<OfficeMode>,

    /// Also list the export report of each DOCX and PPTX build: properties
    /// Office cannot take, direct formatting, the fonts recipients need
    /// and where each style landed, on standard output, or with
    /// `--diagnostics json` as the document's `export`
    #[arg(long, value_name = "WHAT", value_parser = ["export"])]
    pub(crate) report: Option<String>,
}

impl BuildArgs {
    /// The formatting mode `--strict` forces, if it is given.
    fn strict_mode(&self) -> Option<build::Strict> {
        match &self.strict {
            None => None,
            Some(None) => Some(build::Strict::Enforce),
            Some(Some(_)) => Some(build::Strict::Report),
        }
    }
}

/// The arguments of `folio check`.
#[derive(Debug, Args)]
pub(crate) struct CheckArgs {
    #[command(flatten)]
    pub(crate) project: ProjectArgs,

    /// Also report the softer layout problems: underfull lines, widows
    /// and orphans, keeps and unbreakable blocks that a page break split
    /// (overfull lines and content too tall for a page are always
    /// reported)
    #[arg(long)]
    pub(crate) layout: bool,

    /// Also check that content a variant does not show reaches none of its
    /// outputs (on without it with --ci, in strict mode, with `[leaks]
    /// check = true` in folio.toml, and for variants in a numbering group
    /// unless it sets `check = false`)
    #[arg(long)]
    pub(crate) leaks: bool,

    /// Build as on a CI server: unpinned system fonts are errors, and every
    /// build is checked for leaks
    #[arg(long)]
    pub(crate) ci: bool,

    /// Also list, on standard output or with `--diagnostics json` in the
    /// document: `overrides`, the local overrides of the checked builds
    /// (the id rules of the overrides sheet, scoped rules, layout hints,
    /// `override` fields and `styled` spans); `export`, the export report
    /// of each DOCX and PPTX build. May be repeated
    #[arg(
        long,
        value_name = "WHAT",
        value_parser = ["overrides", "export"],
        action = clap::ArgAction::Append,
    )]
    pub(crate) report: Vec<String>,

    /// Require alt text: an image or drawing without `alt` is an error
    #[arg(long)]
    pub(crate) strict_a11y: bool,

    /// How to write DOCX and PPTX outputs: `editable` with Office's
    /// standard formatting, or `match-pdf` as close to the PDF as Office
    /// allows; it replaces `office` of folio.toml
    #[arg(long, value_name = "MODE", value_parser = parse_office)]
    pub(crate) office: Option<OfficeMode>,
}

/// The arguments of `folio fmt`.
#[derive(Debug, Args)]
pub(crate) struct FmtArgs {
    /// Change no file: report each file that is not formatted, with the
    /// edits that would format it, and exit with status 1 if there is one
    #[arg(long)]
    pub(crate) check: bool,

    /// The content file to build, in place of `project.entry` of
    /// folio.toml: one document of a project that holds several, such as
    /// lessons/forces/slides.fol
    #[arg(long, value_name = "FILE")]
    pub(crate) entry: Option<String>,

    /// The project directory, which holds folio.toml [default: the current
    /// directory or the nearest one above it that holds folio.toml]
    #[arg(long, value_name = "DIR")]
    pub(crate) root: Option<PathBuf>,

    /// Use this compiler instead of the version folio.toml pins; `current`
    /// is the running one
    #[arg(long, value_name = "VERSION", value_parser = ["current"])]
    pub(crate) compiler: Option<String>,

    /// When to colour diagnostics
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = Color::Auto)]
    pub(crate) color: Color,

    /// How to write diagnostics to standard error: `human` with source
    /// excerpts, or `json` as one document when the command ends
    #[arg(
        long,
        value_enum,
        value_name = "FORMAT",
        default_value_t = DiagnosticsFormat::Human
    )]
    pub(crate) diagnostics: DiagnosticsFormat,
}

/// When to colour diagnostics.
#[derive(Debug, Copy, Clone, Eq, PartialEq, ValueEnum)]
pub(crate) enum Color {
    /// When standard error is a terminal and `NO_COLOR` is not set
    Auto,
    /// Always
    Always,
    /// Never
    Never,
}

impl Color {
    /// Whether to colour what is written to standard error.
    pub(crate) fn enabled(self) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => {
                std::io::stderr().is_terminal()
                    && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            }
        }
    }
}

/// How diagnostics are written.
#[derive(Debug, Copy, Clone, Eq, PartialEq, ValueEnum)]
pub(crate) enum DiagnosticsFormat {
    /// For people: source excerpts, as they are found
    Human,
    /// For programs: one JSON document, described in
    /// docs/diagnostics-json.md, when the command ends
    Json,
}

/// A target as the manifest writes it.
fn parse_target(text: &str) -> Result<Target, String> {
    Target::from_name(text).ok_or_else(|| {
        let names: Vec<_> = Target::ALL.iter().map(|t| t.as_str()).collect();
        format!("the targets are {}", names.join(", "))
    })
}

/// An Office mode, as folio.toml writes it.
fn parse_office(text: &str) -> Result<OfficeMode, String> {
    OfficeMode::from_name(text).ok_or_else(|| "expected `editable` or `match-pdf`".into())
}

/// A date as TOML writes it.
fn parse_date(text: &str) -> Result<Date, String> {
    Date::parse(text).ok_or_else(|| "expected a date such as 2026-11-24".into())
}

/// Runs the command line.
pub(crate) fn run() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    // Before the arguments are parsed, so that flags only the pinned
    // version knows reach it.
    if let Some(status) = toolchain::dispatch(args.get(1..).unwrap_or_default()) {
        return status;
    }
    let cli = Cli::parse_from(args);
    match cli.command {
        Command::Build(args) => build::build(
            &args.project,
            args.strict_mode(),
            args.ci,
            args.strict_a11y,
            args.comments,
            args.office,
            args.report.is_some(),
        ),
        Command::Check(args) => check::check(
            &args.project,
            args.layout,
            args.leaks,
            args.ci,
            args.strict_a11y,
            args.office,
            check::Reports {
                overrides: args.report.iter().any(|r| r == "overrides"),
                export: args.report.iter().any(|r| r == "export"),
            },
        ),
        Command::Watch(args) => watch::watch(&args),
        Command::Present(args) => present::present(&args),
        Command::Fmt(args) => fmt::fmt(&args),
        Command::Promote(args) => promote::promote_command(&args),
        Command::Query(args) => query::query(&args),
        Command::New(args) => new::new(&args),
        Command::Lsp(args) => lsp::lsp(&args),
        Command::Toolchain(args) => toolchain::toolchain(&args),
        Command::Fonts(args) => fonts::fonts(&args),
        Command::Components(args) => components::components(&args),
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn arguments_are_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn build_flags() {
        let parse = |args: &[&str]| {
            let mut all = vec!["folio", "build"];
            all.extend(args);
            match Cli::try_parse_from(all).map(|cli| cli.command) {
                Ok(Command::Build(args)) => Ok(args),
                Ok(other) => panic!("{other:?}"),
                Err(error) => Err(error.kind()),
            }
        };
        let args = parse(&[
            "--variant",
            "exam",
            "--variant",
            "markscheme",
            "--target",
            "pdf",
            "--today",
            "2026-11-24",
        ])
        .unwrap();
        assert_eq!(args.project.variants, ["exam", "markscheme"]);
        assert_eq!(args.project.targets, [Target::Pdf]);
        assert_eq!(args.project.today.unwrap().to_string(), "2026-11-24");
        assert!(!args.strict_a11y);
        assert!(args.report.is_none());
        assert!(parse(&["--report", "export"]).unwrap().report.is_some());
        assert!(parse(&["--report", "overrides"]).is_err());

        assert!(parse(&["--target", "html"]).is_err());
        assert!(parse(&["--today", "2026-02-30"]).is_err());
        assert!(parse(&["--compiler", "1.2.0"]).is_err());
        assert!(parse(&["--compiler", "current"]).is_ok());

        assert!(parse(&["--ci"]).unwrap().ci);
        assert_eq!(
            parse(&["--strict"]).unwrap().strict_mode(),
            Some(build::Strict::Enforce)
        );
        assert_eq!(
            parse(&["--strict=report"]).unwrap().strict_mode(),
            Some(build::Strict::Report)
        );
        assert_eq!(parse(&[]).unwrap().strict_mode(), None);
        assert!(parse(&["--strict=lax"]).is_err());
        assert!(parse(&["--strict-a11y"]).unwrap().strict_a11y);
    }

    #[test]
    fn check_flags() {
        let parse = |args: &[&str]| {
            let mut all = vec!["folio", "check"];
            all.extend(args);
            match Cli::try_parse_from(all).map(|cli| cli.command) {
                Ok(Command::Check(args)) => Ok(args),
                Ok(other) => panic!("{other:?}"),
                Err(error) => Err(error.kind()),
            }
        };
        let args = parse(&[
            "--variant",
            "exam",
            "--target",
            "pdf",
            "--diagnostics",
            "json",
        ])
        .unwrap();
        assert_eq!(args.project.variants, ["exam"]);
        assert_eq!(args.project.targets, [Target::Pdf]);
        assert_eq!(args.project.diagnostics, DiagnosticsFormat::Json);
        assert!(parse(&["--layout"]).unwrap().layout);
        assert!(parse(&["--leaks"]).unwrap().leaks);
        assert!(parse(&["--ci"]).unwrap().ci);
        assert_eq!(
            parse(&["--report", "overrides"]).unwrap().report,
            ["overrides"]
        );
        assert_eq!(
            parse(&["--report", "export", "--report=overrides"])
                .unwrap()
                .report,
            ["export", "overrides"]
        );
        assert!(parse(&[]).unwrap().report.is_empty());
        assert!(parse(&["--report", "fonts"]).is_err());
        assert!(parse(&["--strict"]).is_err());
        assert!(parse(&["--strict-a11y"]).unwrap().strict_a11y);
        assert!(!parse(&[]).unwrap().strict_a11y);
    }

    #[test]
    fn fmt_flags() {
        let parse = |args: &[&str]| {
            let mut all = vec!["folio", "fmt"];
            all.extend(args);
            match Cli::try_parse_from(all).map(|cli| cli.command) {
                Ok(Command::Fmt(args)) => Ok(args),
                Ok(other) => panic!("{other:?}"),
                Err(error) => Err(error.kind()),
            }
        };
        let args = parse(&[]).unwrap();
        assert!(!args.check);
        assert_eq!(args.diagnostics, DiagnosticsFormat::Human);
        let args = parse(&[
            "--check",
            "--root",
            "dir",
            "--diagnostics",
            "json",
            "--compiler",
            "current",
        ])
        .unwrap();
        assert_eq!(args.compiler.as_deref(), Some("current"));
        assert!(args.check);
        assert_eq!(args.root.as_deref(), Some(std::path::Path::new("dir")));
        assert_eq!(args.diagnostics, DiagnosticsFormat::Json);
        assert!(parse(&["--variant", "exam"]).is_err());
    }

    #[test]
    fn present_flags() {
        let cli =
            Cli::try_parse_from(["folio", "present", "--variant", "slides", "--port", "8080"]);
        assert!(matches!(cli.unwrap().command, Command::Present(_)));
        assert!(Cli::try_parse_from(["folio", "present", "--anything"]).is_err());
        assert!(Cli::try_parse_from(["folio", "present", "--compiler", "current"]).is_ok());
    }

    #[test]
    fn watch_flags() {
        let cli = Cli::try_parse_from(["folio", "watch", "--variant", "exam", "--port", "8080"]);
        assert!(matches!(cli.unwrap().command, Command::Watch(_)));
        assert!(Cli::try_parse_from(["folio", "watch", "--port", "70000"]).is_err());
        assert!(Cli::try_parse_from(["folio", "watch", "--target", "pdf"]).is_err());
        assert!(Cli::try_parse_from(["folio", "watch", "--compiler", "current"]).is_ok());
        assert!(Cli::try_parse_from(["folio", "watch", "--compiler", "1.2.0"]).is_err());
        assert!(Cli::try_parse_from(["folio", "watch", "--versions", "B"]).is_ok());
        // One version: the preview shows one.
        assert!(
            Cli::try_parse_from(["folio", "watch", "--versions", "A", "--versions", "B"]).is_err()
        );
    }
}
