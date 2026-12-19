//! Comments on documents (SPEC §12.5, #173): comment files beside the
//! sources that no build reads, anchors found again after edits, and
//! comments written as Word comments when a DOCX build asks for them, only
//! on what the variant shows, under the leak check.

use std::io::{Cursor, Read};

use folio::comments::{self, Anchor, Comment, Comments, Note, Placement, Reply};
use folio::leaks::LEAK_TEXT;
use folio::store::{MemoryStore, SourceStore};
use folio::{Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"paper.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"docx\", \"pdf\"]\n\n\
                        [variants.markscheme]\ntargets = [\"docx\"]\n";

const STYLE: &str = "figure { placement: here; }\n\
                     figure.answer { display: none; }\n\
                     @variant markscheme { figure.answer { display: block; } }\n";

const MAIN: &str = "= Question one\n\n\
                    A ball is dropped from rest. Find its speed after two seconds.\n\n\
                    #figure(class: \"answer\")[The speed is nineteen point six metres per second.]\n";

fn store() -> MemoryStore {
    MemoryStore::from_files([
        ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
        ("paper.fsty".to_owned(), STYLE.as_bytes().to_vec()),
        ("main.fol".to_owned(), MAIN.as_bytes().to_vec()),
    ])
}

fn comment(id: &str, quote: &str, text: &str) -> Comment {
    let at = MAIN.find(quote).unwrap();
    Comment {
        id: id.into(),
        anchor: Anchor::at(MAIN, at..at + quote.len()).unwrap(),
        note: Note {
            author: "Adam Markiewicz".into(),
            created: Some("2026-12-19T15:30:00.250Z".into()),
            text: text.into(),
        },
        resolved: false,
        replies: Vec::new(),
    }
}

/// A store with comments on the question and on the hidden answer, and a
/// world built from it with the comments to export.
fn commented() -> (MemoryStore, World) {
    let mut store = store();
    let mut on_main = Comments::new("main.fol");
    let mut question = comment("q", "dropped from rest", "Say from what height.");
    question.replies.push(Reply {
        id: "q-1".into(),
        note: Note {
            author: "Asia".into(),
            created: None,
            text: "Agreed.\nAdd 20 m.".into(),
        },
    });
    on_main.add(question);
    on_main.add(comment("a", "nineteen point six", "Round to 2 s.f."));
    on_main.write(&mut store).unwrap();
    let mut world = folio::store::world(&mut store, World::builder()).unwrap();
    let (exported, errors) = comments::export(&mut store, &world).unwrap();
    assert!(errors.is_empty());
    world.set_export_comments(Some(exported));
    (store, world)
}

fn parts(world: &World, variant: &str) -> Vec<(String, String)> {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect()
}

fn part<'a>(parts: &'a [(String, String)], name: &str) -> Option<&'a str> {
    parts
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, x)| x.as_str())
}

