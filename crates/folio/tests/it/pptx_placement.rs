//! What a PowerPoint slide shows stands where Folio's layout sets it (SPEC
//! §11.3): the title clear of the content below it, blocks' boxes behind
//! their text, the space between paragraphs (#1731), a slide taller than
//! its page (#1733) and centred captions (#1734).

use std::io::{Cursor, Read};

use crate::pptx_layouts::with_layout_frames;
use folio::{BuildKey, DirectReason, Name, ReportItem, Severity, Target, World};

const ELEMENTS: &str = "#element card() {\n  kind: block\n  body: blocks\n}\n\n";

/// A slide of 400 × 300pt; the title's area is 15–60pt down, the body's
/// 75–270pt.
const STYLES: &str = r#"
doc { font: "Source Serif 4"; font-size: 11pt; }
slide-master "M" { slide-size: 400pt 300pt; }
slide-layout "L" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }
heading { slide-role: title; }
"#;

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.a]\ntargets = [\"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("styles/main.fsty", &format!("{STYLES}{styles}"))
        .unwrap();
    world
        .set_source("main.fol", &format!("{ELEMENTS}#slide[\n{text}\n]\n"))
        .unwrap();
    world
}

/// The parts of the compiled deck whose names start with `prefix` and end
/// in a number, in order.
fn parts(world: &World, prefix: &str) -> Vec<String> {
    let compiled = folio::compile(world, Target::Pptx, Name::new("a").as_ref()).unwrap();
    let errors = compiled.diagnostics.iter();
    let errors: Vec<_> = errors.filter(|d| d.severity == Severity::Error).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let bytes = compiled.output.expect("a deck");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (1..)
        .map_while(|n| {
            let mut out = String::new();
            let mut file = archive.by_name(&format!("{prefix}{n}.xml")).ok()?;
            file.read_to_string(&mut out).unwrap();
            drop(file);
            if prefix == "ppt/slides/slide" {
                out = with_layout_frames(&mut archive, &out, n);
            }
            Some(out)
        })
        .collect()
}

fn slides(world: &World) -> Vec<String> {
    parts(world, "ppt/slides/slide")
}

/// The export report's entries, as element, property and `fitted`, `fixed`
/// or `left out`.
fn report(world: &World) -> Vec<(String, String, &'static str)> {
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
                reason,
                ..
            } => match reason {
                DirectReason::FittedToSlide => Some((element.clone(), property.clone(), "fitted")),
                DirectReason::FixedPlace => Some((element.clone(), property.clone(), "fixed")),
                _ => None,
            },
            ReportItem::Unsupported {
                property, element, ..
            } => Some((element.clone(), property.clone(), "left out")),
            _ => None,
        })
        .collect()
}

/// The `p:sp` of a slide that holds `text`.
fn shape<'a>(slide: &'a str, text: &str) -> &'a str {
    slide
        .split("<p:sp>")
        .skip(1)
        .map(|sp| sp.split("</p:sp>").next().unwrap_or_default())
        .find(|sp| sp.contains(text))
        .unwrap_or_else(|| panic!("no shape holds {text}: {slide}"))
}

/// The top and the height of the body `shape` of a slide, in points: its
/// own, or where it has none its layout's, the declared area of [`STYLES`]
/// (75pt down, 195pt tall) with PowerPoint's insets around it.
fn stretch(shape: &str) -> [f64; 2] {
    let [_, top, _, height] = frame(shape);
    [top, height]
}

/// The left, top, width and height of the first frame in `xml`, in points.
fn frame(xml: &str) -> [f64; 4] {
    let xml = xml.split("<a:xfrm>").nth(1);
    let xml = xml.expect("a frame of its own");
    let number = |tag: &str, name: &str| {
        let tag = xml
            .split(tag)
            .nth(1)
            .unwrap_or_else(|| panic!("no {tag}: {xml}"));
        let value = tag.split(&format!("{name}=\"")).nth(1).unwrap();
        value.split('"').next().unwrap().parse::<f64>().unwrap() / 12700.0
    };
    [
        number("<a:off", " x"),
        number("<a:off", " y"),
        number("<a:ext ", "cx"),
        number("<a:ext ", "cy"),
    ]
}

/// The space above the paragraph that holds `text`, in hundredths of a
/// point, where it carries one of its own.
fn space_before(shape: &str, text: &str) -> Option<u32> {
    let paragraph = shape.split("<a:p>").find(|p| p.contains(text)).unwrap();
    let points = paragraph.split("<a:spcBef><a:spcPts val=\"").nth(1)?;
    Some(points.split('"').next().unwrap().parse().unwrap())
}

const TABLE: &str = "  #grid[\n  #cell[One]\n  #cell[Two]\n  ]\n";

#[test]
fn a_title_stands_at_the_top_of_a_tall_area_above_the_content() {
    // The title's area reaches 105pt down, past where layout starts the
    // table below a title of one line, which stands above it.
    let world = world(
        "slide { slide-layout: \"Tall\"; }\n\
         slide-layout \"Tall\" { title: area(5%, 5%, 90%, 30%); }\n",
        &format!("  = Title\n\n{TABLE}"),
    );
    let slide = slides(&world).remove(0);
    assert!(shape(&slide, "Title").contains("<p:spPr/>"), "{slide}");
    let layouts = parts(&world, "ppt/slideLayouts/slideLayout");
    let layout = layouts.iter().find(|l| l.contains("name=\"Tall\""));
    let [_, top, _, height] = frame(shape(layout.unwrap(), "type=\"title\""));
    assert!((top - 11.4).abs() < 6.0, "{top}");
    assert!((top + height - 108.6).abs() < 0.1, "{top} {height}");
    // Below a line of the title's 15.4pt.
    let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
    let below = frame(&table.replace("p:xfrm", "a:xfrm"))[1];
    let line = 1.2 * 15.4 * spacing(&world, shape(&slide, "Title"), "Title");
    assert!(top + 3.6 + line <= below + 0.01, "{top} {below}");
}

