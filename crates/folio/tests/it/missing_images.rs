//! Images whose files do not exist (SPEC §7.2, #1341): a box of the
//! image's size with its `alt` text stands in their place while drafting,
//! and CI and strict builds refuse them.

use folio::{BuildMode, Fragment, FragmentItem, Severity, Target, World};
use folio_component::{Name, Point, Size};
use folio_core::project::FormattingMode;

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["main.fsty"]

[numbering-groups.paper]
variants = ["exam", "key"]

[variants.exam]
targets = ["pdf", "docx", "pptx"]

[variants.key]
targets = ["pdf", "docx", "pptx"]
"#;

/// Lines 200pt wide.
const PAGE: &str = "page { page-size: (300pt, 400pt); margin-inner: 50pt; margin-outer: 50pt; }\n\
    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

const RED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#;

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

fn exam() -> Name {
    Name::new("exam").unwrap()
}

/// The diagnostics of a build: severity, code and message.
fn problems(world: &World, target: Target) -> Vec<(Severity, Option<String>, String)> {
    let compiled = folio::compile(world, target, Some(&exam())).unwrap();
    compiled
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.severity,
                d.code.as_ref().map(ToString::to_string),
                d.message.to_string(),
            )
        })
        .collect()
}

/// What the first page of a build draws.
#[derive(Debug, Default)]
struct Drawn {
    /// The boxes that hold a dashed line directly: placeholders.
    boxes: Vec<(Point, Size)>,
    /// The lines of text, each a run.
    text: Vec<(String, Point)>,
    images: usize,
}

fn drawn(world: &World) -> Drawn {
    fn walk(fragment: &Fragment, at: Point, out: &mut Drawn) {
        let dashed = fragment.items.iter().any(|(_, item)| {
            matches!(item, FragmentItem::Shape { shape, .. }
                if shape.stroke.as_ref().is_some_and(|s| s.dash.is_some()))
        });
        if dashed {
            out.boxes.push((at, fragment.size));
        }
        for (pos, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, at + *pos, out),
                FragmentItem::Image(_) => out.images += 1,
                FragmentItem::Text(run) => out.text.push((run.text.to_string(), at + *pos)),
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, Some(&exam()))
        .unwrap()
        .unwrap();
    let mut out = Drawn::default();
    walk(&pages.pages[0].fragment, Point::zero(), &mut out);
    out
}

fn close(size: Size, width: f64, height: f64) -> bool {
    (size.width.to_pt() - width).abs() < 0.01 && (size.height.to_pt() - height).abs() < 0.01
}

fn missing(severity: Severity, path: &str) -> Vec<(Severity, Option<String>, String)> {
    vec![(
        severity,
        Some("missing-image".into()),
        format!("file `{path}` not found"),
    )]
}

const BALL: &str = "#image(\"ball.png\", alt: \"A ball at the top of its path\", width: 60%)\n";

#[test]
fn a_missing_image_is_a_warning_and_a_box_with_its_alt_text() {
    let main = "#doc(title: \"Balls\")\n\n#image(\"ball.png\", alt: \"A ball at the top of its \
                path, moving sideways\", width: 60%)\n";
    let world = world(main, "");
    // The PDF meets PDF/UA-1 with it: nothing else is reported.
    assert_eq!(
        problems(&world, Target::Pdf),
        missing(Severity::Warning, "ball.png")
    );
    let drawn = drawn(&world);
    let [(at, size)] = drawn.boxes[..] else {
        panic!("{drawn:?}")
    };
    // As wide as `width` says, at the base stylesheet's 3 to 2.
    assert!(close(size, 120.0, 80.0), "{size:?}");
    assert_eq!(drawn.images, 0);
    // Its text wraps inside it, on two lines about its middle.
    let lines: Vec<&(String, Point)> = drawn.text.iter().filter(|(t, _)| t != "Balls").collect();
    let text: Vec<&str> = lines.iter().map(|(t, _)| t.trim()).collect();
    assert_eq!(
        text.join(" "),
        "A ball at the top of its path, moving sideways"
    );
    assert!(text.len() > 1, "{text:?}");
    for (line, start) in lines {
        assert!(start.x > at.x && start.x < at.x + size.width, "{line}");
        assert!(start.y > at.y && start.y < at.y + size.height, "{line}");
    }
}

