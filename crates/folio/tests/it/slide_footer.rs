//! The `footer` of a slide master on PDF and live slides (SPEC §11.3,
//! D-2227-2): its text at the centre and the slide's number at the end, at
//! the foot of every slide, as PowerPoint's placeholders show them.

use std::io::{Cursor, Read};

use folio::{Fragment, FragmentItem, Pages, Target, World};
use folio_component::Color;

use super::support::manifest;

const STYLE: &str = "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
     slide-master \"Dark\" { slide-size: 400pt 300pt; background: #102030; \
     body { color: #ffffff; } }\n\
     slide-master \"M\" { slide-size: 400pt 300pt; body { color: #112233; }\n  \
     footer { content: field(doc.title) \" \u{b7} \" slide-number(); } }\n\
     slide-layout \"Cover\" { title: area(20%, 40%, 60%, 20%); }\n\
     slide-layout \"Text\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 22%, 90%, 60%); }\n\
     heading { slide-role: title; }\n\
     slide { slide-layout: \"Text\"; }\n\
     slide.cover { slide-layout: \"Cover\"; }\n\
     slide.dark { slide-master: \"Dark\"; }\n";

const TEXT: &str = "#doc(title: [Waves])\n\n#slide(class: \"cover\")[\n  = One\n]\n\n\
     #slide[\n  = Two\n\n  Words\n]\n\n#slide(class: \"dark\")[\n  = Three\n\n  Words\n]\n";