#[test]
fn a_blocks_box_is_a_shape_behind_its_text() {
    let world = world(
        "card { background: #ffe0a0; border: 1pt solid #204060; padding: 10pt; \
         min-height: 80pt; align: center; align-content: center; }\n",
        "  = Title\n\n  #card[Inside]\n",
    );
    let slide = slides(&world).remove(0);
    let fill = slide.find("FFE0A0").expect("the card's fill");
    assert!(slide.contains("204060"), "{slide}");
    assert!(fill < slide.find("Inside").unwrap(), "the box is behind");
    let group = slide.split("<p:grpSp>").nth(1).expect("a group");
    let [_, box_top, _, box_height] = frame(group);
    assert!((101.0..=103.0).contains(&box_height), "{box_height}");
    let text = shape(&slide, "Inside");
    assert!(text.contains("<p:ph idx=\"1\"/>"), "{text}");
    assert!(text.contains(r#"algn="ctr""#), "{text}");
    // Its first line starts about the middle of the box, not at its top.
    let [_, text_top, ..] = frame(text);
    let line = text_top - box_top;
    assert!((30.0..=46.0).contains(&line), "{line}");
    let left_out = report(&world);
    assert!(left_out.iter().all(|r| r.2 != "left out"), "{left_out:?}");
}

#[test]
fn a_box_that_grows_by_steps_keeps_its_slide_whole() {
    let world = world(
        "card { background: #ffe0a0; padding: 10pt; }\n",
        "  = Title\n\n  #card[\n    First\n\n    #pause\n\n    Second\n  ]\n",
    );
    let slides = slides(&world);
    assert_eq!(slides.len(), 1, "one slide with a click");
    assert!(slides[0].contains("<p:timing>"), "{}", slides[0]);
    assert_eq!(slides[0].matches("FFE0A0").count(), 1);
}

#[test]
fn a_box_that_cannot_be_drawn_is_reported() {
    let world = world(
        "card { background: #ffe0a0; }\n",
        "  = Title\n\n  #grid[\n  #cell[\n    #card[Inside]\n  ]\n  #cell[Two]\n  ]\n",
    );
    assert!(!slides(&world).remove(0).contains("FFE0A0"));
    let entry = ("project.card".into(), "background".into(), "left out");
    let report = report(&world);
    assert!(report.contains(&entry), "{report:?}");
}

#[test]
fn paragraphs_keep_the_space_between_them() {
    let world = world(
        "paragraph { space-before: 0pt; space-after: 8pt; }\n\
         card { space-before: 30pt; }\n",
        "  = Title\n\n  First\n\n  Second\n\n  Third\n\n  Fourth\n\n  #card[Apart]\n",
    );
    let slide = slides(&world).remove(0);
    let body = shape(&slide, "Second");
    // The space most paragraphs have is the master's, so they carry none.
    for text in ["Second", "Third", "Fourth"] {
        assert_eq!(space_before(body, text), None, "{body}");
    }
    let master = parts(&world, "ppt/slideMasters/slideMaster").remove(0);
    let styles = master.split("<p:bodyStyle>").nth(1).unwrap();
    let common = space_before(&format!("<a:p>{styles}"), "").or_else(|| {
        let points = styles.split("<a:spcBef><a:spcPts val=\"").nth(1)?;
        points.split('"').next()?.parse().ok()
    });
    let common = common.expect("the master's space between paragraphs");
    // Its lines have layout's leading in PowerPoint too (D-1960-1).
    assert_eq!(common, 800);
    let own = space_before(body, "Apart").expect("a space of its own");
    assert!(own >= common + 2000, "{own} against {common}");
}

#[test]
fn a_picture_too_tall_for_its_slide_is_fitted() {
    let text = "  = Title\n\n  Above\n\n  #draw(width: 300pt)[\n    \
                #shape(rect((0, 0), (30, 26)))\n  ]\n\n  Below\n";
    let world = world("", text);
    let slides = slides(&world);
    assert_eq!(slides.len(), 1);
    let picture = slides[0].split("<p:pic>").nth(1).expect("a picture");
    let [left, top, width, height] = frame(picture);
    assert!(top + height <= 300.0, "{top} + {height}");
    // The box is as wide as the slide's text, 360pt, and starts with it.
    let ratio = width / height;
    assert!((1.36..1.38).contains(&ratio), "{ratio}");
    assert!((19.9..20.1).contains(&left), "{left}");
    let report = report(&world);
    assert!(
        report.iter().any(|r| r.1 == "width" && r.2 == "fitted"),
        "{report:?}"
    );
}

#[test]
fn a_caption_is_centred_under_its_picture() {
    let world = world(
        "",
        "  = Title\n\n  #figure(caption: [The box])[\n    #draw(width: 100pt)[\n      \
         #shape(rect((0, 0), (10, 5)))\n    ]\n  ]\n",
    );
    let slide = slides(&world).remove(0);
    let shape = shape(&slide, "The box");
    let caption = shape
        .split("<a:p>")
        .find(|p| p.contains("The box"))
        .unwrap();
    assert!(caption.contains(r#"algn="ctr""#), "{caption}");
}

#[test]
fn a_picture_with_a_centre_of_its_own_stands_where_layout_sets_it() {
    let left = |center: &str| {
        let world = world(
            "draw { export-as: native; }\n",
            &format!(
                "  = Title\n\n  #figure(caption: [The box])[\n    #draw(unit: 10pt{center})[\n      \
                 #shape(rect((0, 0), (10, 5)))\n    ]\n  ]\n"
            ),
        );
        let slide = slides(&world).remove(0);
        // The first is the slide's own.
        let drawn = slide.split("<p:grpSpPr>").nth(2).expect("a drawing");
        frame(drawn)[0]
    };
    // 2 of its 10 units from its left edge, instead of 5.
    let moved = left(", center: (2, 0)") - left("");
    assert!((moved - 30.0).abs() < 0.1, "{moved}");
}

#[test]
fn a_captioned_figure_too_tall_for_its_slide_is_fitted() {
    for export in ["", "draw { export-as: native; }\n"] {
        let text = "  = Title\n\n  Above\n\n  #figure(caption: [The box])[\n    \
                    #draw(width: 300pt)[\n      #shape(rect((0, 0), (30, 26)))\n    ]\n  ]\n\n  Below\n";
        let world = world(export, text);
        let slide = slides(&world).remove(0);
        let picture = slide.split("<p:pic>").nth(1).expect("a picture");
        let [left, top, width, height] = frame(picture);
        assert!(top + height <= 270.0, "{top} + {height}");
        assert!((left + width / 2.0 - 200.0).abs() < 1.0, "{left} + {width}");
        // Its text keeps its size.
        assert!(!slide.contains("fontScale"), "{slide}");
        let report = report(&world);
        assert!(
            report.iter().any(|r| r.1 == "width" && r.2 == "fitted"),
            "{report:?}"
        );
    }
}

#[test]
fn a_tall_picture_is_one_size_on_every_step() {
    let world = world(
        "",
        "  = Title\n\n  #draw(width: 200pt)[\n    #shape(rect((0, 0), (20, 14)))\n    \
         #only(\"2-\")[#shape(rect((2, 2), (6, 6)))]\n  ]\n\n  Below\n\n  \
         #only(\"2-\")[\n    One\n\n    Two\n\n    Three\n  ]\n",
    );
    let sizes: Vec<[f64; 4]> = slides(&world)
        .iter()
        .flat_map(|slide| {
            slide
                .split("<p:pic>")
                .skip(1)
                .map(frame)
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(sizes.len() > 1, "{sizes:?}");
    for size in &sizes {
        assert!((size[2] - sizes[0][2]).abs() < 0.1, "{sizes:?}");
    }
}

/// A slide of many paragraphs whose card is on its second page.
fn long(style: &str) -> World {
    let mut text = String::from("  = Title\n\n");
    for i in 0..14 {
        text.push_str(&format!("  Paragraph {i}\n\n"));
    }
    text.push_str("  #card[Inside]\n");
    world(
        &format!("card {{ background: #204060; padding: 10pt; }}\n{style}"),
        &text,
    )
}

#[test]
fn a_box_whose_text_is_on_a_later_page_is_left_out() {
    for overflow in ["shrink", "split"] {
        let world = long(&format!("slide {{ slide-overflow: {overflow}; }}\n"));
        for slide in slides(&world) {
            assert!(!slide.contains("204060"), "{slide}");
        }
        let entry = ("project.card".into(), "background".into(), "left out");
        let report = report(&world);
        assert!(report.contains(&entry), "{report:?}");
    }
}

#[test]
fn a_caption_stands_below_a_drawing_with_a_border() {
    let world = world(
        "draw { border: 1pt solid #888888; }\n",
        "  = Title\n\n  Above\n\n  #figure(caption: [The box])[\n    #draw(width: 100pt)[\n      \
         #shape(rect((0, 0), (10, 5)))\n    ]\n  ]\n",
    );
    let slide = slides(&world).remove(0);
    let own = space_before(shape(&slide, "The box"), "The box");
    // At least the drawing's 50pt.
    assert!(own.is_some_and(|space| space > 5000), "{own:?}");
}

#[test]
fn a_nested_items_paragraphs_line_up_in_a_box() {
    let world = world(
        "card { background: #ffe0a0; padding: 10pt; }\n",
        "  = Title\n\n  Before\n\n  #card[\n    - Outer\n      - First\n\n        Second\n  ]\n",
    );
    let slide = slides(&world).remove(0);
    let margin = |text: &str| {
        let paragraph = slide.split("<a:p>").find(|p| p.contains(text)).unwrap();
        let margin = paragraph.split("marL=\"").nth(1).expect(paragraph);
        margin.split('"').next().unwrap().to_owned()
    };
    assert_eq!(margin("First"), margin("Second"));
}

/// #1896: a text that is only a list, with a shape on one of its lines,
/// starts where the list does, not where its words do, so that its markers
/// have their gutter and its items take the master's indents.
#[test]
fn a_list_alone_keeps_the_gutter_of_its_markers() {
    let pill = "#element pill() {\n  kind: inline\n  body: inline\n}\n";
    let styles = "pill { border: 1pt solid #1f5fa8; padding: 0pt 3pt; }\n";
    let slide = |styles: &str, text: &str| {
        let mut world = world(styles, "");
        let text = format!("{pill}{ELEMENTS}#slide[\n== Title\n\n{text}\n]\n");
        world.set_source("main.fol", &text).unwrap();
        slides(&world).remove(0)
    };
    let properties = |slide: &str, text: &str| {
        let paragraph = slide.split("<a:p>").find(|p| p.contains(text)).unwrap();
        paragraph.split('>').next().unwrap().to_owned()
    };
    for mark in ["-", "+"] {
        let list = format!("{mark} One #pill[boxed] item\n{mark} Two");
        let alone = slide(styles, &list);
        let after = slide(styles, &format!("Before\n\n{list}"));
        for item in ["One", "Two"] {
            // The master's own indents, as below a paragraph.
            assert_eq!(properties(&alone, item), "<a:pPr", "{mark} {item}");
            assert_eq!(properties(&after, item), "<a:pPr", "{mark} {item}");
        }
        let left = |slide: &str| frame(shape(slide, "Two"))[0];
        assert_eq!(left(&alone), left(&after), "{mark}");
    }
    // A marker that is text hangs from the same place.
    let letters = format!("{styles}enum {{ numbering: \"(a)\"; }}\n");
    let list = "+ One #pill[boxed] item\n+ Two";
    let alone = slide(&letters, list);
    let after = slide(&letters, &format!("Before\n\n{list}"));
    assert_eq!(properties(&alone, "Two"), properties(&after, "Two"));
    assert_eq!(
        frame(shape(&alone, "Two"))[0],
        frame(shape(&after, "Two"))[0]
    );
    // An element whose own marker hangs, from the side of its box.
    let own = "card { marker: \"A\"; marker-position: hanging 20pt; padding-start: 10pt; }\n";
    let marked = slide(&format!("{styles}{own}"), "#card[One #pill[boxed] item]");
    let plain = slide(styles, "One #pill[boxed] item");
    let left = |slide: &str| frame(shape(slide, "One"))[0];
    assert_eq!(left(&marked), left(&plain));
}

/// #1896: in columns, a list's gutters are in its column; a list that is
/// the column set has its own padding outside its columns.
#[test]
fn a_list_alone_in_columns_keeps_the_gutter_of_its_markers() {
    let pill = "#element pill() {\n  kind: inline\n  body: inline\n}\n";
    let styles = "pill { border: 1pt solid #1f5fa8; padding: 0pt 3pt; }\n";
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n[components]\nmulticol = {}\n\n\
                    [variants.a]\ntargets = [\"pptx\"]\n";
    let slide = |columns: &str, text: &str| {
        let mut world = world(&format!("{styles}{columns}"), "");
        world.set_manifest(manifest).unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        let text = format!("{pill}{ELEMENTS}#slide[\n{text}\n]\n");
        world.set_source("main.fol", &text).unwrap();
        let slide = slides(&world).remove(0);
        assert!(slide.contains("numCol=\"2\""), "{slide}");
        slide
    };
    let one = slide(
        "card { columns: 2; column-gap: 20pt; }\n",
        "#card[\n- One #pill[boxed] item\n]",
    );
    let paragraph = one.split("<a:p>").find(|p| p.contains("One")).unwrap();
    assert!(paragraph.starts_with("<a:pPr>"), "{paragraph}");
    // The body is 360pt wide, from 20pt; PowerPoint insets text 7.2pt.
    let [left, _, width, _] = frame(shape(&one, "One"));
    close(left, 20.0 - 7.2);
    close(width, 360.0 + 14.4);
    let nested = "- One #pill[boxed] item\n  - Two\n  - Three\n  - Four\n  - Five";
    let set = slide(
        "list { columns: 2; column-gap: 20pt; }\nlist list { columns: 1; }\n",
        nested,
    );
    let [left, _, width, _] = frame(shape(&set, "One"));
    // The list's own padding, 1.5em, is outside its columns.
    close(left, 20.0 + 16.5 - 7.2);
    close(width, 360.0 - 16.5 + 14.4);
}

#[test]
fn a_split_slide_keeps_the_boxes_whose_text_stays() {
    let mut text = String::from("  = Title\n\n  #card[Inside]\n\n");
    for i in 0..20 {
        text.push_str(&format!("  Paragraph {i}\n\n"));
    }
    let world = world(
        "card { background: #204060; }\nslide { slide-overflow: split; }\n",
        &text,
    );
    let slides = slides(&world);
    assert!(slides.len() > 1, "split");
    assert!(slides[0].contains("204060"), "{}", slides[0]);
    assert!(slides[1..].iter().all(|slide| !slide.contains("204060")));
    let report = report(&world);
    assert!(report.iter().all(|r| r.2 != "left out"), "{report:?}");
}

#[test]
fn a_step_of_long_text_leaves_the_picture_of_another_to_be_fitted() {
    let mut text = String::from(
        "  = Title\n\n  #only(\"1\")[\n    #draw(width: 300pt)[\n      \
         #shape(rect((0, 0), (30, 26)))\n    ]\n  ]\n\n  #only(\"2\")[\n",
    );
    for i in 0..14 {
        text.push_str(&format!("    Paragraph {i}\n\n"));
    }
    text.push_str("  ]\n");
    let slides = slides(&world("", &text));
    let picture = slides[0].split("<p:pic>").nth(1).expect("a picture");
    let [_, top, _, height] = frame(picture);
    assert!(top + height <= 300.0, "{top} + {height}");
}

#[test]
fn a_formula_alone_in_its_paragraph_stays_inline() {
    let slide = slides(&world("", "  = Title\n\n  Above\n\n  $a / b$\n"));
    let choice = slide[0].split("<mc:Fallback>").next().unwrap();
    let paragraph = choice.split("<a:p>").last().unwrap();
    // PowerPoint sets one with nothing beside it as a display, without the
    // space above it.
    assert!(paragraph.contains("<a:t>\u{200B}</a:t>"), "{paragraph}");
    assert!(
        !slide[0]
            .split("<mc:Fallback>")
            .nth(1)
            .unwrap()
            .contains('\u{200B}')
    );
}

#[test]
fn text_beside_a_table_starts_where_layout_starts_its_line() {
    // The first line is below half its leading, whatever that is.
    for leading in ["8pt", "20pt", "28pt"] {
        let style = format!("paragraph {{ leading: {leading}; }}\n");
        let world = world(&style, &format!("  = Title\n\n  Above\n\n{TABLE}"));
        let slide = slides(&world).remove(0);
        near(
            first_baseline(&world, &slide, "Above"),
            baseline(&world, "Above"),
        );
    }
}

#[test]
fn text_that_opens_a_page_starts_at_its_top() {
    // Layout leaves the leading out above the first line of a page.
    let top = |leading: &str| {
        let style = format!("paragraph {{ leading: {leading}; }}\n");
        let body = format!("  = Title\n\n  Text\n]\n#slide[\n  Above\n\n{TABLE}");
        let world = world(&style, &body);
        first_baseline(&world, &slides(&world).remove(1), "Above")
    };
    let lower = top("16pt") - top("8pt");
    assert!(lower.abs() < 0.1, "{lower}");
}

#[test]
fn a_box_that_breaks_across_pages_is_left_out() {
    let mut text = String::from("  = Title\n\n");
    for i in 0..8 {
        text.push_str(&format!("  Paragraph {i}\n\n"));
    }
    text.push_str("  #card[\n    One\n\n    Two\n\n    Three\n\n    Four\n\n    Five\n  ]\n");
    let world = world(
        "card { background: #204060; padding: 10pt; }\nslide { slide-overflow: shrink; }\n",
        &text,
    );
    // It would be drawn as tall as its part on the first page.
    for slide in slides(&world) {
        assert!(!slide.contains("204060"), "{slide}");
    }
    let entry = ("project.card".into(), "background".into(), "left out");
    let report = report(&world);
    assert!(report.contains(&entry), "{report:?}");
}

#[test]
fn a_tall_picture_beside_text_in_a_grid_keeps_its_size() {
    let picture = "#draw(width: 100pt)[#shape(rect((0, 0), (10, 17)))]";
    let world = world(
        "grid { column-tracks: 1fr 1fr; pptx-grid: shapes; }\n",
        &format!(
            "  = Title\n\n  #grid[\n    #cell[{picture}]\n    #cell[Beside]\n  ]\n\n  Below\n"
        ),
    );
    let report = report(&world);
    assert!(report.iter().all(|r| r.2 != "fitted"), "{report:?}");
}

#[test]
fn text_without_a_placeholder_keeps_the_space_between_its_paragraphs() {
    let layout = "slide-layout \"Only\" { title: area(5%, 5%, 90%, 15%); }\n\
                  .only { slide-layout: \"Only\"; }\n\
                  paragraph { space-before: 0pt; space-after: 9pt; }\n";
    let text = "  = Title\n\n  A\n\n  B\n\n  C\n]\n#slide(class: \"only\")[\n  = Title\n\n  \
                First\n\n  Second\n\n  Third\n";
    let slide = slides(&world(layout, text)).remove(1);
    let body = shape(&slide, "Second");
    assert!(!body.contains("<p:ph"), "{body}");
    assert!(space_before(body, "Second").is_some(), "{body}");
}

/// How far below the top of a line PowerPoint sets the baseline of 11pt
/// Source Serif 4 in its own spacing: the font's ascent and descent, 1.036
/// and 0.335, share 1.2 times the size (`tests/office/README.md`).
const DROP: f64 = 1.2 * 11.0 * 1.036 / (1.036 + 0.335);

/// Where layout sets the baseline of the text `word` on the first page, in
/// points.
fn baseline(world: &World, word: &str) -> f64 {
    use folio_component::{Abs, Fragment, FragmentItem};
    fn walk(fragment: &Fragment, y: Abs, word: &str) -> Option<Abs> {
        fragment.items.iter().find_map(|(at, item)| match item {
            FragmentItem::Group(group) => walk(group, y + at.y, word),
            FragmentItem::Text(run) if run.text.contains(word) => Some(y + at.y),
            _ => None,
        })
    }
    let pages = folio::pages(world, Target::Pptx, Name::new("a").as_ref());
    let pages = pages.unwrap().expect("pages");
    walk(&pages.pages[0].fragment, Abs::zero(), word)
        .unwrap_or_else(|| panic!("no {word:?}"))
        .to_pt()
}

/// Where PowerPoint sets the baseline of the first line of the shape that
/// holds `text`.
fn first_baseline(world: &World, slide: &str, text: &str) -> f64 {
    let share = spacing(world, shape(slide, text), text);
    first_top(slide, text)
        + match share == 1.0 {
            true => DROP,
            false => 0.75 * 13.2 * share,
        }
}

/// The share of PowerPoint's single spacing that the lines of the paragraph
/// of `shape` that holds `text` have, which a placeholder takes from the
/// master. Any but all of it puts the baseline three quarters down the line.
fn spacing(world: &World, shape: &str, text: &str) -> f64 {
    let percent = |xml: &str| {
        let value = xml.split("<a:lnSpc><a:spcPct val=\"").nth(1)?;
        Some(value.split('"').next()?.parse::<f64>().unwrap() / 100_000.0)
    };
    let paragraph = shape.split("<a:p>").find(|p| p.contains(text)).unwrap();
    let master = || {
        let master = parts(world, "ppt/slideMasters/slideMaster").remove(0);
        let style = match shape.contains("<p:ph type=\"title\"") {
            true => "p:titleStyle>",
            false => "p:bodyStyle>",
        };
        percent(master.split(style).nth(1).unwrap())
    };
    let inherited = || shape.contains("<p:ph").then(master).flatten();
    percent(paragraph).or_else(inherited).unwrap_or(1.0)
}

/// How tall PowerPoint's line of the 11pt `text` of `shape` is, and how far
/// below its top the ascent of the text is.
fn line_and_room(world: &World, shape: &str, text: &str) -> (f64, f64) {
    let share = spacing(world, shape, text);
    let line = 13.2 * share;
    let drop = if share == 1.0 { DROP } else { 0.75 * line };
    (line, drop - 11.0 * 1.036)
}

/// Where the top of the first line of the shape that holds `text` is.
fn first_top(slide: &str, text: &str) -> f64 {
    let shape = shape(slide, text);
    let inset = shape.split("tIns=\"").nth(1).map_or(3.6, |inset| {
        inset.split('"').next().unwrap().parse::<f64>().unwrap() / 12700.0
    });
    stretch(shape)[0] + inset
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.3, "{a} is not {b}");
}

/// Within the 1pt that text may stand from where layout sets it and leave
/// its placeholder where the slide's layout puts it.
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1.0, "{a} is not {b}");
}

#[test]
fn text_under_a_picture_stands_on_layouts_baselines() {
    // A caption has a space above it, which the picture's foot alone does
    // not give (#1757).
    let text = "  = Title\n\n  #figure(caption: [Caption])[\n    #draw(width: 60pt)[\n      \
                #shape(rect((0, 0), (3, 2)))\n    ]\n  ]\n\n  Below\n";
    let world = world("", text);
    let slide = slides(&world).remove(0);
    close(
        first_baseline(&world, &slide, "Caption"),
        baseline(&world, "Caption"),
    );
}

#[test]
fn text_around_a_formula_stands_on_layouts_baselines() {
    for leading in ["2pt", "9pt"] {
        let style = format!("paragraph {{ leading: {leading}; }}\n");
        let text = "  = Title\n\n  Above\n\n  $ a / b = c $\n\n  Below\n";
        let world = world(&style, text);
        let slide = slides(&world).remove(0);
        let above = first_baseline(&world, &slide, "Above");
        near(above, baseline(&world, "Above"));
        // The room of the formula stands between the two lines.
        let line = 13.2 * spacing(&world, shape(&slide, "Below"), "Below");
        let room = space_before(shape(&slide, "Below"), "Below").expect("the formula's room");
        near(
            above + line + f64::from(room) / 100.0,
            baseline(&world, "Below"),
        );
        // The formula in the middle of its laid-out box, whatever room
        // PowerPoint keeps around it (#1756).
        let formula = slide.split("<mc:Choice").nth(1).unwrap();
        assert!(formula.contains("anchor=\"ctr\""), "{formula}");
    }
}

#[test]
fn the_text_of_a_group_and_its_header_stand_on_layouts_baselines() {
    let styles = "card { padding: 6pt; background: #eeeeee; }\n\
                  card header { background: #1f5fa8; color: #ffffff; padding: 3pt; }\n\
                  card paragraph { space-before: 9pt; }\n\
                  render card { header: row(\"Heading\"); body: slot(body); }\n";
    let world = world(styles, "  = Title\n\n  #card[Inside]\n");
    let slide = slides(&world).remove(0);
    for word in ["Heading", "Inside"] {
        close(first_baseline(&world, &slide, word), baseline(&world, word));
    }
}

#[test]
fn the_text_of_a_grid_as_shapes_stands_on_layouts_baselines() {
    let world = world(
        "grid { pptx-grid: shapes; }\ncell { padding: 5pt; }\n",
        &format!("  = Title\n\n{TABLE}"),
    );
    let slide = slides(&world).remove(0);
    close(
        first_baseline(&world, &slide, "One"),
        baseline(&world, "One"),
    );
}

#[test]
fn text_a_template_writes_in_a_header_and_a_body_does_not_share_a_line() {
    let styles = "render card { header: \"Heading\"; body: \"Lead\" slot(body); }\n";
    let world = world(styles, "  = Title\n\n  #card[Inside]\n");
    let slide = slides(&world).remove(0);
    let (heading, lead) = (
        first_baseline(&world, &slide, "Heading"),
        first_baseline(&world, &slide, "Lead"),
    );
    assert!(lead > heading + 13.2, "{lead} is on {heading}");
}

/// Checks that `word` in `above`, before a display formula, stands on
/// layout's baseline, where PowerPoint sets text
/// `word` `size` points large, with objects reaching `raised` above it.
fn stands_around_a_formula(styles: &str, above: &str, word: &str, size: f64, raised: f64) {
    let text = format!("  = Title\n\n  {above}\n\n  $ a / b = c $\n\n  Below\n");
    let world = world(styles, &text);
    let slide = slides(&world).remove(0);
    let line = 1.2 * size * spacing(&world, shape(&slide, word), word);
    let top = first_top(&slide, word);
    near(top + raised + 0.75 * line, baseline(&world, word));
}

#[test]
fn a_line_is_measured_by_its_largest_text() {
    // PowerPoint spaces a line by the largest text on it.
    let styles = "strong { font-size: 24pt; }\n";
    stands_around_a_formula(styles, "*Above*", "Above", 24.0, 0.0);
}

#[test]
fn a_formula_that_starts_a_line_does_not_measure_its_text() {
    stands_around_a_formula("", "$x^2$ Above", "Above", 11.0, 0.0);
}

#[test]
fn what_a_line_holds_does_not_count_as_another_line() {
    // The room before the text after a display is from the foot of the one
    // line above it, whatever it holds.
    let room = |above: &str| {
        let text = format!("  = Title\n\n  {above}\n\n  $ a / b = c $\n\n  Below\n");
        let world = world("emph { baseline-shift: 6pt; font-size: 7pt; }\n", &text);
        let slide = slides(&world).remove(0);
        let room = space_before(shape(&slide, "Below"), "Below").expect("the formula's room");
        // From the baseline above, not from the foot of its line, which a
        // paragraph with a tall formula has in PowerPoint's own spacing.
        let share = spacing(&world, shape(&slide, "Above"), "Above");
        let foot = if share == 1.0 {
            13.2 - DROP
        } else {
            0.25 * 13.2 * share
        };
        f64::from(room) / 100.0 + foot
    };
    let plain = room("Above");
    for more in [
        " $integral_a^b x$",
        " $(a/b)/(c/d)$",
        " $x_(a/b)$",
        "#footnote[Note]",
        " _up_ end",
    ] {
        let with = room(&format!("Above{more}"));
        // The line's extra height is the line's, not the room's, but for
        // how PowerPoint's percentage shares it above and below the text.
        assert!((with - plain).abs() < 2.0, "{more}: {with} is not {plain}");
    }
}

/// A slide on a layout with a picture area at 220–380pt across and 75–225pt
/// down, with a figure of an image of 60 × 30pt.
fn captioned(styles: &str, text: &str) -> World {
    let layout = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); \
                  body: area(5%, 25%, 45%, 65%); picture: area(55%, 25%, 40%, 50%); }\n\
                  slide { slide-layout: \"P\"; }\nfigure { slide-role: picture; }\n";
    let mut world = world(&format!("{layout}{styles}"), text);
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="30"><rect width="60" height="30" fill="#c0392b"/></svg>"##;
    world.set_file("a.svg", svg.as_bytes().to_vec()).unwrap();
    world
}

const CAPTIONED: &str =
    "  = Title\n\n  Text\n\n  #figure[#image(\"a.svg\", alt: \"A box\")][The box]\n\n  Below\n";

/// The caption's frame and the picture's.
fn caption_and_picture(slide: &str, caption: &str) -> ([f64; 4], [f64; 4]) {
    let picture = slide.split("<p:pic>").nth(1).expect("a picture");
    assert!(picture.contains("type=\"pic\""), "{picture}");
    (frame(shape(slide, caption)), frame(picture))
}

/// The caption of a picture in its placeholder is a text box under it, in
/// the placeholder's area, and the picture as large as the rest allows
/// (D-1734-1).
#[test]
fn a_caption_stands_under_a_picture_in_its_placeholder() {
    for (styles, left) in [("", 220.0), ("figure { align: start; }\n", 212.8)] {
        let world = captioned(styles, CAPTIONED);
        let slide = slides(&world).remove(0);
        assert_eq!(slide.matches("The box").count(), 1, "{slide}");
        assert_eq!(slide.matches("<p:pic>").count(), 1, "{slide}");
        let (caption, picture) = caption_and_picture(&slide, "The box");
        assert!((caption[0] - left).abs() < 0.1, "{caption:?}");
        assert!((caption[1] - picture[1] - picture[3]).abs() < 0.1);
        assert!(picture[1] >= 75.0 && caption[1] + caption[3] <= 225.1);
        assert!((picture[2] / picture[3] - 2.0).abs() < 0.01, "{picture:?}");
        // The body holds the text alone, at its size.
        let body = shape(&slide, "Below");
        assert!(
            body.contains("Text") && !body.contains("fontScale"),
            "{body}"
        );
    }
}

/// A picture as tall as its area makes room for the lines its caption takes
/// there.
#[test]
fn a_picture_makes_room_for_a_long_caption() {
    let tall = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); \
                body: area(5%, 25%, 45%, 65%); picture: area(55%, 25%, 40%, 20%); }\n";
    let height = |text: &str| {
        let text = CAPTIONED.replace("The box", text);
        let slide = slides(&captioned(tall, &text)).remove(0);
        let (caption, picture) = caption_and_picture(&slide, &text_start(&text));
        assert!(caption[1] + caption[3] <= 135.1, "{caption:?}");
        (caption[3], picture[3])
    };
    let one = height("The box");
    let two = height("The box is a red one, twice as wide as it is tall");
    assert!(two.0 > one.0 && two.1 < one.1, "{one:?} {two:?}");
    assert!(one.1 < 60.0, "{one:?}");
}

/// The start of the caption in `text`.
fn text_start(text: &str) -> String {
    let caption = text.split("][").nth(1).unwrap();
    caption.chars().take(7).collect()
}

/// A figure that a step shows comes in whole, on one slide.
#[test]
fn a_caption_comes_in_with_its_picture() {
    let text = CAPTIONED.replace("  #figure", "  #pause\n\n  #figure");
    let world = captioned("", &text);
    let slides = slides(&world);
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    let id = |xml: &str| {
        let id = xml.split("<p:cNvPr id=\"").nth(1).unwrap();
        id.split('"').next().unwrap().to_owned()
    };
    let picture = id(slide.split("<p:pic>").nth(1).unwrap());
    for id in [picture, id(shape(slide, "The box"))] {
        assert!(
            slide.contains(&format!("<p:spTgt spid=\"{id}\"")),
            "{slide}"
        );
    }
}

/// A caption that holds what layout places keeps to the text.
#[test]
fn a_caption_with_a_picture_of_its_own_stays_in_the_text() {
    let text = CAPTIONED.replace(
        "[The box]",
        "[The box #image(\"a.svg\", alt: \"Again\", width: 10pt)]",
    );
    let slide = slides(&captioned("", &text)).remove(0);
    assert!(shape(&slide, "The box").contains("Below"), "{slide}");
}

/// A caption beside a narrow picture's edge is measured at the width its box
/// has there, one with forced breaks by its lines, and one too long for half
/// the area is shrunk.
#[test]
fn a_long_caption_stays_in_its_pictures_area() {
    let words = "The box is a red one and three times as tall as it is wide";
    let one = "The box is red and tall";
    for (styles, caption, shrunk) in [
        ("figure { align: start; }\n", one.to_owned(), false),
        ("figure { align: end; }\n", one.to_owned(), false),
        ("", format!("{one} \\ Red \\ {one}"), false),
        ("", [words; 9].join(", "), true),
    ] {
        let text = CAPTIONED.replace("The box", &caption);
        let mut world = captioned(styles, &text);
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="90"><rect width="30" height="90" fill="#c0392b"/></svg>"##;
        world.set_file("a.svg", svg.as_bytes().to_vec()).unwrap();
        let slide = slides(&world).remove(0);
        let (frame, picture) = caption_and_picture(&slide, "The box");
        assert!(frame[1] + frame[3] <= 225.1, "{frame:?}");
        assert!((frame[1] - picture[1] - picture[3]).abs() < 0.1);
        let shape = shape(&slide, "The box");
        assert_eq!(shape.contains("fontScale"), shrunk, "{shape}");
        if styles.is_empty() {
            assert!(frame[3] > 40.0, "{frame:?}");
        } else {
            // 23 letters of 11pt take more than one line of about 100pt.
            assert!(frame[3] > 30.0, "{frame:?}");
        }
    }
}

/// Figures that take turns in one placeholder each have their caption there.
#[test]
fn captions_take_turns_with_their_pictures() {
    let text = "  = Title\n\n  Text\n\n  \
                #only(\"1\")[#figure[#image(\"a.svg\", alt: \"A\")][The box]]\n\n  \
                #only(\"2\")[#figure[#image(\"a.svg\", alt: \"B\")][Another]]\n";
    let slides = slides(&captioned("", text)).concat();
    for caption in ["The box", "Another"] {
        assert!(
            shape(&slides, caption).contains("txBox"),
            "{caption}: {slides}"
        );
    }
}

/// A caption with a margin note stays in the text, and its note on the slide.
#[test]
fn a_captions_margin_note_stays_on_the_slide() {
    let text = CAPTIONED.replace("[The box]", "[The box #sidenote[Not to scale]]");
    let world = captioned(
        "slide-master \"M\" { margin-column: outer width 60pt gap 10pt; }\n",
        &text,
    );
    let slide = slides(&world).remove(0);
    assert!(slide.contains("Not to scale"), "{slide}");
}

/// A caption stays in the box its figure stands in.
#[test]
fn a_caption_in_a_box_stays_there() {
    let text = "  = Title\n\n  Text\n\n  #card[\n    \
                #figure[#image(\"a.svg\", alt: \"A box\")][The box]\n  ]\n\n  Below\n";
    let slide = slides(&captioned(
        "card { background: #dfe9f5; padding: 6pt; }\n",
        text,
    ))
    .remove(0);
    assert!(!shape(&slide, "The box").contains("txBox"), "{slide}");
}

/// A caption that is much shrunk is warned of, once for all its steps, and
/// is an error where the slide's text may not shrink.
#[test]
fn a_caption_too_long_for_its_place_is_reported() {
    let words = "The box is a red one and three times as tall as it is wide";
    let text = CAPTIONED.replace("The box", &[words; 7].join(", ")) + "\n  #pause\n\n  Last\n";
    let longer = CAPTIONED.replace("The box", &[words; 40].join(", "));
    for (styles, text, code) in [
        ("", &text, "pptx-slide-shrunk"),
        (
            "slide { slide-overflow: error; }\n",
            &text,
            "pptx-slide-overflow",
        ),
        ("", &longer, "pptx-slide-overflow"),
    ] {
        let world = captioned(styles, text);
        let compiled = folio::compile(&world, Target::Pptx, Name::new("a").as_ref()).unwrap();
        let found = compiled.diagnostics.iter();
        let found =
            found.filter(|d| d.code.as_deref() == Some(code) && d.message.contains("caption"));
        assert_eq!(found.count(), 1, "{:#?}", compiled.diagnostics);
    }
}

/// A caption that layout breaks at the narrower body's width takes the lines
/// it needs in a wide picture area.
#[test]
fn a_caption_takes_fewer_lines_in_a_wider_area() {
    let wide = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); \
                body: area(5%, 25%, 20%, 65%); picture: area(30%, 25%, 65%, 50%); }\n\
                figure { width: 80pt; }\n";
    let long = "The box is a red one and wide";
    let slide = slides(&captioned(wide, &CAPTIONED.replace("The box", long))).remove(0);
    let (caption, _) = caption_and_picture(&slide, long);
    assert!(caption[3] < 30.0, "{caption:?}");
}

