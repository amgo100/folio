//! `folio components` (SPEC §12.1) lists the components available to a
//! project: first-party ones and packages, with their versions, interface
//! versions, namespaces and targets, as a table or, with `--json`, as the
//! versioned JSON document `docs/components-json.md` describes.
//!
//! `folio components update` (SPEC §3.6, §4.1): locks the packages a
//! project declares by path in `folio.lock`, each at its version and the
//! hash of its files, so that a build fails when a package changes until
//! its author locks it again.
//!
//! It rewrites `folio.lock` whole, in the form Folio writes (D-396-2 = A):
//! it locks every package the project declares, locks again one that has
//! changed, removes the locks of components the project no longer
//! declares, and keeps every other entry. It writes nothing when a package
//! has errors that keep it from being hosted.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use folio::diag::{self, Resolved, TextFiles};
use folio::{Diagnostic, Severity, World};
use serde::Serialize;

use super::build::{error, print, replace};
use super::project::{self, LOCKFILE, MANIFEST};
use super::{Color, FAILURE};

/// The arguments of `folio components`.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct ComponentsArgs {
    #[command(subcommand)]
    command: Option<ComponentsCommand>,

    #[command(flatten)]
    list: ListArgs,
}

/// The arguments of `folio components` without a subcommand.
#[derive(Debug, Args)]
struct ListArgs {
    /// Print the list as a JSON document (docs/components-json.md) on
    /// standard output, with the diagnostics in it
    #[arg(long)]
    json: bool,

    /// The project directory, which holds folio.toml [default: the current
    /// directory or the nearest one above it that holds folio.toml]
    #[arg(long, value_name = "DIR")]
    root: Option<PathBuf>,

    /// When to colour diagnostics
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = Color::Auto)]
    color: Color,
}

#[derive(Debug, Subcommand)]
enum ComponentsCommand {
    /// Lock the packages the project declares in folio.lock, at their
    /// versions and the hashes of their files
    Update(UpdateArgs),
}

/// The arguments of `folio components update`.
#[derive(Debug, Args)]
struct UpdateArgs {
    /// The project directory, which holds folio.toml [default: the current
    /// directory or the nearest one above it that holds folio.toml]
    #[arg(long, value_name = "DIR")]
    root: Option<PathBuf>,

    /// Bind an unqualified element or property name to a component, such
    /// as `question=exam` after another component added a `question`;
    /// repeat for several
    #[arg(long = "bind", value_name = "NAME=COMPONENT")]
    bind: Vec<String>,

    /// When to colour diagnostics
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = Color::Auto)]
    color: Color,
}

/// Runs `folio components`.
pub(crate) fn components(args: &ComponentsArgs) -> ExitCode {
    match &args.command {
        Some(ComponentsCommand::Update(args)) => update(args),
        None => list(&args.list),
    }
}

/// The document `folio components --json` prints, which
/// `docs/components-json.md` describes.
#[derive(Debug, Serialize)]
struct Document {
    /// The version of the document's shape.
    version: u32,
    /// The problems found reading the packages.
    diagnostics: Vec<Resolved>,
    /// The components available to the project, in the order they are
    /// hosted.
    components: Vec<Listed>,
}

/// A component in the document.
#[derive(Debug, Serialize)]
struct Listed {
    name: String,
    namespace: String,
    kind: &'static str,
    version: String,
    interface: u32,
    targets: Vec<&'static str>,
    declared: bool,
    formatting: &'static str,
    path: Option<String>,
    locked: Option<Locked>,
    elements: usize,
    properties: usize,
    faces: usize,
}

/// A component's lock in `folio.lock`.
#[derive(Debug, Serialize)]
struct Locked {
    version: String,
    hash: String,
    /// Whether the package still has the locked version and hash.
    current: bool,
}

/// The version of [`Document`]'s shape.
const VERSION: u32 = 2;

