//! Comments on documents (SPEC §12.5, #173): remarks in the sources
//! (`/*? … */`) that no build prints, edits that add and answer them, and
//! remarks written as Word comments when a DOCX build asks for them, only
//! on what the variant shows, under the leak check.

use std::io::{Cursor, Read};

use folio::comments::Note;
use folio::comments::{self, Change};
use folio::leaks::LEAK_TEXT;
use folio::store::MemoryStore;
use folio::{Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"paper.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"docx\", \"pdf\"]\n\n\
                        [variants.markscheme]\ntargets = [\"docx\"]\n";

const STYLE: &str = "figure { placement: here; }\n\
                     figure.answer { display: none; }\n\
                     @variant markscheme { figure.answer { display: block; } }\n";

const PLAIN: &str = "= Question one\n\n\
                     A ball is dropped from rest. Find its speed after two seconds.\n\n\
                     #figure(class: \"answer\")[The speed is nineteen point six metres per second.]\n";

/// The paper with a remark on the question, answered, and one on the
/// hidden answer.
const MAIN: &str = "= Question one\n\n\
                    A ball is /*{dropped from rest}? Adam Markiewicz 2026-12-19T15:30:00.250Z: Say from *what height*.\n\
                    > Kim: Agreed.\n  Add 20 m. */. Find its speed after two seconds.\n\n\
                    #figure(class: \"answer\")[The speed is /*{nineteen point six}? Adam: Round to 2 s.f. */ metres per second.]\n";

fn world(main: &str) -> World {
    let mut store = MemoryStore::from_files([
        ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
        ("paper.fsty".to_owned(), STYLE.as_bytes().to_vec()),
        ("main.fol".to_owned(), main.as_bytes().to_vec()),
    ]);
    folio::store::world(&mut store, World::builder()).unwrap()
}

fn commented() -> World {
    let mut world = world(MAIN);
    world.set_export_comments(true);
    world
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
fn remarks_change_no_output() {
    let exam = Name::new("exam").unwrap();
    let with = folio::compile(&commented(), Target::Pdf, Some(&exam)).unwrap();
    let without = folio::compile(&world(PLAIN), Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(with.output, without.output);
    // Nor a Word file that does not ask for them.
    let mut asked = commented();
    asked.set_export_comments(false);
    assert_eq!(
        parts(&asked, "markscheme"),
        parts(&world(PLAIN), "markscheme")
    );
}

#[test]
fn docx_writes_word_comments_on_what_the_variant_shows() {
    let world = commented();
    let markscheme = parts(&world, "markscheme");
    let xml = part(&markscheme, "word/comments.xml").expect("a comments part");
    assert!(xml.contains(">Say from <"), "{xml}");
    // Notes are markup: strong text is bold.
    assert!(
        xml.contains("<w:b/></w:rPr><w:t xml:space=\"preserve\">what height<"),
        "{xml}"
    );
    assert!(xml.contains("Round to 2 s.f."), "{xml}");
    assert!(xml.contains("w:author=\"Kim\""), "{xml}");
    assert!(xml.contains("w:initials=\"AM\""), "{xml}");
    assert!(xml.contains("w:date=\"2026-12-19T15:30:00Z\""), "{xml}");
    assert!(xml.contains(">Add 20 m.<"), "{xml}");
    let extended = part(&markscheme, "word/commentsExtended.xml").unwrap();
    assert!(extended.contains("w15:paraIdParent"), "{extended}");
    let document = part(&markscheme, "word/document.xml").unwrap();
    // The range is around the remarked words: the run is cut there.
    let start = document.find("<w:commentRangeStart w:id=\"0\"/>").unwrap();
    let end = document.find("<w:commentRangeEnd w:id=\"0\"/>").unwrap();
    let between = &document[start..end];
    assert!(between.contains(">dropped from rest<"), "{between}");
    assert!(document.contains("<w:commentReference w:id=\"1\"/>"));
    assert_eq!(document.matches("<w:commentRangeEnd ").count(), 3);

    // The exam hides the answer, so its remark is not written.
    let exam = parts(&world, "exam");
    let xml = part(&exam, "word/comments.xml").unwrap();
    assert!(xml.contains(">Say from <"));
    assert!(!xml.contains("Round to 2 s.f."), "{xml}");
    let document = part(&exam, "word/document.xml").unwrap();
    assert_eq!(document.matches("<w:commentRangeEnd ").count(), 2);
}

#[test]
fn content_shown_twice_carries_its_comment_once() {
    let main =
        "#let g = [gravity/*? Adam: Units? */]\n\nFirst #g here.\n\nBetween.\n\nThen #g again.\n";
    let mut world = world(main);
    world.set_export_comments(true);
    let exam = parts(&world, "exam");
    let document = part(&exam, "word/document.xml").unwrap();
    let start = document.find("<w:commentRangeStart w:id=\"0\"/>").unwrap();
    let end = document.find("<w:commentRangeEnd w:id=\"0\"/>").unwrap();
    let between = &document[start..end];
    assert!(between.contains(">gravity<"), "{between}");
    assert!(!between.contains("Between."), "{between}");
    assert_eq!(document.matches("<w:commentRangeEnd ").count(), 1);
}

#[test]
fn a_stretch_partly_hidden_is_not_written() {
    let main = "/*{Find its speed.\n\n#figure(class: \"answer\")[Twenty metres per second.]}? Adam: Check it. */\n";
    let mut world = world(main);
    world.set_export_comments(true);
    let exam = parts(&world, "exam");
    assert!(part(&exam, "word/comments.xml").is_none());
    let document = part(&exam, "word/document.xml").unwrap();
    assert!(!document.contains("w:commentRange"), "{document}");
    let markscheme = parts(&world, "markscheme");
    let xml = part(&markscheme, "word/comments.xml").unwrap();
    assert!(xml.contains("Check it."), "{xml}");
}

#[test]
fn a_remark_that_quotes_a_hidden_answer_is_a_leak() {
    let main = PLAIN.replace(
        "dropped",
        "dropped/*? Adam: The speed is nineteen point six metres per second, as the scheme says. */",
    );
    let mut world = world(&main);
    world.set_export_comments(true);
    let exam = Name::new("exam").unwrap();
    let found = folio::check_leaks(&world, Target::Docx, Some(&exam), None).unwrap();
    assert!(
        found.iter().any(|d| d.code.as_deref() == Some(LEAK_TEXT)),
        "{found:?}"
    );
}

#[test]
fn a_thread_inside_a_hidden_answer_is_left_out() {
    let main = PLAIN
        .replace("A ball is dropped", "/*{A ball is dropped}<q1>*/")
        .replace(
            "The speed is",
            "The speed is /*? @q1 Adam: Accept twenty. */",
        );
    let mut text = world(&main);
    text.set_export_comments(true);
    let exam = parts(&text, "exam");
    assert!(part(&exam, "word/comments.xml").is_none());
    let markscheme = parts(&text, "markscheme");
    let xml = part(&markscheme, "word/comments.xml").expect("a comments part");
    assert!(xml.contains("Accept twenty."), "{xml}");

    // An answer of a formula alone hides its thread too.
    let main = PLAIN
        .replace("A ball is dropped", "/*{A ball is dropped}<q1>*/")
        .replace(
            "The speed is nineteen point six metres per second.",
            "$v = 19.6$ /*? @q1 Adam: Accept twenty. */",
        );
    let mut formula = world(&main);
    formula.set_export_comments(true);
    let exam = parts(&formula, "exam");
    assert!(part(&exam, "word/comments.xml").is_none());
    let markscheme = parts(&formula, "markscheme");
    let xml = part(&markscheme, "word/comments.xml").expect("a comments part");
    assert!(xml.contains("Accept twenty."), "{xml}");
}

#[test]
fn a_thread_before_a_hidden_answer_is_written() {
    let main = PLAIN
        .replace("A ball is dropped", "/*{A ball is dropped}<q1>*/")
        .replace(
            "after two seconds.",
            "after two seconds. /*? @q1 Adam: Reword? */",
        );
    let mut world = world(&main);
    world.set_export_comments(true);
    let exam = parts(&world, "exam");
    let xml = part(&exam, "word/comments.xml").expect("a comments part");
    assert!(xml.contains("Reword?"), "{xml}");
}

#[test]
fn a_comment_in_a_display_formula_reaches_word() {
    let main = PLAIN.replace(
        "Find its speed",
        "Use\n\n$ /*{v = u + a t}? Adam: Why not suvat? */ $\n\nFind its speed",
    );
    let mut world = world(&main);
    world.set_export_comments(true);
    let exam = parts(&world, "exam");
    let xml = part(&exam, "word/comments.xml").expect("a comments part");
    assert!(xml.contains("Why not suvat?"), "{xml}");
    let document = part(&exam, "word/document.xml").unwrap();
    let start = document.find("<w:commentRangeStart w:id=\"0\"/>").unwrap();
    let end = document.find("<w:commentRangeEnd w:id=\"0\"/>").unwrap();
    assert!(document[start..end].contains("<m:oMathPara"), "{document}");

    // Numbered, it is still Word's numbered display.
    let main = format!("{main}\n$ /*{{s = u t}}? Adam: And this? */ $ <eq:s>\n");
    let style = format!("{STYLE}math {{ numbering: \"(1)\"; }}\n");
    let mut store = MemoryStore::from_files([
        ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
        ("paper.fsty".to_owned(), style.into_bytes()),
        ("main.fol".to_owned(), main.into_bytes()),
    ]);
    let mut world = folio::store::world(&mut store, World::builder()).unwrap();
    world.set_export_comments(true);
    let exam = parts(&world, "exam");
    let xml = part(&exam, "word/comments.xml").expect("a comments part");
    assert!(xml.contains("And this?"), "{xml}");
    let document = part(&exam, "word/document.xml").unwrap();
    assert!(document.contains("SEQ"), "{document}");
}

#[test]
fn a_passage_in_a_formula_reaches_word() {
    let main = PLAIN.replace(
        "Find its speed",
        "Use $/*{v = u + a t}? Adam: Why not suvat? */$. Find its speed",
    );
    let mut world = world(&main);
    world.set_export_comments(true);
    let exam = parts(&world, "exam");
    let xml = part(&exam, "word/comments.xml").expect("a comments part");
    assert!(xml.contains("Why not suvat?"), "{xml}");
}

#[test]
fn comments_added_through_the_editor_reach_word() {
    let mut world = world(PLAIN);
    world.set_export_comments(true);
    let source = world.source("main.fol").unwrap();
    let at = PLAIN.find("dropped").unwrap();
    let edits = comments::edits(
        &source,
        Change::Add {
            range: at..at + 7,
            note: Note {
                author: "Adam".into(),
                date: Some("2026-12-19".into()),
                text: "From what height?".into(),
            },
        },
    )
    .unwrap();
    let mut editor = folio::edit::Editor::new();
    editor.open(&world, "main.fol").unwrap();
    editor
        .transact(&mut world, "main.fol", "Add comment", None, |t| {
            for edit in &edits {
                t.edit_source(edit.range.clone(), &edit.text)?;
            }
            Ok(())
        })
        .unwrap();
    let listed = comments::comments(&world.source("main.fol").unwrap());
    assert_eq!(listed[0].quote, "dropped");
    let markscheme = parts(&world, "markscheme");
    let xml = part(&markscheme, "word/comments.xml").unwrap();
    assert!(xml.contains("w:date=\"2026-12-19T00:00:00\""), "{xml}");
    let document = part(&markscheme, "word/document.xml").unwrap();
    let start = document.find("<w:commentRangeStart w:id=\"0\"/>").unwrap();
    let end = document.find("<w:commentRangeEnd w:id=\"0\"/>").unwrap();
    assert!(document[start..end].contains(">dropped<"));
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
    let with = parts(&commented(), "markscheme");
    let without = parts(&world(PLAIN), "markscheme");
    let document = |p: &[(String, String)]| text_of(part(p, "word/document.xml").unwrap());
    assert_eq!(document(&with), document(&without));
}

#[test]
fn a_range_does_not_reach_from_the_body_into_a_footnote() {
    let main = "/*{Energy#footnote[In joules, as the unit says.] is}? Adam 2026-12-19Tx: Which energy? */ conserved.\n";
    let mut world = world(main);
    world.set_export_comments(true);
    let exam = parts(&world, "exam");
    let document = part(&exam, "word/document.xml").unwrap();
    assert_eq!(document.matches("<w:commentRangeStart ").count(), 1);
    assert_eq!(document.matches("<w:commentRangeEnd ").count(), 1);
    let notes = part(&exam, "word/footnotes.xml").unwrap();
    assert!(!notes.contains("w:commentRange"), "{notes}");
    let xml = part(&exam, "word/comments.xml").unwrap();
    assert!(!xml.contains("w:date"), "{xml}");
    assert!(xml.contains("w:author=\"Adam\""), "{xml}");
}

/// A block comment whose text starts with `{` reads as a remark's passage
/// since remarks (#1540): a warning at its `/*{` with the fix that makes it
/// a block comment again, which leaves the source without the warning.
#[test]
fn a_block_comment_starting_with_a_brace_is_warned_of_with_a_fix() {
    let main = "= Question one\n\nA ball /*{ \"draft\": true }*/ is dropped from rest.\n";
    let w = world(main);
    let exam = Name::new("exam").unwrap();
    let checked = folio::check(&w, Target::Pdf, Some(&exam)).unwrap();
    let warning = checked
        .diagnostics
        .iter()
        .find(|d| d.code.as_deref() == Some("unclosed-passage"))
        .expect("the `/*{` is warned of");
    let at = folio::diag::locate(&w.snapshot(), warning.span).unwrap();
    assert_eq!(&main[at.bytes.clone()], "/*{");
    let fix = warning.fixes.first().expect("a fix");
    assert_eq!(fix.title, "Make it a block comment: `/* {`");
    let edit = &fix.edits[0];
    let place = folio::diag::locate(&w.snapshot(), edit.span).unwrap();
    let mut fixed = main.to_owned();
    fixed.replace_range(place.bytes.clone(), &edit.replacement);
    assert_eq!(fixed, main.replace("/*{", "/* {"));

    let checked = folio::check(&world(&fixed), Target::Pdf, Some(&exam)).unwrap();
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);

    // A passage that a remark ends is no warning.
    let remark = "A ball /*{is dropped}? Kim: from where? */ from rest.\n";
    let checked = folio::check(&world(remark), Target::Pdf, Some(&exam)).unwrap();
    assert!(
        checked
            .diagnostics
            .iter()
            .all(|d| d.code.as_deref() != Some("unclosed-passage"))
    );
}

/// No fix where the next `*/` is another remark's, or where another
/// `/*{` stands before it: a block comment there would not close.
#[test]
fn no_fix_where_the_comment_it_makes_would_not_close() {
    let exam = Name::new("exam").unwrap();
    for main in [
        "A ball /*{ is dropped\n\nLater /*? Kim: why? */ text.\n",
        "a /*{ x /*{ y */ z\n",
        "$x /*{ y$ and z */ more\n",
        "#box[a /*{ b] c */\n",
    ] {
        let w = world(main);
        let checked = folio::check(&w, Target::Pdf, Some(&exam)).unwrap();
        let warnings: Vec<_> = checked
            .diagnostics
            .iter()
            .filter(|d| d.code.as_deref() == Some("unclosed-passage"))
            .collect();
        assert!(!warnings.is_empty(), "{main:?} is warned of");
        // The first `/*{`: the `*/` after it is another's.
        let at = main.find("/*{").unwrap();
        let first = warnings
            .iter()
            .find(|d| {
                folio::diag::locate(&w.snapshot(), d.span)
                    .unwrap()
                    .bytes
                    .start
                    == at
            })
            .unwrap();
        assert!(first.fixes.is_empty(), "{main:?}: no fix");
    }
}

#[test]
fn a_passage_start_at_the_end_of_the_text_is_warned_of() {
    let exam = Name::new("exam").unwrap();
    let w = world("A ball is dropped /*{");
    let checked = folio::check(&w, Target::Pdf, Some(&exam)).unwrap();
    let warning = checked
        .diagnostics
        .iter()
        .find(|d| d.code.as_deref() == Some("unclosed-passage"))
        .expect("warned of");
    assert!(warning.fixes.is_empty());
}

#[test]
fn a_block_comment_left_open_in_code_is_not_a_passage() {
    let exam = Name::new("exam").unwrap();
    let w = world("Text #{ 1 /*{");
    let checked = folio::check(&w, Target::Pdf, Some(&exam)).unwrap();
    assert!(
        checked
            .diagnostics
            .iter()
            .all(|d| d.code.as_deref() != Some("unclosed-passage")),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn a_passage_start_after_an_embedded_expression_is_warned_of() {
    let exam = Name::new("exam").unwrap();
    for main in [
        "Text #x /*{ a\n",
        "The #emph[mass] /*{ is measured\n",
        "#f(x)\n\n/*{ a\n",
    ] {
        let w = world(&format!("#let x = 1\n#let f(y) = y\n{main}"));
        let checked = folio::check(&w, Target::Pdf, Some(&exam)).unwrap();
        assert!(
            checked
                .diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some("unclosed-passage")),
            "{main:?}: {:?}",
            checked.diagnostics
        );
    }
}
