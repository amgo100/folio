//! `--strict-a11y` (SPEC §9.4, §11.1): with alt text required, each image
//! and drawing a build shows without `alt` is an error at its element, in
//! every target, in place of the PDF writer's warning; with every one
//! described, the build has no such error.

use folio::{Diagnostic, Name, Severity, Target, World};

const MANIFEST: &str = "\
[components]
plot = {}

[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
lang = \"en\"

[variants.paper]
targets = [\"pdf\", \"docx\", \"pptx\"]
";

const SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"10\">\
                   <rect width=\"20\" height=\"10\"/></svg>";

/// A document with a title (so the PDF claims PDF/UA-1 when it can), an
/// image and a drawing, each described or not.
fn world(image_alt: &str, draw_alt: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_file("ball.svg", SVG.as_bytes()).unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Motion])\n\n\
                 #image(\"ball.svg\", width: 2cm{image_alt})\n\n\
                 #draw(unit: 1cm{draw_alt})[\n#path((0, 0), (1, 1))\n]\n"
            ),
        )
        .unwrap();
    world
}

fn diagnostics(world: &World, target: Target) -> Vec<Diagnostic> {
    folio::compile(world, target, Some(&Name::new("paper").unwrap()))
        .unwrap()
        .diagnostics
        .to_vec()
}

fn checked(world: &World, target: Target) -> Vec<Diagnostic> {
    folio::check(world, target, Some(&Name::new("paper").unwrap()))
        .unwrap()
        .diagnostics
        .to_vec()
}

/// The messages of the build's `strict-a11y` errors.
fn strict(diagnostics: &[Diagnostic]) -> Vec<String> {
    diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("strict-a11y"))
        .inspect(|d| assert_eq!(d.severity, Severity::Error))
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn undescribed_images_and_drawings_are_errors_in_every_target() {
    let mut world = world("", "");
    world.set_strict_a11y(true);
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        let expected = ["this image has no alt text", "this drawing has no alt text"];
        assert_eq!(strict(&diagnostics(&world, target)), expected, "{target}");
        assert_eq!(strict(&checked(&world, target)), expected, "{target}");
    }
    // The PDF writer's warning about the image gives way to the error.
    assert!(
        !diagnostics(&world, Target::Pdf)
            .iter()
            .any(|d| d.severity == Severity::Warning && d.message.ends_with("has no alt text")),
    );
}

#[test]
fn described_images_and_drawings_pass() {
    let mut world = world(", alt: \"A ball.\"", ", alt: \"A line.\"");
    world.set_strict_a11y(true);
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        assert_eq!(strict(&diagnostics(&world, target)), Vec::<String>::new());
    }
    // Alt text of only spaces describes nothing.
    let mut blank = self::world(", alt: \"  \"", ", alt: \"A line.\"");
    blank.set_strict_a11y(true);
    assert_eq!(
        strict(&diagnostics(&blank, Target::Pdf)),
        ["this image has no alt text"]
    );
}

#[test]
fn without_the_flag_nothing_is_required() {
    let world = world("", "");
    assert!(!world.strict_a11y());
    assert_eq!(
        strict(&diagnostics(&world, Target::Pdf)),
        Vec::<String>::new()
    );
    // The PDF writer still warns that the file cannot claim PDF/UA-1.
    assert!(
        diagnostics(&world, Target::Pdf)
            .iter()
            .any(|d| d.severity == Severity::Warning && d.message.ends_with("has no alt text")),
    );
}

/// What a variant does not show needs no description.
#[test]
fn hidden_images_need_none() {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_file("ball.svg", SVG.as_bytes()).unwrap();
    world
        .set_source(
            "main.fol",
            "#except-variant(\"paper\")[#image(\"ball.svg\", width: 2cm)]\n\nText.\n",
        )
        .unwrap();
    world.set_strict_a11y(true);
    assert_eq!(
        strict(&diagnostics(&world, Target::Pdf)),
        Vec::<String>::new()
    );
}

