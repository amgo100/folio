//! Slides (SPEC §10.1, §11.3): `#slide` elements are a build's slides in
//! the Sequence stage, with deck sections and handout notes outside them
//! (D-1014-1, D-1014-3, D-1014-5), slide masters and layouts give their
//! pages, and `slide-role` and `slide-layout` are recorded on each slide.

use folio::{Abs, FragmentItem, Name, Pages, Slides, Target, World};

/// A world with a notes variant and a slides variant, whose overlay is
/// `slides`.
fn world(base: &str, slides: &str, text: &str) -> World {
    let manifest = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"pdf\"]\n\n\
                    [variants.slides]\ntargets = [\"pdf\"]\n\
                    styles = [\"styles/slides.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{base}"),
        )
        .unwrap();
    world.set_source("styles/slides.fsty", slides).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn variant(name: &str) -> Option<Name> {
    Some(Name::new(name).unwrap())
}

fn slides(world: &World, name: &str) -> Option<std::sync::Arc<Slides>> {
    folio::slides(world, Target::Pdf, variant(name).as_ref()).unwrap()
}

fn pages(world: &World, name: &str) -> Pages {
    folio::pages(world, Target::Pdf, variant(name).as_ref())
        .unwrap()
        .unwrap()
}

/// The messages of a build's diagnostics.
fn messages(world: &World, name: &str) -> Vec<String> {
    folio::compile(world, Target::Pdf, variant(name).as_ref())
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

/// The text of each page, its runs joined by spaces.
fn texts(pages: &Pages) -> Vec<String> {
    fn walk(fragment: &folio::Fragment, out: &mut Vec<String>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => out.push(run.text.to_string()),
                _ => {}
            }
        }
    }
    pages
        .pages
        .iter()
        .map(|page| {
            let mut out = Vec::new();
            walk(&page.fragment, &mut out);
            out.join(" ")
        })
        .collect()
}

/// The font size of the first run that shows `word`.
fn size_of(pages: &Pages, word: &str) -> Abs {
    fn walk(fragment: &folio::Fragment, word: &str) -> Option<Abs> {
        fragment.items.iter().find_map(|(_, item)| match item {
            FragmentItem::Group(group) => walk(group, word),
            FragmentItem::Text(run) if run.text.contains(word) => Some(run.size),
            _ => None,
        })
    }
    pages
        .pages
        .iter()
        .find_map(|page| walk(&page.fragment, word))
        .unwrap_or_else(|| panic!("no run shows {word:?}"))
}

/// The example of SPEC §11.3, with the element that is the document named
/// `doc`.
const EXAMPLE: &str = "slide-master \"School\" {\n\
                       \x20 slide-size: 16:9;\n\
                       \x20 title  { font-size: 32pt; }\n\
                       \x20 body   { font-size: 20pt; bullet-levels: 3; }\n\
                       }\n\
                       slide-layout \"Title and Content\" { title: area(5%, 5%, 90%, 15%); \
                       body: area(5%, 22%, 90%, 70%); }\n\
                       slide-layout \"Section Header\" { title: area(10%, 30%, 80%, 40%); }\n\
                       @variant slides {\n\
                       \x20 heading[level=1] { slide-layout: \"Section Header\"; }\n\
                       \x20 heading[level=2] { slide-role: title; }\n\
                       \x20 figure           { slide-role: picture; }\n\
                       \x20 sidenote         { slide-role: notes; }\n\
                       }\n";

const LECTURE: &str = "#slide[\n  = Kinematics\n\n  How things move.\n]\n\n\
                       = Motion\n\nAn introduction for the handout.\n\n\
                       #slide[\n  == Velocity\n\n  Velocity is the rate of change of \
                       displacement.#sidenote[Remind them of vectors.]\n]\n\n\
                       #slide[\n  == Acceleration\n\n  Acceleration is the rate of change of \
                       velocity.\n]\n\n\
                       Read chapter 2.\n\n\
                       #slide[\n  == Summary\n  Both are vectors.\n]\n\n\
                       Questions?\n";

#[test]
fn the_example_of_the_spec_makes_a_slide_of_each_slide_element() {
    let world = world("", EXAMPLE, LECTURE);
    let found = slides(&world, "slides").expect("the build is sequenced into slides");
    assert_eq!(found.master.as_deref(), Some("School"));
    assert_eq!(found.slides.len(), 5, "{found:#?}");
    assert!(found.slides.iter().all(|s| s.steps == 1));
    assert_eq!(
        found.slides[0].layout.as_deref(),
        Some("Section Header"),
        "the level-1 heading asks for its slide's layout"
    );
    assert!(found.slides[0].title.is_none());
    assert!(found.slides[2].title.is_some());
    assert_eq!(found.slides[2].notes.len(), 1, "the sidenote is a note");

    // The heading between slides starts a deck section, and the blocks
    // outside the slides are handout notes (D-1014-3, D-1014-5). Its
    // `slide-layout` makes the heading a section-header slide, titled by
    // it (#1016).
    assert_eq!(found.sections.len(), 1, "{found:#?}");
    let section = &found.sections[0];
    assert_eq!((section.level, section.first), (1, 1));
    assert_eq!(section.slide, Some(1));
    assert_eq!(found.slides[1].title, Some(section.heading));
    assert_eq!(found.slides[1].layout.as_deref(), Some("Section Header"));
    assert_eq!(section.handout_notes.len(), 1, "the introduction");
    assert!(found.handout_notes.is_empty());
    assert_eq!(found.slides[0].section, None);
    assert!(found.slides[1..].iter().all(|s| s.section == Some(0)));
    let notes: Vec<usize> = found.slides.iter().map(|s| s.handout_notes.len()).collect();
    assert_eq!(notes, vec![0, 0, 0, 1, 1]);

    // PDF gives one page per slide, 16:9.
    let pages = pages(&world, "slides");
    assert_eq!(pages.pages.len(), 5);
    for page in &pages.pages {
        assert_eq!(page.master.size.width, Abs::inches(40.0 / 3.0));
        assert_eq!(page.master.size.height, Abs::inches(7.5));
    }
    let texts = texts(&pages);
    assert!(texts[0].starts_with("Kinematics"), "{texts:?}");
    assert_eq!(texts[1], "Motion");
    assert!(texts[2].starts_with("Velocity"), "{texts:?}");
    assert!(texts[3].starts_with("Acceleration"), "{texts:?}");
    assert!(texts[4].starts_with("Summary"), "{texts:?}");
    assert!(texts[4].contains("Both are vectors"), "{texts:?}");
    // Speaker notes and handout notes are on no slide.
    let all = texts.join(" ");
    for absent in ["Remind them", "introduction", "chapter 2", "Questions"] {
        assert!(!all.contains(absent), "{absent}: {texts:?}");
    }

    // The master's placeholders style the titles and the rest.
    assert_eq!(size_of(&pages, "Velocity"), Abs::pt(32.0));
    assert_eq!(size_of(&pages, "displacement"), Abs::pt(20.0));
    assert!(size_of(&pages, "Kinematics") < Abs::pt(32.0));
}

