//! What an editor's panels ask of a project (`folio_node::language`):
//! completion, hover, the inspector, computed styles, the insert menu and
//! a build's diagnostics, as JSON with byte offsets.

use folio_node::host::Host;

const MAIN: &str = "= Forces\n\n#figure(placement: top, class: \"wide\")[A] <fig:a>\n\n#fig\n";

fn host() -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         styles = [\"main.fsty\"]\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", MAIN).expect("a source");
    host.set_source("main.fsty", "figure { space-before: 6pt; }\n")
        .expect("a sheet");
    host
}

#[test]
fn completion_and_hover() {
    let host = host();
    let end = MAIN.rfind("#fig").unwrap() + 4;
    let completion = host.complete("main.fol", end).expect("items");
    let items = completion["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|i| i["label"] == "figure" && i["kind"] == "element")
    );
    assert_eq!(completion["range"]["end"], end);
    let hover = host
        .hover("main.fol", MAIN.find("figure").unwrap() + 1)
        .expect("documented");
    assert!(hover["text"].as_str().unwrap().contains("figure"));
}

#[test]
fn the_inspector_and_styles_of_a_figure() {
    let host = host();
    let byte = MAIN.find("placement").unwrap();
    let found = host
        .inspect("pdf", None, "main.fol", byte, None)
        .unwrap()
        .unwrap();
    assert_eq!(found["element"]["name"], "figure");
    assert!(found["element"]["node"].as_u64().is_some());
    assert_eq!(found["label"], "fig:a");
    assert_eq!(found["classes"], serde_json::json!(["wide"]));
    let placement = found["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "placement")
        .expect("a placement field");
    assert_eq!(placement["written"]["text"], "top");

    let styles = host
        .styles("pdf", None, "main.fol", byte, None)
        .unwrap()
        .unwrap();
    let space = styles["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "space-before")
        .unwrap();
    assert_eq!(space["source"], "declared");
    assert_eq!(space["declaration"]["path"], "main.fsty");
    assert_eq!(space["declaration"]["selector"], "figure");

    assert!(
        host.inspect("pdf", None, "main.fol", 10_000, None)
            .unwrap()
            .is_none()
    );
    assert!(host.inspect("nope", None, "main.fol", byte, None).is_err());
}

#[test]
fn the_insert_menu_and_a_check() {
    let host = host();
    let items = host.insertable();
    let figure = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "figure")
        .unwrap();
    assert_eq!(figure["kind"], "float");
    let checked = host.check("pdf", None, None).unwrap();
    assert!(checked.has_errors);
    let diagnostics: serde_json::Value = serde_json::from_str(&checked.diagnostics).unwrap();
    // `#fig` names no element.
    assert!(
        diagnostics
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == "error"),
        "{diagnostics}"
    );
}

/// A declaration of a bundled package's sheet is shown as written, with no
/// place to open: its file is the compiler's (D-1588-4).
#[test]
fn a_bundled_packages_declarations_have_no_place() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.1.0-alpha.10\"\nlang = \"en\"\n\n[components]\nexam = {}\n";
    let mut host = Host::new(manifest, None).unwrap();
    host.set_source("main.fol", "#question[Text]\n").unwrap();
    let styles = host
        .styles("pdf", None, "main.fol", 2, None)
        .unwrap()
        .unwrap();
    let declared: Vec<_> = styles["properties"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| &p["declaration"])
        .filter(|d| d["origin"] == "component")
        .collect();
    assert!(!declared.is_empty());
    for declaration in declared {
        assert!(declaration["path"].is_null(), "{declaration:#}");
        assert!(declaration["text"].is_string(), "{declaration:#}");
    }
}
