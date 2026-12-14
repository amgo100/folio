//! Handouts (SPEC §10.4, D-1014-6, D-1014-7): a build whose `presentation`
//! is `handout` is a document of pages, each slide a picture of its last
//! step, laid out by the deck of the handout, followed by its handout
//! notes.

use folio::{Fragment, FragmentItem, Name, Pages, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en\"\nstyles = [\"styles/deck.fsty\"]\n\n\
                        [variants.deck]\ntargets = [\"pdf\"]\n\n\
                        [variants.handout]\ntargets = [\"pdf\", \"docx\"]\n\
                        styles = [\"styles/handout.fsty\"]\n\n\
                        [numbering-groups.lesson]\nvariants = [\"deck\", \"handout\"]\n\
                        shared-counters = [\"figure\"]\n";

const DECK: &str = "slide-master \"M\" { slide-size: 16:9; title { font-size: 30pt; } \
                    body { font-size: 20pt; } }\n\
                    doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                    heading { slide-role: title; }\n\
                    footnote { slide-role: notes; }\n\
                    figure { numbering: \"1\"; }\n";

const HANDOUT: &str = "doc { presentation: handout; }\n\
                       page { page-size: A4; margin-inner: 20mm; margin-outer: 20mm; }\n";

const TEXT: &str = "#doc(title: [Forces])\n\n\
                    #slide[\n  == Balanced forces\n\n  First point. #pause\n\n  Second point.\n\n  \
                    #only(\"1\")[Only on step one.]\n\n  \
                    #only(\"1\", handout: \"keep\")[Kept on the handout.]#footnote[Speaker words.]\n]\n\n\
                    #figure(caption: [A note's figure.])[Drawn.]\n\n\
                    Handout words.\n\n\
                    #slide[\n  == Figures\n\n  #figure(caption: [On the slide.])[Shown.]\n]\n";

fn world(handout: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/deck.fsty", DECK).unwrap();
    world
        .set_source("styles/handout.fsty", &format!("{HANDOUT}{handout}"))
        .unwrap();
    world.set_source("main.fol", TEXT).unwrap();
    world
}

fn variant(name: &str) -> Option<Name> {
    Some(Name::new(name).unwrap())
}

fn pages(world: &World, name: &str) -> Pages {
    folio::pages(world, Target::Pdf, variant(name).as_ref())
        .unwrap()
        .unwrap()
}

fn messages(world: &World, name: &str) -> Vec<String> {
    folio::compile(world, Target::Pdf, variant(name).as_ref())
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

/// The text a fragment shows, its runs joined by spaces.
fn text(fragment: &Fragment) -> String {
    fn walk(fragment: &Fragment, out: &mut Vec<String>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => out.push(run.text.to_string()),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(fragment, &mut out);
    out.join(" ").replace('\u{a0}', " ")
}

/// The pictures of slides on a page: the groups of the size of a 16:9
/// slide, outermost first.
fn pictures(fragment: &Fragment) -> Vec<&Fragment> {
    let mut out = Vec::new();
    for (_, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            let ratio = group.size.width.to_pt() / group.size.height.to_pt();
            let holds = group
                .items
                .iter()
                .any(|(_, i)| matches!(i, FragmentItem::Text(_) | FragmentItem::Group(_)));
            if (ratio - 16.0 / 9.0).abs() < 1e-6 && holds {
                out.push(group);
            } else {
                out.extend(pictures(group));
            }
        }
    }
    out
}

#[test]
fn a_handout_shows_each_slide_at_its_last_step_with_its_notes() {
    let world = world("");
    assert!(
        folio::slides(&world, Target::Pdf, variant("handout").as_ref())
            .unwrap()
            .is_none()
    );
    let pages = pages(&world, "handout");
    // The first slide opens the deck, on the page of the title; the second
    // starts a page.
    assert_eq!(pages.pages.len(), 2);
    let first = text(&pages.pages[0].fragment);
    assert!(first.starts_with("Forces"), "{first}");
    let slides = pictures(&pages.pages[0].fragment);
    assert_eq!(slides.len(), 1);
    let slide = text(slides[0]);
    // Its last step, with what `handout: keep` keeps, and no speaker notes.
    assert!(slide.contains("Second point."), "{slide}");
    assert!(slide.contains("Kept on the handout."), "{slide}");
    assert!(!slide.contains("Only on step one."), "{slide}");
    assert!(!first.contains("Speaker words."), "{first}");
    // At the width of the body's lines.
    let body = pages.pages[0].master.body.size.width;
    assert!((slides[0].size.width - body).to_pt().abs() < 1e-6);
    // Its handout notes follow it.
    assert!(first.ends_with("Handout words."), "{first}");
    let messages = messages(&world, "handout");
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("this content shows on step 1 of its slide only")),
        "{messages:?}"
    );
}

