//! Page backdrops in Office files (SPEC §7.1, §11.2, §11.3, D-1637-4): in
//! Word as shapes anchored in the section's headers, in PowerPoint as
//! shapes on the slide master, or on its layouts where they differ.

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, ReportItem, Target, World};

type Parts = Vec<(String, String)>;

const PAGE: &str = "page { page-size: 200mm 300mm; margin-top: 20mm; margin-bottom: 40mm; \
                    margin-inner: 30mm; margin-outer: 20mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

fn world(target: &str, main: &str, sheet: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n[variants.a]\ntargets = [\"{target}\"]\n"
    );
    let mut world = World::builder().build(&manifest, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world
}

/// The parts of the file a build writes, which reports nothing, by name.
fn parts(world: &World, target: Target) -> Parts {
    let compiled = folio::compile(world, target, Name::new("a").as_ref()).unwrap();
    let messages: Vec<_> = compiled.diagnostics.iter().map(|d| &d.message).collect();
    assert_eq!(messages, Vec::<&ecow::EcoString>::new());
    let bytes = compiled.output.expect("the build writes a file");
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

fn part<'a>(parts: &'a Parts, name: &str) -> &'a str {
    let found = parts.iter().find(|(n, _)| n == name);
    &found.unwrap_or_else(|| panic!("no part {name}")).1
}

/// The parts whose names start with `prefix` that draw a backdrop.
fn backed(parts: &Parts, prefix: &str) -> Vec<String> {
    parts
        .iter()
        .filter(|(name, xml)| name.starts_with(prefix) && xml.contains("name=\"Folio: backdrop"))
        .map(|(name, _)| name[prefix.len()..].to_owned())
        .collect()
}

/// The elements whose backdrop the export report says is left out.
fn omitted(world: &World, target: Target) -> Vec<String> {
    let key = BuildKey {
        variant: Name::new("a"),
        version: None,
        target,
    };
    folio::export_report(world, [key]).unwrap()[0]
        .items
        .iter()
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } if property == "backdrop" => Some(element.clone()),
            _ => None,
        })
        .collect()
}

/// In Word a backdrop is shapes in the header, behind the text and placed
/// from the page's corner; a turned label is a text box whose text turns.
#[test]
fn word_draws_a_backdrop_from_the_header() {
    let world = world(
        "docx",
        "Text",
        "page { backdrop: shape(rect((10mm, 10mm), (110mm, 60mm)), class: \"plate\") \
         label((10mm, 150mm), \"Keep out\", rotate: 90deg) \
         label((190mm, 150mm), \"Keep out\", rotate: 270deg) \
         label((100mm, 290mm), \"Upside down\", rotate: 180deg); }\n\
         page backdrop shape { fill: #b4632d; stroke: none; }\n\
         page backdrop label { background: #ffffff; font-size: 8pt; }",
    );
    let parts = parts(&world, Target::Docx);
    assert_eq!(backed(&parts, "word/"), ["header1.xml"]);
    let header = part(&parts, "word/header1.xml");
    // The plate: 10mm from the left, 300 - 60mm down, 100 by 50mm.
    let plate = header.split("<wp:anchor ").nth(1).unwrap();
    assert!(plate.contains("behindDoc=\"1\""), "{plate}");
    for at in [
        "<wp:positionH relativeFrom=\"page\"><wp:posOffset>360000<",
        "<wp:positionV relativeFrom=\"page\"><wp:posOffset>8640000<",
        "<wp:extent cx=\"3600000\" cy=\"1800000\"/>",
        "name=\"Folio: backdrop shape.plate\"",
    ] {
        assert!(plate.contains(at), "no {at} in {plate}");
    }
    // Each label's text is a text box, no part of a group.
    let boxes: Vec<&str> = header
        .split("<mc:Choice Requires=\"wps\">")
        .skip(1)
        .map(|b| b.split("</mc:Choice>").next().unwrap())
        .collect();
    assert_eq!(boxes.len(), 3);
    assert!(boxes[0].contains("vert=\"vert270\""), "{}", boxes[0]);
    assert!(boxes[1].contains("vert=\"vert\""), "{}", boxes[1]);
    assert!(boxes[2].contains("rot=\"10800000\""), "{}", boxes[2]);
    assert!(boxes[0].contains("Keep out"));
    assert_eq!(omitted(&world, Target::Docx), Vec::<String>::new());
}

/// The first page and left-hand pages have headers of their own where
/// their backdrop is another, or another master's place.
#[test]
fn word_has_a_header_for_each_backdrop_of_a_section() {
    let first = world(
        "docx",
        "Text",
        "page { backdrop: shape(rect((10mm, 10mm), (20mm, 20mm))); }\n\
         page:first { backdrop: none; }",
    );
    let parts_first = parts(&first, Target::Docx);
    assert!(part(&parts_first, "word/document.xml").contains("<w:titlePg/>"));
    // A header that prints nothing takes a point of the page.
    assert!(
        part(&parts_first, "word/header1.xml").contains(
            "<w:spacing w:before=\"0\" w:after=\"0\" w:line=\"20\" w:lineRule=\"exact\"/>"
        )
    );
    assert_eq!(backed(&parts_first, "word/").len(), 1);

    // In the body of a mirrored page, a backdrop moves with the margins.
    let sides = world(
        "docx",
        "Text",
        "page { sides: two; backdrop: shape(rect((0%, 0%), (100%, 100%)), of: body); }\n\
         page backdrop shape { fill: #b4632d; stroke: none; }",
    );
    let parts_sides = parts(&sides, Target::Docx);
    assert!(part(&parts_sides, "word/settings.xml").contains("<w:evenAndOddHeaders/>"));
    assert_eq!(backed(&parts_sides, "word/").len(), 2);
    // The left edge of the body: 30mm, and 20mm on left-hand pages.
    let left = |mm: i64| {
        let at = format!(
            "<wp:positionH relativeFrom=\"page\"><wp:posOffset>{}<",
            mm * 36_000
        );
        parts_sides
            .iter()
            .filter(|(name, xml)| name.starts_with("word/header") && xml.contains(&at))
            .count()
    };
    assert_eq!((left(30), left(20)), (1, 1));
}

