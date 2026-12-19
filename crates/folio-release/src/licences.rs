//! The third-party licences of a release: the licence and notice files of
//! every crate that a target's `folio` binary is built from, with the
//! licences of the bundled fonts and of the code derived from Typst that
//! NOTICE lists. The binary links these crates in, and their licences ask
//! that their notices go with every copy.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The package whose binary is released.
pub(crate) const BINARY_PACKAGE: &str = "folio-cli";

/// The addon that host applications load (`scripts/addon/`), which is not
/// released but carries the licences of what it links all the same.
pub(crate) const ADDON_PACKAGE: &str = "folio-node";

/// Files of the workspace that NOTICE names, which no crate's own
/// directory holds at its root.
const WORKSPACE_FILES: &[&str] = &["third_party/typst/LICENSE", "third_party/typst/NOTICE"];

/// Directories of the workspace whose every file NOTICE names.
const WORKSPACE_DIRS: &[&str] = &["crates/folio-fonts/bundled/licences"];

/// What the licence and notice files of a crate are called, upper-cased.
const PREFIXES: &[&str] = &[
    "LICENSE",
    "LICENCE",
    "COPYING",
    "COPYRIGHT",
    "NOTICE",
    "UNLICENSE",
];

const RULE: &str =
    "================================================================================";

/// The text of the third-party licences of `target`'s build of `package`
/// (the binary, [`BINARY_PACKAGE`], or the addon, [`ADDON_PACKAGE`]),
/// built from the workspace at `root`.
pub(crate) fn collect(root: &Path, target: &str, package: &str) -> Result<String, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .arg("metadata")
        .args([
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            target,
        ])
        .arg("--manifest-path")
        .arg(root.join("Cargo.toml"))
        .output()
        .map_err(|e| format!("cannot run `cargo metadata`: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "`cargo metadata` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("cannot read `cargo metadata`'s output: {e}"))?;
    let packages = linked_packages(&metadata, package)?;
    // Texts printed already, by where they were printed first: many crates
    // ship the same licence text, which is printed once.
    let mut printed = BTreeMap::new();

    let what = if package == ADDON_PACKAGE {
        "Folio addon"
    } else {
        "Folio binary"
    };
    let mut text = format!(
        "Third-party licences of the {what} for {target}\n\n\
         The {what} is built from the crates below, each under its own licence,\n\
         and carries the fonts and derived code that NOTICE lists. Folio's own code is\n\
         under the Apache License 2.0 (LICENSE). Each section gives a crate's name,\n\
         version and licence, then the licence and notice files the crate ships.\n"
    );
    for package in &packages {
        let name = str_field(package, "name")?;
        let version = str_field(package, "version")?;
        let licence = package["license"].as_str().unwrap_or("(not stated)");
        let manifest = PathBuf::from(str_field(package, "manifest_path")?);
        let dir = manifest.parent().ok_or("a manifest has no directory")?;
        let _ = write!(text, "\n{RULE}\n{name} {version}\nLicence: {licence}\n");
        if let Some(repo) = package["repository"].as_str() {
            let _ = writeln!(text, "Source: {repo}");
        }
        let mut files = licence_files(dir)?;
        if let Some(file) = package["license_file"].as_str() {
            files.insert(dir.join(file));
        }
        if files.is_empty() {
            let _ = writeln!(
                text,
                "\nThe crate ships no licence file; its licence is the one named above."
            );
        }
        for file in files {
            append_file(&mut text, &mut printed, &file, dir, name)?;
        }
    }
    let _ = write!(text, "\n{RULE}\nFonts and derived code that NOTICE lists\n");
    let mut extras: Vec<PathBuf> = WORKSPACE_FILES.iter().map(|f| root.join(f)).collect();
    for dir in WORKSPACE_DIRS {
        let mut files = files_in(&root.join(dir))?;
        files.sort();
        extras.extend(files);
    }
    for file in extras {
        append_file(&mut text, &mut printed, &file, root, "Folio")?;
    }

    // The standard library, which every Rust binary links, and on
    // Windows the MinGW-w64 runtime that the GNU target links.
    let _ = write!(text, "\n{RULE}\nThe Rust standard library\n");
    let sysroot = rust_sysroot()?;
    let notices = sysroot.join("share/doc/rust/COPYRIGHT-library.html");
    if notices.is_file() {
        append_file(&mut text, &mut printed, &notices, &sysroot, "Rust")?;
    } else {
        warn_missing(&mut text, &notices, STD_NOTICES);
    }
    if target.ends_with("-windows-gnu") {
        let _ = write!(text, "\n{RULE}\nThe MinGW-w64 runtime\n");
        let notices = Path::new(MINGW_NOTICES);
        if notices.is_file() {
            append_file(
                &mut text,
                &mut printed,
                notices,
                Path::new("/"),
                "MinGW-w64",
            )?;
        } else {
            warn_missing(&mut text, notices, MINGW_SOURCE);
        }
    }
    Ok(text)
}

