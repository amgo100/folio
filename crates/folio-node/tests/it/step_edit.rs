//! What the step strip asks of the core (`folio_node::step_edit`, #154): a
//! deck's steps and controls, the changes that move a control and write its
//! steps, and a live region's samples read and written.

use folio_node::host::Host;
use serde_json::json;

const MAIN: &str = "#slide[\n= Motion\n\n#uncover(\"2-\")[Later.]\n\n#pause\nLast.\n\n#slider(\"angle\", min: 10, max: 80, value: 45)\n#live(reserve: (100%, 3cm), samples: ((angle: 30),), (angle) => [Angle #angle.])\n]\n";

fn host() -> Host {
    let mut host = Host::new(
        "[components]\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", MAIN).expect("a source");
    host
}

/// `text` with a change made.
fn apply(text: &str, change: &serde_json::Value) -> String {
    let file = &change["files"][0];
    let start = file["range"]["start"].as_u64().unwrap() as usize;
    let end = file["range"]["end"].as_u64().unwrap() as usize;
    format!(
        "{}{}{}",
        &text[..start],
        file["text"].as_str().unwrap(),
        &text[end..]
    )
}

#[test]
fn a_decks_steps_and_controls_are_listed() {
    let host = host();
    let slides = host.deck_steps("pdf", None).unwrap().expect("a deck");
    let slide = &slides[0];
    assert_eq!(slide["steps"], 2);
    let kinds: Vec<_> = slide["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["kind"].as_str().unwrap(), c["first"].as_u64().unwrap()))
        .collect();
    assert!(kinds.contains(&("uncover", 2)), "{kinds:?}");
    assert!(kinds.contains(&("pause", 2)), "{kinds:?}");
    let uncover = slide["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "uncover")
        .unwrap();
    assert_eq!(uncover["spec"]["text"], "\"2-\"");
    assert_eq!(uncover["place"]["path"], "main.fol");
}

#[test]
fn a_control_is_moved_and_its_steps_written() {
    let host = host();
    let at = MAIN.find("#uncover").unwrap() + 2;
    let moved = host
        .move_step("pdf", None, "main.fol", at, None, 1)
        .unwrap();
    assert_eq!(moved["undo"], "Move to step 1");
    assert!(apply(MAIN, &moved).contains("#uncover(\"1-\")"));
    let set = host
        .set_steps("pdf", None, "main.fol", at, None, "2-3")
        .unwrap();
    assert!(apply(MAIN, &set).contains("#uncover(\"2-3\")"));
    assert!(
        host.set_steps("pdf", None, "main.fol", at, None, "3-2")
            .is_err()
    );
    // A pause's steps follow from where it stands.
    let pause = MAIN.find("#pause").unwrap() + 2;
    assert!(
        host.move_step("pdf", None, "main.fol", pause, None, 2)
            .is_err()
    );
}

#[test]
fn a_live_regions_samples_are_read_and_written() {
    let host = host();
    let at = MAIN.find("#live").unwrap() + 2;
    let found = host
        .live_samples("pdf", None, "main.fol", at, None)
        .unwrap();
    assert_eq!(found["samples"], json!([[["angle", "30"]]]));
    assert_eq!(found["params"], json!(["angle"]));
    let change = host
        .set_samples(
            "pdf",
            None,
            "main.fol",
            at,
            None,
            &json!([[["angle", 20]], [["angle", "70"]]]),
        )
        .unwrap();
    assert!(
        apply(MAIN, &change).contains("samples: ((angle: 20), (angle: 70)),"),
        "{}",
        apply(MAIN, &change)
    );
    assert!(
        host.set_samples("pdf", None, "main.fol", at, None, &json!([[["height", 2]]]))
            .is_err()
    );
    assert!(
        host.set_samples("pdf", None, "main.fol", at, None, &json!({ "angle": 2 }))
            .is_err()
    );
}
