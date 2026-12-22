//! Drawings made smaller to fit their PowerPoint slide (SPEC §11.3,
//! D-1758-1): drawn again at that size, their text at its own.

use std::io::{Cursor, Read};

use folio::{Severity, Target, World};
use folio_core::project::Name;

/// A slide of 400pt by 300pt, whose body is 75pt to 270pt down it.
const STYLES: &str = r#"
doc { font: "Source Serif 4"; font-size: 11pt; }
slide-master "M" { slide-size: 400pt 300pt; }
slide-layout "L" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }
heading { slide-role: title; }
draw { font-size: 10pt; }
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
        .set_source("main.fol", &format!("#slide[\n{text}\n]\n"))
        .unwrap();
    world
}

/// The SVG pictures of the compiled deck, in order, and the code and
/// message of each warning.
fn compiled(world: &World) -> (Vec<String>, Vec<(String, String)>) {
    let compiled = folio::compile(world, Target::Pptx, Name::new("a").as_ref()).unwrap();
    let found = &compiled.diagnostics;
    assert!(
        found.iter().all(|d| d.severity != Severity::Error),
        "{found:#?}"
    );
    let warnings = found.iter();
    let warnings = warnings.map(|d| {
        (
            d.code.as_deref().unwrap_or_default().to_owned(),
            d.message.to_string(),
        )
    });
    let bytes = compiled.output.as_ref().expect("a deck");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let pictures = (1..).map_while(|n| {
        let mut out = String::new();
        let mut file = archive.by_name(&format!("ppt/media/image{n}.svg")).ok()?;
        file.read_to_string(&mut out).unwrap();
        Some(out)
    });
    (pictures.collect(), warnings.collect())
}

/// How wide the first path of a picture is, in points.
fn first_width(svg: &str) -> f64 {
    let path = svg.split(" d=\"").nth(1).expect("a path");
    let path = path.split('"').next().unwrap();
    let across: Vec<f64> = path
        .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .filter(|n| !n.is_empty())
        .map(|n| n.parse().unwrap())
        .step_by(2)
        .collect();
    let to = across.iter().copied().fold(f64::MIN, f64::max);
    to - across.iter().copied().fold(f64::MAX, f64::min)
}

/// How many letters a picture shows, and how many of them at 10pt, the size
/// their stylesheet gives them.
fn letters(svg: &str) -> (usize, usize) {
    let count = |of: &str| svg.matches(of).count();
    (
        count("transform=\"matrix("),
        count("transform=\"matrix(0.01 "),
    )
}

/// A drawing of a box of `height` by 30 units, 300pt wide, with a label.
fn labelled(height: u32) -> String {
    format!(
        "  = Title\n\n  Above\n\n  #draw(width: 300pt)[\n    #shape(rect((0, 0), (30, \
         {height})))\n    #label((15, 5))[H]\n  ]\n\n  Below\n"
    )
}

#[test]
fn a_drawing_made_smaller_keeps_the_size_of_its_text() {
    for export in ["", "draw { export-as: native; }\n"] {
        let (pictures, warnings) = compiled(&world(export, &labelled(30)));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(letters(&pictures[0]), (1, 1), "{}", pictures[0]);
        // Its geometry is smaller.
        assert!(first_width(&pictures[0]) < 200.0, "{}", pictures[0]);
    }
}

#[test]
fn labels_without_room_at_the_smaller_size_are_warned_of() {
    // Free of each other at the drawing's own size, and not at half.
    let mut text = String::from("  = Title\n\n  #draw(width: 300pt)[\n");
    text.push_str("    #shape(rect((0, 0), (30, 40)))\n");
    for x in 0..10 {
        for y in 0..20 {
            text.push_str(&format!("    #label(({}, {}))[wide]\n", x * 3, y * 2));
        }
    }
    text.push_str("  ]\n\n  Below\n");
    let (_, warnings) = compiled(&world("", &text));
    let own = "on its PowerPoint slide, where this drawing is made smaller to fit, this label \
               overlaps";
    assert!(
        warnings.iter().any(|(_, message)| message.starts_with(own)),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().all(|(_, message)| message.starts_with(own)),
        "{warnings:?}"
    );
}

#[test]
fn a_drawing_whose_text_leaves_it_no_room_is_scaled_with_a_warning() {
    let styles = "label { font-size: 260pt; }\n";
    let (pictures, warnings) = compiled(&world(styles, &labelled(10)));
    assert_eq!(pictures.len(), 1);
    assert!(
        warnings
            .iter()
            .any(|(code, _)| code == "pptx-drawing-scaled"),
        "{warnings:?}"
    );
}