#[test]
fn layouts_give_the_body_of_a_slide() {
    let world = world("", EXAMPLE, LECTURE);
    let pages = pages(&world, "slides");
    let (width, height) = (Abs::inches(40.0 / 3.0), Abs::inches(7.5));
    // "Section Header": its one area.
    let body = pages.pages[0].master.body;
    assert!(
        (body.origin.x - width * 0.1).to_pt().abs() < 0.01,
        "{body:?}"
    );
    assert!(
        (body.origin.y - height * 0.3).to_pt().abs() < 0.01,
        "{body:?}"
    );
    assert!(
        (body.size.height - height * 0.4).to_pt().abs() < 0.01,
        "{body:?}"
    );
    // The others take the first layout, "Title and Content": from the
    // title's top to the body's foot. The second slide is the deck
    // section's, a section header too.
    let body = pages.pages[2].master.body;
    assert!(
        (body.origin.x - width * 0.05).to_pt().abs() < 0.01,
        "{body:?}"
    );
    assert!(
        (body.origin.y - height * 0.05).to_pt().abs() < 0.01,
        "{body:?}"
    );
    assert!(
        (body.size.width - width * 0.9).to_pt().abs() < 0.01,
        "{body:?}"
    );
    assert!(
        (body.size.height - height * 0.87).to_pt().abs() < 0.01,
        "{body:?}"
    );
}

#[test]
fn a_handout_is_a_document_of_pages() {
    let world = world("", EXAMPLE, LECTURE);
    // The notes are a deck too: `presentation` is `deck` by default.
    assert!(slides(&world, "notes").is_some());
    let base = "@variant notes { doc { presentation: handout; } }\n";
    let world = world_with(base, EXAMPLE, LECTURE);
    assert!(slides(&world, "notes").is_none());
    let pages = pages(&world, "notes");
    assert_eq!(pages.pages[0].master.size.width, Abs::mm(210.0));
    // The slides' text is on their pictures, with the handout notes.
    let all = texts(&pages).join(" ");
    assert!(
        all.contains("How things move.") && all.contains("Questions?"),
        "{all}"
    );
    // Each slide starts a page, but the first, which opens the deck, and
    // the first of a deck section, whose heading starts the page instead.
    let per_page = texts(&pages);
    assert_eq!(per_page.len(), 4, "{per_page:#?}");
    assert!(per_page[0].contains("Kinematics"), "{per_page:#?}");
    assert!(
        per_page[1].starts_with("Motion An introduction"),
        "{per_page:#?}"
    );
    assert!(per_page[1].contains("Velocity"), "{per_page:#?}");
    assert!(per_page[2].contains("Acceleration") && per_page[2].contains("Read chapter 2."));
    assert!(per_page[3].contains("Summary") && per_page[3].ends_with("Questions?"));
    let messages = messages(&world, "notes");
    assert!(
        !messages.iter().any(|m| m.contains("handout")),
        "{messages:?}"
    );
}

fn world_with(base: &str, slides: &str, text: &str) -> World {
    world(base, slides, text)
}

#[test]
fn slide_elements_make_slides_without_a_stylesheet() {
    let world = world(
        "",
        "",
        "Before.\n\n#slide[First.]\n\n#slide[Second.\n\n== A heading\n\nMore.]\n\nAfter.\n",
    );
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 2, "{found:#?}");
    assert_eq!(found.master, None);
    // What stands before the first slide is the deck's handout notes, what
    // follows a slide its own; a heading inside a slide is its content.
    assert_eq!(found.handout_notes.len(), 1);
    assert_eq!(found.slides[1].handout_notes.len(), 1);
    assert!(found.sections.is_empty());
    let pages = pages(&world, "slides");
    let texts = texts(&pages);
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert_eq!(texts[0], "First.");
    assert!(texts[1].starts_with("Second.") && texts[1].ends_with("More."));
    // Without a layout, the body is the slide less 5% at each edge.
    let body = pages.pages[0].master.body;
    assert!(
        (body.origin.x - Abs::inches(40.0 / 3.0) * 0.05)
            .to_pt()
            .abs()
            < 0.01
    );
}

#[test]
fn hidden_content_never_starts_or_joins_a_slide() {
    let text = "#slide[== One\n\nShown.]\n\n\
                #in-variant(\"notes\")[#slide[== Two\n\nHidden words.]]\n\n\
                #slide[== Three\n\nAlso shown.]\n";
    let world = world("", "", text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 2, "{found:#?}");
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts, vec!["One Shown.", "Three Also shown."]);
}

#[test]
fn a_slide_that_does_not_fit_takes_more_pages_with_a_warning() {
    let long = "Words that fill the slide. ".repeat(200);
    let world = world("", "", &format!("#slide[{long}]\n\n#slide[Short.]\n"));
    assert_eq!(slides(&world, "slides").unwrap().slides.len(), 2);
    assert!(pages(&world, "slides").pages.len() > 2);
    let messages = messages(&world, "slides");
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("this slide does not fit on one page")),
        "{messages:?}"
    );
}

