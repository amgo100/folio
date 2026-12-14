//! Buffers: history, node identity and the saving rules.

use std::time::Duration;

use folio_edit::{AUTOSAVE_IDLE, DiskChange, EditError};

use crate::{call, open, schemas};

#[test]
fn a_failed_transaction_leaves_the_buffer() {
    let mut buffer = open("#question[Q]");
    let id = call(&buffer, 0);
    let error = buffer
        .transact(&schemas(), "Edit", |tx| {
            tx.set_field(id, "marks", "2")?;
            tx.set_field(id, "colour", "1")
        })
        .unwrap_err();
    assert!(matches!(error, EditError::UnknownField { .. }));
    assert_eq!(buffer.text(), "#question[Q]");
    assert!(!buffer.can_undo());
    assert!(!buffer.is_modified());
    assert_eq!(call(&buffer, 0), id, "ids survive a failed transaction");
}

#[test]
fn an_empty_transaction_adds_no_step() {
    let mut buffer = open("text");
    let changes = buffer.transact(&schemas(), "Nothing", |_| Ok(())).unwrap();
    assert!(changes.is_empty());
    assert!(!buffer.can_undo());
}

#[test]
fn node_ids_carry_over_edits() {
    let mut buffer = open("Intro #term[x] and #term[y]");
    let second = call(&buffer, 1);
    buffer
        .transact(&schemas(), "Type", |tx| tx.insert_text(5, " text"))
        .unwrap();
    assert_eq!(call(&buffer, 1), second);
    buffer
        .transact(&schemas(), "Hint", |tx| {
            tx.set_hint(second, "width", Some("50%"))
        })
        .unwrap();
    assert_eq!(
        buffer.text(),
        "Intro text #term[x] and #term(width: 50%)[y]"
    );
}

#[test]
fn a_new_transaction_drops_the_redo_stack() {
    let mut buffer = open("a");
    buffer
        .transact(&schemas(), "One", |tx| tx.insert_text(1, "b"))
        .unwrap();
    buffer.undo().unwrap();
    assert_eq!(buffer.redo_label(), Some("One"));
    buffer
        .transact(&schemas(), "Two", |tx| tx.insert_text(1, "c"))
        .unwrap();
    assert!(!buffer.can_redo());
    assert_eq!(buffer.text(), "ac");
    assert!(buffer.redo().is_none());
}

#[test]
fn undo_returns_the_edits_it_made() {
    let mut buffer = open("ab");
    let forward = buffer
        .transact(&schemas(), "Type", |tx| tx.insert_text(1, "x"))
        .unwrap();
    let back = buffer.undo().unwrap();
    assert_eq!(forward.len(), 1);
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].apply("axb"), "ab");
    assert_eq!(forward[0].apply("ab"), "axb");
}

#[test]
fn modified_follows_the_saved_revision() {
    let mut buffer = open("a");
    assert!(!buffer.is_modified());
    buffer
        .transact(&schemas(), "Type", |tx| tx.insert_text(1, "b"))
        .unwrap();
    assert!(buffer.is_modified());
    buffer.undo();
    assert!(!buffer.is_modified(), "undo back to the saved text");
    buffer.redo();
    buffer.saved();
    assert!(!buffer.is_modified());
    buffer.undo();
    assert!(buffer.is_modified(), "undo past a save");
}

#[test]
fn autosave_after_one_idle_second() {
    let mut buffer = open("a");
    assert!(
        !buffer.autosave_due(Duration::from_secs(5)),
        "nothing to save"
    );
    buffer
        .transact(&schemas(), "Type", |tx| tx.insert_text(1, "b"))
        .unwrap();
    assert!(!buffer.autosave_due(AUTOSAVE_IDLE - Duration::from_millis(1)));
    assert!(buffer.autosave_due(AUTOSAVE_IDLE));
    buffer.saved();
    assert!(!buffer.autosave_due(AUTOSAVE_IDLE));
}

