//! Structural editing of formulas through the host API (SPEC §12.4, #155):
//! a formula's slots and stops read from an open buffer, operations made
//! as transactions that the next compile sees, with the caret after each.

use folio_node::edit::Editing;
use folio_node::host::Host;
use folio_node::math::{Caret, MathOp};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.1.0-alpha.10\"\nlang = \"en-GB\"\n";

fn op(json: serde_json::Value) -> MathOp {
    serde_json::from_value(json).unwrap()
}

#[test]
fn a_fraction_written_structurally_is_compiled() {
    let main = "Speed: \n";
    let mut host = Host::new(MANIFEST, None).unwrap();
    host.set_source("main.fol", main).unwrap();
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();

    let edit = |editing: &mut Editing, host: &mut Host, op: MathOp| {
        let edit = editing
            .math_edit(host, "main.fol", "Math", Some(1), &op)
            .unwrap();
        assert!(!edit.event.changes.is_empty() || edit.caret.is_some());
        edit.caret
    };
    let caret = edit(
        &mut editing,
        &mut host,
        op(serde_json::json!({"op": "insertFormula", "at": 7})),
    )
    .unwrap();
    let caret = edit(
        &mut editing,
        &mut host,
        op(serde_json::json!({"op": "insertText", "caret": caret, "text": "v"})),
    )
    .unwrap();
    let caret = edit(
        &mut editing,
        &mut host,
        op(serde_json::json!({"op": "insertText", "caret": caret, "text": "="})),
    )
    .unwrap();
    let caret = edit(
        &mut editing,
        &mut host,
        op(serde_json::json!({"op": "insert", "caret": caret, "structure": {"kind": "fraction"}})),
    )
    .unwrap();
    let caret = edit(
        &mut editing,
        &mut host,
        op(serde_json::json!({"op": "insertText", "caret": caret, "text": "s"})),
    )
    .unwrap();
    let caret = edit(
        &mut editing,
        &mut host,
        op(serde_json::json!({"op": "tidy", "caret": caret})),
    )
    .unwrap();
    assert_eq!(editing.text("main.fol").unwrap(), "Speed: $v = s/()$\n");

    // The formula as the editor reads it: Tab goes to the denominator.
    let formula = editing.math_formula(None, "main.fol", caret.at).unwrap();
    let stops: Vec<Caret> = serde_json::from_value(formula["stops"].clone()).unwrap();
    let den = formula["slots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"]["type"] == "denominator")
        .unwrap();
    let start = den["range"]["start"].as_u64().unwrap() as usize;
    assert!(stops.iter().any(|s| s.at == start && s.slot.start == start));
    let den = Caret {
        slot: start..start,
        at: start,
    };
    let caret = edit(
        &mut editing,
        &mut host,
        op(serde_json::json!({"op": "insertText", "caret": den, "text": "t"})),
    )
    .unwrap();
    edit(
        &mut editing,
        &mut host,
        op(serde_json::json!({"op": "tidy", "caret": caret})),
    );
    assert_eq!(editing.text("main.fol").unwrap(), "Speed: $v = s/t$\n");

    // The project compiles it as one given the text from the start.
    let built = host.compile(None, "pdf", None).unwrap();
    assert!(!built.has_errors, "{}", built.diagnostics);
    let mut fresh = Host::new(MANIFEST, None).unwrap();
    fresh.set_source("main.fol", "Speed: $v = s/t$\n").unwrap();
    assert_eq!(
        built.output,
        fresh.compile(None, "pdf", None).unwrap().output
    );

    // A refused operation changes nothing; undo takes the steps back.
    let bad = op(
        serde_json::json!({"op": "insertText", "caret": {"slot": {"start": 0, "end": 1}, "at": 0}, "text": "x"}),
    );
    assert!(
        editing
            .math_edit(&mut host, "main.fol", "Math", None, &bad)
            .is_err()
    );
    while editing.state("main.fol").unwrap().undo_label.is_some() {
        editing.undo(&mut host, "main.fol").unwrap();
    }
    assert_eq!(editing.text("main.fol").unwrap(), main);
    assert_eq!(
        editing.math_formula(None, "main.fol", 3).unwrap(),
        serde_json::Value::Null
    );
}

#[test]
fn a_quantity_is_the_units_components_and_its_arguments_are_named() {
    let units = format!("{MANIFEST}\n[components]\nunits = {{}}\n");
    let mut host = Host::new(&units, None).unwrap();
    host.set_source("main.fol", "$x$\n").unwrap();
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let insert = op(serde_json::json!({"op": "insert",
        "caret": {"slot": {"start": 1, "end": 2}, "at": 2},
        "structure": {"kind": "quantity"}}));
    let edit = editing
        .math_edit(&mut host, "main.fol", "Math", None, &insert)
        .unwrap();
    assert_eq!(editing.text("main.fol").unwrap(), "$x qty(, \"\")$\n");
    let caret = edit.caret.unwrap();
    let typed = op(serde_json::json!({"op": "insertText", "caret": caret, "text": "9.81e0"}));
    editing
        .math_edit(&mut host, "main.fol", "Math", None, &typed)
        .unwrap();
    assert_eq!(editing.text("main.fol").unwrap(), "$x qty(9.81e0, \"\")$\n");

    // With the project, each argument is named by its parameter.
    let formula = editing.math_formula(Some(&host), "main.fol", 1).unwrap();
    let params: Vec<_> = formula["slots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["kind"]["type"].clone(), s["param"].clone()))
        .collect();
    assert!(
        params.contains(&("argument".into(), "value".into())),
        "{params:?}"
    );
    assert!(
        params.contains(&("text".into(), "unit".into())),
        "{params:?}"
    );
    let bare = editing.math_formula(None, "main.fol", 1).unwrap();
    assert!(
        bare["slots"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["param"].is_null())
    );

    // Without the units component no quantity is written.
    let mut host = Host::new(MANIFEST, None).unwrap();
    host.set_source("main.fol", "$x$\n").unwrap();
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    assert!(
        editing
            .math_edit(&mut host, "main.fol", "Math", None, &insert)
            .is_err()
    );
    assert_eq!(editing.text("main.fol").unwrap(), "$x$\n");
}
