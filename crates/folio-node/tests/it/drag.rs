//! Dropping a dragged block (#150): a snap target as a `moveBlocks`
//! operation that, made through the editor, moves the block's lines.

use folio_node::edit::{Editing, Op};
use folio_node::host::Host;

fn host(text: &str) -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", text).expect("a source");
    host
}

#[test]
fn a_dropped_block_moves_in_source() {
    let main = "= Title\n\nFirst paragraph.\n\nSecond paragraph.\n\n- one\n- two\n";
    let mut host = host(main);
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let index = |name: &str, n: usize| {
        elements
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name == name)
            .nth(n)
            .map(|(i, _)| i)
            .expect("the element")
    };
    let (first, second) = (index("paragraph", 0), index("paragraph", 1));
    let list = index("list", 0);

    // The second paragraph dropped before the first.
    let drop = host
        .drop_block(&pages, second, first)
        .unwrap()
        .expect("a drop");
    assert_eq!(drop.path, "main.fol");
    let ops: Vec<Op> = serde_json::from_value(drop.ops.clone()).unwrap();
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    editing
        .transact(&mut host, "main.fol", "Move", None, &ops)
        .unwrap();
    assert_eq!(
        editing.text("main.fol").unwrap(),
        "= Title\n\nSecond paragraph.\n\nFirst paragraph.\n\n- one\n- two\n"
    );
    editing.undo(&mut host, "main.fol").unwrap();

    // The list, with its items, dropped last in the document: after its
    // parent's last block, here itself, so none; and before the first
    // paragraph.
    let pages = host.pages("pdf", None, None).expect("laid out again");
    let drop = host
        .drop_block(&pages, list, first)
        .unwrap()
        .expect("a drop");
    let ops: Vec<Op> = serde_json::from_value(drop.ops).unwrap();
    editing
        .transact(&mut host, "main.fol", "Move", None, &ops)
        .unwrap();
    assert_eq!(
        editing.text("main.fol").unwrap(),
        "= Title\n\n- one\n- two\n\nFirst paragraph.\n\nSecond paragraph.\n"
    );

    // Pages of an earlier revision are refused; an element on a target
    // that is no sibling or parent gives no drop.
    assert!(host.drop_block(&pages, list, first).is_err());
    let pages = host.pages("pdf", None, None).expect("laid out again");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let item = elements
        .iter()
        .position(|e| e.name == "list-item")
        .expect("an item");
    let paragraph = elements.iter().position(|e| e.name == "paragraph").unwrap();
    assert_eq!(host.drop_block(&pages, item, paragraph).unwrap(), None);
    // An item dropped after its list's last item.
    let list = elements.iter().position(|e| e.name == "list").unwrap();
    let drop = host
        .drop_block(&pages, item, list)
        .unwrap()
        .expect("a drop");
    let ops: Vec<Op> = serde_json::from_value(drop.ops).unwrap();
    editing
        .transact(&mut host, "main.fol", "Move", None, &ops)
        .unwrap();
    assert_eq!(
        editing.text("main.fol").unwrap(),
        "= Title\n\n- two\n- one\n\nFirst paragraph.\n\nSecond paragraph.\n"
    );
}

#[test]
fn sections_move_with_their_blocks() {
    let main = "Intro.\n\n= A\n\nIn A.\n\n= B\n\nIn B.\n\n- b1\n- b2\n";
    let mut host = host(main);
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let index = |name: &str, n: usize| {
        elements
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name == name)
            .nth(n)
            .map(|(i, _)| i)
            .expect("the element")
    };
    let (a, b) = (index("section", 0), index("section", 1));
    let intro = index("paragraph", 0);
    let doc = index("doc", 0);
    let mut editing = Editing::new();
    editing.open(&host, "main.fol").unwrap();
    // Each move is undone after it, so the same elements stand on the
    // pages laid out again.
    let mut apply = |host: &mut Host, dragged: usize, target: usize| {
        let pages = host.pages("pdf", None, None).expect("laid out");
        let drop = host
            .drop_block(&pages, dragged, target)
            .unwrap()
            .expect("a drop");
        let ops: Vec<Op> = serde_json::from_value(drop.ops).unwrap();
        editing
            .transact(host, "main.fol", "Move", None, &ops)
            .unwrap();
        let text = editing.text("main.fol").unwrap();
        editing.undo(host, "main.fol").unwrap();
        text
    };
    // Section B, with its paragraph and list, before section A.
    assert_eq!(
        apply(&mut host, b, a),
        "Intro.\n\n= B\n\nIn B.\n\n- b1\n- b2\n\n= A\n\nIn A.\n"
    );
    // Section A after the document's last block: after section B's list.
    assert_eq!(
        apply(&mut host, a, doc),
        "Intro.\n\n= B\n\nIn B.\n\n- b1\n- b2\n\n= A\n\nIn A.\n"
    );
    // Where a block would join a section, or a section take in a block,
    // there is no drop: the first paragraph after the last section or
    // before section B, section A before the first paragraph.
    let pages = host.pages("pdf", None, None).expect("laid out");
    assert_eq!(host.drop_block(&pages, intro, doc).unwrap(), None);
    assert_eq!(host.drop_block(&pages, intro, b).unwrap(), None);
    assert_eq!(host.drop_block(&pages, a, intro).unwrap(), None);
}

