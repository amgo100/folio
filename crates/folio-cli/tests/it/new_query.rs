//! `folio new` and `folio query` (SPEC §12.1): a project made from a
//! template builds without errors or warnings, and a query prints its
//! elements with their fields and resolved numbers as JSON
//! (`docs/query-json.md`).

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

/// Runs `folio` in a directory.
fn folio(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(args)
        .current_dir(dir)
        .env_remove("FOLIO_CACHE_DIR")
        .env_remove("FOLIO_DISPATCHED_BY")
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The JSON document `folio query` printed.
fn document(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stdout)))
}

#[test]
fn new_exam_builds() {
    let dir = tempfile::tempdir().unwrap();
    let output = folio(dir.path(), &["new", "exam"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("folio build --root exam"),
        "{}",
        stderr(&output)
    );
    let project = dir.path().join("exam");
    let manifest = fs::read_to_string(project.join("folio.toml")).unwrap();
    assert!(
        manifest.contains(&format!("compiler = \"{}\"", folio::VERSION)),
        "{manifest}"
    );
    assert!(project.join("main.fol").is_file());
    assert!(project.join("styles/exam.fsty").is_file());
    // Bundled fonts and first-party components need no lockfile.
    assert!(!project.join("folio.lock").exists());

    let output = folio(&project, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!stderr(&output).contains("warning"), "{}", stderr(&output));
    assert!(project.join("out/main-exam.pdf").is_file());
    assert!(project.join("out/main-markscheme.pdf").is_file());
}

#[test]
fn new_notes_builds() {
    let dir = tempfile::tempdir().unwrap();
    let output = folio(dir.path(), &["new", "notes", "waves"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let project = dir.path().join("waves");
    let output = folio(&project, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!stderr(&output).contains("warning"), "{}", stderr(&output));
    assert!(project.join("out/main-notes.pdf").is_file());
}

#[test]
fn new_slides_builds() {
    let dir = tempfile::tempdir().unwrap();
    let output = folio(dir.path(), &["new", "slides", "lesson"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let project = dir.path().join("lesson");
    let output = folio(&project, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!stderr(&output).contains("warning"), "{}", stderr(&output));
    let pdf = fs::read(project.join("out/main-slides.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    let pptx = fs::read(project.join("out/main-slides.pptx")).unwrap();
    assert!(pptx.starts_with(b"PK"));
    // The handout (`presentation: handout`), in PDF and Word, and the leak
    // check, which keeps the speaker notes out of it.
    let pdf = fs::read(project.join("out/main-handout.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    let docx = fs::read(project.join("out/main-handout.docx")).unwrap();
    assert!(docx.starts_with(b"PK"));
    let output = folio(&project, &["check", "--leaks"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn new_refuses_what_it_cannot_make() {
    let dir = tempfile::tempdir().unwrap();
    let output = folio(dir.path(), &["new", "poster"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("no template `poster`")
            && stderr(&output).contains("`notes`, `slides` and `exam`"),
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

    // Into a directory that holds other files, but never over a project.
    fs::write(dir.path().join("plan.txt"), "mine").unwrap();
    let output = folio(dir.path(), &["new", "notes", "."]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(dir.path().join("plan.txt")).unwrap(),
        "mine"
    );
    let manifest = fs::read_to_string(dir.path().join("folio.toml")).unwrap();
    let output = folio(dir.path(), &["new", "exam", "."]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("`folio.toml`"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("folio.toml")).unwrap(),
        manifest
    );
    assert!(!dir.path().join("styles/exam.fsty").exists());
}

/// A package with a template (#1562): its manifest, its element and the
/// template's files.
fn house_package(root: &Path) {
    let write = |path: &str, text: &str| {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    write(
        "folio-package.toml",
        "[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
         folio-component = \"1\"\nedition = \"2027\"\n\n\
         [templates.house-notes]\nwhat = \"notes in the school's style\"\n\
         dir = \"templates/notes\"\n",
    );
    write(
        "lib.fol",
        "#element callout() {\n  kind: block\n  body: blocks\n}\n",
    );
    write(
        "templates/notes/folio.toml",
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"{compiler}\"\n\
         lang = \"en\"\n\n[components]\n\"@school/house\" = { path = \"{package}\" }\n\n\
         [variants.notes]\ntargets = [\"pdf\"]\n",
    );
    write(
        "templates/notes/main.fol",
        "= Waves\n\n#callout[A wave carries energy.]\n",
    );
}

#[test]
fn new_offers_a_package_s_templates() {
    let dir = tempfile::tempdir().unwrap();
    house_package(&dir.path().join("packages/house"));
    let output = folio(
        dir.path(),
        &[
            "new",
            "--package",
            "packages/house",
            "house-notes",
            "lessons/waves",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("folio components update --root lessons/waves"),
        "{}",
        stderr(&output)
    );
    let project = dir.path().join("lessons/waves");
    let manifest = fs::read_to_string(project.join("folio.toml")).unwrap();
    assert!(
        manifest.contains("\"@school/house\" = { path = \"../../packages/house\" }")
            && manifest.contains(&format!("compiler = \"{}\"", folio::VERSION)),
        "{manifest}"
    );
    let output = folio(&project, &["components", "update"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = folio(&project, &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(project.join("out/main-notes.pdf").is_file());

    // Without `--package` the template is not offered, and a hint says how.
    let output = folio(dir.path(), &["new", "house-notes"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--package"), "{}", stderr(&output));
    // A package whose template cannot be made writes nothing.
    fs::write(
        dir.path().join("packages/house/templates/notes/folio.toml"),
        "[project]\nentry = \"main.fol\"\n",
    )
    .unwrap();
    let output = folio(
        dir.path(),
        &["new", "--package", "packages/house", "house-notes", "other"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("does not pin the compiler")
            && stderr(&output).contains("does not declare the package"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("other").exists());
}

#[test]
fn queries_questions_with_their_fields_and_numbers() {
    let dir = tempfile::tempdir().unwrap();
    assert!(folio(dir.path(), &["new", "exam"]).status.success());
    let project = dir.path().join("exam");

    let output = folio(&project, &["query", "question"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    let document = document(&output);
    assert_eq!(document["version"], 1);
    assert_eq!(document["query"], "question");
    let builds = document["builds"].as_array().unwrap();
    // Each variant once, the exam's and the mark scheme's numbers alike.
    let variants: Vec<_> = builds
        .iter()
        .map(|b| b["variant"].as_str().unwrap())
        .collect();
    assert_eq!(variants, ["exam", "markscheme"]);
    for build in builds {
        assert_eq!(build["status"], "queried");
        assert_eq!(build["target"], "pdf");
        let elements = build["elements"].as_array().unwrap();
        let numbers: Vec<_> = elements
            .iter()
            .map(|e| e["number"].as_str().unwrap())
            .collect();
        assert_eq!(numbers, ["1", "2"]);
        assert_eq!(elements[0]["element"], "exam.question");
        assert_eq!(elements[0]["counter"], "exam.question");
        assert_eq!(elements[1]["values"], serde_json::json!([2]));
        assert_eq!(elements[1]["fields"]["marks"], 1);
        assert_eq!(elements[0]["location"]["path"], "main.fol");
        assert!(
            elements[1]["text"]
                .as_str()
                .unwrap()
                .starts_with("State Newton's third law of motion."),
            "{}",
            elements[1]["text"]
        );
    }

    // What only the mark scheme shows, in one variant.
    let output = folio(&project, &["query", "mark", "--variant", "markscheme"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let document = self::document(&output);
    let builds = document["builds"].as_array().unwrap();
    assert_eq!(builds.len(), 1);
    let codes: Vec<_> = builds[0]["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["fields"]["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["M1", "A1", "M1", "A1", "B1"]);
    let output = folio(&project, &["query", "mark", "--variant", "exam"]);
    let document = self::document(&output);
    assert_eq!(document["builds"][0]["elements"], serde_json::json!([]));
}

#[test]
fn query_reports_problems() {
    let dir = tempfile::tempdir().unwrap();
    assert!(folio(dir.path(), &["new", "exam"]).status.success());
    let project = dir.path().join("exam");

    // A selector that is not one is an error of the command line.
    let output = folio(&project, &["query", "question[marks=1+1]"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
    let output = folio(&project, &["query", "question[marks=2s]"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("`2s` is not a literal"),
        "{}",
        stderr(&output)
    );
    let output = folio(&project, &["query", "nothing"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("no element `nothing`"),
        "{}",
        stderr(&output)
    );

    // An error in the document: the elements still found, the diagnostic
    // in the build's entry and on standard error, and status 1.
    let main = project.join("main.fol");
    let text = fs::read_to_string(&main).unwrap();
    fs::write(&main, format!("{text}\n#undefined-thing\n")).unwrap();
    let output = folio(&project, &["query", "question", "--variant", "exam"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("undefined-thing"),
        "{}",
        stderr(&output)
    );
    let found = document(&output);
    let build = &found["builds"][0];
    assert_eq!(build["status"], "queried");
    assert_eq!(build["elements"].as_array().unwrap().len(), 2);
    assert_eq!(build["diagnostics"][0]["severity"], "error");

    // With `--diagnostics json`, only the document says so.
    let output = folio(
        &project,
        &[
            "query",
            "question",
            "--variant",
            "exam",
            "--diagnostics",
            "json",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr(&output), "");
    assert_eq!(
        document(&output)["builds"][0]["diagnostics"][0]["severity"],
        "error"
    );
}

/// Elements the project declares with `#element` are queried as those of
/// components are: the selector is read once the project's files are.
#[test]
fn queries_elements_the_project_declares() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("folio.toml"),
        format!(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"{}\"\n",
            folio::VERSION
        ),
    )
    .unwrap();
    fs::write(
        dir.path().join("main.fol"),
        "#element tip() {\n  kind: block\n}\n\n= Units\n\n#tip[Check the units.]\n\n#tip[Then the signs.]\n",
    )
    .unwrap();
    let output = folio(dir.path(), &["query", "tip"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let found = document(&output);
    let texts: Vec<_> = found["builds"][0]["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(texts, ["Check the units.", "Then the signs."]);
}

/// A name that does not resolve because the project's components could
/// not be hosted is the project's error, which is shown, not the query's.
#[test]
fn an_unknown_name_shows_why_the_project_has_none() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("folio.toml"),
        format!(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"{}\"\n\n\
             [components]\nchem = {{ version = \"1.0\" }}\n",
            folio::VERSION
        ),
    )
    .unwrap();
    fs::write(dir.path().join("main.fol"), "= Reactions\n").unwrap();
    let output = folio(dir.path(), &["query", "reaction"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("component `chem` cannot be loaded"),
        "{}",
        stderr(&output)
    );
    let found = document(&output);
    assert_eq!(found["diagnostics"][0]["severity"], "error");
    assert_eq!(found["builds"], serde_json::json!([]));
}

#[test]
fn query_writes_values_in_source_form() {
    // `docs/query-json.md`: a value JSON has no type for is a string of its
    // source form, so whole numbers keep no decimal point (#601).
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("folio.toml"),
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("main.fol"),
        "#grid(column-tracks: (2fr, 1fr, 1.5fr), width: 60%)[\n  A\n\n  B\n]\n",
    )
    .unwrap();
    let output = folio(dir.path(), &["query", "grid"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let found = document(&output);
    let fields = &found["builds"][0]["elements"][0]["fields"];
    assert_eq!(fields["width"], "60%", "{fields:#}");
    assert_eq!(
        fields["column-tracks"],
        serde_json::json!(["2fr", "1fr", "1.5fr"]),
        "{fields:#}"
    );
}