/// A caption that is only a formula stands under its picture too. One of a
/// figure that holds other text stays in the body.
#[test]
fn a_formula_is_a_caption_and_other_text_is_not() {
    let slide = slides(&captioned("", &CAPTIONED.replace("The box", "$E = m c^2$"))).remove(0);
    let (text, formula) = slide.split_once("txBox=\"1\"").expect("a text box");
    assert!(!text.contains("<m:oMath"), "{slide}");
    assert!(formula.contains("<m:oMath"), "{slide}");

    let beside = CAPTIONED.replace("alt: \"A box\")", "alt: \"A box\") Beside it");
    let slide = slides(&captioned("", &beside)).remove(0);
    assert!(!slide.contains("txBox"), "{slide}");
    assert_eq!(slide.matches("The box").count(), 1, "{slide}");
}

/// A caption shown on a step before its picture stays in the body on all.
#[test]
fn a_caption_shown_before_its_picture_stays_in_the_text() {
    let image = "#image(\"a.svg\", alt: \"A box\")";
    let text = CAPTIONED.replace(image, &format!("#uncover(\"2-\")[{image}]"));
    for slide in slides(&captioned("", &text)) {
        assert_eq!(slide.matches("The box").count(), 1, "{slide}");
        assert!(!slide.contains("txBox"), "{slide}");
    }
    // Without a caption, nothing keeps the figure's room.
    for slide in slides(&captioned("", &text.replace("[The box]", ""))) {
        assert!(!shape(&slide, "Below").contains("spcPts"), "{slide}");
    }
}

/// Text below a drawing that layout places stays below it, with the room of
/// a figure above the drawing that is in the picture placeholder.
#[test]
fn text_below_a_drawing_keeps_a_held_figures_room() {
    let wide = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); \
                body: area(5%, 25%, 90%, 65%); picture: area(55%, 70%, 40%, 25%); }\n";
    let drawing = "#draw(unit: 1cm, alt: \"A line\")[#arrow((0, 0), (0, 1))]";
    let figure = "#figure[#image(\"a.svg\", alt: \"A box\")][The box]\n\n";
    let room = |figure: &str| {
        let text = format!("  = Title\n\n  Text\n\n  {figure}  {drawing}\n\n  Below\n");
        let slide = slides(&captioned(wide, &text)).remove(0);
        let body = shape(&slide, "Below");
        let room = body
            .split("spcPts val=\"")
            .nth(1)
            .and_then(|r| r.split('"').next());
        room.and_then(|r| r.parse::<u32>().ok()).expect("a room")
    };
    assert!(room(figure) > room("") + 3000);
}

#[test]
fn text_after_wrapped_text_in_a_cell_stands_on_layouts_baseline() {
    let styles = "grid { pptx-grid: shapes; column-tracks: 120pt; }\n";
    let text = "  = Title\n\n  #grid[\n    #cell[\n      Words that wrap in a narrow cell of a \
                grid over some lines\n\n      Next\n    ]\n  ]\n";
    let world = world(styles, text);
    let slide = slides(&world).remove(0);
    let room = space_before(shape(&slide, "Next"), "Next").expect("a space");
    let (first, next) = (baseline(&world, "Words"), baseline(&world, "Next"));
    // The lines above it are PowerPoint's, of 13.2pt.
    let lines = (next - first - f64::from(room) / 100.0) / 13.2;
    close(lines.round(), lines);
    assert!(lines > 1.5, "{lines}");
}

#[test]
fn text_of_a_font_lower_than_powerpoints_line_stands_on_layouts_baseline() {
    // STIX Two Text's ascent and descent are 0.762 and 0.238 of its size,
    // so PowerPoint's line starts above layout's.
    let styles = "doc { font: \"STIX Two Text\"; font-size: 24pt; }\n\
                  paragraph { leading: 0pt; }\n";
    let world = world(styles, "  Above\n\n  $ a / b = c $\n\n  Below\n");
    let slide = slides(&world).remove(0);
    // Its lines are 24pt apart, less than PowerPoint's 28.8pt.
    let line = 28.8 * spacing(&world, shape(&slide, "Above"), "Above");
    close(line, 24.0);
    // Such lines keep what single spacing has below the baseline.
    close(
        first_top(&slide, "Above") + line - 0.1904 * 28.8,
        baseline(&world, "Above"),
    );
}

#[test]
fn text_of_a_group_on_another_page_does_not_place_its_first() {
    let styles = "card header { padding: 3pt; }\n\
                  render card { header: row(\"Heading\"); body: slot(body); }\n";
    let rows = "      | One | Two |\n".repeat(9);
    let text = format!("  #card[\n    #grid[\n{rows}    ]\n\n    Inside\n  ]\n");
    let slide = slides(&world(styles, &text)).remove(0);
    let inset = shape(&slide, "Inside").split("tIns=\"").nth(1).unwrap();
    let inset: f64 = inset.split('"').next().unwrap().parse().unwrap();
    assert!(inset / 12700.0 < 45.0, "{inset}");
}

/// Words beside the image of a figure that is its slide's picture are text
/// of the slide, on the image's line where layout sets it (#1772).
#[test]
fn words_beside_a_figures_image_are_on_the_slide() {
    let text = "  = Title\n\n  #figure[#image(\"a.svg\", alt: \"A box\", width: 60pt) Beside it][The box]\n\n  Below\n";
    let styles = "slide-layout \"Q\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  slide { slide-layout: \"Q\"; }\n";
    let slide = slides(&captioned(styles, text)).remove(0);
    let body = shape(&slide, "Beside it");
    assert!(body.contains("The box") && body.contains("Below"), "{body}");
    assert_eq!(slide.matches("Beside it").count(), 1, "{slide}");
    assert_eq!(slide.matches("<p:pic>").count(), 1, "{slide}");
    // Its room in the line, before the words.
    let line = body.split("<a:p>").find(|p| p.contains("Beside it"));
    let line = line.unwrap();
    assert!(line.find('\u{a0}') < line.find("Beside it"), "{line}");
    assert!(line.contains(" spc=\""), "{line}");
    let picture = frame(slide.split("<p:pic>").nth(1).unwrap());
    assert!((picture[2] - 60.0).abs() < 0.1, "{picture:?}");
    // Its baseline is the picture's foot: PowerPoint sets one three quarters
    // of an exact spacing down its line.
    let spacing = line.split("<a:lnSpc><a:spcPts val=\"").nth(1).unwrap();
    let spacing = spacing.split('"').next().unwrap().parse::<f64>().unwrap() / 100.0;
    let baseline = stretch(body)[0] + 3.6 + 0.75 * spacing;
    let foot = picture[1] + picture[3];
    assert!((baseline - foot).abs() < 1.0, "{baseline} {picture:?}");
}

/// Words beside an image that a placeholder holds stand in the body, with
/// no room for the image, on every step alike (#1772).
#[test]
fn words_beside_a_placeholders_picture_stand_in_the_body() {
    for image in [
        "#image(\"a.svg\", alt: \"A box\", width: 60pt)",
        "#uncover(on: \"2-\")[#image(\"a.svg\", alt: \"A box\", width: 60pt)]",
    ] {
        let text = format!("  = Title\n\n  #figure[{image} Beside it][The box]\n\n  Below\n");
        let slides = slides(&captioned("", &text));
        for slide in &slides {
            let body = shape(slide, "Beside it");
            assert!(body.contains("The box") && body.contains("Below"), "{body}");
            assert!(!body.contains('\u{a0}'), "{body}");
        }
        let last = slides.last().unwrap();
        assert_eq!(last.matches("<p:pic>").count(), 1, "{last}");
        assert!(
            last.split("<p:pic>")
                .nth(1)
                .unwrap()
                .contains("type=\"pic\"")
        );
    }
}

/// So are a table, a formula and a list in such a figure, and words beside
/// an image in a table's cell, which keeps its picture (#1772).
#[test]
fn whatever_a_picture_figure_holds_is_on_the_slide() {
    let image = "#image(\"a.svg\", alt: \"A box\", width: 60pt)";
    let text = format!(
        "  = Title\n\n  #figure[\n  {image}\n\n  - Item\n\n{TABLE}\n  $ x = 11 $\n  ][The box]\n"
    );
    let slide = slides(&captioned("", &text)).remove(0);
    for part in ["Item", "One", "Two", "The box", "<m:oMath"] {
        assert!(slide.contains(part), "{part}: {slide}");
    }
    let text =
        format!("  = Title\n\n  #grid[\n  #cell[#figure[{image} Beside it][The box]]\n  ]\n");
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  grid { pptx-grid: table; }\n";
    let slide = slides(&captioned(styles, &text)).remove(0);
    let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
    assert!(
        table.contains("Beside it") && table.contains("The box"),
        "{table}"
    );
    assert_eq!(slide.matches("<p:pic>").count(), 1, "{slide}");
}

/// Words between two images of a figure stand between them, and its caption
/// under the second (#1772).
#[test]
fn words_between_a_figures_images_stand_between_them() {
    let image = "#image(\"a.svg\", alt: \"A box\", width: 60pt)";
    let text = format!("  = Title\n\n  #figure[{image}\n\n  Between\n\n  {image}][The box]\n");
    let styles =
        "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n";
    let slide = slides(&captioned(styles, &text)).remove(0);
    let pictures: Vec<[f64; 4]> = slide.split("<p:pic>").skip(1).map(frame).collect();
    let [first, second] = pictures[..] else {
        panic!("{pictures:?}");
    };
    let body = shape(&slide, "Between");
    let top = stretch(body)[0] + 3.6;
    assert!(
        top > first[1] + first[3] - 1.0 && top + 11.0 < second[1],
        "{top} {pictures:?}"
    );
    let caption = top + 13.2 + f64::from(space_before(body, "The box").unwrap()) / 100.0;
    let foot = second[1] + second[3];
    assert!(
        (foot..foot + 20.0).contains(&caption),
        "{caption} {pictures:?}"
    );
}

/// An image that no placeholder holds stands in the gap its line keeps, and
/// one in a table in a figure is on the slide; a footnote's mark alone beside
/// an image is not written (#1772).
#[test]
fn a_figures_other_images_and_marks() {
    let image = "#image(\"a.svg\", alt: \"A box\", width: 60pt)";
    let text = format!("  = Title\n\n  #figure[{image} and {image} both][The box]\n");
    let slide = slides(&captioned("", &text)).remove(0);
    assert_eq!(slide.matches("<p:pic>").count(), 2, "{slide}");
    let line = shape(&slide, "both").matches('\u{a0}').count();
    assert_eq!(line, 2, "{slide}");

    let text =
        format!("  = Title\n\n  #figure[#grid[\n  #cell[{image}]\n  #cell[Two]\n  ]][The box]\n");
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  grid { pptx-grid: table; }\n";
    let slide = slides(&captioned(styles, &text)).remove(0);
    assert_eq!(slide.matches("<p:pic>").count(), 1, "{slide}");
    assert!(
        slide.contains("Two") && slide.contains("The box"),
        "{slide}"
    );
    // Over the table, whose cells' fill would cover it.
    assert!(slide.find("<p:graphicFrame>") < slide.find("<p:pic>"));

    let text = format!("  = Title\n\n  #figure[{image}#footnote[Source]][The box]\n\n  Below\n");
    let slide = slides(&captioned("", &text)).remove(0);
    assert!(!slide.contains("<a:t>1</a:t>"), "{slide}");
}

/// A figure in a figure: each image is on the slide once, in its placeholder
/// or not, and so is each caption (#1772).
#[test]
fn a_figure_in_a_figure_is_on_the_slide_once() {
    let image = "#image(\"a.svg\", alt: \"A box\", width: 60pt)";
    let free =
        "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n";
    for styles in ["", free] {
        for inner in ["", "[Inner words]"] {
            let text = format!("  = Title\n\n  #figure[#figure[{image}]{inner}][Outer words]\n");
            let slide = slides(&captioned(styles, &text)).remove(0);
            assert_eq!(slide.matches("<p:pic>").count(), 1, "{slide}");
            assert_eq!(slide.matches("Outer words").count(), 1, "{slide}");
            let inner_words = usize::from(!inner.is_empty());
            assert_eq!(slide.matches("Inner words").count(), inner_words, "{slide}");
        }
    }
}

/// A figure that only arranges its images in a grid leaves no grid behind
/// when a placeholder takes its image (#1772).
#[test]
fn a_grid_of_images_leaves_no_empty_cells() {
    let image = "#image(\"a.svg\", alt: \"A box\", width: 60pt)";
    let text = format!("  = Title\n\n  #figure[#grid[\n  #cell[{image}]\n  ]][The box]\n");
    let slide = slides(&captioned("", &text)).remove(0);
    assert_eq!(slide.matches("<p:pic>").count(), 1, "{slide}");
    assert_eq!(slide.matches("The box").count(), 1, "{slide}");
    assert!(!slide.contains("<p:graphicFrame>"), "{slide}");
    assert!(!slide.contains("<p:grpSp>"), "{slide}");
}

/// In a grid's cell too, words stand beside an image sized by its line,
/// which keeps its room in their line (#1797), and words under one that has
/// its line to itself stand clear of it (#1772).
#[test]
fn words_in_a_cell_stand_beside_an_image_sized_by_its_line() {
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  grid { pptx-grid: shapes; }\n";
    for (width, beside) in [("25%", true), ("100%", false)] {
        let image = format!("#image(\"a.svg\", alt: \"A box\", width: {width})");
        let text = format!(
            "  = Title\n\n  #grid(column-tracks: (90pt, 1fr))[\n  #cell[#figure[{image} Beside it][The box]]\n  #cell[Two]\n  ]\n"
        );
        let world = captioned(styles, &text);
        let slide = slides(&world).remove(0);
        let picture = frame(slide.split("<p:pic>").nth(1).unwrap());
        let body = shape(&slide, "Beside it");
        assert_eq!(body.contains('\u{a0}'), beside, "{width}: {body}");
        if beside {
            continue;
        }
        let inset = body.split("tIns=\"").nth(1).unwrap();
        let inset: f64 = inset.split('"').next().unwrap().parse().unwrap();
        let (_, room) = line_and_room(&world, body, "Beside it");
        let top = stretch(body)[0] + inset / 12_700.0 + room;
        let foot = picture[1] + picture[3];
        assert!(top >= foot - 0.1, "{top} above {foot}: {slide}");
    }
}