#[test]
fn deck_sections_hold_the_slides_after_their_heading() {
    let text = "== Part\n\nIntro.\n\n#slide[=== A\n\nAlpha.]\n\n#slide[B.]\n\nAfter B.\n\n\
                === Sub\n\n#slide[C.]\n";
    let world = world("", "", text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 3, "{found:#?}");
    let sections: Vec<(i64, usize, usize)> = found
        .sections
        .iter()
        .map(|s| (s.level, s.first, s.handout_notes.len()))
        .collect();
    assert_eq!(sections, vec![(2, 0, 1), (3, 2, 0)]);
    // Each heading is on no slide, and the model's section of it holds
    // the slides after it.
    assert!(found.sections.iter().all(|s| s.slide.is_none()));
    assert!(found.sections.iter().all(|s| s.holder.is_some()));
    let owners: Vec<Option<usize>> = found.slides.iter().map(|s| s.section).collect();
    assert_eq!(owners, vec![Some(0), Some(0), Some(1)]);
    assert_eq!(found.slides[1].handout_notes.len(), 1);
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts, vec!["A Alpha.", "B.", "C."]);
}

#[test]
fn steps_outside_slides_count_on_no_slide() {
    let text = "Before #pause after.\n\n#slide[One #pause two.]\n\nNotes #pause more.\n";
    let world = world("", "", text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 1);
    assert_eq!(found.slides[0].steps, 2, "{found:#?}");
    let alone = world_with("", "", "#slide[One #pause two.]\n");
    let alone = slides(&alone, "slides").unwrap();
    assert_eq!(
        found.slides[0].controls.len(),
        alone.slides[0].controls.len(),
        "{found:#?}"
    );
}

#[test]
fn slide_sizes_and_their_errors() {
    let text = "#slide[One.]\n";
    let sheet = |size: &str| format!("slide-master \"M\" {{ slide-size: {size}; }}\n");
    let world = world("", &sheet("4:3"), text);
    let page = &pages(&world, "slides").pages[0];
    assert_eq!(page.master.size.width, Abs::inches(10.0));
    assert_eq!(page.master.size.height, Abs::inches(7.5));
    let world = world_with("", &sheet("200mm 100mm"), text);
    assert_eq!(
        pages(&world, "slides").pages[0].master.size.width,
        Abs::mm(200.0)
    );
    let world = world_with("", &sheet("12pt"), text);
    assert!(
        messages(&world, "slides")
            .iter()
            .any(|m| m.starts_with("wrong value for `slide-size`")),
        "{:?}",
        messages(&world, "slides")
    );
    let world = world_with(
        "",
        "slide-layout \"L\" { title: area(5%, 5%, 120%, 15%); body: 3; }\n",
        text,
    );
    let messages = messages(&world, "slides");
    assert!(
        messages.iter().any(|m| m.contains("lies on its slide")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("the area `body`")),
        "{messages:?}"
    );
}

#[test]
fn presentation_takes_auto_deck_or_handout() {
    let text = "#slide[A.]\n\n#slide[B.]\n";
    let world = world("", "doc { presentation: deck; }\n", text);
    assert_eq!(slides(&world, "slides").unwrap().slides.len(), 2);
    assert!(messages(&world, "slides").is_empty());
    let world = world_with("", "doc { presentation: slides; }\n", text);
    assert!(
        messages(&world, "slides")
            .iter()
            .any(|m| m.starts_with("wrong value for `presentation`")),
        "{:?}",
        messages(&world, "slides")
    );
    // An unknown layout falls back to the first, with a warning.
    let world = world_with("", "slide { slide-layout: \"Nope\"; }\n", text);
    assert!(
        messages(&world, "slides")
            .iter()
            .any(|m| m.contains("no slide layout `Nope`")),
        "{:?}",
        messages(&world, "slides")
    );
}

#[test]
fn floats_outside_slides_are_handout_notes() {
    let world = world(
        "",
        "",
        "#slide[One.]\n\n#figure[A figure.]\n\n#slide[Two.]\n",
    );
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 2);
    assert_eq!(found.slides[0].handout_notes.len(), 1);
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts, vec!["One.", "Two."]);
}

#[test]
fn a_section_that_holds_slides_gives_them_no_layout() {
    let sheet = "slide-layout \"First\" { body: area(5%, 5%, 90%, 90%); }\n\
                 slide-layout \"Section\" { body: area(10%, 10%, 80%, 80%); }\n\
                 section[level=2] { slide-layout: \"Section\"; }\n";
    let text = "#slide[Opening.]\n\n== Part\n\nIntro.\n\n#slide[Alpha.]\n";
    let world = world("", sheet, text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 2, "{found:#?}");
    assert!(
        found.slides.iter().all(|s| s.layout.is_none()),
        "{found:#?}"
    );
}

#[test]
fn a_slide_of_speaker_notes_alone_does_not_join_its_neighbours() {
    let sheet = "footnote { slide-role: notes; }\n";
    // An empty slide has no page; one whose notes are left out keeps a
    // blank one. Neither joins the slides around it.
    for (text, expected) in [
        (
            "#slide[One.]\n\n#slide[Two.]\n\n#slide[]\n\n#slide[Three.]\n",
            vec!["One.", "Two.", "Three."],
        ),
        (
            "#slide[One.]\n\n#slide[Two.]\n\n#slide[#footnote[A note.]]\n\n#slide[Three.]\n",
            vec!["One.", "Two.", "", "Three."],
        ),
    ] {
        let world = world("", sheet, text);
        assert_eq!(slides(&world, "slides").unwrap().slides.len(), 4);
        assert_eq!(texts(&pages(&world, "slides")), expected);
    }
}

#[test]
fn slide_decks_are_one_sided() {
    let sheet = "slide-layout \"L\" { body: area(30%, 10%, 65%, 80%); }\n";
    let world = world(
        "page { sides: two; }\n",
        sheet,
        "#slide[One.]\n\n#slide[Two.]\n",
    );
    let pages = pages(&world, "slides");
    assert_eq!(pages.pages.len(), 2);
    assert_eq!(pages.pages[0].master.body, pages.pages[1].master.body);
}