#[test]
fn ci_and_strict_builds_refuse_it() {
    let mut ci = world(BALL, "");
    ci.set_mode(BuildMode::Ci);
    assert_eq!(
        problems(&ci, Target::Pdf),
        missing(Severity::Error, "ball.png")
    );
    assert!(drawn(&ci).boxes.is_empty());

    let mut strict = world(BALL, "");
    strict.set_formatting_mode(FormattingMode::Strict, false);
    assert_eq!(
        problems(&strict, Target::Pdf),
        missing(Severity::Error, "ball.png")
    );
    assert!(drawn(&strict).boxes.is_empty());

    // The preview shows the draft.
    strict.set_mode(BuildMode::Watch);
    assert_eq!(
        problems(&strict, Target::Pdf),
        missing(Severity::Warning, "ball.png")
    );
    assert_eq!(drawn(&strict).boxes.len(), 1);
}

#[test]
fn a_character_no_font_has_is_no_error_in_it() {
    let world = world(
        "#image(\"ball.png\", alt: \"A ball \u{7403} falls\", override: (width: 120pt))\n",
        "",
    );
    let compiled = folio::compile(&world, Target::Pdf, Some(&exam())).unwrap();
    assert_eq!(
        problems(&world, Target::Pdf),
        missing(Severity::Warning, "ball.png")
    );
    assert!(compiled.output.is_some());
    assert_eq!(drawn(&world).boxes.len(), 1);
}

#[test]
fn an_indented_document_leaves_the_words_centred() {
    // How far into the box its words start.
    let inset = |sheet: &str| {
        let drawn = drawn(&world(BALL, sheet));
        drawn.text[0].1.x - drawn.boxes[0].0.x
    };
    let (plain, indented) = (inset(""), inset("doc { indent: 1.5em; }\n"));
    assert!(
        (plain - indented).to_pt().abs() < 0.01,
        "{plain:?} {indented:?}"
    );
}

#[test]
fn a_stylesheet_can_hide_the_box() {
    let world = world(BALL, "image > placeholder { display: none; }\n");
    assert_eq!(
        problems(&world, Target::Pdf),
        missing(Severity::Warning, "ball.png")
    );
    let drawn = drawn(&world);
    assert_eq!((drawn.boxes.len(), drawn.images), (0, 0));
    assert_eq!(drawn.text, []);
}

#[test]
fn a_drawing_s_label_keeps_its_words_around_the_box() {
    let world = world(
        "#draw(alt: \"d\")[\n  #path((0, 0), (4, 3))\n  #label((1, 1))[Before \
         #image(\"ball.png\", alt: \"Ball\", width: 50pt) after]\n]\n",
        "",
    );
    assert_eq!(
        problems(&world, Target::Pdf),
        missing(Severity::Warning, "ball.png")
    );
    let drawn = drawn(&world);
    assert_eq!(drawn.boxes.len(), 1);
    let text: String = drawn.text.iter().map(|(t, _)| t.as_str()).collect();
    for word in ["Before", "Ball", "after"] {
        assert!(text.contains(word), "{text}");
    }
}

#[test]
fn only_an_image_that_does_not_exist_has_one() {
    // An icon has no room for words.
    let icon = world("Allow #icon(\"clock.svg\") time.\n", "");
    assert_eq!(
        problems(&icon, Target::Pdf),
        missing(Severity::Error, "clock.svg")
    );
    // A file that is there but is no image is a fault, not a draft.
    let mut broken = world(BALL, "");
    broken.set_file("ball.png", &b"not a picture"[..]).unwrap();
    assert!(
        problems(&broken, Target::Pdf)
            .iter()
            .any(|(severity, ..)| *severity == Severity::Error)
    );
    assert!(drawn(&broken).boxes.is_empty());
}

#[test]
fn the_box_gives_way_to_the_file_and_comes_back() {
    let mut world = world(BALL, "");
    assert_eq!(drawn(&world).boxes.len(), 1);
    world.set_file("ball.png", RED.as_bytes()).unwrap();
    assert_eq!(problems(&world, Target::Pdf), []);
    let with = drawn(&world);
    assert_eq!((with.boxes.len(), with.images), (0, 1));
    world.remove_file("ball.png");
    let without = drawn(&world);
    assert_eq!((without.boxes.len(), without.images), (1, 0));
}

