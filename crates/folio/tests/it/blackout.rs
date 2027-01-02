//! Black screens (SPEC §10.1, §11.3, D-2277-1): `#blackout("3")` makes a
//! step of its slide black, and `#blackout` a whole slide. Its page shows
//! nothing, a handout leaves it out, and PowerPoint has a black slide.

use folio::{Fragment, FragmentItem, Target, World};
use folio_component::Color;

use super::support::{self, name, part};

/// The slides of a lesson and its handout, whose PowerPoint file is written
/// in mode `office`.
fn deck(office: &str, look: &str, text: &str) -> World {
    let mut world = World::new(&format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"look.fsty\"]\n\n\
         [variants.slides]\ntargets = [\"pdf\", \"pptx\"]\n\n\
         [variants.handout]\ntargets = [\"pdf\"]\nstyles = [\"handout.fsty\"]\n\n\
         [output]\noffice = \"{office}\"\n"
    ))
    .unwrap();
    world.set_source("look.fsty", look).unwrap();
    world
        .set_source("handout.fsty", "doc { presentation: handout; }\n")
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// A slide whose step 3 is black, between its steps 2 and 4, and a stop
/// before the next slide.
const LESSON: &str = "#slide[\n  == Falling balls\n\n  Which lands first?\n\n  \
    #uncover(\"2-\")[Together.]\n\n  #blackout(\"3\")\n\n  #uncover(\"4-\")[Air holds one back.]\n\n  \
    #speaker[In the drawer.]\n\n  #speaker(\"3\")[Drop them.]\n]\n\n\
    #slide[\n  #blackout\n  #speaker[Hand out the sheets.]\n]\n\n\
    #slide[\n  == Next\n\n  Gravity.\n]\n";

fn text_of(fragment: &Fragment) -> String {
    let mut out = String::new();
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => out.push_str(&text_of(group)),
            FragmentItem::Text(run) => {
                out.push_str(&run.text);
                out.push(' ');
            }
            _ => {}
        }
    }
    out
}

/// Whether a page shows nothing but its background.
fn empty(page: &Fragment) -> bool {
    let mut left = page.items.iter().skip(1);
    left.all(|(_, item)| matches!(item, FragmentItem::Group(group) if group.items.is_empty()))
}