#[test]
fn placeholders_style_only_builds_that_may_be_slides() {
    let base = "slide-master \"M\" { title { font-size: 30pt; } body { font-size: 18pt; } }\n\
                heading { slide-role: title; }\n\
                @variant notes { doc { presentation: handout; } }\n";
    let world = world(
        base,
        "",
        "#slide[== Title\n\nBody words.]\n\nNote words.\n\n#slide[Slide words.]\n",
    );
    // A handout's notes keep the document's look; its slides are
    // pictures of the deck, which the placeholders style (SPEC §10.4).
    let notes = pages(&world, "notes");
    assert_eq!(size_of(&notes, "Note"), Abs::pt(11.0));
    let scale = size_of(&notes, "Body").to_pt() / 18.0;
    assert!(scale > 0.0 && scale < 1.0, "{scale}");
    assert!((size_of(&notes, "Title").to_pt() - 30.0 * scale).abs() < 1e-6);
    let slides = pages(&world, "slides");
    assert_eq!(size_of(&slides, "Body"), Abs::pt(18.0));
    assert_eq!(size_of(&slides, "Title"), Abs::pt(30.0));
}

/// A paper of two exam questions after its instructions (D-1314-1).
const PAPER: &str = "Answer all questions.\n\n\
                     #question(marks: 1)[First question.]\n\n\
                     #question(marks: 1)[Second question.]\n";

#[test]
fn a_paper_is_a_deck_of_its_questions_only_where_it_makes_a_deck() {
    // A paper's PDF is the paper: `presentation: auto` makes no deck of
    // a document without `#slide` outside PowerPoint and live builds.
    let world = world_with("", "", PAPER);
    assert!(slides(&world, "slides").is_none());
    assert_eq!(texts(&pages(&world, "slides")).len(), 1);
    // Its live build is a deck of its questions, as its PowerPoint one is.
    let live = folio::slides(&world, Target::Live, variant("slides").as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(live.slides.len(), 2);
    // `presentation: deck` makes one in every target: PDF step pages, a
    // page per question, the instructions a handout note of the deck.
    let world = world_with("", "doc { presentation: deck; }\n", PAPER);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 2, "{found:#?}");
    assert_eq!(found.handout_notes.len(), 1);
    // The question is the slide's block itself.
    assert_eq!(found.slides[0].blocks.as_slice(), [found.slides[0].start]);
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts[0].contains("First question."), "{texts:?}");
    assert!(texts[1].contains("Second question."), "{texts:?}");
    assert!(messages(&world, "slides").is_empty());
    // A handout shows its `#slide`s alone: a paper's is the paper.
    let world = world_with("", "doc { presentation: handout; }\n", PAPER);
    assert!(slides(&world, "slides").is_none());
    assert!(messages(&world, "slides").is_empty());
}

#[test]
fn a_document_with_slides_makes_its_questions_slides_too() {
    // Under `auto`, a document with a `#slide` is a deck in every target,
    // its questions outside the slides slides of their own, in document
    // order; one inside a `#slide` is part of it.
    let text = format!("#slide[Title slide.]\n\n{PAPER}\n#slide[#question(marks: 1)[Inside.]]\n");
    let world = world_with("", "", &text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 4, "{found:#?}");
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts.len(), 4, "{texts:?}");
    assert_eq!(texts[0], "Title slide.");
    assert!(texts[3].contains("Inside."), "{texts:?}");
    // The instructions stand between slides: the first slide's note.
    assert_eq!(found.slides[0].handout_notes.len(), 1);
}

#[test]
fn a_hidden_slide_makes_no_deck_of_a_paper() {
    // A `#slide` the variant leaves out does not make the paper's PDF a
    // deck of its questions.
    let base = "@variant notes { slide { display: none; } }\n";
    let world = world_with(base, "", &format!("#slide[Title slide.]\n\n{PAPER}"));
    assert!(slides(&world, "notes").is_none());
    assert_eq!(texts(&pages(&world, "notes")).len(), 1);
    assert_eq!(slides(&world, "slides").unwrap().slides.len(), 3);
}

#[test]
fn a_slide_master_does_not_style_a_paper() {
    // The master's placeholders style a deck's text, not a paper that only
    // its PowerPoint build makes a deck of.
    let base = "slide-master \"M\" { body { font-size: 24pt; } }\n";
    let world = world_with(base, "doc { presentation: deck; }\n", PAPER);
    assert_eq!(size_of(&pages(&world, "notes"), "First"), Abs::pt(11.0));
    assert_eq!(size_of(&pages(&world, "slides"), "First"), Abs::pt(24.0));
}

#[test]
fn a_project_element_declared_a_slide_is_one_in_a_deck() {
    let decl = "#element task() {\n  kind: block\n  body: blocks\n  slide: true\n}\n\n";
    let text = format!("{decl}Intro.\n\n#task[One.]\n\n#task[Two.]\n");
    let world = world_with("", "doc { presentation: deck; }\n", &text);
    assert_eq!(slides(&world, "slides").unwrap().slides.len(), 2);
    assert!(slides(&world, "notes").is_none());
    // Only a block starts a slide in a deck build.
    let text = "#element tag() {\n  kind: inline\n  slide: true\n}\n\nA #tag[b].\n";
    let found = messages(&world_with("", "", text), "notes");
    assert!(
        found
            .iter()
            .any(|m| m.contains("only a block starts a slide in a deck build")),
        "{found:?}"
    );
    let text = "#element tag() {\n  slide: 1\n}\n\n#tag[b]\n";
    let found = messages(&world_with("", "", text), "notes");
    assert!(
        found
            .iter()
            .any(|m| m.contains("expected `true` or `false`")),
        "{found:?}"
    );
}

