//! Slide classes and slide-level properties (SPEC §11.3, D-1014-2):
//! `#slide(class: ..)` takes classes like any element, so `slide.recap p`
//! styles its content, and the slide element gives its slide's layout,
//! background, slide master and transition.

use std::io::{Cursor, Read};

use folio::{Abs, FragmentItem, Name, Pages, Slides, Target, World};

/// Two slide masters, `Plain` and `Wide`, and two layouts.
const SHEET: &str = "slide-master \"Wide\" {\n\
                     \x20 slide-size: 16:9;\n\
                     \x20 margin-top: 10mm;\n\
                     \x20 background: #102030;\n\
                     \x20 title { font-size: 40pt; }\n\
                     \x20 body  { font-size: 24pt; }\n\
                     }\n\
                     slide-master \"Plain\" {\n\
                     \x20 slide-size: 16:9;\n\
                     \x20 title { font-size: 32pt; }\n\
                     \x20 body  { font-size: 20pt; }\n\
                     }\n\
                     slide-layout \"Title and Content\" { title: area(5%, 5%, 90%, 15%); \
                     body: area(5%, 22%, 90%, 70%); }\n\
                     slide-layout \"Section Header\" { title: area(10%, 30%, 80%, 40%); }\n\
                     heading { slide-role: title; }\n";

fn deck_world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pdf\", \"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{SHEET}{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn variant() -> Option<Name> {
    Some(Name::new("slides").unwrap())
}

fn slides_of(world: &World) -> std::sync::Arc<Slides> {
    folio::slides(world, Target::Pdf, variant().as_ref())
        .unwrap()
        .expect("the build is a deck")
}

fn pages_of(world: &World) -> Pages {
    folio::deck_pages(world, Target::Pdf, variant().as_ref())
        .unwrap()
        .unwrap()
}