#[test]
fn content_a_binding_holds_does_not_move() {
    let main = "#let note = [\n  Remember.\n\n  Twice.\n]\n\n#note\n\nAfter.\n";
    let host = host(main);
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let paragraphs: Vec<_> = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == "paragraph")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(paragraphs.len(), 3, "{elements:?}");
    assert_eq!(
        host.drop_block(&pages, paragraphs[1], paragraphs[0])
            .unwrap(),
        None
    );
    assert_eq!(
        host.drop_block(&pages, paragraphs[2], paragraphs[0])
            .unwrap(),
        None
    );
}

#[test]
fn blocks_a_loop_makes_do_not_move() {
    let main = "#for q in (1, 2) [\n  Made #q.\n\n]\n\nA paragraph.\n";
    let host = host(main);
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let paragraphs: Vec<_> = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == "paragraph")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(paragraphs.len(), 3, "{elements:?}");
    let last = *paragraphs.last().unwrap();
    assert_eq!(host.drop_block(&pages, paragraphs[0], last).unwrap(), None);
    assert_eq!(host.drop_block(&pages, last, paragraphs[0]).unwrap(), None);
}

#[test]
fn drops_that_join_lists_or_leave_hidden_content_behind_do_nothing() {
    let main = "- a\n- b\n\nSome text.\n\n- c\n\nEnd.\n";
    let lists_host = host(main);
    let pages = lists_host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let lists: Vec<_> = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == "list")
        .map(|(i, _)| i)
        .collect();
    let text = elements.iter().position(|e| e.name == "paragraph").unwrap();
    let end = elements
        .iter()
        .rposition(|e| e.name == "paragraph")
        .unwrap();
    // The first list before the second, or the text between them away.
    assert_eq!(
        lists_host.drop_block(&pages, lists[0], lists[1]).unwrap(),
        None
    );
    assert_eq!(lists_host.drop_block(&pages, text, end).unwrap(), None);
    // The end paragraph before the second list moves.
    assert!(
        lists_host
            .drop_block(&pages, end, lists[1])
            .unwrap()
            .is_some()
    );

    // A section with source after its last block shown, which the page
    // leaves out (here a condition; another variant's content alike),
    // does not move.
    let main = "= A\n\nShown.\n\n#if false [Hidden.]\n\n= B\n\nIn B.\n";
    let other = host(main);
    let pages = other.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let doc = elements.iter().position(|e| e.name == "doc").unwrap();
    let sections: Vec<_> = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == "section")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(other.drop_block(&pages, sections[0], doc).unwrap(), None);
    assert!(
        other
            .drop_block(&pages, sections[1], sections[0])
            .unwrap()
            .is_some()
    );
}

#[test]
fn blocks_do_not_move_into_or_out_of_a_conditions_body() {
    let main = "Para A.\n\n#if true [\n  Para B.\n]\n\nPara C.\n";
    let host = host(main);
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let paragraphs: Vec<_> = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == "paragraph")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(paragraphs.len(), 3, "{elements:?}");
    assert_eq!(
        host.drop_block(&pages, paragraphs[2], paragraphs[1])
            .unwrap(),
        None
    );
    assert_eq!(
        host.drop_block(&pages, paragraphs[1], paragraphs[0])
            .unwrap(),
        None
    );
    assert!(
        host.drop_block(&pages, paragraphs[2], paragraphs[0])
            .unwrap()
            .is_some()
    );
}
