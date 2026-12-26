//! Boxes that templates draw, in PowerPoint (SPEC §5.3, §7.8, §11.3, D-2061-1,
//! D-2061-2): shapes behind the text that stands in them, in the header and
//! the body of an element, in a grid's cell and in a slide's header.

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, ReportItem, Severity, Target, World};
use folio_ooxml::content::EMU_PER_PT;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                        [variants.a]\ntargets = [\"pptx\", \"pdf\"]\n";

const DECLS: &str = "#element card(title: content) {\n  kind: block\n  body: blocks\n}\n\n";

const STYLES: &str = "doc { font: \"Source Serif 4\"; font-size: 12pt; presentation: deck; }\n\
                      slide-master \"M\" { slide-size: 400pt 300pt; }\n\
                      slide-layout \"L\" { body: area(5%, 10%, 90%, 85%); }\n";

const PACKAGE: &str = "[package]\nname = \"@school/theme\"\nversion = \"0.1.0\"\n\
                       folio-component = \"1\"\nedition = \"2027\"\nentry = \"lib.fol\"\n\
                       style = \"theme.fsty\"\n";

fn world(styles: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let styles = format!("{STYLES}{styles}");
    world.set_source("main.fsty", &styles).unwrap();
    let main = format!("{DECLS}#slide[\n{text}\n]\n");
    world.set_source("main.fol", &main).unwrap();
    world
}

/// The one slide of the deck.
fn slide(world: &World) -> String {
    let compiled = folio::compile(world, Target::Pptx, Name::new("a").as_ref()).unwrap();
    let errors = compiled.diagnostics.iter();
    let errors: Vec<_> = errors.filter(|d| d.severity == Severity::Error).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let bytes = compiled.output.expect("a deck");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut out = String::new();
    let mut part = archive.by_name("ppt/slides/slide1.xml").unwrap();
    part.read_to_string(&mut out).unwrap();
    out
}

/// What the export report says is left out: the property and its element.
fn left_out(world: &World) -> Vec<(String, String)> {
    let key = BuildKey {
        variant: Name::new("a"),
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let items = reports[0].items.iter();
    items
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } => Some((property.clone(), element.clone())),
            _ => None,
        })
        .collect()
}

/// A shape of the slide: where, in points, its fill, its insets at the left
/// and the top, in points, and its text.
#[derive(Debug, Clone, PartialEq)]
struct Shape {
    at: [f64; 4],
    fill: Option<String>,
    insets: [f64; 2],
    text: String,
}

fn shapes(slide: &str) -> Vec<Shape> {
    let attr = |xml: &str, name: &str| -> Option<String> {
        let start = xml.find(&format!("{name}=\""))? + name.len() + 2;
        Some(xml[start..start + xml[start..].find('"')?].to_owned())
    };
    let of = |sp: &str| {
        let props = &sp[sp.find("<p:spPr>").unwrap_or(0)..sp.find("</p:spPr>").unwrap_or(0)];
        let point = |tag: &str, name: &str| -> f64 {
            let from = props.find(tag).map_or("", |at| &props[at..]);
            attr(from, name).map_or(0.0, |v| v.parse::<f64>().unwrap() / EMU_PER_PT as f64)
        };
        let filled = props.split("</a:custGeom>").last().unwrap_or_default();
        let filled = filled.split("<a:ln").next().unwrap_or_default();
        let fill = filled
            .contains("<a:solidFill>")
            .then(|| attr(filled, "val"));
        let body = sp.find("<a:bodyPr").map_or("", |at| &sp[at..]);
        let inset = |name| attr(body, name).map_or(0.0, |v| v.parse::<f64>().unwrap());
        Shape {
            at: [
                point("<a:off", "x"),
                point("<a:off", "y"),
                point("<a:ext", "cx"),
                point("<a:ext", "cy"),
            ],
            fill: fill.flatten(),
            insets: ["lIns", "tIns"].map(|name| inset(name) / EMU_PER_PT as f64),
            text: sp
                .split("<a:t>")
                .skip(1)
                .filter_map(|t| t.split("</a:t>").next())
                .collect::<Vec<_>>()
                .join("|"),
        }
    };
    let shapes = slide.split("<p:sp>").skip(1);
    shapes
        .map(|sp| of(sp.split("</p:sp>").next().unwrap_or_default()))
        .collect()
}