#[test]
fn presentation_from_content_is_read() {
    // A scoped rule in content on the document.
    let text = "#rule doc { presentation: handout; }\n\n#slide[A.]\n\n#slide[B.]\n";
    let world = world("", "", text);
    assert!(slides(&world, "slides").is_none());
}

#[test]
fn a_slide_size_outside_pdf_limits_is_an_error() {
    let world = world(
        "",
        "slide-master \"M\" { slide-size: 1000:1; }\n",
        "#slide[One.]\n",
    );
    assert!(
        messages(&world, "slides")
            .iter()
            .any(|m| m.contains("outside PDF's limits")),
        "{:?}",
        messages(&world, "slides")
    );
}

#[test]
fn floats_stay_on_their_slide() {
    let text = "#slide[Opening words.\n\n#figure[A figure.]\n\nClosing words.]\n\n#slide[Next.]\n";
    let world = world("", "", text);
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts[0].contains("A figure."), "{texts:?}");
}

#[test]
fn decks_are_not_padded_and_the_last_slide_fits() {
    let world = world(
        "page { page-count-multiple: 2; }\n",
        "",
        "#slide[One.]\n\n#slide[Two.]\n\n#slide[Three.]\n",
    );
    assert_eq!(pages(&world, "slides").pages.len(), 3);
    let messages = messages(&world, "slides");
    assert!(
        !messages.iter().any(|m| m.contains("does not fit")),
        "{messages:?}"
    );
}

#[test]
fn slide_roles_and_layouts_are_checked() {
    let world = world(
        "",
        "heading { slide-role: titel; }\nparagraph { slide-layout: 3; }\n",
        "#slide[== A\n\nB.]\n",
    );
    let messages = messages(&world, "slides");
    assert!(
        messages
            .iter()
            .filter(|m| m.starts_with("wrong value for `slide-"))
            .count()
            == 2,
        "{messages:?}"
    );
}

#[test]
fn step_rules_on_the_slide_element_reach_its_steps() {
    let text = "#slide[One #pause two.]\n";
    let world = world("", "slide:step(3) { font-size: 30pt; }\n", text);
    let messages = messages(&world, "slides");
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("this rule styles step 3 of a slide that has 2 steps")),
        "{messages:?}"
    );
}

#[test]
fn a_slide_of_speaker_notes_alone_has_no_blocks() {
    let sheet = "figure.notes { slide-role: notes; }\n";
    let text = "#slide[One.]\n\n#slide[#figure(class: \"notes\")[A note.]]\n\n#slide[Two.]\n";
    let world = world("", sheet, text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 3);
    assert!(found.slides[1].blocks.is_empty(), "{found:#?}");
    assert_eq!(found.slides[1].notes.len(), 1);
    assert_eq!(texts(&pages(&world, "slides")), vec!["One.", "Two."]);
}

#[test]
fn slide_break_is_gone_with_a_hint() {
    let world = world("", "doc { slide-break: heading; }\n", "#slide[A.]\n");
    let compiled = folio::compile(&world, Target::Pdf, variant("slides").as_ref()).unwrap();
    let found = compiled
        .diagnostics
        .iter()
        .find(|d| d.message.as_str() == "unknown property `slide-break`")
        .expect("an error");
    assert!(
        found.hints.iter().any(|h| h.contains("#slide[..]")),
        "{found:?}"
    );
}

/// A heading outside the slides whose `slide-layout` is set is a slide of
/// its own, on that layout and titled by it whatever its `slide-role`, its
/// deck section's first (SPEC §11.3, #1016); one without is on no slide.
#[test]
fn a_heading_with_a_slide_layout_is_a_section_header_slide() {
    let sheet = "slide-layout \"Title and Content\" { title: area(5%, 5%, 90%, 15%); \
                 body: area(5%, 22%, 90%, 70%); }\n\
                 slide-layout \"Section Header\" { title: area(10%, 30%, 80%, 40%); }\n\
                 heading[level=1] { slide-layout: \"Section Header\"; slide-role: notes; }\n";
    let text = "= Forces\n\nWhat pushes and pulls.\n\n#slide[== Weight\n\nW.]\n\n\
                == Friction\n\n#slide[F.]\n\n= *Energy*  in motion\n\n#slide[E.]\n";
    let world = world("", sheet, text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 5, "{found:#?}");
    let sections: Vec<(i64, usize, Option<usize>)> = found
        .sections
        .iter()
        .map(|s| (s.level, s.first, s.slide))
        .collect();
    assert_eq!(
        sections,
        vec![(1, 0, Some(0)), (2, 2, None), (1, 3, Some(3))]
    );
    let header = &found.slides[0];
    assert_eq!(header.start, found.sections[0].heading);
    assert_eq!(header.title, Some(header.start));
    assert_eq!(header.blocks.as_slice(), [header.start]);
    assert_eq!(header.layout.as_deref(), Some("Section Header"));
    assert_eq!(header.section, Some(0));
    assert!(header.notes.is_empty() && header.pictures.is_empty());
    // The text after it is its section's handout notes, as without the
    // layout.
    assert!(header.handout_notes.is_empty());
    assert_eq!(found.sections[0].handout_notes.len(), 1);
    let texts = texts(&pages(&world, "slides"));
    // (The bold run and the rest, joined by a space.)
    assert_eq!(
        texts,
        vec!["Forces", "Weight W.", "F.", "Energy  in motion", "E."]
    );
    // Without the layout, the headings are on no slide.
    let found = slides(&world, "notes").unwrap();
    assert_eq!(found.slides.len(), 3);
    assert!(found.sections.iter().all(|s| s.slide.is_none()));
}

#[test]
fn references_on_slides_number_what_stands_outside_them() {
    // A slide refers to equations of a formula sheet that is on no slide,
    // a handout note: the deck numbers them as the document does
    // (D-1014-3), so the reference shows the number, not `??`.
    let text = "#slide[Use equation (@eq:a[]) and (@eq:b[]).]\n\n\
                = Formulae\n\n\
                $ v = u + a t <eq:a> $\n\n\
                $ s = u t <eq:b> $\n";
    let world = world("", "", text);
    assert_eq!(slides(&world, "slides").unwrap().slides.len(), 1);
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert_eq!(texts[0], "Use equation ( 1 ) and ( 2 ).");
    assert!(!texts[0].contains("??"), "{texts:?}");
    let messages = messages(&world, "slides");
    assert!(
        !messages
            .iter()
            .any(|m| m.contains("no element has the label")),
        "{messages:?}"
    );
}

