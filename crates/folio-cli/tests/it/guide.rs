//! The user guide's examples (`docs/guide`): every example project of the
//! pages this test covers builds with the `folio` binary without errors or
//! warnings, to PDF, PowerPoint or Word, and passes the leak check, every page
//! links its examples, the source a page quotes is taken from them, and the
//! getting-started project is what `folio new exam` creates.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The pages this test covers, each with the folder of its examples under
/// `docs/guide/examples` (named after the page).
const PAGES: &[&str] = &[
    "getting-started",
    "markup",
    "variants",
    "exam",
    "physics",
    "slides",
];

/// The pages the index links to besides [`PAGES`].
const OTHER_PAGES: &[&str] = &["stylesheets", "cli", "studio", "reporting"];

/// The guide's directory.
fn guide() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide")
}

/// Runs `folio` in a directory, as a reader who built it from source does:
/// every example pins the running version
/// ([`every_example_pins_the_running_compiler`]).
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

/// Whether a path is a build's output folder, which a reader who builds an
/// example where it is gets, and which is no part of the example.
fn is_output(path: &Path) -> bool {
    path.is_dir() && path.file_name().is_some_and(|name| name == "out")
}

/// Copies a directory and everything in it but its output folder.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if is_output(&entry.path()) {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The files under a directory but its output folder, sorted, as paths
/// relative to it.
fn files(dir: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if is_output(&path) {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.push(path.strip_prefix(root).unwrap().to_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// The example projects of a page: the directories under its examples
/// folder that hold a `folio.toml`, by name.
fn projects(page: &str) -> Vec<String> {
    let dir = guide().join("examples").join(page);
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("folio.toml").is_file())
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn every_example_builds_without_errors_or_warnings() {
    let mut built = 0;
    for page in PAGES {
        let names = projects(page);
        assert!(!names.is_empty(), "the page `{page}` has no examples");
        for name in names {
            let example = format!("{page}/{name}");
            let dir = tempfile::tempdir().unwrap();
            copy_dir(&guide().join("examples").join(page).join(&name), dir.path());

            let output = folio(dir.path(), &["build"]);
            let text = stderr(&output);
            assert!(output.status.success(), "{example}:\n{text}");
            let unexpected: Vec<&str> = text
                .lines()
                .filter(|l| l.starts_with("warning") || l.starts_with("error"))
                .collect();
            assert!(unexpected.is_empty(), "{example}:\n{text}");
            let written: Vec<&str> = text
                .lines()
                .filter_map(|l| l.strip_prefix("wrote "))
                .collect();
            assert!(!written.is_empty(), "{example} wrote nothing:\n{text}");
            for path in written {
                let bytes = fs::read(dir.path().join(path)).unwrap();
                // A PDF, or a PowerPoint deck or Word document: a ZIP
                // package.
                let magic: &[u8] = match path.rsplit_once('.') {
                    Some((_, "pptx" | "docx")) => b"PK",
                    _ => b"%PDF-",
                };
                assert!(bytes.starts_with(magic), "{example}: {path}");
            }

            let output = folio(dir.path(), &["check", "--leaks"]);
            assert!(output.status.success(), "{example}:\n{}", stderr(&output));
            built += 1;
        }
    }
    assert!(built >= PAGES.len());
}

/// The links of a Markdown page: the targets of `](target)`.
fn links(text: &str) -> Vec<&str> {
    text.split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .map(|target| target.split('#').next().unwrap_or(target))
        .collect()
}

#[test]
fn every_page_links_its_examples_and_they_exist() {
    for page in PAGES {
        let path = guide().join(format!("{page}.md"));
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{page}.md: {e}"));
        let linked: BTreeSet<&str> = links(&text)
            .into_iter()
            .filter(|t| t.starts_with("examples/"))
            .collect();
        for target in &linked {
            let target = target.trim_end_matches('/');
            assert!(
                guide().join(target).exists(),
                "{page}.md links to {target}, which does not exist"
            );
        }
        for name in projects(page) {
            let project = format!("examples/{page}/{name}");
            assert!(
                linked
                    .iter()
                    .any(|t| t.trim_end_matches('/') == project
                        || t.starts_with(&format!("{project}/"))),
                "{page}.md does not link its example {project}"
            );
        }
    }
}

#[test]
fn the_index_links_every_page() {
    let text = fs::read_to_string(guide().join("README.md")).unwrap();
    let linked = links(&text);
    for page in PAGES.iter().chain(OTHER_PAGES) {
        let target = format!("{page}.md");
        assert!(
            linked.contains(&target.as_str()),
            "README.md does not link {target}"
        );
    }
}

/// The text of every file of a page's examples, one line per entry, trimmed.
fn example_lines(page: &str) -> BTreeSet<String> {
    let dir = guide().join("examples").join(page);
    let mut lines = BTreeSet::new();
    for file in files(&dir) {
        if let Ok(text) = fs::read_to_string(dir.join(&file)) {
            lines.extend(text.lines().map(|l| l.trim().to_owned()));
        }
    }
    lines
}

/// The languages of the code blocks whose source must come from the page's
/// examples. Blocks of other languages (`text`, `sh`) show what a teacher
/// types at the terminal or sees there.
const SOURCE_LANGUAGES: &[&str] = &["fol", "fsty", "toml"];

#[test]
fn quoted_source_comes_from_the_examples() {
    for page in PAGES {
        let text = fs::read_to_string(guide().join(format!("{page}.md"))).unwrap();
        let known = example_lines(page);
        // The open code block: its fence's number of backticks and its
        // language. A block closes at a line of at least as many backticks
        // and nothing else, so a block can quote a shorter fence.
        let mut block: Option<(usize, &str)> = None;
        for (number, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            let ticks = trimmed.len() - trimmed.trim_start_matches('`').len();
            if ticks >= 3 {
                let rest = trimmed[ticks..].trim();
                match block {
                    None => {
                        block = Some((ticks, rest));
                        continue;
                    }
                    Some((open, _)) if ticks >= open && rest.is_empty() => {
                        block = None;
                        continue;
                    }
                    Some(_) => {}
                }
            }
            let Some((_, lang)) = block else { continue };
            let quoted = line.trim();
            // `…` stands for lines a quotation leaves out.
            if !SOURCE_LANGUAGES.contains(&lang) || quoted.is_empty() || quoted == "…" {
                continue;
            }
            assert!(
                known.contains(quoted),
                "{page}.md:{}: `{quoted}` is in no file of examples/{page}",
                number + 1
            );
        }
        assert!(block.is_none(), "{page}.md has an unclosed code block");
    }
}

#[test]
fn the_getting_started_project_is_the_exam_template() {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(["new", "exam", "made"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let made = dir.path().join("made");
    let example = guide().join("examples/getting-started/forces");
    assert_eq!(files(&made), files(&example));
    // The template and the example both pin the running compiler, so the
    // files are the same byte for byte.
    for file in files(&made) {
        let made = fs::read_to_string(made.join(&file)).unwrap();
        let example = fs::read_to_string(example.join(&file)).unwrap();
        assert_eq!(made, example, "{}", file.display());
    }
}

/// Every example project pins the version of the workspace, which a build
/// from source reports, so a reader's `folio build` runs it without a
/// version to install; the pins follow the version when it changes.
#[test]
fn every_example_pins_the_running_compiler() {
    let pin = format!("compiler = \"{}\"", env!("CARGO_PKG_VERSION"));
    let examples = guide().join("examples");
    let manifests: Vec<PathBuf> = files(&examples)
        .into_iter()
        .filter(|f| f.file_name().is_some_and(|n| n == "folio.toml"))
        .collect();
    assert!(!manifests.is_empty());
    for file in manifests {
        let text = fs::read_to_string(examples.join(&file)).unwrap();
        assert!(
            text.lines().any(|l| l.trim() == pin),
            "examples/{} does not pin `{pin}`",
            file.display()
        );
    }
}

/// Releases are paused (decision D-75-6): Getting started and the README
/// install Folio by building it from source, and send no reader to a
/// release download.
#[test]
fn install_builds_from_source() {
    let readme = guide().join("../../README.md");
    for path in [guide().join("getting-started.md"), readme] {
        let text = fs::read_to_string(&path).unwrap();
        let name = path.display();
        assert!(
            text.contains("cargo build --release --locked --bin folio"),
            "{name} does not give the build command"
        );
        assert!(
            !text.contains("/releases"),
            "{name} links to a release download"
        );
    }
}