/// The caption of a figure that runs onto a second page of its slide stands
/// under all the figure holds (#1772).
#[test]
fn a_caption_on_a_second_page_stands_under_its_figure() {
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  grid { pptx-grid: table; }\n";
    let text = "  = Title\n\n  #figure[\n  Read this:\n\n  #image(\"a.svg\", alt: \"A box\", width: 150pt)\n\n  \
                #grid[\n  #cell[One]\n  #cell[Two]\n  ]\n  ][The box]\n";
    let slide = slides(&captioned(styles, text)).remove(0);
    let body = shape(&slide, "The box");
    let space = f64::from(space_before(body, "The box").unwrap()) / 100.0;
    // Past the picture and the table, which are over 100pt with their
    // spaces.
    assert!(space > 100.0, "{space}: {slide}");
}

/// Words under an image that takes a whole line, which layout sets on the
/// next, stand clear under the image, at their size, whatever is above
/// (#1772).
#[test]
fn words_under_an_image_as_wide_as_its_line_stand_under_it() {
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
         image { aspect-ratio: 8; }\n";
    for above in ["", "  Above\n\n"] {
        let text = format!(
            "  = Title\n\n{above}  #image(\"a.svg\", alt: \"A box\", width: 100%) Under\n\n  Below\n"
        );
        let world = captioned(styles, &text);
        let slide = slides(&world).remove(0);
        assert!(!slide.contains("fontScale"), "{slide}");
        let picture = frame(slide.split("<p:pic>").nth(1).unwrap());
        let body = shape(&slide, "Under");
        assert!(!body.contains('\u{a0}'), "{body}");
        let (line, room) = line_and_room(&world, body, "Under");
        let mut top = stretch(body)[0] + 3.6 + room;
        if !above.is_empty() {
            top += line + f64::from(space_before(body, "Under").unwrap()) / 100.0;
        }
        let foot = picture[1] + picture[3];
        assert!(
            (foot - 1.0..foot + 12.0).contains(&top),
            "{top} {picture:?}"
        );
    }
}

/// Words beside an image sized by its line, or at its natural size, stand
/// beside it as they do beside one as wide as a length: the line keeps the
/// width layout gives the image, and its baseline is the picture's foot
/// (#1797).
#[test]
fn words_beside_an_image_sized_by_its_line_stand_beside_it() {
    let styles =
        "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n";
    for width in [", width: 25%", ""] {
        for (open, close) in [("#figure[", "][The box]"), ("", ""), ("- ", "")] {
            let slide_of = |width: &str| {
                let text = format!(
                    "  = Title\n\n  {open}#image(\"a.svg\", alt: \"A box\"{width}) Beside it{close}\n\n  Below\n"
                );
                slides(&captioned(styles, &text)).remove(0)
            };
            let slide = slide_of(width);
            let picture = frame(slide.split("<p:pic>").nth(1).unwrap());
            let body = shape(&slide, "Beside it");
            let line = body.split("<a:p>").find(|p| p.contains("Beside it"));
            let line = line.unwrap();
            assert!(line.find('\u{a0}') < line.find("Beside it"), "{line}");
            // As with a length of the same width.
            let fixed = slide_of(&format!(", width: {}pt", picture[2]));
            let spacing = |slide: &str| {
                let body = shape(slide, "Beside it");
                let spc = body.split(" spc=\"").nth(1).unwrap();
                spc.split('"').next().unwrap().parse::<i32>().unwrap()
            };
            assert!((spacing(&slide) - spacing(&fixed)).abs() <= 2, "{line}");
            assert_eq!(
                stretch(body),
                stretch(shape(&fixed, "Beside it")),
                "{width}"
            );
        }
    }
}

/// The marker of an item that opens with an image as wide as its line is no
/// word beside it, also where the image is in a block of the item or in an
/// item in it (#1797).
#[test]
fn a_marker_is_no_word_beside_an_image() {
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  image { aspect-ratio: 8; }\n";
    let image = "#image(\"a.svg\", alt: \"A box\", width: 100%)";
    for item in [
        format!("- {image} Under it"),
        format!("- #figure[{image} Under it][The box]"),
        format!("- - {image} Under it"),
    ] {
        let text = format!("  = Title\n\n  {item}\n");
        let slide = slides(&captioned(styles, &text)).remove(0);
        let body = shape(&slide, "Under it");
        // The room is a space widened by its spacing; a marker may hold one
        // that is not.
        assert!(!body.contains(" spc=\""), "{item}: {body}");
    }
}

/// So do words beside an image that stands level with its text's top, above
/// the baseline (#1797).
#[test]
fn words_stand_beside_a_raised_image() {
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  image { align-point: top; }\n";
    let text = "  = Title\n\n  #image(\"a.svg\", alt: \"A box\", width: 2%) Beside it\n";
    let slide = slides(&captioned(styles, text)).remove(0);
    assert!(shape(&slide, "Beside it").contains('\u{a0}'), "{slide}");
}

/// The image keeps its room on the steps that hide it, and on a slide that
/// runs past its page, whose pictures are made smaller, the words stay
/// under it (#1797).
#[test]
fn an_image_sized_by_its_line_on_steps_and_tall_slides() {
    let styles =
        "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n";
    let image = "#image(\"a.svg\", alt: \"A box\", width: 25%)";
    let text = format!("  = Title\n\n  #uncover(on: \"2-\")[{image}] Beside it\n");
    for slide in slides(&captioned(styles, &text)) {
        assert!(shape(&slide, "Beside it").contains('\u{a0}'), "{slide}");
    }
    // One that takes another's place has the words under it, and one that
    // comes in alone beside it.
    let only = |on: &str| format!("#only(on: \"{on}\")[{image}]");
    let text = format!("  = Title\n\n  {} {} Beside it\n", only("1"), only("2"));
    for slide in slides(&captioned(styles, &text)) {
        assert!(!shape(&slide, "Beside it").contains('\u{a0}'), "{slide}");
    }
    let text = format!("  = Title\n\n  {} Beside it\n", only("2-"));
    let rooms: Vec<bool> = slides(&captioned(styles, &text))
        .iter()
        .map(|slide| shape(slide, "Beside it").contains('\u{a0}'))
        .collect();
    assert_eq!(rooms, [false, true]);
    let image = "#image(\"a.svg\", alt: \"A box\", width: 70%)";
    let text = format!("  = Title\n\n  {image} Beside it\n\n  {image} Last\n");
    let slide = slides(&captioned(styles, &text)).remove(0);
    assert!(!shape(&slide, "Beside it").contains('\u{a0}'), "{slide}");
}

/// A figure's image between its words keeps its place on the steps that hide
/// it, and none where a placeholder holds it (#1772).
#[test]
fn a_figures_image_between_words_keeps_its_place_or_none() {
    let image = "#uncover(on: \"2-\")[#image(\"a.svg\", alt: \"A box\", width: 60pt)]";
    let text = format!("  = Title\n\n  #figure[Above\n\n  {image}\n\n  Under it][The box]\n");
    let wide =
        "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n";
    for (styles, room) in [(wide, true), ("", false)] {
        let slides = slides(&captioned(styles, &text));
        assert_eq!(slides.len(), 1, "one slide with a click");
        let body = shape(&slides[0], "Under it");
        let space = space_before(body, "Under it").unwrap_or(0);
        assert_eq!(space > 3000, room, "{space}");
    }
}

/// PowerPoint sets an image that hangs below its line apart from the text,
/// whose last line is no deeper for it: the room is before what follows.
#[test]
fn text_after_a_lowered_image_stands_where_layout_sets_it() {
    // A formula keeps the lines in PowerPoint's own spacing.
    let above = |fields: &str| {
        let text = format!(
            "  = Title\n\n  Words $x$ here. \\\n  And #image(\"a.svg\", alt: \"A box.\"{fields}) more.\n\n  \
             #grid[\n  #cell[One]\n  ]\n\n  After\n"
        );
        let mut world = world("image { width: 45pt; }\n", &text);
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"40\">\
                   <rect width=\"60\" height=\"40\"/></svg>";
        world.set_file("a.svg", svg.as_bytes()).unwrap();
        let slide = &slides(&world)[0];
        let body = shape(slide, "After");
        f64::from(space_before(body, "After").unwrap()) / 100.0
    };
    // It hangs 30pt below the baseline, 26pt further than the text.
    let more = above(", baseline: 0%") - above("");
    assert!((26.0..=27.0).contains(&more), "{more}");
}

/// A paragraph keeps the room of what stands between it and the one before,
/// however narrow that is, at either side of the text (#1787).
#[test]
fn a_paragraph_keeps_clear_of_a_narrow_box_above_it() {
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  .end { align: end; }\n";
    let image = "#image(\"a.svg\", alt: \"A box\", width: 40pt)";
    let texts = [
        format!("  = Title\n\n  First\n\n  {image}\n\n  Second\n"),
        format!("  = Title\n\n  First\n\n  #card(class: \"end\")[{image}]\n\n  Second\n"),
        format!("  = Title\n\n  - First\n\n    {image}\n\n  - Second\n"),
    ];
    for text in texts {
        let world = captioned(styles, &text);
        let slide = slides(&world).remove(0);
        let picture = frame(slide.split("<p:pic>").nth(1).unwrap());
        let body = shape(&slide, "Second");
        let space = f64::from(space_before(body, "Second").unwrap()) / 100.0;
        // Below its top inset, a line of 11pt and the space.
        let (line, room) = line_and_room(&world, body, "Second");
        let top = stretch(body)[0] + 3.6 + line + space + room;
        let foot = picture[1] + picture[3];
        assert!((foot..foot + 24.0).contains(&top), "{top} {picture:?}");
    }
}

/// The placeholders of a declared layout are its areas with PowerPoint's
/// insets around them, so text starts where layout starts it and what it
/// places does, also at the slide's edge; the picture's is its area
/// (#1903, D-1903-1).
#[test]
fn text_starts_on_the_edges_of_a_declared_layouts_areas() {
    let table = "#grid[\n#cell[One]\n#cell[Two]\n]";
    for (left, width) in [(5.0, 40.0), (0.0, 45.0)] {
        let styles = format!(
            "slide-layout \"D\" {{ title: area({left}%, 5%, {width}%, 15%); \
             body: area({left}%, 25%, {width}%, 65%); aside: area(50%, 25%, 45%, 35%); \
             picture: area(50%, 60%, 45%, 30%); }}\n\
             slide {{ slide-layout: \"D\"; }}\ncard {{ slide-area: aside; }}\n"
        );
        let text = format!("  = Title\n\n  First\n\n  {table}\n\n  Second\n\n  #card[Beside]\n");
        let world = world(&styles, &text);
        let slide = slides(&world).remove(0);
        let layouts = parts(&world, "ppt/slideLayouts/slideLayout");
        let layout = layouts.iter().find(|l| l.contains("name=\"D\"")).unwrap();
        let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
        let table = frame(&table.replace("p:xfrm", "a:xfrm"));
        let (left, width) = (left * 4.0, width * 4.0);
        assert!((table[0] - left).abs() < 0.1, "{table:?}");
        let at = |xml: &str, [x, y, width, height]: [f64; 4]| {
            let own = frame(xml);
            let wanted = [x - 7.2, y - 3.6, width + 14.4, height + 7.2];
            for (own, wanted) in own.iter().zip(wanted) {
                assert!((own - wanted).abs() < 0.1, "{own} is not {wanted}: {xml}");
            }
        };
        // The title's starts where that puts its first line on layout's
        // baseline (D-1969-1).
        let title = shape(layout, "type=\"title\"");
        let [_, top, _, height] = frame(title);
        assert!((top - 11.4).abs() < 6.0, "{title}");
        at(title, [left, top + 3.6, width, height - 7.2]);
        assert!((top + height - 63.6).abs() < 0.1, "{title}");
        // So do the texts', a little above their areas.
        for (idx, area) in [
            (1, [left, 75.0, width, 195.0]),
            (10, [200.0, 75.0, 180.0, 105.0]),
        ] {
            let text = shape(layout, &format!("idx=\"{idx}\""));
            let [_, top, _, height] = frame(text);
            let up = 71.4 - top;
            assert!((0.0..8.0).contains(&up), "{text}");
            let [x, y, width, tall] = area;
            at(text, [x, y - up, width, tall + up]);
            assert!((top + height - (y + tall + 3.6)).abs() < 0.1, "{text}");
        }
        let picture = frame(shape(layout, "type=\"pic\""));
        assert_eq!(picture, [200.0, 180.0, 180.0, 90.0]);
        // The title and the texts keep their layout's places across.
        assert!(shape(&slide, "Title").contains("<p:spPr/>"), "{slide}");
        for (text, left, width) in [("First", left, width), ("Beside", 200.0, 180.0)] {
            let body = shape(&slide, text);
            if !body.contains("<p:spPr/>") {
                let [x, _, across, _] = frame(body);
                assert!((x + 7.2 - left).abs() < 0.1 && (across - 14.4 - width).abs() < 0.1);
            }
        }
    }
}

/// Where the title's area touches the body's, the title keeps its
/// placeholder though a step moves the body down, and so does one at the
/// slide's top edge though the body starts higher (#1903, D-1969-1).
#[test]
fn a_title_keeps_its_place_above_a_touching_body() {
    // The space below the title brings the text down to the body's area.
    let title = |area: &str, body: &str, text: &str| {
        let styles = format!(
            "heading {{ space-after: 45pt; }}\nslide-layout \"D\" {{ title: {area}; body: {body}; }}\nslide {{ slide-layout: \"D\"; }}\n"
        );
        let text = format!("  = Title\n\n{text}");
        let slides = slides(&world(&styles, &text));
        let titles = slides.iter().map(|s| shape(s, "Title").to_owned());
        titles.collect::<Vec<_>>()
    };
    let stepped = "  First\n\n  #draw(width: 60pt)[\n    #shape(rect((0, 0), (4, 1)))\n    \
                   #only(\"2-\")[#shape(rect((1, 0), (2, 1)))]\n  ]\n\n  Below\n";
    let own = title("area(5%, 5%, 90%, 20%)", "area(5%, 25%, 90%, 65%)", stepped);
    assert!(own.iter().all(|t| t.contains("<p:spPr/>")), "{own:?}");
    let own = title("area(0%, 0%, 100%, 40%)", "area(5%, 40%, 90%, 50%)", TABLE);
    assert!(own[0].contains("<p:spPr/>"), "{own:?}");
}

/// Text in columns narrower than its area keeps the width of its set where
/// boxes stand on its lines, though it starts where the area does (#1903).
#[test]
fn columns_narrower_than_their_area_are_divided_as_layout_divides_them() {
    let width = |end: &str| {
        // Padded so that PowerPoint's first line, which has layout's
        // spacing, starts at the top of the area, well below the title.
        let styles = format!(
            "card.two {{ columns: 2; column-gap: 20pt; padding: 27.4pt {end} 0pt 0pt; }}\n\
             card.box {{ background: #fff4d6; }}\n"
        );
        let text = "  = Title\n\n  #card(class: \"two\")[\n    #card(class: \"box\")[Alpha]\n\n    Another paragraph.\n\n    \
                    A third one.\n\n    The last.\n  ]\n";
        let mut world = World::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
             lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
             [components]\nmulticol = {}\n\n[variants.a]\ntargets = [\"pptx\"]\n",
        )
        .unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        world
            .set_source("styles/main.fsty", &format!("{STYLES}{styles}"))
            .unwrap();
        world
            .set_source("main.fol", &format!("{ELEMENTS}#slide[\n{text}\n]\n"))
            .unwrap();
        let slide = slides(&world).remove(0);
        let body = shape(&slide, "Alpha").to_owned();
        assert!(body.contains("numCol=\"2\""), "{body}");
        body
    };
    // As wide as its area, if shorter (D-1902-1).
    let [x, _, across, _] = frame(&width("0pt"));
    assert!((x - 12.8).abs() < 0.1, "{x}");
    assert!((across - (360.0 + 14.4)).abs() < 0.1, "{across}");
    let [x, _, across, _] = frame(&width("60pt"));
    assert!((x - 12.8).abs() < 0.1, "{x}");
    assert!((across - (300.0 + 14.4)).abs() < 1.1, "{across}");
}

/// In a deck that declares no layout, text starts and ends across the slide
/// at the margins of the page layout sets it on, where what layout places
/// does, on each of its masters (#1812).
#[test]
fn text_starts_at_the_margins_of_a_deck_without_layouts() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.a]\ntargets = [\"pptx\"]\n";
    let slide = |class: &str| {
        format!(
            "#slide{class}[\n= Title\n\nFirst\n\n#grid[\n#cell[One]\n#cell[Two]\n]\n\nSecond\n]\n"
        )
    };
    for footer in ["", "footer { content: slide-number(); }"] {
        let mut world = World::new(manifest).unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        let styles = format!(
            "slide-master \"Wide\" {{ slide-size: 400pt 300pt; margin-inner: 60pt; margin-outer: 40pt; }}\n\
             slide-master \"M\" {{ slide-size: 400pt 300pt; {footer} }}\n\
             .wide {{ slide-master: \"Wide\"; }}\nheading {{ slide-role: title; }}\n"
        );
        world.set_source("styles/main.fsty", &styles).unwrap();
        let text = format!("{}\n{}", slide(""), slide("(class: \"wide\")"));
        world.set_source("main.fol", &text).unwrap();
        let slides = slides(&world);
        let layouts = parts(&world, "ppt/slideLayouts/slideLayout");
        let masters = parts(&world, "ppt/slideMasters/slideMaster");
        assert_eq!((slides.len(), layouts.len(), masters.len()), (2, 2, 2));
        for (i, (left, right)) in [(20.0, 380.0), (60.0, 360.0)].into_iter().enumerate() {
            let table = slides[i].split("<p:graphicFrame>").nth(1).expect("a table");
            let table = frame(&table.replace("p:xfrm", "a:xfrm"));
            assert!((table[0] - left).abs() < 0.1, "{table:?}");
            let body = frame(shape(&slides[i], "First"));
            // Inside PowerPoint's insets of 7.2pt.
            let own = [
                body,
                frame(shape(&layouts[i], "type=\"title\"")),
                frame(shape(&layouts[i], "idx=\"1\"")),
                frame(shape(&masters[i], "type=\"title\"")),
                frame(shape(&masters[i], "type=\"body\"")),
            ];
            for [x, y, width, height] in own {
                assert!((x + 7.2 - left).abs() < 0.1, "{x} {left}");
                assert!((x + width - 7.2 - right).abs() < 0.1, "{x} {width}");
                let foot = if footer.is_empty() { 288.7 } else { 277.6 };
                assert!(y + height < foot, "{y} {height}");
            }
        }
    }
}

