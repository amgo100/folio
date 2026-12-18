//! The addon loaded by Node, where `node` is on the path: builds the
//! `cdylib`, copies it to `folio.node` and runs `tests/smoke.mjs`, which
//! opens the acceptance lesson from memory, compiles every build and steps
//! through its deck. Skipped, with a note, where Node is missing.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The addon the test build made: the `cdylib` beside the test executable
/// (`target/<profile>/deps/`), where `cargo test` builds it without copying
/// it up to `target/<profile>/`, whose copy may be older.
pub(crate) fn addon() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let deps = exe.parent()?;
    let name = if cfg!(target_os = "windows") {
        "folio_node.dll"
    } else if cfg!(target_os = "macos") {
        "libfolio_node.dylib"
    } else {
        "libfolio_node.so"
    };
    let path = deps.join(name);
    path.exists().then_some(path)
}

#[test]
fn node_loads_the_addon() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the Node smoke test is skipped");
        return;
    }
    let Some(addon) = addon() else {
        eprintln!("the addon was not built beside the tests: the Node smoke test is skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/smoke.mjs");
    let output = Command::new("node")
        .arg(&script)
        .arg(&copy)
        .arg(crate::lesson_dir())
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Editing through the addon (`tests/edit.mjs`): a transaction is compiled
/// and undo restores the text.
#[test]
fn node_edits_a_source() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the Node editing test is skipped");
        return;
    }
    let Some(addon) = addon() else {
        eprintln!("the addon was not built beside the tests: the Node editing test is skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/edit.mjs");
    let output = Command::new("node")
        .arg(&script)
        .arg(&copy)
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A project in a store the host implements in JavaScript, saving and
/// autosave through it, and packages the host serves (`tests/store.mjs`).
#[test]
fn node_keeps_a_project_in_a_host_store() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the Node store test is skipped");
        return;
    }
    let Some(addon) = addon() else {
        eprintln!("the addon was not built beside the tests: the Node store test is skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/store.mjs");
    let output = Command::new("node")
        .arg(&script)
        .arg(&copy)
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
