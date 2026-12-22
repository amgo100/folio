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
targets = ["pdf"]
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

#[test]
fn word_and_powerpoint_leave_the_image_out() {
    for (target, main) in [
        (Target::Docx, format!("Before.\n\n{BALL}\nAfter.\n")),
        (Target::Pptx, format!("#slide[\nBefore.\n\n{BALL}]\n")),
    ] {
        let world = world(&main, "");
        let compiled = folio::compile(&world, target, Some(&exam())).unwrap();
        assert!(compiled.output.is_some(), "{:?}", compiled.diagnostics);
        assert_eq!(
            problems(&world, target),
            missing(Severity::Warning, "ball.png")
        );
    }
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
        let leaks = folio::check_leaks(&world, Target::Pdf, Some(&name), None).unwrap();
        assert!(
            leaks.iter().all(|d| d.severity != Severity::Error),
            "{leaks:?}"
        );
    }
}
