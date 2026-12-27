//! The workspace crates in a package's dependency tree, for the tests of the
//! dependency direction (SPEC §2.2): `folio-component`'s own and the one
//! every first-party component runs.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The workspace crates in the tree of `package`'s normal and build
/// dependencies, on every target and with all features, other than itself and
/// those `allowed`. `extra` is passed on to `cargo tree`.
pub(crate) fn forbidden_crates(package: &str, allowed: &[&str], extra: &[&str]) -> Vec<String> {
    let root = workspace_root();
    let tree = cargo_tree(&root, package, extra);
    let packages: Vec<(&str, Option<PathBuf>)> = tree.lines().filter_map(parse_line).collect();
    assert!(
        packages.iter().any(|(name, _)| *name == package),
        "`cargo tree` output did not list {package} itself:\n{tree}"
    );
    let mut forbidden: Vec<String> = packages
        .iter()
        .filter(|(name, path)| {
            *name != package
                && !allowed.contains(name)
                && path
                    .as_deref()
                    .is_some_and(|p| canonical(p).starts_with(&root))
        })
        .map(|(name, _)| (*name).to_owned())
        .collect();
    forbidden.sort_unstable();
    forbidden.dedup();
    forbidden
}

/// The normal and build dependencies of `package`, on every
/// target and with all features, one package per line.
fn cargo_tree(root: &Path, package: &str, extra: &[&str]) -> String {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .current_dir(root)
        .args([
            "tree",
            "--locked",
            "--package",
            package,
            "--edges",
            "normal,build",
            "--target",
            "all",
            "--all-features",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        .args(extra)
        .output()
        .expect("failed to run `cargo tree`");
    assert!(
        output.status.success(),
        "`cargo tree` failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("`cargo tree` printed invalid UTF-8")
}

/// Splits a `cargo tree` line such as `name v1.2.3 (/path/to/crate) (*)` into
/// the package name and, for path dependencies, the crate directory.
fn parse_line(line: &str) -> Option<(&str, Option<PathBuf>)> {
    let line = line.trim().trim_end_matches(" (*)");
    let (name, rest) = line.split_once(' ')?;
    // `rest` is `v1.2.3`, optionally followed by ` (<source>)`. The source runs
    // to the final `)`, so a path that itself contains parentheses survives.
    let path = rest
        .split_once(" (")
        .and_then(|(_, source)| source.strip_suffix(')'))
        .map(Path::new)
        .filter(|candidate| candidate.is_absolute())
        .map(Path::to_path_buf);
    Some((name, path))
}

fn workspace_root() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("a crate lives in <workspace>/crates/<name>");
    canonical(root)
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