#[test]
fn the_slides_of_a_handout_number_as_the_handout_does() {
    let world = world("");
    let pages = pages(&world, "handout");
    // The figure in the handout notes is the first: the slide's is the
    // second, on its picture too.
    let first = text(&pages.pages[0].fragment);
    assert!(first.contains("Figure 1:"), "{first}");
    let slide = text(pictures(&pages.pages[1].fragment)[0]);
    assert!(slide.contains("Figure 2:"), "{slide}");
}

#[test]
fn a_stylesheet_sizes_a_handouts_slides_and_their_breaks() {
    let world = world("slide { width: 50%; break-before: auto; }\n");
    let pages = pages(&world, "handout");
    assert_eq!(pages.pages.len(), 1);
    let slides = pictures(&pages.pages[0].fragment);
    assert_eq!(slides.len(), 2);
    let body = pages.pages[0].master.body.size.width;
    assert!((slides[0].size.width - body * 0.5).to_pt().abs() < 1e-6);
    let messages = messages(&world, "handout");
    assert!(
        !messages.iter().any(|m| m.contains("`width`")),
        "{messages:?}"
    );
}

#[test]
fn a_handout_passes_the_leak_check() {
    let world = world("");
    assert!(folio::checks_leaks_by_default(&world));
    let found = folio::check_leaks(&world, Target::Pdf, variant("handout").as_ref(), None).unwrap();
    assert_eq!(found, []);
    let pdf = folio::compile(&world, Target::Pdf, variant("handout").as_ref())
        .unwrap()
        .output
        .unwrap();
    let extracted = folio_pdf::extract_text(&pdf).unwrap();
    let text = extracted.pages.join(" ");
    assert!(text.contains("Handout words."), "{text}");
    assert!(text.contains("Kept on the handout."), "{text}");
    assert!(!text.contains("Speaker words."), "{text}");
    assert!(!extracted.strings.iter().any(|s| s.contains("Speaker")));
}

#[test]
fn a_slides_description_shows_only_what_its_picture_shows() {
    let mut world = world("");
    world
        .set_source(
            "main.fol",
            "#slide[\n  #only(\"1\")[== Secret title]\n\n  #uncover(\"2\")[Shown.]\n]\n\n\
             #slide[\n  == Open #only(\"1\")[hidden] title\n\n  #uncover(\"2\")[More.]\n]\n",
        )
        .unwrap();
    let pdf = folio::compile(&world, Target::Pdf, variant("handout").as_ref())
        .unwrap()
        .output
        .unwrap();
    let extracted = folio_pdf::extract_text(&pdf).unwrap();
    let strings = extracted.strings.join(" ");
    assert!(!strings.contains("Secret"), "{strings}");
    assert!(!strings.contains("hidden"), "{strings}");
    assert!(strings.contains("Slide 1"), "{strings}");
    assert!(strings.contains("Open title"), "{strings}");
}

