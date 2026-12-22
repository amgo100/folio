//! Folio Studio's end-to-end tests (#159, SPEC §14.2), run by Node's test
//! runner with Playwright driving Electron (`studio/e2e`): typing, undo and
//! redo round trips against the source, input methods (Polish and Chinese
//! pinyin) and accessibility-tree snapshots. They need what Studio's smoke
//! test needs (`studio.rs`): the npm workspace with Electron's binary,
//! Studio built and on Linux a display or `xvfb-run`, and the addon built
//! beside these tests; without them they are skipped with a note.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn studio_passes_its_end_to_end_tests() {
    let root = repository();
    let skip = |why: &str| crate::skip_studio(why, "Studio's end-to-end tests are skipped");
    let Some(addon) = crate::node::addon() else {
        return skip("the addon was not built beside the tests");
    };
    if !root.join("studio/dist/main/main.js").exists() {
        return skip("Studio is not built (npm run check)");
    }
    if !root.join("node_modules/playwright-core").exists() {
        return skip("the npm workspace is not installed (npm ci)");
    }
    if Command::new("node").arg("--version").output().is_err() {
        return skip("node is not on the path");
    }
    let tests: Vec<PathBuf> = std::fs::read_dir(root.join("studio/e2e"))
        .expect("studio/e2e")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".test.mjs"))
        .collect();
    let mut command = if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() {
        if Command::new("xvfb-run").arg("--help").output().is_err() {
            return skip("there is no display and no xvfb-run");
        }
        let mut c = Command::new("xvfb-run");
        c.args(["-a", "node"]);
        c
    } else {
        Command::new("node")
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let _screen = crate::studio_screen();
    let output = command
        .current_dir(&root)
        // One file at a time: each starts its own Studio.
        .args([
            "--test",
            "--test-concurrency=1",
            "--test-reporter=tap",
            "--test-reporter-destination=stdout",
        ])
        .args(&tests)
        .env("FOLIO_NODE_ADDON", &copy)
        // The copy has no dictionaries beside it: the repository's
        // (D-1587-1).
        .env("FOLIO_DICTIONARIES", root.join("dictionaries"))
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("node runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "stdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // Everything the harness needs was found above, so a test skipped
    // inside is a failure to start it, not a missing tool.
    assert!(!stdout.contains("# skipped:"), "{stdout}");
    assert!(stdout.contains("# fail 0"), "{stdout}");
    assert!(stdout.contains("# skipped 0"), "{stdout}");
}