/// The words below a figure's image in a cell of a grid kept a table stand
/// clear under it, as the first of the cell do (#1797).
#[test]
fn words_in_a_tables_cell_stand_under_an_image() {
    let styles = "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n\
                  grid { pptx-grid: table; }\n";
    let image = "#image(\"a.svg\", alt: \"A box\", width: 60pt)";
    for above in ["", "  Above\n\n"] {
        let text = format!(
            "  = Title\n\n  #figure[\n  #grid[\n  #cell[\n{above}  {image}\n\n  Under it\n  ]\n  #cell[Two]\n  ]\n  ][The box]\n"
        );
        let slide = slides(&captioned(styles, &text)).remove(0);
        let picture = frame(slide.split("<p:pic>").nth(1).unwrap());
        let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
        let at = frame(&table.replace("p:xfrm", "a:xfrm"));
        let cell = table.split("<a:tc>").nth(1).unwrap();
        let margin = cell.split("marT=\"").nth(1).expect("a top margin");
        let margin: f64 = margin.split('"').next().unwrap().parse().unwrap();
        let mut top = at[1] + margin / 12_700.0;
        if !above.is_empty() {
            top += 13.2 + f64::from(space_before(cell, "Under it").unwrap()) / 100.0;
        }
        let foot = picture[1] + picture[3];
        assert!((foot..foot + 20.0).contains(&top), "{top} {picture:?}");
        // The other cell's text is at the top of its own.
        let other = table.split("<a:tc>").nth(2).unwrap();
        assert!(!other.contains("anchor="), "{other}");
        let other = other.split("marT=\"").nth(1).unwrap();
        let other: f64 = other.split('"').next().unwrap().parse().unwrap();
        assert!(other / 12_700.0 < 10.0, "{other}");
    }
}

const WIDE: &str =
    "slide-layout \"P\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }\n";

/// A figure between paragraphs, whose caption stands below its picture.
fn between(above: usize, below: usize) -> String {
    let image = "#image(\"a.svg\", alt: \"A box\", width: 60pt)";
    let mut text = String::from("  = Title\n\n");
    for i in 0..above {
        text.push_str(&format!("  Above {i}\n\n"));
    }
    text.push_str(&format!("  #figure[{image}][The box]\n\n"));
    for i in 0..below {
        text.push_str(&format!("  Below {i}\n\n"));
    }
    text
}

/// The caption of a figure that no placeholder takes keeps the room of the
/// picture above it (#1797).
#[test]
fn a_caption_between_paragraphs_stands_under_its_picture() {
    let slide = slides(&captioned(WIDE, &between(1, 1))).remove(0);
    let picture = frame(slide.split("<p:pic>").nth(1).unwrap());
    let body = shape(&slide, "The box");
    let space = f64::from(space_before(body, "The box").unwrap()) / 100.0;
    let top = stretch(body)[0] + 3.6 + 13.2 + space;
    let foot = picture[1] + picture[3];
    assert!((foot..foot + 20.0).contains(&top), "{top} {picture:?}");
}

/// A slide too tall for its picture alone to be made smaller has its text
/// shrunk with it, the caption under the picture (#1797).
#[test]
fn a_tall_slides_text_shrinks_with_its_picture() {
    let slides = slides(&captioned(WIDE, &between(4, 4)));
    assert_eq!(slides.len(), 1);
    let picture = frame(slides[0].split("<p:pic>").nth(1).unwrap());
    assert!((18.0..60.0).contains(&picture[2]), "{picture:?}");
    let body = shape(&slides[0], "The box");
    let scale = body.split("fontScale=\"").nth(1).expect("shrunk text");
    let scale: f64 = scale.split('"').next().unwrap().parse().unwrap();
    assert!((50_000.0..100_000.0).contains(&scale), "{scale}");
    let space = f64::from(space_before(body, "The box").unwrap()) / 100.0;
    assert!(space >= picture[3], "{space} {picture:?}");
    let [top, height] = stretch(body);
    assert!(picture[1] > top && picture[1] + picture[3] < top + height);
}

/// One too tall even so is split, its picture at its size on the slide of
/// its caption, and clear of its text (#1797).
#[test]
fn a_split_slides_picture_is_with_its_caption() {
    for (styles, above) in [
        ("", 14),
        ("slide { slide-overflow: split; }\n", 14),
        ("", 11),
    ] {
        let world = captioned(&format!("{WIDE}{styles}"), &between(above, 6));
        let slides = slides(&world);
        assert!(slides.len() > 1);
        let with: Vec<&String> = slides.iter().filter(|s| s.contains("<p:pic>")).collect();
        assert_eq!(with.len(), 1);
        let picture = frame(with[0].split("<p:pic>").nth(1).unwrap());
        assert!((picture[2] - 60.0).abs() < 0.1, "{picture:?}");
        let body = shape(with[0], "The box");
        let (line, room) = line_and_room(&world, body, "The box");
        let mut top = 3.6 + stretch(body)[0] + room;
        // The lines above it on its slide, with their spaces.
        let before = body.split("The box").next().unwrap();
        let lines = before.matches("Above ").count();
        if lines > 0 {
            top += line * lines as f64 + 9.0 * (lines - 1) as f64;
            top += f64::from(space_before(body, "The box").unwrap()) / 100.0;
        }
        let foot = picture[1] + picture[3];
        assert!(top >= foot - 0.1, "{top} {picture:?}");
        assert!(foot < 300.0, "{picture:?}");
    }
}

/// The pictures above all a tall slide's text keep their shape, and those of
/// one paragraph fit a slide of a split one (#1797).
#[test]
fn a_tall_slides_pictures_keep_their_shape_and_its_page() {
    let image = |width: u32| format!("#image(\"a.svg\", alt: \"A box\", width: {width}pt)");
    let lines = |n: usize| (0..n).fold(String::new(), |out, i| out + &format!("  Line {i}\n\n"));
    let texts = [
        // The picture first, shrunk with the text.
        (
            format!("  #figure[{}][The box]\n\n{}", image(80), lines(8)),
            1,
        ),
        // Two pictures under one paragraph of a slide that is split.
        (
            format!(
                "{}  {}\n\n  {}\n\n{}",
                lines(8),
                image(230),
                image(230),
                lines(8)
            ),
            2,
        ),
    ];
    for (text, pictures) in texts {
        let slides = slides(&captioned(WIDE, &format!("  = Title\n\n{text}")));
        let drawn: Vec<[f64; 4]> = slides
            .iter()
            .flat_map(|s| s.split("<p:pic>").skip(1).map(frame))
            .collect();
        assert_eq!(drawn.len(), pictures);
        for [_, top, width, height] in drawn {
            assert!((width / height - 2.0).abs() < 0.02, "{width} by {height}");
            assert!(top >= 0.0 && top + height <= 300.0, "{top} + {height}");
        }
    }
}

/// A picture that fills the first page shares the first slide of a split one
/// with the text's first block, which stands below it (#1797).
#[test]
fn a_picture_above_all_the_text_of_a_split_slide_leaves_it_room() {
    let lines = (0..20).fold(String::new(), |out, i| out + &format!("  Line {i}\n\n"));
    let image = "#image(\"a.svg\", alt: \"A box\", width: 420pt)";
    let slides = slides(&captioned(
        WIDE,
        &format!("  = Title\n\n  {image}\n\n{lines}"),
    ));
    assert!(slides.len() > 1);
    let [_, top, _, height] = frame(slides[0].split("<p:pic>").nth(1).unwrap());
    let body = slides[0]
        .split("<p:sp>")
        .find(|s| s.contains("Line 0"))
        .unwrap();
    let below = stretch(body)[0] + 3.6;
    assert!(top + height <= below + 1.0, "{top} + {height}, {below}");
    assert!(slides[1..].iter().all(|s| !s.contains("<p:pic>")));
}

/// On a slide split around its pictures, a picture stands in one place on
/// every step, those that leave out the text above it too (#1797).
#[test]
fn a_split_slides_picture_stays_on_its_part_on_every_step() {
    let image = "#image(\"a.svg\", alt: \"A box\", width: 60pt)";
    let mut text = String::from("  = Title\n\n");
    for i in 0..8 {
        text.push_str(&format!("  Above {i}\n\n"));
    }
    text.push_str("  #uncover(on: \"2-\")[Later]\n\n");
    text.push_str(&format!("  #figure[{image}][The box]\n\n"));
    for i in 0..9 {
        text.push_str(&format!("  Below {i}\n\n"));
    }
    let slides = slides(&captioned(WIDE, &text));
    let places: Vec<[f64; 4]> = slides
        .iter()
        .filter_map(|s| s.split("<p:pic>").nth(1).map(frame))
        .collect();
    assert_eq!(places.len(), 2, "one a step");
    assert_eq!(places[0], places[1]);
    for slide in slides.iter().filter(|s| s.contains("<p:pic>")) {
        assert!(slide.contains("The box"), "{slide}");
    }
}

/// An image made smaller to fit its slide keeps the alignment of its text,
/// and those of one line keep their places beside each other (#1842).
#[test]
fn an_image_made_smaller_keeps_its_alignment() {
    // A tall image, whose text is 360pt wide from 20pt on.
    let image = |width: u32| format!("#image(\"a.svg\", alt: \"A box\", width: {width}pt)");
    let figure = |align: &str| format!("figure {{ align: {align}; }}\n");
    let role = "figure { slide-role: picture; }\n";
    let plain = |images: &str| format!("  = Title\n\n  Above\n\n  {images}\n\n  Below\n");
    let captioned = plain(&format!("#figure[{}][The box]", image(300)));
    let two = plain(&format!("{} {}", image(200), image(100)));
    let align = |align: &str| format!("doc {{ align: {align}; }}\n");
    // The left edge, middle or right edge of what is drawn.
    let cases = [
        (figure("center"), &captioned, 0.5, 200.0),
        (role.to_owned() + &figure("center"), &captioned, 0.5, 200.0),
        (figure("end"), &captioned, 1.0, 380.0),
        (figure("start"), &captioned, 0.0, 20.0),
        (align("center"), &two, 0.5, 200.0),
        (align("end"), &two, 1.0, 380.0),
        (align("start"), &two, 0.0, 20.0),
    ];
    for (styles, text, share, at) in cases {
        let mut world = world(&styles, text);
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="50"><rect width="60" height="50"/></svg>"#;
        world.set_file("a.svg", svg.as_bytes().to_vec()).unwrap();
        let slides = slides(&world);
        assert_eq!(slides.len(), 1, "{styles}{text}");
        let drawn: Vec<[f64; 4]> = slides[0].split("<p:pic>").skip(1).map(frame).collect();
        let last = drawn.last().expect("a picture");
        assert!(drawn[0][2] < 199.0, "{styles}: not made smaller: {drawn:?}");
        let (left, right) = (drawn[0][0], last[0] + last[2]);
        let place = left + (right - left) * share;
        assert!(
            (place - at).abs() < 0.2,
            "{styles}{text}: {place} {drawn:?}"
        );
        // As far apart as their size makes them.
        if let [a, b] = drawn[..] {
            let gap = b[0] - a[0] - a[2];
            assert!((0.0..4.0).contains(&gap), "{drawn:?}");
        }
    }
}

/// Images of a line that take turns are each aligned as they stand on their
/// step (#1842).
#[test]
fn images_that_take_turns_keep_their_alignment() {
    let image = "#image(\"a.svg\", alt: \"A box\", width: 120pt)";
    let text = format!(
        "  = Title\n\n  #only(\"1\")[{image}] #only(\"2\")[{image}]\n\n  \
         #draw(width: 100pt)[\n    #shape(rect((0, 0), (10, 10)))\n    \
         #only(\"2-\")[#shape(rect((2, 2), (6, 6)))]\n  ]\n\n  Below\n"
    );
    for (align, share, at) in [
        ("start", 0.0, 20.0),
        ("center", 0.5, 200.0),
        ("end", 1.0, 380.0),
    ] {
        let mut world = world(&format!("doc {{ align: {align}; }}\n"), &text);
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="50"><rect width="60" height="50"/></svg>"#;
        world.set_file("a.svg", svg.as_bytes().to_vec()).unwrap();
        let slides = slides(&world);
        let images: Vec<[f64; 4]> = slides
            .iter()
            .flat_map(|slide| slide.split("<p:pic>").skip(1).map(frame))
            .filter(|f| (f[2] / f[3] - 1.2).abs() < 0.02)
            .collect();
        assert_eq!(images.len(), 2, "{align}");
        for [left, _, width, _] in &images {
            assert!(*width < 119.0, "not made smaller: {images:?}");
            // The space between them stands beside each.
            let place = left + width * share;
            assert!((place - at).abs() < 4.0, "{align}: {images:?}");
        }
    }
}

#[test]
fn a_drawings_formula_label_stands_clear_of_its_arrow() {
    // PowerPoint sets a formula lower in its box the taller it is, so that
    // the arrow ran through the 2 of `F / 2` (D-1912-1, #1912): an exact
    // line places its baseline, three quarters down.
    let world = world(
        "draw { export-as: native; }\narrow.under { label-side: below; }\n",
        "#draw(width: 13cm, alt: \"A force\")[\
         #arrow((0, 0), (4, 0), label: $F / 2$)\
         #arrow((5, 0), (9, 0), label: [half])\
         #arrow((10, 0), (14, 0), label: $F / 2$, class: \"under\")\
         #arrow((15, 0), (19, 0), label: $sqrt(l / g)$, class: \"under\")\
         #arrow((20, 0), (24, 0), label: $sqrt(l / g)$)\
         ]",
    );
    let slide = &slides(&world)[0];
    let slide = &slide[..slide.find("<mc:Fallback>").expect(slide)];
    let number = |text: &str, key: &str| -> f64 {
        let at = text.find(key).expect(text) + key.len();
        let rest = &text[at..];
        rest[..rest.find('"').unwrap()].parse().unwrap()
    };
    let arrow = slide.split("name=\"arrow\"").nth(1).expect(slide);
    let arrow = number(arrow, " y=\"") / 12_700.0;
    let labels: Vec<&str> = slide.split("txBox=\"1\"").skip(1).collect();
    assert_eq!(labels.len(), 5, "{slide}");
    let baseline = |label: &str| {
        let line = number(label, "<a:lnSpc><a:spcPts val=\"") / 100.0;
        // 1.2 times the size is PowerPoint's own spacing, not exact.
        assert!((line - 13.2).abs() > 0.4, "{line}");
        number(label, " y=\"") / 12_700.0 + 0.75 * line
    };
    // In real PowerPoint the fraction stands 0.07 of its size higher, and
    // its denominator's baseline half its size lower than the fraction's.
    let foot = baseline(labels[0]) - 0.07 * 11.0 + 0.5 * 11.0;
    assert!(foot < arrow - 2.0 && foot > arrow - 4.0, "{foot} {arrow}");
    // Under its arrow, its numerator's baseline is 0.59 of its size higher
    // and the F 0.5 tall.
    let top = baseline(labels[2]) - (0.07 + 0.59 + 0.5) * 11.0;
    assert!(top > arrow + 1.0 && top < arrow + 5.0, "{top} {arrow}");
    // Under its arrow, a root over a fraction touched it: it stands 3pt
    // lower than Folio's, whose baseline is 16pt below the arrow. Above it,
    // it stays 10.3pt above.
    let root = |label: &str| baseline(label) - 0.07 * 11.0 - arrow;
    assert!((root(labels[3]) - 19.1).abs() < 0.7, "{}", root(labels[3]));
    assert!((root(labels[4]) + 10.3).abs() < 0.7, "{}", root(labels[4]));
    let text = baseline(labels[1]);
    assert!(text < arrow - 3.0 && text > arrow - 9.0, "{text} {arrow}");
}

#[test]
fn the_first_slide_is_placed_as_the_slides_after_it() {
    // D-1957-1: the places of a slide's shapes, and the spaces and line
    // spacings of its text, do not depend on its being the first.
    fn placed(slide: &str) -> Vec<&str> {
        slide
            .split('<')
            .filter(|tag| {
                [
                    "a:off ",
                    "a:ext cx",
                    "a:spcPts ",
                    "a:bodyPr",
                    "a:normAutofit",
                ]
                .iter()
                .any(|name| tag.starts_with(name))
            })
            .collect()
    }
    let areas = [
        "",
        "heading { space-before: 30pt; leading: 8pt; }",
        "slide-layout \"L\" { body: area(5%, 5%, 90%, 85%); }",
    ];
    for styles in areas {
        for body in [
            "== Motion\n\nText.\n\nMore.",
            "== Motion\n\nText.\n\n#card[Boxed.]\n\nMore.",
            "== Motion\n\n#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n|---|---|\n| c | d |\n]\n\nText.",
            "Text.\n\n$ x = 1 $\n\nMore.",
            "$ x = 1 $\n\nMore.",
            "#figure[#draw(alt: \"A box\")[#shape(rect((0, 0), (4, 3)))]]\n\nText.",
        ] {
            let styles = format!("{styles}\ncard {{ background: #eee; padding: 4pt; }}");
            let text = format!("{body}\n]\n\n#slide[\n{body}");
            let slides = slides(&world(&styles, &text));
            assert_eq!(slides.len(), 2, "{body}");
            assert!(!placed(&slides[0]).is_empty());
            assert_eq!(placed(&slides[0]), placed(&slides[1]), "{styles}: {body}");
        }
    }
}

/// The space above most paragraphs of the body, the master's, in points.
fn common_space(world: &World) -> f64 {
    let master = parts(world, "ppt/slideMasters/slideMaster").remove(0);
    let styles = master.split("<p:bodyStyle>").nth(1).unwrap();
    let points = styles.split("<a:spcBef><a:spcPts val=\"").nth(1);
    let points = points.expect("the master's space between paragraphs");
    points.split('"').next().unwrap().parse::<f64>().unwrap() / 100.0
}

#[test]
fn list_items_stand_as_far_apart_as_in_the_pdf() {
    // The space above an item is what its lines, as far apart as layout's
    // (D-1960-1), leave of layout's distance (#1960), also in a deck without
    // anything placed beside text.
    let items = "  = Title\n\n  - One\n  - Two\n  - Three\n";
    for font in ["STIX Two Text", "Source Serif 4"] {
        let styles = format!(
            "doc {{ font: \"{font}\"; }}\nslide-master \"M\" {{ body {{ font-size: 20pt; }} }}\n"
        );
        for beside in ["", TABLE] {
            let world = world(&styles, &format!("{items}\n{beside}"));
            let apart = baseline(&world, "Three") - baseline(&world, "Two");
            let space = common_space(&world);
            let slide = slides(&world).remove(0);
            let line = 24.0 * spacing(&world, shape(&slide, "Two"), "Two");
            assert!((line + space - apart).abs() < 0.1, "{space} for {apart}");
        }
    }
}

#[test]
fn lines_closer_than_powerpoints_have_no_space_between() {
    let world = world(
        "doc { font: \"STIX Two Text\"; }\n\
         paragraph { leading: 0pt; space-before: 0pt; space-after: 0pt; }\n",
        "  = Title\n\n  First\n\n  Second\n\n  Third\n",
    );
    let slide = slides(&world).remove(0);
    assert!(!shape(&slide, "Second").contains("spcBef"), "{slide}");
    let master = parts(&world, "ppt/slideMasters/slideMaster").remove(0);
    let styles = master.split("<p:bodyStyle>").nth(1).unwrap();
    assert!(!styles.contains("spcBef"), "{styles}");
}