/// Images a render template places count, at the template; one
/// error stands for the instances a loop makes from one place; a
/// described drawing's labels need no alt text of their own.
#[test]
fn template_images_and_loops() {
    let manifest = MANIFEST.replace(
        "lang = \"en\"",
        "lang = \"en\"\nstyles = [\"styles/main.fsty\"]",
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_file("ball.svg", SVG.as_bytes()).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "render heading { header: image(\"ball.svg\"); }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Motion])\n\n= Motion\n\n= Forces\n\n\
             #for i in range(3) [#image(\"ball.svg\", width: 1cm)]\n\n\
             #draw(unit: 1cm, alt: \"A ball and its path.\")[\n\
             #label((0, 0))[#image(\"ball.svg\", width: 5mm)]\n]\n",
        )
        .unwrap();
    world.set_strict_a11y(true);
    let found = diagnostics(&world, Target::Pdf);
    // The heading's template image and the loop's, but not the image in
    // the described drawing's label.
    assert_eq!(
        strict(&found),
        [
            "this image has no alt text",
            "this template image has no alt text"
        ]
    );
    // No other error: the drawing and its label are well formed.
    assert!(
        found
            .iter()
            .all(|d| d.severity != Severity::Error || d.code.as_deref() == Some("strict-a11y")),
        "{found:?}"
    );
    // No PDF warning stands beside them.
    assert!(
        !found
            .iter()
            .any(|d| d.severity == Severity::Warning && d.message.ends_with("has no alt text")),
        "{found:?}"
    );
}

/// A plot, which the plot component's generator draws, is a drawing: one
/// without alt text is an error, and one with it passes.
#[test]
fn plots_need_alt_text() {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "main.fol",
            "#plot(x: (0, 4), y: (0, 20))[\n#series(fn: t => 4.9 * t, domain: (0, 4))\n]\n\n\
             #plot(x: (0, 4), y: (0, 20), alt: \"A straight line.\")[\n\
             #series(fn: t => 4.9 * t, domain: (0, 4))\n]\n",
        )
        .unwrap();
    world.set_strict_a11y(true);
    let found = diagnostics(&world, Target::Pdf);
    assert!(
        found
            .iter()
            .all(|d| d.severity != Severity::Error || d.code.as_deref() == Some("strict-a11y")),
        "{found:?}"
    );
    assert_eq!(strict(&found), ["this drawing has no alt text"]);
}

/// Images and drawings a variant replaces with a placeholder or shows as
/// a space show nothing that needs a description.
#[test]
fn replaced_images_and_drawings_need_none() {
    let manifest = MANIFEST.replace(
        "lang = \"en\"",
        "lang = \"en\"\nstyles = [\"styles/main.fsty\"]",
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_file("ball.svg", SVG.as_bytes()).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "image.later { display: placeholder(\"[figure]\"); }\n\
             draw.later { display: hidden; }\n\
             draw.gone { display: placeholder(\"[drawing]\"); }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "See #image(\"ball.svg\", width: 1cm, class: \"later\").\n\n\
             #draw(unit: 1cm, class: \"later\")[\n#path((0, 0), (1, 1))\n]\n\n\
             #draw(unit: 1cm, class: \"gone\")[\n#path((0, 0), (1, 1))\n]\n",
        )
        .unwrap();
    world.set_strict_a11y(true);
    let found = diagnostics(&world, Target::Pdf);
    assert!(
        found.iter().all(|d| d.severity != Severity::Error),
        "{found:?}"
    );
    // Shown, the same image is an error.
    world.set_source("styles/main.fsty", "").unwrap();
    assert_eq!(
        strict(&diagnostics(&world, Target::Pdf)),
        [
            "this image has no alt text",
            "this drawing has no alt text",
            "this drawing has no alt text"
        ]
    );
}