#[test]
fn a_reference_in_handout_notes_links_to_a_label_on_a_slide() {
    // The slide's figure is drawn in the slide's picture, where its
    // destination stands, so the handout's reference to it is a link.
    let mut world = world("");
    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\n\
             #slide[\n  == Figures\n\n  #figure(caption: [On the slide.])[Shown.] <fig-slide>\n]\n\n\
             See @fig-slide.\n",
        )
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, variant("handout").as_ref()).unwrap();
    let pdf = compiled.output.expect("a PDF build writes a file");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("(fig-slide)"), "no destination: {text}");
    assert_eq!(text.matches("/Subtype/Link").count(), 1, "{text}");
}

#[test]
fn page_references_in_a_handout_show_the_handouts_pages() {
    // A note's reference to a heading outside the slides, and a slide's,
    // both show the handout's page of it, with no warning from the deck,
    // whose pages do not hold the heading.
    let mut world = world("");
    world
        .set_source(
            "main.fol",
            "#doc(title: [Pages])\n\n\
             #slide[\n  == First\n\n  Text.\n]\n\n\
             #slide[\n  == Second\n\n  Back to #ref(<intro>, form: \"page\").\n]\n\n\
             = Introduction <intro>\n\n\
             On #ref(<intro>, form: \"page\").\n",
        )
        .unwrap();
    let found = messages(&world, "handout");
    assert!(found.iter().all(|m| !m.contains("intro")), "{found:?}");
    let compiled = folio::compile(&world, Target::Pdf, variant("handout").as_ref()).unwrap();
    let pdf = compiled.output.expect("a PDF build writes a file");
    let text = folio_pdf::extract_text(&pdf).unwrap().pages.join(" ");
    assert!(text.contains("On page 2."), "{text}");
    assert!(text.contains("Back to page 2."), "{text}");
}

#[test]
fn width_on_the_slides_of_a_deck_is_warned_of() {
    // Only a handout sizes its slides by `width`; a deck's are as large
    // as their master makes them.
    let mut world = world("slide { width: 60%; }\n");
    world
        .set_source(
            "styles/deck.fsty",
            &format!("{DECK}slide {{ width: 60%; }}\n"),
        )
        .unwrap();
    let deck = messages(&world, "deck");
    assert!(
        deck.iter()
            .any(|m| m.contains("`width` is not implemented yet for `slide`")),
        "{deck:?}"
    );
    let handout = messages(&world, "handout");
    assert!(
        handout.iter().all(|m| !m.contains("`width`")),
        "{handout:?}"
    );
}

#[test]
fn a_word_handout_shows_each_slide_as_a_picture_with_its_notes() {
    // SPEC §11.2: each slide a picture of its last step, as the PDF
    // handout draws it, described by its title, and its handout notes as
    // paragraphs after it.
    let world = world("");
    let compiled = folio::compile(&world, Target::Docx, variant("handout").as_ref()).unwrap();
    let found: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        found
            .iter()
            .all(|m| !m.contains("slides of a handout") && !m.contains("laid out")),
        "{found:?}"
    );
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut document = String::new();
    let mut media = 0;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        if name.starts_with("word/media/") && name.ends_with(".svg") {
            media += 1;
            // A picture of the slide's text, not an empty frame.
            let mut svg = String::new();
            std::io::Read::read_to_string(&mut file, &mut svg).unwrap();
            assert!(svg.matches("<path").count() > 10, "{name}: {svg}");
        }
        if name == "word/document.xml" {
            std::io::Read::read_to_string(&mut file, &mut document).unwrap();
        }
    }
    // Two slides, each its own picture.
    assert_eq!(media, 2, "{document}");
    assert_eq!(document.matches("<pic:pic").count(), 2, "{document}");
    assert!(document.contains("descr=\"Balanced forces\""), "{document}");
    assert!(document.contains("descr=\"Figures\""), "{document}");
    // The notes are text; what is on the slides is only in the pictures.
    assert!(document.contains("Handout words."), "{document}");
    assert!(!document.contains("Second point."), "{document}");
    // The handout passes the leak check.
    let leaks =
        folio::check_leaks(&world, Target::Docx, variant("handout").as_ref(), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:?}");
}