/// Titles stand on one height in PowerPoint, the PDF's, whatever their slides
/// hold and however long they are: at the top of the master's title, whose box
/// starts where that puts their first line on layout's baseline (#1969,
/// D-1969-1). Text alone on its slide starts where layout sets it too.
#[test]
fn titles_and_text_stand_as_high_as_layout_sets_them() {
    let next = "]\n\n#slide[\n";
    let long = "A title that is so long that it needs a second line of its own on the slide";
    let text = format!(
        "  = One\n\n  Alone\n{next}  = Two\n\n  Beside\n\n{TABLE}\n{next}  = {long}\n\n  Under\n"
    );
    let world = world("heading { font-size: 20pt; }\n", &text);
    let slides = slides(&world);
    assert_eq!(slides.len(), 3);
    // Titles follow the master, whose box ends where its area does.
    for (slide, title) in slides.iter().zip(["One", "Two"]) {
        let title = shape(slide, title);
        assert!(title.contains("<p:spPr/>"), "{title}");
        assert!(!title.contains("anchor="), "{title}");
    }
    let master = parts(&world, "ppt/slideMasters/slideMaster").remove(0);
    let layout = parts(&world, "ppt/slideLayouts/slideLayout").remove(0);
    let title = shape(&master, "type=\"title\"");
    assert!(title.contains("anchor=\"t\""), "{title}");
    let [_, top, _, height] = frame(title);
    assert_eq!(frame(shape(&layout, "type=\"title\""))[1], top);
    // One too tall for its area starts there too, in a taller box.
    let taller = frame(shape(&slides[2], "A title"));
    assert_eq!(taller[1], top);
    assert!(taller[3] > height, "{taller:?}");
    assert!((top + height - 63.6).abs() < 0.1, "{title}");
    // Near the area's top, by what PowerPoint's 20pt line has above its
    // baseline and layout's has not.
    assert!((top - 11.4).abs() < 6.0, "{title}");
    // The text of the first two starts alike, right under the title and above
    // the area declared for it; that of the third below the second line.
    let [alone, beside, under] = [
        frame(shape(&slides[0], "Alone")),
        frame(shape(&slides[1], "Beside")),
        frame(shape(&slides[2], "Under")),
    ];
    assert!((alone[1] - beside[1]).abs() < 0.1, "{alone:?} {beside:?}");
    assert!(alone[1] < 71.4 - 10.0, "{alone:?}");
    assert!(under[1] > alone[1] + 20.0, "{under:?}");
    // Down to the foot of the area.
    assert!((alone[1] + alone[3] - 273.6).abs() < 0.1, "{alone:?}");
    // The first line on the PDF's baseline, which is lower in a line of the
    // deck's spacing than in PowerPoint's own (D-1960-1).
    let line = 13.2 * spacing(&world, shape(&slides[0], "Alone"), "Alone");
    close(alone[1] + 3.6 + 0.75 * line, baseline(&world, "Alone"));
}

/// A title that its layout sets in the middle of its area stands there by
/// PowerPoint's own anchor (D-1969-1).
#[test]
fn a_title_set_in_the_middle_of_its_area_keeps_its_anchor() {
    let styles = "slide-layout \"C\" { title: area(5%, 5%, 90%, 15%); \
                  body: area(5%, 25%, 90%, 65%); aside: area(5%, 95%, 5%, 5%); \
                  title { align-content: center; } }\nslide { slide-layout: \"C\"; }\n";
    let world = world(styles, "  = Title\n\n  Text\n");
    let slide = slides(&world).remove(0);
    let title = shape(&slide, "Title");
    assert!(title.contains("anchor=\"ctr\""), "{title}");
    assert!(title.contains("<p:spPr/>"), "{title}");
    // And in PowerPoint's own new slides of that layout.
    let layouts = parts(&world, "ppt/slideLayouts/slideLayout");
    let layout = layouts.iter().find(|l| l.contains("name=\"C\"")).unwrap();
    assert!(shape(layout, "type=\"title\"").contains("anchor=\"ctr\""));
    assert!(!shape(layout, "idx=\"1\"").contains("anchor="));
    let master = parts(&world, "ppt/slideMasters/slideMaster").remove(0);
    // No title moved the master's box.
    let [_, top, _, height] = frame(shape(&master, "type=\"title\""));
    assert!((top - 11.4).abs() < 0.1 && (height - 52.2).abs() < 0.1);
}

/// Text beside a picture that its layout's placeholder holds stands in its own
/// placeholder, not below where the PDF slide sets the picture in the text
/// (D-1969-1).
#[test]
fn text_beside_a_picture_in_its_placeholder_stays_in_its_own() {
    let text = "  = Title\n\n  #figure[#image(\"a.svg\", alt: \"A box\")][The box]\n\n  Below\n";
    let slide = slides(&captioned("", text)).remove(0);
    let picture = slide.split("<p:pic>").nth(1).expect("a picture");
    assert!(frame(picture)[0] >= 220.0, "{picture}");
    assert!(shape(&slide, "Below").contains("<p:spPr/>"), "{slide}");
}

/// A title that follows such a picture stays in its placeholder too, not
/// over the text (D-1969-1).
#[test]
fn a_title_after_a_picture_in_its_placeholder_stays_in_its_own() {
    let text = "  #figure[#image(\"a.svg\", alt: \"A box\")][The box]\n\n  = Title\n\n  Below\n";
    let slide = slides(&captioned("", text)).remove(0);
    assert!(shape(&slide, "Title").contains("<p:spPr/>"), "{slide}");
}

/// A title that only a later step shows stands as high as other slides' do
/// (D-1969-1).
#[test]
fn a_title_from_a_later_step_stands_as_high_as_the_others() {
    let styles = "slide { slide-layout: \"Tall\"; }\n\
                  slide-layout \"Tall\" { title: area(5%, 5%, 90%, 30%); }\n";
    let text = format!("  #only(\"2-\")[= Late]\n\n{TABLE}\n]\n\n#slide[\n  = Plain\n\n{TABLE}");
    let slides = slides(&world(styles, &text));
    let late = slides.iter().find(|s| s.contains("Late")).unwrap();
    for (slide, title) in [(late, "Late"), (slides.last().unwrap(), "Plain")] {
        assert!(shape(slide, title).contains("<p:spPr/>"), "{slide}");
    }
}

/// The later parts of a split slide whose text layout aligns end in the
/// body's area (D-1969-1).
#[test]
fn aligned_text_of_a_split_slide_stays_in_its_area() {
    let styles = "slide { slide-overflow: split; align-content: center; slide-fit-margin: 30%; }\n";
    let lines = "  A line of the text.\n\n".repeat(5);
    let slides = slides(&world(
        styles,
        &format!("  = Title\n\n{lines}  #pause\n\n{lines}"),
    ));
    assert!(slides.len() > 1, "{}", slides.len());
    for slide in &slides {
        let body = shape(slide, "A line");
        if !body.contains("<p:spPr/>") {
            let [_, y, _, height] = frame(body);
            assert!(y + height < 273.6 + 0.1, "{body}");
        }
    }
}

/// Text that starts with another block on each step starts under the title on
/// each, not where the blocks of all steps would (D-1969-1).
#[test]
fn text_alone_starts_as_high_on_steps_that_show_other_blocks() {
    let text = "  = Title\n\n  #only(\"1\")[\n    One\n\n    Two\n\n    Three\n  ]\n\n  \
                #only(\"2\")[Alone]\n]\n\n#slide[\n  = Plain\n\n  Text\n";
    let slides = slides(&world("", text));
    let plain = frame(shape(slides.last().unwrap(), "Text"));
    assert!(slides.len() >= 2, "{slides:?}");
    for text in ["One", "Alone"] {
        let slide = slides.iter().find(|s| s.contains(text)).unwrap();
        let body = shape(slide, text);
        assert!((frame(body)[1] - plain[1]).abs() < 0.1, "{body}");
        assert!(!body.contains("fontScale"), "{body}");
    }
}

/// The parts of a slide split by its text's length start as high as each
/// other (D-1969-1).
#[test]
fn text_alone_starts_as_high_on_the_parts_of_a_split_slide() {
    let lines = "  A line of the text.\n\n".repeat(40);
    let styles = "slide { slide-overflow: split; }\n";
    let slides = slides(&world(styles, &format!("  = Title\n\n{lines}")));
    assert!(slides.len() > 1);
    let first = frame(shape(&slides[0], "A line"));
    assert!(first[1] < 71.4 - 5.0, "{first:?}");
    for slide in &slides {
        assert_eq!(frame(shape(slide, "A line")), first);
    }
}

/// Text that layout sets on a page after the title's stays in its placeholder
/// rather than over the title (D-1969-1).
#[test]
fn text_alone_that_layout_sets_on_the_next_page_stays_below_the_title() {
    let lines = "Line\\\n  ".repeat(16);
    let styles = "paragraph { breakable: false; }\n";
    let slide = slides(&world(styles, &format!("  = Title\n\n  {lines}End\n"))).remove(0);
    let title = frame(&parts(&world("", "  = Title\n"), "ppt/slideLayouts/slideLayout")[0]);
    assert!(
        stretch(shape(&slide, "Line"))[0] >= title[1] + 15.0,
        "{slide}"
    );
}

/// Each layout's title box starts where its own slides need it, so that a
/// title laid out far from one layout's area moves no other's, and one that
/// its layout centres stays in the middle of its area (D-1969-1).
#[test]
fn a_layouts_title_box_starts_where_its_own_slides_need_it() {
    let styles = "slide-layout \"Low\" { title: area(5%, 60%, 90%, 15%); }\n\
                  slide-layout \"Middle\" { title: area(5%, 5%, 90%, 15%); \
                  body: area(5%, 25%, 40%, 65%); aside: area(50%, 25%, 45%, 65%); \
                  title { align-content: center; } }\n\
                  slide-layout \"Unused\" { title: area(5%, 5%, 40%, 15%); }\n\
                  slide { slide-layout: \"L\"; }\nslide.low { slide-layout: \"Low\"; }\n\
                  slide.middle { slide-layout: \"Middle\"; }\nheading { font-size: 24pt; }\n";
    let text = "  = One\n]\n\n#slide(class: \"low\")[\n  = Two\n]\n\n\
                #slide(class: \"middle\")[\n  = Three\n\n  Text\n";
    let world = world(styles, text);
    let layouts = parts(&world, "ppt/slideLayouts/slideLayout");
    let top = |name: &str| {
        let layout = layouts
            .iter()
            .find(|l| l.contains(&format!("name=\"{name}\"")));
        frame(shape(layout.unwrap(), "type=\"title\""))[1]
    };
    let raised = 11.4 - top("L");
    assert!((0.5..12.0).contains(&raised.abs()), "{raised}");
    // A layout no slide is on starts as those do.
    assert!((top("Unused") - top("L")).abs() < 0.1, "{}", top("Unused"));
    assert!((top("Middle") - 11.4).abs() < 0.1, "{}", top("Middle"));
    let slides = slides(&world);
    assert!(shape(&slides[2], "Three").contains("anchor=\"ctr\""));
    assert!(shape(&slides[2], "Three").contains("<p:spPr/>"));
}

/// The part of a template that is its slide's title stands on layout's
/// baseline too, in the master's title size (D-1969-1).
#[test]
fn a_title_that_a_template_makes_stands_on_layouts_baseline() {
    let set = |size: &str, name: &str, area: &str| {
        let styles = format!(
            "slide-master \"M\" {{ slide-size: 400pt 300pt; title {{ font-size: {size}; }} }}\n\
             slide-layout \"L\" {{ title: area(5%, {area}, 90%, 15%); \
             body: area(5%, 60%, 90%, 35%); }}\nslide {{ slide-layout: \"L\"; }}\n\
             card header box {{ slide-role: title; }}\n\
             render card {{ header: stack(box(\"{name}\")); body: slot(body); }}\n"
        );
        let world = world(&styles, "  #card[Text]\n");
        let slide = slides(&world).remove(0);
        assert!(shape(&slide, "Named").contains("type=\"title\""), "{slide}");
        assert!(shape(&slide, "Named").contains("<p:spPr/>"), "{slide}");
        let layouts = parts(&world, "ppt/slideLayouts/slideLayout");
        let layout = layouts.iter().find(|l| l.contains("name=\"L\"")).unwrap();
        let text = baseline(&world, "Text") - 11.0 * 1.036;
        let line = spacing(&world, shape(&slide, "Named"), "Named");
        (frame(shape(layout, "type=\"title\""))[1] + 3.6, text, line)
    };
    let top = |size: &str| set(size, "Named", "5%").0;
    // One so large that it would leave the slide starts at its top, with
    // nothing but the room its line's spacing leaves above it past that.
    let (large, _, line) = set("36pt", "Named", "5%");
    close(large + 0.75 * 1.2 * 36.0 * line - 1.036 * 36.0, 0.0);
    // One that takes two lines in its size and would reach the text below it
    // ends there.
    let (large, text, line) = set("44pt", "Named in quite a few words", "45%");
    close(large + 2.0 * 1.2 * 44.0 * line, text);
    // Text twice as large reaches higher from the same baseline.
    let (own, large) = (top("11pt"), top("22pt"));
    assert!((8.0..13.2).contains(&(own - large)), "{own} {large}");
}

/// A paragraph of the fixture's body long enough for several lines.
const LONG: &str = "Alpha words that go on until the line is full, and then on over \
                    several more of them, so that the distance between two lines of the paragraph \
                    can be read off its last word, which is omega";

#[test]
fn lines_of_a_paragraph_stand_as_far_apart_as_in_the_pdf() {
    // The master's text style holds what most paragraphs have, a paragraph
    // with another leading its own, and so do a table's cells, which the
    // master's style does not reach (#1986).
    let rule = "card { leading: 12pt; }\n";
    let text = format!("  = Title\n\n  {LONG}\n\n  Second\n\n  Third\n\n  #card[Apart]\n\n{TABLE}");
    let world = world(rule, &text);
    let slide = slides(&world).remove(0);
    let body = shape(&slide, "Alpha");
    let own = |text: &str| {
        let paragraph = body.split("<a:p>").find(|p| p.contains(text));
        paragraph.unwrap().contains("<a:lnSpc>")
    };
    assert_eq!(["Alpha", "Second", "Apart"].map(own), [false, false, true]);
    let line = 13.2 * spacing(&world, body, "Alpha");
    let reach = baseline(&world, "omega") - baseline(&world, "Alpha");
    let lines = (reach / line).round();
    assert!(lines >= 2.0, "{lines}");
    assert!((lines * line - reach).abs() < 0.1, "{line} for {reach}");
    // Source Serif 4's lines are 1.371 of its size tall.
    let apart = 11.0 * 1.371 + 12.0;
    close(13.2 * spacing(&world, body, "Apart"), apart);
    let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
    let cells = table.split("<a:tc>").skip(1);
    for cell in cells {
        let percent = cell.split("<a:spcPct val=\"").nth(1).expect("a percentage");
        let percent: f64 = percent.split('"').next().unwrap().parse().unwrap();
        let leading = 11.0 * 0.65;
        assert!(
            (13.2 * percent / 100_000.0 - 11.0 * 1.371 - leading).abs() < 1.0,
            "{cell}"
        );
    }
}

/// Where PowerPoint sets the baseline of the last line of `cell`, whose text
/// is `lines` lines of 11pt Source Serif 4, in a row from `top` that is
/// `height` tall, in points.
fn last_baseline(cell: &str, (top, height): (f64, f64), lines: f64) -> f64 {
    let number = |before: &str| -> Option<f64> {
        let after = cell.split(before).nth(1)?;
        after.split('"').next()?.parse().ok()
    };
    let margin = |name: &str| number(&format!("{name}=\"")).unwrap() / 12_700.0;
    let single = 13.2;
    let below = single - DROP;
    let (line, drop) = match number("<a:spcPct val=\"") {
        Some(percent) => (single * percent / 100_000.0, 0.75),
        None => (single, DROP / single),
    };
    let spaces: f64 = (cell.split("<a:spcBef><a:spcPts val=\"").skip(1))
        .map(|s| s.split('"').next().unwrap().parse::<f64>().unwrap() / 100.0)
        .sum();
    // The last line has only a single one's part below its baseline.
    let last = (lines - 1.0) * line + spaces + line * drop;
    let (above, under) = (margin("marT"), margin("marB"));
    let free = height - above - under - (last + below);
    assert!(free > -0.2, "the row grows by {free}: {cell}");
    let down = match cell {
        c if c.contains("anchor=\"ctr\"") => free / 2.0,
        c if c.contains("anchor=\"b\"") => free,
        _ => 0.0,
    };
    top + above + down + last
}

/// The text of a table's cells stands where the PDF sets it, whatever their
/// padding and alignment (#1986), and a formula alone in one too.
#[test]
fn a_tables_text_stands_on_the_pdfs_baselines() {
    let grid = "  = Title\n\n  #grid(column-tracks: (1fr, 1fr))[\n\
                #cell[Upper]\n#cell[Beside \\ under]\n\
                #cell[\nFirst\n\nlast\n]\n#cell[$7$]\n]\n";
    // Two lines with too little padding above them start at their cell's top.
    let tight = |styles: &str| {
        ["padding: 1pt", "padding: 0pt"]
            .iter()
            .any(|p| styles.contains(p))
    };
    for styles in [
        "",
        "cell { padding: 1pt; }\n",
        "cell { padding: 14pt 20pt; border: 1pt solid; }\n",
        "cell { align-content: center; }\n",
        "cell { align-content: end; }\n",
        "cell { align-content: end; padding: 0pt; }\n",
        "cell { align-content: center; padding: 2pt; }\n",
        "grid { row-tracks: 60pt 90pt; }\ncell { align-content: center; }\n",
        "grid { row-tracks: 60pt 90pt; }\ncell { align-content: end; }\n",
        "grid { padding: 8pt; background: #eeeeee; }\n",
    ] {
        let world = world(styles, grid);
        let slide = slides(&world).remove(0);
        let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
        let mut top = frame(&table.replace("p:xfrm", "a:xfrm"))[1];
        let mut checked = 0;
        for row in table.split("<a:tr h=\"").skip(1) {
            let height = row.split('"').next().unwrap().parse::<f64>().unwrap() / 12_700.0;
            for cell in row.split("<a:tc>").skip(1) {
                let (word, lines) = [("Upper", 1.0), ("under", 2.0), ("last", 2.0), ("7", 1.0)]
                    .into_iter()
                    .find(|(word, _)| cell.contains(&format!("{word}</")))
                    .unwrap();
                let set = last_baseline(cell, (top, height), lines);
                let laid = baseline(&world, word);
                let within = if lines > 1.0 && tight(styles) {
                    1.8
                } else {
                    0.3
                };
                assert!(
                    (set - laid).abs() < within,
                    "{styles}{word}: {set} for {laid}"
                );
                checked += 1;
            }
            top += height;
        }
        assert_eq!(checked, 4);
    }
}

#[test]
fn a_line_with_a_tall_formula_keeps_powerpoints_spacing() {
    // PowerPoint would widen the formula's line by the percentage as a whole.
    let above = |formula: &str| {
        let text = format!("  = Title\n\n  First\n\n  Tall ${formula}$\n\n  Third\n\n  Fourth\n");
        let world = world("paragraph { space-before: 24pt; }\n", &text);
        let slide = slides(&world).remove(0);
        let body = shape(&slide, "First");
        let whole = spacing(&world, body, "First");
        assert!(whole > 1.4, "{whole}");
        assert!((spacing(&world, body, "Fourth") - whole).abs() < 1e-9);
        spacing(&world, body, "Tall") == 1.0
    };
    for tall in [
        "(a + b) / (c + d)",
        "a / b",
        "integral_a^b x",
        "sqrt(a / b)",
    ] {
        assert!(above(tall), "{tall}");
    }
    for low in ["x", "x^2", "u_y", "(u + v)"] {
        assert!(!above(low), "{low}");
    }
}

