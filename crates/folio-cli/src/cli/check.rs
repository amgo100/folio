//! `folio check` (SPEC §12.1): checks the variants and targets of a project
//! and reports their diagnostics without writing any output.
//!
//! It reads the project as `folio build` does and takes the same choice of
//! builds and the same diagnostics flags, but runs each build only up to
//! Emit ([`folio::check`]): the document is laid out and, for PDF, the
//! writer's check runs, so the diagnostics are those of `folio build`, but
//! no file is written. An output path that leaves the project, or whose
//! directories a link places outside it, is an error, as for `folio
//! build`, but no directory is created; what only writing finds, such as
//! a directory that cannot be written to, is not checked. With
//! `--diagnostics json`, each build of the document has the status
//! `checked` and no path.
//!
//! Like `folio build`, it leaves out the softer layout diagnostics
//! ([`folio::layout::DETAIL_CODES`]: underfull lines, relaxed widows,
//! orphans, keeps and unbreakable blocks) unless `--layout` asks for them
//! (SPEC §7.9).
//!
//! With `--leaks`, and without it as `folio build` does (with `--ci`, in
//! strict mode, and for variants in a numbering group unless `[leaks]
//! check = false`; [`folio::checks_leaks_by_default`]), it also checks
//! that what each variant does not show reaches none of its outputs (SPEC
//! §6.4, [`folio::check_leaks`]); a leak is an error.

use std::process::ExitCode;

use folio::diag::{Files, Location, locate};
use folio::{BuildKey, Failed, LayoutDiagnostics, OfficeMode, Override, OverrideForm, World};
use folio_syntax::DiagSpan;

use super::ProjectArgs;
use super::build::{Checks, Mode, OverrideEntry, Report, run_command_then};

/// What `folio check --report` lists besides the diagnostics.
#[derive(Debug, Copy, Clone, Default)]
pub(crate) struct Reports {
    /// The local overrides (`--report overrides`, SPEC §5.4).
    pub(crate) overrides: bool,
    /// The export reports of DOCX and PPTX builds (`--report export`,
    /// SPEC §11.2).
    pub(crate) export: bool,
}

/// Runs `folio check`, with every layout diagnostic when `layout` is set,
/// the leak check when `leaks` is, as a CI build when `ci` is, requiring
/// alt text when `strict_a11y` is (`--strict-a11y`), DOCX and PPTX builds in
/// the mode `office` gives (`--office`), and the lists `reports` asks for after the diagnostics.
pub(crate) fn check(
    args: &ProjectArgs,
    layout: bool,
    leaks: bool,
    ci: bool,
    strict_a11y: bool,
    office: Option<OfficeMode>,
    reports: Reports,
) -> ExitCode {
    let layout = if layout {
        LayoutDiagnostics::All
    } else {
        LayoutDiagnostics::Serious
    };
    let then =
        move |world: &World, builds: &[BuildKey], clean: &[BuildKey], report: &mut Report| {
            let mut failed = false;
            if reports.overrides {
                failed |= report_overrides(world, builds, report);
            }
            if reports.export {
                failed |= super::export::report_export(world, builds, clean, report);
            }
            failed
        };
    let then: super::build::Then<'_> = &then;
    run_command_then(
        args,
        Mode::Check,
        layout,
        Checks {
            leaks,
            ci,
            strict: None,
            strict_a11y,
            comments: false,
            office,
        },
        (reports.overrides || reports.export).then_some(then),
    )
}

// ---- `--report overrides` (SPEC §5.4) ----

/// Lists the local overrides of the checked builds, by file and position:
/// in the JSON document's `overrides` with `--diagnostics json` (D-69-1),
/// and otherwise on standard output, one per line:
/// `main.fol:3:2: override @markscheme figure <fig:ball>: space-before`.
fn report_overrides(world: &World, builds: &[BuildKey], report: &mut Report) -> bool {
    let list = match folio::overrides(world, builds.iter().cloned()) {
        Ok(list) => list,
        Err(Failed::Internal(error)) => {
            report.diagnostics(world, &[error]);
            return true;
        }
        // Nothing edits the world of a command, so this does not happen.
        Err(Failed::Cancelled) => {
            let message = "listing the local overrides was cancelled".to_owned();
            report.diagnostics(world, &[super::build::error(message)]);
            return true;
        }
    };
    let mut rows: Vec<(Option<Location>, &Override)> = list
        .iter()
        .map(|item| (locate(world, DiagSpan::from(item.span)), item))
        .collect();
    // By file and position, then weakest form first.
    rows.sort_by(|(a, x), (b, y)| {
        let key = |l: &Option<Location>| l.as_ref().map(|l| (l.path.clone(), l.bytes.start));
        key(a).cmp(&key(b)).then(x.form.cmp(&y.form))
    });
    let entries = rows
        .iter()
        .map(|(location, item)| OverrideEntry {
            form: item.form.name(),
            // Byte ranges count from the file's first byte, as those of
            // diagnostics do.
            location: location.clone().map(|mut location| {
                let start = world.text_start(location.id);
                location.bytes = location.bytes.start + start..location.bytes.end + start;
                location
            }),
            element: item.subject.to_string(),
            label: item.label.as_ref().map(ToString::to_string),
            properties: item.properties.iter().map(ToString::to_string).collect(),
            scope: item.scope.as_ref().map(ToString::to_string),
        })
        .collect();
    if report.overrides(entries) {
        return false;
    }
    for (location, item) in rows {
        outln!("{}", overrides_line(location.as_ref(), item));
    }
    false
}

/// An override as a line of the report.
fn overrides_line(location: Option<&Location>, item: &Override) -> String {
    let mut line = match location {
        Some(at) => format!("{}:{}:{}", at.path, at.start.line, at.start.column),
        None => "<unknown>".to_owned(),
    };
    line.push_str(&format!(": {}", item.form.name()));
    if let Some(scope) = &item.scope {
        line.push_str(&format!(" @{scope}"));
    }
    // A styled span names itself.
    if item.form != OverrideForm::Styled {
        line.push_str(&format!(" {}", item.subject));
    }
    if let Some(label) = item.label.as_ref().filter(|_| item.form.in_content()) {
        line.push_str(&format!(" <{label}>"));
    }
    let properties: Vec<&str> = item.properties.iter().map(|p| p.as_str()).collect();
    line.push_str(&format!(": {}", properties.join(", ")));
    line
}
