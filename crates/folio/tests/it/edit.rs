//! Editing a world's sources through `folio-edit` (SPEC §12.4): a
//! transaction changes the world, a recompile sees it, undo restores the
//! text byte for byte, and transactions are checked against the world's
//! element schemas, components' and the project's own included.

use folio::edit::{EditError, Editor, EditorError};
use folio::{Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n";

fn pdf_text(world: &World) -> String {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    folio_pdf::extract_text(&pdf).unwrap().pages.join(" ")
}

fn world(main: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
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
