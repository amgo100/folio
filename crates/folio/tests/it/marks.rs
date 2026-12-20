//! Running marks and page furniture (SPEC §7.8, §3.2): headings and
//! elements with `running-mark: true` set marks that headers and footers
//! print with `first-mark(..)` and `last-mark(..)`, and a component's
//! furniture function fills a footer.

use ecow::{EcoString, EcoVec, eco_format};
use folio::{Fragment, FragmentItem, Page, Pages, Point, Registry, Target, World};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, FurnitureDecl, Name, PageView,
};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n";

/// A5 pages with a header and footer of their own.
const PAGE: &str = "page { page-size: A5; margin-top: 20mm; margin-bottom: 20mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                    page header { font-size: 9pt; }\npage footer { font-size: 9pt; }\n";

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A test component: a `topic` element that sets running marks, and a
/// footer function that names the page and the last topic on it.
struct Topics;

impl Component for Topics {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("topics").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut topic = ElementSchema::new(name("topic"), ElementKind::Block);
        topic.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([topic]);
        declarations.furniture = EcoVec::from([FurnitureDecl::new(name("topic-line"))]);
        declarations.stylesheet = Some("topic { running-mark: true; }\n".into());
        declarations
    }

    fn furniture(&self, function: &str, page: &PageView) -> Option<EcoString> {
        (function == "topic-line").then(|| {
            let topic = page
                .last_mark("topic")
                .map_or("no topic", |m| m.text.as_str());
            eco_format!("Sheet {} ({})", page.number, topic)
        })
    }
}

fn world(style: &str, text: &str, components: bool) -> World {
    let mut builder = World::builder();
    if components {
        let mut registry = Registry::new();
        registry.register(Topics).unwrap();
        builder = builder.components(registry);
    }
    let manifest = if components {
        format!("{MANIFEST}\n[components]\nunits = {{}}\ntopics = {{ version = \"0.0.0\" }}\n")
    } else {
        format!("{MANIFEST}\n[components]\nunits = {{}}\n")
    };
    let mut world = builder.build(&manifest, None).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

/// The text of the furniture of a page: its artifact groups' runs.
fn furniture(page: &Page) -> String {
    fn walk(fragment: &Fragment, inside: bool, out: &mut Vec<String>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, inside || group.artifact, out),
                FragmentItem::Text(run) if inside => out.push(run.text.to_string()),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&page.fragment, false, &mut out);
    out.join(" ")
}

/// The runs of a page, with their origins.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<String>) {
    for (pos, item) in &fragment.items {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, p, out),
            FragmentItem::Text(run) => out.push(run.text.to_string()),
            _ => {}
        }
    }
}

fn text_of(page: &Page) -> String {
    let mut out = Vec::new();
    runs(&page.fragment, Point::zero(), &mut out);
    out.join(" ")
}

/// Sections of different lengths, so that some pages start two and some
/// none; their paragraphs never say "Section".
fn document() -> String {
    let mut out = String::new();
    for (s, paragraphs) in [1, 9, 1, 1, 7, 2, 1].iter().enumerate() {
        out.push_str(&format!("= Section {}\n\n", s + 1));
        for p in 0..*paragraphs {
            out.push_str(&format!(
                "{}\n\n",
                format!("Words of paragraph {p}. ").repeat(14)
            ));
        }
    }
    out
}

/// The sections whose headings a page's body shows, in order.
fn headings(page: &Page) -> Vec<usize> {
    let mut body = Vec::new();
    fn walk(fragment: &Fragment, inside: bool, out: &mut Vec<String>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, inside || group.artifact, out),
                FragmentItem::Text(run) if !inside => out.push(run.text.to_string()),
                _ => {}
            }
        }
    }
    walk(&page.fragment, false, &mut body);
    let body = body.join(" ");
    body.match_indices("Section ")
        .filter_map(|(i, _)| {
            body[i + 8..]
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse().ok())
        })
        .collect()
}