/// The number of the shape filled `color`, and of the one with `text`.
fn pair(shapes: &[Shape], color: &str, text: &str) -> (usize, usize) {
    let fill = shapes.iter().position(|s| s.fill.as_deref() == Some(color));
    let words = shapes.iter().position(|s| s.text == text);
    (
        fill.unwrap_or_else(|| panic!("nothing filled {color}: {shapes:#?}")),
        words.unwrap_or_else(|| panic!("no text {text}: {shapes:#?}")),
    )
}

/// Checks that `text` stands over the box filled `color`, inside its
/// padding.
fn stands_in(shapes: &[Shape], color: &str, text: &str, padding: f64) {
    let (fill, words) = pair(shapes, color, text);
    let (fill_at, words_at) = (shapes[fill].at, shapes[words].at);
    assert!(fill <= words, "the box over its text: {shapes:#?}");
    // A line that just fits has more room at its end.
    for i in [0, 1, 3] {
        let apart = (fill_at[i] - words_at[i]).abs();
        assert!(apart < 0.1, "{color}, {text}: {shapes:#?}");
    }
    let left = shapes[words].insets[0];
    assert!((left - padding).abs() < 0.1, "{text}: {shapes:#?}");
}

const BOXED: &str = "render card { header: box(field(title)); body: box(slot()); }\n\
                     card { background: #eeeeee; }\n\
                     card > header box { background: #1e2d3c; color: #ffffff; padding: 3pt 9pt; width: fit-content; }\n\
                     card > box { background: #ffe9a8; padding: 6pt 12pt; }\n";

/// The boxes of a template's header and body.
#[test]
fn a_templates_boxes_stand_behind_their_text() {
    let text = "#card(title: [Definition])[Speed is distance over time.]\n";
    let world = world(BOXED, text);
    let shapes = shapes(&slide(&world));
    stands_in(&shapes, "1E2D3C", "Definition", 9.0);
    stands_in(&shapes, "FFE9A8", "Speed is distance over time.", 12.0);
    assert_eq!(left_out(&world), []);
}