fn diagnostics(world: &World, target: Target) -> Vec<String> {
    folio::compile(world, target, variant().as_ref())
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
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

/// The fill of the shape a page draws first, behind all else, if it is
/// the size of the page, as Debug writes it.
fn background(page: &folio::Page) -> Option<String> {
    match page.fragment.items.first()? {
        (_, FragmentItem::Shape { shape, .. }) => Some(format!("{:?}", shape.fill)),
        _ => None,
    }
}

const DECK: &str = "#slide(class: \"title\")[\n  = Kinematics\n]\n\n\
                    #slide[\n  = Velocity\n\n  Velocity is the rate of change.\n]\n\n\
                    #slide(class: \"recap\")[\n  = Recap\n\n  Both are vectors.\n]\n";

#[test]
fn slide_classes_style_their_content() {
    let world = deck_world("slide.recap paragraph { font-size: 14pt; }\n", DECK);
    let pages = pages_of(&world);
    assert_eq!(size_of(&pages, "vectors"), Abs::pt(14.0));
    assert_eq!(size_of(&pages, "rate"), Abs::pt(20.0));
}

#[test]
fn the_slide_element_chooses_its_layout() {
    let world = deck_world("slide.title { slide-layout: \"Section Header\"; }\n", DECK);
    let found = slides_of(&world);
    let layouts: Vec<Option<&str>> = found.slides.iter().map(|s| s.layout.as_deref()).collect();
    assert_eq!(layouts, vec![Some("Section Header"), None, None]);
    let pages = pages_of(&world);
    let height = Abs::inches(7.5);
    let top = pages.pages[0].master.body.origin.y;
    assert!((top - height * 0.3).to_pt().abs() < 0.01, "{top:?}");
    let top = pages.pages[1].master.body.origin.y;
    assert!((top - height * 0.05).to_pt().abs() < 0.01, "{top:?}");
}

#[test]
fn slide_backgrounds_fill_their_pages() {
    let world = deck_world("slide.recap { slide-background: #ff0000; }\n", DECK);
    let found = slides_of(&world);
    assert!(found.slides[2].background.is_some());
    assert!(found.slides[0].background.is_none());
    let pages = pages_of(&world);
    // The deck's master is the last defined, `Plain`, with no background.
    assert_eq!(background(&pages.pages[0]), None);
    let fill = background(&pages.pages[2]).expect("the recap slide has a background");
    assert!(fill.contains("r: 255, g: 0, b: 0"), "{fill}");
    // A slide master's `background` fills its slides, and a slide's own
    // wins over it.
    let world = deck_world(
        "doc { slide-master: \"Wide\"; }\nslide.recap { slide-background: #ff0000; }\n",
        DECK,
    );
    let pages = pages_of(&world);
    let fill = background(&pages.pages[0]).expect("the master's background");
    assert!(fill.contains("r: 16, g: 32, b: 48"), "{fill}");
    let fill = background(&pages.pages[2]).expect("the slide's own background");
    assert!(fill.contains("r: 255, g: 0, b: 0"), "{fill}");
    let messages = diagnostics(&world, Target::Pdf);
    assert!(
        !messages
            .iter()
            .any(|m| m.contains("not shown on PDF slides")),
        "{messages:?}"
    );
}

#[test]
fn slides_choose_their_master() {
    let world = deck_world("slide.recap { slide-master: \"Wide\"; }\n", DECK);
    let found = slides_of(&world);
    assert_eq!(found.master.as_deref(), Some("Plain"));
    let masters: Vec<Option<&str>> = found.slides.iter().map(|s| s.master.as_deref()).collect();
    assert_eq!(masters, vec![Some("Plain"), Some("Plain"), Some("Wide")]);
    let pages = pages_of(&world);
    // The master's placeholders style its slides' text, and its page
    // properties and background their pages.
    assert_eq!(size_of(&pages, "rate"), Abs::pt(20.0));
    assert_eq!(size_of(&pages, "vectors"), Abs::pt(24.0));
    assert_eq!(size_of(&pages, "Velocity"), Abs::pt(32.0));
    assert_eq!(size_of(&pages, "Recap"), Abs::pt(40.0));
    assert!(background(&pages.pages[2]).is_some());
    assert!(background(&pages.pages[1]).is_none());

    // A rule on `doc` chooses the deck's master.
    let world = deck_world("doc { slide-master: \"Wide\"; }\n", DECK);
    let found = slides_of(&world);
    assert_eq!(found.master.as_deref(), Some("Wide"));
    let pages = pages_of(&world);
    assert_eq!(size_of(&pages, "rate"), Abs::pt(24.0));
    assert_eq!(size_of(&pages, "Velocity"), Abs::pt(40.0));
}

#[test]
fn a_slide_on_an_unknown_master_takes_the_decks() {
    let world = deck_world(
        "doc { slide-master: \"Wide\"; }\nslide.recap { slide-master: \"Bold\"; }\n",
        DECK,
    );
    let found = slides_of(&world);
    assert_eq!(found.slides[2].master.as_deref(), Some("Wide"));
    let pages = pages_of(&world);
    assert_eq!(size_of(&pages, "vectors"), Abs::pt(24.0));
    assert_eq!(size_of(&pages, "Recap"), Abs::pt(40.0));
}

#[test]
fn an_unknown_master_or_another_size_is_warned_of() {
    let world = deck_world("slide.recap { slide-master: \"Bold\"; }\n", DECK);
    let found = slides_of(&world);
    assert_eq!(found.slides[2].master.as_deref(), Some("Plain"));
    let messages = diagnostics(&world, Target::Pdf);
    assert!(
        messages
            .iter()
            .any(|m| m == "no slide master `Bold` is defined"),
        "{messages:?}"
    );

    let world = deck_world(
        "slide-master \"Square\" { slide-size: 4:3; }\n\
         slide-master \"Plain\" { slide-size: 16:9; }\n\
         slide.recap { slide-master: \"Square\"; }\n",
        DECK,
    );
    let pages = pages_of(&world);
    assert_eq!(pages.pages[2].master.size.width, Abs::inches(40.0 / 3.0));
    let messages = diagnostics(&world, Target::Pdf);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("has another `slide-size` than the deck's")),
        "{messages:?}"
    );
}

#[test]
fn the_slide_element_gives_its_transition() {
    let world = deck_world(
        "slide.recap { transition: wipe(from-left); duration: 400ms; }\n",
        DECK,
    );
    let found = slides_of(&world);
    assert!(found.slides[0].transition.is_none());
    let transition = found.slides[2].transition.as_ref().expect("a transition");
    assert_eq!(transition.name.as_str(), "wipe");
    assert!(transition.duration.is_some());
}