#[test]
fn own_writes_are_ignored() {
    let mut buffer = open("a");
    buffer
        .transact(&schemas(), "Type", |tx| tx.insert_text(1, "b"))
        .unwrap();
    buffer.saved();
    assert_eq!(buffer.disk_changed("ab"), DiskChange::Unchanged);
    assert!(!buffer.can_redo());
    assert_eq!(buffer.undo_label(), Some("Type"));
}

#[test]
fn an_external_change_reloads_an_unmodified_buffer() {
    let mut buffer = open("Hello world");
    let DiskChange::Reloaded(edits) = buffer.disk_changed("Hello brave world") else {
        panic!("not reloaded");
    };
    assert_eq!(edits.len(), 1);
    assert_eq!(buffer.text(), "Hello brave world");
    assert!(!buffer.is_modified());
    assert_eq!(buffer.undo_label(), Some("Reload from disk"));
    buffer.undo();
    assert_eq!(buffer.text(), "Hello world");
    assert!(buffer.is_modified());
}

#[test]
fn an_external_change_to_a_modified_buffer_is_a_conflict() {
    let mut buffer = open("a");
    buffer
        .transact(&schemas(), "Type", |tx| tx.insert_text(1, "b"))
        .unwrap();
    assert_eq!(buffer.disk_changed("z"), DiskChange::Conflict);
    assert_eq!(buffer.text(), "ab");
    buffer.reload("z");
    assert_eq!(buffer.text(), "z");
    assert!(!buffer.is_modified());
    buffer.undo();
    assert_eq!(buffer.text(), "ab", "the user's edits can be taken back");
}

#[test]
fn a_reload_that_splits_a_character_diffs_on_boundaries() {
    let mut buffer = open("zażółć");
    buffer.disk_changed("zażółw");
    assert_eq!(buffer.text(), "zażółw");
    buffer.undo();
    assert_eq!(buffer.text(), "zażółć");
}

#[test]
fn typing_in_one_group_is_one_step() {
    let mut buffer = open("a");
    for (i, c) in ["b", "c", "d"].into_iter().enumerate() {
        buffer
            .transact_grouped(&schemas(), "Typing", 7, |tx| tx.insert_text(1 + i, c))
            .unwrap();
    }
    buffer
        .transact_grouped(&schemas(), "Typing", 8, |tx| tx.insert_text(4, " e"))
        .unwrap();
    assert_eq!(buffer.text(), "abcd e");
    buffer.undo();
    assert_eq!(buffer.text(), "abcd");
    buffer.undo();
    assert_eq!(buffer.text(), "a");
    assert!(!buffer.can_undo());
    assert!(!buffer.is_modified());
    buffer.redo();
    assert_eq!(buffer.text(), "abcd");
}

#[test]
fn a_group_breaks_at_a_save_and_after_undo() {
    let mut buffer = open("a");
    buffer
        .transact_grouped(&schemas(), "Typing", 1, |tx| tx.insert_text(1, "b"))
        .unwrap();
    buffer.saved();
    buffer
        .transact_grouped(&schemas(), "Typing", 1, |tx| tx.insert_text(2, "c"))
        .unwrap();
    buffer.undo();
    assert_eq!(buffer.text(), "ab");
    assert!(!buffer.is_modified(), "back at the saved text");
    buffer
        .transact_grouped(&schemas(), "Typing", 1, |tx| tx.insert_text(2, "d"))
        .unwrap();
    buffer.undo();
    assert_eq!(
        buffer.text(),
        "ab",
        "the step before the undo was not merged into"
    );
    buffer.undo();
    assert_eq!(buffer.text(), "a");
}

#[test]
fn ungrouped_steps_never_merge() {
    let mut buffer = open("a");
    buffer
        .transact(&schemas(), "One", |tx| tx.insert_text(1, "b"))
        .unwrap();
    buffer
        .transact(&schemas(), "Two", |tx| tx.insert_text(2, "c"))
        .unwrap();
    buffer.undo();
    assert_eq!(buffer.text(), "ab");
}