fn world(style: &str, text: &str) -> World {
    let manifest = manifest!("lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n");
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// [`STYLE`] with a footer that holds `content`.
fn holding(content: &str) -> String {
    let own = "field(doc.title) \" \u{b7} \" slide-number()";
    assert!(STYLE.contains(own));
    STYLE.replace(own, content)
}

fn pages(world: &World, target: Target) -> Pages {
    let found = folio::check(world, target, None).unwrap();
    assert!(found.diagnostics.is_empty(), "{:#?}", found.diagnostics);
    folio::deck_pages(world, target, None).unwrap().unwrap()
}

/// A part of a footer: its text, its left and right edges, its baseline and
/// its colour.
type Part = (String, [f64; 3], Option<Color>);

/// The parts of the footer of a page.
fn footer(pages: &Pages, page: usize) -> Vec<Part> {
    (pages.pages[page].furniture.iter())
        .filter(|part| part.part == "footer")
        .map(|part| {
            let text = part.runs.iter().map(|(text, _)| text.as_str()).collect();
            let left = part.at.x;
            let right = left + part.fragment.size.width;
            let baseline = part.at.y + part.baseline.expect("one line");
            let color = part.fragment.items.iter().find_map(|(_, item)| match item {
                FragmentItem::Text(run) => {
                    let folio_component::Paint::Solid(color) = run.fill;
                    Some(color)
                }
                _ => None,
            });
            (text, [left, right, baseline].map(|v| v.to_pt()), color)
        })
        .collect()
}

fn texts(pages: &Pages, page: usize) -> Vec<String> {
    footer(pages, page).into_iter().map(|(t, ..)| t).collect()
}

fn messages(world: &World, target: Target) -> Vec<String> {
    let found = folio::check(world, target, None).unwrap().diagnostics;
    found.iter().map(|d| d.message.to_string()).collect()
}

/// The title in the middle and the number at the right, at one height
/// whatever the slide's layout, in PDF and in live presentations.
#[test]
fn every_slide_shows_the_footer_at_one_place() {
    let world = world(STYLE, TEXT);
    for target in [Target::Pdf, Target::Live] {
        let pages = pages(&world, target);
        assert_eq!(pages.pages.len(), 3);
        let first = footer(&pages, 0);
        for page in 0..3 {
            let found = footer(&pages, page);
            let [(title, [x, right, y], _), (number, [_, end, at], _)] = found.as_slice() else {
                panic!("{found:?}");
            };
            assert_eq!(
                (title.as_str(), number),
                ("Waves", &format!("{}", page + 1))
            );
            assert!(((x + right) / 2.0 - 200.0).abs() < 0.01, "{found:?}");
            assert!((end - 380.0).abs() < 0.01, "{found:?}");
            assert!((y - at).abs() < 0.01 && (y - first[0].1[2]).abs() < 0.01);
            assert!(*y > 277.5 && *y < 292.5, "{found:?}");
        }
    }
}

/// A slide on a master without a footer shows the deck's, in the colour of
/// its own text; one with a footer of its own shows that, or nothing.
#[test]
fn a_footer_has_the_look_of_its_slides_master() {
    let plain = pages(&world(STYLE, TEXT), Target::Pdf);
    let color = |pages: &Pages, page: usize| footer(pages, page)[0].2;
    assert_eq!(color(&plain, 1), Some(Color::rgba(0x11, 0x22, 0x33, 255)));
    assert_eq!(color(&plain, 2), Some(Color::rgba(255, 255, 255, 255)));
    for (own, shown) in [("\"Recap\"", vec!["Recap"]), ("none", vec![])] {
        let style = STYLE.replace(
            "body { color: #ffffff; }",
            &format!("body {{ color: #ffffff; }} footer {{ content: {own}; }}"),
        );
        let pages = pages(&world(&style, TEXT), Target::Pdf);
        assert_eq!(texts(&pages, 1), ["Waves", "2"]);
        assert_eq!(texts(&pages, 2), shown);
    }
}

/// The footer takes text properties, and warns of what it cannot show.
#[test]
fn a_footer_takes_text_properties_alone() {
    let style = STYLE.replace("footer { ", "footer { color: #ff0000; font-size: 20pt; ");
    let found = footer(&pages(&world(&style, TEXT), Target::Pdf), 1);
    let plain = footer(&pages(&world(STYLE, TEXT), Target::Pdf), 1);
    assert_eq!(found[0].2, Some(Color::rgba(255, 0, 0, 255)));
    let width = |part: &Part| part.1[1] - part.1[0];
    assert!((width(&found[0]) / width(&plain[0]) - 20.0 / 12.0).abs() < 0.05);
    let boxed = STYLE.replace("footer { ", "footer { padding: 3pt; ");
    let found = messages(&world(&boxed, TEXT), Target::Pdf);
    assert!(
        found.len() == 1 && found[0].contains("`padding` has no effect on it"),
        "{found:?}"
    );
    let left_out = holding("\"A\" piece(\"B\") slide-number()");
    let world = world(&left_out, TEXT);
    let found = messages(&world, Target::Pdf);
    assert!(
        found.len() == 1 && found[0].contains("so this is left out of it"),
        "{found:?}"
    );
}

/// The slide master's footer takes the place of the pages' own, whose header
/// stays.
#[test]
fn the_footer_wins_over_that_of_the_pages() {
    let style = format!(
        "page header {{ content: \"Head\"; }}\npage footer {{ content: \"Foot\"; }}\n\
         page footer start {{ content: \"Left\"; }}\npage footer {{ content: none; }}\n{STYLE}"
    );
    let pages = pages(&world(&style, TEXT), Target::Pdf);
    let all: Vec<String> = (pages.pages[1].furniture.iter())
        .flat_map(|part| part.runs.iter().map(|(text, _)| text.to_string()))
        .collect();
    assert_eq!(all, ["Head", "Waves", "2"]);
}

/// Without a layout, the text ends above the footer.
#[test]
fn text_ends_above_the_footer() {
    let lines = STYLE.lines().filter(|line| !line.contains("slide-layout"));
    let style = lines.collect::<Vec<_>>().join("\n");
    let words = "Words.\n\n  ".repeat(30);
    let text = format!("#doc(title: [Waves])\n\n#slide[\n  {words}\n]\n");
    fn lowest(fragment: &Fragment, y: f64) -> f64 {
        (fragment.items.iter())
            .map(|(at, item)| match item {
                FragmentItem::Group(group) => lowest(group, y + at.y.to_pt()),
                FragmentItem::Text(run) if run.text.contains("Words") => y + at.y.to_pt(),
                _ => 0.0,
            })
            .fold(0.0, f64::max)
    }
    let foot = |style: &str| {
        let pages = folio::deck_pages(&world(style, &text), Target::Pdf, None);
        lowest(&pages.unwrap().unwrap().pages[0].fragment, 0.0)
    };
    let shown = foot(&style);
    assert!(shown > 250.0 && shown < 277.5, "{shown}");
    // One that prints nothing takes no room.
    let none = style.replace("slide-number();", "slide-number(); content: none;");
    let bare = style.replace(
        "footer { content: field(doc.title) \" \u{b7} \" slide-number(); }",
        "",
    );
    assert!(bare != style && none != style);
    assert_eq!(foot(&none), foot(&bare));
}

/// A text too long for its room breaks into lines clear of the number, on
/// the slide.
#[test]
fn a_long_footer_stays_clear_of_the_number() {
    let text = TEXT.replace("[Waves]", &format!("[{}]", "Waves and sound ".repeat(8)));
    let world = world(
        &holding("field(doc.title) \" - Slide \" slide-number()"),
        &text,
    );
    let pages = folio::deck_pages(&world, Target::Pdf, None)
        .unwrap()
        .unwrap();
    let parts: Vec<[f64; 4]> = (pages.pages[1].furniture.iter())
        .map(|part| {
            let (at, size) = (part.at, part.fragment.size);
            [at.x, at.x + size.width, at.y, at.y + size.height].map(|v| v.to_pt())
        })
        .collect();
    let [text, number] = parts.as_slice() else {
        panic!("{parts:?}");
    };
    assert!(
        text[1] < number[0] && text[0] > 400.0 - number[0],
        "{parts:?}"
    );
    assert!((text[0] + text[1] - 400.0).abs() < 20.0, "{parts:?}");
    assert!(text[3] - text[2] > 24.0 && text[3] <= 300.0, "{parts:?}");
}

/// A field the slide lacks leaves no separator behind where the number
/// stood, as in PowerPoint.
#[test]
fn a_missing_field_leaves_no_separator() {
    for content in [
        "field(doc.title) \" \u{b7} \" field(slide.unit) \" \u{b7} \" slide-number()",
        "field(slide.unit) \" \u{b7} \" slide-number() \" \u{b7} \" field(doc.title)",
    ] {
        let world = world(&holding(content), TEXT);
        let shown = pages(&world, Target::Pdf);
        assert_eq!(texts(&shown, 1), ["Waves", "2"], "{content}");
        assert_eq!(placeholders(&world), ["Waves", "2"], "{content}");
    }
    // An empty one neither.
    let text = TEXT.replace("#slide[\n  = Two", "#slide(unit: \"\")[\n  = Two");
    let content = "field(slide.unit) \" | \" slide-number() \" | \" field(doc.title)";
    let shown = pages(&world(&holding(content), &text), Target::Pdf);
    assert_eq!(texts(&shown, 1), ["Waves", "2"]);
}

/// The slide's fields and the deck's sections in a footer are each slide's,
/// and a slide that sets a token has the footer in it.
#[test]
fn a_footer_reads_its_slide() {
    let style = holding("field(slide.unit) \" \" page-count() \" | \" slide-number()")
        .replace("footer { ", "footer { color: $ink; ");
    let style = format!("$ink: #000000;\n{style}slide.red {{ $ink: #ff0000; }}\n");
    let text = "#slide(unit: \"Optics\")[\n  = One\n]\n\n\
                #slide(class: \"red\", unit: \"Heat\")[\n  = Two\n]\n";
    let pages = pages(&world(&style, text), Target::Pdf);
    assert_eq!(texts(&pages, 0), ["Optics 2", "1"]);
    assert_eq!(texts(&pages, 1), ["Heat 2", "2"]);
    assert_eq!(footer(&pages, 0)[0].2, Some(Color::rgba(0, 0, 0, 255)));
    assert_eq!(footer(&pages, 1)[0].2, Some(Color::rgba(255, 0, 0, 255)));
}

/// The text of a slide's footer and slide-number placeholders in the
/// PowerPoint file.
fn placeholders(world: &World) -> Vec<String> {
    let found = folio::compile(world, Target::Pptx, None).unwrap();
    let bytes = found.output.expect("a PPTX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut xml = String::new();
    let mut slide = archive.by_name("ppt/slides/slide2.xml").unwrap();
    slide.read_to_string(&mut xml).unwrap();
    (xml.split("<p:sp>").skip(1))
        .filter(|sp| sp.contains("type=\"ftr\"") || sp.contains("type=\"sldNum\""))
        .map(|sp| {
            (sp.split("<a:t>").skip(1))
                .map(|t| t.split("</a:t>").next().unwrap())
                .collect()
        })
        .collect()
}

#[test]
fn pdf_and_powerpoint_divide_a_footer_alike() {
    for content in [
        "field(doc.title) \" \u{b7} \" slide-number()",
        "slide-number() \" | \" field(doc.title)",
        "\"Slide \" slide-number() \" of \" page-count()",
        "\"Unit 3-4 - Slide \" slide-number() \" of \" page-count() \" - 12/27\"",
        "field(doc.title) \"  \" slide-number() \"  \" field(doc.title)",
        "\"A \u{2013} B \u{2013} \" slide-number() \" \u{2013} C\"",
        "field(doc.title) \" - page \" page-number() \"/\" page-count()",
        "\"Only words\"",
        "slide-number()",
        "\" - \" slide-number() \" - \"",
        "\"A \" page-count() \" - \" slide-number()",
        "\"A\" \" \u{b7} \" \"B \" slide-number() \" \" \"C\" \" | \" \"D\"",
    ] {
        let world = world(&holding(content), TEXT);
        let shown = pages(&world, Target::Pdf);
        assert_eq!(texts(&shown, 1), placeholders(&world), "{content}");
    }
}
