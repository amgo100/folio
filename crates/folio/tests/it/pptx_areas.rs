//! Named areas of slide layouts in PowerPoint (SPEC §11.3, `slide-area`,
//! #1640, D-1640-1, D-1640-3): each area's text in the layout's placeholder
//! of its name, other content where layout sets it, and on a template the
//! placeholders matched by name and then by type.

use std::io::{Cursor, Read};

use crate::pptx_layouts::with_layout_frames;
use folio::{BuildKey, DirectReason, Name, ReportItem, Severity, Target, World};
use folio_ooxml::ZipOptions;
use folio_ooxml::deck::{Deck, DeckSlide, Frame, Layout, LayoutPlaceholder, PlaceholderKind};

const WAVE: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/wave.png");

const ELEMENTS: &str = "#element clock() {\n  kind: block\n  body: blocks\n}\n\n\
                        #element aside() {\n  kind: block\n  body: blocks\n}\n\n";

const STYLES: &str = r#"
doc { font: "Source Serif 4"; font-size: 11pt; }
slide-master "M" { slide-size: 400pt 300pt; }
slide-layout "Task" {
  title: area(5%, 5%, 60%, 15%);
  body: area(5%, 25%, 55%, 65%);
  aside: area(65%, 25%, 30%, 65%);
  clock: area(70%, 5%, 25%, 15%);
}
heading { slide-role: title; }
clock { slide-area: clock; }
aside { slide-area: aside; }
"#;

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.a]\ntargets = [\"pptx\", \"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("styles/main.fsty", styles).unwrap();
    world
        .set_source("main.fol", &format!("{ELEMENTS}{text}"))
        .unwrap();
    world
}

/// The slides of the compiled deck, in order, each its part's XML.
fn slides(world: &World) -> Vec<String> {
    let compiled = folio::compile(world, Target::Pptx, Name::new("a").as_ref()).unwrap();
    let errors = compiled.diagnostics.iter();
    let errors: Vec<_> = errors.filter(|d| d.severity == Severity::Error).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let bytes = compiled.output.expect("a deck");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (1..)
        .map_while(|n| {
            let mut out = String::new();
            let mut file = archive.by_name(&format!("ppt/slides/slide{n}.xml")).ok()?;
            file.read_to_string(&mut out).unwrap();
            drop(file);
            Some(with_layout_frames(&mut archive, &out, n))
        })
        .collect()
}

/// The one slide of `text` in the styles of `more`.
fn slide(more: &str, text: &str) -> String {
    let world = world(
        &format!("{STYLES}{more}"),
        &format!("#slide[\n  = Title\n\n{text}\n]\n"),
    );
    let mut slides = slides(&world);
    assert_eq!(slides.len(), 1);
    slides.remove(0)
}

/// The `p:sp` of a slide that holds `text`.
fn shape<'a>(slide: &'a str, text: &str) -> &'a str {
    slide
        .split("<p:sp>")
        .skip(1)
        .find(|sp| {
            sp.split("</p:sp>")
                .next()
                .unwrap_or_default()
                .contains(text)
        })
        .unwrap_or_else(|| panic!("no shape holds {text}: {slide}"))
        .split("</p:sp>")
        .next()
        .unwrap_or_default()
}

