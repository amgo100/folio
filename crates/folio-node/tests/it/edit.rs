//! Editing a host's sources (SPEC §12.4): a transaction through the host
//! API changes the source and the next compile sees it, as a project given
//! the edited text from the start would build it, and undo restores the
//! text byte for byte. The `node` module runs the same through Node.

use folio_node::edit::{Editing, Op};
use folio_node::host::Host;

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.1.0-alpha.10\"\nlang = \"en-GB\"\n";

fn host(main: &str) -> Host {
    let mut host = Host::new(MANIFEST, None).unwrap();
    host.set_source("main.fol", main).unwrap();
    host
}

fn pdf(host: &Host) -> Vec<u8> {
    let built = host.compile(None, "pdf", None).unwrap();
    assert!(!built.has_errors, "{}", built.diagnostics);
    built.output.expect("a PDF")
}

#[test]
fn a_transaction_is_compiled_and_undo_restores_it() {
    let main = "// a comment\nHello world.\n\n#question(marks: 2)[Find it.]\n";
    let mut host = host(main);
    let before = pdf(&host);
    let mut editing = Editing::new();
    let state = editing.open(&host, "main.fol").unwrap();
    assert!(!state.modified);

    let ops: Vec<Op> = serde_json::from_str(&format!(
        r#"[{{"op": "insertText", "at": {}, "text": "big "}},
            {{"op": "editSource", "range": {{"start": 0, "end": 12}}, "text": "// note"}}]"#,
        main.find("world").unwrap()
    ))
    .unwrap();
    let event = editing
        .transact(&mut host, "main.fol", "Typing", Some(7), &ops)
        .unwrap();
    assert_eq!(event.changes.len(), 2);
    assert!(event.state.modified);
    assert_eq!(event.state.undo_label.as_deref(), Some("Typing"));
    let edited = "// note\nHello big world.\n\n#question(marks: 2)[Find it.]\n";
    assert_eq!(editing.text("main.fol").unwrap(), edited);
    assert_eq!(pdf(&host), pdf(&self::host(edited)));
    assert_ne!(pdf(&host), before);

    let event = editing.undo(&mut host, "main.fol").unwrap();
    assert!(!event.state.modified);
    assert_eq!(editing.text("main.fol").unwrap(), main);
    assert_eq!(pdf(&host), before);
    let event = editing.redo(&mut host, "main.fol").unwrap();
    assert_eq!(event.changes.len(), 2);
    assert_eq!(pdf(&host), pdf(&self::host(edited)));
}

/// A refused operation leaves the buffer and the project as they were,
/// the operations before it in the transaction included.
#[test]
fn a_refused_transaction_changes_nothing() {
    let main = "Hello.\n";
    let mut host = host(main);
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let ops: Vec<Op> = serde_json::from_str(
        r#"[{"op": "insertText", "at": 0, "text": "Oh, "},
            {"op": "insertElement", "at": 0, "callee": "nothing-here"}]"#,
    )
    .unwrap();
    let refused = editing.transact(&mut host, "main.fol", "Insert", None, &ops);
    assert!(refused.is_err());
    assert_eq!(editing.text("main.fol").unwrap(), main);
    assert_eq!(host.world().source("main.fol").unwrap().text(), main);
    assert!(editing.state("main.fol").unwrap().undo_label.is_none());
}

/// A composition through the host API: provisional text the next compile
/// sees, committed as one step, as a project given the text from the
/// start would build it.
#[test]
fn a_composition_is_compiled_and_committed_as_one_step() {
    let main = "Ni hao.\n";
    let mut host = host(main);
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let event = editing.compose(&mut host, "main.fol", 3..6, "ha").unwrap();
    assert!(event.state.composing);
    assert!(event.state.undo_label.is_none());
    let event = editing.compose(&mut host, "main.fol", 3..6, "hó").unwrap();
    // The last update's deletion and insertion taken back, then this
    // one's made.
    assert_eq!(event.changes.len(), 4);
    assert_eq!(pdf(&host), pdf(&self::host("Ni hó.\n")));
    let event = editing
        .end_composition(&mut host, "main.fol", "Typing", Some(2), true)
        .unwrap();
    assert!(!event.state.composing);
    assert_eq!(event.state.undo_label.as_deref(), Some("Typing"));
    assert_eq!(editing.text("main.fol").unwrap(), "Ni hó.\n");
    editing.undo(&mut host, "main.fol").unwrap();
    assert_eq!(host.world().source("main.fol").unwrap().text(), main);
}

/// Joining blocks and deleting across elements through the host API, as
/// `@folio/editor`'s Backspace and Delete send them.
#[test]
fn blocks_join_and_a_selection_is_deleted_across_elements() {
    let main = "One.\n\n= Two\n\n#question(marks: 2)[Find it.]\n\nThree.\n";
    let mut host = host(main);
    let before = pdf(&host);
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let ops: Vec<Op> = serde_json::from_str(&format!(
        r#"[{{"op": "joinBlocks", "at": {}}},
            {{"op": "deleteRange", "range": {{"start": {}, "end": {}}}}}]"#,
        main.find("Two").unwrap(),
        // Offsets in the text as the join left it, four bytes shorter.
        main.find("it.]").unwrap() - 1 - 4,
        main.find("Three").unwrap() + 2 - 4,
    ))
    .unwrap();
    editing
        .transact(&mut host, "main.fol", "Delete", None, &ops)
        .unwrap();
    let edited = "One.Two\n\n#question(marks: 2)[Find]ree.\n";
    assert_eq!(editing.text("main.fol").unwrap(), edited);
    assert_eq!(pdf(&host), pdf(&self::host(edited)));
    editing.undo(&mut host, "main.fol").unwrap();
    assert_eq!(editing.text("main.fol").unwrap(), main);
    assert_eq!(pdf(&host), before);
}

