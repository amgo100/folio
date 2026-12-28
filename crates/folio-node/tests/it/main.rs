//! The integration tests of `folio-node`: its host API without Node, and,
//! where `node` is on the path, the addon loaded by Node (`node` module).

mod affordances;
mod check;
mod choose;
mod compat;
mod docx_outline;
mod drag;
mod edit;
mod editor_rules;
mod float;
mod ghosts;
mod graphic;
mod host;
mod jobs;
mod language;
mod math;
mod mirror;
mod node;
mod notes;
mod page_edit;
mod pages;
mod paint;
mod portable;
mod present;
mod source_pane;
mod spelling;
mod step_edit;
mod store;
mod studio;
mod studio_e2e;
mod style_edit;
mod tables;
mod typing;

use std::path::{Path, PathBuf};

use folio_node::host::Host;

/// Notes that a test of Folio Studio is skipped, and why. Hosted CI has
/// everything the tests need, so there it is a failure: a job never passes
/// without running them.
pub(crate) fn skip_studio(why: &str, what: &str) {
    assert!(std::env::var_os("CI").is_none(), "{why}: {what}");
    eprintln!("{why}: {what}");
}

/// Held while a test shows Studio's windows on the system's own screen, as
/// on Windows and macOS: Chromium stops drawing a window that another one
/// covers, so two Studios at once stall each other. On Linux each test has
/// an `xvfb-run` display of its own.
pub(crate) fn studio_screen() -> Option<std::sync::MutexGuard<'static, ()>> {
    static SCREEN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    (!cfg!(target_os = "linux")).then(|| SCREEN.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The acceptance lesson of SPEC §15.
pub(crate) fn lesson_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/lesson")
}

/// Every file of a project directory, by its path in the project with `/`
/// between parts, in a stable order.
pub(crate) fn project_files(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("the corpus reads")
            .map(|e| e.expect("the corpus reads").path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).expect("inside the root");
                let rel: Vec<_> = rel.iter().map(|p| p.to_string_lossy()).collect();
                out.push((
                    rel.join("/"),
                    std::fs::read(&path).expect("the corpus reads"),
                ));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

/// A project opened from memory: its manifest and lockfile, its sources
/// as text and every other file as bytes. Nothing reads the disk after.
pub(crate) fn open_in_memory(root: &Path) -> Host {
    let files = project_files(root);
    let text = |name: &str| {
        files
            .iter()
            .find(|(p, _)| p == name)
            .map(|(_, b)| String::from_utf8(b.clone()).expect("UTF-8"))
    };
    let manifest = text("folio.toml").expect("a manifest");
    let lockfile = text("folio.lock");
    let mut host = Host::new(&manifest, lockfile.as_deref()).expect("the manifest reads");
    for (path, bytes) in files {
        if path == "folio.toml" || path == "folio.lock" {
            continue;
        }
        if path.ends_with(".fol") || path.ends_with(".fsty") {
            let text = String::from_utf8(bytes).expect("UTF-8");
            host.set_source(&path, &text).expect("a source path");
        } else {
            host.set_file(&path, bytes).expect("a file path");
        }
    }
    host
}