/// How often the export report lists each element's `slide-area` as placed.
fn report(world: &World) -> Vec<(String, u32)> {
    let key = BuildKey {
        variant: Name::new("a"),
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let items = reports[0].items.iter();
    items
        .filter_map(|item| match &item.item {
            ReportItem::Direct {
                property,
                element,
                reason: DirectReason::FixedPlace,
                count,
                first,
            } if property == "slide-area" => {
                assert!(first.is_some());
                Some((element.clone(), *count))
            }
            _ => None,
        })
        .collect()
}

const FULL: &str = "  Text\n\n  #clock[5 min]\n\n  #aside[Beside]\n";

#[test]
fn each_areas_text_fills_its_placeholder() {
    let slide = slide("", FULL);
    // The layout's other placeholders are numbered from 10 in its order.
    for (text, ph, area) in [
        ("Text", "<p:ph idx=\"1\"/>", [20, 75, 220, 195]),
        (
            "Beside",
            "<p:ph type=\"body\" idx=\"10\"/>",
            [260, 75, 120, 195],
        ),
        (
            "5 min",
            "<p:ph type=\"body\" idx=\"11\"/>",
            [280, 15, 100, 45],
        ),
    ] {
        let shape = shape(&slide, text);
        assert!(shape.contains(ph), "{shape}");
        // Where that puts its first line, which has room above its text
        // (D-1960-1), on layout's baseline, down to the area's foot
        // (D-1969-1).
        let [left, top, across, height] = frame(shape);
        let [x, y, width, tall] = area;
        assert_eq!([left, across], [x - 8, width + 14], "{shape}");
        assert!((y - 11..y).contains(&top), "{shape}");
        assert!((top + height - (y + tall + 3)).abs() <= 1, "{shape}");
    }
    assert!(!slide.contains("txBox"), "{slide}");
    let world = world(STYLES, &format!("#slide[\n  = Title\n\n{FULL}]\n"));
    assert!(report(&world).is_empty());
}

#[test]
fn an_empty_area_gets_no_placeholder() {
    let slide = slide("", "  Text\n\n  #clock[5 min]\n");
    assert!(!slide.contains("idx=\"10\""), "{slide}");
    assert!(slide.contains("idx=\"11\""), "{slide}");
}

#[test]
fn each_area_anchors_its_text_on_its_own() {
    let layout = STYLES.replace(
        "clock: area(70%, 5%, 25%, 15%);",
        "clock: area(70%, 5%, 25%, 15%);\n  clock { align-content: center; }",
    );
    let world = world(
        &format!("{layout}slide {{ align-content: end; }}\n"),
        &format!("#slide[\n  = Title\n\n{FULL}]\n"),
    );
    let slides = slides(&world);
    let anchor = |text| {
        let shape = shape(&slides[0], text);
        let at = shape.split("anchor=\"").nth(1);
        at.and_then(|a| a.split('"').next()).map(str::to_owned)
    };
    assert_eq!(anchor("5 min").as_deref(), Some("ctr"));
    assert_eq!(anchor("Beside").as_deref(), Some("b"));
    assert_eq!(anchor("Text").as_deref(), Some("b"));
}

#[test]
fn a_drawing_in_an_area_stands_at_its_box_beside_the_text_there() {
    let draw = "#draw(unit: 1cm, alt: \"A line.\")[#path((0, 0), (2, 1))]";
    let slide = slide(
        "",
        &format!("  Text\n\n  #aside[\n    {draw}\n\n    Under\n  ]\n"),
    );
    let offset = |xml: &str| -> (i64, i64) {
        let off = xml
            .split("<a:off x=\"")
            .nth(1)
            .unwrap_or_else(|| panic!("{xml}"));
        let mut parts = off.split('"');
        let x = parts.next().unwrap().parse().unwrap();
        (x, parts.nth(1).unwrap().parse().unwrap())
    };
    let picture = offset(slide.split("<p:pic>").nth(1).unwrap());
    let under = shape(&slide, "Under");
    assert!(under.contains("idx=\"10\""), "{under}");
    // The area is 65% across the slide of 400pt and 25% down its 300pt.
    assert_eq!(picture.0 / 12_700, 260);
    assert_eq!(picture.1 / 12_700, 75);
    assert!(offset(under).1 > picture.1 + 12_700 * 20, "{under}");
    // The body does not make room for what stands in another area.
    let text = shape(&slide, "Text");
    assert!((64..75).contains(&frame(text)[1]), "{text}");
}

#[test]
fn steps_build_an_areas_paragraphs_up_in_its_placeholder() {
    let slide = slide(
        "",
        "  Text\n\n  #aside[\n    One\n\n    #pause\n\n    Two\n  ]\n\n  #only(\"3-\")[#clock[Go]]\n",
    );
    let aside = shape(&slide, "One");
    assert!(
        aside.contains("Two") && aside.contains("idx=\"10\""),
        "{aside}"
    );
    assert_eq!(slide.matches("idx=\"10\"").count(), 1, "{slide}");
    let id = |xml: &str| {
        let id = xml.split("<p:cNvPr id=\"").nth(1).unwrap();
        id.split('"').next().unwrap().to_owned()
    };
    // The second paragraph enters on the first click, the clock on the
    // next.
    let timing = slide.split("<p:timing>").nth(1).unwrap();
    let first = timing.find(&format!("spid=\"{}\"", id(aside))).unwrap();
    let next = timing
        .find(&format!("spid=\"{}\"", id(shape(&slide, "Go"))))
        .unwrap();
    assert!(first < next);
    assert!(
        timing[first..next].contains("<p:pRg st=\"1\" end=\"1\"/>"),
        "{timing}"
    );
}

#[test]
fn an_areas_long_text_shrinks_in_its_placeholder() {
    let long = "Take moments about the pivot. ".repeat(12);
    let slide = slide("", &format!("  Text\n\n  #aside[{long}]\n"));
    let aside = shape(&slide, "Take moments");
    assert!(aside.contains("<a:normAutofit fontScale="), "{aside}");
    assert!(!shape(&slide, "Text").contains("fontScale"), "{slide}");
}

#[test]
fn a_title_in_another_area_stays_the_title_placeholder() {
    let slide = slide("heading { slide-area: aside; }\n", "  Text\n");
    let title = shape(&slide, "Title");
    assert!(title.contains("<p:ph type=\"title\"/>"), "{title}");
    assert!(
        title.contains("<a:off x=\"3210560\" y=\"840263\"/>"),
        "{title}"
    );
}

#[test]
fn text_that_names_the_title_area_is_the_title_of_a_slide_without_one() {
    let world = world(
        &format!("{STYLES}clock {{ slide-area: title; }}\n"),
        "#slide[\n  #clock[Now]\n\n  Text\n]\n",
    );
    let slides = slides(&world);
    let title = shape(&slides[0], "Now");
    assert!(title.contains("<p:ph type=\"title\"/>"), "{title}");
    assert_eq!(slides[0].matches("Now").count(), 1);
}

/// A template with the layout "Task": a title, a body and the text
/// placeholders `names`.
fn template(names: &[&str]) -> Vec<u8> {
    anchored(names, None)
}

/// [`template`] whose text placeholders set their text by `anchor`.
fn anchored(names: &[&str], anchor: Option<folio_ooxml::deck::Anchor>) -> Vec<u8> {
    let frame = |x, y, width, height| Frame {
        x,
        y,
        width,
        height,
    };
    let mut placeholders = vec![
        LayoutPlaceholder {
            align: None,
            anchor: None,
            kind: PlaceholderKind::Title,
            frame: frame(254_000, 190_500, 3_048_000, 571_500),
        },
        LayoutPlaceholder {
            align: None,
            anchor,
            kind: PlaceholderKind::Body,
            frame: frame(254_000, 952_500, 2_794_000, 2_476_500),
        },
    ];
    placeholders.extend(names.iter().enumerate().map(|(n, name)| LayoutPlaceholder {
        align: None,
        anchor,
        kind: PlaceholderKind::Other((*name).to_owned()),
        frame: frame(
            3_302_000,
            100_000 + n as i64 * 1_500_000,
            1_500_000,
            1_200_000,
        ),
    }));
    Deck {
        size: (5_080_000, 3_810_000),
        layouts: vec![Layout {
            name: "Task".into(),
            placeholders,
        }],
        slides: vec![DeckSlide::new(0)],
        ..Deck::default()
    }
    .write(&ZipOptions::default())
    .unwrap()
    .bytes
}

fn on_template(names: &[&str]) -> World {
    let styles = STYLES.replace(
        "slide-size: 400pt 300pt;",
        "slide-size: 400pt 300pt; pptx-template: \"../school.potx\";",
    );
    let mut world = world(&styles, &format!("#slide[\n  = Title\n\n{FULL}]\n"));
    world.set_file("school.potx", template(names)).unwrap();
    world
}

#[test]
fn a_templates_placeholders_are_matched_by_name_then_by_type() {
    // PowerPoint's names end with a number and may be in another case.
    let world = on_template(&["Clock", "Aside"]);
    let made = slides(&world);
    assert!(
        shape(&made[0], "5 min").contains("idx=\"10\""),
        "{}",
        made[0]
    );
    assert!(
        shape(&made[0], "Beside").contains("idx=\"11\""),
        "{}",
        made[0]
    );
    assert!(shape(&made[0], "Text").contains("idx=\"1\""), "{}", made[0]);
    // `clock` by its name, and `aside` in the text placeholder left.
    let world = on_template(&["Clock", "Notes"]);
    let made = slides(&world);
    assert!(
        shape(&made[0], "5 min").contains("idx=\"10\""),
        "{}",
        made[0]
    );
    assert!(
        shape(&made[0], "Beside").contains("idx=\"11\""),
        "{}",
        made[0]
    );
    assert!(report(&world).is_empty());
}

#[test]
fn an_area_the_template_lacks_is_a_text_box_the_report_lists() {
    let world = on_template(&["Clock"]);
    let made = slides(&world);
    let beside = shape(&made[0], "Beside");
    assert!(beside.contains("txBox=\"1\""), "{beside}");
    assert!(
        beside.contains("<a:off x=\"3210560\" y=\"906780\"/>"),
        "{beside}"
    );
    assert_eq!(report(&world), [("project.aside".to_owned(), 1)]);
}

#[test]
fn an_area_a_step_leaves_empty_keeps_powerpoints_anchor() {
    let slide = slide(
        "slide { align-content: center; }\n",
        "  Text\n\n  #only(\"2-\")[#clock[5 min]]\n",
    );
    for text in ["Text", "5 min"] {
        let shape = shape(&slide, text);
        assert!(shape.contains("anchor=\"ctr\""), "{shape}");
        assert!(shape.contains("<p:spPr/>"), "{shape}");
    }
}

/// Where a shape's own frame puts it, in points: left, top, width and
/// height.
fn frame(shape: &str) -> [i64; 4] {
    let number = |name: &str| -> i64 {
        let at = shape.split(&format!("{name}=\"")).nth(1);
        let at = at.unwrap_or_else(|| panic!("no {name}: {shape}"));
        at.split('"').next().unwrap().parse::<i64>().unwrap() / 12_700
    };
    [
        number("<a:off x"),
        number(" y"),
        number("<a:ext cx"),
        number(" cy"),
    ]
}

#[test]
fn an_areas_text_keeps_no_leading_above_it_on_a_template() {
    // An area starts as a page does (D-1977-1), without the half leading
    // above its first line, where text placed for its steps starts.
    let place = |leading: &str| {
        let styles = STYLES.replace(
            "slide-size: 400pt 300pt;",
            "slide-size: 400pt 300pt; pptx-template: \"../school.potx\";",
        );
        let styles = format!(
            "{styles}slide {{ align-content: center; }}\nparagraph {{ leading: {leading}; }}\n"
        );
        let text = "#slide[\n  = Title\n\n  Text\n\n  #only(\"2-\")[More]\n]\n";
        let mut world = world(&styles, text);
        world
            .set_file("school.potx", template(&["Clock", "Aside"]))
            .unwrap();
        let slides = slides(&world);
        assert_eq!(slides.len(), 1);
        frame(shape(&slides[0], "Text"))[1]
    };
    // Two centred lines, the leading between them alone: half of it higher.
    assert_eq!(place("0pt") - place("20pt"), 10);
}

const LINE: &str = "#draw(unit: 1cm, alt: \"A line.\")[#path((0, 0), (2, 1))]";

#[test]
fn aligned_text_below_a_drawing_that_fits_is_not_shrunk() {
    let slide = slide(
        "slide { align-content: end; slide-overflow: error; }\n",
        &format!("  Text\n\n  #aside[\n    {LINE}\n\n    Under\n  ]\n"),
    );
    let under = shape(&slide, "Under");
    assert!(!under.contains("fontScale"), "{under}");
    assert!(frame(under)[1] > 200, "{under}");
}

#[test]
fn a_table_in_a_step_control_is_written_once_in_its_area() {
    let slide = slide(
        "grid { slide-area: aside; }\n",
        "  Text\n\n  #uncover(\"2-\")[#grid[\n    | a | b |\n  ]]\n",
    );
    assert_eq!(slide.matches("<a:tbl>").count(), 1, "{slide}");
}

#[test]
fn a_title_and_text_of_one_area_stand_as_layout_sets_them() {
    let slide = slide(
        "heading { slide-area: aside; }\n",
        "  #aside[Beside]\n\n  Text\n",
    );
    let (title, beside) = (shape(&slide, "Title"), shape(&slide, "Beside"));
    assert!(title.contains("anchor=\"t\""), "{title}");
    let [x, y, _, height] = frame(title);
    // Its area starts at 260pt, and PowerPoint's inset before it.
    assert_eq!(x, 252);
    assert!((63..69).contains(&y) && height < 40, "{title}");
    assert!(frame(beside)[1] >= y + height - 8, "{beside}");
}

#[test]
fn a_title_beside_the_body_keeps_its_frame() {
    // Also where their areas touch, whose boxes reach into each other.
    for width in ["20%", "25%"] {
        let styles = STYLES.replace(
            "title: area(5%, 5%, 60%, 15%);\n  body: area(5%, 25%, 55%, 65%);",
            &format!("title: area(5%, 5%, {width}, 90%);\n  body: area(30%, 5%, 30%, 90%);"),
        );
        let world = world(
            &styles,
            &format!("#slide[\n  = Title\n\n  {LINE}\n\n  Text\n]\n"),
        );
        let slides = slides(&world);
        assert!(
            shape(&slides[0], "Title").contains("<p:spPr/>"),
            "{}",
            slides[0]
        );
    }
}

#[test]
fn a_title_in_another_area_stays_there_on_split_slides() {
    let styles =
        format!("{STYLES}heading {{ slide-area: aside; }}\nslide {{ slide-overflow: split; }}\n");
    let paragraph = format!("  {}\n\n", "Take moments about the pivot. ".repeat(8));
    let world = world(
        &styles,
        &format!("#slide[\n  = Title\n\n{}]\n", paragraph.repeat(6)),
    );
    let slides = slides(&world);
    assert!(slides.len() > 1);
    let places: Vec<_> = slides.iter().map(|s| frame(shape(s, "Title"))).collect();
    assert_eq!(places[0], [252, 66, 134, 207]);
    assert!(places.iter().all(|p| *p == places[0]), "{places:?}");
}

#[test]
fn a_picture_inside_an_areas_block_is_that_areas() {
    let mut world = world(
        &format!("{STYLES}figure {{ slide-role: picture; }}\nslide {{ align-content: center; }}\n"),
        "#slide[\n  = Title\n\n  Text\n\n  #aside[\n    #figure[#image(\"a.png\", alt: \"A\", width: 40pt)]\n\n    Under\n  ]\n]\n",
    );
    let png = include_bytes!("../../../../tests/golden/layout/areas-slides.pdf-1.png");
    world.set_file("a.png", png.to_vec()).unwrap();
    let slides = slides(&world);
    let under = shape(&slides[0], "Under");
    let picture = frame(slides[0].split("<p:pic>").nth(1).unwrap());
    assert!(frame(under)[1] >= picture[1] + picture[3] - 5, "{under}");
    let text = shape(&slides[0], "Text");
    assert!(
        text.contains("anchor=\"ctr\"") && text.contains("<p:spPr/>"),
        "{text}"
    );
}

#[test]
fn text_around_a_drawing_that_fills_its_area_keeps_its_size() {
    let tall = "#draw(unit: 1pt, alt: \"A line.\")[#path((0, 0), (0, 180))]";
    let slide = slide(
        "",
        &format!("  Text\n\n  #aside[\n    Over\n\n    {tall}\n\n    Under\n  ]\n"),
    );
    assert!(!shape(&slide, "Under").contains("fontScale"), "{slide}");
}

#[test]
fn a_grid_of_shapes_in_an_area_stands_there_beside_the_text() {
    let grid = "#grid[\n| Force | Arm |\n| 6 N | 2 m |\n]";
    let slide = slide(
        "grid { pptx-grid: shapes; }",
        &format!("  Text\n\n  #aside[\n    Above\n\n    {grid}\n\n    Below\n  ]\n"),
    );
    // The area is from 65% of the slide's width, 400pt, to 95%.
    for text in ["Force", "Arm", "6 N", "2 m"] {
        assert_eq!(slide.matches(&format!(">{text}<")).count(), 1, "{slide}");
        let [x, y, width, height] = frame(shape(&slide, text));
        assert!(x >= 260, "{text} at {x}");
        assert!(x + width <= 380, "{text} to {}", x + width);
        assert!(y >= 75 && height > 0, "{text} at {y}");
    }
    // The area's own text goes on around it in its placeholder.
    let aside = shape(&slide, "Above");
    assert!(aside.contains("Below"), "{aside}");
    assert!(aside.contains("idx=\"10\""), "{aside}");
    assert!(shape(&slide, "Text").contains("idx=\"1\""), "{slide}");
}

/// A section that stands in an area is written there alone, with its lists,
/// its text and what a template draws a grid for (#2060).
#[test]
fn a_section_in_an_area_is_written_once() {
    let slide = slide(
        "section.beside { slide-area: aside; }\n\
         clock { slide-area: auto; }\n\
         render clock { body: grid(\"Tick\", slot()); }\n",
        "  Body text.\n\n  #section(class: \"beside\")[\n    - First\n    - Second\n\n    \
         Plain text.\n\n    #clock[Timed.]\n  ]",
    );
    for text in [
        "Body text.",
        "First",
        "Second",
        "Plain text.",
        "Tick",
        "Timed.",
    ] {
        let count = slide.matches(&format!("<a:t>{text}</a:t>")).count();
        assert_eq!(count, 1, "{text}: {slide}");
    }
    let aside = shape(&slide, "Plain text.");
    assert!(aside.contains("First"), "{aside}");
    assert!(!shape(&slide, "Body text.").contains("First"), "{slide}");
}

#[test]
fn the_texts_of_a_row_stand_level_where_layout_sets_them() {
    let styles = STYLES.replace(
        "slide-layout \"Task\" {",
        "slide-layout \"Task\" {\n  align-areas: center;",
    );
    let place = |text: &str| {
        let world = world(&styles, &format!("#slide[\n  = Title\n\n{text}]\n"));
        slides(&world).remove(0)
    };
    let slide = place("  Text\n\n  More\n\n  Last\n\n  #aside[Beside]\n");
    let (text, beside) = (shape(&slide, "Text"), shape(&slide, "Beside"));
    assert!(
        (frame(text)[1] - frame(beside)[1]).abs() <= 1,
        "{text}\n{beside}"
    );
    assert!(frame(text)[1] > 120, "{text}");
    // PowerPoint's own anchor would centre each by itself.
    for shape in [text, beside] {
        assert!(shape.contains("anchor=\"t\""), "{shape}");
    }
    // One with nothing beside it keeps that anchor.
    let slide = place("  Text\n");
    assert!(shape(&slide, "Text").contains("anchor=\"ctr\""), "{slide}");
}

#[test]
fn a_picture_in_a_row_stands_level_with_its_text() {
    let styles = STYLES.replace("aside: area(", "align-areas: center;\n  picture: area(")
        + "figure { slide-role: picture; space-before: 0pt; }\nimage { width: 60pt; }\n";
    let text =
        "#slide[\n  = Title\n\n  Text\n\n  #figure[#image(\"wave.png\", alt: \"A wave.\")]\n]\n";
    let mut world = world(&styles, text);
    world.set_file("wave.png", WAVE.to_vec()).unwrap();
    let slide = slides(&world).remove(0);
    let picture = slide.split("<p:pic>").nth(1).expect("a picture");
    assert!(!picture.contains("<p:ph"), "{picture}");
    // In the middle of the area's 195pt from 75pt down.
    let [_, y, _, height] = frame(picture);
    assert!((y - (75 + (195 - height) / 2)).abs() <= 1, "{picture}");
    // The text's first line starts there too, the inset below its box.
    let top = frame(shape(&slide, "Text"))[1];
    assert!((y - 11..y).contains(&top), "{top} {y}");
}

#[test]
fn a_row_is_level_on_a_template_that_centres_its_text() {
    for align in ["start", "center"] {
        let rule = format!(
            "pptx-template: \"../school.potx\"; }}\nslide-layout \"Task\" {{ align-areas: {align};"
        );
        let styles = STYLES.replace(" }\nslide-layout \"Task\" {", &format!(" {rule}"));
        let text = "#slide[\n  = Title\n\n  Text\n\n  More\n\n  Last\n\n  #aside[Beside]\n]\n";
        let mut world = world(&styles, text);
        let template = anchored(&["Clock", "Aside"], Some(folio_ooxml::deck::Anchor::Middle));
        world.set_file("school.potx", template).unwrap();
        let slide = slides(&world).remove(0);
        let (text, beside) = (shape(&slide, "Text"), shape(&slide, "Beside"));
        for shape in [text, beside] {
            assert!(shape.contains("anchor=\"t\""), "{align}: {shape}");
        }
        let apart = frame(text)[1] - frame(beside)[1];
        assert!(apart.abs() <= 1, "{align}: {text}\n{beside}");
    }
}

/// Easy-to-edit slides fill a template's placeholders where they are.
#[test]
fn easy_to_edit_slides_fill_a_templates_placeholders() {
    let mut world = on_template(&["Clock", "Aside"]);
    world.set_office_mode(folio::OfficeMode::Editable);
    let made = slides(&world);
    for (text, idx) in [("5 min", 10), ("Beside", 11), ("Text", 1)] {
        let shape = shape(&made[0], text);
        assert!(shape.contains(&format!("idx=\"{idx}\"")), "{shape}");
        assert!(shape.contains("<p:spPr/>"), "{shape}");
    }
    let mut world = on_template(&["Clock"]);
    world.set_office_mode(folio::OfficeMode::Editable);
    assert!(shape(&slides(&world)[0], "Beside").contains("txBox=\"1\""));
    assert_eq!(report(&world), [("project.aside".to_owned(), 1)]);
}