/// Where the standard library's notices are published, for a toolchain
/// that does not ship them.
const STD_NOTICES: &str = "https://github.com/rust-lang/rust/blob/main/COPYRIGHT-library.html";

/// The copyright file of the MinGW-w64 runtime, as Debian and Ubuntu
/// install it with `mingw-w64`.
const MINGW_NOTICES: &str = "/usr/share/doc/mingw-w64-common/copyright";

/// Where the MinGW-w64 runtime's notices are published.
const MINGW_SOURCE: &str = "https://sourceforge.net/p/mingw-w64/mingw-w64/ci/master/tree/COPYING";

/// Notes in the text, and on standard error, that a notices file is not on
/// this machine.
fn warn_missing(text: &mut String, file: &Path, source: &str) {
    eprintln!(
        "warning: `{}` is missing, so the licences file names {source} instead of its text",
        file.display()
    );
    let _ = writeln!(
        text,
        "\nThe notices are not on the machine that built this file; they are at\n{source}"
    );
}

/// The sysroot of the toolchain that builds the binary.
fn rust_sysroot() -> Result<PathBuf, String> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc)
        .args(["--print", "sysroot"])
        .output()
        .map_err(|e| format!("cannot run `rustc --print sysroot`: {e}"))?;
    if !output.status.success() {
        return Err("`rustc --print sysroot` failed".into());
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&output.stdout).trim(),
    ))
}

/// The packages outside the workspace that `package`'s build links: those
/// that it reaches through normal dependencies, sorted by name and version.
fn linked_packages<'m>(metadata: &'m Value, package: &str) -> Result<Vec<&'m Value>, String> {
    let packages: BTreeMap<&str, &Value> = metadata["packages"]
        .as_array()
        .ok_or("`cargo metadata` lists no packages")?
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p)))
        .collect();
    let members: BTreeSet<&str> = metadata["workspace_members"]
        .as_array()
        .ok_or("`cargo metadata` lists no workspace members")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let nodes: BTreeMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .ok_or("`cargo metadata` has no dependency graph")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let start = packages
        .values()
        .find(|p| p["name"] == package && members.contains(p["id"].as_str().unwrap_or("")))
        .and_then(|p| p["id"].as_str())
        .ok_or_else(|| format!("the workspace has no `{package}`"))?;

    let mut seen = BTreeSet::from([start]);
    let mut queue = vec![start];
    while let Some(id) = queue.pop() {
        let Some(node) = nodes.get(id) else { continue };
        for dep in node["deps"].as_array().into_iter().flatten() {
            let normal = dep["dep_kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|k| k["kind"].is_null());
            if let Some(pkg) = dep["pkg"].as_str()
                && normal
                && seen.insert(pkg)
            {
                queue.push(pkg);
            }
        }
    }
    let mut linked: Vec<&Value> = seen
        .into_iter()
        .filter(|id| !members.contains(id))
        .filter_map(|id| packages.get(id).copied())
        .collect();
    linked.sort_by_key(|p| {
        (
            p["name"].as_str().unwrap_or("").to_owned(),
            p["version"]
                .as_str()
                .and_then(|v| semver::Version::parse(v).ok()),
        )
    });
    Ok(linked)
}

/// The licence and notice files at the root of a crate's directory, and in
/// a `LICENSES` directory there.
fn licence_files(dir: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let mut found = BTreeSet::new();
    for path in files_in(dir)? {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        if PREFIXES.iter().any(|p| name.starts_with(p)) {
            found.insert(path);
        }
    }
    let licences = dir.join("LICENSES");
    if licences.is_dir() {
        found.extend(files_in(&licences)?);
    }
    Ok(found)
}

/// The files directly in a directory.
fn files_in(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?;
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?
            .path();
        if path.is_file() {
            files.push(path);
        }
    }
    Ok(files)
}

/// Appends a file to the text, or, when the same text was printed
/// already, where it was. `owner` names whose file it is.
fn append_file(
    text: &mut String,
    printed: &mut BTreeMap<String, String>,
    file: &Path,
    base: &Path,
    owner: &str,
) -> Result<(), String> {
    let contents = fs::read(file).map_err(|e| format!("cannot read `{}`: {e}", file.display()))?;
    let contents = String::from_utf8_lossy(&contents).replace("\r\n", "\n");
    let contents = contents.trim_end();
    let shown = file
        .strip_prefix(base)
        .unwrap_or(file)
        .display()
        .to_string();
    let label = format!("{owner}: {shown}");
    match printed.get(contents) {
        Some(first) => {
            let _ = writeln!(
                text,
                "\n--- {shown} ---\n\nThe same text as {first}, above."
            );
        }
        None => {
            let _ = writeln!(text, "\n--- {shown} ---\n\n{contents}");
            printed.insert(contents.to_owned(), label);
        }
    }
    Ok(())
}

fn str_field<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("a package in `cargo metadata` has no `{key}`"))
}