/// The pages of a build, each its text, or `None` for an empty black one.
fn pages(world: &World, variant: &str) -> Vec<Option<String>> {
    let compiled = folio::compile(world, Target::Pdf, Some(&name(variant))).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let pages = folio::deck_pages(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap();
    (pages.pages.iter())
        .map(|page| {
            let black = page.master.background == Some(Color::BLACK);
            // Its background, and the empty place of its content.
            assert!(!black || empty(&page.fragment), "{:?}", page.fragment);
            (!black).then(|| text_of(&page.fragment))
        })
        .collect()
}

/// The XML of each slide of the PowerPoint file, and what its notes say.
fn slides(world: &World) -> Vec<(String, String)> {
    let compiled = folio::compile(world, Target::Pptx, Some(&name("slides"))).unwrap();
    assert!(
        compiled.diagnostics.iter().all(|d| !d.is_error()),
        "{:?}",
        compiled.diagnostics
    );
    let parts = support::parts(&compiled.output.expect("a PPTX build writes a file"));
    let words = |text: &str| -> String {
        let runs = text.split("<a:t>").skip(1);
        let runs: Vec<&str> = runs.filter_map(|run| run.split("</a:t>").next()).collect();
        runs.join("|")
    };
    (1..)
        .map_while(|n| {
            let slide = format!("ppt/slides/slide{n}.xml");
            let (_, slide) = parts.iter().find(|(name, _)| *name == slide)?;
            let rels = part(&parts, &format!("ppt/slides/_rels/slide{n}.xml.rels"));
            let notes = rels.split("../notesSlides/").nth(1);
            let notes = notes.and_then(|rest| rest.split('"').next());
            let notes = notes.map(|notes| words(part(&parts, &format!("ppt/notesSlides/{notes}"))));
            Some((slide.clone(), notes.unwrap_or_default()))
        })
        .collect()
}

/// Whether a PowerPoint slide shows nothing but black.
fn is_black(slide: &str) -> bool {
    let black = slide.contains("<p:bgPr><a:solidFill><a:srgbClr val=\"000000\"/>");
    if black {
        assert!(slide.contains("showMasterSp=\"0\""), "{slide}");
        assert!(!slide.contains("<p:sp>"), "{slide}");
        assert!(!slide.contains("<p:pic>"), "{slide}");
    }
    black
}

const MODES: [&str; 2] = ["editable", "match-pdf"];

#[test]
fn a_black_step_is_an_empty_black_page() {
    let world = deck("editable", "", LESSON);
    let pages = pages(&world, "slides");
    let shown: Vec<bool> = pages.iter().map(Option::is_some).collect();
    assert_eq!(shown, [true, true, false, true, false, true]);
    assert!(!pages[1].as_ref().unwrap().contains("Air"), "{pages:?}");
    assert!(pages[3].as_ref().unwrap().contains("Air"), "{pages:?}");
    let manifest = folio::deck_manifest(&world, Target::Pdf, Some(&name("slides")))
        .unwrap()
        .unwrap();
    let marks: Vec<_> = (manifest.pages.iter())
        .map(|page| (page.label.as_str(), page.step, page.black))
        .collect();
    assert_eq!(
        marks,
        [
            ("1a", 1, false),
            ("1b", 2, false),
            ("1c", 3, true),
            ("1d", 4, false),
            ("2", 1, true),
            ("3", 1, false),
        ]
    );
    let outline = folio::live::outline(&world, Some(&name("slides")))
        .unwrap()
        .unwrap();
    let black: Vec<_> = outline.slides.iter().map(|s| s.black.clone()).collect();
    assert_eq!(black, [vec![(3, Some(3))], vec![(1, None)], vec![]]);
}

#[test]
fn a_handout_has_no_black_pictures() {
    let world = deck("editable", "", LESSON);
    let text: Vec<_> = pages(&world, "handout").into_iter().flatten().collect();
    let text = text.join(" ");
    for shown in ["Which lands first?", "Air holds one back.", "Gravity."] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    for spoken in ["drawer", "sheets"] {
        assert!(!text.contains(spoken), "{text}");
    }
    for variant in ["slides", "handout"] {
        let found = folio::check_leaks(&world, Target::Pdf, Some(&name(variant)), None).unwrap();
        assert!(found.is_empty(), "{variant}: {found:?}");
    }
    // A slide that ends black is shown as it was before.
    let text = "#slide[\n  == A\n\n  One\n\n  #uncover(\"2\")[Two]\n\n  #blackout(\"3-\")\n]\n";
    let world = deck("editable", "", text);
    let text: Vec<_> = pages(&world, "handout").into_iter().flatten().collect();
    assert!(text.concat().contains("Two"), "{text:?}");
}

#[test]
fn a_flattened_slide_has_no_black_page() {
    let world = deck("editable", "slide { animation: flatten; }\n", LESSON);
    let pages = pages(&world, "slides");
    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(pages[0].as_ref().unwrap().contains("Air"), "{pages:?}");
    assert!(pages[1].as_ref().unwrap().contains("Gravity"), "{pages:?}");
}

#[test]
fn a_black_step_is_a_black_slide_in_powerpoint() {
    for office in MODES {
        let slides = slides(&deck(office, "", LESSON));
        let black: Vec<bool> = slides.iter().map(|(slide, _)| is_black(slide)).collect();
        assert_eq!(black, [false, true, false, true, false], "{office}");
        let notes: Vec<&str> = slides.iter().map(|(_, notes)| notes.as_str()).collect();
        assert_eq!(
            notes,
            [
                "In the drawer.",
                "In the drawer.|Drop them.",
                "In the drawer.",
                "Hand out the sheets.",
                "",
            ],
            "{office}"
        );
        // The clicks before it stay on the first slide, without what comes
        // after it.
        assert!(slides[0].0.contains("Together."), "{office}");
        assert!(slides[0].0.contains("<p:timing"), "{office}");
        assert!(slides[2].0.contains("Air"), "{office}");
        assert!(!slides[2].0.contains("<p:timing"), "{office}");
    }
}

#[test]
fn black_steps_side_by_side_are_a_slide_each() {
    let text = "#slide[\n  == A\n\n  #blackout(\"1\")\n  #blackout(\"3-4\")\n\n  Text.\n\n  \
                #speaker(\"4\")[Wait.]\n]\n";
    for office in MODES {
        let slides = slides(&deck(office, "", text));
        let black: Vec<bool> = slides.iter().map(|(slide, _)| is_black(slide)).collect();
        assert_eq!(black, [true, false, true, true], "{office}");
        assert_eq!(slides[3].1, "Wait.", "{office}");
    }
}

#[test]
fn a_long_slide_goes_black_once() {
    let filler = "A line of text that fills the slide.\n\n  ".repeat(40);
    let text = format!(
        "#slide[\n  == Long\n\n  {filler}\n\n  #uncover(\"2-\")[The end.]\n\n  #blackout(\"2\")\n\n  \
         #speaker(\"3\")[Three.]\n]\n"
    );
    for office in MODES {
        let slides = slides(&deck(office, "slide { slide-overflow: split; }", &text));
        let black = slides.iter().filter(|(slide, _)| is_black(slide)).count();
        assert_eq!(black, 1, "{office}");
        let last = slides.last().unwrap();
        assert!(last.0.contains("The end."), "{office}: {last:?}");
    }
}

#[test]
fn a_black_screen_has_nothing_of_the_master() {
    let look = "slide-master \"Lesson\" {\n  background: #123456;\n  \
                footer { content: \"Forces \" slide-number(); }\n}\n";
    for office in MODES {
        let world = deck(office, look, LESSON);
        let shown = pages(&world, "slides");
        assert_eq!(shown.iter().filter(|page| page.is_none()).count(), 2);
        let slides = slides(&world);
        assert!(slides[0].0.contains("Forces"), "{office}: {}", slides[0].0);
        assert!(is_black(&slides[1].0), "{office}: {}", slides[1].0);
    }
}

#[test]
fn a_black_screen_outside_a_slide_is_an_error() {
    let world = deck("editable", "", "#blackout\n\n#slide[\n  == A\n]\n");
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("slides"))).unwrap();
    let errors: Vec<_> = (compiled.diagnostics.iter())
        .filter(|d| d.is_error())
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(errors, ["`#blackout` belongs in a `#slide`"]);
}