/// Those of a package's element, whose component gives no output of its own
/// for PowerPoint.
#[test]
fn a_packages_boxes_stand_behind_their_text() {
    let manifest =
        format!("{MANIFEST}\n[components]\n\"@school/theme\" = {{ path = \"theme\" }}\n");
    let mut world = World::new(&manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let package = PACKAGE.as_bytes().to_vec();
    world.set_file("theme/folio-package.toml", package).unwrap();
    world.set_source("theme/lib.fol", DECLS).unwrap();
    world.set_source("theme/theme.fsty", BOXED).unwrap();
    world.set_source("main.fsty", STYLES).unwrap();
    let text = "#slide[\n#card(title: [Definition])[Speed.]\n\n\
                - Item\n\n  #card(title: [In item])[Distance.]\n]\n";
    world.set_source("main.fol", text).unwrap();
    let shapes = shapes(&slide(&world));
    stands_in(&shapes, "1E2D3C", "Definition", 9.0);
    stands_in(&shapes, "FFE9A8", "Speed.", 12.0);
    let words = |text: &str| shapes.iter().filter(|s| s.text == text).count();
    assert_eq!((words("In item"), words("Distance.")), (1, 1));
    let filled = shapes
        .iter()
        .filter(|s| s.fill.as_deref() == Some("1E2D3C"));
    assert_eq!(filled.count(), 2, "{shapes:#?}");
    assert_eq!(left_out(&world), []);
}

/// An element inside another's body, and a row there.
#[test]
fn boxes_deeper_in_a_body_are_drawn() {
    let style = "render card { header: field(title); body: stack(row(box(\"7\"), \"Beside\"), slot()); }\n\
                 card { background: #eeeeee; }\n\
                 card box { background: #a02020; color: #ffffff; padding: 2pt 8pt; width: fit-content; }\n";
    let text = "#card(title: [Outer])[\n  Above.\n\n  #card(title: [Inner])[Below.]\n]\n";
    let world = world(style, text);
    let shapes = shapes(&slide(&world));
    stands_in(&shapes, "A02020", "7", 8.0);
    let boxes = shapes
        .iter()
        .filter(|s| s.fill.as_deref() == Some("A02020"));
    assert_eq!(boxes.count(), 2, "{shapes:#?}");
    for text in ["Outer", "Beside", "Above.", "Inner", "Below."] {
        let found = shapes
            .iter()
            .filter(|s| s.text.split('|').any(|t| t == text));
        let expected = if text == "Beside" { 2 } else { 1 };
        assert_eq!(found.count(), expected, "{text}: {shapes:#?}");
    }
    assert_eq!(left_out(&world), []);
}

/// An element whose template has no header.
#[test]
fn a_box_without_a_header_stands_behind_its_text() {
    let style = "render card { body: box(slot()); }\n\
                 card box { background: #d0e8d8; padding: 6pt 12pt; }\n";
    let world = world(
        style,
        "#card(title: [T])[A rule.\n\n- One\n- Two]\n\nAfter.\n",
    );
    let shapes = shapes(&slide(&world));
    stands_in(&shapes, "D0E8D8", "A rule.|One|Two", 12.0);
    assert_eq!(shapes.iter().filter(|s| s.text == "After.").count(), 1);
    assert_eq!(left_out(&world), []);
}

/// A box in a cell of a template's grid, which is then shapes; one a
/// project keeps a table reports what it leaves out by its part's name.
#[test]
fn a_box_in_a_grids_cell_stands_behind_its_text() {
    let style = "render card { body: grid(stack(box(field(title)), \"Under\"), slot()); }\n\
                 card box { background: #a02020; color: #ffffff; padding: 2pt 8pt; width: fit-content; }\n";
    let text = "#card(title: [7])[Work it out.]\n";
    let first = world(style, text);
    let found = shapes(&slide(&first));
    stands_in(&found, "A02020", "7", 8.0);
    for text in ["Under", "Work it out."] {
        assert_eq!(found.iter().filter(|s| s.text == text).count(), 1);
    }
    assert_eq!(left_out(&first), []);
    let table = world(&format!("{style}card grid {{ pptx-grid: table; }}\n"), text);
    assert!(slide(&table).contains("<a:tbl>"));
    let named = ("background".to_owned(), "project.card box".to_owned());
    assert_eq!(left_out(&table), [named]);
}

/// A piece in a slide's header is a text box of its own, with its box.
#[test]
fn a_piece_in_a_slides_header_has_its_box() {
    let style = "page { margin-top: 20mm; }\n\
                 page header end { content: \"Mode \" piece(\"SOLO\", class: \"chip\") \" work\"; }\n\
                 page header piece.chip { background: #205030; color: #ffffff; padding: 2pt 8pt; border-radius: 4pt; }\n";
    let world = world(style, "Text.\n");
    let shapes = shapes(&slide(&world));
    stands_in(&shapes, "205030", "SOLO", 8.0);
    let at = |text: &str| shapes.iter().find(|s| s.text.trim() == text).unwrap().at;
    let [x, _, width, _] = at("SOLO");
    // On one baseline, layout's: PowerPoint centres each line in its box,
    // less the piece's insets, and both are as large.
    let deck = slide(&world);
    let piece = deck.split("<p:sp>").find(|s| s.contains(">SOLO<")).unwrap();
    let inset = |name: &str| -> f64 {
        let value = piece.split(&format!("{name}=\"")).nth(1).unwrap();
        value.split('"').next().unwrap().parse::<f64>().unwrap() / EMU_PER_PT as f64
    };
    let [_, y, _, height] = at("SOLO");
    let middle = (y + inset("tIns") + y + height - inset("bIns")) / 2.0;
    let [_, y, _, height] = at("Mode");
    assert!((middle - (y + height / 2.0)).abs() < 0.1, "{shapes:#?}");
    assert!((inset("bIns") - inset("tIns")).abs() > 0.5, "{piece}");
    let [before, _, wide, _] = at("Mode");
    assert!((before + wide - x).abs() < 0.1, "{shapes:#?}");
    assert!((at("work")[0] - x - width).abs() < 0.1, "{shapes:#?}");
    assert_eq!(left_out(&world), []);
    // Borders that differ by side are named in the report.
    let sided = format!("{style}page header piece.chip {{ border-left: 2pt solid #000000; }}\n");
    let world = self::world(&sided, "Text.\n");
    let named = ("border".to_owned(), "page header piece".to_owned());
    assert_eq!(left_out(&world), [named]);
}

/// How far down the slide a text's first line starts.
fn starts(shapes: &[Shape], text: &str) -> f64 {
    let found = shapes.iter().find(|s| s.text == text);
    let shape = found.unwrap_or_else(|| panic!("no text {text}: {shapes:#?}"));
    shape.at[1] + shape.insets[1]
}

/// A drawing with a label among a header's text moves the text no more than
/// one without, and text that is raised itself is not raised again.
#[test]
fn header_text_stands_on_its_line_beside_a_drawing() {
    let top = |content: &str, style: &str| {
        let style = format!(
            "page {{ margin-top: 20mm; }}\npage header {{ content: {content}; {style} }}\n"
        );
        let shapes = shapes(&slide(&world(&style, "Text.\n")));
        let text = shapes.iter().find(|s| s.text.contains("Waves")).unwrap();
        text.at[1] + text.at[3] / 2.0
    };
    let plain = top("\"Topic \" shape(circle((0, 0), 4)) \" Waves\"", "");
    let labelled = "\"Topic \" shape(circle((0, 0), 4), label: \"1\") \" Waves\"";
    assert!((top(labelled, "") - plain).abs() < 0.1);
    let level = top("\"Waves\"", "");
    let raised = top("\"Waves\"", "baseline-shift: 4pt;");
    assert!((raised - level).abs() < 3.0, "{raised} {level}");
    // One on two lines stays in the middle of its box, as an item too.
    let whole = top("\"Waves\\nYear 12\"", "");
    let style = "page { margin-top: 20mm; }\n\
                 page header start { content: \"Waves\\nYear 12\"; }\n";
    let shapes = shapes(&slide(&world(style, "Text.\n")));
    let item = shapes.iter().find(|s| s.text.contains("Waves")).unwrap();
    let middle = item.at[1] + item.at[3] / 2.0;
    assert!((middle - whole).abs() < 0.1, "{middle} {whole}");
}

/// The parts of a template share their element's place, which is the first
/// text's alone: the text of a later cell starts in its own box.
#[test]
fn boxes_in_rows_of_a_grid_keep_their_own_text() {
    let decls = "#element pair(title: content, note: content) {\n  kind: block\n}\n\n";
    for (header, first) in [
        ("", "field(title)"),
        ("header: field(title); ", "\"First\""),
    ] {
        let style = format!(
            "render pair {{ {header}body: grid(box({first}), box(field(note))); }}\n\
             pair grid {{ column-tracks: 1fr; }}\n\
             pair box {{ background: #a02020; padding: 4pt 8pt; }}\n"
        );
        let mut world = world(&style, "");
        let text = format!("{decls}#slide[\n#pair(title: [First], note: [Second])\n]\n");
        world.set_source("main.fol", &text).unwrap();
        let shapes = shapes(&slide(&world));
        let boxes: Vec<_> = (shapes.iter())
            .filter(|s| s.fill.as_deref() == Some("A02020"))
            .collect();
        assert_eq!(boxes.len(), 2, "{shapes:#?}");
        let last = shapes.iter().rfind(|s| s.text == "First").unwrap();
        for (drawn, at) in [
            (boxes[0], last.at[1] + last.insets[1]),
            (boxes[1], starts(&shapes, "Second")),
        ] {
            let [_, y, _, height] = drawn.at;
            assert!(at > y - 0.1 && at < y + height, "{header}{shapes:#?}");
        }
    }
}

/// The body starts below a header whose first cell holds no text.
#[test]
fn a_body_starts_below_a_header_that_starts_with_a_shape() {
    let decls = "#element pair(title: content, note: content) {\n  kind: block\n}\n\n";
    let style = "render pair { header: row(box(\"\"), box(field(title))); body: field(note); }\n\
                 pair { background: #eeeeee; }\n\
                 pair header box { background: #a02020; padding: 4pt 8pt; }\n";
    let mut world = world(style, "");
    let text = format!("{decls}#slide[\n#pair(title: [First], note: [Second])\n]\n");
    world.set_source("main.fol", &text).unwrap();
    let shapes = shapes(&slide(&world));
    let below = starts(&shapes, "Second") - starts(&shapes, "First");
    assert!(below > 12.0, "{shapes:#?}");
}

/// The marker of an item that starts with a box hangs from the box, whose
/// paragraphs all start inside its padding; one set in the line is text.
#[test]
fn a_box_that_starts_a_list_item_indents_its_text_once() {
    let style = "render card { body: box(slot()); }\n\
                 card box { background: #d0e8d8; padding: 6pt 12pt; }\n\
                 note { background: #a02020; padding: 4pt; }\n";
    let text = "#card(title: [T])[\n- #note[First.\n\n  Later.]\n- Next\n]\n";
    let decls = format!("{DECLS}#element note() {{\n  kind: block\n  body: blocks\n}}\n\n");
    let deck = |style: &str| {
        let mut world = world(style, "");
        world
            .set_source("main.fol", &format!("{decls}#slide[\n{text}\n]\n"))
            .unwrap();
        slide(&world)
    };
    // The start of a paragraph's text, in points.
    let start = |slide: &str, word: &str| -> f64 {
        let paragraph = slide.split("<a:p>").find(|p| p.contains(word)).unwrap();
        let properties = paragraph.split('>').next().unwrap();
        let margin = properties.split("marL=\"").nth(1).unwrap_or("0\"");
        let margin = margin.split('"').next().unwrap().parse::<f64>().unwrap();
        margin / EMU_PER_PT as f64
    };
    let hanging = deck(style);
    let found = shapes(&hanging);
    let at = |shapes: &[Shape], fill: bool| {
        let one = |s: &&Shape| match fill {
            true => s.fill.as_deref() == Some("A02020"),
            false => s.text.contains("First."),
        };
        shapes.iter().find(one).unwrap().clone()
    };
    let (note, words) = (at(&found, true), at(&found, false));
    assert_eq!(words.text, "First.|Later.");
    for word in ["First.", "Later."] {
        let from = words.at[0] + words.insets[0] + start(&hanging, word);
        assert!((from - note.at[0] - 4.0).abs() < 0.1, "{word}: {found:#?}");
    }
    let inside = deck(&format!(
        "{style}list-item {{ marker-position: inside; }}\n"
    ));
    let found = shapes(&inside);
    assert!(at(&found, false).text.starts_with('\u{2022}'), "{found:#?}");
    assert_eq!(start(&inside, "First."), start(&inside, "Later."));
}

/// So does the marker of one that starts with an element's header, and a
/// list in the element starts at the element's own padding.
#[test]
fn a_header_that_starts_a_list_item_has_its_marker_beside_it() {
    let style = "render card { header: field(title); body: slot(); }\n\
                 card { background: #d0e8d8; padding: 6pt 12pt; }\n\
                 card header { background: #a02020; padding: 3pt; }\n";
    let deck = |text: &str| {
        let slide = slide(&world(style, text));
        let two = slide.split("<a:p>").find(|p| p.contains("Two")).unwrap();
        let margin = two
            .split("marL=\"")
            .nth(1)
            .and_then(|m| m.split('"').next());
        (shapes(&slide), margin.map(str::to_owned))
    };
    let item = "- #card(title: [Title])[\n    - One\n    - Two\n  ]\n";
    let (inside, margin) = deck(item);
    let (_, alone) = deck("#card(title: [Title])[\n  - One\n  - Two\n]\n");
    assert_eq!(margin, alone, "{inside:#?}");
    let title = inside.iter().find(|s| s.text.ends_with("Title")).unwrap();
    assert!(title.text.starts_with('\u{2022}'), "{inside:#?}");
    let (fill, words) = pair(&inside, "A02020", &title.text);
    assert!(fill < words && inside[words].fill.is_none(), "{inside:#?}");
    assert!(inside[words].at[0] < inside[fill].at[0], "{inside:#?}");
}

/// A piece's colour is mixed with its own slide's background, and is the
/// theme's where the theme has it.
#[test]
fn a_piece_is_over_its_own_slide_and_in_the_themes_colours() {
    let style = "@export theme { accent1: #205030; }\n\
                 page { margin-top: 20mm; }\n\
                 page header { content: piece(\"SOLO\", class: \"chip\") piece(\"DUO\", class: \"mark\"); }\n\
                 page header piece.chip { background: #ffffff80; }\n\
                 page header piece.mark { background: #205030; }\n\
                 slide.dark { slide-background: #000000; }\n";
    let mut world = world(style, "");
    let text = "#slide[One.]\n\n#slide(class: \"dark\")[Two.]\n";
    world.set_source("main.fol", text).unwrap();
    let shapes = shapes(&slide(&world));
    let fill = |text: &str| shapes.iter().find(|s| s.text == text).unwrap().fill.clone();
    assert_eq!(fill("SOLO").as_deref(), Some("FFFFFF"), "{shapes:#?}");
    assert_eq!(fill("DUO").as_deref(), Some("accent1"), "{shapes:#?}");
}
