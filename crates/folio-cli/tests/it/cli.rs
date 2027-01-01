//! The command line (SPEC §12.1): `folio build` compiles the test corpus to
//! the outputs the determinism check recorded, prints diagnostics with
//! source excerpts, exits with an error when a build has errors, and
//! rejects what is not supported yet; `folio check` reports the same
//! diagnostics and writes nothing; `folio fmt` formats a project's sources
//! without changing what they mean.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest, Sha256};

/// The corpus directory.
fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus")
}

/// Copies a directory and everything in it.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Runs `folio` in a directory.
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

/// A project in a temporary directory, from the files given.
fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

const MANIFEST: &str =
    "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n";

/// The digests the determinism check recorded, in the format of
/// `sha256sum`, project after project. Every corpus project has a file of
/// them, which names outputs of that project only, so none goes unchecked.
fn recorded_digests() -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../folio/tests/determinism/digests");
    let mut projects: Vec<String> = fs::read_dir(corpus())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("folio.toml").exists())
        .map(|p| p.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    projects.sort();
    let mut files: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    let expected: Vec<String> = projects.iter().map(|p| format!("{p}.txt")).collect();
    assert_eq!(files, expected, "a digest file for each corpus project");
    let mut digests = String::new();
    for project in &projects {
        let text = fs::read_to_string(dir.join(format!("{project}.txt"))).unwrap();
        assert!(!text.is_empty(), "{project}.txt records no output");
        for line in text.lines() {
            let (_, name) = line.split_once("  ").unwrap();
            let (of, _) = name.split_once(['-', '.']).unwrap();
            assert_eq!(of, project, "{project}.txt names {name}");
        }
        digests.push_str(&text);
    }
    digests
}

/// The documents `folio build` wrote in a project's `out`, as
/// `out/{name}`.
fn documents(root: &Path) -> BTreeSet<String> {
    fs::read_dir(root.join("out"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| {
            let extension = Path::new(name).extension().and_then(|e| e.to_str());
            matches!(extension, Some("pdf" | "docx" | "pptx"))
        })
        .map(|name| format!("out/{name}"))
        .collect()
}

#[test]
fn builds_the_corpus() {
    let digests = recorded_digests();
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus(), dir.path());
    build_projects_in_parallel(dir.path(), &digests);
    let mut checked: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for line in digests.lines() {
        let (digest, name) = line.split_once("  ").unwrap();
        // The determinism check names outputs
        // `{project}-{variant}-{version}.{ext}`; `folio build` names them
        // `out/{stem}-{variant}-{version}.{ext}`.
        let (project, rest) = name.split_once(['-', '.']).unwrap();
        let built = match name[project.len()..].starts_with('-') {
            true => format!("out/main-{rest}"),
            false => format!("out/main.{rest}"),
        };
        let root = dir.path().join(project);
        if !root.join(&built).exists() {
            let output = folio(&root, &["build"]);
            assert!(output.status.success(), "{project}: {}", stderr(&output));
            assert!(stderr(&output).contains(&format!("wrote {built}")));
        }
        let bytes = fs::read(root.join(&built)).unwrap();
        let actual: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(actual, digest, "{built} of {project}");
        checked.entry(project).or_default().insert(built);
    }
    // Nothing the command wrote is missing from the digests.
    for (project, outputs) in &checked {
        assert_eq!(&documents(&dir.path().join(project)), outputs, "{project}");
    }
    // A package's output file is written beside its PDF (D-1645-1).
    let marking =
        fs::read_to_string(dir.path().join("marking/out/main-paper.marking.json")).unwrap();
    assert!(
        marking.contains("\"format\": \"school-marking\""),
        "{marking}"
    );
    assert!(
        !dir.path()
            .join("marking/out/main-markscheme.marking.json")
            .exists()
    );
}

/// Runs `folio build` in each project the digests name, a few at a time
/// (half the cores, since each build runs its own threads), and checks that each build succeeds and writes the outputs named after
/// it, as `builds_the_corpus` would one project after another; the
/// projects are independent copies.
fn build_projects_in_parallel(root: &Path, digests: &str) {
    let mut projects: Vec<(&str, Vec<String>)> = Vec::new();
    for line in digests.lines() {
        let (_, name) = line.split_once("  ").unwrap();
        let (project, rest) = name.split_once(['-', '.']).unwrap();
        let built = match name[project.len()..].starts_with('-') {
            true => format!("out/main-{rest}"),
            false => format!("out/main.{rest}"),
        };
        match projects.iter_mut().find(|(p, _)| *p == project) {
            Some((_, outputs)) => outputs.push(built),
            None => projects.push((project, vec![built])),
        }
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2);
    for chunk in projects.chunks(threads.max(1)) {
        std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(project, outputs)| {
                    scope.spawn(move || {
                        let output = folio(&root.join(project), &["build"]);
                        assert!(output.status.success(), "{project}: {}", stderr(&output));
                        for built in outputs {
                            assert!(
                                stderr(&output).contains(&format!("wrote {built}")),
                                "{project}: {built}"
                            );
                        }
                    })
                })
                .collect();
            for handle in handles {
                if let Err(panic) = handle.join() {
                    std::panic::resume_unwind(panic);
                }
            }
        });
    }
}

#[test]
fn reports_broken_files_and_writes_nothing() {
    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", "= Forces\n\n#box(\n"),
    ]);
    let output = folio(dir.path(), &["build"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("error: unclosed delimiter"), "{text}");
    assert!(text.contains("┌─ main.fol:3:5"), "{text}");
    assert!(text.contains("did not write out/main.pdf"), "{text}");
    assert!(!dir.path().join("out").exists());
}

#[test]
fn reports_a_missing_entry_file() {
    let dir = project(&[("folio.toml", MANIFEST)]);
    let output = folio(dir.path(), &["build"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("error: file `main.fol` not found"), "{text}");
    assert!(text.contains("folio.toml:2:9"), "{text}");
}

/// SPEC §12.1: a reader that stops early, as `head` does, closes the pipe
/// that standard error writes to. The command stops writing and exits with
/// the status of the check, 1 for errors, not 101 for a crash (#343).
#[test]
fn a_closed_pipe_ends_the_report_quietly() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let entry: Vec<String> = (0..3000).map(|i| format!("#nothing{i}")).collect();
    let dir = project(&[("folio.toml", MANIFEST), ("main.fol", &entry.join("\n\n"))]);
    for format in ["human", "json"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_folio"))
            .args(["check", "--diagnostics", format])
            .current_dir(dir.path())
            .env_remove("FOLIO_CACHE_DIR")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(child.stderr.take().unwrap());
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        assert!(!first.is_empty(), "{format}");
        // The report is far larger than a pipe holds, so writing the rest
        // finds the pipe closed.
        drop(reader);
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(1), "{format}");
    }
}

