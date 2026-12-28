//! Editing a world's sources through `folio-edit` (SPEC §12.4): a
//! transaction changes the world, a recompile sees it, undo restores the
//! text byte for byte, and transactions are checked against the world's
//! element schemas, components' and the project's own included.

use folio::edit::{EditError, Editor, EditorError};
use folio::{Target, World};

use super::support::{self, manifest, pdf_text};

const MANIFEST: &str = manifest!("[components]\nexam = {}\n\n", "lang = \"en-GB\"\n");

fn world(main: &str) -> World {
    support::world(MANIFEST, &[("main.fol", main)])
}

#[test]
fn a_transaction_reaches_the_build_and_undo_restores_it() {
    // A comment and odd spacing that a minimal patch leaves alone.
    let main = "// keep   me\nHello   world.\n\n#question(marks: 2)[Find it.]\n";
    let mut world = world(main);
    assert!(pdf_text(&world).contains("Hello world."));
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();

    let at = main.find("world").unwrap();
    let changes = editor
        .transact(&mut world, "main.fol", "Typing", Some(1), |tx| {
            tx.insert_text(at, "big ")
        })
        .unwrap();
    assert_eq!(changes.len(), 1);
    let after = world.source("main.fol").unwrap();
    assert_eq!(
        after.text(),
        "// keep   me\nHello   big world.\n\n#question(marks: 2)[Find it.]\n"
    );
    assert_eq!(editor.buffer("main.fol").unwrap().text(), after.text());
    assert!(pdf_text(&world).contains("Hello big world."));

    // Letters typed in the same group are one step.
    let at = after.text().find("world").unwrap();
    editor
        .transact(&mut world, "main.fol", "Typing", Some(1), |tx| {
            tx.insert_text(at, "*")
        })
        .unwrap();
    let typed = world.source("main.fol").unwrap().text().to_owned();
    assert!(editor.buffer("main.fol").unwrap().is_modified());
    editor.undo(&mut world, "main.fol").unwrap().unwrap();
    assert_eq!(world.source("main.fol").unwrap().text(), main);
    assert!(!editor.buffer("main.fol").unwrap().is_modified());
    assert!(pdf_text(&world).contains("Hello world."));
    assert_eq!(editor.undo(&mut world, "main.fol").unwrap(), None);

    editor.redo(&mut world, "main.fol").unwrap().unwrap();
    assert_eq!(world.source("main.fol").unwrap().text(), typed);
    // The `*` was escaped, as typed text is.
    assert!(typed.contains("big \\*world"), "{typed}");
}