#[test]
fn comment_files_are_hidden_from_builds() {
    let (mut store, world) = commented();
    let path = comments::file_path("main.fol");
    assert_eq!(path, ".folio/comments/main.fol.toml");
    let text = String::from_utf8(store.read(&path).unwrap().unwrap()).unwrap();
    assert!(text.contains("quote = \"dropped from rest\""), "{text}");
    // No build reads it: a PDF build is the same without the file.
    let exam = Name::new("exam").unwrap();
    let with = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
    store.remove(&path).unwrap();
    let plain = folio::store::world(&mut store, World::builder()).unwrap();
    let without = folio::compile(&plain, Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(with.output, without.output);
}

#[test]
fn docx_writes_word_comments_on_what_the_variant_shows() {
    let (_, world) = commented();
    let markscheme = parts(&world, "markscheme");
    let xml = part(&markscheme, "word/comments.xml").expect("a comments part");
    assert!(xml.contains("Say from what height."), "{xml}");
    assert!(xml.contains("Round to 2 s.f."), "{xml}");
    assert!(xml.contains("w:author=\"Asia\""), "{xml}");
    assert!(xml.contains("w:initials=\"AM\""), "{xml}");
    assert!(xml.contains("w:date=\"2026-12-19T15:30:00Z\""), "{xml}");
    let extended = part(&markscheme, "word/commentsExtended.xml").unwrap();
    assert!(extended.contains("w15:paraIdParent"), "{extended}");
    let document = part(&markscheme, "word/document.xml").unwrap();
    // The range is around the anchored words: the run is cut there.
    let start = document.find("<w:commentRangeStart w:id=\"0\"/>").unwrap();
    let end = document.find("<w:commentRangeEnd w:id=\"0\"/>").unwrap();
    let between = &document[start..end];
    assert!(between.contains(">dropped from rest<"), "{between}");
    assert!(document.contains("<w:commentReference w:id=\"1\"/>"));
    assert_eq!(document.matches("<w:commentRangeEnd ").count(), 3);

    // The exam hides the answer, so its comment is not written.
    let exam = parts(&world, "exam");
    let xml = part(&exam, "word/comments.xml").unwrap();
    assert!(xml.contains("Say from what height."));
    assert!(!xml.contains("Round to 2 s.f."), "{xml}");
    let document = part(&exam, "word/document.xml").unwrap();
    assert_eq!(document.matches("<w:commentRangeEnd ").count(), 2);
}

#[test]
fn without_the_ask_no_comments_are_written() {
    let (_, mut world) = commented();
    world.set_export_comments(None);
    let parts = parts(&world, "markscheme");
    assert!(part(&parts, "word/comments.xml").is_none());
}

#[test]
fn a_comment_that_quotes_a_hidden_answer_is_a_leak() {
    let mut store = store();
    let mut on_main = Comments::new("main.fol");
    on_main.add(comment(
        "q",
        "dropped from rest",
        "The speed is nineteen point six metres per second, as the scheme says.",
    ));
    on_main.write(&mut store).unwrap();
    let mut world = folio::store::world(&mut store, World::builder()).unwrap();
    let (exported, _) = comments::export(&mut store, &world).unwrap();
    world.set_export_comments(Some(exported));
    let exam = Name::new("exam").unwrap();
    let found = folio::check_leaks(&world, Target::Docx, Some(&exam), None).unwrap();
    assert!(
        found.iter().any(|d| d.code.as_deref() == Some(LEAK_TEXT)),
        "{found:?}"
    );
}

#[test]
fn anchors_survive_an_edit_elsewhere() {
    let (mut store, _) = commented();
    let edited = MAIN.replace(
        "= Question one",
        "= Question one (5 marks)\n\nRead carefully.",
    );
    let mut on_main = Comments::read(&store, "main.fol").unwrap();
    let placed = on_main.reanchor(&edited);
    assert!(
        placed.iter().all(|(_, p)| *p == Placement::Moved),
        "{placed:?}"
    );
    let q = on_main.get("q").unwrap();
    assert_eq!(&edited[q.anchor.range()], "dropped from rest");
    on_main.write(&mut store).unwrap();
    assert_eq!(Comments::read(&store, "main.fol").unwrap(), on_main);
}

#[test]
fn editor_transactions_move_anchors() {
    let (mut store, mut world) = commented();
    let mut on_main = Comments::read(&store, "main.fol").unwrap();
    let mut editor = folio::edit::Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let at = MAIN.find("A ball").unwrap();
    let changes = editor
        .transact(&mut world, "main.fol", "type", None, |t| {
            t.insert_text(at, "Now. ")
        })
        .unwrap();
    let text = world.source("main.fol").unwrap().text().to_owned();
    on_main.follow(&changes);
    let q = on_main.get("q").unwrap();
    assert_eq!(&text[q.anchor.range()], "dropped from rest");
    on_main.write(&mut store).unwrap();
}

/// The text of a part's `w:t` elements, joined.
fn text_of(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<w:t") {
        let after = &rest[start + 4..];
        if !(after.starts_with('>') || after.starts_with(' ')) {
            rest = after;
            continue;
        }
        let open = after.find('>').unwrap() + 1;
        let close = after.find("</w:t>").unwrap();
        out.push_str(&after[open..close]);
        rest = &after[close..];
    }
    out
}

#[test]
fn comments_change_no_text_of_the_document() {
    let (_, mut world) = commented();
    let with = parts(&world, "markscheme");
    world.set_export_comments(None);
    let without = parts(&world, "markscheme");
    let document = |p: &[(String, String)]| text_of(part(p, "word/document.xml").unwrap());
    assert_eq!(document(&with), document(&without));
}

#[test]
fn exported_comments_follow_later_edits() {
    let (_, mut world) = commented();
    world
        .set_source(
            "main.fol",
            &format!("= Intro\n\nRead this first.\n\n{MAIN}"),
        )
        .unwrap();
    let markscheme = parts(&world, "markscheme");
    let document = part(&markscheme, "word/document.xml").unwrap();
    let start = document.find("<w:commentRangeStart w:id=\"0\"/>").unwrap();
    let end = document.find("<w:commentRangeEnd w:id=\"0\"/>").unwrap();
    assert!(document[start..end].contains(">dropped from rest<"));
}

#[test]
fn a_range_does_not_reach_from_the_body_into_a_footnote() {
    let main = "Energy#footnote[In joules, as the unit says.] is conserved.\n";
    let mut store = MemoryStore::from_files([
        ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
        ("paper.fsty".to_owned(), STYLE.as_bytes().to_vec()),
        ("main.fol".to_owned(), main.as_bytes().to_vec()),
    ]);
    let mut on_main = Comments::new("main.fol");
    let end = main.find(" conserved").unwrap();
    on_main.add(Comment {
        id: "c".into(),
        anchor: Anchor::at(main, 0..end).unwrap(),
        note: Note {
            author: "Adam".into(),
            created: Some("not a time".into()),
            text: "Which energy?".into(),
        },
        resolved: false,
        replies: Vec::new(),
    });
    on_main.write(&mut store).unwrap();
    let mut world = folio::store::world(&mut store, World::builder()).unwrap();
    let (exported, _) = comments::export(&mut store, &world).unwrap();
    world.set_export_comments(Some(exported));
    let exam = parts(&world, "exam");
    let document = part(&exam, "word/document.xml").unwrap();
    assert_eq!(document.matches("<w:commentRangeStart ").count(), 1);
    assert_eq!(document.matches("<w:commentRangeEnd ").count(), 1);
    let notes = part(&exam, "word/footnotes.xml").unwrap();
    assert!(!notes.contains("w:commentRange"), "{notes}");
    // A time that is not one is left out.
    let xml = part(&exam, "word/comments.xml").unwrap();
    assert!(!xml.contains("w:date"), "{xml}");
}
