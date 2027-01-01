//! Margin notes on the page (#150): a click in the margin column adds a
//! sidenote at the end of the body line beside it, and a sidenote dropped
//! on the body is anchored again where it lands.

use folio_node::edit::{Editing, Op};
use folio_node::host::Host;

const MAIN: &str = "First line of text, long enough to wrap over more than one line of \
                    the body so that a click beside it finds a line end.#footnote[A footnote, \
                    set at the foot of the body.]\n\n\
                    Second paragraph.#sidenote[A note.] <n1> More words after it.\n\n\
                    #let made = sidenote[Made.]\n\
                    Third paragraph#made with a note a binding holds.\n\n\
                    #if true [Gated paragraph#sidenote[Gated.] under a condition.]\n";

fn project() -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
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
    let mut host = project();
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
    let body = host
        .note_anchor(&pages, None, 0, 60.0, y)
        .expect("an anchor");
    assert!(body["height"].as_f64().unwrap() > 0.0);
    assert!(
        host.add_note(&pages, 0, 60.0, y, "sidenote")
            .unwrap()
            .is_none()
    );
    assert!(host.add_note(&pages, 0, x, y, "footnote").is_err());
    // A click at the foot of the column, beside the footnote, anchors in
    // the body text above it, never inside the footnote.
    let foot = margin["y"].as_f64().unwrap() + margin["height"].as_f64().unwrap() - 2.0;
    let low = host
        .add_note(&pages, 0, x, foot, "sidenote")
        .unwrap()
        .expect("a note");
    let low = apply(&mut project(), &low.ops);
    let note = low.find("#sidenote[]").unwrap();
    let footnote = low.find("#footnote[").unwrap();
    assert!(
        !(footnote < note && note < footnote + low[footnote..].find(']').unwrap()),
        "{low}"
    );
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
    let mut host = project();
    let pages = host.pages("pdf", None, None).expect("laid out");
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let note = elements
        .iter()
        .position(|e| e.name == "sidenote")
        .expect("the note");
    let paragraph = elements.iter().position(|e| e.name == "paragraph").unwrap();
    // A paragraph is not a note.
    assert!(host.move_note(&pages, paragraph, 0, 60.0, 60.0).is_err());
    // A note a binding holds moves every use: refused.
    let notes: Vec<usize> = (0..elements.len())
        .filter(|&i| elements[i].name == "sidenote")
        .collect();
    let [first, made, gated] = notes[..] else {
        panic!("three sidenotes: {notes:?}")
    };
    assert_eq!(first, note);
    assert!(host.move_note(&pages, made, 0, 0.0, 60.0).is_err());
    // A note under a condition stays under it: dropped beside the first
    // line, it is anchored at the nearest line under the same condition,
    // where it stands already, and does not move.
    let stays = host.move_note(&pages, gated, 0, 0.0, 60.0).unwrap();
    if let Some(stays) = stays {
        let text = apply(&mut project(), &stays.ops);
        let open = text.find("#if true [").unwrap();
        assert!(text[open..].contains("#sidenote[Gated.]"), "{text}");
    }
    // Dropped beside the first line: after its last word, with its label.
    let margin = pages.margin_column(0).unwrap();
    let top = margin["y"].as_f64().unwrap() + 6.0;
    let moved = host
        .move_note(&pages, note, 0, 0.0, top)
        .unwrap()
        .expect("a move");
    let text = apply(&mut host, &moved.ops);
    let at = text
        .find("#sidenote[A note.] <n1>")
        .expect("the note with its label");
    assert!(at < text.find("\n\n").unwrap(), "{text}");
    assert!(
        text[..at].ends_with(|c: char| c.is_alphanumeric() || c == ','),
        "{text}"
    );
    assert!(text.contains("Second paragraph. More words"), "{text}");
}

/// The markup beside a note that is moved away stays what it is (#2027).
#[test]
fn a_note_between_a_bold_word_and_a_letter_is_moved() {
    for (written, left) in [
        ("*bold*#sidenote[A note.]word", "#strong[bold]word"),
        ("#speed#sidenote[A note.]s", "#[#speed]s"),
    ] {
        let main =
            format!("#let speed = [fast]\nFirst line of text.\n\nSecond with {written} here.\n");
        let mut host = project();
        host.set_source("main.fol", &main).unwrap();
        let pages = host.pages("pdf", None, None).expect("laid out");
        let top = pages.margin_column(0).expect("a margin column")["y"]
            .as_f64()
            .unwrap();
        let note = (0..)
            .find(|&i| pages.element(i).expect("the note").name == "sidenote")
            .unwrap();
        let moved = host
            .move_note(&pages, note, 0, 0.0, top + 1.0)
            .unwrap()
            .expect("a move");
        assert_eq!(
            apply(&mut host, &moved.ops),
            format!(
                "#let speed = [fast]\nFirst line of text.#sidenote[A note.]\n\n\
                 Second with {left} here.\n"
            )
        );
    }
}