#[test]
fn a_slide_that_never_shows_its_content_is_a_warning() {
    let warned = |blackout: &str| {
        let text = format!("#slide[\n  == A\n\n  {blackout}\n\n  Text.\n]\n");
        let world = deck("editable", "", &text);
        let compiled = folio::compile(&world, Target::Pdf, Some(&name("slides"))).unwrap();
        (compiled.diagnostics.iter()).any(|d| d.code.as_deref() == Some("black-slide"))
    };
    assert!(warned("#blackout"));
    assert!(warned("#blackout(\"1\")"));
    assert!(!warned("#blackout(\"1\") #pause"));
    assert!(!warned("#blackout(\"2\")"));
}

#[test]
fn what_only_a_black_step_shows_is_a_warning() {
    let text = "#slide[\n  == A\n\n  #uncover(\"2-\")[B]\n\n  #blackout(\"2\")\n]\n";
    let compiled = |text: &str| {
        folio::compile(
            &deck("editable", "", text),
            Target::Pdf,
            Some(&name("slides")),
        )
        .unwrap()
    };
    let warns = |text: &str| {
        let diagnostics = compiled(text).diagnostics;
        diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("black-slide"))
    };
    assert!(warns(text));
    assert!(!warns(&text.replace("\"2\")\n", "\"3\")\n")));
    // A pause with nothing but the black step after it loses nothing.
    assert!(!warns(
        "#slide[\n  == A\n\n  Text.\n\n  #pause\n\n  #blackout(\"2\")\n]\n"
    ));
    assert!(!warns(
        "#slide[\n  == A\n\n  Text. #pause #blackout(\"2\")\n]\n"
    ));
}

#[test]
fn a_step_that_shows_nothing_is_not_black_live() {
    let text = "#slide[\n  #blackout(\"1\")\n\n  #only(\"3\")[X]\n]\n";
    let world = deck("editable", "", text);
    let live = folio::live::slide(&world, Some(&name("slides")), 0)
        .unwrap()
        .unwrap();
    let black: Vec<bool> = (1..=3)
        .map(|step| live.at(step).pages[0].master.background == Some(Color::BLACK))
        .collect();
    assert_eq!(black, [true, false, false]);
}

