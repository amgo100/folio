//! Editing on the page through `@folio/editor` on the addon (SPEC §12.4,
//! #146, #150): `packages/editor/test/addon.mjs` opens the acceptance exam
//! in a headless session, types, composes, undoes, and toggles strong text
//! by the shortcuts' operation, each laid out again by the addon.

use std::path::Path;
use std::process::Command;

#[test]
fn the_editor_edits_the_exam_on_the_addon() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the editor's addon test is skipped");
        return;
    }
    let Some(addon) = crate::node::addon() else {
        eprintln!("the addon was not built beside the tests: the editor's addon test is skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("node")
        .arg("--disable-warning=ExperimentalWarning")
        .arg("test/addon.mjs")
        .arg(&copy)
        .arg(root.join("tests/corpus/acceptance"))
        .current_dir(root.join("packages/editor"))
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Margin notes on the page (#150): `packages/editor/test/notes-addon.mjs`
/// adds a sidenote by a click in the margins corpus's margin column and
/// moves another by its handle, each undone.
#[test]
fn the_editor_adds_and_moves_margin_notes_on_the_addon() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the margin-notes addon test is skipped");
        return;
    }
    let Some(addon) = crate::node::addon() else {
        eprintln!(
            "the addon was not built beside the tests: the margin-notes addon test is skipped"
        );
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("node")
        .arg("--disable-warning=ExperimentalWarning")
        .arg("test/notes-addon.mjs")
        .arg(&copy)
        .arg(root.join("tests/corpus/margins"))
        .current_dir(root.join("packages/editor"))
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Tables on the page (#150): `packages/editor/test/tables-addon.mjs`
/// drags an edge between two of the tables corpus's columns, merges two
/// cells and adds a row, each undone.
#[test]
fn the_editor_resizes_columns_and_merges_cells_on_the_addon() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the tables addon test is skipped");
        return;
    }
    let Some(addon) = crate::node::addon() else {
        eprintln!("the addon was not built beside the tests: the tables addon test is skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("node")
        .arg("--disable-warning=ExperimentalWarning")
        .arg("test/tables-addon.mjs")
        .arg(&copy)
        .arg(root.join("tests/corpus/tables"))
        .current_dir(root.join("packages/editor"))
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
