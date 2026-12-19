//! The shortcuts' operations on text structure: emphasis toggled, block
//! kinds changed and list items nested, each with undo back to the bytes
//! before.

use folio_edit::{BlockKind, Buffer, EditError, Emphasis, Transaction};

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

fn refused(text: &str, f: impl FnOnce(&mut Transaction<'_>) -> Result<(), EditError>) -> EditError {
    let mut buffer: Buffer = open(text);
    let error = buffer.transact(&schemas(), "test", f).unwrap_err();
    assert_eq!(buffer.text(), text);
    error
}

fn range(text: &str, of: &str) -> std::ops::Range<usize> {
    let start = text.find(of).unwrap();
    start..start + of.len()
}

#[test]
fn strong_wraps_words() {
    let text = "A quick brown fox.";
    check(text, "A *quick brown* fox.", |tx| {
        tx.toggle_emphasis(range(text, "quick brown"), Emphasis::Strong)
    });
}

#[test]
fn spaces_at_the_ends_stay_outside() {
    let text = "A quick brown fox.";
    check(text, "A _quick_ brown fox.", |tx| {
        tx.toggle_emphasis(range(text, " quick "), Emphasis::Emph)
    });
}

#[test]
fn caret_toggles_its_word() {
    let text = "A quick brown fox.";
    check(text, "A quick *brown* fox.", |tx| {
        tx.toggle_emphasis(10..10, Emphasis::Strong)
    });
    let text = "A quick *brown* fox.";
    check(text, "A quick brown fox.", |tx| {
        tx.toggle_emphasis(11..11, Emphasis::Strong)
    });
}

#[test]
fn inside_a_word_is_a_call() {
    let text = "Photosynthesis";
    check(text, "Photo#strong[synth]esis", |tx| {
        tx.toggle_emphasis(range(text, "synth"), Emphasis::Strong)
    });
}

#[test]
fn unwrapping_the_whole_removes_delimiters() {
    let text = "A *quick brown* fox.";
    check(text, "A quick brown fox.", |tx| {
        tx.toggle_emphasis(range(text, "quick brown"), Emphasis::Strong)
    });
    let text = "A #emph[quick] fox.";
    check(text, "A quick fox.", |tx| {
        tx.toggle_emphasis(range(text, "quick"), Emphasis::Emph)
    });
}

#[test]
fn unwrapping_a_part_splits() {
    let text = "A *quick brown fox* jumps.";
    check(text, "A *quick* brown *fox* jumps.", |tx| {
        tx.toggle_emphasis(range(text, "brown"), Emphasis::Strong)
    });
    check(text, "A quick brown *fox* jumps.", |tx| {
        tx.toggle_emphasis(range(text, "quick brown"), Emphasis::Strong)
    });
}

#[test]
fn wrapping_takes_in_what_it_cuts() {
    let text = "A quick *brown fox* jumps.";
    let (start, end) = (text.find("quick").unwrap(), text.find("own").unwrap() + 3);
    check(text, "A *quick brown fox* jumps.", |tx| {
        tx.toggle_emphasis(start..end, Emphasis::Strong)
    });
    // Emphasis of the other kind stays as it is, nested.
    let text = "A quick _brown_ fox.";
    check(text, "A *quick _brown_ fox*.", |tx| {
        tx.toggle_emphasis(range(text, "quick _brown_ fox"), Emphasis::Strong)
    });
}

#[test]
fn emphasis_in_an_element_body() {
    let text = "#question(marks: 2)[State Newton's law.]";
    check(text, "#question(marks: 2)[State *Newton's* law.]", |tx| {
        tx.toggle_emphasis(range(text, "Newton's"), Emphasis::Strong)
    });
}

#[test]
fn emphasis_refused_across_blocks() {
    let text = "One.\n\nTwo.";
    assert!(matches!(
        refused(text, |tx| tx
            .toggle_emphasis(0..text.len(), Emphasis::Strong)),
        EditError::AcrossBlocks(_)
    ));
    let text = "- one\n- two";
    assert!(matches!(
        refused(text, |tx| tx
            .toggle_emphasis(2..text.len(), Emphasis::Strong)),
        EditError::AcrossBlocks(_)
    ));
    assert!(matches!(
        refused("A  b", |tx| tx.toggle_emphasis(2..2, Emphasis::Strong)),
        EditError::NoText(_)
    ));
}

#[test]
fn paragraph_to_heading_and_back() {
    check("Intro\n\nText.", "== Intro\n\nText.", |tx| {
        tx.set_block_kind(2, BlockKind::Heading(2))
    });
    check("== Intro\n\nText.", "Intro\n\nText.", |tx| {
        tx.set_block_kind(5, BlockKind::Paragraph)
    });
    check("== Intro", "= Intro", |tx| {
        tx.set_block_kind(4, BlockKind::Heading(1))
    });
    // A paragraph's lines join into the heading's line.
    check("Two\nlines", "= Two lines", |tx| {
        tx.set_block_kind(0, BlockKind::Heading(1))
    });
}

#[test]
fn paragraph_to_items() {
    check(
        "Text\n\nWord one\nword two",
        "Text\n\n- Word one\n  word two",
        |tx| tx.set_block_kind(10, BlockKind::List),
    );
    check("- one\n- two", "- one\n+ two", |tx| {
        tx.set_block_kind(8, BlockKind::Enum)
    });
    check("3. one", "- one", |tx| {
        tx.set_block_kind(4, BlockKind::List)
    });
    check("- one", "one", |tx| {
        tx.set_block_kind(3, BlockKind::Paragraph)
    });
    check("- one", "== one", |tx| {
        tx.set_block_kind(3, BlockKind::Heading(2))
    });
    // Already of the kind: no step.
    check("+ one", "+ one", |tx| tx.set_block_kind(3, BlockKind::Enum));
}

#[test]
fn block_kind_in_an_element_body() {
    let text = "#question[\n  Stem text.\n\n  More.\n]";
    check(text, "#question[\n  - Stem text.\n\n  More.\n]", |tx| {
        tx.set_block_kind(text.find("text").unwrap(), BlockKind::List)
    });
}

#[test]
fn second_paragraph_of_an_item_is_a_paragraph() {
    let text = "- one\n\n  two";
    check(text, "- one\n\n  - two", |tx| {
        tx.set_block_kind(text.len() - 1, BlockKind::List)
    });
}

#[test]
fn item_over_lines_is_no_heading() {
    let text = "- one\n  more";
    assert_eq!(
        refused(text, |tx| tx.set_block_kind(3, BlockKind::Heading(1))),
        EditError::Unbalanced
    );
    assert!(matches!(
        refused("/ Term: def", |tx| tx.set_block_kind(3, BlockKind::List)),
        EditError::NotABlock(_)
    ));
}

#[test]
fn nesting_items() {
    let text = "- one\n- two\n  - three\n- four";
    check(text, "- one\n  - two\n    - three\n- four", |tx| {
        tx.indent_item(text.find("two").unwrap(), false)
    });
    let text = "- one\n  - two\n- three";
    check(text, "- one\n- two\n- three", |tx| {
        tx.indent_item(text.find("two").unwrap(), true)
    });
    // Enum items nest under the content of the item before.
    let text = "10. one\n11. two";
    check(text, "10. one\n    11. two", |tx| {
        tx.indent_item(text.find("two").unwrap(), false)
    });
}

#[test]
fn nesting_refused() {
    assert!(matches!(
        refused("- one\n- two", |tx| tx.indent_item(2, false)),
        EditError::CannotNest(_)
    ));
    assert!(matches!(
        refused("- one\n- two", |tx| tx.indent_item(8, true)),
        EditError::CannotNest(_)
    ));
    assert!(matches!(
        refused("Text", |tx| tx.indent_item(1, false)),
        EditError::NotAnItem(_)
    ));
}

#[test]
fn emphasis_in_headings_and_items() {
    let text = "= Forces\n- Weight acts down";
    check(text, "= *Forces*\n- Weight _acts_ down", |tx| {
        tx.toggle_emphasis(range(text, "Forces"), Emphasis::Strong)?;
        let text = tx.text().to_owned();
        tx.toggle_emphasis(range(&text, "acts"), Emphasis::Emph)
    });
    let text = "*a* b *c*";
    check(text, "*a b c*", |tx| {
        tx.toggle_emphasis(0..text.len(), Emphasis::Strong)
    });
}

#[test]
fn unwrapping_inside_a_word_writes_calls() {
    let text = "*Photosynthesis*";
    check(text, "#strong[Photo]synth#strong[esis]", |tx| {
        tx.toggle_emphasis(range(text, "synth"), Emphasis::Strong)
    });
}

#[test]
fn a_comment_is_not_joined_into_a_heading() {
    let text = "Forces act // see p. 4\nin pairs";
    assert_eq!(
        refused(text, |tx| tx.set_block_kind(0, BlockKind::Heading(1))),
        EditError::Unbalanced
    );
}

#[test]
fn an_item_that_does_not_start_its_line_is_not_moved() {
    let text = "- x\n  #żżżż[- a]";
    let at = text.rfind('a').unwrap();
    assert!(refused(text, |tx| tx.indent_item(at, true)) != EditError::NotAnItem(at));
}

#[test]
fn review_cases_of_columns_and_comments() {
    // Spaces after a comment at a paragraph's end.
    let text = "Forces act in pairs // see p. 4  ";
    check(text, "= Forces act in pairs // see p. 4  ", |tx| {
        tx.set_block_kind(0, BlockKind::Heading(1))
    });
    // The item before has its text on the next line.
    let text = "- a\n-\n  b\n- c";
    check(text, "- a\n-\n  b\n  - c", |tx| {
        tx.indent_item(text.len() - 1, false)
    });
    // The item around starts after another marker on its line.
    let text = "- - a\n    - b";
    check(text, "- - a\n  - b", |tx| {
        tx.indent_item(text.len() - 1, true)
    });
}