/// A field of a component's element is checked against its schema, and
/// the world's node ids reach the buffer's through the shared spans.
#[test]
fn fields_are_checked_against_the_worlds_schemas() {
    let main = "#question(marks: 2)[Find it.]\n";
    let mut world = world(main);
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let source = world.source("main.fol").unwrap();
    let call = source
        .root()
        .children()
        .find(|c| c.kind() == folio_syntax::SyntaxKind::FuncCall)
        .expect("the question's call");
    let world_id = world.node_id(call.span()).expect("an id in the world");
    let id = editor
        .buffer_node(&world, "main.fol", world_id)
        .expect("the same node in the buffer");
    assert_eq!(editor.world_node(&world, "main.fol", id), Some(world_id));

    editor
        .transact(&mut world, "main.fol", "Marks", None, |tx| {
            tx.set_field(id, "marks", "5")
        })
        .unwrap();
    assert_eq!(
        world.source("main.fol").unwrap().text(),
        "#question(marks: 5)[Find it.]\n"
    );
    // The node keeps its identity in the world across the edit.
    let source = world.source("main.fol").unwrap();
    let call = source
        .root()
        .children()
        .find(|c| c.kind() == folio_syntax::SyntaxKind::FuncCall)
        .unwrap();
    assert_eq!(world.node_id(call.span()), Some(world_id));

    let refused = editor.transact(&mut world, "main.fol", "Marks", None, |tx| {
        tx.set_field(id, "colour", "red")
    });
    assert!(
        matches!(
            refused,
            Err(EditorError::Edit(EditError::UnknownField { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(
        world.source("main.fol").unwrap().text(),
        "#question(marks: 5)[Find it.]\n"
    );
}

/// A source set another way is no longer the buffer's text: the editor
/// refuses until the buffer is opened again.
#[test]
fn a_source_changed_outside_the_editor_is_refused() {
    let mut world = world("One.\n");
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    world.set_source("main.fol", "Two.\n").unwrap();
    let refused = editor.transact(&mut world, "main.fol", "Typing", None, |tx| {
        tx.insert_text(0, "A ")
    });
    assert!(
        matches!(refused, Err(EditorError::Diverged(_))),
        "{refused:?}"
    );
    assert!(editor.close("main.fol"));
    editor.open(&world, "main.fol").unwrap();
    editor
        .transact(&mut world, "main.fol", "Typing", None, |tx| {
            tx.insert_text(0, "A ")
        })
        .unwrap();
    assert_eq!(world.source("main.fol").unwrap().text(), "A Two.\n");
    assert!(matches!(
        editor.open(&world, "missing.fol"),
        Err(EditorError::NoSource(_))
    ));
}

/// An input method's composition reaches the world as provisional text,
/// is not saved, and commits as one undoable step (EditContext).
#[test]
fn a_composition_reaches_the_world_and_commits_as_one_step() {
    let main = "Zadanie pierwsze.\n";
    let mut world = world(main);
    let mut store =
        folio::store::MemoryStore::from_files([("main.fol".to_owned(), main.as_bytes().to_vec())]);
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let at = main.find(" pierwsze").unwrap();
    for composed in ["´", "ź"] {
        editor
            .compose(&mut world, "main.fol", at..at, composed)
            .unwrap();
    }
    assert_eq!(
        world.source("main.fol").unwrap().text(),
        "Zadanieź pierwsze.\n"
    );
    assert!(pdf_text(&world).contains("Zadanieź"));
    // Provisional text is no text of the file.
    assert_eq!(
        editor.save(&mut store, &mut world, "main.fol"),
        Err(EditorError::Edit(EditError::Composing))
    );
    assert_eq!(
        editor.transact(&mut world, "main.fol", "Type", None, |tx| tx
            .insert_text(0, "x")),
        Err(EditorError::Edit(EditError::Composing))
    );
    editor
        .end_composition(&mut world, "main.fol", "Typing", Some(4), true)
        .unwrap();
    assert_eq!(
        world.source("main.fol").unwrap().text(),
        "Zadanieź pierwsze.\n"
    );
    editor.save(&mut store, &mut world, "main.fol").unwrap();
    assert!(!editor.buffer("main.fol").unwrap().is_modified());
    editor.undo(&mut world, "main.fol").unwrap().unwrap();
    assert_eq!(world.source("main.fol").unwrap().text(), main);

    // A cancelled composition leaves the world as it was.
    editor.compose(&mut world, "main.fol", 0..7, "Zad").unwrap();
    editor
        .end_composition(&mut world, "main.fol", "Typing", None, false)
        .unwrap();
    assert_eq!(world.source("main.fol").unwrap().text(), main);
    assert!(pdf_text(&world).contains("Zadanie pierwsze."));
}

/// A stylesheet is a buffer too: its edits reach the cascade, and undo
/// gives back its bytes.
#[test]
fn a_stylesheet_buffer_restyles_the_build() {
    let manifest = format!("{MANIFEST}styles = [\"house.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    let sheet = "/* house */\nparagraph {\n  font-size: 11pt;\n}\n";
    world.set_source("house.fsty", sheet).unwrap();
    world.set_source("main.fol", "Body text.\n").unwrap();
    let size = |world: &World| {
        let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
        folio::span_map::glyphs(&pages.pages[0].fragment)
            .first()
            .map(|g| g.run.size)
            .unwrap()
    };
    let before = size(&world);
    let mut editor = Editor::new();
    editor.open(&world, "house.fsty").unwrap();
    assert_eq!(
        editor.buffer("house.fsty").unwrap().kind(),
        folio::edit::SourceKind::Stylesheet
    );
    let at = sheet.find("11pt").unwrap();
    editor
        .transact(&mut world, "house.fsty", "Restyle", None, |tx| {
            tx.edit_source(at..at + 2, "14")
        })
        .unwrap();
    assert_eq!(
        world.source("house.fsty").unwrap().text(),
        "/* house */\nparagraph {\n  font-size: 14pt;\n}\n"
    );
    assert!(size(&world) > before);
    editor.undo(&mut world, "house.fsty").unwrap().unwrap();
    assert_eq!(world.source("house.fsty").unwrap().text(), sheet);
    assert_eq!(size(&world), before);
}

#[test]
fn copied_markup_needs_a_wildcard_import_only_for_names_folio_lacks() {
    let main =
        "#import \"defs.fol\": *\n\n$sin alpha$ #question(marks: 1)[*b*] #calc.pi $speed$ #alpha\n";
    let world = support::world(
        MANIFEST,
        &[("main.fol", main), ("defs.fol", "#let speed = 3\n")],
    );
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let names = |text: &str| {
        let start = main.find(text).unwrap();
        let range = start..start + text.len();
        let shown = std::slice::from_ref(&range);
        editor
            .copy_markup(&world, "main.fol", range.clone(), shown)
            .unwrap()
            .names
    };
    assert!(names("$sin alpha$").is_empty());
    assert!(names("#calc.pi").is_empty());
    // Script code has no names of maths.
    assert_eq!(names("#alpha"), ["\"defs.fol\""]);
    assert_eq!(names("$speed$"), ["\"defs.fol\""]);
}