/// A note the project declares (#1614): listed among the pages' margin
/// notes, added by its name and moved by its handle, as a sidenote is.
#[test]
fn a_note_the_project_declares_is_added_and_moved_as_a_sidenote() {
    let mut host = project();
    let main = format!(
        "#element hint() {{\n  kind: note\n  body: inline\n}}\n\n{}\n\n\
         Fourth paragraph.#hint[A hint.] With words after it.\n",
        MAIN.trim_end()
    );
    host.set_source("main.fol", &main).expect("a source");
    let pages = host.pages("pdf", None, None).expect("laid out");
    let notes: Vec<_> = pages
        .margin_notes()
        .iter()
        .map(|span| {
            let (node, instance) = span.split_once(':').unwrap();
            let found = pages.element_of(node.parse().unwrap(), instance.parse().unwrap());
            pages.element(found.unwrap()).unwrap().name
        })
        .collect();
    assert_eq!(notes.last().map(|n| n.as_str()), Some("project.hint"));
    assert!(notes.iter().any(|n| n == "sidenote") && !notes.iter().any(|n| n == "footnote"));
    let margin = pages.margin_column(0).expect("a margin column");
    let x = margin["x"].as_f64().unwrap() + 5.0;
    let top = margin["y"].as_f64().unwrap() + 6.0;
    // Added by the name a call writes; an element of another kind is
    // refused.
    let add = host
        .add_note(&pages, 0, x, top, "hint")
        .unwrap()
        .expect("a note");
    assert_eq!(add.ops[0]["callee"], "hint");
    assert!(host.add_note(&pages, 0, x, top, "paragraph").is_err());
    // One a call must give a field to is not written empty.
    let mut fielded = project();
    let main_level =
        main.replacen("hint()", "hint(level: int)", 1)
            .replacen("#hint[", "#hint(level: 1)[", 1);
    fielded.set_source("main.fol", &main_level).unwrap();
    let shown = fielded.pages("pdf", None, None).expect("laid out");
    assert!(fielded.add_note(&shown, 0, x, top, "hint").is_err());
    // Moved by its handle to the first line, as a sidenote is.
    let elements: Vec<_> = (0..).map_while(|i| pages.element(i)).collect();
    let hint = elements
        .iter()
        .position(|e| e.name == "project.hint")
        .expect("the hint");
    let moved = host
        .move_note(&pages, hint, 0, 0.0, top)
        .unwrap()
        .expect("a move");
    assert_eq!(moved.path, "main.fol");
    let mut edited = project();
    edited.set_source("main.fol", &main).unwrap();
    let text = apply(&mut edited, &moved.ops);
    let at = text.find("#hint[A hint.]").expect("the hint");
    assert!(at < text.find("\n\nSecond").unwrap(), "{text}");
    assert!(text.contains("Fourth paragraph. With words"), "{text}");
}

