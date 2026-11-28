//! `folio promote <file:line[:column]>` (SPEC §5.4, §12.1): moves a local
//! override out of content into a stylesheet, as an id rule in the
//! overrides sheet or, with `--class`, as a class rule, and checks that
//! every build lays out the same pages as before. Nothing is written when
//! the move would change the output.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use folio::loader::{LoadError, Loader};
use folio::promote::{PromoteTo, apply, promote};
use folio::{Diagnostic, World};

use super::build::{Report, error};
use super::{Color, DiagnosticsFormat, FAILURE, project, toolchain};

/// The arguments of `folio promote`.
#[derive(Debug, Args)]
pub(crate) struct PromoteArgs {
    /// The override, as `file:line` or `file:line:column` of where it
    /// starts: an element call with layout hints or `override`, or a
    /// scoped `#rule`
    #[arg(value_name = "FILE:LINE")]
    pub(crate) place: String,

    /// Move it into a rule for this class, which the element is given,
    /// instead of an id rule in the overrides sheet
    #[arg(long, value_name = "NAME")]
    pub(crate) class: Option<String>,

    /// The stylesheet for the class rule [default: the first of
    /// `project.styles`]
    #[arg(long, value_name = "FILE", requires = "class")]
    pub(crate) sheet: Option<String>,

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

/// Runs `folio promote`.
pub(crate) fn promote_command(args: &PromoteArgs) -> ExitCode {
    let mut report = Report::with(args.color, args.diagnostics);
    let failed = run(args, &mut report);
    report.finish();
    if failed {
        ExitCode::from(FAILURE)
    } else {
        ExitCode::SUCCESS
    }
}

/// `file:line[:column]`, the line and column counted from 1.
fn parse_place(place: &str) -> Option<(String, usize, Option<usize>)> {
    let mut parts = place.rsplitn(3, ':').collect::<Vec<_>>();
    parts.reverse();
    let number = |s: &str| s.parse::<usize>().ok().filter(|&n| n >= 1);
    match parts.as_slice() {
        [path, line, column] if number(line).is_some() && number(column).is_some() => {
            Some(((*path).into(), number(line)?, number(column)))
        }
        // `a:b:3` without a column: the path holds a colon.
        [first, second, line] => Some((format!("{first}:{second}"), number(line)?, None)),
        [path, line] => Some(((*path).into(), number(line)?, None)),
        _ => None,
    }
}

/// Promotes, reporting what it finds; answers whether it failed.
fn run(args: &PromoteArgs, report: &mut Report) -> bool {
    let fail = |report: &mut Report, message: String| {
        report.diagnostics(&folio::diag::TextFiles::new(), &[error(message)]);
        true
    };
    let Some((path, line, column)) = parse_place(&args.place) else {
        return fail(
            report,
            format!(
                "`{}` is not a place: write `file:line` or `file:line:column`",
                args.place
            ),
        );
    };
    let root = match project::find_root(args.root.as_deref()) {
        Ok(root) => root,
        Err(message) => return fail(report, message),
    };
    let mut loader = match Loader::new(&root) {
        Ok(loader) => loader,
        Err(e) => return fail(report, e.to_string()),
    };
    let mut world = match loader.world(World::builder()) {
        Ok(world) => world,
        Err(LoadError::Project(errors)) => {
            report.diagnostics(&errors.files, &errors.diagnostics);
            return true;
        }
        Err(e) => return fail(report, e.to_string()),
    };
    let mut diagnostics: Vec<Diagnostic> =
        toolchain::check(world.manifest(), args.compiler.is_some())
            .into_iter()
            .collect();
    if diagnostics.iter().any(Diagnostic::is_error) {
        report.diagnostics(&world, &diagnostics);
        return true;
    }
    if let Err(e) = loader.load(&mut world, &mut diagnostics) {
        return fail(report, e.to_string());
    }
    report.diagnostics(&world, &diagnostics);

    // The path as the project names it, from the directory it is given in.
    let path = project_path(&root, &path);
    let to = match &args.class {
        Some(name) => PromoteTo::Class {
            name: name.as_str().into(),
            sheet: args.sheet.as_deref().map(|s| project_path(&root, s).into()),
        },
        None => PromoteTo::Id,
    };
    let promotion = match promote(&world, &path, line, column, &to) {
        Ok(promotion) => promotion,
        Err(e) => return fail(report, e.to_string()),
    };
    let old: Vec<(String, Option<String>)> = promotion
        .files
        .iter()
        .map(|(p, _)| (p.to_string(), world.source(p).map(|s| s.text().to_owned())))
        .collect();
    let changed = match apply(&mut world, &promotion) {
        Ok(changed) => changed,
        Err(e) => return fail(report, e.to_string()),
    };
    let canonical = match root.canonicalize() {
        Ok(path) => path,
        Err(e) => return fail(report, format!("cannot read the project directory: {e}")),
    };
    for ((file, text), (_, old)) in changed.iter().zip(&old) {
        let on_disk = root.join(file.as_str());
        let written = match old {
            Some(old) => super::fmt::write(&canonical, &on_disk, old, text),
            // The overrides sheet may not exist yet.
            None => super::build::replace(&canonical, &on_disk, text.as_bytes(), None)
                .map_err(|e| e.to_string()),
        };
        if let Err(e) = written {
            return fail(report, format!("cannot write `{file}`: {e}"));
        }
        errln!("wrote {file}");
    }
    if let Some(label) = &promotion.label {
        errln!("labelled the element <{label}>");
    }
    false
}

/// A path given on the command line as the project names it: relative to
/// the project directory, with `/` between directories.
fn project_path(root: &Path, given: &str) -> String {
    let path = Path::new(given);
    let relative = if path.is_absolute() {
        path.strip_prefix(root).unwrap_or(path)
    } else {
        // Relative to the current directory, which may be inside the
        // project.
        match std::env::current_dir().ok().and_then(|cwd| {
            cwd.join(path)
                .strip_prefix(root)
                .ok()
                .map(Path::to_path_buf)
        }) {
            Some(inside) => return slashes(&inside),
            None => path,
        }
    };
    slashes(relative)
}

fn slashes(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        assert_eq!(
            parse_place("main.fol:3"),
            Some(("main.fol".into(), 3, None))
        );
        assert_eq!(
            parse_place("q/a.fol:3:7"),
            Some(("q/a.fol".into(), 3, Some(7)))
        );
        assert_eq!(parse_place("main.fol"), None);
        assert_eq!(parse_place("main.fol:0"), None);
    }
}
