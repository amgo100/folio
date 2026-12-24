//! `folio components update` (SPEC §3.6, §4.1): locks the packages a
//! project declares in `folio.lock`, and a build fails when a locked
//! package changes until it is locked again.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn folio(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(args)
        .current_dir(dir)
        .env_remove("FOLIO_CACHE_DIR")
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A project beside a package outside it.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("notes");
    write(
        &root,
        "folio.toml",
        &format!(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"{}\"\n\n\
             [components]\nexam = {{}}\nplot = {{}}\n\"@school/house\" = {{ path = \"../house\" }}\n",
            folio::VERSION
        ),
    );
    write(&root, "main.fol", "#callout[Text.]\n");
    let house = dir.path().join("house");
    write(
        &house,
        "folio-package.toml",
        "[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\nfolio-component = \"1\"\n\
         edition = \"2027\"\n",
    );
    write(
        &house,
        "lib.fol",
        "#element callout() {\n  kind: block\n}\n",
    );
    dir
}

#[test]
fn update_locks_packages_and_an_edit_fails_until_locked_again() {
    let dir = project();
    let root = dir.path().join("notes");

    // Not locked: a warning, and an error in CI.
    let output = folio(&root, &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("warning[package-pin]"),
        "{}",
        stderr(&output)
    );
    let output = folio(&root, &["check", "--ci"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));

    let output = folio(&root, &["components", "update"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).starts_with("locked `@school/house` at version 1.0.0\nbound "),
        "{}",
        stderr(&output)
    );
    let lock = fs::read_to_string(root.join("folio.lock")).unwrap();
    assert!(lock.starts_with(
        "version = 1\n\n[[component]]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
         hash = \"sha256:"
    ));
    let output = folio(&root, &["check", "--ci"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = folio(&root, &["components", "update"]);
    assert_eq!(
        stderr(&output),
        "folio.lock already locks every package and name as it is\n"
    );

    // An edit of the package fails the build until it is locked again.
    write(
        &dir.path().join("house"),
        "lib.fol",
        "#element callout() {\n  kind: block\n}\n// More.\n",
    );
    let output = folio(&root, &["build"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output)
            .contains("the files of package `@school/house` changed since it was locked"),
        "{}",
        stderr(&output)
    );
    let output = folio(&root, &["components", "update"]);
    assert_eq!(
        stderr(&output),
        "locked `@school/house` again, at version 1.0.0: its files changed\n"
    );
    let output = folio(&root, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn update_writes_nothing_when_a_package_has_errors() {
    let dir = project();
    let root = dir.path().join("notes");
    write(
        &dir.path().join("house"),
        "folio-package.toml",
        "[package]\nname = 1\n",
    );
    let output = folio(&root, &["components", "update"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("nothing was locked; folio.lock was not changed"),
        "{}",
        stderr(&output)
    );
    assert!(!root.join("folio.lock").exists());
}

/// Once the project declares a package, update binds the unqualified names
/// of the components in use; a clash after an upgrade keeps the binding
/// with a warning, and `--bind` rebinds a name (SPEC §3.6).
#[test]
fn update_binds_names_and_bind_rebinds_them() {
    let dir = project();
    let root = dir.path().join("notes");
    let output = folio(&root, &["components", "update"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let lock = fs::read_to_string(root.join("folio.lock")).unwrap();
    assert!(lock.contains("\n[bindings.elements]\n"), "{lock}");
    assert!(lock.contains("\"callout\" = \"@school/house\"\n"), "{lock}");
    assert!(lock.contains("\"question\" = \"exam\"\n"), "{lock}");

    // The package adds `question`: the binding stays, with a warning.
    write(
        &dir.path().join("house"),
        "lib.fol",
        "#element callout() {\n  kind: block\n}\n#element question() {\n  kind: block\n}\n",
    );
    let output = folio(&root, &["components", "update"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = folio(&root, &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("warning[binding-clash]"),
        "{}",
        stderr(&output)
    );
    let output = folio(
        &root,
        &["components", "update", "--bind", "question=@school/house"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("bound `question` to `@school/house` (it was bound to `exam`)"),
        "{}",
        stderr(&output)
    );
    let lock = fs::read_to_string(root.join("folio.lock")).unwrap();
    assert!(
        lock.contains("\"question\" = \"@school/house\"\n"),
        "{lock}"
    );
    let output = folio(
        &root,
        &["components", "update", "--bind", "question=project"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the project uses no first-party component or package `project`"),
        "{}",
        stderr(&output)
    );
    let output = folio(&root, &["components", "update", "--bind", "question=plot"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("component `plot` has no element or property `question`"),
        "{}",
        stderr(&output)
    );
}

/// `folio components` lists the first-party components and the packages,
/// as text or as the JSON document of `docs/components-json.md`.
#[test]
fn components_are_listed() {
    let dir = project();
    let root = dir.path().join("notes");
    let output = folio(&root, &["components"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        text.contains(&format!(
            "exam {}: first-party; interface 1; namespace exam; targets pdf, docx, pptx, live; strict\n",
            folio::VERSION
        )),
        "{text}"
    );
    assert!(
        text.contains(
            "@school/house 1.0.0: package; interface 1; namespace house; targets pdf, docx, pptx, \
             live; local; path ../house; not locked"
        ),
        "{text}"
    );

    let output = folio(&root, &["components", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    let document: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document["version"], 2);
    let components = document["components"].as_array().unwrap();
    let house = components
        .iter()
        .find(|c| c["name"] == "@school/house")
        .unwrap();
    assert_eq!(house["kind"], "package");
    assert_eq!(house["namespace"], "house");
    assert_eq!(house["path"], "../house");
    assert_eq!(house["locked"], serde_json::Value::Null);
    assert_eq!(house["elements"], 1);
    let exam = components.iter().find(|c| c["name"] == "exam").unwrap();
    assert_eq!(exam["kind"], "first-party");
    assert_eq!(exam["declared"], true);
    // A package, the exam maps to every target (D-1588-1).
    assert_eq!(
        exam["targets"],
        serde_json::json!(["pdf", "docx", "pptx", "live"])
    );

    // Locked, and with the exam no longer declared.
    folio(&root, &["components", "update"]);
    let manifest = fs::read_to_string(root.join("folio.toml")).unwrap();
    fs::write(root.join("folio.toml"), manifest.replace("exam = {}\n", "")).unwrap();
    let output = folio(&root, &["components", "--json"]);
    let document: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let components = document["components"].as_array().unwrap();
    let exam = components.iter().find(|c| c["name"] == "exam").unwrap();
    assert_eq!(exam["declared"], false);
    let house = components
        .iter()
        .find(|c| c["name"] == "@school/house")
        .unwrap();
    assert_eq!(house["locked"]["version"], "1.0.0");
    assert_eq!(house["locked"]["current"], true);

    // Changed since: the lock is not current.
    write(
        &dir.path().join("house"),
        "lib.fol",
        "#element callout() {\n  kind: block\n}\n// More.\n",
    );
    let output = folio(&root, &["components"]);
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        text.contains("locked at 1.0.0, but changed since"),
        "{text}"
    );
}

/// A declared component the compiler cannot host is reported, and the
/// command fails.
#[test]
fn an_unhosted_component_is_reported() {
    let dir = project();
    let root = dir.path().join("notes");
    let manifest = fs::read_to_string(root.join("folio.toml")).unwrap();
    fs::write(
        root.join("folio.toml"),
        manifest.replace(
            "[components]\n",
            "[components]\ncircuits = { version = \"1.0\" }\n",
        ),
    )
    .unwrap();
    let output = folio(&root, &["components", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let document: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let messages: Vec<&str> = document["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["message"].as_str())
        .collect();
    assert!(
        messages.contains(&"component `circuits` cannot be loaded"),
        "{messages:?}"
    );
}

/// A package with errors is left out, its errors are in the document, and
/// the command fails.
#[test]
fn a_package_with_errors_is_not_listed() {
    let dir = project();
    let root = dir.path().join("notes");
    write(
        &dir.path().join("house"),
        "folio-package.toml",
        "[package]\nname = 1\n",
    );
    let output = folio(&root, &["components", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let document: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        !document["components"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "package")
    );
    assert!(!document["diagnostics"].as_array().unwrap().is_empty());
}

/// #2048: an error in a package's stylesheet names its file, line and
/// column, with the excerpt. `folio fmt` formats the project's files, not
/// those of a package outside it.
#[test]
fn a_packages_stylesheet_is_shown_and_not_formatted() {
    let dir = project();
    let root = dir.path().join("notes");
    let house = dir.path().join("house");
    let manifest = fs::read_to_string(house.join("folio-package.toml")).unwrap();
    write(
        &house,
        "folio-package.toml",
        &format!("{manifest}style = [\"a.fsty\"]\n"),
    );
    let sheet = "callout {   colr: red; }\n";
    write(&house, "a.fsty", sheet);
    let output = folio(&root, &["check"]);
    let text = stderr(&output);
    assert!(
        text.contains("@school/house/a.fsty:1:13") && text.contains("callout {   colr: red; }"),
        "{text}"
    );
    write(&root, "main.fol", "#callout[Text.]   \n");
    let output = folio(&root, &["fmt"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(house.join("a.fsty")).unwrap(), sheet);
    assert_eq!(
        fs::read_to_string(root.join("main.fol")).unwrap(),
        "#callout[Text.]\n"
    );
}