#[test]
fn page_references_in_a_deck_show_slides() {
    // A deck has slides, not pages (D-1447-1): a page reference to a
    // target on a slide shows its slide, its supplement replacing the word;
    // one to a target on no slide, a formula sheet among the handout notes,
    // shows its normal form with a detail warning, never `??`.
    let text = "#slide[= Motion <first>\n\nA slide.]\n\n\
                #slide[See #ref(<first>, form: \"page\"), \
                #ref(<fig>, [p.], form: \"page\") and #ref(<eq:a>, form: \"page\").\n\n\
                #figure(caption: [A ball.])[Ball] <fig>]\n\n\
                = Formulae\n\n\
                $ v = u + a t <eq:a> $\n";
    let world = world("", "", text);
    assert_eq!(slides(&world, "slides").unwrap().slides.len(), 2);
    let texts = texts(&pages(&world, "slides"));
    let joined = texts.join(" ");
    for shown in ["slide\u{a0}1", "p.\u{a0}2", "Equation\u{a0}1"] {
        assert!(joined.contains(shown), "{shown}: {texts:?}");
    }
    assert!(!joined.contains("??"), "{texts:?}");
    let diagnostics = folio::compile(&world, Target::Pdf, variant("slides").as_ref())
        .unwrap()
        .diagnostics;
    let off: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("page-ref-off-slides"))
        .collect();
    assert_eq!(off.len(), 1, "{diagnostics:?}");
    assert!(
        off[0].message.contains("`<eq:a>` is on no slide"),
        "{off:?}"
    );
    assert!(
        !diagnostics.iter().any(|d| d.message.contains("on no page")),
        "{diagnostics:?}"
    );
}

/// Furniture prints the number of the deck section a slide is in, among
/// the deck's outermost sections, and how many there are; nothing before
/// the first (#1638).
#[test]
fn furniture_counts_deck_sections() {
    let text = "#slide[Opening.]\n\n= Forces\n\n#slide[Alpha.]\n\n== Detail\n\n#slide[Beta.]\n\n\
                = Energy\n\n#slide[Gamma.]\n\n= Waves\n\n#slide[Delta.]\n";
    let deck = world(
        "page footer { content: \"Part \" section-number() \" of \" section-count(); }\n",
        "",
        text,
    );
    let found: Vec<String> = messages(&deck, "slides")
        .into_iter()
        .filter(|m| !m.contains("underfull"))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    let shown = texts(&pages(&deck, "slides"));
    assert_eq!(
        shown,
        vec![
            "Opening. Part  of 3",
            "Alpha. Part 1 of 3",
            "Beta. Part 1 of 3",
            "Gamma. Part 2 of 3",
            "Delta. Part 3 of 3",
        ],
        "{shown:?}"
    );
    // A section-header slide is in its own section, and so are the pages
    // of a slide that sets no running mark of its own.
    let deck = world(
        "slide-layout \"Section Header\" { title: area(10%, 30%, 80%, 40%); }\n\
         heading[level=1] { slide-layout: \"Section Header\"; }\n\
         slide { running-mark: false; }\n\
         page footer { content: \"Part \" section-number(); }\n",
        "",
        "#slide[Opening.]\n\n= Forces\n\n#slide[Alpha.]\n",
    );
    let shown = texts(&pages(&deck, "slides"));
    assert_eq!(
        shown,
        vec!["Opening. Part", "Forces Part 1", "Alpha. Part 1"],
        "{shown:?}"
    );
    // A document, which has no slides, prints neither.
    let document = world(
        "page footer { content: \"Part \" section-number() \" of \" section-count(); }\n",
        "",
        "= Forces\n\nAlpha.\n",
    );
    let shown = texts(&pages(&document, "notes"));
    assert!(
        shown
            .iter()
            .all(|t| !t.contains("Part 1") && !t.contains("of 1")),
        "{shown:?}"
    );
}

/// A slide's named fields are what its header and footer print with
/// `field(slide.<name>)`, a piece's text included; an array's items are
/// joined by commas (D-1638-1).
#[test]
fn furniture_prints_the_slide_s_fields() {
    let text = "#slide(eyebrow: [Worked example], mode: \"solo\", keywords: (\"momentum\", \"impulse\"))[Alpha.]\n\n\
                #slide(eyebrow: [Practice])[Beta.]\n";
    let deck = world(
        "page header { content: field(slide.eyebrow) \" \" piece(field(slide.mode), class: \"chip\"); }\n\
         page footer { content: field(slide.keywords); }\n\
         page header piece.chip { border: 0.5pt solid #000000; }\n",
        "",
        text,
    );
    let found: Vec<String> = messages(&deck, "slides")
        .into_iter()
        .filter(|m| !m.contains("underfull"))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    let shown = texts(&pages(&deck, "slides"));
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown[0].contains("Worked example"), "{shown:?}");
    // Once, in the header: a slide's own field is no part of its body.
    assert_eq!(shown[0].matches("Worked example").count(), 1, "{shown:?}");
    assert!(shown[0].contains("solo"), "{shown:?}");
    assert!(shown[0].contains("momentum, impulse"), "{shown:?}");
    assert!(shown[1].contains("Practice"), "{shown:?}");
    assert!(
        !shown[1].contains("solo") && !shown[1].contains("momentum"),
        "{shown:?}"
    );
}

