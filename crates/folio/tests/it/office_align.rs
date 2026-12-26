//! `align-content` in Word and PowerPoint (SPEC §7.2, §11.2, §11.3, #1634,
//! D-1634-2): the program's own setting where the box is an Office object
//! (a placeholder, a text box, a cell), and Folio's measured place, listed
//! in the export report, elsewhere.

use std::io::{Cursor, Read};

use folio::{BuildKey, DirectReason, Name, ReportItem, Target, World};

const ELEMENTS: &str = "#element card() {\n  kind: block\n  body: blocks\n}\n\n";

const DECK: &str = "slide-master \"M\" { slide-size: 400pt 300pt; }\n\
                    slide-layout \"L\" { title: area(5%, 5%, 90%, 15%); \
                    body: area(5%, 20%, 90%, 70%); }\n\
                    heading { slide-role: title; }\n";

fn world(target: &str, style: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n[variants.a]\ntargets = [\"{target}\"]\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let base = "doc { font: \"Source Serif 4\"; font-size: 11pt; }\n";
    world
        .set_source("styles/main.fsty", &format!("{base}{style}"))
        .unwrap();
    world
        .set_source("main.fol", &format!("{ELEMENTS}{text}"))
        .unwrap();
    world
}

/// The text of the parts of the compiled file whose names start with
/// `prefix`, joined.
fn parts(world: &World, target: Target, prefix: &str) -> String {
    let compiled = folio::compile(world, target, Name::new("a").as_ref()).unwrap();
    let bytes = compiled
        .output
        .unwrap_or_else(|| panic!("{:#?}", compiled.diagnostics));
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut out = String::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let name = file.name().unwrap_or_default().into_owned();
        if name.starts_with(prefix) && name.ends_with(".xml") {
            file.read_to_string(&mut out).unwrap();
        }
    }
    out
}

/// What the export report says of `align-content` beyond direct formatting
/// of a cell: `fixed` or `left out`, with the element and how often.
fn report(world: &World, target: Target) -> Vec<(&'static str, String, u32)> {
    let key = BuildKey {
        variant: Name::new("a"),
        version: None,
        target,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let items = reports[0].items.iter();
    items
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property,
                element,
                count,
                ..
            } if property == "align-content" => Some(("left out", element.clone(), *count)),
            ReportItem::Direct {
                property,
                element,
                reason: DirectReason::FixedPlace,
                count,
                ..
            } if property == "align-content" => Some(("fixed", element.clone(), *count)),
            _ => None,
        })
        .collect()
}

