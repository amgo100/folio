//! Anchors of notes and floats in lines (SPEC §7.2, D-1833-1): one that
//! draws nothing takes no part in line breaking or in the spaces of its
//! paragraph, and stays on the line of the word before it, as a footnote's
//! marker does.

use folio::typing::{Slow, Typist};
use folio::{Fragment, FragmentItem, Target, World};

const SHEET: &str = "page { page-size: (105mm, 400mm); margin-top: 10mm; margin-inner: 10mm; \
                     margin-outer: 45mm; margin-column: outer, width 30mm, gap 5mm; }\n\
                     doc { font: \"New Computer Modern\"; font-size: 10pt; justify: true; \
                     hyphenate: true; }\n\
                     sidenote { note-max-raise: 0pt; }\n\
                     figure { placement: float; float-placement: bottom; }\n";

fn world(lang: &str, sheet: &str, text: &str) -> World {
    let mut world = World::new(&format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"main.fsty\"]\n"
    ))
    .unwrap();
    world
        .set_source("main.fsty", &format!("{SHEET}{sheet}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The glyphs of the first page, each with what it shows, its place and
/// its baseline.
fn glyphs(world: &World) -> Vec<(String, f64, f64)> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    glyphs_of(&pages.pages[0].fragment)
}

fn glyphs_of(page: &Fragment) -> Vec<(String, f64, f64)> {
    fn walk(fragment: &Fragment, x: f64, y: f64, out: &mut Vec<(String, f64, f64)>) {
        for (pos, item) in &fragment.items {
            let (x, y) = (x + pos.x.to_pt(), y + pos.y.to_pt());
            match item {
                FragmentItem::Group(group) => walk(group, x, y, out),
                FragmentItem::Text(run) => {
                    let mut pen = x;
                    for g in &run.glyphs {
                        let shown = &run.text[g.range.start as usize..g.range.end as usize];
                        out.push((shown.to_owned(), pen, y));
                        pen += g.x_advance.at(run.size).to_pt();
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(page, 0.0, 0.0, &mut out);
    out
}

/// The glyphs of the body: those left of the margin column, but for the
/// figures' `F`.
fn body(world: &World) -> Vec<(String, f64, f64)> {
    let right = folio::Abs::mm(62.0).to_pt();
    let mut out = glyphs(world);
    out.retain(|(shown, x, _)| *x < right && shown != "F");
    out
}

#[track_caller]
fn same(a: &[(String, f64, f64)], b: &[(String, f64, f64)]) {
    let text = |glyphs: &[(String, f64, f64)]| -> String {
        glyphs.iter().map(|(shown, ..)| shown.as_str()).collect()
    };
    assert_eq!(text(a), text(b));
    for (a, b) in a.iter().zip(b) {
        assert!(
            (a.1 - b.1).abs() < 1e-3 && (a.2 - b.2).abs() < 1e-3,
            "{a:?} {b:?}"
        );
    }
}

const ENGLISH: &str = "A long paragraph about acceleration, energy and momentum: the force on a \
                       charged particle, its displacement in time and the well-known wave of a \
                       (slowly) moving field. It ends here.";
const HEBREW: &str = "שלום עולם זה טקסט ארוך על אנרגיה wave energy ותנע של חלקיק טעון בשדה 25 \
                      מטר, והוא נגמר כאן אחרי כמה שורות.";

/// Wherever anchors are written, straight after a word, after the space or
/// between two, the text is set as it is without them.
#[test]
fn text_is_set_as_without_its_anchors() {
    let anchor = |i: usize| match i % 2 {
        0 => format!("#sidenote[{}]", i / 2),
        _ => "#figure[#text-figure][]".to_owned(),
    };
    for (lang, text) in [("en", ENGLISH), ("he", HEBREW)] {
        for sheet in ["", "paragraph { justify: false; align: end; }\n"] {
            let head = "#let text-figure = [F]\n\n";
            let plain = body(&world(lang, sheet, &format!("{head}{text}\n")));
            assert!(plain.last().unwrap().2 - plain[0].2 > 30.0, "several lines");
            for (before, after) in [("", " "), (" ", ""), (" ", " ")] {
                for from in 0..3 {
                    let mut out = String::from(head);
                    for (i, word) in text.split(' ').enumerate() {
                        // A bracket after an anchor would be its call's.
                        if i > 0 && i % 3 == from && !word.starts_with('(') {
                            out.push_str(&format!("{before}{}{after}", anchor(i)));
                        } else if i > 0 {
                            out.push(' ');
                        }
                        out.push_str(word);
                    }
                    out.push_str("#sidenote[z]\n");
                    same(&body(&world(lang, sheet, &out)), &plain);
                }
            }
        }
    }
}

/// A note stands level with the line of the word it is written after, at
/// every place in a paragraph.
#[test]
fn a_note_stands_level_with_the_word_before_it() {
    let words: Vec<&str> = ENGLISH.split(' ').collect();
    for at in 0..words.len() {
        let (before, after) = words.split_at(at + 1);
        let text = format!("{}#sidenote[§] {}\n", before.join(" "), after.join(" "));
        let glyphs = glyphs(&world("en", "", &text));
        let note = glyphs.iter().find(|g| g.0 == "§").unwrap();
        // The word's last letter, counted in the letters of the text.
        let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).count();
        let nth = letters(&before.join(" ")) - 1;
        let mut shown = 0;
        let last = glyphs
            .iter()
            .filter(|g| g.0 != "§")
            .find(|g| {
                shown += letters(&g.0);
                shown > nth
            })
            .unwrap();
        assert!((note.2 - last.2).abs() < 0.01, "{text}: {note:?} {last:?}");
    }
}

/// The spaces around anchors at the start of a paragraph or a list item,
/// beside a forced break and beside a horizontal space.
#[test]
fn spaces_around_anchors_are_those_without_them() {
    let sheet = "";
    for (with, without) in [
        ("#sidenote[1] Start here.", "Start here."),
        ("- #sidenote[1] An item.", "- An item."),
        ("One #sidenote[1] \\ two.", "One \\ two."),
        ("One \\ #sidenote[1] two.", "One \\ two."),
        ("One #sidenote[1] #h(20pt) two.", "One #h(20pt) two."),
        ("One #h(20pt) #sidenote[1] two.", "One #h(20pt) two."),
        ("One #sidenote[1] #sidenote[2] two.", "One two."),
        (
            "Say \"one#sidenote[1]\" and \"two\".",
            "Say \"one\" and \"two\".",
        ),
    ] {
        let with = world("en", sheet, &format!("{with}\n"));
        let without = world("en", sheet, &format!("{without}\n"));
        same(&body(&with), &body(&without));
    }
}

/// A run-in element that holds only an anchor leaves the separator of the
/// one before it as it is.
#[test]
fn a_run_in_element_of_an_anchor_alone() {
    let sheet = "heading { display: run-in; run-in-separator: \". \"; font-size: 10pt; }\n";
    let text = |second: &str| format!("= One\n\n{second}Text after.\n");
    let plain = world("en", sheet, &text(""));
    let anchored = world("en", sheet, &text("#heading(level: 1)[#sidenote[1]]\n\n"));
    let shown = |world: &World| -> String { body(world).into_iter().map(|g| g.0).collect() };
    assert!(
        shown(&anchored).starts_with("One. "),
        "{}",
        shown(&anchored)
    );
    assert!(shown(&plain).starts_with("One. "));
    folio::compile(&anchored, Target::Docx, None).unwrap();
}

/// A space that an element some steps leave out ends with is not the space
/// after it.
#[test]
fn a_step_that_leaves_text_out_keeps_the_space_after_it() {
    let text = "#slide[\n  The wave#only(\"2\")[ slowly ]#pause moves.\n]\n";
    let compiled = folio::compile(&world("en", "", text), Target::Pptx, None).unwrap();
    let output = compiled.output.expect("a file");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(output.to_vec())).unwrap();
    let mut slides = String::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        if file.name().unwrap().starts_with("ppt/slides/slide") {
            std::io::Read::read_to_string(&mut file, &mut slides).unwrap();
        }
    }
    assert!(slides.contains("> moves"), "{slides}");
}

/// The box of an inline element ends with its text, not with an anchor
/// after it.
#[test]
fn an_anchor_at_the_end_of_a_box_is_outside_it() {
    let sheet = "strong { background: #ddd; padding: 2pt; }\n";
    for n in 0..40 {
        let filler = "x".repeat(n);
        let text =
            |anchor: &str| format!("{filler} some words of *text in a box{anchor}* and on.\n");
        let plain = world("en", sheet, &text(""));
        let anchored = world("en", sheet, &text("#sidenote[1]"));
        same(&body(&anchored), &body(&plain));
    }
}

/// A table's column is as wide as without the anchor in its cell.
#[test]
fn a_column_is_as_wide_as_without_an_anchor() {
    let sheet = "grid { column-tracks: auto auto; }\nparagraph { justify: false; }\n";
    let text = |anchor: &str| {
        format!("#grid[\n  #cell[electro\u{ad}{anchor}magnetic]\n  #cell[{ENGLISH}]\n]\n")
    };
    let plain = body(&world("en", sheet, &text("")));
    let anchored = body(&world("en", sheet, &text("#figure[F][]")));
    same(&anchored, &plain);
}

/// A line does not start with a footnote's marker, whatever it follows.
#[test]
fn a_marker_stays_with_the_word_before_it() {
    for n in 1..60 {
        let text = format!("{} Really!#footnote[Note.] And on.\n", "i ".repeat(n));
        let glyphs = glyphs(&world("en", "footnote { numbering: \"*\"; }\n", &text));
        let mark = glyphs.iter().position(|g| g.0 == "!").unwrap();
        let next = &glyphs[mark + 1];
        assert!(next.1 > glyphs[mark].1, "{n}: {:?} {next:?}", glyphs[mark]);
    }
}

/// Word's text has the spaces the page has.
#[test]
fn word_has_one_space_around_an_anchor() {
    let text = "A line #sidenote[Note.] and on.\n\n#sidenote[Note.] Start.\n";
    let compiled = folio::compile(&world("en", "", text), Target::Docx, None).unwrap();
    let output = compiled.output.expect("a file");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(output.to_vec())).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut xml)
        .unwrap();
    assert!(xml.contains("and on"), "{xml}");
    assert!(!xml.contains("> and on"), "{xml}");
    assert!(!xml.contains("> Start"), "{xml}");
}

/// A clock that never moves, so that total fit always finishes.
struct Stopped;

impl folio::layout::Clock for Stopped {
    fn now(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}

/// Typing beside an anchor sets the page the full compile sets, and a
/// space typed beside one, which may join another, is left to it.
#[test]
fn typing_beside_an_anchor() {
    let mut world = world("en", "", &ENGLISH.replace("wave", "wave#sidenote[1]"));
    let mut typist = Typist::new(Target::Pdf, None);
    assert!(typist.settle(&world).unwrap());
    let end = |world: &World| {
        let source = world.source("main.fol").unwrap();
        source.text().find("#sidenote").unwrap()
    };
    for typed in ["s", "x", "y"] {
        let at = end(&world);
        let typed = typist
            .edit(&mut world, "main.fol", at..at, typed, &Stopped)
            .unwrap()
            .expect("the fast path");
        same(&glyphs_of(&typed.fragment), &glyphs(&world));
        assert!(typist.settle(&world).unwrap());
    }
    let at = end(&world);
    let slow = typist
        .edit(&mut world, "main.fol", at..at, " ", &Stopped)
        .unwrap();
    let _: Slow = slow.unwrap_err();
}

/// Nor is a space beside a pause for the fast path, which cannot know the
/// other.
#[test]
fn deleting_a_space_beside_a_pause() {
    let text = "#slide[\n  Alpha beta #pause gamma.\n]\n";
    let mut world = world("en", "doc { animation: flatten; }\n", text);
    let mut typist = Typist::new(Target::Pdf, None);
    assert!(typist.settle(&world).unwrap());
    let at = text.find(" #pause").unwrap();
    let edited = typist
        .edit(&mut world, "main.fol", at..at + 1, "", &Stopped)
        .unwrap();
    let _: Slow = edited.unwrap_err();
}