/// A declared note is a variable (#1614): added and moved only where its
/// name stands for its declaration, after it and in files that import it.
#[test]
fn a_declared_note_stays_where_its_name_is_bound() {
    let hint = "#element hint() {\n  kind: note\n  body: inline\n}\n";
    let main = format!("Opening line.\n\n{hint}\nSecond line.\n\nThird line.#hint[A hint.]\n");
    let mut host = project();
    host.set_source("main.fol", &main).unwrap();
    let pages = host.pages("pdf", None, None).expect("laid out");
    let margin = pages.margin_column(0).expect("a margin column");
    let x = margin["x"].as_f64().unwrap() + 5.0;
    let top = margin["y"].as_f64().unwrap() + 1.0;
    let after = |ops: &serde_json::Value, i: usize, key: &str| {
        let op = &ops[i];
        op[key]
            .as_u64()
            .or_else(|| op["range"]["start"].as_u64())
            .unwrap() as usize
    };
    // Beside the opening line, above the declaration: the next line.
    let second = main.find("Second line.").unwrap() + "Second line.".len() - 1;
    let add = host
        .add_note(&pages, 0, x, top, "hint")
        .unwrap()
        .expect("a note");
    assert!(after(&add.ops, 0, "at") >= second, "{}", add.ops);
    let sidenote = host
        .add_note(&pages, 0, x, top, "sidenote")
        .unwrap()
        .expect("a note");
    assert!(after(&sidenote.ops, 0, "at") < main.find("#element").unwrap());
    let element = (0..)
        .find(|&i| pages.element(i).expect("the hint").name == "project.hint")
        .unwrap();
    let moved = host
        .move_note(&pages, element, 0, 0.0, top)
        .unwrap()
        .expect("a move");
    assert!(after(&moved.ops, 1, "at") >= second, "{}", moved.ops);

    // A chapter that does not import the note takes none; one that does, does.
    for (import, taken) in [("", false), ("#import \"notes.fol\": *\n\n", true)] {
        let mut host = project();
        host.set_source("notes.fol", hint).unwrap();
        host.set_source("chapter.fol", &format!("{import}Chapter text.\n"))
            .unwrap();
        host.set_source(
            "main.fol",
            "#import \"notes.fol\": hint\n#include \"chapter.fol\"\n",
        )
        .unwrap();
        let pages = host.pages("pdf", None, None).expect("laid out");
        let add = host.add_note(&pages, 0, x, top, "hint").unwrap();
        assert_eq!(add.map(|d| d.path), taken.then(|| "chapter.fol".into()));
    }
}

/// A declared note set in the text (`placement: here`) is a block there: a
/// sidenote inside it is dragged to another of its lines (#1614).
#[test]
fn a_note_in_a_declared_note_set_in_the_text_is_moved() {
    let mut host = project();
    let main = "#element tip() {\n  kind: note\n  body: blocks\n}\n\nOpening line.\n\n\
                #tip[\n  First tip line.\n\n  Second tip line.#sidenote[Aside.]\n]\n";
    host.set_source("main.fol", main).unwrap();
    host.set_source(
        "main.fsty",
        "page { page-size: A5; margin-outer: 45mm; margin-column: outer, width 34mm, gap 5mm; }\n\
         tip { placement: here; }\n",
    )
    .unwrap();
    let pages = host.pages("pdf", None, None).expect("laid out");
    let top = pages.margin_column(0).expect("a margin column")["y"]
        .as_f64()
        .unwrap();
    let element = (0..)
        .find(|&i| pages.element(i).expect("the sidenote").name == "sidenote")
        .unwrap();
    let moved = host
        .move_note(&pages, element, 0, 0.0, top)
        .unwrap()
        .expect("a move");
    let text = apply(&mut host, &moved.ops);
    assert!(text.contains("First tip line.#sidenote[Aside.]"), "{text}");
}

/// Which declared notes the pages list as margin notes (#1614): not one set
/// in the text, a faded one a variant hides included, but one placed as a
/// float, which hangs on its anchor.
#[test]
fn the_pages_list_the_notes_that_hang_on_an_anchor() {
    let listed = |placement: &str, ghosts: bool| {
        let mut host = Host::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
             styles = [\"main.fsty\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
             [variants.markscheme]\ntargets = [\"pdf\"]\n",
            None,
        )
        .expect("a manifest");
        host.set_source(
            "main.fol",
            "#element tip() {\n  kind: note\n  body: blocks\n}\n\nOpening line.\n\n#tip[A tip.]\n",
        )
        .unwrap();
        let hidden = if ghosts {
            "@variant exam { tip { display: none; } }\n"
        } else {
            ""
        };
        host.set_source(
            "main.fsty",
            &format!(
                "page {{ page-size: A5; margin-outer: 45mm; \
                 margin-column: outer, width 34mm, gap 5mm; }}\n\
                 tip {{ placement: {placement}; }}\n{hidden}"
            ),
        )
        .unwrap();
        let pages = if ghosts {
            host.ghost_pages("pdf", Some("exam"), None)
        } else {
            host.pages("pdf", Some("exam"), None)
        };
        pages.expect("laid out").margin_notes().len()
    };
    assert_eq!(listed("auto", false), 1);
    assert_eq!(listed("top", false), 1);
    assert_eq!(listed("here", false), 0);
    assert_eq!(listed("auto", true), 1);
    assert_eq!(listed("here", true), 0);
}