/// A slide's header and footer are styled in the tokens the slide sets
/// (D-1638-1): `slide.solo { $mode: .. }` colours the solo slide's footer,
/// and the others keep the token's value.
#[test]
fn a_slide_s_furniture_takes_the_tokens_it_sets() {
    let text =
        "#slide(class: \"solo\")[Alpha.]\n\n#slide[Beta.]\n\n#slide(class: \"solo\")[Gamma.]\n";
    let deck = world(
        "$mode: #1f5fa8;\n$mode-solo: #c03020;\nslide.solo { $mode: $mode-solo; }\n\
         page footer { content: \"Footer\"; color: $mode; }\n",
        "",
        text,
    );
    let found: Vec<String> = messages(&deck, "slides")
        .into_iter()
        .filter(|m| !m.contains("underfull"))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    let shown = pages(&deck, "slides");
    fn fill_of(fragment: &folio::Fragment, text: &str) -> Option<String> {
        fragment.items.iter().find_map(|(_, item)| match item {
            FragmentItem::Group(group) => fill_of(group, text),
            FragmentItem::Text(run) if run.text.contains(text) => Some(format!("{:?}", run.fill)),
            _ => None,
        })
    }
    let fills: Vec<String> = shown
        .pages
        .iter()
        .map(|page| fill_of(&page.fragment, "Footer").expect("a footer"))
        .collect();
    assert_eq!(fills.len(), 3);
    assert_ne!(fills[0], fills[1], "{fills:?}");
    assert_eq!(fills[0], fills[2], "{fills:?}");
}

/// So are the drawings in them, on the slide's page as `folio present`
/// shows it too (D-2058-1).
#[test]
fn a_slide_s_furniture_draws_in_the_tokens_it_sets() {
    let text = "#slide(class: \"solo\")[Alpha.]\n\n#slide[Beta.]\n";
    let deck = world(
        "$mode: #1f5fa8;\nslide.solo { $mode: #c03020; }\n\
         page footer { content: shape(circle((0, 0), 0.2)) \" Footer\"; }\n\
         page footer shape { fill: $mode; }\n",
        "",
        text,
    );
    let found: Vec<String> = messages(&deck, "slides")
        .into_iter()
        .filter(|m| !m.contains("underfull"))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    fn fills(fragment: &folio::Fragment, out: &mut Vec<String>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => fills(group, out),
                FragmentItem::Shape { shape, .. } => {
                    out.extend(shape.fill.as_ref().map(|fill| format!("{fill:?}")))
                }
                _ => {}
            }
        }
    }
    let shown: Vec<Vec<String>> = pages(&deck, "slides")
        .pages
        .iter()
        .map(|page| {
            let mut out = Vec::new();
            fills(&page.fragment, &mut out);
            out
        })
        .collect();
    assert_eq!(shown.len(), 2);
    assert_eq!((shown[0].len(), shown[1].len()), (1, 1), "{shown:?}");
    assert_ne!(shown[0], shown[1]);
}

/// A slide's field that no header or footer prints is warned of, unless a
/// component's furniture function, which is given them all, is called.
#[test]
fn a_slide_s_field_nothing_prints_is_warned_of() {
    let text = "#slide(eyebrow: [Worked example], mode: \"solo\")[Alpha.]\n";
    let deck = world("page header { content: field(slide.eyebrow); }\n", "", text);
    let found: Vec<String> = messages(&deck, "slides")
        .into_iter()
        .filter(|m| m.contains("is not printed"))
        .collect();
    assert_eq!(found, ["the slide's field `mode` is not printed"]);
    // A field a selector tests is read, and is a field of the slide, in a
    // `:not(..)` too.
    for selector in ["slide[mode=\"solo\"]", "slide:not([mode=\"solo\"])"] {
        let deck = world(
            &format!(
                "page header {{ content: field(slide.eyebrow); }}\n{selector} {{ color: #c03020; }}\n"
            ),
            "",
            text,
        );
        let found: Vec<String> = messages(&deck, "slides")
            .into_iter()
            .filter(|m| m.contains("is not printed") || m.contains("has no field"))
            .collect();
        assert!(found.is_empty(), "{selector}: {found:?}");
    }
}

/// A slide a component declares reads no other slide's fields: it marks
/// its own pages (D-1638-1).
#[test]
fn a_declared_slide_reads_no_other_slide_s_fields() {
    let text = "#slide(eyebrow: [Intro])[Alpha.]\n\n#question(marks: 1)[First question.]\n";
    let deck = world("page footer { content: field(slide.eyebrow); }\n", "", text);
    let shown = texts(&pages(&deck, "slides"));
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown[0].contains("Intro"), "{shown:?}");
    assert!(!shown[1].contains("Intro"), "{shown:?}");
}

/// A slide's field holds plain data or content, not a function.
#[test]
fn a_slide_s_field_is_plain_data() {
    let deck = world("", "", "#slide(eyebrow: x => x)[Alpha.]\n");
    let found = messages(&deck, "slides");
    assert!(
        found.iter().any(|m| m.contains("a slide's field holds")),
        "{found:?}"
    ); // A field a letter from one a slide has is a typo, not a field.
    let deck = world("", "", "#slide(handuot: \"x\")[Alpha.]\n");
    let found = messages(&deck, "slides");
    assert!(
        found.iter().any(|m| m.contains("has no field `handuot`")),
        "{found:?}"
    );
}

/// A slide's field holds text alone: furniture prints it in
/// every variant, so nothing in it may be hidden in one (#1638).
#[test]
fn a_slide_s_field_holds_text_alone() {
    let check = |text: &str| messages(&world("", "", text), "slides");
    let kept = check("#slide(eyebrow: [Worked \"example\" now])[Alpha.]\n");
    assert!(kept.iter().all(|m| !m.contains("holds text")), "{kept:?}");
    let refused = check("#slide(eyebrow: [Q3 #footnote[v = 12 m/s]])[Alpha.]\n");
    assert!(
        refused
            .iter()
            .any(|m| m.contains("a slide's field holds text, not `footnote`")),
        "{refused:?}"
    );
    // Emphasis too, which a variant's rule could hide.
    let refused = check("#slide(eyebrow: [Q3 *v = 12 m/s*])[Alpha.]\n");
    assert!(
        refused
            .iter()
            .any(|m| m.contains("a slide's field holds text, not `strong`")),
        "{refused:?}"
    );
}

