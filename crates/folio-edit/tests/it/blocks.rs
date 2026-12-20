//! Moving blocks, as a dropped handle does, with undo back to the bytes
//! before.

use folio_edit::{EditError, Transaction};

use crate::{open, schemas};

fn check(
    text: &str,
    expected: &str,
    f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>,
) {
    let mut buffer = open(text);
    buffer.transact(&schemas(), "test", f).unwrap();
    assert_eq!(buffer.text(), expected);
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), text);
}

fn at(text: &str, of: &str) -> usize {
    text.find(of).unwrap()
}

#[test]
fn a_paragraph_moves_before_another() {
    let text = "One.\n\nTwo.\n\nThree.\n";
    check(text, "Three.\n\nOne.\n\nTwo.\n", |tx| {
        tx.move_blocks(at(text, "Three"), at(text, "Three"), 0, false)
    });
    check(text, "Two.\n\nOne.\n\nThree.\n", |tx| {
        tx.move_blocks(0, 0, at(text, "Two"), true)
    });
}

#[test]
fn the_last_block_leaves_no_blank_lines_behind() {
    let text = "One.\n\nTwo.\n";
    check(text, "Two.\n\nOne.\n", |tx| {
        tx.move_blocks(at(text, "Two"), at(text, "Two"), 0, false)
    });
}

#[test]
fn calls_move_with_their_bodies() {
    let text = "#question(marks: 1)[\n  A?\n]\n\n#question(marks: 2)[B?]\n";
    let second = at(text, "question(marks: 2)");
    check(
        text,
        "#question(marks: 2)[B?]\n\n#question(marks: 1)[\n  A?\n]\n",
        |tx| tx.move_blocks(second, second, 1, false),
    );
}

#[test]
fn items_move_with_their_children_and_take_the_targets_indentation() {
    let text = "- one\n  - nested\n- two\n- three\n";
    check(text, "- two\n- one\n  - nested\n- three\n", |tx| {
        tx.move_blocks(0, 0, at(text, "- two"), true)
    });
    // Into a body indented further.
    let text = "#question[\n  Stem.\n]\n\nMoved.\n";
    check(text, "#question[\n  Moved.\n\n  Stem.\n]\n", |tx| {
        tx.move_blocks(
            at(text, "Moved"),
            at(text, "Moved"),
            at(text, "Stem"),
            false,
        )
    });
}

#[test]
fn several_blocks_move_together() {
    let text = "- a\n- b\n\nAfter.\n";
    check(text, "After.\n\n- a\n- b\n", |tx| {
        tx.move_blocks(0, at(text, "- b"), at(text, "After"), true)
    });
}

#[test]
fn moves_into_themselves_and_inline_targets_are_refused() {
    let mut buffer = open("- one\n  - nested\n- two\n");
    let error = buffer
        .transact(&schemas(), "test", |tx| tx.move_blocks(0, 0, 8, false))
        .unwrap_err();
    assert_eq!(error, EditError::MoveInsideItself);
    let mut buffer = open("One #term[x] two.\n\nThree.\n");
    let error = buffer
        .transact(&schemas(), "test", |tx| tx.move_blocks(5, 5, 0, false))
        .unwrap_err();
    assert!(matches!(error, EditError::NotABlock(_)));
}

#[test]
fn displays_and_raw_blocks_move_whole() {
    let text = "Text.\n\n$ x = 1 $\n\n```\ncode\n```\n";
    let tex = "Text.\n\n$:tex x^2 $\n";
    check(tex, "$:tex x^2 $\n\nText.\n", |tx| {
        tx.move_blocks(at(tex, "$"), at(tex, "$"), 0, false)
    });
    check(text, "$ x = 1 $\n\nText.\n\n```\ncode\n```\n", |tx| {
        tx.move_blocks(0, 0, at(text, "$"), true)
    });
    check(text, "Text.\n\n```\ncode\n```\n\n$ x = 1 $\n", |tx| {
        tx.move_blocks(at(text, "$"), at(text, "$"), at(text, "```"), true)
    });
}

#[test]
fn paragraphs_that_open_with_inline_math_or_a_call_move() {
    let text = "$v$ is the speed.\n\n#emph[Here] it is.\n\nLast.\n";
    check(
        text,
        "#emph[Here] it is.\n\n$v$ is the speed.\n\nLast.\n",
        |tx| tx.move_blocks(0, 0, at(text, "#emph"), true),
    );
    check(
        text,
        "Last.\n\n$v$ is the speed.\n\n#emph[Here] it is.\n",
        |tx| tx.move_blocks(at(text, "Last"), at(text, "Last"), at(text, "$"), false),
    );
}

#[test]
fn a_last_block_nested_in_the_first_is_refused() {
    let text = "- a\n  - b\n  - c\n\nP\n";
    let mut buffer = open(text);
    let result = buffer.transact(&schemas(), "test", |tx| {
        tx.move_blocks(0, at(text, "- b"), at(text, "P"), true)
    });
    assert!(matches!(result, Err(EditError::NotABlock(_))), "{result:?}");
    assert_eq!(buffer.text(), text);
}

#[test]
fn a_lists_last_item_leaves_the_blank_line_after_the_list() {
    let text = "- one\n- two\n\nPara.\n";
    check(text, "- two\n- one\n\nPara.\n", |tx| {
        tx.move_blocks(at(text, "- two"), at(text, "- two"), 0, false)
    });
}

#[test]
fn a_paragraph_opening_with_a_call_moves_by_its_name() {
    let text = "#emph[Here] it is.\n\nLast.\n";
    check(text, "Last.\n\n#emph[Here] it is.\n", |tx| {
        tx.move_blocks(1, 1, at(text, "Last"), true)
    });
}

#[test]
fn a_call_moves_with_the_label_after_it() {
    let text = "#question[\n  One.\n] <q:one>\n\n#question[Two.] <q:two>\n\nThree.\n";
    check(
        text,
        "#question[Two.] <q:two>\n\n#question[\n  One.\n] <q:one>\n\nThree.\n",
        |tx| {
            tx.move_blocks(
                at(text, "#question[Two"),
                at(text, "#question[Two"),
                0,
                false,
            )
        },
    );
    check(
        text,
        "Three.\n\n#question[\n  One.\n] <q:one>\n\n#question[Two.] <q:two>\n",
        |tx| tx.move_blocks(0, at(text, "#question[Two"), at(text, "Three"), true),
    );
}
