//! Slides (SPEC §10.1, §11.3): `#slide` elements and `slide-break` rules
//! split a build's selected tree into slides in the Sequence stage, slide
//! masters and layouts give their pages, and `slide-role` and
//! `slide-layout` are recorded on each slide.

use folio::{Abs, FragmentItem, Name, Pages, Slides, Target, World};

/// A world with a notes variant and a slides variant, whose overlay is
/// `slides`.
fn world(base: &str, slides: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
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
const EXAMPLE: &str = "slide-master \"Akademeia\" {\n\
                       \x20 slide-size: 16:9;\n\
                       \x20 title  { font-size: 32pt; }\n\
                       \x20 body   { font-size: 20pt; bullet-levels: 3; }\n\
                       }\n\
                       slide-layout \"Title and Content\" { title: area(5%, 5%, 90%, 15%); \
                       body: area(5%, 22%, 90%, 70%); }\n\
                       slide-layout \"Section Header\" { title: area(10%, 30%, 80%, 40%); }\n\
                       @variant slides {\n\
                       \x20 doc              { slide-break: heading[level=2], slide; }\n\
                       \x20 heading[level=1] { slide-layout: \"Section Header\"; }\n\
                       \x20 heading[level=2] { slide-role: title; }\n\
                       \x20 figure           { slide-role: picture; }\n\
                       \x20 sidenote         { slide-role: notes; }\n\
                       }\n";

const LECTURE: &str = "= Kinematics\n\nHow things move.\n\n\
                       == Velocity\n\nVelocity is the rate of change of displacement.\
                       #sidenote[Remind them of vectors.]\n\n\
                       == Acceleration\n\nAcceleration is the rate of change of velocity.\n\n\
                       #slide[\n  == Summary\n  Both are vectors.\n]\n\n\
                       Questions?\n";

#[test]
fn the_example_of_the_spec_segments_a_document_into_slides() {
    let world = world("", EXAMPLE, LECTURE);
    let found = slides(&world, "slides").expect("the build is sequenced into slides");
    assert_eq!(found.master.as_deref(), Some("Akademeia"));
    // The blocks before the first level-2 heading, each level-2 heading's
    // section, the `#slide` and what follows it.
    assert_eq!(found.slides.len(), 5, "{found:#?}");
    assert!(found.slides[3].element);
    assert!(found.slides.iter().all(|s| s.steps == 1));
    assert_eq!(
        found.slides[0].layout.as_deref(),
        Some("Section Header"),
        "the level-1 heading asks for its slide's layout"
    );
    assert!(found.slides[0].title.is_none());
    assert!(found.slides[1].title.is_some());
    assert_eq!(found.slides[1].notes.len(), 1, "the sidenote is a note");

    // PDF gives one page per slide, 16:9.
    let pages = pages(&world, "slides");
    assert_eq!(pages.pages.len(), 5);
    for page in &pages.pages {
        assert_eq!(page.master.size.width, Abs::inches(40.0 / 3.0));
        assert_eq!(page.master.size.height, Abs::inches(7.5));
    }
    let texts = texts(&pages);
    assert!(texts[0].starts_with("Kinematics"), "{texts:?}");
    assert!(texts[1].starts_with("Velocity"), "{texts:?}");
    assert!(texts[2].starts_with("Acceleration"), "{texts:?}");
    assert!(texts[3].starts_with("Summary"), "{texts:?}");
    assert!(texts[4].starts_with("Questions?"), "{texts:?}");
    // Speaker notes are left out of the slides' pages.
    assert!(!texts.join(" ").contains("Remind them"), "{texts:?}");
    assert!(texts[3].contains("Both are vectors"), "{texts:?}");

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
    // title's top to the body's foot.
    let body = pages.pages[1].master.body;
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
fn a_variant_that_breaks_nothing_is_a_document_of_pages() {
    let world = world("", EXAMPLE, LECTURE);
    // The notes have no `slide-break` but its initial value, `slide`: the
    // one `#slide` makes slides of them too, unless they set `none`.
    assert!(slides(&world, "notes").is_some());
    let base = "@variant notes { doc { slide-break: none; } }\n";
    let world = world_with(base, EXAMPLE, LECTURE);
    assert!(slides(&world, "notes").is_none());
    let pages = pages(&world, "notes");
    assert_eq!(pages.pages.len(), 1);
    assert_eq!(pages.pages[0].master.size.width, Abs::mm(210.0));
    assert!(texts(&pages)[0].contains("How things move."));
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
    assert_eq!(found.slides.len(), 4, "{found:#?}");
    assert_eq!(found.master, None);
    assert!(!found.slides[0].element);
    assert!(found.slides[1].element && found.slides[2].element);
    let pages = pages(&world, "slides");
    let texts = texts(&pages);
    assert_eq!(texts.len(), 4, "{texts:?}");
    assert_eq!(texts[0], "Before.");
    assert_eq!(texts[1], "First.");
    assert!(texts[2].starts_with("Second.") && texts[2].ends_with("More."));
    assert_eq!(texts[3], "After.");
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
    let sheet = "doc { slide-break: heading[level=2]; }\n";
    let text = "== One\n\nShown.\n\n#in-variant(\"notes\")[== Two\n\nHidden words.]\n\n\
                == Three\n\nAlso shown.\n";
    let world = world("", sheet, text);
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
fn a_break_inside_a_section_splits_it() {
    let sheet = "doc { slide-break: heading[level=3]; }\n";
    let text = "== Part\n\nIntro.\n\n=== A\n\nAlpha.\n\n=== B\n\nBeta.\n";
    let world = world("", sheet, text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 3, "{found:#?}");
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts, vec!["Part Intro.", "A Alpha.", "B Beta."]);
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
fn slide_break_takes_selectors() {
    let text = "== One\n\nA.\n\n== Two\n\nB.\n";
    let world = world("", "doc { slide-break: heading, slide; }\n", text);
    assert_eq!(slides(&world, "slides").unwrap().slides.len(), 2);
    assert!(messages(&world, "slides").is_empty());
    let world = world_with("", "doc { slide-break: heading strong; }\n", text);
    assert!(
        messages(&world, "slides")
            .iter()
            .any(|m| m.contains("names one element")),
        "{:?}",
        messages(&world, "slides")
    );
    let world = world_with("", "doc { slide-break: 3pt; }\n", text);
    assert!(!messages(&world, "slides").is_empty());
    // An unknown layout falls back to the first, with a warning.
    let world = world_with(
        "",
        "doc { slide-break: heading; }\nheading { slide-layout: \"Nope\"; }\n",
        text,
    );
    assert!(
        messages(&world, "slides")
            .iter()
            .any(|m| m.contains("no slide layout `Nope`")),
        "{:?}",
        messages(&world, "slides")
    );
}

#[test]
fn floats_do_not_start_slides() {
    let world = world(
        "",
        "doc { slide-break: heading, figure; }\n",
        "== One\n\nText #figure[A figure.] more text.\n\n== Two\n\nB.\n",
    );
    assert_eq!(slides(&world, "slides").unwrap().slides.len(), 2);
}

#[test]
fn a_section_that_is_split_gives_its_layout_to_its_own_slide() {
    let sheet = "slide-layout \"First\" { body: area(5%, 5%, 90%, 90%); }\n\
                 slide-layout \"Section\" { body: area(10%, 10%, 80%, 80%); }\n\
                 doc { slide-break: heading; }\n\
                 section[level=2] { slide-layout: \"Section\"; }\n";
    let text = "Opening.\n\n== Part\n\nIntro.\n\n=== A\n\nAlpha.\n";
    let world = world("", sheet, text);
    let found = slides(&world, "slides").unwrap();
    assert_eq!(found.slides.len(), 3, "{found:#?}");
    assert_eq!(found.slides[0].layout, None);
    assert_eq!(found.slides[1].layout.as_deref(), Some("Section"));
    assert_eq!(found.slides[2].layout, None);
}

#[test]
fn a_slide_of_speaker_notes_alone_does_not_join_its_neighbours() {
    let sheet = "doc { slide-break: slide; }\nfootnote { slide-role: notes; }\n";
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
    // A slide of a note alone shows nothing: the slides around it still
    // start pages of their own.
    let sheet = "doc { slide-break: heading; }\nheading[level=3] { slide-role: notes; }\n";
    let world = world("", sheet, "== One\n\nA.\n\n=== Note\n\n== Two\n\nB.\n");
    let texts = texts(&pages(&world, "slides"));
    assert_eq!(texts, vec!["One A.", "Two B."]);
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
                @variant notes { doc { slide-break: none; } }\n";
    let world = world(
        base,
        "",
        "== Title\n\nBody words.\n\n#slide[Slide words.]\n",
    );
    let notes = pages(&world, "notes");
    assert_eq!(size_of(&notes, "Body"), Abs::pt(11.0));
    assert!(size_of(&notes, "Title") < Abs::pt(30.0));
    let slides = pages(&world, "slides");
    assert_eq!(size_of(&slides, "Body"), Abs::pt(18.0));
    assert_eq!(size_of(&slides, "Title"), Abs::pt(30.0));
}

#[test]
fn slide_break_from_content_is_read() {
    // A scoped rule in content on the document.
    let text = "#rule doc { slide-break: heading; }\n\n== One\n\nA.\n\n== Two\n\nB.\n";
    let world = world("", "", text);
    let messages = messages(&world, "slides");
    let found = slides(&world, "slides");
    assert_eq!(found.map(|f| f.slides.len()), Some(2), "{messages:?}");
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
fn a_split_container_keeps_an_earlier_slide_s_layout() {
    let sheet = "slide-layout \"First\" { body: area(5%, 5%, 90%, 90%); }\n\
                 slide-layout \"Wide\" { body: area(1%, 1%, 98%, 98%); }\n\
                 doc { slide-break: heading[level=3]; }\n\
                 section[level=2] { slide-layout: \"Wide\"; }\n\
                 heading[level=3] { slide-layout: \"First\"; }\n";
    let text = "== P1\n\n=== A\n\nx\n\n== P2\n\nIntro.\n\n=== B\n\ny\n";
    let world = world("", sheet, text);
    let found = slides(&world, "slides").unwrap();
    // P1 opens the first slide; A and P2's start share the second; B the
    // third.
    assert_eq!(found.slides.len(), 3, "{found:#?}");
    assert_eq!(found.slides[1].layout.as_deref(), Some("First"));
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