/// A source that is not UTF-8 is an error where it is used, which says
/// why it was not read, not that it is missing (#343).
#[test]
fn reports_why_a_source_was_not_read() {
    let dir = project(&[("folio.toml", MANIFEST)]);
    // Latin-1, as an old editor might save it.
    fs::write(dir.path().join("main.fol"), b"= Si\xb3y\n").unwrap();
    let output = folio(dir.path(), &["check"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(
        text.contains("error: cannot read `main.fol`: it is not UTF-8 text"),
        "{text}"
    );
    assert!(text.contains("folio.toml:2:9"), "{text}");
    assert!(!text.contains("not found"), "{text}");

    let output = folio(dir.path(), &["check", "--diagnostics", "json"]);
    let document = json(&output);
    let diagnostics = document["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1, "{document}");
    assert_eq!(
        diagnostics[0]["message"],
        "cannot read `main.fol`: it is not UTF-8 text"
    );
    assert_eq!(diagnostics[0]["location"]["path"], "folio.toml");

    // `folio fmt` builds nothing, so it says itself why it left the file.
    let output = folio(dir.path(), &["fmt", "--check"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stderr(&output);
    assert!(
        text.contains("warning: cannot read `main.fol`: it is not UTF-8 text"),
        "{text}"
    );
}

/// A `.fol` link that leads out of the project is an error where it is
/// imported, which says so (#343).
#[cfg(unix)]
#[test]
fn reports_a_source_link_out_of_the_project() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("q1.fol"), "= Question\n").unwrap();
    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", "#include \"q1.fol\"\n"),
    ]);
    std::os::unix::fs::symlink(outside.path().join("q1.fol"), dir.path().join("q1.fol")).unwrap();
    let output = folio(dir.path(), &["check"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(
        text.contains("error: cannot read `q1.fol`: it is a link that leads out of the project"),
        "{text}"
    );
    assert!(text.contains("main.fol:1:10"), "{text}");

    // So is reading it as text.
    fs::write(dir.path().join("main.fol"), "#read(\"q1.fol\")\n").unwrap();
    let text = stderr(&folio(dir.path(), &["check"]));
    assert!(
        text.contains("error: cannot read `q1.fol`: it is a link that leads out of the project"),
        "{text}"
    );
    assert!(text.contains("main.fol:1:7"), "{text}");
}

/// In a file that starts with a byte order mark, which the loader leaves
/// out of the text, byte ranges in the JSON document count from the file's
/// first byte, and lines and columns from the text (#276).
#[test]
fn json_byte_ranges_count_a_byte_order_mark() {
    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", "\u{FEFF}= Forces\n\n#box(\n"),
    ]);
    let output = folio(dir.path(), &["check", "--diagnostics", "json"]);
    let document = json(&output);
    let location = &document["diagnostics"][0]["location"];
    assert_eq!(location["path"], "main.fol", "{document:#}");
    // `(` is at byte 14 of the text and 17 of the file.
    assert_eq!(location["bytes"]["start"], 17, "{document:#}");
    assert_eq!(location["start"]["line"], 3);
    assert_eq!(location["start"]["column"], 5);
    let file = fs::read(dir.path().join("main.fol")).unwrap();
    assert_eq!(file[17], b'(');

    // The excerpt still shows the right place.
    let text = stderr(&folio(dir.path(), &["check", "--color", "never"]));
    assert!(text.contains("┌─ main.fol:3:5"), "{text}");
}

#[test]
fn reports_manifest_errors() {
    let dir = project(&[("folio.toml", "[project]\nentry = \"main.fol\"\n")]);
    let output = folio(dir.path(), &["build"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("folio.toml:1:1"), "{text}");
    assert!(text.contains("`edition`"), "{text}");
}

#[test]
fn today_comes_from_the_command_line() {
    let dir = project(&[("folio.toml", MANIFEST), ("main.fol", "#today.display()\n")]);
    let output = folio(dir.path(), &["build"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("no date is set for `today`"));

    let output = folio(dir.path(), &["build", "--today", "2026-11-24"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(dir.path().join("out/main.pdf").exists());

    let output = folio(dir.path(), &["build", "--today", "2026-02-30"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn builds_the_chosen_variants_into_the_manifest_path() {
    let manifest = format!(
        "{MANIFEST}\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
         [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
         [output]\npath = \"build/{{variant}}/{{stem}}.{{ext}}\"\n"
    );
    let dir = project(&[
        ("folio.toml", &manifest),
        ("main.fol", "= Forces\n\nA ball is thrown.\n"),
        ("sub/dir/keep.txt", ""),
    ]);
    // From a subdirectory, which finds the project above it.
    let output = folio(&dir.path().join("sub/dir"), &["build", "--variant", "exam"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(dir.path().join("build/exam/main.pdf").exists());
    assert!(!dir.path().join("build/markscheme").exists());

    let output = folio(dir.path(), &["build", "--variant", "slides"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("declares no variant `slides`"));
}

/// A project with a PDF, a DOCX and a PPTX build, one paragraph of which
/// a content override breaks to a new page.
fn office_project() -> tempfile::TempDir {
    let manifest = format!(
        "{MANIFEST}styles = [\"styles/main.fsty\"]\n\n\
         [output]\noffice = \"match-pdf\"\n\n\
         [variants.notes]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n"
    );
    project(&[
        ("folio.toml", &manifest),
        (
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n",
        ),
        (
            "main.fol",
            "= Forces\n\nOne.\n\n#figure(override: (break-before: \"page\"))[Two.]\n",
        ),
    ])
}

/// `--report export` lists the export report of each DOCX and PPTX build
/// on standard output (SPEC §11.2, #1002), after `folio check` and `folio
/// build` alike.
#[test]
fn report_export_lists_the_export_reports() {
    let dir = office_project();
    let output = folio(dir.path(), &["check", "--report", "export"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let listing = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(
        listing,
        "export report of notes (docx):\n  \
         style `Normal` (paragraph): Folio's `Normal`; sets space-before, space-after\n  \
         style `heading 1` (paragraph): Folio's `Heading1`, based on `Normal`; \
         sets font-size, font-weight, keep-with-next, space-before, space-after, \
         leading\n  \
         style `Normal 2` (paragraph): Folio's `Normal2`, based on `Normal`; \
         sets space-before, space-after, align\n  \
         main.fol:5:43: direct formatting (content override): break-before on paragraph\n  \
         font Source Serif 4: not embedded, recipients need it\n\
         export report of notes (pptx):\n  \
         font Source Serif 4: not embedded, recipients need it\n"
    );

    // `folio build` lists the same after writing the files.
    let output = folio(dir.path(), &["build", "--report", "export"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(String::from_utf8_lossy(&output.stdout), listing);
    assert!(
        stderr(&output).contains("wrote out/main-notes.docx"),
        "{}",
        stderr(&output)
    );

    // Without the flag, nothing is listed.
    let output = folio(dir.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(output.stdout.is_empty());

    // A build with errors writes no file, so it has no report: in strict
    // mode, the content override is an error.
    let output = folio(dir.path(), &["build", "--strict", "--report", "export"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        output.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );

    // Narrowed to PDF, there is no report to list.
    let output = folio(
        dir.path(),
        &["check", "--report", "export", "--target", "pdf"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
}

/// With `--diagnostics json`, the export reports are the document's
/// `export`, one per DOCX and PPTX build, with locations as diagnostics
/// have them; beside `overrides` when both are asked for.
#[test]
fn report_export_in_the_json_document() {
    let dir = office_project();
    let output = folio(
        dir.path(),
        &[
            "check",
            "--report",
            "export",
            "--report",
            "overrides",
            "--diagnostics",
            "json",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
    let document: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(document["version"], 1);
    assert_eq!(document["overrides"].as_array().unwrap().len(), 1);
    let export = document["export"].as_array().unwrap();
    assert_eq!(export.len(), 2);
    assert_eq!(export[0]["variant"], "notes");
    assert_eq!(export[0]["version"], serde_json::Value::Null);
    assert_eq!(export[0]["target"], "docx");
    assert_eq!(export[1]["target"], "pptx");
    let items = export[0]["items"].as_array().unwrap();
    let direct = items.iter().find(|i| i["kind"] == "direct").unwrap();
    assert_eq!(
        *direct,
        serde_json::json!({
            "kind": "direct",
            "property": "break-before",
            "element": "paragraph",
            "reason": "content-override",
            "count": 1,
            "location": {
                "path": "main.fol",
                "bytes": { "start": 58, "end": 62 },
                "start": { "line": 5, "column": 43 },
                "end": { "line": 5, "column": 47 },
            },
        })
    );
    let heading = items.iter().find(|i| i["name"] == "heading 1").unwrap();
    assert_eq!(
        *heading,
        serde_json::json!({
            "kind": "style",
            "name": "heading 1",
            "styles": "paragraph",
            "origin": "folio",
            "id": "Heading1",
            "based_on": "Normal",
            "differences": [
                "font-size", "font-weight", "keep-with-next", "space-before", "space-after",
                "leading"
            ],
        })
    );
    assert_eq!(
        export[1]["items"],
        serde_json::json!([
            { "kind": "font", "family": "Source Serif 4", "embedded": false },
        ])
    );

    // `folio build` gives the same; without the flag, no `export`.
    let output = folio(
        dir.path(),
        &["build", "--report", "export", "--diagnostics", "json"],
    );
    let built: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(built["export"], document["export"]);
    let output = folio(dir.path(), &["check", "--diagnostics", "json"]);
    let document: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(document.get("export").is_none());
}

/// `folio check --report overrides` lists the local overrides on
/// standard output, by file and position (SPEC §5.4).
#[test]
fn check_reports_local_overrides() {
    let manifest = format!(
        "{MANIFEST}\n[variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n\n\
         [formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n"
    );
    let dir = project(&[
        ("folio.toml", &manifest),
        (
            "styles/overrides.fsty",
            "#{fig:ball} {\n  space-after: 4pt;\n}\n",
        ),
        (
            "main.fol",
            "#rule @variant markscheme strong { font-weight: 400; }\n\
             = Forces\n\n\
             #figure(placement: wrap, override: (space-before: 24pt))[A] <fig:ball>\n\n\
             Read #styled(font-weight: 700)[carefully] now.\n",
        ),
    ]);
    let output = folio(dir.path(), &["check", "--report", "overrides"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "main.fol:1:2: scoped-rule @variant markscheme strong: font-weight\n\
         main.fol:4:2: hint figure <fig:ball>: placement\n\
         main.fol:4:2: override figure <fig:ball>: space-before\n\
         main.fol:6:7: styled: font-weight\n\
         styles/overrides.fsty:1:1: id-rule #{fig:ball}: space-after\n"
    );
    // Without the flag, nothing is listed.
    let output = folio(dir.path(), &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(output.stdout.is_empty());

    // In the JSON document, as `overrides` (D-69-1), with locations as
    // diagnostics have them.
    let output = folio(
        dir.path(),
        &["check", "--report", "overrides", "--diagnostics", "json"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
    let document: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    let overrides = document["overrides"].as_array().unwrap();
    assert_eq!(overrides.len(), 5);
    assert_eq!(
        overrides[2],
        serde_json::json!({
            "form": "override",
            "location": {
                "path": "main.fol",
                "bytes": { "start": 66, "end": 124 },
                "start": { "line": 4, "column": 2 },
                "end": { "line": 4, "column": 60 },
            },
            "element": "figure",
            "label": "fig:ball",
            "properties": ["space-before"],
            "scope": null,
        })
    );
    assert_eq!(overrides[0]["scope"], "variant markscheme");
    assert_eq!(overrides[0]["element"], "strong");
    assert_eq!(overrides[4]["form"], "id-rule");
    // Without the flag, the document has no `overrides`.
    let output = folio(dir.path(), &["check", "--diagnostics", "json"]);
    let document: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(document.get("overrides").is_none());
}

/// `folio build --strict` makes formatting in content an error, so nothing
/// is written; `--strict=report` lists it as warnings and writes the output
/// (SPEC §5.5).
#[test]
fn build_strict_and_strict_report() {
    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", "#figure(placement: wrap)[]\n\nText.\n"),
    ]);
    let output = folio(dir.path(), &["build", "--strict"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("error[strict-mode]: the layout hint `placement` of `figure`"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("out").exists());

    let output = folio(dir.path(), &["build", "--strict=report"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("warning[strict-mode]: the layout hint `placement`"),
        "{}",
        stderr(&output)
    );
    assert!(dir.path().join("out/main.pdf").exists());

    // Without the flag, the project's local mode allows it.
    let output = folio(dir.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("strict-mode"),
        "{}",
        stderr(&output)
    );
}

/// `folio promote` moves an override into the overrides sheet and writes
/// both files; a move it refuses writes nothing (SPEC §5.4).
#[test]
fn promote_writes_both_files() {
    let manifest = format!(
        "{MANIFEST}styles = [\"styles/main.fsty\"]\n\n[formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n"
    );
    let main = "= Forces\n\n#figure(placement: top)[A ball.] <fig:ball>\n";
    let dir = project(&[
        ("folio.toml", &manifest),
        ("main.fol", main),
        ("styles/main.fsty", "figure {\n  space-after: 4pt;\n}\n"),
        ("styles/overrides.fsty", ""),
    ]);
    let output = folio(dir.path(), &["promote", "main.fol:3"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(dir.path().join("main.fol")).unwrap(),
        "= Forces\n\n#figure[A ball.] <fig:ball>\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("styles/overrides.fsty")).unwrap(),
        "#{fig:ball} {\n  placement: top;\n}\n"
    );

    // Nothing is left to promote there.
    let output = folio(dir.path(), &["promote", "main.fol:3"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("no local override starts there"),
        "{}",
        stderr(&output)
    );

    // A class rule in the project's sheet.
    fs::write(
        dir.path().join("main.fol"),
        "#figure(override: (space-before: 2pt))[A]\n",
    )
    .unwrap();
    let output = folio(dir.path(), &["promote", "main.fol:1", "--class", "roomy"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(dir.path().join("main.fol")).unwrap(),
        "#figure(class: \"roomy\")[A]\n"
    );
    assert!(
        fs::read_to_string(dir.path().join("styles/main.fsty"))
            .unwrap()
            .ends_with("\n\n.roomy {\n  space-before: 2pt;\n}\n")
    );
}

#[test]
fn presents_nothing_without_slides() {
    // `folio present` checks the build and refuses a document without
    // slides, writing nothing.
    let dir = project(&[("folio.toml", MANIFEST), ("main.fol", "Text.\n")]);
    let output = folio(dir.path(), &["present", "--port", "0"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("there is nothing to present"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("out").exists());

    let output = folio(dir.path(), &["--version"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("folio {}", folio::version_with_commit())
    );
}

/// The JSON document that `folio build --diagnostics json` writes to
/// standard error, which must be all that it writes there.
fn json(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stderr).unwrap_or_else(|e| panic!("{e}: {}", stderr(output)))
}

#[test]
fn writes_diagnostics_as_json() {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus().join("notes"), dir.path());
    let append = |path: &str, text: &str| {
        let path = dir.path().join(path);
        let mut source = fs::read_to_string(&path).unwrap();
        source.push_str(text);
        fs::write(path, source).unwrap();
    };
    append("main.fol", "\n#box(\n");
    append("styles/notes.fsty", "\nparagraph:bogus { indent: 0pt; }\n");
    let main = fs::read_to_string(dir.path().join("main.fol")).unwrap();
    let lines = main.lines().count();

    let output = folio(dir.path(), &["build", "--diagnostics", "json"]);
    assert_eq!(output.status.code(), Some(1));
    let document = json(&output);
    assert_eq!(document["version"], 1);

    let diagnostics = document["diagnostics"].as_array().unwrap();
    let error = diagnostics
        .iter()
        .find(|d| d["severity"] == "error")
        .unwrap_or_else(|| panic!("{document:#}"));
    assert_eq!(error["message"], "unclosed delimiter");
    assert_eq!(error["code"], serde_json::Value::Null);
    let location = &error["location"];
    assert_eq!(location["path"], "main.fol");
    assert_eq!(location["start"]["line"], lines);
    assert_eq!(location["start"]["column"], 5);
    let start = location["bytes"]["start"].as_u64().unwrap() as usize;
    assert_eq!(&main[start..start + 1], "(");

    let warning = diagnostics
        .iter()
        .find(|d| d["severity"] == "warning")
        .unwrap_or_else(|| panic!("{document:#}"));
    assert_eq!(
        warning["message"],
        "unknown pseudo-class `:bogus`; the rule is ignored"
    );
    assert_eq!(warning["location"]["path"], "styles/notes.fsty");
    assert!(warning["hints"][0].as_str().unwrap().contains(":first"));

    assert_eq!(
        document["builds"],
        serde_json::json!([
            {"variant": null, "version": null, "target": "pdf", "path": "out/main.pdf", "status": "skipped"}
        ])
    );
    assert!(!dir.path().join("out").exists());
}

#[test]
fn writes_json_for_builds_without_errors_and_without_a_project() {
    let dir = project(&[("folio.toml", MANIFEST), ("main.fol", "Text.\n")]);
    let output = folio(dir.path(), &["build", "--diagnostics", "json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        json(&output),
        serde_json::json!({
            "version": 1,
            "diagnostics": [],
            "builds": [
                {"variant": null, "version": null, "target": "pdf", "path": "out/main.pdf", "status": "written"}
            ]
        })
    );

    // An error before there is a project points at no file.
    let empty = tempfile::tempdir().unwrap();
    let output = folio(empty.path(), &["build", "--diagnostics", "json"]);
    assert_eq!(output.status.code(), Some(1));
    let document = json(&output);
    assert_eq!(document["diagnostics"][0]["severity"], "error");
    assert_eq!(
        document["diagnostics"][0]["location"],
        serde_json::Value::Null
    );
    assert_eq!(document["builds"], serde_json::json!([]));

    let output = folio(dir.path(), &["build", "--diagnostics", "xml"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn checks_report_what_builds_report_and_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus().join("exam"), dir.path());
    let check = folio(dir.path(), &["check"]);
    assert!(check.status.success(), "{}", stderr(&check));
    assert!(!dir.path().join("out").exists());
    let build = folio(dir.path(), &["build"]);
    assert!(build.status.success(), "{}", stderr(&build));
    // The same diagnostics, without the lines that say what was written.
    let built: String = stderr(&build)
        .lines()
        .filter(|line| !line.starts_with("wrote "))
        .map(|line| format!("{line}\n"))
        .collect();
    assert_eq!(stderr(&check), built);

    // With errors, a check fails as a build does.
    let broken = project(&[("folio.toml", MANIFEST), ("main.fol", "A ball #box(\n")]);
    let check = folio(broken.path(), &["check"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(
        stderr(&check).contains("unclosed delimiter"),
        "{}",
        stderr(&check)
    );
    let build = folio(broken.path(), &["build"]);
    assert_eq!(build.status.code(), Some(1));
    assert_eq!(
        stderr(&check),
        stderr(&build).replace(
            "did not write out/main.pdf: the build of the document (pdf) has errors\n",
            ""
        )
    );
    assert!(!broken.path().join("out").exists());
}

#[test]
fn checks_write_diagnostics_as_json() {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus().join("exam"), dir.path());
    let check = folio(
        dir.path(),
        &["check", "--variant", "exam", "--diagnostics", "json"],
    );
    assert!(check.status.success(), "{}", stderr(&check));
    let checked = json(&check);
    assert_eq!(checked["version"], 1);
    assert_eq!(
        checked["builds"],
        serde_json::json!([
            {"variant": "exam", "version": null, "target": "pdf", "path": null, "status": "checked"},
            {"variant": "exam", "version": null, "target": "docx", "path": null, "status": "checked"}
        ])
    );
    assert!(!dir.path().join("out").exists());
    let build = folio(
        dir.path(),
        &["build", "--variant", "exam", "--diagnostics", "json"],
    );
    assert_eq!(json(&build)["diagnostics"], checked["diagnostics"]);
}

#[test]
fn json_diagnostics_name_the_builds_that_report_them() {
    // D-601-1: an error only the mark scheme has names the mark scheme's
    // builds alone; one in a file every build reads names them all; one of
    // the command itself names none.
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&corpus().join("exam"), dir.path());
    let main = dir.path().join("main.fol");
    let text = fs::read_to_string(&main).unwrap();
    fs::write(
        &main,
        format!("{text}\n#if variant == \"markscheme\" [#nowhere]\n#everywhere\n"),
    )
    .unwrap();
    for command in ["check", "build"] {
        let output = folio(
            dir.path(),
            &[command, "--target", "pdf", "--diagnostics", "json"],
        );
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        let document = json(&output);
        let builds = |name: &str| {
            let found: Vec<_> = document["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["message"].as_str().unwrap().contains(name))
                .collect();
            assert_eq!(found.len(), 1, "{document:#}");
            found[0]["builds"].clone()
        };
        assert_eq!(
            builds("nowhere"),
            serde_json::json!([
                {"variant": "markscheme", "version": null, "target": "pdf"}
            ]),
            "{command}"
        );
        assert_eq!(
            builds("everywhere"),
            serde_json::json!([
                {"variant": "exam", "version": null, "target": "pdf"},
                {"variant": "markscheme", "version": null, "target": "pdf"}
            ]),
            "{command}"
        );
    }
    let output = folio(
        dir.path(),
        &["check", "--variant", "nope", "--diagnostics", "json"],
    );
    let document = json(&output);
    assert_eq!(document["diagnostics"][0]["builds"], serde_json::json!([]));
}

/// What would stop a build from writing its output stops a check too,
/// though the check writes nothing.
#[test]
fn checks_report_outputs_that_cannot_be_written() {
    let outside = format!("{MANIFEST}\n[output]\npath = \"../{{stem}}.{{ext}}\"\n");
    let not_dir = format!("{MANIFEST}\n[output]\npath = \"out/main.pdf/x.pdf\"\n");
    for (manifest, expected) in [
        (&outside, "leaves the project"),
        (&not_dir, "is not a directory"),
    ] {
        let dir = project(&[("folio.toml", manifest), ("main.fol", "Text.\n")]);
        if manifest == &not_dir {
            fs::create_dir(dir.path().join("out")).unwrap();
            fs::write(dir.path().join("out/main.pdf"), "").unwrap();
        }
        let check = folio(dir.path(), &["check"]);
        assert_eq!(check.status.code(), Some(1), "{}", stderr(&check));
        assert!(stderr(&check).contains(expected), "{}", stderr(&check));
        let build = folio(dir.path(), &["build"]);
        assert_eq!(build.status.code(), Some(1), "{}", stderr(&build));
        assert_eq!(stderr(&check), stderr(&build));
    }
    // A check creates no directory on the way.
    let nested = format!("{MANIFEST}\n[output]\npath = \"a/b/{{stem}}.{{ext}}\"\n");
    let dir = project(&[("folio.toml", &nested), ("main.fol", "Text.\n")]);
    let check = folio(dir.path(), &["check"]);
    assert!(check.status.success(), "{}", stderr(&check));
    assert!(!dir.path().join("a").exists());
}

/// An output never replaces a file of the project: the manifest, the
/// lockfile, a source or a hidden file is refused by the manifest, and a
/// file the build reads by `folio build` and `folio check`.
#[test]
fn outputs_never_replace_project_files() {
    let lockfile = "version = 1\n";
    for (output, expected) in [
        (
            "folio.toml",
            "the output `folio.toml` would replace the manifest",
        ),
        (
            "folio.lock",
            "the output `folio.lock` would replace the lockfile",
        ),
        ("notes.fol", "the output `notes.fol` is a content file"),
        (".git/HEAD", "the output `.git/HEAD` is a hidden path"),
        ("main.fol", "the output `main.fol` is the entry file"),
        ("{stem}.fol", "the output `main.fol` is the entry file"),
        (
            "keep.txt",
            "cannot write `keep.txt`: a build reads `keep.txt` as a data file",
        ),
    ] {
        let manifest = format!("{MANIFEST}\n[output]\npath = \"{output}\"\n");
        let files = [
            ("folio.toml", manifest.as_str()),
            ("folio.lock", lockfile),
            ("main.fol", "Text #read(\"keep.txt\").\n"),
            ("notes.fol", "Notes.\n"),
            ("keep.txt", "kept"),
            (".git/HEAD", "ref: refs/heads/main\n"),
        ];
        let dir = project(&files);
        for command in ["check", "build"] {
            let output = folio(dir.path(), &[command]);
            assert_eq!(
                output.status.code(),
                Some(1),
                "{output:?}: {}",
                stderr(&output)
            );
            assert!(
                stderr(&output).contains(expected),
                "{command} {output:?}: {}",
                stderr(&output)
            );
            assert!(!stderr(&output).contains("wrote"), "{}", stderr(&output));
        }
        for (path, text) in files {
            assert_eq!(
                fs::read_to_string(dir.path().join(path)).unwrap(),
                text,
                "{path}"
            );
        }
    }
}

/// Manifest keys that have no effect yet are reported, not ignored: a
/// declared component that cannot be loaded fails the build (#330).
/// `allow-local-packages` has an effect since components declare a
/// formatting mode (#1150), so it no longer warns.
#[test]
fn reports_manifest_keys_that_have_no_effect_yet() {
    let strict = format!("{MANIFEST}\n[formatting]\nallow-local-packages = true\n");
    let dir = project(&[("folio.toml", &strict), ("main.fol", "Text.\n")]);
    for command in ["check", "build"] {
        let output = folio(dir.path(), &[command]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(
            !stderr(&output).contains("allow-local-packages"),
            "{}",
            stderr(&output)
        );
    }

    let declared = format!("{MANIFEST}\n[components]\ncircuits = {{ version = \"0.3\" }}\n");
    let dir = project(&[("folio.toml", &declared), ("main.fol", "Text.\n")]);
    for command in ["check", "build"] {
        let output = folio(dir.path(), &[command]);
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("component `circuits` cannot be loaded"),
            "{}",
            stderr(&output)
        );
    }
}

/// The `.fol` and `.fsty` files under `dir`, by path relative to it.
fn sources(dir: &Path, prefix: &str, out: &mut Vec<(String, String)>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type().unwrap().is_dir() {
            sources(&entry.path(), &format!("{name}/"), out);
        } else if name.ends_with(".fol") || name.ends_with(".fsty") {
            out.push((name, fs::read_to_string(entry.path()).unwrap()));
        }
    }
}

/// Changes whitespace in a source without changing what it means: trailing
/// spaces, blank lines, `\r\n` line ends, and spacing in stylesheets; raw
/// text keeps its whitespace and line ends.
fn untidy(path: &str, text: &str) -> String {
    let mut out = String::new();
    let mut raw = false;
    for line in text.lines() {
        // Raw text keeps its whitespace.
        if line.trim_start().starts_with("```") {
            raw = !raw;
        }
        // Outside comments and strings.
        if path.ends_with(".fsty") && !line.trim_start().starts_with("//") && !line.contains('"') {
            out.push_str(&line.replace("; ", ";   ").replace(": ", " :"));
        } else {
            out.push_str(line);
        }
        out.push_str(match (raw, line.is_empty()) {
            (true, _) => "\n",
            (false, true) => "  \r\n\n",
            (false, false) => "  \r\n",
        });
    }
    out
}

#[test]
fn formats_the_corpus_without_changing_its_outputs() {
    for name in ["exam", "notes", "polish"] {
        let tidy = tempfile::tempdir().unwrap();
        let messy = tempfile::tempdir().unwrap();
        copy_dir(&corpus().join(name), tidy.path());
        copy_dir(&corpus().join(name), messy.path());
        let mut files = Vec::new();
        sources(messy.path(), "", &mut files);
        for (path, text) in &files {
            fs::write(messy.path().join(path), untidy(path, text)).unwrap();
        }

        // `--check` reports every untidy file, with the edits that tidy it,
        // and changes nothing.
        let output = folio(messy.path(), &["fmt", "--check", "--diagnostics", "json"]);
        assert_eq!(output.status.code(), Some(1), "{name}: {}", stderr(&output));
        let document = json(&output);
        let diagnostics = document["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), files.len(), "{name}: {document:#}");
        // A check rewrites nothing (#277).
        assert_eq!(document["formatted"], serde_json::json!([]), "{name}");
        assert_eq!(document["builds"], serde_json::json!([]), "{name}");
        for diagnostic in diagnostics {
            assert_eq!(diagnostic["code"], "unformatted");
            assert!(
                !diagnostic["fixes"][0]["edits"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
        }
        for (path, text) in &files {
            let now = fs::read_to_string(messy.path().join(path)).unwrap();
            assert_eq!(now, untidy(path, text), "{name}/{path} changed");
        }

        // Formatting gives what formatting the corpus gives, and the same
        // outputs. The JSON document lists the files it rewrote, in path
        // order: every untidy one, and on a second run none (#277).
        let mut untidy_paths: Vec<_> = files.iter().map(|(path, _)| path.clone()).collect();
        untidy_paths.sort();
        let output = folio(messy.path(), &["fmt", "--diagnostics", "json"]);
        assert!(output.status.success(), "{name}: {}", stderr(&output));
        let document = json(&output);
        assert_eq!(document["version"], 1);
        assert_eq!(
            document["formatted"],
            serde_json::json!(untidy_paths),
            "{name}: {document:#}"
        );
        let output = folio(messy.path(), &["fmt", "--diagnostics", "json"]);
        assert_eq!(json(&output)["formatted"], serde_json::json!([]), "{name}");
        // Without the flag, each rewritten file is a line.
        let lines = folio(tidy.path(), &["fmt"]);
        assert!(lines.status.success(), "{name}: {}", stderr(&lines));
        for line in stderr(&lines).lines() {
            assert!(line.starts_with("formatted "), "{name}: {line}");
        }
        for dir in [tidy.path(), messy.path()] {
            let output = folio(dir, &["fmt"]);
            assert!(output.status.success(), "{name}: {}", stderr(&output));
            let output = folio(dir, &["fmt", "--check"]);
            assert!(output.status.success(), "{name}: {}", stderr(&output));
            assert!(stderr(&output).is_empty(), "{name}: {}", stderr(&output));
        }
        let (mut a, mut b) = (Vec::new(), Vec::new());
        sources(tidy.path(), "", &mut a);
        sources(messy.path(), "", &mut b);
        assert_eq!(a, b, "{name}");

        let built = |dir: &Path| {
            let output = folio(dir, &["build", "--diagnostics", "json"]);
            assert!(output.status.success(), "{name}: {}", stderr(&output));
            let mut digests = Vec::new();
            for build in json(&output)["builds"].as_array().unwrap() {
                if build["status"] == "written"
                    && let Some(path) = build["path"].as_str()
                {
                    let bytes = fs::read(dir.join(path)).unwrap();
                    digests.push((path.to_owned(), Sha256::digest(bytes).to_vec()));
                }
            }
            digests
        };
        let original = tempfile::tempdir().unwrap();
        copy_dir(&corpus().join(name), original.path());
        assert_eq!(built(messy.path()), built(original.path()), "{name}");
    }
}

#[test]
fn formatting_leaves_files_with_syntax_errors() {
    let broken = "= Forces\n#box(  \n";
    let dir = project(&[
        (
            "folio.toml",
            &format!("{MANIFEST}styles = [\"style.fsty\"]\n"),
        ),
        ("main.fol", "#include \"part.fol\"   \n"),
        ("part.fol", broken),
        ("style.fsty", "a{b:c}"),
    ]);
    let output = folio(dir.path(), &["fmt", "--color", "never"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("part.fol:2:5"), "{text}");
    assert!(text.contains("leaves part.fol as it is"), "{text}");
    assert!(text.contains("formatted main.fol"), "{text}");
    assert!(text.contains("formatted style.fsty"), "{text}");
    let read = |path| fs::read_to_string(dir.path().join(path)).unwrap();
    assert_eq!(read("part.fol"), broken);
    assert_eq!(read("main.fol"), "#include \"part.fol\"\n");
    assert_eq!(read("style.fsty"), "a {\n  b: c\n}\n");
}

#[test]
fn formatting_leaves_files_no_build_reads() {
    // D-601-2: `folio fmt` formats the files a build reads, as `folio
    // check` checks them; a draft no build reads is left alone, even one
    // with syntax errors.
    let draft = "text #nosuch(\n";
    let stray = "a{b:c}";
    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", "= Forces  \n"),
        ("orphan.fol", draft),
        ("stray.fsty", stray),
    ]);
    assert!(folio(dir.path(), &["check"]).status.success());
    let output = folio(dir.path(), &["fmt", "--check", "--color", "never"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let text = stderr(&output);
    assert!(text.contains("main.fol is not formatted"), "{text}");
    assert!(
        !text.contains("orphan.fol") && !text.contains("stray.fsty"),
        "{text}"
    );
    let output = folio(dir.path(), &["fmt", "--color", "never"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let read = |path| fs::read_to_string(dir.path().join(path)).unwrap();
    assert_eq!(read("main.fol"), "= Forces\n");
    assert_eq!(read("orphan.fol"), draft);
    assert_eq!(read("stray.fsty"), stray);
}

#[test]
fn formatting_with_errors_still_finds_every_included_file() {
    // D-601-2 holds while a build has errors: drafts stay alone, and a file
    // that code names after an error is still found and formatted (#731).
    let draft = "text #nosuch(\n";
    let dir = project(&[
        ("folio.toml", MANIFEST),
        (
            "main.fol",
            "#nowhere\n#include \"a.fol\"\n#{ nosuch(); include \"b.fol\" }\n",
        ),
        ("a.fol", "#f(x:1)\n"),
        ("b.fol", "#f(x:1)\n"),
        ("orphan.fol", draft),
    ]);
    let read = |path: &str| fs::read_to_string(dir.path().join(path)).unwrap();
    let output = folio(dir.path(), &["fmt", "--color", "never"]);
    let text = stderr(&output);
    assert!(output.status.success(), "{text}");
    assert_eq!(read("a.fol"), "#f(x: 1)\n", "{text}");
    assert_eq!(read("b.fol"), "#f(x: 1)\n", "{text}");
    assert_eq!(read("orphan.fol"), draft);
    assert!(!text.contains("warning"), "{text}");
}

#[test]
fn formatting_warns_when_a_syntax_error_may_hide_an_include() {
    // An unclosed raw block turns the include after it into raw text, so
    // b.fol is not found: a warning says a file was left as it is.
    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", "```\nunclosed raw\n#include \"b.fol\"\n"),
        ("b.fol", "#f(x:1)\n"),
    ]);
    let output = folio(dir.path(), &["fmt", "--color", "never"]);
    let text = stderr(&output);
    assert!(text.contains("1 file(s) that no build read"), "{text}");
    let read = fs::read_to_string(dir.path().join("b.fol")).unwrap();
    assert_eq!(read, "#f(x:1)\n", "{text}");
}

#[test]
fn formatting_formats_the_overrides_sheet() {
    // The cascade reads the overrides sheet without listing it among a
    // build's files; `folio promote` writes to it, and `folio fmt` keeps
    // it formatted.
    let dir = project(&[
        (
            "folio.toml",
            &format!("{MANIFEST}\n[formatting]\noverrides-sheet = \"overrides.fsty\"\n"),
        ),
        ("main.fol", "= Forces\n"),
        ("overrides.fsty", "a{b:c}"),
    ]);
    let output = folio(dir.path(), &["fmt", "--color", "never"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(dir.path().join("overrides.fsty")).unwrap();
    assert_eq!(text, "a {\n  b: c\n}\n");
}

#[cfg(unix)]
#[test]
fn formatting_formats_a_linked_file_once() {
    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", "#include \"parts/a.fol\"\n"),
        ("parts/a.fol", "#f(x:1)\n"),
    ]);
    std::os::unix::fs::symlink("parts", dir.path().join("chapters")).unwrap();
    std::os::unix::fs::symlink("a.fol", dir.path().join("parts/b.fol")).unwrap();
    let output = folio(dir.path(), &["fmt", "--color", "never"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        stderr(&output).matches("formatted").count(),
        1,
        "{}",
        stderr(&output)
    );
    let text = fs::read_to_string(dir.path().join("parts/a.fol")).unwrap();
    assert_eq!(text, "#f(x: 1)\n");
    assert!(
        fs::symlink_metadata(dir.path().join("parts/b.fol"))
            .unwrap()
            .is_symlink()
    );
}

#[test]
fn formatting_keeps_byte_order_marks_and_permissions() {
    let dir = project(&[
        (
            "folio.toml",
            &format!("{MANIFEST}styles = [\"style.fsty\", \"locked.fsty\"]\n"),
        ),
        ("main.fol", "\u{FEFF}= Forces  \n"),
        ("style.fsty", "a{b:c}"),
        ("locked.fsty", "a{b:c}"),
    ]);
    let path = |name: &str| dir.path().join(name);
    let mut locked = fs::metadata(path("locked.fsty")).unwrap().permissions();
    locked.set_readonly(true);
    fs::set_permissions(path("locked.fsty"), locked).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path("style.fsty"), fs::Permissions::from_mode(0o600)).unwrap();
    }

    let output = folio(dir.path(), &["fmt", "--color", "never"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("cannot write locked.fsty: it is read-only"));
    let read = |name: &str| fs::read_to_string(path(name)).unwrap();
    assert_eq!(read("main.fol"), "\u{FEFF}= Forces\n");

    // A file with a byte order mark gets a fix whose byte ranges count in
    // the file, the mark included, so applying it to the file formats it
    // (#276).
    fs::write(path("main.fol"), "\u{FEFF}= Forces  \n").unwrap();
    let output = folio(dir.path(), &["fmt", "--check", "--diagnostics", "json"]);
    let document = json(&output);
    let unformatted: Vec<_> = document["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "unformatted" && d["location"]["path"] == "main.fol")
        .collect();
    assert_eq!(unformatted.len(), 1, "{document:#}");
    let fixes = unformatted[0]["fixes"].as_array().unwrap();
    assert_eq!(fixes.len(), 1, "{document:#}");
    let mut bytes = fs::read(path("main.fol")).unwrap();
    let mut edits: Vec<_> = fixes[0]["edits"].as_array().unwrap().iter().collect();
    edits.sort_by_key(|e| std::cmp::Reverse(e["location"]["bytes"]["start"].as_u64()));
    for edit in edits {
        let range = &edit["location"]["bytes"];
        let start = range["start"].as_u64().unwrap() as usize;
        let end = range["end"].as_u64().unwrap() as usize;
        let replacement = edit["replacement"].as_str().unwrap().as_bytes();
        bytes.splice(start..end, replacement.iter().copied());
    }
    assert_eq!(String::from_utf8(bytes).unwrap(), "\u{FEFF}= Forces\n");
    // The location of the diagnostic counts in the file too; its line and
    // column count in the text, as an editor shows it.
    assert_eq!(unformatted[0]["location"]["bytes"]["start"], 11);
    assert_eq!(unformatted[0]["location"]["start"]["column"], 9);
    assert_eq!(read("style.fsty"), "a {\n  b: c\n}\n");
    assert_eq!(read("locked.fsty"), "a{b:c}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path("style.fsty"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

/// Writes a message of the language server protocol.
fn send(to: &mut impl std::io::Write, message: &serde_json::Value) {
    let body = message.to_string();
    write!(to, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    to.flush().unwrap();
}

/// Reads a message of the language server protocol.
fn receive(from: &mut impl std::io::BufRead) -> serde_json::Value {
    let mut length = None;
    loop {
        let mut line = String::new();
        assert!(from.read_line(&mut line).unwrap() > 0, "the server hung up");
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length: ") {
            length = Some(n.parse().unwrap());
        }
    }
    let mut body = vec![0; length.expect("a length")];
    from.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

#[test]
fn serves_the_language_server_over_standard_io() {
    use std::io::BufReader;
    use std::process::Stdio;

    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", "= Forces\n\n#nope\n"),
    ]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(["lsp", "--stdio", "--root"])
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .env_remove("FOLIO_CACHE_DIR")
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let request = |id: i32, method: &str, params: serde_json::Value| serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    let notification = |method: &str, params: serde_json::Value| serde_json::json!({ "jsonrpc": "2.0", "method": method, "params": params });

    send(
        &mut stdin,
        &request(1, "initialize", serde_json::json!({ "capabilities": {} })),
    );
    let initialized = receive(&mut stdout);
    assert_eq!(initialized["id"], 1);
    assert_eq!(initialized["result"]["serverInfo"]["name"], "folio");
    send(
        &mut stdin,
        &notification("initialized", serde_json::json!({})),
    );

    // The file on disk is checked without being opened.
    loop {
        let message = receive(&mut stdout);
        if message["method"] == "textDocument/publishDiagnostics" {
            let uri = message["params"]["uri"].as_str().unwrap();
            assert!(
                uri.starts_with("file://") && uri.ends_with("/main.fol"),
                "{uri}"
            );
            let message = &message["params"]["diagnostics"][0]["message"];
            assert_eq!(message, "unknown variable: nope");
            break;
        }
    }

    send(&mut stdin, &request(2, "shutdown", serde_json::Value::Null));
    while receive(&mut stdout)["id"] != 2 {}
    send(&mut stdin, &notification("exit", serde_json::Value::Null));
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

/// `folio check` shows the serious layout diagnostics, `folio check
/// --layout` all of them; `folio build` shows what plain `folio check`
/// does.
#[test]
fn folio_check_layout_shows_every_layout_diagnostic() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../folio/tests/check/layout");
    let dir = tempfile::tempdir().unwrap();
    for file in ["folio.toml", "main.fol", "styles/main.fsty"] {
        let to = dir.path().join(file);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(fixture.join(file), to).unwrap();
    }
    let codes = |args: &[&str]| -> Vec<String> {
        let output = Command::new(env!("CARGO_BIN_EXE_folio"))
            .args(args)
            .args(["--diagnostics", "json"])
            .current_dir(dir.path())
            .env_remove("FOLIO_CACHE_DIR")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let json: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str().map(str::to_string))
            .collect()
    };
    let plain = codes(&["check"]);
    assert_eq!(plain, ["page-overflow", "overfull-line"]);
    let all = codes(&["check", "--layout"]);
    // The fixture is a document of pages, so it has every detail code but
    // that of a page reference in a deck (D-1447-1).
    let detail: Vec<&str> = folio::layout::DETAIL_CODES
        .into_iter()
        .filter(|c| *c != "page-ref-off-slides")
        .collect();
    for code in &detail {
        assert!(all.iter().any(|c| c == code), "{code}: {all:?}");
    }
    assert_eq!(all.len(), plain.len() + detail.len());
    assert_eq!(codes(&["build"]), plain);
}

/// `--strict-a11y` (SPEC §9.4, §11.1): `folio check` reports each image
/// and drawing without `alt` as an error and fails, and passes once each
/// is described; `folio build` writes no file while one is not.
#[test]
fn strict_a11y_requires_alt_text() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"10\">\
               <rect width=\"20\" height=\"10\"/></svg>";
    let main = "#image(\"ball.svg\", width: 2cm)\n\n#draw(unit: 1cm)[\n#path((0, 0), (1, 1))\n]\n";
    let dir = project(&[
        ("folio.toml", MANIFEST),
        ("main.fol", main),
        ("ball.svg", svg),
    ]);

    // Without the flag, nothing is required.
    assert!(folio(dir.path(), &["check"]).status.success());

    let output = folio(dir.path(), &["check", "--strict-a11y"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let text = stderr(&output);
    assert!(text.contains("this image has no alt text"), "{text}");
    assert!(text.contains("this drawing has no alt text"), "{text}");

    let output = folio(dir.path(), &["build", "--strict-a11y"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(!dir.path().join("out").exists());

    let described = "#image(\"ball.svg\", width: 2cm, alt: \"A ball.\")\n\n\
                     #draw(unit: 1cm, alt: \"A line.\")[\n#path((0, 0), (1, 1))\n]\n";
    fs::write(dir.path().join("main.fol"), described).unwrap();
    let output = folio(dir.path(), &["check", "--strict-a11y"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

/// `[output] office` and `--office` (SPEC §11.5, D-2031-1): the
/// variant's own mode wins over the project's and the flag over both.
#[test]
fn office_mode_is_chosen_by_manifest_and_flag() {
    let manifest = format!(
        "{MANIFEST}\n[output]\noffice = \"editable\"\n\n[variants.paper]\ntargets = [\"docx\"]\n\n\
         [variants.slides]\ntargets = [\"pptx\"]\noffice = \"match-pdf\"\n"
    );
    let dir = project(&[("folio.toml", &manifest), ("main.fol", "Text.\n")]);
    let run = |args: &[&str]| {
        let output = folio(dir.path(), args);
        assert!(output.status.success(), "{}", stderr(&output));
        ["out/main-paper.docx", "out/main-slides.pptx"]
            .map(|f| fs::read(dir.path().join(f)).unwrap())
    };
    // The paper takes the project's mode, the slides their own.
    let [paper, slides] = run(&["build"]);
    // The flag replaces both.
    let [matching, same] = run(&["build", "--office", "match-pdf"]);
    assert_ne!(matching, paper);
    assert_eq!(same, slides);
    let [same, editable] = run(&["build", "--office", "editable"]);
    assert_eq!(same, paper);
    assert_ne!(editable, slides);
    let output = folio(dir.path(), &["build", "--office", "pretty"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
}

/// `--comments` (SPEC §12.5): the remarks in the sources go into the
/// Word file as Word comments; without the flag they do not.
#[test]
fn comments_go_into_word_files_when_asked() {
    let manifest = format!("{MANIFEST}\n[variants.paper]\ntargets = [\"docx\"]\n");
    let dir = project(&[
        ("folio.toml", &manifest),
        ("main.fol", "A ball/*? Adam: Which ball? */ falls.\n"),
    ]);
    let read = |dir: &Path| fs::read(dir.join("out/main-paper.docx")).unwrap();
    let has = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|w| w == what);

    let output = folio(dir.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!has(&read(dir.path()), b"word/comments.xml"));

    let output = folio(dir.path(), &["build", "--comments"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(has(&read(dir.path()), b"word/comments.xml"));
}

/// A deck of two slides, the second of two steps.
fn deck_project() -> tempfile::TempDir {
    let manifest = format!(
        "{MANIFEST}styles = [\"styles/main.fsty\"]\n\n\
         [variants.slides]\ntargets = [\"pptx\"]\n"
    );
    project(&[
        ("folio.toml", &manifest),
        (
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
             slide { transition: fade 300ms; }\n",
        ),
        (
            "main.fol",
            "#slide[\n  = Forces\n\n  One.\n]\n\n\
             #slide[\n  = Motion\n\n  Two. #pause\n\n  Three.\n]\n",
        ),
    ])
}

/// A deck's export report ends with its animation coverage (#127): a line
/// per slide that has steps or animates, then the totals; in the JSON
/// document, an `animation` item per slide and the `coverage` in sum.
#[test]
fn report_export_lists_a_deck_s_animation_coverage() {
    let dir = deck_project();
    let output = folio(dir.path(), &["check", "--report", "export"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "export report of slides (pptx):\n  \
         font Source Serif 4: not embedded, recipients need it\n  \
         main.fol:1:2: slide 1: 1 step on 1 slide; transition Fade\n  \
         main.fol:7:2: slide 2: 2 steps on 1 slide; 1 click: entrance Appear; transition Fade\n  \
         animation coverage of 2 slides, on 2 PowerPoint slides: \
         1 native effect on 1 slide, 2 transitions\n"
    );
    let output = folio(
        dir.path(),
        &["check", "--report", "export", "--diagnostics", "json"],
    );
    let document: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    let export = &document["export"][0];
    let items = export["items"].as_array().unwrap();
    let second = items.iter().find(|i| i["slide"] == 2).unwrap();
    assert_eq!(
        *second,
        serde_json::json!({
            "kind": "animation",
            "slide": 2,
            "powerpoint_slide": 2,
            "title": null,
            "steps": 2,
            "slides": 1,
            "clicks": 1,
            "effects": [{ "class": "entrance", "preset": "Appear", "count": 1 }],
            "swaps": 0,
            "splits": [],
            "motions": 0,
            "flipbooks": 0,
            "timed": 0,
            "interactive": 0,
            "frame_slides": 0,
            "samples": 0,
            "transition": "Fade",
            "still": [],
            "location": {
                "path": "main.fol",
                "bytes": { "start": 31, "end": 75 },
                "start": { "line": 7, "column": 2 },
                "end": { "line": 13, "column": 2 },
            },
        })
    );
    assert_eq!(export["coverage"]["powerpoint_slides"], 2);
    assert_eq!(export["coverage"]["effects"], 1);
    assert_eq!(export["coverage"]["transitions"], 2);
}

/// Two lessons that include the same activity, which has an image.
fn lessons() -> tempfile::TempDir {
    let lesson = |title: &str| format!("= {title}\n\n#include \"/activities/ramp.fol\"\n");
    project(&[
        (
            "folio.toml",
            &MANIFEST.replace("main.fol", "lessons/energy/slides.fol"),
        ),
        ("lessons/energy/slides.fol", &lesson("Energy")),
        ("lessons/forces/slides.fol", &lesson("Forces")),
        (
            "activities/ramp.fol",
            "Release the trolley.\n\n#image(\"ramp.svg\", alt: \"A ramp\", width: 20%)\n",
        ),
        (
            "activities/ramp.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\">\
             <path d=\"M0 20L40 20L40 0Z\"/></svg>",
        ),
    ])
}

/// One project holds several documents, and `--entry` chooses the one to
/// build, each to a file of its own, with `folio.toml` as it is (#2097).
#[test]
fn builds_the_document_chosen_by_entry() {
    let dir = lessons();
    let root = dir.path();
    let manifest = fs::read(root.join("folio.toml")).unwrap();
    let forces = "lessons/forces/slides.fol";
    let run = |dir: &Path, args: &[&str]| {
        let output = folio(dir, args);
        assert!(output.status.success(), "{}", stderr(&output));
        stderr(&output)
    };
    assert!(run(root, &["build"]).ends_with("wrote out/lessons/energy/slides.pdf\n"));
    let energy = fs::read(root.join("out/lessons/energy/slides.pdf")).unwrap();
    let wrote = run(root, &["build", "--entry", forces]);
    assert!(wrote.ends_with("wrote out/lessons/forces/slides.pdf\n"));
    let read = |path: &str| fs::read(root.join(path)).unwrap();
    assert_eq!(read("out/lessons/energy/slides.pdf"), energy);
    assert_ne!(read("out/lessons/forces/slides.pdf"), energy);
    assert_eq!(read("folio.toml"), manifest);

    // A path from the current directory names the file too, before one of
    // the same name at the top of the project.
    fs::write(root.join("slides.fol"), "= Top\n").unwrap();
    fs::remove_dir_all(root.join("out")).unwrap();
    let inside = root.join("lessons/forces");
    run(&inside, &["build", "--entry", "slides.fol"]);
    assert!(root.join("out/lessons/forces/slides.pdf").is_file());
    assert!(!root.join("out/lessons/energy").exists());

    // The other commands take the document too.
    run(root, &["check", "--entry", forces]);
    let output = folio(root, &["query", "heading", "--entry", forces]);
    assert!(output.status.success(), "{}", stderr(&output));
    let found = String::from_utf8(output.stdout).unwrap();
    assert!(found.contains("Forces") && !found.contains("Energy"));
    fs::write(root.join(forces), "=  Forces\n").unwrap();
    run(root, &["fmt", "--check"]);
    let output = folio(root, &["fmt", "--check", "--entry", forces]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains(forces), "{}", stderr(&output));
}

#[test]
fn an_entry_that_cannot_be_built_is_an_error() {
    let dir = lessons();
    let root = dir.path();
    let fails = |args: &[&str], expected: &str| {
        let output = folio(root, args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let text = stderr(&output);
        assert!(text.contains(expected), "{args:?}: {text}");
        assert!(!root.join("out").exists(), "{args:?}");
    };
    fails(
        &["build", "--entry", "lessons/none.fol"],
        "lessons/none.fol",
    );
    fails(&["build", "--entry", "folio.toml"], "--entry: ");
    fails(&["build", "--entry", "../slides.fol"], "--entry: ");
    // An output path that would have one lesson replace another.
    let manifest = fs::read_to_string(root.join("folio.toml")).unwrap();
    fs::write(
        root.join("folio.toml"),
        format!("{manifest}\n[output]\npath = \"out/{{stem}}.{{ext}}\"\n"),
    )
    .unwrap();
    fails(
        &["build", "--entry", "lessons/forces/slides.fol"],
        "hint: add `{dir}` to the path",
    );
}