/// Where each run of a page stands from its top left, in points, with its
/// text.
fn places(page: &folio::Page) -> Vec<(String, f64, f64)> {
    fn walk(fragment: &folio::Fragment, at: folio::Point, out: &mut Vec<(String, f64, f64)>) {
        for (offset, item) in &fragment.items {
            let at = at + *offset;
            match item {
                FragmentItem::Group(group) => walk(group, at, out),
                FragmentItem::Text(run) => {
                    out.push((run.text.to_string(), at.x.to_pt(), at.y.to_pt()));
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&page.fragment, folio::Point::zero(), &mut out);
    out
}

/// What a slide may start with, with the stylesheet for it.
const STARTS_SHEET: &str = "heading { slide-role: title; }\n\
     .framed { padding: 6pt; border: 1pt solid black; }\n\
     .cols { columns: 2; }\n\
     figure { placement: here; }\n";
const STARTS: [(&str, &str); 8] = [
    ("a title", "== Motion\n\nText."),
    ("a paragraph", "Text.\n\nMore."),
    ("a list", "- One\n- Two"),
    (
        "a table",
        "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n|---|---|\n| c | d |\n]",
    ),
    ("a figure", "#figure[Drawn][A caption.]\n\nText."),
    ("a formula", "$ x = 1 $\n\nText."),
    ("a frame", "#styled(class: \"framed\")[\nText.\n]\n\nMore."),
    (
        "columns",
        "#styled(class: \"cols\")[\nText.\n\nMore.\n]\n\nLast.",
    ),
];

#[test]
fn the_first_slide_starts_where_the_others_do() {
    // D-1957-1: whatever a slide starts with, the first drops the space and
    // the half of the leading that the others drop at their page break.
    for grid in ["", "page { baseline-grid: 14pt; }\n"] {
        for (what, body) in STARTS {
            let slide = format!("#slide[\n{body}\n]\n\n");
            let mut world = world(&format!("{grid}{STARTS_SHEET}"), "", &slide.repeat(3));
            let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                            edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                            styles = [\"styles/main.fsty\"]\n\n\
                            [variants.slides]\ntargets = [\"pdf\"]\n";
            world.set_manifest(manifest).unwrap();
            let pages = pages(&world, "slides");
            assert_eq!(pages.pages.len(), 3, "{what}");
            let [first, second, third] = [0, 1, 2].map(|i| {
                let mut at = places(&pages.pages[i]);
                // Captions and formulas count on; only where they stand
                // is compared.
                at.iter_mut().for_each(|(text, ..)| {
                    *text = text.replace(|c: char| c.is_ascii_digit(), "0");
                });
                at
            });
            assert!(!first.is_empty(), "{what}");
            assert_eq!(first, second, "{what}, {grid}");
            assert_eq!(second, third, "{what}, {grid}");
        }
    }
}

#[test]
fn an_area_starts_where_a_slide_without_areas_does() {
    // D-1977-1: whatever an area starts with, it drops the space and the
    // half of the leading that a slide's page drops at its top.
    let layouts = "slide-master \"M\" { slide-size: 16:9; }\n\
                   slide-layout \"Flow\" { body: area(5%, 5%, 90%, 90%); }\n\
                   slide-layout \"Areas\" { body: area(5%, 5%, 90%, 90%); \
                   aside: area(96%, 5%, 3%, 90%); }\n\
                   slide { slide-layout: \"Flow\"; }\n\
                   slide.areas { slide-layout: \"Areas\"; }\n";
    for grid in ["", "page { baseline-grid: 14pt; }\n"] {
        for (what, body) in STARTS {
            let text = format!("#slide[\n{body}\n]\n\n#slide(class: \"areas\")[\n{body}\n]\n");
            let mut world = world(&format!("{grid}{layouts}{STARTS_SHEET}"), "", &text);
            let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                            edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                            styles = [\"styles/main.fsty\"]\n\n\
                            [variants.slides]\ntargets = [\"pdf\"]\n";
            world.set_manifest(manifest).unwrap();
            let pages = pages(&world, "slides");
            assert_eq!(pages.pages.len(), 2, "{what}");
            let [flows, areas] = [0, 1].map(|i| {
                let mut at = places(&pages.pages[i]);
                // Captions count on; only where they stand is compared.
                at.iter_mut().for_each(|(text, ..)| {
                    *text = text.replace(|c: char| c.is_ascii_digit(), "0");
                });
                at
            });
            assert!(!flows.is_empty(), "{what}");
            assert_eq!(areas, flows, "{what} {grid}");
        }
    }
}

#[test]
fn a_document_of_pages_keeps_the_space_above_its_first_block() {
    let base = "heading { space-before: 40pt; line-height: 1; leading: 10pt; }";
    let text = "== Motion\n\nText.\n";
    let with = |base: &str| places(&pages(&world(base, "", text), "notes").pages[0])[0].2;
    let without = with(&base.replace("40pt", "0pt"));
    assert!((with(base) - without - 40.0).abs() < 1e-6);
}

#[test]
fn the_first_slide_keeps_its_place_when_slides_are_reordered() {
    // The page cache tells a deck's first slide from a document's first
    // page, and both from the pages after them.
    let sheet = "heading { slide-role: title; }";
    let one = "#slide[\n== Motion\n\nText.\n]\n\n";
    let two = "#slide[\n== Forces\n\nMore.\n]\n\n";
    let mut edited = world(sheet, "", &format!("{one}{two}"));
    let before = pages(&edited, "slides");
    edited
        .set_source("main.fol", &format!("{two}{one}"))
        .unwrap();
    let after = pages(&edited, "slides");
    let fresh = pages(&world(sheet, "", &format!("{two}{one}")), "slides");
    for (a, b) in after.pages.iter().zip(&fresh.pages) {
        assert_eq!(places(a), places(b));
    }
    assert_eq!(places(&before.pages[0]), places(&after.pages[1]));
}
