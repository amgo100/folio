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
             [components]\n\"@school/house\" = {{ path = \"../house\" }}\n",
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
    assert_eq!(stderr(&output), "locked `@school/house` at version 1.0.0\n");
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
        "folio.lock already locks every package as it is\n"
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
