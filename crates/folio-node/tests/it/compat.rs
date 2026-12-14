//! The versioned host API (#1385): the compiler-pin policy through the
//! host API, and, where `node` is on the path, `tests/compat.mjs` run with
//! `--exact` against the recorded surface `tests/api-surface.json`.

use std::path::Path;
use std::process::Command;

use folio_node::host::Host;
use folio_node::version;

/// A project pinned to another compiler builds with the addon's, and every
/// build carries one `compiler-pin` warning (D-1385-2).
#[test]
fn another_pin_builds_with_a_warning() {
    let mut host = crate::open_in_memory(&crate::lesson_dir());
    assert!(version::pin(host.world()).matches);
    assert!(version::pin_warning(host.world()).is_none());
    let pinned = |host: &Host| {
        let built = host
            .compile(Some("slides"), "pdf", None)
            .expect("it builds");
        assert!(built.output.is_some() && !built.has_errors);
        built.diagnostics.matches("\"compiler-pin\"").count()
    };
    assert_eq!(pinned(&host), 0);

    let manifest = std::fs::read_to_string(crate::lesson_dir().join("folio.toml"))
        .expect("the manifest reads");
    let pin = format!("compiler = \"{}\"", folio::VERSION);
    assert!(manifest.contains(&pin));
    host.set_manifest(&manifest.replace(&pin, "compiler = \"9.9.9\""))
        .expect("the manifest reads");
    let status = version::pin(host.world());
    assert_eq!(status.pinned, "9.9.9");
    assert!(!status.matches);
    assert_eq!(pinned(&host), 1);
    for built in host.compile_all().expect("it builds") {
        assert_eq!(built.diagnostics.matches("\"compiler-pin\"").count(), 1);
    }
}

#[test]
fn the_api_serves_its_own_version() {
    assert_eq!(version::compatible(version::API_VERSION), Some(true));
    assert_eq!(version::versions().compiler, folio::VERSION);
}

#[test]
fn the_addon_matches_its_recorded_surface() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the compatibility test is skipped");
        return;
    }
    let Some(addon) = crate::node::addon() else {
        eprintln!("the addon was not built beside the tests: the compatibility test is skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let output = Command::new("node")
        .arg(tests.join("compat.mjs"))
        .arg(&copy)
        .arg(tests.join("api-surface.json"))
        .arg("--exact")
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
