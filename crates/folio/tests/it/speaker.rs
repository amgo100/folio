//! Speaker notes (SPEC §10.1, §11.3, D-1014-4): `#speaker[..]` in a
//! `#slide` holds the slide's speaker notes, which reach a PowerPoint
//! file's notes pages and nothing else: no slide's pages or placeholders,
//! and no handout, whose slides are pictures of their slide pages. The
//! corpus project `tests/corpus/speaker` is the fixture.

use folio::{Fragment, FragmentItem, Target, World, diag};

use super::support::{self, name, part};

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

/// The parts of a PPTX file, by name.
fn parts(bytes: &[u8]) -> Vec<(String, String)> {
    support::parts(bytes)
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
fn a_handout_shows_no_speaker_notes_even_where_a_stylesheet_shows_them() {
    // A handout shows each slide as a picture of its slide page, where
    // speaker notes never stand (SPEC §10.4), so a stylesheet that shows
    // them shows nothing more, and nothing leaks (D-1014-4).
    let world = corpus("speaker { display: block; }\n");
    let text = page_text(&world, "handout");
    assert!(text.contains("Centripetal"), "{text}");
    for spoken in SPOKEN {
        assert!(!text.contains(spoken), "{text}");
    }
    let found = folio::check_leaks(&world, Target::Pdf, Some(&name("handout")), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
    // The slides show them on no page either way, and do not leak.
    let found = folio::check_leaks(&world, Target::Pdf, Some(&name("slides")), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_handout_that_keeps_the_space_of_speaker_notes_does_not_leak() {
    // Any display mode but `block` and `inline` leaves them out of a
    // handout, with nothing drawn for them.
    for display in ["hidden", "space", "placeholder(\"Notes\")"] {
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

/// A deck of one variant with `look` in its stylesheet and `text` as its
/// content, whose PowerPoint file is written in mode `office`.
fn deck(office: &str, look: &str, text: &str) -> World {
    let mut world = World::new(&format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"look.fsty\"]\n\n\
         [variants.slides]\ntargets = [\"pdf\", \"pptx\"]\n\n\
         [output]\noffice = \"{office}\"\n"
    ))
    .unwrap();
    world.set_source("look.fsty", look).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

const STAGED: &str = "#slide[\n  == Falling balls\n\n  Which lands first?\n\n  \
    #uncover(\"2-\")[Together.]\n\n  \
    #speaker[In the drawer.]\n\n  #speaker(\"1\")[Take a vote.]\n\n  \
    #speaker(\"2\")[Ask why.]\n\n  #speaker(\"3\")[Drop them.]\n\n  \
    #speaker(\"4-\")[Sum up.\n\n  Move on.]\n]\n";

/// The paragraphs of each notes page of the PowerPoint file, in order.
fn notes_pages(world: &World) -> Vec<Vec<String>> {
    let compiled = folio::compile(world, Target::Pptx, Some(&name("slides"))).unwrap();
    assert!(
        compiled.diagnostics.iter().all(|d| !d.is_error()),
        "{:?}",
        compiled.diagnostics
    );
    let parts = parts(&compiled.output.expect("a PPTX build writes a file"));
    (1..)
        .map_while(|n| {
            let page = format!("ppt/notesSlides/notesSlide{n}.xml");
            let (_, text) = parts.iter().find(|(name, _)| *name == page)?;
            let paragraphs = text.split("<a:p>").skip(1).map(|paragraph| {
                let runs = paragraph.split("<a:t>").skip(1);
                runs.filter_map(|run| run.split("</a:t>").next()).collect()
            });
            Some(paragraphs.filter(|p: &String| !p.is_empty()).collect())
        })
        .collect()
}

#[test]
fn notes_of_some_steps_add_the_steps_they_name() {
    let world = deck("editable", "", STAGED);
    // The PDF slides have a page for each, though two of them look alike.
    let manifest = folio::deck_manifest(&world, Target::Pdf, Some(&name("slides")))
        .unwrap()
        .unwrap();
    let labels: Vec<&str> = manifest.pages.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["1a", "1b", "1c", "1d"]);
    let outline = folio::live::outline(&world, Some(&name("slides")))
        .unwrap()
        .unwrap();
    let slide = &outline.slides[0];
    assert_eq!(
        slide.notes,
        [
            "In the drawer.",
            "Take a vote.",
            "Ask why.",
            "Drop them.",
            "Sum up.",
            "Move on."
        ]
    );
    assert_eq!(manifest.slides[0].notes, slide.staged_notes);
    let steps: Vec<_> = (slide.staged_notes.iter())
        .map(|note| (note.steps.clone(), note.paragraphs.len()))
        .collect();
    assert_eq!(
        steps,
        [
            (None, 1),
            (Some(vec![(1, Some(1))]), 1),
            (Some(vec![(2, Some(2))]), 1),
            (Some(vec![(3, Some(3))]), 1),
            (Some(vec![(4, None)]), 2),
        ]
    );
}

#[test]
fn a_plus_moves_the_notes_on_by_a_step() {
    let text = "#slide[\n  == A\n\n  #speaker(\"+\")[One.]\n\n  #speaker(\"+\")[Two.]\n\n  \
                #uncover(\"+-\")[Seen.]\n\n  #speaker(steps: \".\")[Three.]\n]\n";
    let outline = folio::live::outline(&deck("editable", "", text), Some(&name("slides")))
        .unwrap()
        .unwrap();
    let steps: Vec<_> = (outline.slides[0].staged_notes.iter())
        .map(|note| note.steps.clone().unwrap())
        .collect();
    assert_eq!(steps, [[(1, Some(1))], [(2, Some(2))], [(3, Some(3))]]);
}

#[test]
fn steps_that_cannot_be_read_are_an_error_at_the_notes() {
    let world = deck(
        "editable",
        "",
        "#slide[\n  == A\n\n  #speaker(\"two\")[One.]\n]\n",
    );
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("slides"))).unwrap();
    assert!(
        (compiled.diagnostics.iter())
            .any(|d| d.is_error() && d.message.contains("not a step specification")),
        "{:?}",
        compiled.diagnostics
    );
}

/// The two modes of a PowerPoint file.
const MODES: [&str; 2] = ["editable", "match-pdf"];

#[test]
fn powerpoint_has_a_slide_for_a_step_that_only_changes_the_notes() {
    for office in MODES {
        assert_eq!(
            notes_pages(&deck(office, "", STAGED)),
            [
                vec!["In the drawer.", "Step 1: Take a vote.", "Step 2: Ask why."],
                vec!["In the drawer.", "Drop them."],
                vec!["In the drawer.", "Sum up.", "Move on."],
            ],
            "{office}"
        );
    }
}

#[test]
fn a_long_slide_keeps_the_notes_of_every_step() {
    let filler = "A line of text that fills the slide.\n\n  ".repeat(40);
    let text = format!(
        "#slide[\n  == Long\n\n  {filler}\n\n  #speaker(\"1\")[One.]\n\n  \
         #speaker(\"2\")[Two.]\n\n  #speaker(\"3\")[Three.]\n]\n"
    );
    for office in MODES {
        let pages = notes_pages(&deck(office, "slide { slide-overflow: split; }", &text));
        for note in ["One.", "Two.", "Three."] {
            assert!(
                pages.iter().any(|page| page.len() == 1 && page[0] == note),
                "{office}: {pages:?}"
            );
        }
    }
}

#[test]
fn a_step_that_only_changes_the_notes_moves_nothing_in_powerpoint() {
    // The picture of step 3 has its room from the start, with notes of
    // step 2 or without.
    let text = |notes: &str| {
        format!(
            "#slide[\n  == Balls\n\n  Which lands first?\n\n  {notes}\n\n  \
             #uncover(\"3-\")[\n    #draw(alt: \"A ball.\")[#shape(circle((0, 0), 2))]\n  ]\n\n  \
             After the drawing.\n]\n"
        )
    };
    for office in MODES {
        let slides = |notes: &str| {
            let world = deck(office, "", &text(notes));
            let compiled = folio::compile(&world, Target::Pptx, Some(&name("slides"))).unwrap();
            let parts = parts(&compiled.output.expect("a PPTX build writes a file"));
            let frames = |text: &String| {
                let frames = text.split("<a:off ").skip(1);
                let frames = frames.filter_map(|at| at.split("</a:xfrm>").next());
                frames.map(str::to_owned).collect::<Vec<_>>()
            };
            (1..)
                .map_while(|n| {
                    let slide = format!("ppt/slides/slide{n}.xml");
                    parts.iter().find(|(name, _)| *name == slide)
                })
                .map(|(_, text)| frames(text))
                .collect::<Vec<_>>()
        };
        let (with, without) = (slides("#speaker(\"2\")[Wait.]"), slides(""));
        // Without the notes, a deck that matches the PDF shows step 2 too.
        assert!(
            with.ends_with(&without),
            "{office}: {with:?} and {without:?}"
        );
        assert!(
            with[0].iter().all(|frame| with[1].contains(frame)),
            "{office}: {with:?}"
        );
    }
}

#[test]
fn a_handout_numbers_its_steps_with_those_of_the_notes() {
    // The handout shows the last step, which the notes' `+` makes step 2.
    let mut world = corpus("");
    world
        .set_source(
            "main.fol",
            "#slide[\n  == A\n\n  #only(\"1\")[Question]\n\n  #speaker(\"+\")[Vote.]\n\n  \
             #only(\"+-\")[Answer]\n\n  #uncover(\".-\")[Reason]\n]\n",
        )
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("handout"))).unwrap();
    assert!(
        compiled.diagnostics.iter().all(|d| !d.is_error()),
        "{:?}",
        compiled.diagnostics
    );
    let text = page_text(&world, "handout");
    assert!(text.contains("Answer"), "{text}");
    assert!(text.contains("Reason"), "{text}");
    assert!(!text.contains("Question"), "{text}");
    assert!(!text.contains("Vote"), "{text}");
    let found = folio::check_leaks(&world, Target::Pdf, Some(&name("handout")), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_text_where_the_steps_go_is_an_error() {
    for text in ["Ask why.", "3"] {
        let text = format!("#slide[\n  == A\n\n  #speaker(\"{text}\")\n]\n");
        let world = deck("editable", "", &text);
        let compiled = folio::compile(&world, Target::Pdf, Some(&name("slides"))).unwrap();
        let errors: Vec<_> = (compiled.diagnostics.iter())
            .filter(|d| d.is_error())
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("holds no notes"), "{errors:?}");
    }
}

#[test]
fn notes_keep_their_format() {
    use folio::live::NoteBlock;

    let text = "#slide[\n  == A\n\n  #speaker(\"1\")[\n    Say \"*bold* and _so\n    on_\" at\n    \
                #link(\"https://example.org\")[the site].\n\n    - Use $F = m a$.\n    - Two\n      \
                + Deep\n\n    $ E = m c^2 $\n\n    `x = 1`\n  ]\n]\n";
    let world = deck("editable", "", text);
    let outline = folio::live::outline(&world, Some(&name("slides")))
        .unwrap()
        .unwrap();
    let note = &outline.slides[0].staged_notes[0];
    assert_eq!(
        note.paragraphs,
        [
            "Say “bold and so on” at the site.",
            "Use F = m a.",
            "Two",
            "Deep",
            "E = m c^2",
            "x = 1"
        ]
    );
    let [
        NoteBlock::Paragraph { runs: first },
        NoteBlock::List { items },
        NoteBlock::Paragraph { runs: display },
        NoteBlock::Paragraph { runs: code },
    ] = &note.blocks[..]
    else {
        panic!("{:#?}", note.blocks);
    };
    let texts: Vec<(&str, bool, bool)> = (first.iter())
        .map(|run| (run.text.as_str(), run.strong, run.emph))
        .collect();
    assert_eq!(
        texts,
        [
            ("Say “", false, false),
            ("bold", true, false),
            (" and ", false, false),
            ("so on", false, true),
            ("” at ", false, false),
            ("the site", false, false),
            (".", false, false),
        ]
    );
    assert_eq!(first[5].link.as_deref(), Some("https://example.org"));
    let [NoteBlock::Paragraph { runs: used }] = &items[0].blocks[..] else {
        panic!("{items:#?}");
    };
    let math = used[1].math.as_ref().unwrap();
    assert_eq!(math.source.as_deref(), Some("$F = m a$"));
    assert!(!math.display);
    assert!(
        math.mathml.as_ref().unwrap().starts_with("<math"),
        "{math:?}"
    );
    assert!(
        matches!(
            &items[1].blocks[..],
            [NoteBlock::Paragraph { .. }, NoteBlock::List { items }] if items[0].number == Some(1)
        ),
        "{items:#?}"
    );
    let math = display[0].math.as_ref().unwrap();
    assert!(math.display);
    assert!(math.mathml.as_ref().unwrap().contains("<msup>"), "{math:?}");
    assert!(code[0].code);
    let source = note.source.as_ref().unwrap();
    assert_eq!(source.path, "main.fol");
    assert!(text[source.range.clone()].contains("speaker(\"1\")"));
}

#[test]
fn notes_set_vectors_and_numbers_as_the_deck_does() {
    let text = "#slide[\n  == A\n\n  #speaker[Use $arrow(F) = 1.5$ and $vec(F)$.]\n]\n";
    let mathml = |sheet: &str| {
        let world = deck("editable", sheet, text);
        let outline = folio::live::outline(&world, Some(&name("slides")))
            .unwrap()
            .unwrap();
        let note = &outline.slides[0].staged_notes[0];
        let runs = note.blocks.iter().flat_map(|block| block.runs());
        runs.filter_map(|run| run.math.clone()?.mathml)
            .collect::<String>()
    };
    let plain = mathml("");
    assert!(plain.contains("1.5"), "{plain}");
    let comma = mathml("math { decimal-marker: comma; }");
    assert!(comma.contains("1,5"), "{comma}");
    let arrows = mathml("math.vector { math-style: arrow; }");
    assert_ne!(plain, arrows);
}

#[test]
fn notes_number_the_items_of_their_lists_as_the_document_does() {
    use folio::live::NoteBlock;

    let text =
        "#slide[\n  == A\n\n  #speaker[\n    + One\n    + \n    5. Five\n    + Six\n  ]\n]\n";
    let outline = folio::live::outline(&deck("editable", "", text), Some(&name("slides")))
        .unwrap()
        .unwrap();
    let [NoteBlock::List { items }] = &outline.slides[0].staged_notes[0].blocks[..] else {
        panic!("{outline:#?}");
    };
    let numbers: Vec<_> = items.iter().map(|item| item.number).collect();
    assert_eq!(numbers, [Some(1), Some(5), Some(6)]);
}
