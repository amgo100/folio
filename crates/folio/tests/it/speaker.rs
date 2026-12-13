//! Speaker notes (SPEC §10.1, §11.3, D-1014-4): `#speaker[..]` in a
//! `#slide` holds the slide's speaker notes, which reach a PowerPoint
//! file's notes pages and nothing else: no slide's pages or placeholders,
//! and no handout, where the leak check reports any that a stylesheet
//! shows. The corpus project `tests/corpus/speaker` is the fixture.

use std::io::{Cursor, Read};

use folio::leaks::{LEAK, LEAK_TEXT};
use folio::{Fragment, FragmentItem, Name, Target, World, diag};

const MANIFEST: &str = include_str!("../../../../tests/corpus/speaker/folio.toml");
const LESSON: &str = include_str!("../../../../tests/corpus/speaker/styles/lesson.fsty");
const HANDOUT: &str = include_str!("../../../../tests/corpus/speaker/styles/handout.fsty");
const MAIN: &str = include_str!("../../../../tests/corpus/speaker/main.fol");

/// A word of each `#speaker` of the fixture that nothing else says.
const SPOKEN: [&str; 3] = ["bung", "Remind", "squared"];

/// The fixture, its handout's stylesheet followed by `handout`.
fn corpus(handout: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/lesson.fsty", LESSON).unwrap();
    world
        .set_source("styles/handout.fsty", &format!("{HANDOUT}{handout}"))
        .unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world
}

fn name(variant: &str) -> Name {
    Name::new(variant).unwrap()
}

/// The parts of a PPTX file, by name.
fn parts(bytes: &[u8]) -> Vec<(String, String)> {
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

fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1
}