#[test]
fn an_animated_drawing_is_scaled_with_a_warning() {
    let text = "  = Title\n\n  Above\n\n  #animate(to: 2s, start: on-step(1), t => [\n    \
                #draw(width: 300pt)[\n      #shape(rect((0, 0), (30, 30)))\n      \
                #shape(circle((t / 1s, 5), 1))\n    ]\n  ])\n\n  Below\n";
    let (pictures, warnings) = compiled(&world("", text));
    // Its box is as wide as before, and its frame on the slide smaller: the
    // pictures of what moves are made in it.
    assert!(
        (first_width(&pictures[0]) - 300.0).abs() < 1.0,
        "{}",
        pictures[0]
    );
    assert!(
        warnings
            .iter()
            .any(|(code, _)| code == "pptx-drawing-scaled"),
        "{warnings:?}"
    );
}

#[test]
fn a_drawing_is_one_size_on_every_step_and_leaves_out_what_a_step_does() {
    let text = "  = Title\n\n  #draw(width: 300pt)[\n    #shape(rect((0, 0), (30, 30)))\n    \
                #label((15, 5))[H]\n    #uncover(\"2-\")[#label((15, 20))[I]]\n  ]\n\n  Below\n";
    let (pictures, warnings) = compiled(&world("", text));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(pictures.len(), 2);
    let shown: Vec<_> = pictures.iter().map(|svg| letters(svg)).collect();
    assert_eq!(shown, [(1, 1), (2, 2)]);
    let widths = [first_width(&pictures[0]), first_width(&pictures[1])];
    assert!((widths[0] - widths[1]).abs() < 0.01, "{widths:?}");
}

#[test]
fn a_drawing_with_a_wide_label_is_as_large_as_fits() {
    // Its label, about half of its width, stands beside its geometry.
    let text = "  = Title\n\n  Above\n\n  #draw(width: 300pt)[\n    #shape(rect((0, 0), (10, 10)))\n    \
                #label((10, 10))[A label with many words in it]\n  ]\n\n  Below\n";
    let (pictures, warnings) = compiled(&world("label { label-side: right; }\n", text));
    assert!(warnings.is_empty(), "{warnings:?}");
    // Its geometry and its label, about 101pt, fill the picture's 141pt.
    let width = first_width(&pictures[0]);
    assert!((36.0..40.0).contains(&width), "{width}");
}

#[test]
fn graph_paper_is_made_smaller_with_its_drawing() {
    let text =
        "  = Title\n\n  Above\n\n  #draw(unit: 1cm)[#grid-paper((0, 0), (8, 8))]\n\n  Below\n";
    let (pictures, warnings) = compiled(&world("grid-paper { grid-levels: 5mm; }\n", text));
    assert!(warnings.is_empty(), "{warnings:?}");
    // 16 squares each way, as at its own size.
    let paper = pictures[0].split(" d=\"").nth(1).unwrap();
    let lines = paper.split('"').next().unwrap().matches('M').count();
    assert_eq!(lines, 34, "{}", pictures[0]);
    assert!(first_width(&pictures[0]) < 195.0, "{}", pictures[0]);
}

#[test]
fn a_drawing_whose_legend_would_cover_it_is_scaled() {
    let deck = |entries: usize| {
        let entry = "      #path((1, 1), (2, 2), label: [Series])\n";
        format!(
            "  = Title\n\n  Above\n\n  #draw(width: 300pt)[\n    #axis((0, 0), (10, 0))\n    \
             #axis((0, 0), (0, 8))\n    #path((0, 0), (10, 8))\n    #group(legend: true)[\n{}    ]\n  ]\n\n  Below\n",
            entry.repeat(entries)
        )
    };
    let (_, warnings) = compiled(&world("", &deck(2)));
    assert!(warnings.is_empty(), "{warnings:?}");
    // Over the axes, and inside them but over the lines.
    for entries in [10, 6] {
        let (_, warnings) = compiled(&world("", &deck(entries)));
        assert_eq!(warnings.len(), 1, "{entries}: {warnings:?}");
        assert_eq!(warnings[0].0, "pptx-drawing-scaled");
    }
}

#[test]
fn a_small_drawing_keeps_its_label_inside_its_shape() {
    let text = "  = Title\n\n  Above\n\n  #draw(width: 280pt)[#shape(rect((0, 0), (28, 40)))]\n\n  \
                #draw(width: 100pt)[#shape(rect((0, 0), (30, 25)), label: [area])]\n\n  Below\n";
    let (pictures, warnings) = compiled(&world("draw { font-size: 12pt; }\n", text));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(pictures[1].contains("matrix(0.012 "), "{}", pictures[1]);
}
