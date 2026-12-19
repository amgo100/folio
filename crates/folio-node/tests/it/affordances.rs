//! Inspector forms and the insert menu (`folio_node::affordances`, #151):
//! a question's marks as a spinner, and the exam's entries in the menu,
//! as JSON, made by the `insertElement` and `setField` operations.

use folio_node::edit::Op;
use folio_node::host::Host;

const MAIN: &str = "#exam.question(marks: 2)[Why?]\n";

fn host() -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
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