/// The text of the glyph runs on a build's pages.
fn page_text(world: &World, variant: &str) -> String {
    fn walk(fragment: &Fragment, out: &mut String) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => {
                    out.push_str(&run.text);
                    out.push(' ');
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .expect("the build lays out its pages");
    let mut text = String::new();
    for page in &pages.pages {
        walk(&page.fragment, &mut text);
    }
    text
}

#[test]
fn speaker_notes_reach_the_notes_pages_and_nothing_else() {
    let world = corpus("");
    let compiled = folio::compile(&world, Target::Pptx, Some(&name("slides"))).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let parts = parts(&compiled.output.expect("a PPTX build writes a file"));
    // Each slide's notes page has its speaker notes, a paragraph for each
    // of their blocks, joined with what `slide-role: notes` maps there, in
    // the order they are written.
    let notes = part(&parts, "ppt/notesSlides/notesSlide1.xml");
    assert!(
        notes.contains(
            "<a:t>Swing the bung on its string first, and ask the class which way it flies \
             off when the string is let go.</a:t>"
        ),
        "{notes}"
    );
    assert!(
        notes.contains(
            "<a:t>Expect some to say outwards; the video in the next slide settles it.</a:t>"
        ),
        "{notes}"
    );
    let notes = part(&parts, "ppt/notesSlides/notesSlide2.xml");
    let footnote = notes.find("Derived in the second lesson.").expect(notes);
    let speaker = notes
        .find("Remind them that centripetal force is not a new kind of force.")
        .expect(notes);
    assert!(footnote < speaker, "{notes}");
    assert!(
        part(&parts, "ppt/notesSlides/notesSlide3.xml").contains("4.5 metres per second squared"),
        "{parts:?}"
    );
    // No slide shows them.
    for (name, text) in &parts {
        if name.starts_with("ppt/slides/") {
            for spoken in SPOKEN {
                assert!(!text.contains(spoken), "{name}: {text}");
            }
        }
    }
    // Nor do the PDF slides' pages, nor the handout's.
    for variant in ["slides", "handout"] {
        let text = page_text(&world, variant);
        assert!(text.contains("Centripetal"), "{variant}: {text}");
        for spoken in SPOKEN {
            assert!(!text.contains(spoken), "{variant}: {text}");
        }
    }
    // Nor does a Word document of the slides, made from the tree that
    // Sequence leaves them out of.
    let docx = folio::compile(&world, Target::Docx, Some(&name("slides"))).unwrap();
    let docx = self::parts(&docx.output.expect("a DOCX build writes a file"));
    let body = part(&docx, "word/document.xml");
    assert!(body.contains("Centripetal"), "{body}");
    for spoken in SPOKEN {
        assert!(!body.contains(spoken), "{body}");
    }
    // And no build leaks.
    for (target, variant) in [
        (Target::Pdf, "slides"),
        (Target::Pptx, "slides"),
        (Target::Pdf, "handout"),
    ] {
        let found = folio::check_leaks(&world, target, Some(&name(variant)), None).unwrap();
        assert!(found.is_empty(), "{variant} {target:?}: {found:?}");
    }
}

#[test]
fn a_handout_that_shows_speaker_notes_leaks() {
    // A stylesheet that shows speaker notes in the handout: they are
    // hidden content there all the same (D-1014-4).
    let world = corpus("speaker { display: block; }\n");
    let text = page_text(&world, "handout");
    assert!(text.contains(SPOKEN[0]), "{text}");
    let found = folio::check_leaks(&world, Target::Pdf, Some(&name("handout")), None).unwrap();
    let codes: Vec<&str> = found.iter().filter_map(|d| d.code.as_deref()).collect();
    assert!(codes.contains(&LEAK), "{found:?}");
    assert!(codes.contains(&LEAK_TEXT), "{found:?}");
    assert!(
        found
            .iter()
            .any(|d| d.message.contains("variant `handout` does not show")),
        "{found:?}"
    );
    // The slides show them on no page either way, and do not leak.
    let found = folio::check_leaks(&world, Target::Pdf, Some(&name("slides")), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_handout_that_keeps_the_space_of_speaker_notes_does_not_leak() {
    // Any display mode but `block` and `inline` leaves them out of a
    // handout, with nothing drawn for them.
    for display in ["hidden", "answer-space", "placeholder(\"Notes\")"] {
        let world = corpus(&format!("speaker {{ display: {display}; }}\n"));
        let found = folio::check_leaks(&world, Target::Pdf, Some(&name("handout")), None).unwrap();
        assert!(found.is_empty(), "{display}: {found:?}");
    }
}

#[test]
fn speaker_notes_are_notes_whatever_their_slide_role() {
    let world = corpus("");
    let mut world = world;
    world
        .set_source(
            "styles/lesson.fsty",
            &format!("{LESSON}speaker {{ slide-role: auto; }}\n"),
        )
        .unwrap();
    let text = page_text(&world, "slides");
    for spoken in SPOKEN {
        assert!(!text.contains(spoken), "{text}");
    }
}

#[test]
fn speaker_notes_outside_a_slide_are_an_error() {
    let mut world = corpus("");
    world
        .set_source(
            "main.fol",
            &format!("{MAIN}\n#speaker[Not on any slide.]\n\n#slide[#speaker[On a slide.]]\n"),
        )
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("slides"))).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("`#speaker` belongs in a `#slide`"))
        .collect();
    assert_eq!(errors.len(), 1, "{:?}", compiled.diagnostics);
    let at = diag::resolve_in_file(&world, errors[0])
        .location
        .expect("the error has a place");
    assert_eq!(at.path, "main.fol");
    assert!(
        MAIN.len() < at.bytes.start,
        "{at:?} is not at the speaker notes outside the slides"
    );
}

#[test]
fn each_block_of_speaker_notes_is_a_paragraph() {
    let mut world = corpus("");
    world
        .set_source(
            "main.fol",
            "#slide[\n  == Forces\n\n  Text.\n\n  #speaker[\n    Ask two questions:\n\n    \
             - What pulls the apple down?\n    - What holds the Moon up?\n\n    \
             / Weight: the pull of the Earth.\n  ]\n]\n",
        )
        .unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&name("slides"))).unwrap();
    let parts = parts(&compiled.output.expect("a PPTX build writes a file"));
    let notes = part(&parts, "ppt/notesSlides/notesSlide1.xml");
    // A paragraph, each list item, and a term and its description.
    for text in [
        "<a:t>Ask two questions:</a:t>",
        "<a:t>What pulls the apple down?</a:t>",
        "<a:t>What holds the Moon up?</a:t>",
        "<a:t>Weight</a:t>",
        "<a:t>the pull of the Earth.</a:t>",
    ] {
        assert!(notes.contains(text), "{text}: {notes}");
    }
}
