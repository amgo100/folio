//! Inspector forms and the insert menu (`folio_node::affordances`, #151):
//! a question's marks as a spinner, and the exam's entries in the menu,
//! as JSON, made by the `insertElement` and `setField` operations.

use folio_node::edit::Op;
use folio_node::host::Host;

const MAIN: &str = "#exam.question(marks: 2)[Why?]\n";

fn host() -> Host {
    let mut host = Host::new(
        "[components]\nexam = {}\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", MAIN).expect("a source");
    host
}

#[test]
fn a_questions_form() {
    let host = host();
    let form = host
        .inspector_form("pdf", None, "main.fol", 2, None, Some("pl"))
        .unwrap()
        .unwrap();
    let marks = &form["fields"][0];
    assert_eq!(marks["name"], "marks");
    assert_eq!(marks["label"], "Punkty");
    assert_eq!(marks["widget"]["kind"], "number");
    assert_eq!(marks["widget"]["spinner"], true);
    assert_eq!(marks["widget"]["min"], 0.0);
    assert_eq!(marks["widget"]["step"], 1.0);
    assert_eq!(marks["written"]["text"], "2");
    assert!(form["handles"].as_array().unwrap().is_empty());
    assert!(form["grid"].is_null());
}

/// A picture's own centre and baseline are fields of its form (#965).
#[test]
fn a_pictures_form_has_its_points() {
    let mut host = host();
    host.set_file(
        "a.svg",
        b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"40\"/>".to_vec(),
    )
    .unwrap();
    host.set_source(
        "main.fol",
        "#image(\"a.svg\", alt: \"A box.\", center: (35%, 50%))\n",
    )
    .unwrap();
    let form = host
        .inspector_form("pdf", None, "main.fol", 2, None, None)
        .unwrap()
        .unwrap();
    let field = |name: &str| {
        (form["fields"].as_array().unwrap().iter())
            .find(|f| f["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {form}"))
            .clone()
    };
    // Two boxes for the point written, and a box to write the other in.
    let center = field("center");
    assert_eq!(center["widget"]["kind"], "items");
    assert_eq!(center["widget"]["items"][0]["text"], "35%");
    assert_eq!(field("baseline")["widget"]["kind"], "source");
}

#[test]
fn the_menu_makes_insert_operations() {
    let host = host();
    let menu = host.insert_menu(None);
    let entry = menu
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "question-with-parts")
        .unwrap();
    assert_eq!(entry["label"], "Question with parts");
    assert_eq!(entry["element"], "question");
    assert_eq!(entry["kind"], "block");
    // The entry is an `insertElement` operation as JSON gives it.
    let op: Op = serde_json::from_value(serde_json::json!({
        "op": "insertElement",
        "at": MAIN.len(),
        "callee": entry["element"],
        "fields": entry["fields"],
        "body": entry["body"],
    }))
    .unwrap();
    assert!(matches!(op, Op::InsertElement { .. }));
    let figure = menu
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["element"] == "figure")
        .unwrap();
    assert_eq!(figure["entry"], serde_json::Value::Null);
    assert_eq!(figure["body"], "");
    assert_eq!(figure["shape"], "blocks");
}

/// `packages/panels/test/inspector-addon.mjs` on the addon built beside
/// the tests: on the acceptance exam, questions, an example and figures
/// inserted from the insert menu and edited through the inspector's
/// forms, without writing source, every build then clean (#151).
#[test]
fn the_panels_insert_and_edit_without_source() {
    panels_script("test/inspector-addon.mjs", "acceptance");
}

/// `packages/panels/test/insert-addon.mjs` on the addon built beside the
/// tests: on the acceptance lesson, step controls, a pause, speaker notes,
/// a live region, a deck section, a countdown and the inputs inserted from
/// the insert menu, each where it belongs and evaluating (#160).
#[test]
fn the_insert_menu_inserts_steps_notes_and_inputs() {
    panels_script("test/insert-addon.mjs", "lesson");
}

/// Runs a script of `packages/panels` on the addon and a corpus project.
fn panels_script(script: &str, corpus: &str) {
    use std::path::Path;
    use std::process::Command;
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the panels' addon test is skipped");
        return;
    }
    let Some(addon) = crate::node::addon() else {
        eprintln!("the addon was not built beside the tests: the panels' addon test is skipped");
        return;
    };
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/panels");
    // @folio/editor reads @folio/viewer's and @folio/client's compiled
    // modules, which `scripts/check.sh` builds (`npm run check`) first.
    if !package.join("../viewer/dist/index.js").exists()
        || !package.join("../client/dist/index.js").exists()
    {
        eprintln!(
            "packages/viewer or packages/client is not built: the panels' addon test is skipped"
        );
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(corpus);
    let output = Command::new("node")
        .arg("--disable-warning=ExperimentalWarning")
        .arg(script)
        .arg(&copy)
        .arg(&project)
        .current_dir(&package)
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