#[test]
fn the_image_sizes_the_box_and_the_part_styles_it() {
    let size = |main: &str, sheet: &str| {
        let drawn = drawn(&world(main, sheet));
        let [(_, size)] = drawn.boxes[..] else {
            panic!("{main}: {drawn:?}")
        };
        size
    };
    // The image's own shape and height come first.
    assert!(close(
        size(BALL, "image { aspect-ratio: 1; }"),
        120.0,
        120.0
    ));
    assert!(close(
        size("#image(\"a.png\")\n", "image { height: 60pt; }"),
        90.0,
        60.0
    ));
    // Without a width it fills its lines.
    assert!(close(size("#image(\"a.png\")\n", ""), 200.0, 200.0 / 1.5));
    // The part's shape is that of a box whose image gives none.
    assert!(close(
        size(BALL, "image > placeholder { aspect-ratio: 2; }"),
        120.0,
        60.0
    ));
    // In a table's cell and beside text it is sized in those lines.
    let cell = size(
        "#grid(column-tracks: (50pt, 1fr))[\n| #image(\"a.png\", width: 100%) | b |\n]\n",
        "cell { padding: 0pt; }",
    );
    assert!(close(cell, 50.0, 50.0 / 1.5), "{cell:?}");
    // The part's own declarations reach what it draws.
    let plain = drawn(&world(
        BALL,
        "image > placeholder { border: none; font-size: 5pt; }",
    ));
    assert!(plain.boxes.is_empty(), "{plain:?}");
    assert_eq!(plain.text.len(), 1, "{plain:?}");
}

#[test]
fn text_that_does_not_fit_leaves_the_box_its_size() {
    let long = "words that go on ".repeat(40);
    let world = world(
        &format!("#image(\"a.png\", alt: \"{long}\", width: 90pt)\n"),
        "",
    );
    let long = drawn(&world);
    let [(at, size)] = long.boxes[..] else {
        panic!("{long:?}")
    };
    assert!(close(size, 90.0, 60.0));
    assert!(!long.text.is_empty());
    assert!(long.text.iter().all(|(_, p)| p.y < at.y + size.height));
}

#[test]
fn without_alt_text_it_names_the_file() {
    let shown = drawn(&world("#image(\"assets/a.png\")\n", ""));
    let text: String = shown.text.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(text, "assets/a.png");
}

/// A part of a build's Office file, its text.
fn part(world: &World, target: Target, name: &str) -> String {
    let compiled = folio::compile(world, target, Some(&exam())).unwrap();
    let bytes = compiled.output.expect("an output");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut out = String::new();
    std::io::Read::read_to_string(&mut archive.by_name(name).unwrap(), &mut out).unwrap();
    out
}

const DOCUMENT: &str = "word/document.xml";
const SLIDE: &str = "ppt/slides/slide1.xml";