const DECK: &str = "doc { presentation: deck; }\n\
                    slide-layout \"One\" { body: area(5%, 20%, 90%, 70%); }\n\
                    slide-layout \"Two\" { body: area(50%, 20%, 45%, 70%); }\n";

/// A backdrop that every layout places alike is on PowerPoint's master,
/// behind its placeholders.
#[test]
fn powerpoint_draws_a_backdrop_on_the_master() {
    let world = world(
        "pptx",
        "#slide[One]\n\n#slide[Two]",
        &format!(
            "{DECK}slide-master \"m\" {{ slide-size: 200mm 150mm; \
             backdrop: shape(rect((0%, 0%), (100%, 10mm)), class: \"foot\") \
             label((195mm, 50%), \"Mechanics\", rotate: 270deg); }}\n\
             page backdrop shape {{ fill: #b4632d; stroke: none; }}"
        ),
    );
    let parts = parts(&world, Target::Pptx);
    assert_eq!(backed(&parts, "ppt/"), ["slideMasters/slideMaster1.xml"]);
    let master = part(&parts, "ppt/slideMasters/slideMaster1.xml");
    let at = |what: &str| master.find(what).unwrap_or_else(|| panic!("no {what}"));
    assert!(at("Folio: backdrop shape.foot") < at("Title Placeholder 1"));
    assert!(master.contains("<a:off x=\"0\" y=\"5040000\"/><a:ext cx=\"7200000\" cy=\"360000\"/>"));
    assert!(master.contains("vert=\"vert\""));
    // Every shape of a part has an id of its own.
    let ids: Vec<&str> = master
        .split("<p:cNvPr id=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap())
        .collect();
    let distinct: std::collections::HashSet<_> = ids.iter().collect();
    assert_eq!(distinct.len(), ids.len(), "{ids:?}");
    assert_eq!(omitted(&world, Target::Pptx), Vec::<String>::new());
}

/// A document without a `#slide`, which is one slide, has it too.
#[test]
fn powerpoint_draws_the_backdrop_of_a_document_without_slides() {
    let world = world(
        "pptx",
        "Text",
        "slide-master \"m\" { slide-size: 200mm 150mm; \
         backdrop: shape(rect((0%, 0%), (100%, 10mm))); }",
    );
    let compiled = folio::compile(&world, Target::Pptx, Name::new("a").as_ref()).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(compiled.output.unwrap().to_vec())).unwrap();
    let mut master = String::new();
    archive
        .by_name("ppt/slideMasters/slideMaster1.xml")
        .unwrap()
        .read_to_string(&mut master)
        .unwrap();
    assert!(master.contains("Folio: backdrop"));
}

/// A backdrop in the body stands elsewhere on each layout, so each layout
/// has its own.
#[test]
fn powerpoint_draws_a_backdrop_of_the_body_on_the_layouts() {
    let world = world(
        "pptx",
        "#slide[One]",
        &format!(
            "{DECK}slide-master \"m\" {{ slide-size: 200mm 150mm; \
             backdrop: shape(rect((0%, 0%), (100%, 100%)), of: body); }}\n\
             page backdrop shape {{ fill: #b4632d; stroke: none; }}"
        ),
    );
    let parts = parts(&world, Target::Pptx);
    assert_eq!(
        backed(&parts, "ppt/slideLayouts/"),
        ["slideLayout1.xml", "slideLayout2.xml"]
    );
    assert_eq!(backed(&parts, "ppt/slideMasters/"), Vec::<String>::new());
    let two = part(&parts, "ppt/slideLayouts/slideLayout2.xml");
    assert!(
        two.contains("<a:off x=\"3600000\" y=\"1080000\"/>"),
        "{two}"
    );
}

/// PowerPoint's master is every slide's: it has the backdrop of the slides
/// `page:first` leaves alone, and the first slide, which it changes, has
/// its own, here none, with the master's shapes hidden (#1638).
#[test]
fn powerpoint_gives_the_first_slide_its_own_backdrop() {
    let world = world(
        "pptx",
        "#slide[One]\n\n#slide[Two]",
        "doc { presentation: deck; }\nslide-master \"m\" { slide-size: 200mm 150mm; }\n\
         page { backdrop: shape(rect((0%, 0%), (100%, 10mm))); }\n\
         page:first { backdrop: none; }",
    );
    let parts = parts(&world, Target::Pptx);
    assert_eq!(backed(&parts, "ppt/"), ["slideMasters/slideMaster1.xml"]);
    assert!(part(&parts, "ppt/slides/slide1.xml").contains("showMasterSp=\"0\""));
    assert!(!part(&parts, "ppt/slides/slide2.xml").contains("showMasterSp"));
    assert_eq!(omitted(&world, Target::Pptx), Vec::<String>::new());
}
