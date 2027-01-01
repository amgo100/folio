//! What the source pane asks of the core (`folio_node::source_pane`,
//! #157): go-to-definition, rename and *Edit source* from the pages.

use folio::span_map;
use folio_node::host::Host;

const MAIN: &str = "= Intro <intro>\n\nSee @intro.\n\n#for x in (1, 2) [Made ]\n\n#exam.question(marks: 1)[Why?]\n";

fn host() -> Host {
    let mut host = Host::new(
        "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", MAIN).expect("a source");
    host
}

#[test]
fn a_reference_is_defined_where_its_label_is_written() {
    let host = host();
    let at = MAIN.find("@intro").unwrap() + 2;
    let found = host.definition("main.fol", at);
    let found = found.as_array().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["kind"], "source");
    assert_eq!(found[0]["path"], "main.fol");
    let start = found[0]["range"]["start"].as_u64().unwrap() as usize;
    let end = found[0]["range"]["end"].as_u64().unwrap() as usize;
    assert!(
        MAIN[start..end].contains("intro"),
        "{:?}",
        &MAIN[start..end]
    );
    assert!(start < MAIN.find("See").unwrap());
}

#[test]
fn a_component_element_is_defined_by_its_schema_page() {
    let host = host();
    let at = MAIN.find("exam.question").unwrap() + 6;
    let found = host.definition("main.fol", at);
    let found = &found.as_array().unwrap()[0];
    assert_eq!(found["kind"], "schema");
    assert_eq!(found["name"], "exam.question");
    assert!(found["text"].as_str().unwrap().contains("marks"));
    // Nothing defined is written in plain text.
    assert!(
        host.definition("main.fol", MAIN.find("See").unwrap())
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_rename_answers_edits_of_each_file() {
    let host = host();
    let at = MAIN.find("@intro").unwrap() + 2;
    let renamed = host.rename("main.fol", at, "start").unwrap();
    assert_eq!(renamed["from"], "intro");
    assert_eq!(renamed["to"], "start");
    let files = renamed["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "main.fol");
    // Applied last first, the edits rename the label and its reference.
    let mut text = MAIN.to_owned();
    for edit in files[0]["edits"].as_array().unwrap().iter().rev() {
        let start = edit["range"]["start"].as_u64().unwrap() as usize;
        let end = edit["range"]["end"].as_u64().unwrap() as usize;
        text.replace_range(start..end, edit["text"].as_str().unwrap());
    }
    assert!(text.starts_with("= Intro <start>\n\nSee @start."), "{text}");
    // The project's text is unchanged.
    assert_eq!(host.world().source("main.fol").unwrap().text(), MAIN);
    let refused = host.rename("main.fol", at, "not a label").unwrap_err();
    assert!(refused.to_string().contains("is not a label"), "{refused}");
}

/// A point inside the first glyph that shows `text` on page 1.
fn point_of(host: &Host, text: &str) -> (f64, f64) {
    let pages = folio::pages(host.world(), folio::Target::Pdf, None)
        .unwrap()
        .unwrap();
    let glyphs = span_map::glyphs(&pages.pages[0].fragment);
    let placed = glyphs.iter().find(|g| g.text() == text).unwrap();
    let size = placed.run.size.to_pt();
    (
        placed.pos.x.to_pt() + size / 8.0,
        placed.pos.y.to_pt() - size / 4.0,
    )
}

#[test]
fn edit_source_jumps_to_the_loop_of_generated_text() {
    let host = host();
    let (x, y) = point_of(&host, "M");
    let found = host.source_at("pdf", None, None, 0, x, y).unwrap().unwrap();
    assert_eq!(found["class"], "generated");
    assert_eq!(found["jump"]["path"], "main.fol");
    let start = found["jump"]["range"]["start"].as_u64().unwrap() as usize;
    let end = found["jump"]["range"]["end"].as_u64().unwrap() as usize;
    assert!(
        MAIN[start..end].starts_with("for x in"),
        "{:?}",
        &MAIN[start..end]
    );

    // Text written as it is jumps to itself.
    let (x, y) = point_of(&host, "S");
    let found = host.source_at("pdf", None, None, 0, x, y).unwrap().unwrap();
    assert_eq!(found["class"], "literal");
    let start = found["jump"]["range"]["start"].as_u64().unwrap() as usize;
    assert_eq!(start, MAIN.find("See").unwrap());

    // Nothing of a source far off the text, nor on a page the build lacks.
    assert!(
        host.source_at("pdf", None, None, 0, 1.0, 1.0)
            .unwrap()
            .is_none()
    );
    assert!(
        host.source_at("pdf", None, None, 9, x, y)
            .unwrap()
            .is_none()
    );
    assert!(host.source_at("docx", None, None, 0, x, y).is_err());
}

/// `packages/panels/test/source-addon.mjs` on the addon built beside the
/// tests: on the acceptance exam, go-to-definition, a rename in one undo
/// step and *Edit source* through the panels (#157).
#[test]
fn the_panels_source_calls_on_the_addon() {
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
    let exam = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/acceptance");
    let output = Command::new("node")
        .arg("--disable-warning=ExperimentalWarning")
        .arg("test/source-addon.mjs")
        .arg(&copy)
        .arg(&exam)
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
