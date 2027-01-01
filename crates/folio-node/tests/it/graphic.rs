//! Graphic editing through the host API (SPEC §9.6, #156): the free-body
//! diagram of §9.1 read as parts, an arrow's end dragged, the block moved
//! and a label dragged along its arrow, each as an edit the next read
//! sees, and undone; and the graphic editor drawing new parts on the
//! addon.

use folio_node::edit::Editing;
use folio_node::graphic::GraphicOp;
use folio_node::host::Host;
use serde_json::{Value, json};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.1.0-alpha.10\"\nlang = \"en-GB\"\nstyles = [\"main.fsty\"]\n";

const FBD: &str = "#draw(unit: 1cm)[\n\
                   \x20 #shape(rect((0, 0), (3, 1.5)), class: \"block\")\n\
                   \x20 #arrow((1.5, 1.5), (1.5, 3), class: \"force\", label: $R$)\n\
                   \x20 #arrow((1.5, 0), (1.5, -1.5), class: \"force weight\", label: $W$)\n\
                   ] <fig:fbd>\n";

fn op(json: Value) -> GraphicOp {
    serde_json::from_value(json).unwrap()
}

#[test]
fn the_free_body_diagram_dragged_through_the_host() {
    let mut host = Host::new(MANIFEST, None).unwrap();
    host.set_source("main.fsty", "arrow.force { stroke: 1.2pt; }\n")
        .unwrap();
    host.set_source("main.fol", FBD).unwrap();
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let read = |host: &Host| host.graphic("pdf", None, "main.fol", 3).unwrap();

    let g = read(&host);
    assert_eq!(g["parts"].as_array().unwrap().len(), 3);
    assert_eq!(g["parts"][1]["rules"][0]["selector"], "arrow.force");
    assert_eq!(g["grid"], json!([0.1, 0.1]));
    let head = &g["parts"][1]["points"][1];
    assert_eq!(head["at"], json!([1.5, 3.0]));
    assert_eq!(head["draggable"], true);

    // A drag of the head, its moves one undo step: each writes the point
    // where the last left it.
    for y in [3.2, 3.5] {
        let g = read(&host);
        let point = g["parts"][1]["points"][1]["range"].clone();
        let event = editing
            .graphic_edit(
                &mut host,
                "main.fol",
                "Drag point",
                Some(7),
                &op(json!({"op": "setPoint", "point": point, "x": 2, "y": y})),
            )
            .unwrap();
        assert!(!event.changes.is_empty());
    }
    let g = read(&host);
    assert_eq!(g["parts"][1]["points"][1]["at"], json!([2.0, 3.5]));
    let call = g["parts"][0]["call"].clone();
    editing
        .graphic_edit(
            &mut host,
            "main.fol",
            "Move",
            None,
            &op(json!({"op": "move", "call": call, "dx": 0.5, "dy": 0})),
        )
        .unwrap();
    let g = read(&host);
    assert_eq!(g["parts"][0]["points"][0]["at"], json!([0.5, 0.0]));

    // The weight's label dragged to the start of its arrow.
    let start = &g["parts"][2]["outline"][0];
    let change = host
        .graphic_label(
            "pdf",
            None,
            "main.fol",
            3,
            2,
            start["x"].as_f64().unwrap(),
            start["y"].as_f64().unwrap(),
        )
        .unwrap();
    let file = &change["files"][0];
    assert_eq!(file["path"], "main.fol");
    assert!(
        file["text"]
            .as_str()
            .unwrap()
            .contains("label-position: \"start\"")
    );

    // A point that is no literal is refused.
    assert!(
        editing
            .graphic_edit(
                &mut host,
                "main.fol",
                "Drag point",
                None,
                &op(json!({"op": "setPoint", "point": {"start": 0, "end": 1}, "x": 0, "y": 0})),
            )
            .is_err()
    );
    // Undo gives the diagram back.
    editing.undo(&mut host, "main.fol").unwrap();
    assert!(
        editing.text("main.fol").unwrap().contains("(2, 3.5)"),
        "the move undone alone"
    );
    editing.undo(&mut host, "main.fol").unwrap();
    assert_eq!(
        editing.text("main.fol").unwrap(),
        FBD,
        "the drag is one step"
    );
    assert_eq!(editing.text("main.fol").unwrap(), FBD);
}