fn slide(style: &str, body: &str) -> (String, Vec<(&'static str, String, u32)>) {
    let world = world(
        "pptx",
        &format!("{DECK}{style}"),
        &format!("#slide[\n  = Title\n\n{body}\n]\n"),
    );
    (
        parts(&world, Target::Pptx, "ppt/slides/slide"),
        report(&world, Target::Pptx),
    )
}

const GRID: &str = "#grid[\n#cell[One\n\ntwo\n\nthree]\n#cell[Beside]\n]\n";

#[test]
fn powerpoint_anchors_text_alone_on_its_slide() {
    let (plain, _) = slide("", "  Content");
    assert!(!plain.contains("anchor="), "{plain}");
    for (value, anchor) in [("center", "ctr"), ("end", "b")] {
        let (xml, report) = slide(
            &format!("slide {{ align-content: {value}; }}\n"),
            "  Content",
        );
        assert_eq!(
            xml.matches(&format!("anchor=\"{anchor}\"")).count(),
            1,
            "{xml}"
        );
        assert!(report.is_empty(), "{report:?}");
    }
}

#[test]
fn powerpoint_text_beside_placed_content_stands_where_layout_sets_it() {
    let body = format!("  Content\n\n{GRID}");
    let (xml, report) = slide("slide { align-content: center; }\n", &body);
    assert!(!xml.contains("anchor=\"ctr\""), "{xml}");
    assert_eq!(report, [("fixed", "slide".to_owned(), 1)]);
    // Steps that hold different paragraphs as well.
    let steps = "  Content\n\n  #only(\"2-\")[Second]";
    let (xml, report) = slide("slide { align-content: center; }\n", steps);
    assert!(!xml.contains("anchor=\"ctr\""), "{xml}");
    assert_eq!(report, [("fixed", "slide".to_owned(), 1)]);
    // What a later step places beside it, on every step.
    let body = format!("  Content\n\n  #pause\n\n{GRID}");
    let (xml, _) = slide("slide { align-content: center; }\n", &body);
    assert!(!xml.contains("anchor=\"ctr\""), "{xml}");
}

#[test]
fn powerpoint_anchors_cells_and_leaves_out_a_blocks_room() {
    let (xml, report) = slide("cell { align-content: center; }\n", GRID);
    assert_eq!(xml.matches("anchor=\"ctr\"").count(), 2, "{xml}");
    assert!(report.is_empty(), "{report:?}");
    let style = "card { min-height: 90pt; align-content: end; }\n";
    let (xml, report) = slide(style, "  #card[Inside]\n\n  #pause\n\n  After");
    assert!(!xml.contains("anchor="), "{xml}");
    assert_eq!(report, [("left out", "project.card".to_owned(), 1)]);
}

#[test]
fn word_places_a_cells_content_by_its_own_setting() {
    for (value, set) in [("center", "center"), ("end", "bottom")] {
        let style = format!("cell {{ align-content: {value}; }}\n");
        let world = world("docx", &style, GRID);
        let xml = parts(&world, Target::Docx, "word/document");
        let written = format!("<w:vAlign w:val=\"{set}\"/>");
        assert_eq!(xml.matches(&written).count(), 2, "{xml}");
        assert!(report(&world, Target::Docx).is_empty());
    }
}

/// The exactly sized empty paragraphs of a document: where each stands in
/// `xml`, its height in twentieths of a point, and its properties.
fn kept(xml: &str) -> Vec<(usize, u32, String)> {
    xml.match_indices("w:lineRule=\"exact\"")
        .map(|(at, _)| {
            let start = xml[..at].rfind("<w:pPr>").unwrap();
            let end = at + xml[at..].find("</w:pPr>").unwrap();
            let line = xml[..at].rfind("w:line=\"").unwrap() + 8;
            let height = xml[line..line + xml[line..].find('"').unwrap()].parse();
            (at, height.unwrap(), xml[start..end].to_owned())
        })
        .collect()
}

const CARD: &str = "paragraph { space-before: 0pt; space-after: 0pt; }\n\
                    card { min-height: 200pt; space-before: 9pt; space-after: 7pt; ";

fn card(align: &str, text: &str) -> (World, String, Vec<(&'static str, String, u32)>) {
    let world = world("docx", &format!("{CARD}align-content: {align}; }}\n"), text);
    let xml = parts(&world, Target::Docx, "word/document");
    let report = report(&world, Target::Docx);
    (world, xml, report)
}

/// The space on a `side` of a paragraph of the properties `format`, its
/// own or its style's, in twentieths of a point.
fn side(world: &World, format: &str, side: &str) -> Option<u32> {
    let value = |text: &str, name: &str| {
        let at = text.find(name)? + name.len();
        Some(text[at..].split('"').next()?.to_owned())
    };
    let name = format!("w:{side}=\"");
    let space = value(format, &name).or_else(|| {
        let style = value(format, "<w:pStyle w:val=\"")?;
        let styles = parts(world, Target::Docx, "word/styles");
        let at = styles.find(&format!("w:styleId=\"{style}\""))?;
        value(styles[at..].split("</w:style>").next()?, &name)
    });
    space?.parse().ok()
}

#[test]
fn word_places_a_blocks_content_by_measured_space() {
    let text = "Before\n\n#card[Inside]\n\nAfter\n";
    let (world, xml, centred) = card("center", text);
    let inside = xml.find("Inside").unwrap();
    let rooms = kept(&xml);
    let [(above, high, top), (below, low, foot)] = rooms.as_slice() else {
        panic!("{rooms:?}");
    };
    assert!(*above < inside && inside < *below);
    assert!(*high > 1600 && *high < 2000, "{high}");
    assert!(high.abs_diff(*low) <= 1, "{high} {low}");
    // The block's own spaces stand outside its box, which stays whole.
    assert!(
        side(&world, top, "before") == Some(180) && top.contains("w:keepNext"),
        "{top}"
    );
    assert_eq!(side(&world, foot, "after"), Some(140), "{foot}");
    assert_eq!(centred, [("fixed", "project.card".to_owned(), 1)]);
    let (_, xml, _) = card("end", text);
    let rooms = kept(&xml);
    assert_eq!(rooms.len(), 1, "{rooms:?}");
    assert!(rooms[0].1.abs_diff(high + low) <= 1, "{rooms:?}");
    let (_, xml, start) = card("start", text);
    assert!(start.is_empty() && kept(&xml).is_empty(), "{start:?}");
}

#[test]
fn word_keeps_the_room_around_tables_and_past_notes() {
    let (_, xml, _) = card("center", &format!("#card[\n{GRID}]\n\nAfter\n"));
    let rooms = kept(&xml);
    assert_eq!(rooms.len(), 2, "{rooms:?}");
    assert!(rooms[0].0 < xml.find("<w:tbl>").unwrap());
    assert!(rooms[1].0 > xml.rfind("</w:tbl>").unwrap());
    let (world, xml, _) = card("center", "#card[Inside#footnote[A note]]\n\nAfter\n");
    assert_eq!(kept(&xml).len(), 2);
    assert_eq!(side(&world, &kept(&xml)[1].2, "after"), Some(140), "{xml}");
}

#[test]
fn word_drops_the_spaces_at_the_edges_of_aligned_content() {
    let text = "#card[Inside\n\nBelow]\n\nAfter\n";
    let heights = |spaces: &str| {
        let style = format!("{CARD}align-content: center; }}\nparagraph {{ {spaces} }}\n");
        let world = world("docx", &style, text);
        let xml = parts(&world, Target::Docx, "word/document");
        let of = |word: &str| {
            let at = xml.find(word).unwrap();
            xml[xml[..at].rfind("<w:p>").unwrap()..at].to_owned()
        };
        let edges = (
            side(&world, &of("Inside"), "before"),
            side(&world, &of("Below"), "after"),
        );
        assert_eq!(edges.0.unwrap_or(0), 0, "{xml}");
        assert_eq!(edges.1.unwrap_or(0), 0, "{xml}");
        kept(&xml).iter().map(|k| k.1).sum::<u32>()
    };
    // The space between the two is content; those at the edges are not.
    let plain = heights("space-before: 0pt; space-after: 0pt;");
    let spaced = heights("space-before: 12pt; space-after: 12pt;");
    assert!(plain.abs_diff(spaced + 240) <= 2, "{plain} {spaced}");
}

#[test]
fn word_places_a_blocks_own_text_a_table_and_ruled_lines() {
    let style = "banner, grid, card { min-height: 90pt; align-content: end; }\n\
                 card { rule-lines: 2; rule-spacing: 20pt; }\n\
                 paragraph { space-before: 0pt; space-after: 0pt; }\n";
    let element = "#element banner() {\n  kind: block\n  body: inline\n}\n\n";
    let first = |text: &str| {
        let world = world("docx", style, &format!("{element}{text}"));
        let xml = parts(&world, Target::Docx, "word/document");
        assert_eq!(report(&world, Target::Docx).len(), 1);
        kept(&xml)[0].1
    };
    let banner = first("#banner[Inside]\n");
    assert!(banner > 1300 && banner < 1400, "{banner}");
    let grid = first("#grid[\n#cell[Inside]\n]\n");
    assert!(grid > 1000 && grid < 1400, "{grid}");
    let ruled = first("#card[Inside]\n");
    assert!(ruled.abs_diff(banner - 800) <= 60, "{ruled} {banner}");
    // One already as tall has no room.
    let long = "Word ".repeat(900);
    let world = world("docx", style, &format!("{element}#banner[{long}]\n"));
    assert!(report(&world, Target::Docx).is_empty());
}

#[test]
fn word_places_the_content_of_a_header() {
    let style = "card { background: #eeeeee; padding: 20pt; }\n\
                 card header { min-height: 60pt; align-content: center; }\n\
                 render card { header: strong(\"Head\"); body: slot(); }\n";
    let world = world("docx", style, "#card[Inside]\n");
    let xml = parts(&world, Target::Docx, "word/document");
    let rooms = kept(&xml);
    assert_eq!(rooms.len(), 2, "{xml}");
    assert!(rooms[0].0 < xml.find("Head").unwrap());
    assert_eq!(report(&world, Target::Docx).len(), 1);
}
