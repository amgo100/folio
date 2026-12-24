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

/// Applies edits as views follow them, to check they lead to the text.
fn follow(text: &str, changes: &[folio_syntax::fmt::Edits]) -> String {
    let mut text = text.to_owned();
    for edits in changes {
        for edit in edits.iter().rev() {
            text.replace_range(edit.range.clone(), &edit.text);
        }
    }
    text
}

#[test]
fn a_composition_is_provisional_until_committed() {
    let mut buffer = open("Ni hao.");
    let revision = buffer.revision();
    let mut shown = buffer.text().to_owned();
    // A pinyin composition replacing "hao": each update takes back the
    // last.
    for composed in ["h", "ha", "好"] {
        let changes = buffer.compose(3..6, composed).unwrap();
        shown = follow(&shown, &changes);
        assert_eq!(shown, buffer.text());
        assert_eq!(buffer.text(), format!("Ni {composed}."));
        assert!(buffer.is_composing());
        assert!(buffer.is_modified(), "a composition is not saved text");
        assert!(!buffer.autosave_due(AUTOSAVE_IDLE), "autosave waits");
        assert!(!buffer.can_undo(), "nothing in the history yet");
    }
    assert_ne!(buffer.revision(), revision);
    // Other transactions wait for the composition to end.
    let refused = buffer.transact(&schemas(), "Type", |tx| tx.insert_text(0, "x"));
    assert_eq!(refused, Err(EditError::Composing));

    let changes = buffer
        .end_composition(&schemas(), "Type", Some(1), true)
        .unwrap();
    shown = follow(&shown, &changes);
    assert_eq!(shown, "Ni 好.");
    assert_eq!(buffer.text(), "Ni 好.");
    assert!(!buffer.is_composing());
    assert_eq!(buffer.undo_label(), Some("Type"));
    // Undo gives back the text before the composition, byte for byte.
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), "Ni hao.");
    assert!(!buffer.is_modified());
    buffer.redo().unwrap();
    assert_eq!(buffer.text(), "Ni 好.");
}

#[test]
fn a_committed_composition_joins_its_typing_group() {
    let mut buffer = open("Z");
    buffer
        .transact_grouped(&schemas(), "Type", 7, |tx| tx.insert_text(1, "a"))
        .unwrap();
    // A dead key: the accent is composed, then the letter replaces it.
    buffer.compose(2..2, "´").unwrap();
    buffer.compose(2..2, "ó").unwrap();
    buffer
        .end_composition(&schemas(), "Type", Some(7), true)
        .unwrap();
    assert_eq!(buffer.text(), "Zaó");
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), "Z", "one step for the word");
}

#[test]
fn a_cancelled_composition_leaves_no_trace() {
    let mut buffer = open("A *b* c");
    let revision = buffer.revision();
    let before = buffer.text().to_owned();
    let shown = follow(&before, &buffer.compose(2..5, "# x").unwrap());
    // Composed text is escaped as typed text is.
    assert_eq!(buffer.text(), "A \\# x c");
    assert_eq!(shown, buffer.text());
    let changes = buffer
        .end_composition(&schemas(), "Type", None, false)
        .unwrap();
    assert_eq!(follow(&shown, &changes), "A *b* c");
    assert_eq!(buffer.text(), "A *b* c");
    assert_eq!(buffer.revision(), revision);
    assert!(!buffer.is_modified());
    assert!(!buffer.can_undo());
}

#[test]
fn a_refused_update_keeps_the_composition() {
    let mut buffer = open("Text #f(1)");
    buffer.compose(4..4, "s").unwrap();
    assert_eq!(
        buffer.compose(4..4, "s\nt"),
        Err(EditError::LineBreakInText)
    );
    assert_eq!(buffer.text(), "Texts #f(1)");
    assert!(buffer.is_composing());
    // Outside markup.
    assert!(matches!(
        buffer.compose(8..8, "x"),
        Err(EditError::NotInMarkup(_))
    ));
    assert_eq!(buffer.text(), "Texts #f(1)");
}

#[test]
fn undo_and_reload_end_a_composition() {
    let mut buffer = open("a");
    buffer
        .transact(&schemas(), "One", |tx| tx.insert_text(1, "b"))
        .unwrap();
    let before = buffer.text().to_owned();
    let shown = follow(&before, &buffer.compose(2..2, "c").unwrap());
    let changes = buffer.undo().unwrap();
    assert_eq!(follow(&shown, &changes), "a");
    assert_eq!(buffer.text(), "a");
    assert!(!buffer.is_composing());

    buffer.compose(1..1, "z").unwrap();
    let edits = buffer.reload("disk");
    assert_eq!(follow("az", &[edits]), "disk");
    assert_eq!(buffer.text(), "disk");
    assert!(!buffer.is_composing());
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), "a", "the reload steps from the text before");
}

#[test]
fn a_cancelled_or_refused_composition_keeps_node_ids() {
    let mut buffer = open("Before #term[x] after");
    let term = call(&buffer, 0);
    buffer.compose(6..6, "#").unwrap();
    let composing = call(&buffer, 0);
    assert!(buffer.compose(6..6, "a\nb").is_err());
    assert_eq!(call(&buffer, 0), composing, "a refused update keeps ids");
    buffer
        .end_composition(&schemas(), "Type", None, false)
        .unwrap();
    assert_eq!(buffer.text(), "Before #term[x] after");
    assert_eq!(call(&buffer, 0), term, "a cancelled composition keeps ids");
}

/// A composition over a selection that crosses markup deletes it as
/// `delete_range` does, keeping the syntax balanced.
#[test]
fn a_composition_over_markup_keeps_it_balanced() {
    let mut buffer = open("Text\n\n= Head\n");
    buffer.compose(2..10, "x").unwrap();
    assert_eq!(buffer.text(), "Texad\n");
    buffer
        .end_composition(&schemas(), "Typing", None, true)
        .unwrap();
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), "Text\n\n= Head\n");
    // A range starting inside an escape, which goes whole: the text goes
    // where the escape stood.
    let mut buffer = open("a \\# b\n");
    buffer.compose(3..4, "x").unwrap();
    assert_eq!(buffer.text(), "a x b\n");
    buffer
        .end_composition(&schemas(), "Typing", None, true)
        .unwrap();
    assert_eq!(buffer.text(), "a x b\n");
    // Where the kept delimiter would no longer read as one, the emphasis
    // is written as a call, and the text goes before it.
    let mut buffer = open("a *bold* b\n");
    buffer.compose(1..5, "x").unwrap();
    assert_eq!(buffer.text(), "ax#strong[ld] b\n");
    buffer.compose(1..5, "xy").unwrap();
    assert_eq!(buffer.text(), "axy#strong[ld] b\n");
    buffer
        .end_composition(&schemas(), "Typing", None, false)
        .unwrap();
    assert_eq!(buffer.text(), "a *bold* b\n");
}