#[test]
fn running_headers_show_the_section_on_every_page() {
    let world = world(
        "page header { content: first-mark(section); }\n\
         page footer { content: last-mark(heading) \" | \" page-number(); }\n",
        &document(),
        false,
    );
    let pages = pages(&world);
    assert!(pages.pages.len() >= 4, "{} pages", pages.pages.len());
    let mut current = None;
    let (mut two, mut none) = (false, false);
    for (i, page) in pages.pages.iter().enumerate() {
        let starts = headings(page);
        two |= starts.len() >= 2;
        none |= starts.is_empty();
        // The first section that starts on the page, else the one carried
        // in; the last that starts on it, else the one carried in.
        let first = starts.first().copied().or(current).unwrap();
        let last = starts.last().copied().or(current).unwrap();
        assert_eq!(
            furniture(page),
            format!("Section {first} Section {last} | {}", i + 1),
            "page {i}, headings {starts:?}"
        );
        current = Some(last);
    }
    assert!(
        two && none,
        "the document should start two sections on a page and none on another"
    );
}

#[test]
fn a_component_fills_a_footer() {
    let mut text = String::new();
    for t in 1..=4 {
        text.push_str(&format!(
            "#topics.topic[Topic {t}\n\n{}]\n\n",
            "Lines of words. ".repeat(120)
        ));
    }
    let world = world(
        "page footer { content: topic-line(); }\npage header { content: first-mark(\"topics.topic\"); }\n",
        &text,
        true,
    );
    let pages = pages(&world);
    assert!(pages.pages.len() >= 3);
    let mut last_topic = 0;
    for (i, page) in pages.pages.iter().enumerate() {
        let body = text_of(page);
        for t in 1..=4 {
            if body.contains(&format!("Topic {t}")) {
                last_topic = t;
            }
        }
        let f = furniture(page);
        assert!(
            f.contains(&format!("Sheet {} (Topic {last_topic}", i + 1)),
            "page {i}: {f:?}"
        );
    }
    // No diagnostics about the content functions.
    let diagnostics = folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics;
    assert!(
        diagnostics.iter().all(|d| !d.message.contains("content")),
        "{diagnostics:?}"
    );
}

/// A mark's text gives an inline formula's reading (D-1031-1), leaves out
/// other inline objects and keeps no-break spaces, and a mark function
/// names a valid element.
#[test]
fn mark_text_and_names() {
    let marked = world(
        "page header { content: last-mark(heading); }\n",
        "= Energy $E = m c^2$ of #qty(10, \"kg\")\n\nText.\n",
        false,
    );
    let header = furniture(&pages(&marked).pages[0]);
    assert!(!header.contains('\u{fffc}'), "{header:?}");
    assert_eq!(header, "Energy E = m c^2 of 10 kg", "{header:?}");
    let wrong = world(
        "page header { content: first-mark(\"exam.\"); }\n",
        "Text.\n",
        false,
    );
    let diagnostics = folio::compile(&wrong, Target::Pdf, None)
        .unwrap()
        .diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("names one element")),
        "{diagnostics:?}"
    );
}

/// A second component that declares `topic-line` too.
struct Rival;

impl Component for Rival {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("rival").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.furniture = EcoVec::from([FurnitureDecl::new(name("topic-line"))]);
        declarations
    }

    fn furniture(&self, _: &str, _: &PageView) -> Option<EcoString> {
        Some("Rival".into())
    }
}

/// Where two components declare a furniture function, the first
/// registered gives it, with one warning naming both.
#[test]
fn a_furniture_clash_is_reported() {
    let mut registry = Registry::new();
    registry.register(Topics).unwrap();
    registry.register(Rival).unwrap();
    let manifest = format!(
        "{MANIFEST}\n[components]\nunits = {{}}\ntopics = {{ version = \"0.0.0\" }}\n\
         rival = {{ version = \"0.0.0\" }}\n"
    );
    let mut world = World::builder()
        .components(registry)
        .build(&manifest, None)
        .unwrap();
    world
        .set_source(
            "main.fsty",
            &format!("{PAGE}page footer {{ content: topic-line(); }}\n"),
        )
        .unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    assert!(furniture(&pages(&world).pages[0]).starts_with("Sheet 1"));
    let diagnostics = folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics;
    let clashes: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.message.contains("declared by the components"))
        .collect();
    assert_eq!(clashes.len(), 1, "{diagnostics:?}");
    assert!(clashes[0].message.contains("`topics`") && clashes[0].message.contains("`rival`"));
    assert_eq!(
        clashes[0].hints[0],
        "call one by its component to choose: `topics.topic-line()` or `rival.topic-line()`"
    );
}

