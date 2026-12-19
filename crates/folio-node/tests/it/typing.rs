//! The typing fast path in `@folio/editor` on the addon (SPEC §12.4,
//! #147): `packages/editor/test/typing.mjs` types into the acceptance exam
//! through `<folio-editor>` in Chromium and checks that every keystroke
//! took the fast path and was drawn. This build of the addon is not
//! optimised, so the time to the screen is measured on a release build
//! (`node test/typing.mjs <folio.node> tests/corpus/acceptance`), not here.

use std::path::Path;
use std::process::Command;

#[test]
fn typing_in_the_editor_takes_the_fast_path() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the editor's typing test is skipped");
        return;
    }
    let Some(addon) = crate::node::addon() else {
        eprintln!("the addon was not built beside the tests: the editor's typing test is skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("node")
        .arg("test/typing.mjs")
        .arg(&copy)
        .arg(root.join("tests/corpus/acceptance"))
        .arg("exam")
        .arg("--functional")
        .current_dir(root.join("packages/editor"))
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    eprintln!("{}", String::from_utf8_lossy(&output.stdout));
}