#[test]
fn a_wrapped_paragraph_with_a_tall_formula_has_the_distance_of_the_others() {
    let text = format!("  = Title\n\n  Plain\n\n  {LONG} $(a + b) / (c + d)$ or $a / b$\n");
    let world = world("", &text);
    let slide = slides(&world).remove(0);
    let body = shape(&slide, "Plain");
    let share = |text: &str| spacing(&world, body, text);
    assert!((share("Alpha") - share("Plain")).abs() < 1e-9, "{body}");
    assert!(share("Plain") > 1.4, "{body}");
}

#[test]
fn a_deck_whose_text_mostly_holds_formulas_sets_new_text_as_the_pdf_does() {
    let text = "  = Title\n\n  Tall $a / b$\n\n  And $c / d$\n\n  Plain\n";
    let world = world("", text);
    let slide = slides(&world).remove(0);
    let plain = slide.split("<a:p>").find(|p| p.contains("Plain")).unwrap();
    assert!(!plain.contains("<a:lnSpc>"), "{plain}");
    assert!(spacing(&world, shape(&slide, "Plain"), "Plain") > 1.4);
}

#[test]
fn shrunk_text_whose_lines_are_apart_stays_in_its_box() {
    // PowerPoint takes what it brings the lines closer by off their
    // percentage, which is less of a line the higher that is.
    let leadings = ["2pt", "8pt", "14pt"].map(|leading| (leading, 16, ""));
    // The heights of formulas in PowerPoint are not known: such text is
    // fitted by layout's (#1969).
    let formulas = (14..22).map(|count| ("8pt", count, " $x$"));
    for (leading, count, formula) in leadings.into_iter().chain(formulas) {
        let text = format!("  - An item{formula}\n").repeat(count);
        let world = world(
            &format!("doc {{ leading: {leading}; }}\nslide {{ slide-overflow: shrink; }}\n"),
            &format!("  = Title\n\n{text}"),
        );
        let slide = slides(&world).remove(0);
        let body = shape(&slide, "An item");
        let value = |name: &str| {
            let value = body.split(&format!(" {name}=\"")).nth(1)?;
            Some(value.split('"').next()?.parse::<f64>().unwrap() / 100_000.0)
        };
        // PowerPoint rounds sizes to whole points.
        let font = value("fontScale").expect("shrunk text");
        let font = (11.0 * font + 0.501).floor() / 11.0;
        let line = spacing(&world, body, "An item") - value("lnSpcReduction").unwrap_or(0.0);
        let space = f64::from(space_before(body, "An item").unwrap_or(0)) / 100.0;
        let spaces: f64 = body
            .split("<a:p>")
            .skip(2)
            .map(|p| {
                let own = p.split("<a:spcBef><a:spcPts val=\"").nth(1);
                own.map_or(space, |v| {
                    v.split('"').next().unwrap().parse::<f64>().unwrap() / 100.0
                })
            })
            .sum();
        let tall = count as f64 * 13.2 * font * line + spaces;
        // 5% of it is kept free.
        let room = 0.95 * (stretch(body)[1] - 7.2);
        assert!(
            tall <= room + 0.5 && tall > 0.7 * room,
            "{leading} {count}{formula}: {tall} in {room}"
        );
    }
}

#[test]
fn text_of_more_lines_than_the_pdfs_stays_in_its_cell() {
    // PowerPoint neither hyphenates nor sets words closer, and may need a
    // line more, whose lines are then closer in a box of the PDF's height.
    let mut closer = 0;
    for width in 40..60 {
        let world = world(
            &format!("grid {{ pptx-grid: shapes; column-tracks: {width}% 1fr; }}\n"),
            &format!("  = Title\n\n  #grid[\n  #cell[{LONG}]\n  #cell[Two]\n  ]\n"),
        );
        let slide = slides(&world).remove(0);
        let percent = spacing(&world, shape(&slide, "Alpha"), "Alpha");
        let whole = spacing(&world, shape(&slide, "Two"), "Two");
        assert!(percent >= 1.0 && percent <= whole, "{percent} of {whole}");
        if percent < whole {
            closer += 1;
            // Five lines for four, say.
            let lines = whole / (whole - percent);
            assert!((lines - lines.round()).abs() < 0.05, "{lines}");
        }
    }
    assert!((1..20).contains(&closer), "{closer}");
}

#[test]
fn text_without_padding_starts_where_the_pdfs_does_in_its_cell() {
    let world = world(
        "grid { pptx-grid: shapes; }\ncell { padding: 0pt; }\n",
        "  = Title\n\n  #grid[\n  #cell[One]\n  #cell[Two]\n  ]\n",
    );
    let slide = slides(&world).remove(0);
    let cell = shape(&slide, "One");
    let top = cell.split("tIns=\"").nth(1).unwrap();
    let top: f64 = top.split('"').next().unwrap().parse().unwrap();
    assert!(top < 0.0, "{top}");
    let [_, y, ..] = frame(cell);
    let first = y + top / 12_700.0 + 0.75 * 13.2 * spacing(&world, cell, "One");
    assert!((first - baseline(&world, "One")).abs() < 0.2, "{first}");
}

#[test]
fn wrapped_text_shrinks_no_more_than_its_fewer_lines_need() {
    // Its height against its box's would halve its font; smaller words take
    // fewer lines too.
    let text = format!("  {LONG}\n\n").repeat(5);
    let world = world(
        "slide { slide-overflow: shrink; }\n",
        &format!("  = Title\n\n{text}"),
    );
    let slide = slides(&world).remove(0);
    let scale = slide.split("fontScale=\"").nth(1).expect("shrunk text");
    let scale: u32 = scale.split('"').next().unwrap().parse().unwrap();
    assert!((60_000..100_000).contains(&scale), "{scale}");
}

/// A layout's box of text starts where most of its slides' texts do (#1969):
/// one of its slides given its layout again keeps its text there, and a new
/// one starts it there. A text that something above it moves down, or that its
/// slide aligns, says nothing of the layout.
#[test]
fn a_layouts_text_box_starts_where_its_slides_texts_do() {
    let styles = "slide.low { align-content: end; }\n";
    let text = "  = One\n\n  Text.\n]\n\n#slide[\n  = Two\n\n  Text.\n]\n\n\
                #slide[\n  = Three\n\n  #draw(unit: 10pt, alt: \"A box.\")[\n    \
                #shape(rect((0, 0), (6, 4)))\n  ]\n\n  Below.\n]\n\n\
                #slide(class: \"low\")[\n  = Four\n\n  Low.";
    let world = world(styles, text);
    let slides = slides(&world);
    let layout = parts(&world, "ppt/slideLayouts/slideLayout").remove(0);
    let laid = frame(shape(&layout, "idx=\"1\""));
    for slide in &slides[..2] {
        let body = shape(slide, "Text.");
        assert!(body.contains("<p:spPr/>"), "{slide}");
        assert_eq!(frame(body), laid);
    }
    let foot = |[_, top, _, height]: [f64; 4]| top + height;
    for (slide, text) in slides[2..].iter().zip(["Below.", "Low."]) {
        let body = shape(slide, text);
        assert!(!body.contains("<p:spPr/>"), "{slide}");
        let own = frame(body);
        assert!(own[1] > laid[1] + 5.0, "{own:?} {laid:?}");
        assert!((foot(own) - foot(laid)).abs() < 0.1, "{own:?} {laid:?}");
    }
    // The master's, too.
    let master = parts(&world, "ppt/slideMasters/slideMaster").remove(0);
    assert_eq!(frame(shape(&master, "type=\"body\"")), laid);
}

/// Slides without a title start their text at the top: their layout, which has
/// a title, does not put a new slide's text over it (#1969).
#[test]
fn slides_without_titles_leave_their_layouts_text_below_its_title() {
    let world = world("", "  Text.\n]\n\n#slide[\n  Text.");
    let layout = parts(&world, "ppt/slideLayouts/slideLayout").remove(0);
    let [title, body] = ["type=\"title\"", "idx=\"1\""].map(|ph| frame(shape(&layout, ph)));
    for slide in slides(&world) {
        let own = frame(shape(&slide, "Text."));
        assert!(own[1] < title[1] + title[3], "{own:?} {title:?}");
    }
    // They may overlap by PowerPoint's insets.
    assert!(body[1] + 7.3 > title[1] + title[3], "{body:?} {title:?}");
}

/// Slides whose text stands where their layout says count too: one whose text
/// starts elsewhere does not move the layout's box (#1969).
#[test]
fn a_layouts_text_box_stays_where_most_of_its_slides_leave_it() {
    let picture = "  #figure[#image(\"a.svg\", alt: \"A box\")][The box]\n\n";
    let text = format!(
        "  = One\n\n{picture}  Beside.\n]\n\n#slide[\n  = Two\n\n{picture}  Beside.\n]\n\n\
         #slide[\n  = Three\n\n  Alone."
    );
    let slides = slides(&captioned("", &text));
    for slide in &slides[..2] {
        assert!(shape(slide, "Beside.").contains("<p:spPr/>"), "{slide}");
    }
}

/// Text whose lines are close together stands on layout's baseline in a box
/// without padding, by an inset above the box (#2007).
#[test]
fn text_of_a_tight_header_stands_on_layouts_baseline() {
    let styles = "card { background: #eeeeee; leading: 0pt; }\n\
                  card paragraph { space-before: 0pt; }\n\
                  card header { background: #1f5fa8; color: #ffffff; }\n\
                  render card { header: row(\"Heading\"); body: slot(body); }\n";
    // PowerPoint's single line has more above the ascent of this font than
    // layout's has.
    let world = world(
        &format!("doc {{ font: \"STIX Two Text\"; }}\n{styles}"),
        "  = Title\n\n  #card[Inside]\n",
    );
    let slide = slides(&world).remove(0);
    let heading = shape(&slide, "Heading");
    let [_, top, ..] = frame(heading);
    let start = first_top(&slide, "Heading");
    assert!(start < top - 0.5, "{start} in a box from {top}");
    // The font shares 1.2 times its size as its ascent, line gap and descent
    // do: 0.762, 0.2 and 0.238.
    close(start + 11.0 * (1.2 - 0.238), baseline(&world, "Heading"));
}

/// A title larger than layout's ends where a drawing below it starts, not
/// PowerPoint's inset below that (#2007).
#[test]
fn a_title_that_a_template_makes_ends_above_a_drawing() {
    let styles = "slide-master \"M\" { slide-size: 400pt 300pt; title { font-size: 44pt; } }\n\
                  slide-layout \"L\" { title: area(5%, 45%, 90%, 15%); \
                  body: area(5%, 60%, 90%, 35%); }\nslide { slide-layout: \"L\"; }\n\
                  card header box { slide-role: title; }\n\
                  render card { header: stack(box(\"Named in quite a few words\")); \
                  body: slot(body); }\n";
    let text = "  #card[#draw(width: 60pt)[#shape(rect((0, 0), (3, 2)))]]\n";
    let world = world(styles, text);
    let slide = slides(&world).remove(0);
    let picture = slide.split("<p:pic>").nth(1).expect("a picture");
    let [_, drawing, ..] = frame(picture);
    let title = first_top(&slide, "Named");
    let line = 1.2 * 44.0 * spacing(&world, shape(&slide, "Named"), "Named");
    close(title + 2.0 * line, drawing);
}

/// A paragraph taller than its placeholder shrinks by the whole sizes that
/// PowerPoint sets, on a part of a split slide too (#2007).
#[test]
fn a_tall_paragraph_of_a_split_slide_stays_in_its_box() {
    for count in 12..40 {
        let lines = vec!["Line"; count].join("\\\n  ");
        let world = world(
            "slide { slide-overflow: split; slide-fit-margin: 0%; }\n",
            &format!("  = Title\n\n  {lines}\n\n  After\n"),
        );
        let slide = slides(&world).remove(0);
        let body = shape(&slide, "Line");
        let value = |name: &str| {
            let value = body.split(&format!(" {name}=\"")).nth(1)?;
            Some(value.split('"').next()?.parse::<f64>().unwrap() / 100_000.0)
        };
        let font = value("fontScale").unwrap_or(1.0);
        let font = (11.0 * font + 0.501).floor() / 11.0;
        let line = spacing(&world, body, "Line") - value("lnSpcReduction").unwrap_or(0.0);
        let tall = count as f64 * 13.2 * font * line;
        let room = stretch(body)[1] - 7.2;
        assert!(tall <= room + 0.1, "{count}: {tall} in {room}");
    }
}

/// A title that a click brings in has the place of the step that shows it
/// (#2007).
#[test]
fn a_title_that_enters_by_a_click_stands_on_layouts_baseline() {
    let styles = "banner { slide-area: title; font-size: 20pt; }\nslide { slide-layout: \"L\"; }\n";
    let make = |banner: &str| {
        let elements = "#element banner() {\n  kind: block\n  body: inline\n}\n\n";
        let mut world = world(styles, "");
        let text = format!("{elements}#slide[\n  {banner}\n\n  Text\n]\n");
        world.set_source("main.fol", &text).unwrap();
        slides(&world)
    };
    let plain = make("#banner[Late]").remove(0);
    let entering = make("#only(\"2-\")[#banner[Late]]");
    assert_eq!(entering.len(), 1, "{entering:?}");
    assert!(entering[0].contains("<p:timing"), "{}", entering[0]);
    let [plain, entering] = [&plain, &entering[0]].map(|slide| frame(shape(slide, "Late")));
    assert_eq!(entering, plain);
    // Not at the top of its area, 15pt down.
    assert!((plain[1] - 11.4).abs() > 0.5, "{plain:?}");
}

/// A title whose element holds blocks stands on layout's baseline as one of
/// inline text does (#2010).
#[test]
fn a_title_that_holds_blocks_stands_on_layouts_baseline() {
    let styles = "banner, heading { slide-area: title; font-size: 20pt; }\n\
                  banner paragraph { space-before: 0pt; }\nslide { slide-layout: \"L\"; }\n\
                  banner.low { padding: 6pt; }\n";
    let make = |body: &str, call: &str| {
        let elements = format!("#element banner() {{\n  kind: block\n  body: {body}\n}}\n\n");
        let mut world = world(styles, "");
        // Another title, which the layout's box follows.
        let plain = "#slide[\n  = Plain\n\n  Text\n]\n\n".repeat(3);
        let text = format!("{elements}{plain}#slide[\n  {call}\n\n  Text\n]\n");
        world.set_source("main.fol", &text).unwrap();
        slides(&world).pop().unwrap()
    };
    let of = |slide: &str| frame(shape(slide, "Named"));
    let inline = of(&make("inline", "#banner[Named]"));
    // Not at the top of its area, 15pt down.
    assert!((inline[1] - 11.4).abs() > 0.5, "{inline:?}");
    assert_eq!(of(&make("blocks", "#banner[Named]")), inline);
    // By its first paragraph, where it holds several.
    let several = of(&make("blocks", "#banner[\n    Named\n\n    Second\n  ]"));
    close(several[1], inline[1]);
    // And below what stands above that in the element: its padding, which
    // holds half the leading of the line, 0.65em of 11pt, at the top of the
    // area too (D-1166-1).
    let padded = of(&make("blocks", "#banner(class: \"low\")[Named]"));
    close(padded[1], inline[1] + 6.0 + 3.6);
}

/// A slide whose title is a `banner` that holds blocks, 20pt high.
fn block_title(styles: &str, banner: &str) -> World {
    let styles = format!(
        "banner {{ slide-area: title; font-size: 20pt; }}\nslide {{ slide-layout: \"L\"; }}\n\
         banner paragraph {{ space-before: 0pt; space-after: 0pt; }}\n{styles}"
    );
    let mut world = world(&styles, "");
    let elements = "#element banner() {\n  kind: block\n  body: blocks\n}\n\n\
                    #element inner() {\n  kind: block\n  body: blocks\n}\n\n";
    let text = format!("{elements}#slide[\n  {banner}\n\n  Text\n]\n");
    world.set_source("main.fol", &text).unwrap();
    world
}

/// The paragraphs of a title stand as far apart as layout sets them, on every
/// step alike (#2014).
#[test]
fn the_paragraphs_of_a_title_stand_as_far_apart_as_in_layout() {
    let text = "#banner[\n    First\n\n    #inner[Second]\n\n    Third\n  ]";
    // Of one size, with padding between, of two sizes, and at the foot of a
    // taller box.
    let styles = "banner paragraph { space-after: 9pt; }\ninner { padding: 5pt 0pt 7pt 0pt; }\n";
    let large = "inner { font-size: 14pt; }\n";
    let tall = "inner { min-height: 40pt; align-content: end; }\n";
    for (more, sizes) in [
        ("", [20.0; 3]),
        (large, [20.0, 14.0, 20.0]),
        (tall, [20.0; 3]),
    ] {
        let world = block_title(&format!("{styles}{more}"), text);
        let slide = slides(&world).remove(0);
        let title = shape(&slide, "First");
        assert_eq!(space_before(title, "First"), None);
        let words = ["First", "Second", "Third"];
        for i in [1, 2] {
            let space = f64::from(space_before(title, words[i]).expect("a space")) / 100.0;
            // From one baseline to the next, each three quarters down its
            // line.
            let [above, own] = [i - 1, i].map(|n| {
                let share = spacing(&world, title, words[n]);
                assert!(share > 1.0, "{share}");
                1.2 * sizes[n] * share
            });
            let apart = 0.25 * above + space + 0.75 * own;
            close(
                apart,
                baseline(&world, words[i]) - baseline(&world, words[i - 1]),
            );
        }
    }
    // A paragraph that a click brings in has the space on each step.
    let text = "#banner[\n    First\n\n    #uncover(\"2-\")[Second]\n  ]";
    let slides = slides(&block_title(
        "banner paragraph { space-after: 9pt; }\n",
        text,
    ));
    let spaces = slides
        .iter()
        .map(|s| space_before(shape(s, "First"), "Second"));
    let spaces: Vec<_> = spaces.collect();
    assert!(spaces[0].is_some(), "{spaces:?}");
    assert!(spaces.iter().all(|space| *space == spaces[0]), "{spaces:?}");
}