#[test]
fn a_handout_leaves_out_a_slide_whose_numbered_steps_are_all_black() {
    let text = "#doc(title: [Lesson])\n\n#slide[\n  #blackout\n]\n\n== Part one\n\n\
                #slide[\n  == Answer\n\n  #blackout(\"1-\")\n\n  Hidden.\n]\n\n\
                #slide[\n  == Seen\n\n  Shown.\n]\n";
    let world = deck("editable", "", text);
    let pages = folio::deck_pages(&world, Target::Pdf, Some(&name("handout")))
        .unwrap()
        .unwrap();
    // The section follows the title on its page, as no slide comes before.
    let pages: Vec<_> = pages.pages.iter().map(|p| text_of(&p.fragment)).collect();
    assert!(
        pages[0].contains("Lesson") && pages[0].contains("Part one"),
        "{pages:?}"
    );
    let all = pages.concat();
    assert!(
        all.contains("Shown.") && !all.contains("Hidden."),
        "{pages:?}"
    );
}

#[test]
fn a_flattened_deck_of_black_slides_has_a_black_page() {
    let text = "#slide[\n  #blackout\n\n  == Secret\n\n  Text\n]\n";
    let world = deck("editable", "doc { animation: flatten; }\n", text);
    let pages = folio::deck_pages(&world, Target::Pdf, Some(&name("slides")))
        .unwrap()
        .unwrap();
    assert_eq!(pages.pages.len(), 1);
    assert!(empty(&pages.pages[0].fragment));
    let manifest = folio::deck_manifest(&world, Target::Pdf, Some(&name("slides")))
        .unwrap()
        .unwrap();
    assert!(manifest.pages[0].black);
}

#[test]
fn a_long_slide_goes_on_where_it_was_after_a_black_step() {
    let filler = "A line of text that fills the slide.\n\n  ".repeat(25);
    let text = format!(
        "#slide[\n  == Long\n\n  {filler}\n\n  #blackout(\"2\")\n\n  \
         #speaker(\"3\")[Three.]\n]\n"
    );
    let look = "slide { slide-overflow: split; }";
    for office in MODES {
        let slides = slides(&deck(office, look, &text));
        let black = slides
            .iter()
            .position(|(slide, _)| is_black(slide))
            .unwrap();
        assert!(black >= 2, "{office}");
        // One slide after the black one: the part shown before it.
        assert_eq!(slides.len(), black + 2, "{office}");
        let words = |at: usize| slides[at].0.matches("A line of text").count();
        assert_eq!(words(black + 1), words(black - 1), "{office}");
        assert_eq!(slides[black + 1].1, "Three.", "{office}");
    }
}

#[test]
fn what_starts_on_a_black_step_is_on_screen_after_it() {
    let filler = "A line of text that fills the slide.\n\n  ".repeat(25);
    let places = |start: &str| {
        let text = format!(
            "#slide[\n  == Long\n\n  #animate(to: 1s, {start}t => [\n    \
             #draw(unit: 1cm, alt: \"A ball\")[#shape(circle((t / 1s, 0), 0.2))]\n  ])\n\n  {filler}\n\n  \
             #blackout(\"2\")\n\n  #uncover(\"3-\")[End.]\n]\n"
        );
        let look = "slide { slide-overflow: split; }";
        let live = folio::live::slide(&deck("editable", look, &text), Some(&name("slides")), 0);
        live.unwrap().unwrap().places
    };
    let last = |places: &[(u32, usize)]| places.iter().find(|(step, _)| *step == 3).unwrap().1;
    assert_eq!(last(&places("start: on-step(2), ")), 0);
    assert!(last(&places("")) > 0);
}

#[test]
fn a_sections_bookmark_opens_its_first_page() {
    // Sections that open with a black slide, a slide of two steps and a
    // slide whose first step is black.
    let text = "= Zero\n\n#slide[== Open]\n\n\
                = A\n\n#slide[#blackout #speaker[Hand out.]]\n\n#slide[== Close]\n\n\
                = B\n\n#slide[\n  == Two\n\n  #uncover(\"2-\")[x]\n]\n\n\
                = C\n\n#slide[\n  == Late\n\n  #blackout(\"1\")\n\n  #uncover(\"2-\")[x]\n]\n";
    let world = deck("editable", "", text);
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("slides"))).unwrap();
    let pdf = compiled.output.as_ref().expect("a PDF");
    let outline = super::pdf::outline_pages(pdf);
    let manifest = folio::deck_manifest(&world, Target::Pdf, Some(&name("slides")))
        .unwrap()
        .unwrap();
    for (section, page) in manifest.sections.iter().zip([0, 1, 3, 5]) {
        assert_eq!(manifest.slides[section.first].first_page, Some(page));
        assert!(
            outline.contains(&(section.title.clone(), page)),
            "{}: {outline:?}",
            section.title
        );
    }
}