/// Lists the components available to the project.
fn list(args: &ListArgs) -> ExitCode {
    let color = args.color.enabled();
    let (world, warnings) = match open(args.root.as_deref(), color, false) {
        Ok(opened) => opened,
        Err(status) => return status,
    };
    let mut problems = warnings;
    problems.extend(folio::loader::component_problems(&world));
    let failed = problems.iter().any(|d| d.severity == Severity::Error);
    let listed: Vec<Listed> = folio::loader::components(&world)
        .into_iter()
        .map(|c| Listed {
            name: c.name,
            namespace: c.namespace,
            kind: c.kind,
            version: c.version,
            interface: c.interface,
            targets: c.targets,
            declared: c.declared,
            formatting: c.formatting,
            path: c.path,
            locked: c.locked.map(|(version, hash, current)| Locked {
                version,
                hash,
                current,
            }),
            elements: c.elements,
            properties: c.properties,
            faces: c.faces,
        })
        .collect();
    if args.json {
        let document = Document {
            version: VERSION,
            diagnostics: problems
                .iter()
                .map(|d| diag::resolve_in_file(&world, d))
                .collect(),
            components: listed,
        };
        let text = serde_json::to_string_pretty(&document).expect("the document serialises");
        outln!("{text}");
    } else {
        print(&world, &problems, color);
        for c in &listed {
            let mut notes = vec![
                c.kind.to_owned(),
                format!("interface {}", c.interface),
                format!("namespace {}", c.namespace),
            ];
            if !c.targets.is_empty() {
                notes.push(format!("targets {}", c.targets.join(", ")));
            }
            notes.push(c.formatting.to_owned());
            if let Some(path) = &c.path {
                notes.push(format!("path {path}"));
            }
            match (&c.locked, c.kind) {
                (Some(locked), _) if locked.current => {
                    notes.push(format!("locked at {}", locked.version));
                }
                (Some(locked), _) => notes.push(format!(
                    "locked at {}, but changed since (`folio components update` locks it again)",
                    locked.version
                )),
                (None, "package") => notes.push("not locked".into()),
                _ => {}
            }
            if !c.declared {
                notes.push("not declared, so not used (declare it in `[components]`)".into());
            }
            outln!("{} {}: {}", c.name, c.version, notes.join("; "));
        }
    }
    if failed {
        ExitCode::from(FAILURE)
    } else {
        ExitCode::SUCCESS
    }
}

/// Reads the project in `root` into a world, printing why it cannot be,
/// with the warnings of reading its files: printed too when `print_all`.
fn open(
    root: Option<&Path>,
    color: bool,
    print_all: bool,
) -> Result<(World, Vec<Diagnostic>), ExitCode> {
    let fail = |message: String| {
        print(&TextFiles::new(), &[error(message)], color);
        ExitCode::from(FAILURE)
    };
    let root = project::find_root(root).map_err(fail)?;
    let manifest = std::fs::read_to_string(root.join(MANIFEST))
        .map_err(|e| fail(format!("cannot read {MANIFEST}: {e}")))?;
    let lockfile =
        project::read_lockfile(&root).map_err(|e| fail(format!("cannot read {LOCKFILE}: {e}")))?;
    let mut world = match World::builder().build(&manifest, lockfile.as_deref()) {
        Ok(world) => world,
        Err(errors) => {
            let mut files = TextFiles::new();
            files.insert(World::MANIFEST, MANIFEST, manifest);
            if let Some(lockfile) = lockfile {
                files.insert(World::LOCKFILE, LOCKFILE, lockfile);
            }
            let errors: Vec<Diagnostic> = errors.into_iter().map(Diagnostic::from).collect();
            print(&files, &errors, color);
            return Err(ExitCode::from(FAILURE));
        }
    };
    let mut warnings = Vec::new();
    project::load(&root, &mut world, &mut warnings).map_err(fail)?;
    if print_all {
        print(&world, &warnings, color);
    }
    Ok((world, warnings))
}

fn update(args: &UpdateArgs) -> ExitCode {
    let color = args.color.enabled();
    let fail = |message: String| {
        print(&TextFiles::new(), &[error(message)], color);
        ExitCode::from(FAILURE)
    };
    let (world, _) = match open(args.root.as_deref(), color, true) {
        Ok(opened) => opened,
        Err(status) => return status,
    };
    let root = match project::find_root(args.root.as_deref()) {
        Ok(root) => root,
        Err(message) => return fail(message),
    };

    let bind: Vec<&str> = args.bind.iter().map(String::as_str).collect();
    let locked = match folio::loader::lock_components(&world, &bind) {
        Ok(locked) => locked,
        Err(folio::loader::LockError::Problems(problems)) => {
            print(&world, &problems, color);
            errln!("nothing was locked; folio.lock was not changed");
            return ExitCode::from(FAILURE);
        }
        Err(folio::loader::LockError::Bind(message)) => return fail(message),
        Err(other) => return fail(other.to_string()),
    };
    if !locked.warnings.is_empty() {
        print(&world, &locked.warnings, color);
    }
    let (lock, notes) = (locked.lockfile, locked.notes);

    if notes.is_empty() {
        if !locked.declares_packages {
            errln!("the project declares no package, so there is nothing to lock");
        } else {
            errln!("folio.lock already locks every package and name as it is");
        }
        return ExitCode::SUCCESS;
    }
    let root_dir = match root.canonicalize() {
        Ok(dir) => dir,
        Err(e) => return fail(format!("cannot write {LOCKFILE}: {e}")),
    };
    let file = root_dir.join(LOCKFILE);
    if let Err(e) = replace(&root_dir, &file, lock.to_text().as_bytes(), None) {
        return fail(format!("cannot write `{}`: {e}", file.display()));
    }
    for note in &notes {
        errln!("{note}");
    }
    ExitCode::SUCCESS
}