/// The lines of a title stand on layout's baselines, by a spacing in the slide
/// master's title style that new and lengthened titles have too; only a title
/// with another has its own (#2014).
#[test]
fn the_lines_of_a_title_stand_as_far_apart_as_in_layout() {
    let styles = "heading { font-size: 24pt; leading: 9pt; hyphenate: false; }\n\
                  slide.close heading { leading: 3pt; }\n";
    let long = "Alpha title so long that it needs another line and Omega";
    let text = format!(
        "  = {long}\n\n  Text\n]\n\n#slide[\n  = Short\n]\n\n\
         #slide[\n  = Half $1/2$\n]\n\n#slide(class: \"close\")[\n  = Close\n"
    );
    let world = world(styles, &text);
    let slides = slides(&world);
    let own = |n: usize, text: &str| shape(&slides[n], text).contains("<a:lnSpc>");
    assert!(!own(0, "Alpha") && !own(1, "Short"), "{}", slides[0]);
    // A line with a fraction, which PowerPoint would make taller by the
    // percentage as a whole, keeps single spacing.
    let half = shape(&slides[2], "Half");
    assert!(half.contains("<a:spcPct val=\"100000\"/>"), "{half}");
    assert!(own(3, "Close"), "{}", slides[3]);
    let share = spacing(&world, shape(&slides[0], "Alpha"), "Alpha");
    let line = 1.2 * 24.0 * share;
    let layout = parts(&world, "ppt/slideLayouts/slideLayout").remove(0);
    let first = |text: &str| {
        let own = shape(&slides[0], text);
        let own = if own.contains("<p:spPr/>") {
            shape(&layout, "type=\"title\"")
        } else {
            own
        };
        frame(own)[1] + 3.6 + 0.75 * line
    };
    close(first("Alpha"), baseline(&world, "Alpha"));
    let below = baseline(&world, "Omega") - baseline(&world, "Alpha");
    assert!(below > 30.0, "{below}");
    assert!(
        (line * (below / line).round() - below).abs() < 0.1,
        "{line} {below}"
    );
}

/// A layout no slide is on has the title box of the others also where the
/// titles' spacing leaves much room above them, and a title that fills its
/// area a box as tall as its lines (#2014).
#[test]
fn the_box_of_a_title_with_wide_spacing_holds_its_lines() {
    let styles = "slide-layout \"Used\" { title: area(5%, 10%, 90%, 36%); }\n\
                  slide-layout \"Unused\" { title: area(5%, 10%, 90%, 36%); }\n\
                  slide { slide-layout: \"Used\"; }\n\
                  heading { font-size: 28pt; leading: 20pt; hyphenate: false; }\n";
    let long = "Alpha title so long that it needs a second line";
    let text = format!("  = One\n\n  Text\n]\n\n#slide[\n  = {long}\n\n  Text\n");
    let world = world(styles, &text);
    let layouts = parts(&world, "ppt/slideLayouts/slideLayout");
    let [used, unused] = ["Used", "Unused"].map(|name| {
        let name = format!("name=\"{name}\"");
        let layout = layouts.iter().find(|l| l.contains(&name)).unwrap();
        frame(shape(layout, "type=\"title\""))
    });
    assert_eq!(used, unused);
    let slide = slides(&world).remove(1);
    let title = shape(&slide, "Alpha");
    let lines = 2.0 * 1.2 * 28.0 * spacing(&world, title, "Alpha");
    let [_, top, _, height] = frame(title);
    assert!((top - used[1]).abs() < 0.1, "{top} {used:?}");
    assert!(height + 0.1 >= lines + 7.2, "{height} for {lines}");
}

/// The text of a title stands as far in from its box as the padding around
/// it, and the box as wide as its layout's (#2014).
#[test]
fn a_padded_title_stands_inside_its_padding() {
    let margins = |slide: &str, text: &str| {
        let title = shape(slide, "First");
        let paragraph = title.split("<a:p>").find(|p| p.contains(text)).unwrap();
        ["marL", "marR"].map(|name| {
            let value = paragraph.split(&format!("{name}=\"")).nth(1)?;
            Some(value.split('"').next()?.parse::<f64>().unwrap() / 12700.0)
        })
    };
    let text = "#banner[\n    First\n\n    #inner[Second]\n  ]";
    let plain = slides(&block_title("", text)).remove(0);
    // As the master's title style.
    assert_eq!(margins(&plain, "First"), [None, None]);
    let styles = "banner { padding: 6pt 30pt 0pt 10pt; }\ninner { padding-start: 8pt; }\n";
    let padded = slides(&block_title(styles, text)).remove(0);
    assert_eq!(margins(&padded, "First"), [Some(10.0), Some(30.0)]);
    assert_eq!(margins(&padded, "Second"), [Some(18.0), Some(30.0)]);
    let [from, to] = [&plain, &padded].map(|slide| frame(shape(slide, "First")));
    assert_eq!((from[0], from[2]), (to[0], to[2]));
    // A grid in the title leaves it, and a block aligned in the body's box
    // leaves the padding around it.
    let text =
        "#banner[\n    First\n\n    #grid[\n    #cell[One]\n    ]\n\n    #inner[Second]\n  ]";
    let styles = "banner { padding-start: 10pt; }\ninner { align-box: body; }\n";
    let around = slides(&block_title(styles, text)).remove(0);
    assert_eq!(margins(&around, "First"), [Some(10.0), None]);
    assert_eq!(margins(&around, "Second"), [None, None]);
    // A heading's padding likewise.
    let heading = slides(&world(
        "heading { padding-start: 12pt; }\n",
        "  = First\n\n  Text",
    ));
    assert_eq!(margins(&heading[0], "First"), [Some(12.0), None]);
}

/// The first baseline of the text of a slide's body that starts with `text`,
/// down its slide, as PowerPoint shrinks it, and its size, in points.
fn shrunk_baseline(world: &World, slide: &str, text: &str) -> (f64, f64) {
    let body = shape(slide, text);
    let value = |name: &str| {
        let value = body.split(&format!(" {name}=\"")).nth(1)?;
        Some(value.split('"').next()?.parse::<f64>().unwrap() / 100_000.0)
    };
    let size = value("fontScale").map_or(11.0, |font| (11.0 * font + 0.501).floor());
    let line = spacing(world, body, text) - value("lnSpcReduction").unwrap_or(0.0);
    (stretch(body)[0] + 3.6 + 0.75 * 1.2 * size * line, size)
}

/// The later parts of a split slide start as high as the first where their
/// text is shrunk too (#2010).
#[test]
fn shrunk_later_parts_of_a_split_slide_start_as_high_as_the_first() {
    let styles = "doc { leading: 8pt; }\nslide { slide-overflow: split; slide-fit-margin: 0%; }\n";
    for count in [14, 18, 22] {
        let lines = |word: &str| vec![word; count].join("\\\n  ");
        let text = format!("  = Title\n\n  {}\n\n  {}\n", lines("One"), lines("Two"));
        let world = world(styles, &text);
        let slides = slides(&world);
        assert_eq!(slides.len(), 2);
        assert!(slides[1].contains("fontScale"), "{}", slides[1]);
        let [first, later] =
            [(0, "One"), (1, "Two")].map(|(n, text)| shrunk_baseline(&world, &slides[n], text));
        assert_eq!(first.1, later.1);
        close(first.0, later.0);
    }
}

/// So do those that a paragraph with other line spacing opens, which has more
/// or less above its first line in PowerPoint (#2010).
#[test]
fn a_later_part_starts_as_high_whatever_its_line_spacing() {
    let styles = "doc { font: \"STIX Two Text\", \"STIX Two Math\"; leading: 8pt; }\n\
                  slide { slide-overflow: split; slide-fit-margin: 0%; }\n\
                  card { leading: 1pt; }\n";
    let later = |count: usize, body: &str| {
        let lines = vec!["One"; count].join("\\\n  ");
        let text = format!("  = Title\n\n  {lines}\n\n  {body}\n");
        let world = world(styles, &text);
        let slides = slides(&world);
        assert_eq!(slides.len(), 2);
        let (first, size) = shrunk_baseline(&world, &slides[0], "One");
        assert_eq!(size, 11.0);
        let body = shape(&slides[1], "Two");
        assert!(!body.contains("fontScale"), "{body}");
        (first, stretch(body)[0] + 3.6, spacing(&world, body, "Two"))
    };
    // Lines closer than single ones keep what the font has below its
    // baseline in one, 0.19 of it in this font.
    let below = 0.1904 * 13.2;
    let (first, top, line) = later(11, "#card[Two\\\n  Three]");
    assert!((0.8..1.0).contains(&line), "{line}");
    close(top + 13.2 * line - below, first);
    // A line with a fraction reaches 1.1 times the font size above its
    // baseline.
    let (first, top, line) = later(12, "Two $frac(s, t)$\n\n  Three\\\n  Four");
    assert_eq!(line, 1.0);
    close(top + 1.1 * 11.0, first);
}

#[test]
fn a_tables_rows_stay_as_tall_as_in_the_pdf() {
    let row = |styles: &str, grid: &str| -> (f64, String) {
        let world = world(styles, &format!("  = Title\n\n  {grid}\n"));
        let slide = slides(&world).remove(0);
        let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
        let row = table.split("<a:tr h=\"").nth(1).unwrap().to_owned();
        let height: f64 = row.split('"').next().unwrap().parse().unwrap();
        (height / 12_700.0, row)
    };
    let margins = |cell: &str| -> f64 {
        let one = |name: &str| -> f64 {
            let after = cell.split(&format!("{name}=\"")).nth(1).unwrap();
            after.split('"').next().unwrap().parse().unwrap()
        };
        (one("marT") + one("marB")) / 12_700.0
    };
    // An empty cell's line is PowerPoint's own 18pt.
    let (height, cells) = row(
        "cell { padding: 8pt; font-size: 9pt; }\n",
        "#grid(column-tracks: (1fr, 1fr))[\n  #cell[a]\n  #cell[]\n  ]",
    );
    let empty = cells.split("<a:tc>").nth(2).unwrap();
    assert!(margins(empty) + 21.6 <= height + 0.01, "{height}: {empty}");
    // A fraction in wrapped text, whose line the percentage would widen as a
    // whole.
    let wrapped = format!("#grid[\n  #cell[Halve $a/b$ {LONG}]\n  ]");
    let (_, cells) = row("", &wrapped);
    assert!(!cells.contains("<a:lnSpc>"), "{cells}");
}

/// Text in cells that end a table some of whose columns no cell starts in is
/// no wider than in the PDF.
#[test]
fn a_cell_over_every_column_keeps_its_width() {
    let grid = "  = Title\n\n  #grid(column-tracks: (25%, 25%))[\n  #cell(colspan: 2)[Both]\n  ]\n";
    let slide = slides(&world("", grid)).remove(0);
    let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
    let width = frame(&table.replace("p:xfrm", "a:xfrm"))[2];
    let right = table.split("marR=\"").nth(1).unwrap();
    let right: f64 = right.split('"').next().unwrap().parse().unwrap();
    assert!(right / 12_700.0 > width / 2.0, "{right} {width}");
}

/// A slide with a card `height` points tall, a shape of its own beside the
/// text, and `after` below it.
fn below_card(height: u32, styles: &str, after: &str) -> World {
    let styles = format!(
        "slide {{ slide-layout: \"L\"; }}\n\
         render card {{ header: \"Card\"; body: slot(); }}\n\
         card {{ background: #cfe3f5; min-height: {height}pt; }}\n{styles}"
    );
    world(
        &styles,
        &format!("  = Title\n\n  #card[Inside]\n\n  {after}\n"),
    )
}

/// The top and the foot of the card on a slide, in points.
fn card(slide: &str) -> [f64; 2] {
    let group = slide.split("<p:grpSp>").nth(1).expect("the card");
    let [_, top, _, height] = frame(group);
    [top, top + height]
}

/// Text below a shape stands where layout sets it, however little room the
/// shape leaves (#2082).
#[test]
fn text_below_a_tall_shape_stands_below_it() {
    for height in [150, 180, 185, 190, 195] {
        let world = below_card(height, "", "Below");
        let slides = slides(&world);
        assert_eq!(slides.len(), 1, "{height}");
        let text = shape(&slides[0], "Below");
        let [top, tall] = stretch(text);
        assert!(top + 3.6 >= card(&slides[0])[1], "{height}: {top}");
        // To the placeholder's foot, or a little past it for a last line.
        let foot = top + tall;
        assert!((273.5..283.0).contains(&foot), "{height}: {foot}");
        assert!(!text.contains("fontScale"), "{height}: {text}");
        near(
            first_baseline(&world, &slides[0], "Below"),
            baseline(&world, "Below"),
        );
    }
}

/// So does text that a step adds, on the one slide its steps make.
#[test]
fn text_a_step_adds_below_a_tall_shape_stands_below_it() {
    for height in [150, 185] {
        let world = below_card(height, "", "#pause\n\n  Below");
        let slides = slides(&world);
        assert_eq!(slides.len(), 1, "{height}");
        assert!(slides[0].contains("<p:timing"), "{}", slides[0]);
        let [top, _] = stretch(shape(&slides[0], "Below"));
        assert!(top + 3.6 >= card(&slides[0])[1], "{height}: {top}");
    }
}

/// And the text of an area, which is never split.
#[test]
fn text_below_a_tall_shape_in_an_area_stands_below_it() {
    let styles = "slide-layout \"Two\" { title: area(5%, 5%, 90%, 15%); \
                  body: area(5%, 25%, 42%, 65%); aside: area(53%, 25%, 42%, 65%); }\n\
                  slide { slide-layout: \"Two\"; }\nsection { slide-area: aside; }\n";
    for height in [160, 180, 190] {
        let styles = format!(
            "{styles}render card {{ header: \"Card\"; body: slot(); }}\n\
             card {{ background: #cfe3f5; min-height: {height}pt; }}\n"
        );
        let text = "  = Title\n\n  #section[\n  #card[Inside]\n\n  Below\n  ]\n";
        let slides = slides(&world(&styles, text));
        assert_eq!(slides.len(), 1, "{height}");
        let [top, _] = stretch(shape(&slides[0], "Below"));
        assert!(top + 3.6 >= card(&slides[0])[1], "{height}: {top}");
    }
}

/// Text after a shape that breaks across the pages of its PDF slide stands
/// below the part of it that is drawn.
#[test]
fn text_after_a_tall_shape_across_pages_stands_below_what_is_drawn() {
    let world = below_card(300, "", "Below\n\n  More");
    let slides = slides(&world);
    let [top, _] = stretch(shape(&slides[0], "Below"));
    let foot = card(&slides[0])[1];
    assert!((foot - 3.6..foot + 20.0).contains(&top), "{top} {foot}");
    assert!(!slides[0].contains("fontScale"), "{}", slides[0]);
}

/// Text that does not fit below the shape follows `slide-overflow`: shrunk
/// where that is enough, else on a slide of its own, never over the shape.
#[test]
fn text_that_does_not_fit_below_a_tall_shape_follows_slide_overflow() {
    let below = |slide: &str, text: &str| {
        let [top, _] = stretch(shape(slide, text));
        assert!(top + 3.6 >= card(slide)[1], "{top}: {slide}");
    };
    // On a second page of the PDF slide, with room for smaller lines.
    let long = "Below ".repeat(60);
    let slides_of = |height, styles: &str, after: &str| slides(&below_card(height, styles, after));
    let shrunk = slides_of(145, "", &long);
    assert_eq!(shrunk.len(), 1);
    assert!(shape(&shrunk[0], "Below").contains("fontScale"));
    below(&shrunk[0], "Below");
    // With room for none, below a second card at the foot.
    let low = "card.low { min-height: 0pt; }\n";
    let second = "#card(class: \"low\")[Second]\n\n  Below";
    let split = slides_of(175, low, second);
    assert_eq!(split.len(), 2);
    assert!(!split[0].contains("Below") && split[0].contains("Inside"));
    assert!(split[1].contains("Below") && !split[1].contains("Inside"));
    assert!(!split[1].contains("fontScale"), "{}", split[1]);
    let split = slides_of(150, "doc { slide-overflow: split; }\n", &long);
    assert!(split.len() > 1 && !split[0].contains("Below"));
    // Shrunk below it all the same, where nothing else is allowed.
    let shrink = format!("{low}doc {{ slide-overflow: shrink; }}\n");
    let kept = slides_of(175, &shrink, second);
    assert_eq!(kept.len(), 1);
    below(&kept[0], "Below");
    // Or an error.
    let error = format!("{low}doc {{ slide-overflow: error; }}\n");
    let world = below_card(175, &error, second);
    let compiled = folio::compile(&world, Target::Pptx, Name::new("a").as_ref()).unwrap();
    let codes = compiled
        .diagnostics
        .iter()
        .filter_map(|d| d.code.as_deref());
    assert!(codes.into_iter().any(|code| code == "pptx-slide-overflow"));
}

/// Below a title in the body's own area, the later slides of a split one start
/// under the title, not where the shape of the first ends.
#[test]
fn the_text_after_a_tall_shape_starts_under_a_title_in_its_area() {
    let styles = "slide-layout \"S\" { body: area(5%, 5%, 90%, 85%); }\n\
                  slide { slide-layout: \"S\"; }\nheading { slide-area: body; }\n\
                  render card { header: \"Card\"; body: slot(); }\n\
                  card { background: #cfe3f5; min-height: 180pt; }\n";
    let text = "  = Title\n\n  #card[Inside]\n\n  One\n\n  Two\n\n  Three\n\n  Four\n";
    let slides = slides(&world(styles, text));
    assert_eq!(slides.len(), 2);
    assert!(slides[0].contains("One") && !slides[0].contains("Two"));
    let later = shape(&slides[1], "Two");
    assert!(later.contains("Four") && !later.contains("fontScale"));
    let title = frame(shape(&slides[1], "Title"));
    let [top, tall] = stretch(later);
    assert!(top + 3.6 >= title[1] + title[3] - 3.6, "{top} {title:?}");
    assert!(top < 80.0 && tall > 150.0, "{top} {tall}");
}

/// Text after a column set set as one column, whose last block has padding
/// on one side only or a background, stands as far below it as layout sets it
/// (#1166).
#[test]
fn text_after_a_set_stands_as_far_down_as_layout_sets_it() {
    let text = "  = Title\n\n  #card(class: \"two\")[\n    Left\n\n    \
                #card(class: \"last\")[Right]\n  ]\n\n  After\n";
    for last in [
        "",
        "padding: 6pt 0pt 0pt 0pt;",
        "padding: 0pt 0pt 6pt 0pt;",
        "background: #eeeeee;",
    ] {
        let styles = format!(
            "paragraph {{ leading: 9pt; space-before: 0pt; space-after: 0pt; }}\n\
             .two {{ columns: 2; column-min-lines: 9; }}\n.last {{ {last} }}\n"
        );
        let mut world = World::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
             lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
             [components]\nmulticol = {}\n\n[variants.a]\ntargets = [\"pptx\"]\n",
        )
        .unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        world
            .set_source("styles/main.fsty", &format!("{STYLES}{styles}"))
            .unwrap();
        world
            .set_source("main.fol", &format!("{ELEMENTS}#slide[\n{text}\n]\n"))
            .unwrap();
        let slide = slides(&world).remove(0);
        let body = shape(&slide, "After");
        assert!(body.contains("Right"), "{last}: {body}");
        // Exact lines behind a box, else a share of PowerPoint's own.
        let after = body.split("<a:p>").find(|p| p.contains("After")).unwrap();
        let line = match after.split("<a:lnSpc><a:spcPts val=\"").nth(1) {
            Some(exact) => exact.split('"').next().unwrap().parse::<f64>().unwrap() / 100.0,
            None => 13.2 * spacing(&world, body, "After"),
        };
        let room = f64::from(space_before(body, "After").unwrap_or(0)) / 100.0;
        let laid = baseline(&world, "After") - baseline(&world, "Right");
        assert!(
            (line + room - laid).abs() < 0.3,
            "{last:?}: {line} + {room}, not {laid}"
        );
    }
}
