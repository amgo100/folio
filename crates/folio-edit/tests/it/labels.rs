//! Labels set on an element (#160): after a call, at the end of a
//! heading's line or a list item's first line; replaced and removed, with
//! undo back to the bytes before.

use folio_edit::{Buffer, EditError, Transaction, is_label};

use crate::{open, schemas};

fn check(
    text: &str,
    expected: &str,
    f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>,
) {
    let mut buffer = open(text);
    buffer.transact(&schemas(), "test", f).unwrap();
    assert_eq!(buffer.text(), expected);
    if text != expected {
        buffer.undo().unwrap();
        assert_eq!(buffer.text(), text);
    }
}

fn range(text: &str, of: &str) -> std::ops::Range<usize> {
    let start = text.find(of).unwrap();
    start..start + of.len()
}

const TEXT: &str = "= Waves\n\n#figure[#image(\"a.png\")][A wave]\n\n- first line\n  second\n";

#[test]
fn labels_a_call() {
    let el = "#figure[#image(\"a.png\")][A wave]";
    check(
        TEXT,
        &TEXT.replace("[A wave]", "[A wave] <fig:wave>"),
        |tx| tx.set_label(range(TEXT, el), Some("fig:wave")),
    );
}

#[test]
fn labels_a_heading_at_the_end_of_its_line() {
    check(
        TEXT,
        &TEXT.replace("= Waves", "= Waves <sec:waves>"),
        |tx| tx.set_label(range(TEXT, "= Waves"), Some("sec:waves")),
    );
}

#[test]
fn labels_an_item_at_the_end_of_its_first_line() {
    check(
        TEXT,
        &TEXT.replace("first line", "first line <item>"),
        |tx| tx.set_label(range(TEXT, "- first line\n  second"), Some("item")),
    );
}

#[test]
fn replaces_and_removes_labels() {
    let text = "#figure[x][A wave] <fig:wave>\n\n= Waves <sec:w>\n";
    check(text, &text.replace("<fig:wave>", "<fig:sine>"), |tx| {
        tx.set_label(range(text, "#figure[x][A wave]"), Some("fig:sine"))
    });
    check(text, &text.replace(" <fig:wave>", ""), |tx| {
        tx.set_label(range(text, "#figure[x][A wave]"), None)
    });
    check(text, &text.replace(" <sec:w>", ""), |tx| {
        tx.set_label(range(text, "= Waves <sec:w>"), None)
    });
}

#[test]
fn refuses_what_is_not_a_label() {
    let mut buffer: Buffer = open(TEXT);
    let error = buffer
        .transact(&schemas(), "test", |tx| {
            tx.set_label(range(TEXT, "= Waves"), Some("a b"))
        })
        .unwrap_err();
    assert!(matches!(error, EditError::InvalidValue { .. }), "{error:?}");
    assert_eq!(buffer.text(), TEXT);
    assert!(!is_label("fig:"));
    assert!(is_label("fig:wave-2"));
}

#[test]
fn labels_a_line_before_its_comment_and_finds_a_label_without_space() {
    let text = "= Waves // to do\n\n= Sound<sec:s>\n";
    check(text, &text.replace("Waves //", "Waves <sec:w> //"), |tx| {
        tx.set_label(range(text, "= Waves // to do"), Some("sec:w"))
    });
    check(text, &text.replace("<sec:s>", "<sec:sound>"), |tx| {
        tx.set_label(range(text, "= Sound<sec:s>"), Some("sec:sound"))
    });
}

#[test]
fn finds_a_label_on_the_next_line() {
    let text = "#figure[x][A wave]\n<fig:wave>\n";
    check(text, &text.replace("<fig:wave>", "<fig:sine>"), |tx| {
        tx.set_label(range(text, "#figure[x][A wave]"), Some("fig:sine"))
    });
}

#[test]
fn refuses_dots_and_what_a_loop_writes() {
    assert!(!is_label("fig.wave"));
    for text in [
        "#for i in range(2) [\n  #figure[x][A wave]\n]\n",
        "#list-of(question)[\n  #figure[x][A wave]\n]\n",
    ] {
        let mut buffer: Buffer = open(text);
        let error = buffer
            .transact(&schemas(), "test", |tx| {
                tx.set_label(range(text, "#figure[x][A wave]"), Some("fig:wave"))
            })
            .unwrap_err();
        assert!(matches!(error, EditError::InvalidValue { .. }), "{error:?}");
    }
}
