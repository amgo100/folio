//! What a PowerPoint slide shows stands where Folio's layout sets it (SPEC
//! §11.3): the title clear of the content below it, blocks' boxes behind
//! their text, the space between paragraphs (#1731), a slide taller than
//! its page (#1733) and centred captions (#1734).

use std::io::{Cursor, Read};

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
fn a_title_ends_above_the_content_below_it() {
    // The title's area reaches 105pt down, past where layout starts the
    // table below a title of one line.
    let world = world(
        "slide { slide-layout: \"Tall\"; }\n\
         slide-layout \"Tall\" { title: area(5%, 5%, 90%, 30%); }\n",
        &format!("  = Title\n\n{TABLE}"),
    );
    let slide = slides(&world).remove(0);
    let [_, top, _, height] = frame(shape(&slide, "Title"));
    let table = slide.split("<p:graphicFrame>").nth(1).expect("a table");
    let below = table.split("<a:off").nth(1).unwrap();
    let below = below
        .split(" y=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let below = below.parse::<f64>().unwrap() / 12700.0;
    assert!(top + height <= below + 0.01, "{top} + {height} > {below}");
    assert!(height >= 16.0, "{height}");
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
    // 8pt and the leading of 0.65em, which PowerPoint's lines do not have.
    assert!((1500..=1530).contains(&common), "{common}");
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
    // The first line is below half its leading, 4pt more of it for 8pt.
    let top = |leading: &str| {
        let style = format!("paragraph {{ leading: {leading}; }}\n");
        let slide = slides(&world(&style, &format!("  = Title\n\n  Above\n\n{TABLE}"))).remove(0);
        frame(shape(&slide, "Above"))[1]
    };
    let lower = top("28pt") - top("20pt");
    assert!((3.5..4.5).contains(&lower), "{lower}");
}

#[test]
fn text_that_opens_a_page_starts_at_its_top() {
    // Layout leaves the leading out above the first line of a page.
    let top = |leading: &str| {
        let style = format!("paragraph {{ leading: {leading}; }}\n");
        let body = format!("  = Title\n\n  Text\n]\n#slide[\n  Above\n\n{TABLE}");
        let slide = slides(&world(&style, &body)).remove(1);
        frame(shape(&slide, "Above"))[1]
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
fn first_baseline(slide: &str, text: &str) -> f64 {
    let shape = shape(slide, text);
    let inset = shape.split("tIns=\"").nth(1).map_or(3.6, |inset| {
        inset.split('"').next().unwrap().parse::<f64>().unwrap() / 12700.0
    });
    frame(shape)[1] + inset + DROP
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.3, "{a} is not {b}");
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
        first_baseline(&slide, "Caption"),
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
        let above = first_baseline(&slide, "Above");
        close(above, baseline(&world, "Above"));
        // One line of 13.2pt, then the room of the formula.
        let room = space_before(shape(&slide, "Below"), "Below").expect("the formula's room");
        close(
            above + 13.2 + f64::from(room) / 100.0,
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
        close(first_baseline(&slide, word), baseline(&world, word));
    }
}

#[test]
fn the_text_of_a_grid_as_shapes_stands_on_layouts_baselines() {
    let world = world(
        "grid { pptx-grid: shapes; }\ncell { padding: 5pt; }\n",
        &format!("  = Title\n\n{TABLE}"),
    );
    let slide = slides(&world).remove(0);
    close(first_baseline(&slide, "One"), baseline(&world, "One"));
}

#[test]
fn text_a_template_writes_in_a_header_and_a_body_does_not_share_a_line() {
    let styles = "render card { header: \"Heading\"; body: \"Lead\" slot(body); }\n";
    let world = world(styles, "  = Title\n\n  #card[Inside]\n");
    let slide = slides(&world).remove(0);
    let (heading, lead) = (
        first_baseline(&slide, "Heading"),
        first_baseline(&slide, "Lead"),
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
    let share = size / 11.0;
    let top = first_baseline(&slide, word) - DROP;
    close(top + raised + DROP * share, baseline(&world, word));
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
fn a_formula_in_a_line_does_not_count_as_another() {
    // The room before the text after a display is from the foot of the one
    // line above it, which the formula in it makes taller.
    let room = |above: &str| {
        let text = format!("  = Title\n\n  {above}\n\n  $ a / b = c $\n\n  Below\n");
        let world = world("", &text);
        let slide = slides(&world).remove(0);
        let room = space_before(shape(&slide, "Below"), "Below").expect("the formula's room");
        f64::from(room) / 100.0
    };
    let plain = room("Above");
    for formula in ["$integral_a^b x$", "$(a/b)/(c/d)$", "$x_(a/b)$"] {
        let with = room(&format!("Above {formula}"));
        // The line's extra height is the line's, not the room's.
        assert!(
            (with - plain).abs() < 0.3,
            "{formula}: {with} is not {plain}"
        );
    }
}