/// The own centre and baseline (API 0.2.54, #965).
#[test]
fn the_own_points_set_through_the_host() {
    let mut host = Host::new(MANIFEST, None).unwrap();
    host.set_source("main.fsty", "").unwrap();
    host.set_source("main.fol", FBD).unwrap();
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let read = |host: &Host| host.graphic("pdf", None, "main.fol", 3).unwrap();
    assert_eq!(read(&host)["center"]["written"], false);
    for edit in [
        json!({"op": "setCenter", "draw": {"start": 1, "end": 1}, "x": 1.5, "y": 0}),
        json!({"op": "setBaseline", "draw": {"start": 1, "end": 1}, "y": 0.5}),
    ] {
        editing
            .graphic_edit(&mut host, "main.fol", "Move", None, &op(edit))
            .unwrap();
    }
    let g = read(&host);
    assert_eq!(g["center"]["at"], json!([1.5, 0.0]));
    assert_eq!(g["center"]["written"], true);
    assert_eq!(g["baseline"]["at"][1], 0.5);
    assert_eq!(g["baseline"]["draggable"], true);
    assert!(
        editing
            .text("main.fol")
            .unwrap()
            .starts_with("#draw(unit: 1cm, center: (1.5, 0), baseline: 0.5)[")
    );
}

#[test]
fn a_drawing_is_read_on_the_pages_of_each_version() {
    let versions = ["A", "B", "C", "D"];
    let manifest = format!(
        "{MANIFEST}versions = [\"A\", \"B\", \"C\", \"D\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n"
    );
    let mut host = Host::new(&manifest, None).unwrap();
    host.set_source(
        "main.fsty",
        "heading { break-before: page; }\narrow.force { stroke: 1.2pt; }\n",
    )
    .unwrap();
    let text = format!(
        "#for q in shuffle((\"One\", \"Two\", \"Three\", \"Four\"), seed: version) [\n\
         = #q\n\n\
         #if q == \"One\" [\n{FBD}]\n]\n"
    );
    host.set_source("main.fol", &text).unwrap();
    let at = text.find("#draw").unwrap() + 2;
    let pages: Vec<u64> = versions
        .iter()
        .map(|version| {
            let g = host
                .graphic_in("pdf", None, Some(version), "main.fol", at)
                .unwrap();
            assert_eq!(g["parts"].as_array().unwrap().len(), 3, "{g}");
            // Its parts' rules, read in the version's own build.
            assert_eq!(g["parts"][1]["rules"][0]["selector"], "arrow.force", "{g}");
            g["page"].as_u64().unwrap()
        })
        .collect();
    // Each version puts the drawing on the page of its question's place:
    // not all on one page.
    assert!(pages.iter().any(|p| *p != pages[0]), "{pages:?}");
    assert!(pages.iter().all(|p| *p < 4), "{pages:?}");
}

#[test]
fn a_drawing_only_some_versions_make_says_why_its_label_stays() {
    let manifest =
        format!("{MANIFEST}versions = [\"A\", \"B\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n");
    let mut host = Host::new(&manifest, None).unwrap();
    host.set_source("main.fsty", "").unwrap();
    let text = format!("Text.\n\n#if version == \"B\" [\n{FBD}]\n");
    host.set_source("main.fol", &text).unwrap();
    let at = text.find("#draw").unwrap() + 2;
    let g = host
        .graphic_in("pdf", Some("exam"), Some("B"), "main.fol", at)
        .unwrap();
    assert_eq!(g["parts"].as_array().unwrap().len(), 3, "{g}");
    let refused = host
        .graphic_label_in("pdf", Some("exam"), Some("B"), "main.fol", at, 2, 0.0, 0.0)
        .unwrap_err();
    assert!(refused.0.contains("only some versions"), "{}", refused.0);
}

/// `packages/graphic-editor/test/addon.mjs` on the addon built beside the
/// tests: the free-body diagram dragged, then a rectangle, circle, arrow,
/// path and label drawn with the tools and the arrow deleted (#160).
#[test]
fn the_graphic_editor_draws_on_the_addon() {
    use std::path::Path;
    use std::process::Command;
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the graphic editor's addon test is skipped");
        return;
    }
    let Some(addon) = crate::node::addon() else {
        eprintln!(
            "the addon was not built beside the tests: the graphic editor's addon test is skipped"
        );
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let copy = dir.path().join("folio.node");
    std::fs::copy(&addon, &copy).expect("the addon copies");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("node")
        .arg("--disable-warning=ExperimentalWarning")
        .arg("test/addon.mjs")
        .arg(&copy)
        .current_dir(root.join("packages/graphic-editor"))
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
