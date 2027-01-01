//! Style editing for a style panel and a master editor
//! (`folio_node::style_edit`, #152): changes answered as JSON and made
//! through an `Editor` as `editSource` operations, one undo step each, with
//! the open buffers kept in step through a promotion's check.

use folio_node::edit::{Editing, Op};
use folio_node::host::Host;
use serde_json::{Value, json};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.1.0-alpha.10\"\nlang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                        [formatting]\noverrides-sheet = \"overrides.fsty\"\n";

const MAIN: &str = "= Forces\n\n#figure(override: (space-after: 20pt))[A] <fig:a>\n";
const SHEET: &str = "heading {\n  font-size: 14pt;\n}\n";

fn host(manifest: &str) -> Host {
    let mut host = Host::new(manifest, None).unwrap();
    host.set_source("main.fol", MAIN).unwrap();
    host.set_source("main.fsty", SHEET).unwrap();
    host.set_source("overrides.fsty", "").unwrap();
    host
}

/// Makes a change as an editor does: an `editSource` transaction per file.
fn make(host: &mut Host, editing: &mut Editing, change: &Value) {
    for file in change["files"].as_array().unwrap() {
        let path = file["path"].as_str().unwrap();
        editing.open(host, path).unwrap();
        let ops: Vec<Op> = serde_json::from_value(json!([{
            "op": "editSource",
            "range": file["range"],
            "text": file["text"],
        }]))
        .unwrap();
        editing.transact(host, path, "Style", None, &ops).unwrap();
    }
}

#[test]
fn a_heading_rule_is_edited_through_the_editor() {
    let mut host = host(MANIFEST);
    let mut editing = Editing::new();
    assert_eq!(host.stylesheets(), ["main.fsty", "overrides.fsty"]);
    let style = host
        .element_style("pdf", None, "main.fol", 2, None)
        .unwrap()
        .expect("the heading");
    assert_eq!(style["name"], "heading");
    assert_eq!(style["formatting"]["kind"], "overrides");
    let rule = style["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["selector"] == "heading")
        .unwrap()
        .clone();
    let change = host
        .set_declaration(
            &json!({ "path": "main.fsty", "start": rule["range"]["start"] }),
            "font-size",
            Some("18pt"),
        )
        .unwrap();
    make(&mut host, &mut editing, &change);
    assert_eq!(
        editing.text("main.fsty").unwrap(),
        "heading {\n  font-size: 18pt;\n}\n"
    );
    assert_eq!(host.world().source("main.fol").unwrap().text(), MAIN);
    editing.undo(&mut host, "main.fsty").unwrap();
    assert_eq!(editing.text("main.fsty").unwrap(), SHEET);

    let rules = host.style_rules("main.fsty").unwrap();
    assert_eq!(rules[0]["declarations"][0]["value"], "14pt");
    let masters = host.masters();
    assert!(
        masters["pageProperties"]
            .as_array()
            .unwrap()
            .contains(&json!("page-size"))
    );
    let change = host
        .set_master_property(
            None,
            &json!({ "kind": "page", "master": "page.landscape" }),
            "page-size",
            Some("A4 landscape"),
        )
        .unwrap();
    make(&mut host, &mut editing, &change);
    assert_eq!(host.masters()["pages"][0]["master"]["name"], "landscape");
}

/// A promotion is checked in the project and answered as a change; the
/// editor's buffers stay in step, so the change is made through them.
#[test]
fn a_promotion_is_made_through_the_editor() {
    let mut host = host(MANIFEST);
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    editing.open(&host, "overrides.fsty").unwrap();
    let byte = MAIN.find("#figure").unwrap() + 2;
    let change = host
        .promote("main.fol", byte, &json!({ "kind": "id" }))
        .unwrap();
    make(&mut host, &mut editing, &change);
    assert_eq!(
        editing.text("main.fol").unwrap(),
        "= Forces\n\n#figure[A] <fig:a>\n"
    );
    assert!(
        editing
            .text("overrides.fsty")
            .unwrap()
            .contains("#{fig:a} {\n  space-after: 20pt;\n}")
    );
}

/// Strict mode without an overrides sheet formats only classes.
#[test]
fn strict_mode_without_a_sheet_refuses_one_element() {
    let manifest = MANIFEST.replace(
        "[formatting]\noverrides-sheet = \"overrides.fsty\"\n",
        "[formatting]\nmode = \"strict\"\n",
    );
    let host = host(&manifest);
    let byte = MAIN.find("#figure").unwrap() + 2;
    let style = host
        .element_style("pdf", None, "main.fol", byte, None)
        .unwrap()
        .unwrap();
    assert_eq!(style["formatting"]["kind"], "classes-only");
    let refused = host
        .format_element("pdf", None, "main.fol", byte, None, "color", Some("red"))
        .unwrap_err();
    assert!(refused.0.contains("classes"), "{}", refused.0);
}

/// A package's slide masters are listed with its name, and a change of one
/// is refused (D-2047-1).
#[test]
fn a_packages_masters_are_named_and_not_changed() {
    let manifest =
        format!("{MANIFEST}\n[components]\n\"@school/theme\" = {{ path = \"theme\" }}\n");
    let mut host = host(&manifest);
    host.set_file(
        "theme/folio-package.toml",
        b"[package]\nname = \"@school/theme\"\nversion = \"1.0.0\"\nfolio-component = \"1\"\n\
          edition = \"2027\"\nstyle = [\"deck.fsty\"]\n"
            .to_vec(),
    )
    .unwrap();
    host.set_source("theme/lib.fol", "").unwrap();
    host.set_source(
        "theme/deck.fsty",
        "slide-master \"Theme\" { slide-size: 4:3; }\n",
    )
    .unwrap();
    let masters = host.masters();
    let rule = &masters["slides"][0]["rules"][0];
    assert_eq!(rule["package"], "@school/theme", "{masters:#}");
    assert_eq!(rule["path"], "theme/deck.fsty");
    let refused = host.set_master_property(
        None,
        &json!({ "kind": "slide", "name": "Theme" }),
        "slide-size",
        Some("16:9"),
    );
    assert!(refused.is_err());
}