/// Both components of [`a_furniture_clash_is_reported`] with `footer` as
/// the footer's `content`.
fn rivals(footer: &str) -> World {
    let mut registry = Registry::new();
    registry.register(Topics).unwrap();
    registry.register(Rival).unwrap();
    let manifest = format!(
        "{MANIFEST}\n[components]\nunits = {{}}\ntopics = {{ version = \"0.0.0\" }}\n\
         rival = {{ version = \"0.0.0\" }}\n"
    );
    let mut world = World::builder()
        .components(registry)
        .build(&manifest, None)
        .unwrap();
    world
        .set_source(
            "main.fsty",
            &format!("{PAGE}page footer {{ content: {footer}; }}\n"),
        )
        .unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    world
}

/// A furniture function qualified with its component's namespace calls
/// that component's (SPEC §3.2, #882).
#[test]
fn a_qualified_furniture_call_chooses_the_component() {
    let world = rivals("rival.topic-line()");
    assert_eq!(furniture(&pages(&world).pages[0]), "Rival");
    let world = rivals("topics.topic-line() \" / \" rival.topic-line()");
    assert_eq!(
        furniture(&pages(&world).pages[0]),
        "Sheet 1 (no topic) / Rival"
    );
    let diagnostics = folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics;
    assert!(
        !diagnostics
            .iter()
            .any(|d| d.severity == folio::Severity::Error),
        "{diagnostics:?}"
    );
}

/// An unknown component, or a function the component does not declare,
/// is an error at the declaration that names close matches.
#[test]
fn a_qualified_furniture_call_that_names_nothing() {
    let errors = |footer: &str| -> Vec<String> {
        folio::compile(&rivals(footer), Target::Pdf, None)
            .unwrap()
            .diagnostics
            .iter()
            .filter(|d| d.severity == folio::Severity::Error)
            .map(|d| {
                let mut text = d.message.to_string();
                for hint in &d.hints {
                    text.push_str(" | ");
                    text.push_str(hint);
                }
                text
            })
            .collect()
    };
    assert_eq!(
        errors("rivl.topic-line()"),
        ["no component in use has the namespace `rivl` | did you mean `rival`?"]
    );
    assert_eq!(
        errors("rival.topic-lin()"),
        [
            "component `rival` declares no page-furniture function `topic-lin` | did you mean \
             `rival.topic-line()`?"
        ]
    );
    assert_eq!(
        errors("rival.topic-line(1)"),
        ["`rival.topic-line()` takes no arguments"]
    );
    // The argument that records a qualified call's component is not
    // written by hand.
    assert!(
        errors("topic-line(namespace(rival))")[0]
            .starts_with("`namespace(..)` is not a value a stylesheet writes"),
    );
    // A name close to no component's is left to the module lookup.
    assert!(errors("zzz.topic-line()")[0].starts_with("unknown module `zzz`"));
}

/// The exam's furniture follows the manifest's language where no
/// stylesheet sets `lang`, and names a question by its number, whatever
/// its numbering pattern.
#[test]
fn exam_furniture_in_polish() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"pl\"\nstyles = [\"main.fsty\"]\n\n[components]\nunits = {}\nexam = {}\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fsty",
            &format!(
                "{PAGE}question {{ numbering: \"1.\"; }}\n\
                 page footer {{ content: continuation-note() \" \" turn-over(); }}\n"
            ),
        )
        .unwrap();
    let body = "Tekst zadania, które jest długie. ".repeat(200);
    world
        .set_source("main.fol", &format!("#question[{body}]\n"))
        .unwrap();
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2);
    assert_eq!(
        furniture(&pages.pages[0]),
        "Ciąg dalszy zadania 1 na następnej stronie Proszę odwrócić kartkę"
    );
}

/// A written section sets the running mark of the heading it starts with,
/// and one without a heading sets none: its first paragraph is no heading
/// (SPEC §4.2, §7.8, #1176).
#[test]
fn a_written_section_marks_only_with_its_heading() {
    let style = "page header { content: last-mark(section); }\n";
    let world = world(
        style,
        "#section(class: \"two-col\")[= Kinematics\n\nThe motion of a ball.]\n\n\
         #section[Plain words of a section without a heading.]\n",
        false,
    );
    let header = furniture(&pages(&world).pages[0]);
    assert!(header.contains("Kinematics"), "{header}");
    assert!(!header.contains("Plain words"), "{header}");
}