#[test]
fn word_and_powerpoint_show_the_box_as_a_text_box() {
    for (target, name, main, body, centred) in [
        (
            Target::Docx,
            DOCUMENT,
            format!("Before.\n\n{BALL}\nAfter.\n"),
            "wps:bodyPr",
            r#"<w:jc w:val="center"/>"#,
        ),
        (
            Target::Pptx,
            SLIDE,
            format!("#slide[\nBefore.\n\n{BALL}]\n"),
            "a:bodyPr",
            r#"algn="ctr""#,
        ),
    ] {
        let world = world(&main, "");
        assert_eq!(
            problems(&world, target),
            missing(Severity::Warning, "ball.png")
        );
        let xml = part(&world, target, name);
        let shape = xml
            .split(r#"name="missing image""#)
            .nth(1)
            .expect("the box");
        assert!(shape.contains(r#"prst="rect""#), "{shape}");
        assert!(shape.contains("<a:custDash>"), "{shape}");
        assert!(shape.contains(centred), "{shape}");
        assert!(shape.contains("A ball"), "{shape}");
        let body = shape.split(&format!("<{body} ")).nth(1).expect("its text");
        assert!(body.starts_with(r#"wrap="square""#), "{body}");
        // The padding of the box and its line.
        assert!(!body.contains(r#"lIns="0""#), "{body}");
        assert!(xml.contains(r#"descr="A ball"#), "{xml}");
    }
}

/// Word nests no text box in another.
#[test]
fn word_shows_the_box_as_a_picture_inside_a_text_box() {
    let sheet = "figure { placement: wrap; }";
    let main = format!("#figure[{BALL}]\n{}\n", "Words beside it. ".repeat(20));
    let world = world(&main, sheet);
    let xml = part(&world, Target::Docx, DOCUMENT);
    assert!(!xml.contains(r#"name="missing image""#), "{xml}");
    assert!(xml.contains("<pic:pic>"), "{xml}");
    let build = folio::BuildKey {
        variant: Some(exam()),
        version: None,
        target: Target::Docx,
    };
    let report = folio::export_report(&world, [build]).unwrap();
    assert!(
        format!("{report:?}").contains("stands in a text box"),
        "{report:?}"
    );
}

/// The text is what the box has room for, and starts its lines where the
/// stylesheet says.
#[test]
fn office_boxes_hold_the_words_that_fit() {
    let words = "One two three four five six seven eight nine ten. ".repeat(12);
    let image = format!("#image(\"a.png\", alt: \"{words}\", width: 100pt)");
    let sheet = "image > placeholder { align: start; border-radius: 6pt; }";
    let world = world(&format!("#slide[\n{image}\n]\n"), sheet);
    for (target, name) in [(Target::Docx, DOCUMENT), (Target::Pptx, SLIDE)] {
        let xml = part(&world, target, name);
        let shape = xml
            .split(r#"name="missing image""#)
            .nth(1)
            .expect("the box");
        assert!(shape.contains(r#"prst="roundRect""#), "{shape}");
        let own = shape.split("txBody").nth(1).unwrap_or(shape);
        let own = own.split("txbxContent").nth(1).unwrap_or(own);
        let shown = own.matches("One two").count();
        assert!((1..12).contains(&shown), "{shown} of 12: {own}");
        // A full box leaves its lines as close as their font sets them.
        let own_lines = match target {
            Target::Docx => {
                assert!(own.contains(r#"<w:jc w:val="left"/>"#), "{own}");
                own.contains(r#"w:line="20""#)
            }
            _ => !own.contains("<a:lnSpc>"),
        };
        assert!(own_lines, "{own}");
    }
}

/// Lines with room to spare stand as far apart as in the PDF.
#[test]
fn office_boxes_space_their_lines_as_the_pdf_does() {
    let image = "#image(\"a.png\", alt: \"One two three four five six seven eight nine\", \
                 width: 100pt)";
    let world = world(&format!("#slide[\n{image}\n]\n"), "");
    let lines = drawn(&world).text;
    assert_eq!(lines.len(), 2, "{lines:?}");
    let apart = (lines[1].1.y - lines[0].1.y).to_pt();
    let xml = part(&world, Target::Docx, DOCUMENT);
    let line = format!(r#"w:line="{:.0}""#, (apart * 20.0).floor());
    assert!(xml.contains(&line), "{line}: {xml}");
    let xml = part(&world, Target::Pptx, SLIDE);
    assert!(xml.contains("<a:lnSpc>"), "{xml}");
}

/// A footnote in Word has no text boxes: the box is a picture there.
#[test]
fn word_shows_the_box_as_a_picture_in_a_footnote() {
    let main = "Text#footnote[See #image(\"a.png\", alt: \"A sketch\", width: 80pt).] here.\n";
    let xml = part(&world(main, ""), Target::Docx, "word/footnotes.xml");
    assert!(!xml.contains("wps:txbx"), "{xml}");
    assert!(xml.contains("<pic:pic>"), "{xml}");
    assert!(xml.contains(r#"descr="A sketch""#), "{xml}");
}

/// A figure with a picture that exists and one that does not shows both on
/// a slide, and one with a missing picture alone keeps its caption.
#[test]
fn a_figure_on_a_slide_keeps_its_missing_picture_and_its_caption() {
    let todo = "#image(\"todo.png\", alt: \"A graph\", width: 60pt)";
    for (body, pictures) in [
        (
            format!("#image(\"ball.svg\", alt: \"A ball\", width: 60pt) {todo}"),
            1,
        ),
        (todo.to_owned(), 0),
    ] {
        let main = format!("#slide[\n= Title\n\n#figure[{body}][Two pictures.]\n]\n");
        let mut world = world(&main, "");
        world.set_file("ball.svg", RED.as_bytes().to_vec()).unwrap();
        let xml = part(&world, Target::Pptx, SLIDE);
        assert_eq!(xml.matches(r#"name="missing image""#).count(), 1, "{xml}");
        assert_eq!(xml.matches("<p:pic>").count(), pictures, "{xml}");
        assert!(xml.contains("Two pictures."), "{xml}");
    }
}

/// On a step that restyles the image, its words keep the box's look.
#[test]
fn a_step_leaves_the_words_of_the_box_their_look() {
    let main = "#slide[\nFirst.\n#pause\n#image(\"a.png\", alt: \"A graph\", width: 80pt)\n]\n";
    let world = world(main, "image:step(2) { color: red; font-size: 30pt; }");
    let xml = part(&world, Target::Pptx, "ppt/slides/slide2.xml");
    let shape = xml
        .split(r#"name="missing image""#)
        .nth(1)
        .expect("the box");
    assert!(shape.contains("4D4D4D"), "{shape}");
    assert!(!shape.contains(r#"sz="3000""#), "{shape}");
}

/// Text in several directions keeps all of its words.
#[test]
fn office_boxes_keep_every_run_of_their_text() {
    let main = "#image(\"a.png\", alt: \"כדור 12 13 עמודים 5-10\", width: 200pt)\n";
    let world = world(main, "doc { lang: \"he\"; }");
    let shape = shape(&world, Target::Docx, DOCUMENT);
    for word in ["כדור", "12", "13", "עמודים"] {
        assert!(shape.contains(word), "{word}: {shape}");
    }
    let letters: String = shape
        .split("<w:t ")
        .skip(1)
        .filter_map(|t| t.split_once('>')?.1.split_once('<').map(|(t, _)| t))
        .collect();
    assert!(letters.ends_with("5-10"), "{letters}");
}

/// The first box of a missing image in a part, and what follows it.
fn shape(world: &World, target: Target, name: &str) -> String {
    let xml = part(world, target, name);
    let (_, shape) = xml.split_once(r#"name="missing image""#).expect("the box");
    let end = shape.find("</wps:wsp>").or(shape.find("</p:sp>"));
    shape[..end.unwrap_or(shape.len())].to_owned()
}

/// A character no font has takes no letter of the text with it.
#[test]
fn office_boxes_keep_their_text_beside_a_character_no_font_has() {
    let main = "#image(\"a.png\", alt: \"A \u{10ffff} diagram\", width: 200pt)\n";
    let shape = shape(&world(main, ""), Target::Docx, DOCUMENT);
    assert!(shape.contains("diagram"), "{shape}");
}

/// Corners whose curve is wider than the padding are a path, whose text
/// keeps the padding alone.
#[test]
fn office_boxes_with_large_corners_keep_their_padding() {
    for (radius, preset) in [("6pt", true), ("50%", false)] {
        let sheet = format!("image > placeholder {{ border-radius: {radius}; padding: 6pt; }}");
        let shape = shape(&world(&format!("{BALL}\n"), &sheet), Target::Docx, DOCUMENT);
        assert_eq!(shape.contains(r#"prst="roundRect""#), preset, "{shape}");
        assert_eq!(shape.contains("<a:custGeom>"), !preset, "{shape}");
        // Six points and half of the line.
        assert_eq!(shape.contains(r#"lIns="80963""#), !preset, "{shape}");
    }
}

/// The letters of a box's text alone are in the font a deck embeds.
#[test]
fn a_deck_embeds_the_letters_of_the_box() {
    let font = |alt: &str| {
        let manifest = format!("{MANIFEST}\n[output]\nembed-fonts = true\n");
        let mut world = World::builder().build(&manifest, None).unwrap();
        let sheet = PAGE.replace("Source Serif 4", "STIX Two Text");
        world.set_source("main.fsty", &sheet).unwrap();
        let image = format!("#image(\"a.png\", alt: \"{alt}\", width: 200pt)");
        let main = format!("#slide[\nabc\n\n{image}\n]\n");
        world.set_source("main.fol", &main).unwrap();
        let compiled = folio::compile(&world, Target::Pptx, Some(&exam())).unwrap();
        let bytes = compiled.output.expect("a deck").to_vec();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut size = 0;
        for i in 0..archive.len() {
            let file = archive.by_index(i).unwrap();
            if file.name().unwrap().starts_with("ppt/fonts/") {
                size += file.size();
            }
        }
        size
    };
    assert!(font("Quartz & Jug @ §") > font("cab"));
}

/// On a slide too full for its pictures the box is smaller, and still a text
/// box, its words at their own size.
#[test]
fn a_full_slide_makes_the_box_smaller() {
    let slide = |above: &str| {
        format!(
            "#slide[\n  == Full\n  {above}\n\n  #image(\"a.png\", alt: \"one to come\", width: \
             50%)\n\n  Words.\n]\n"
        )
    };
    let shown = |main: &str| {
        let xml = part(&world(main, ""), Target::Pptx, "ppt/slides/slide1.xml");
        assert!(xml.contains("one to come</a:t>"), "{xml}");
        let boxed = xml.split("<p:grpSp>").nth(1).expect("the box").to_owned();
        let of = |name: &str| {
            let rest = boxed.split(name).nth(1).expect("the attribute");
            rest.split('"').next().unwrap().parse::<i64>().unwrap()
        };
        assert_eq!(of("<a:ext cx=\""), of("<a:chExt cx=\""), "{boxed}");
        (of("<a:ext cx=\""), of(" sz=\""))
    };
    let (whole, words) = shown(&slide("Words."));
    let (smaller, same) = shown(&slide(&"Words.\n\n  ".repeat(9)));
    assert!(smaller < whole * 9 / 10, "{smaller} of {whole}");
    assert_eq!(words, same);
}

/// In Word the box is level with its line by its `align-point`, as a picture.
#[test]
fn a_box_in_a_line_keeps_its_alignment_point() {
    let main = "Press #image(\"a.png\", alt: \"switch\", width: 60pt) now.\n";
    let position = |sheet: &str| {
        let xml = part(&world(main, sheet), Target::Docx, DOCUMENT);
        assert!(xml.contains("missing image"), "{xml}");
        xml.contains("<w:position w:val=\"-")
    };
    assert!(!position(""));
    assert!(position("image { align-point: center; }"));
}

/// PowerPoint's tables hold no box: that of a missing image in a figure's
/// cell stands over its cell, as a picture there does.
#[test]
fn a_box_in_a_figures_table_stands_over_its_cell() {
    let main = "#slide[\n  == Table\n  #figure[\n  #grid[\n  #cell[One]\n  #cell[#image(\"a.png\", \
                alt: \"one to come\", width: 60pt)]\n  ]\n  ][The table]\n]\n";
    let world = world(
        main,
        "figure { slide-role: picture; } grid { pptx-grid: table; }",
    );
    let xml = part(&world, Target::Pptx, "ppt/slides/slide1.xml");
    assert!(xml.contains("<a:tbl>"), "{xml}");
    assert_eq!(xml.matches(r#"name="missing image""#).count(), 1, "{xml}");
    assert_eq!(xml.matches("one to come</a:t>").count(), 1, "{xml}");
}

/// Such a box in the area beside the body's leaves the body's text where it
/// is without the image.
#[test]
fn a_box_in_another_area_leaves_the_body_its_place() {
    let sheet = "figure { slide-role: picture; slide-area: aside; } grid { pptx-grid: table; }\n\
                 slide-layout \"Two\" { title: area(5%, 5%, 42%, 15%); \
                 body: area(5%, 45%, 42%, 45%); aside: area(53%, 5%, 42%, 85%); }\n\
                 slide { slide-layout: \"Two\"; }";
    let top = |cell: &str| {
        let main = format!(
            "#slide[\n  == Areas\n  Beside it.\n\n  #figure[\n  #grid[\n  #cell[One]\n  \
             #cell[{cell}]\n  ]\n  ][The table]\n]\n"
        );
        let xml = part(&world(&main, sheet), Target::Pptx, "ppt/slides/slide1.xml");
        assert_eq!(
            xml.contains("missing image"),
            cell.contains("#image"),
            "{xml}"
        );
        let before = xml.split("Beside it.").next().unwrap();
        let shape = &before[before.rfind("<p:sp>").expect("the body")..];
        let space = shape.split("<a:spcBef>").nth(1).map(str::to_owned);
        let at = shape
            .split("<a:off ")
            .nth(1)
            .and_then(|s| s.split("/>").next());
        (at.map(str::to_owned), space)
    };
    let boxed = "#image(\"a.png\", alt: \"one to come\", width: 60pt)";
    assert_eq!(top(boxed), top("Two"));
}

/// On a baseline grid in Word, the line of the box is whole grid lines, as
/// that of a picture is.
#[test]
fn a_box_keeps_the_baseline_grid() {
    let xml = part(
        &world(
            &format!("{BALL}\n\nText.\n"),
            "page { baseline-grid: 14pt; }",
        ),
        Target::Docx,
        DOCUMENT,
    );
    let before = xml.split("missing image").next().unwrap();
    let paragraph = &before[before.rfind("<w:pPr>").expect("the paragraph")..];
    let line = paragraph.split("w:line=\"").nth(1).expect("its line");
    let line: u32 = line.split('"').next().unwrap().parse().unwrap();
    assert!(paragraph.contains("w:lineRule=\"exact\""), "{paragraph}");
    assert_eq!(line % 280, 0, "{paragraph}");
}

/// An answer that a paper only measures is not in its file, nor is the text
/// of a missing image in it.
#[test]
fn a_measured_box_is_no_leak() {
    let main = "Question.\n\n#figure(class: \"answer\")[#image(\"todo.png\", alt: \
                \"Graph of velocity against time for the falling ball\")]\n";
    let sheet = "@variant exam { figure.answer { display: space; } }";
    let world = world(main, sheet);
    for target in [Target::Docx, Target::Pptx, Target::Pdf] {
        let leaks = folio::check_leaks(&world, target, Some(&exam()), None).unwrap();
        assert!(
            leaks.iter().all(|d| d.severity != Severity::Error),
            "{leaks:?}"
        );
    }
}

/// Dots are round, and corners that differ leave the text its padding.
#[test]
fn office_boxes_keep_their_dots_and_padding() {
    let sheet = "image > placeholder { border: 2pt dotted #333333; padding: 6pt; \
                 border-radius: 20pt 0pt 0pt 20pt; }";
    let xml = part(&world(&format!("{BALL}\n"), sheet), Target::Docx, DOCUMENT);
    let shape = xml
        .split(r#"name="missing image""#)
        .nth(1)
        .expect("the box");
    assert!(shape.contains(r#"cap="rnd""#), "{shape}");
    // The padding and half of the line.
    assert!(shape.contains(r#"lIns="88900""#), "{shape}");
}

/// Borders that differ by side are lines on the box; a stylesheet that
/// hides the box leaves the image out.
#[test]
fn office_boxes_follow_their_style() {
    let main = format!("{BALL}\n");
    let sides = "image > placeholder { border: none; border-left: 3pt solid; }";
    let xml = part(&world(&main, sides), Target::Docx, DOCUMENT);
    assert_eq!(xml.matches(r#"name="border""#).count(), 1, "{xml}");
    let hidden = "image > placeholder { display: none; }";
    let xml = part(&world(&main, hidden), Target::Docx, DOCUMENT);
    assert!(!xml.contains("missing image"), "{xml}");
}

#[test]
fn hidden_alt_text_stays_out_of_the_other_variant() {
    let secret = "the answer is that the ball keeps its horizontal velocity throughout its flight";
    let world = world(
        &format!(
            "Text.\n\n#in-variant(\"key\")[\n#image(\"a.png\", alt: \"{secret}\")\n]\n\n\
             #image(\"b.png\", alt: \"shown\")\n"
        ),
        "",
    );
    let shown = drawn(&world);
    assert_eq!(shown.boxes.len(), 1);
    for variant in ["exam", "key"] {
        let name = Name::new(variant).unwrap();
        for target in [Target::Pdf, Target::Docx, Target::Pptx] {
            let leaks = folio::check_leaks(&world, target, Some(&name), None).unwrap();
            assert!(
                leaks.iter().all(|d| d.severity != Severity::Error),
                "{leaks:?}"
            );
        }
    }
}
