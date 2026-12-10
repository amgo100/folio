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

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Subcommand};
use folio::diag::TextFiles;
use folio::{Diagnostic, Severity, World};

use super::build::{error, print, replace};
use super::project::{self, LOCKFILE, MANIFEST};
use super::{Color, FAILURE};

/// The arguments of `folio components`.
#[derive(Debug, Args)]
pub(crate) struct ComponentsArgs {
    #[command(subcommand)]
    command: ComponentsCommand,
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
        ComponentsCommand::Update(args) => update(args),
    }
}

fn update(args: &UpdateArgs) -> ExitCode {
    let color = args.color.enabled();
    let fail = |message: String| {
        print(&TextFiles::new(), &[error(message)], color);
        ExitCode::from(FAILURE)
    };
    let root = match project::find_root(args.root.as_deref()) {
        Ok(root) => root,
        Err(message) => return fail(message),
    };
    let manifest = match std::fs::read_to_string(root.join(MANIFEST)) {
        Ok(text) => text,
        Err(e) => return fail(format!("cannot read {MANIFEST}: {e}")),
    };
    let lockfile = match project::read_lockfile(&root) {
        Ok(text) => text,
        Err(e) => return fail(format!("cannot read {LOCKFILE}: {e}")),
    };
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
            return ExitCode::from(FAILURE);
        }
    };
    let mut warnings = Vec::new();
    if let Err(message) = project::load(&root, &mut world, &mut warnings) {
        return fail(message);
    }
    print(&world, &warnings, color);

    let (pins, problems) = folio::loader::package_pins(&world);
    if !problems.is_empty() {
        print(&world, &problems, color);
    }
    if problems.iter().any(|d| d.severity == Severity::Error) {
        errln!("nothing was locked; folio.lock was not changed");
        return ExitCode::from(FAILURE);
    }

    let mut lock = world.lockfile().clone();
    let mut notes: Vec<String> = Vec::new();
    for pin in &pins {
        let name = pin.name.as_str();
        match lock.component(name) {
            None => notes.push(format!("locked `{name}` at version {}", pin.version)),
            Some(old) if old.version.v != pin.version => notes.push(format!(
                "locked `{name}` again, at version {} (it was {})",
                pin.version, old.version.v
            )),
            Some(old) if old.hash.v.0 != pin.hash => notes.push(format!(
                "locked `{name}` again, at version {}: its files changed",
                pin.version
            )),
            Some(_) => {}
        }
        lock.set_component(pin.name.clone(), pin.version.clone(), pin.hash);
    }
    // The locks of components the project no longer declares.
    let declared: Vec<String> = world
        .manifest()
        .components
        .declared
        .iter()
        .map(|d| d.name.v.as_str().to_owned())
        .collect();
    let stale: Vec<String> = lock
        .components
        .iter()
        .map(|c| c.name.v.as_str().to_owned())
        .filter(|name| !declared.contains(name))
        .collect();
    for name in stale {
        lock.remove_component(&name);
        notes.push(format!(
            "removed the lock of `{name}`, which the project no longer declares"
        ));
    }

    // The bindings of unqualified names (SPEC §3.6): those the compiler
    // records, then those `--bind` asks for.
    let mut bindings = folio::loader::package_bindings(&world);
    for request in &args.bind {
        let Some((name, component)) = request.split_once('=') else {
            return fail(format!(
                "`--bind {request}` is not `NAME=COMPONENT`, such as `question=exam`"
            ));
        };
        match folio::loader::requested_bindings(&world, name.trim(), component.trim()) {
            Ok(found) => {
                for wanted in found {
                    bindings.retain(|b| !(b.property == wanted.property && b.name == wanted.name));
                    bindings.push(wanted);
                }
            }
            Err(message) => return fail(format!("`--bind {request}`: {message}")),
        }
    }
    let old = lock.bindings.clone();
    for property in [false, true] {
        let before = match property {
            false => &old.elements,
            true => &old.properties,
        };
        for binding in before {
            if !bindings
                .iter()
                .any(|b| b.property == property && b.name == binding.name.v)
            {
                lock.remove_binding(property, binding.name.v.as_str());
                notes.push(format!(
                    "removed the binding of `{}`, as `{}` no longer has it",
                    binding.name.v, binding.component.v
                ));
            }
        }
    }
    let mut bound = 0;
    for binding in &bindings {
        let before = match binding.property {
            false => old.element(binding.name.as_str()),
            true => old.property(binding.name.as_str()),
        };
        match before {
            Some(component) if component == &binding.component => continue,
            Some(component) => notes.push(format!(
                "bound `{}` to `{}` (it was bound to `{component}`)",
                binding.name, binding.component
            )),
            None => bound += 1,
        }
        lock.set_binding(
            binding.property,
            binding.name.clone(),
            binding.component.clone(),
        );
    }
    if bound > 0 {
        notes.push(format!(
            "bound {bound} unqualified {} to the components that have {}",
            if bound == 1 { "name" } else { "names" },
            if bound == 1 { "it" } else { "them" }
        ));
    }

    if notes.is_empty() {
        if pins.is_empty() {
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
