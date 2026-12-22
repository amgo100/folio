//! Folio Studio's smoke test (#145, #140): Electron opens the acceptance
//! exam through the addon in the shell's core process and draws page 1,
//! with the shell's security settings checked in the running window
//! (`studio/src/main/smoke.ts`). It needs the npm workspace installed with
//! Electron's binary (`scripts/check.sh` installs both), Studio built
//! (`npm run check` builds it), and on Linux a display or `xvfb-run`;
//! without them it is skipped with a note.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Electron binary the workspace installed, as `require("electron")`
/// gives it.
fn electron(root: &Path) -> Option<PathBuf> {
    let output = Command::new("node")
        .current_dir(root)
        .args(["-e", "process.stdout.write(require('electron'))"])
        .output()
        .ok()?;
    let path = PathBuf::from(String::from_utf8(output.stdout).ok()?);
    (output.status.success() && path.exists()).then_some(path)
}

#[test]
fn studio_opens_the_acceptance_exam() {
    let root = repository();
    let skip = |why: &str| crate::skip_studio(why, "Studio's smoke test is skipped");
    let Some(addon) = crate::node::addon() else {
        return skip("the addon was not built beside the tests");
    };
    let Some(electron) = electron(&root) else {
        return skip("Electron is not installed (node node_modules/electron/install.js)");
    };
    let smoke = root.join("studio/dist/main/smoke.js");
    if !smoke.exists() {
        return skip("Studio is not built (npm run check)");
    }
    let mut command = if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() {
        if Command::new("xvfb-run").arg("--help").output().is_err() {
            return skip("there is no display and no xvfb-run");
        }
        let mut c = Command::new("xvfb-run");
        c.arg("-a").arg(&electron);
        c
    } else {
        Command::new(&electron)
    };
    // Chromium refuses its sandbox to root, as in a container.
    #[cfg(unix)]
    if Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|o| o.stdout.starts_with(b"0\n"))
    {
        command.arg("--no-sandbox");
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let _screen = crate::studio_screen();
    let output = command
        .arg(&smoke)
        .arg(root.join("tests/corpus/acceptance"))
        .arg("exam")
        .env("FOLIO_NODE_ADDON", &copy)
        // The copy has no dictionaries beside it: the repository's
        // (D-1587-1).
        .env("FOLIO_DICTIONARIES", root.join("dictionaries"))
        // Electron refuses some of Node's options.
        .env_remove("NODE_OPTIONS")
        .env_remove("ELECTRON_RUN_AS_NODE")
        .output()
        .expect("Electron runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("{stdout}");
    assert!(
        output.status.success(),
        "stdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("\"failures\": []"), "{stdout}");
}