/// The page view's shortcuts through the host API (#150): strong text
/// toggled on a word, a paragraph made a heading, a list item nested, each
/// compiled as the edited text would be from the start.
#[test]
fn shortcuts_toggle_strong_set_block_kinds_and_nest_items() {
    let main = "Intro text.\n\nA quick fox.\n\n- one\n- two\n";
    let mut host = host(main);
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let quick = main.find("quick").unwrap();
    let ops: Vec<Op> = serde_json::from_str(&format!(
        r#"[{{"op": "toggleEmphasis", "range": {{"start": {quick}, "end": {quick}}}, "style": "strong"}},
            {{"op": "setBlockKind", "at": 2, "kind": "heading", "level": 2}},
            {{"op": "indentItem", "at": {}}}]"#,
        // Offsets in the text as the operations before left it.
        main.find("two").unwrap() + 2 + 3,
    ))
    .unwrap();
    editing
        .transact(&mut host, "main.fol", "Format", None, &ops)
        .unwrap();
    let edited = "== Intro text.\n\nA *quick* fox.\n\n- one\n  - two\n";
    assert_eq!(editing.text("main.fol").unwrap(), edited);
    assert_eq!(pdf(&host), pdf(&self::host(edited)));
    editing.undo(&mut host, "main.fol").unwrap();
    assert_eq!(editing.text("main.fol").unwrap(), main);
}

/// The table commands through the host API (#150): a column added to the
/// right of a cell and a row deleted, compiled as the edited text would be
/// from the start, and undone back to the bytes before.
#[test]
fn table_commands_add_a_column_and_delete_a_row() {
    let main = "#grid(column-tracks: 2)[\n  | a | b |\n  | c | d |\n]\n";
    let mut host = host(main);
    let before = pdf(&host);
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let ops: Vec<Op> = serde_json::from_str(&format!(
        r#"[{{"op": "insertColumn", "at": {}, "right": true}}]"#,
        main.find("| b").unwrap() + 2,
    ))
    .unwrap();
    editing
        .transact(&mut host, "main.fol", "Insert column", None, &ops)
        .unwrap();
    let widened = editing.text("main.fol").unwrap().to_string();
    assert!(widened.starts_with("#grid(column-tracks: 3)"), "{widened}");
    assert!(
        widened
            .lines()
            .skip(1)
            .take(2)
            .all(|l| l.matches('|').count() == 4),
        "{widened}"
    );
    assert_eq!(pdf(&host), pdf(&self::host(&widened)));
    let ops: Vec<Op> = serde_json::from_str(&format!(
        r#"[{{"op": "deleteRow", "at": {}}}]"#,
        widened.find("| c").unwrap() + 2,
    ))
    .unwrap();
    editing
        .transact(&mut host, "main.fol", "Delete row", None, &ops)
        .unwrap();
    let edited = editing.text("main.fol").unwrap().to_string();
    assert!(!edited.contains("| c"), "{edited}");
    assert_eq!(pdf(&host), pdf(&self::host(&edited)));
    // A byte outside every table row is refused, and nothing changes.
    let ops: Vec<Op> = serde_json::from_str(r#"[{"op": "deleteRow", "at": 0}]"#).unwrap();
    assert!(
        editing
            .transact(&mut host, "main.fol", "Delete row", None, &ops)
            .is_err()
    );
    assert_eq!(editing.text("main.fol").unwrap(), edited);
    editing.undo(&mut host, "main.fol").unwrap();
    editing.undo(&mut host, "main.fol").unwrap();
    assert_eq!(editing.text("main.fol").unwrap(), main);
    assert_eq!(pdf(&host), before);
}

/// Cells merged and split through the host API (#150), compiled as the
/// edited text would be from the start.
#[test]
fn table_cells_merge_and_split() {
    let main = "#grid(column-tracks: 2)[\n  | a | b |\n  | c | d |\n]\n";
    let mut host = host(main);
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    let (a, d) = (main.find("| a").unwrap() + 2, main.find("| d").unwrap() + 2);
    let ops: Vec<Op> = serde_json::from_str(&format!(
        r#"[{{"op": "mergeCells", "range": {{"start": {a}, "end": {d}}}}}]"#
    ))
    .unwrap();
    editing
        .transact(&mut host, "main.fol", "Merge cells", None, &ops)
        .unwrap();
    let merged = editing.text("main.fol").unwrap().to_string();
    assert!(
        merged.contains("#cell(colspan: 2, rowspan: 2)[a b c d]"),
        "{merged}"
    );
    assert_eq!(pdf(&host), pdf(&self::host(&merged)));
    let at = merged.find("#cell").unwrap();
    let ops: Vec<Op> =
        serde_json::from_str(&format!(r#"[{{"op": "splitCell", "at": {at}}}]"#)).unwrap();
    editing
        .transact(&mut host, "main.fol", "Split cell", None, &ops)
        .unwrap();
    let split = editing.text("main.fol").unwrap().to_string();
    assert_eq!(split.matches('|').count(), 6, "{split}");
    assert_eq!(pdf(&host), pdf(&self::host(&split)));
}