/// The parts of the PPTX build's file, by name, and its diagnostics.
fn pptx(world: &World) -> (Vec<(String, String)>, Vec<String>) {
    let compiled = folio::compile(world, Target::Pptx, variant().as_ref()).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a PPTX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let parts = (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect();
    (parts, messages)
}

fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1
}

#[test]
fn powerpoint_slides_are_on_their_masters() {
    let world = deck_world(
        "slide.recap { slide-background: #ff0000; }\n\
         slide.title { slide-master: \"Wide\"; }\n",
        DECK,
    );
    let (parts, messages) = pptx(&world);
    assert!(
        !messages.iter().any(|m| m.contains("slide master")),
        "{messages:?}"
    );
    // The deck's master, `Plain`, and `Wide`, which the first slide is on
    // (#1321), each with its layouts.
    let plain = part(&parts, "ppt/slideMasters/slideMaster1.xml");
    let wide = part(&parts, "ppt/slideMasters/slideMaster2.xml");
    assert!(plain.contains(r#"name="Plain""#), "{plain}");
    assert!(wide.contains(r#"name="Wide""#), "{wide}");
    assert!(
        wide.contains("102030") && wide.contains(r#"sz="4000""#),
        "{wide}"
    );
    let rels = part(&parts, "ppt/slides/_rels/slide1.xml.rels");
    let layout = rels
        .split("slideLayouts/slideLayout")
        .nth(1)
        .and_then(|rest| rest.split('.').next())
        .and_then(|n| n.parse::<usize>().ok())
        .expect("a layout");
    let wide_rels = part(&parts, "ppt/slideMasters/_rels/slideMaster2.xml.rels");
    assert!(
        wide_rels.contains(&format!("slideLayout{layout}.xml")),
        "{rels} {wide_rels}"
    );
    // Its title carries no size of its own: its master's title style has
    // it. A slide's own background is the slide's.
    let first = part(&parts, "ppt/slides/slide1.xml");
    let second = part(&parts, "ppt/slides/slide2.xml");
    let third = part(&parts, "ppt/slides/slide3.xml");
    assert!(
        !first.contains("<p:bg>") && !first.contains(r#"sz="4000""#),
        "{first}"
    );
    assert!(!second.contains("<p:bg>"), "{second}");
    assert!(
        third.contains("<p:bg>") && third.contains("FF0000"),
        "{third}"
    );
}

#[test]
fn powerpoint_writes_the_decks_master_first() {
    // `doc` names the first master defined, not the last.
    let world = deck_world(
        "doc { slide-master: \"Wide\"; }\n\
         slide.recap { slide-master: \"Plain\"; slide-background: #ff0000; }\n",
        DECK,
    );
    let (parts, messages) = pptx(&world);
    assert!(
        !messages.iter().any(|m| m.contains("slide master")),
        "{messages:?}"
    );
    let first = part(&parts, "ppt/slideMasters/slideMaster1.xml");
    assert!(
        first.contains(r#"name="Wide""#) && first.contains("102030"),
        "{first}"
    );
    let second = part(&parts, "ppt/slideMasters/slideMaster2.xml");
    assert!(second.contains(r#"name="Plain""#), "{second}");
    assert!(!part(&parts, "ppt/slides/slide1.xml").contains("<p:bg>"));
    let third = part(&parts, "ppt/slides/slide3.xml");
    assert!(third.contains("FF0000"), "{third}");
}

#[test]
fn a_section_header_slide_takes_its_headings_properties() {
    let world = deck_world(
        "heading[level=1] { slide-layout: \"Section Header\"; slide-background: #00ff00; \
         slide-master: \"Wide\"; }\n",
        "= Motion\n\n#slide[\n  == Velocity\n\n  The rate of change.\n]\n",
    );
    let found = slides_of(&world);
    assert_eq!(found.slides.len(), 2, "{found:#?}");
    assert_eq!(found.slides[0].master.as_deref(), Some("Wide"));
    assert_eq!(found.slides[1].master.as_deref(), Some("Plain"));
    let pages = pages_of(&world);
    let fill = background(&pages.pages[0]).expect("the heading's background");
    assert!(fill.contains("r: 0, g: 255, b: 0"), "{fill}");
    assert_eq!(background(&pages.pages[1]), None);
}
