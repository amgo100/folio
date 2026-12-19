//! Margin notes on the page (#150): a click in the margin column adds a
//! sidenote at the end of the body line beside it, and a sidenote dropped
//! on the body is anchored again where it lands.

use folio_node::edit::{Editing, Op};
use folio_node::host::Host;

const MAIN: &str = "First line of text, long enough to wrap over more than one line of \
                    the body so that a click beside it finds a line end.\n\n\
                    Second paragraph.#sidenote[A note.] More words after it.\n";

fn host() -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         styles = [\"main.fsty\"]\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", MAIN).expect("a source");
    host.set_source(
        "main.fsty",
        "page { page-size: A5; margin-outer: 45mm; margin-column: outer, width 34mm, gap 5mm; }\n",
    )
    .expect("a stylesheet");
    host
}

fn apply(host: &mut Host, ops: &serde_json::Value) -> String {
    let ops: Vec<Op> = serde_json::from_value(ops.clone()).unwrap();
    let mut editing = Editing::new();
    editing.open(host, "main.fol").unwrap();
    editing
        .transact(host, "main.fol", "Note", None, &ops)
        .unwrap();
    editing.text("main.fol").unwrap().to_string()
}

#[test]
fn a_click_in_the_margin_adds_a_note_at_the_line_beside_it() {
    let mut host = host();
    let pages = host.pages("pdf", None, None).expect("laid out");
    let margin = pages.margin_column(0).expect("a margin column");
    let x = margin["x"].as_f64().unwrap() + 5.0;
    // Beside the first line of the body: a little below the column's top.
    let y = margin["y"].as_f64().unwrap() + 6.0;
    let add = host
        .add_note(&pages, 0, x, y, "sidenote")
        .unwrap()
        .expect("a note");
    assert_eq!(add.path, "main.fol");
    // A click in the body adds none; another kind is refused.
    let body = pages.note_anchor(0, 60.0, y).expect("an anchor");
    assert!(body["height"].as_f64().unwrap() > 0.0);
    assert!(
        host.add_note(&pages, 0, 60.0, y, "sidenote")
            .unwrap()
            .is_none()
    );
    assert!(host.add_note(&pages, 0, x, y, "footnote").is_err());
    let text = apply(&mut host, &add.ops);
    let at = text.find("#sidenote[]").expect("the note");
    // At the end of the first line: after a word, before the line's break.
    assert!(at < MAIN.find("\n\n").unwrap(), "{text}");
    assert!(
        text[..at].ends_with(|c: char| c.is_alphanumeric() || c == ','),
        "{text}"
    );
}

#[test]
fn a_dropped_note_is_anchored_where_it_lands() {
    let mut host = host();
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let note = elements
        .iter()
        .position(|e| e.name == "sidenote")
        .expect("the note");
    let paragraph = elements.iter().position(|e| e.name == "paragraph").unwrap();
    // A paragraph is not a note.
    assert!(host.move_note(&pages, paragraph, 0, 60.0, 60.0).is_err());
    // Dropped at the start of the first line.
    let margin = pages.margin_column(0).unwrap();
    let top = margin["y"].as_f64().unwrap() + 6.0;
    let moved = host
        .move_note(&pages, note, 0, 0.0, top)
        .unwrap()
        .expect("a move");
    let text = apply(&mut host, &moved.ops);
    assert!(text.starts_with("#sidenote[A note.]First line"), "{text}");
    assert!(text.contains("Second paragraph. More words"), "{text}");
}
