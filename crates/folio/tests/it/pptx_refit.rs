//! Drawings made smaller to fit their PowerPoint slide (SPEC §11.3,
//! D-1758-1): drawn again at that size, their text at its own.

use std::io::{Cursor, Read};

use folio::{Severity, Target, World};
use folio_core::project::Name;

/// A slide of 400pt by 300pt, whose body is 75pt to 270pt down it.
/// The title's space sets the content down to where the body's area starts.
const STYLES: &str = r#"
doc { font: "Source Serif 4"; font-size: 11pt; }
slide-master "M" { slide-size: 400pt 300pt; }
slide-layout "L" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }
heading { slide-role: title; space-after: 29.8pt; }
draw { font-size: 10pt; }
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
        .set_source("main.fol", &format!("#slide[\n{text}\n]\n"))
        .unwrap();
    world
}

/// A picture as a slide shows it.
#[derive(Debug)]
struct Picture {
    svg: String,
    /// How large its frame shows it: its width on the slide over its own.
    scale: f64,
}

/// What follows `before` in `text`, up to the next quotation mark.
fn after<'a>(text: &'a str, before: &str) -> &'a str {
    let (_, rest) = text
        .split_once(before)
        .unwrap_or_else(|| panic!("no {before}: {text}"));
    rest.split('"').next().unwrap()
}

/// The pictures of the compiled deck, in order, each once, and the code and
/// message of each warning.
fn compiled(world: &World) -> (Vec<Picture>, Vec<(String, String)>) {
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
    let mut part = |name: &str| {
        let mut out = String::new();
        let mut file = archive.by_name(name).ok()?;
        file.read_to_string(&mut out).unwrap();
        Some(out)
    };
    let mut pictures = Vec::new();
    let mut seen = Vec::new();
    for n in 1.. {
        let Some(slide) = part(&format!("ppt/slides/slide{n}.xml")) else {
            break;
        };
        let rels = part(&format!("ppt/slides/_rels/slide{n}.xml.rels")).unwrap();
        for pic in slide.split("<p:pic>").skip(1) {
            let id = format!("Id=\"{}\"", after(after_tag(pic, "svgBlip"), "r:embed=\""));
            let rel = rels.split("<Relationship ").find(|r| r.contains(&id));
            let name = after(rel.unwrap(), "Target=\"../").to_owned();
            if seen.contains(&name) {
                continue;
            }
            let svg = part(&format!("ppt/{name}")).unwrap();
            let frame: f64 = after(pic, "<a:ext cx=\"").parse().unwrap();
            let own = after(&svg, " width=\"").trim_end_matches("pt");
            let scale = frame / 12700.0 / own.parse::<f64>().unwrap();
            seen.push(name);
            pictures.push(Picture { svg, scale });
        }
    }
    (pictures, warnings.collect())
}

/// What follows the first tag named `tag`.
fn after_tag<'a>(text: &'a str, tag: &str) -> &'a str {
    text.split_once(tag).expect("the tag").1
}

/// How wide the first path of a picture is on its slide, in points.
fn first_width(picture: &Picture) -> f64 {
    let path = picture.svg.split(" d=\"").nth(1).expect("a path");
    let path = path.split('"').next().unwrap();
    let across: Vec<f64> = path
        .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .filter(|n| !n.is_empty())
        .map(|n| n.parse().unwrap())
        .step_by(2)
        .collect();
    let to = across.iter().copied().fold(f64::MIN, f64::max);
    (to - across.iter().copied().fold(f64::MAX, f64::min)) * picture.scale
}

/// How many letters a picture shows, and how many of them at `size` points
/// on its slide.
fn letters(picture: &Picture, size: f64) -> (usize, usize) {
    let sizes = picture.svg.split("transform=\"matrix(").skip(1);
    let sizes: Vec<f64> = sizes
        .map(|m| m.split(' ').next().unwrap().parse::<f64>().unwrap() * 1000.0 * picture.scale)
        .collect();
    let at = sizes.iter().filter(|s| (**s - size).abs() < 0.02);
    (sizes.len(), at.count())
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
        assert_eq!(letters(&pictures[0], 10.0), (1, 1), "{:?}", pictures[0]);
        // Its geometry is smaller.
        assert!(first_width(&pictures[0]) < 200.0, "{:?}", pictures[0]);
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
    // Its text is smaller with the rest.
    assert_eq!(letters(&pictures[0], 10.0).1, 0, "{:?}", pictures[0]);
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
    let shown: Vec<_> = pictures.iter().map(|p| letters(p, 10.0)).collect();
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
    // Its geometry and its label, about 101pt, fill the picture's 155pt.
    let width = first_width(&pictures[0]);
    assert!((50.0..54.0).contains(&width), "{width}");
}

#[test]
fn graph_paper_is_made_smaller_with_its_drawing() {
    let text =
        "  = Title\n\n  Above\n\n  #draw(unit: 1cm)[#grid-paper((0, 0), (8, 8))]\n\n  Below\n";
    let (pictures, warnings) = compiled(&world("grid-paper { grid-levels: 5mm; }\n", text));
    assert!(warnings.is_empty(), "{warnings:?}");
    // 16 squares each way, as at its own size.
    let paper = pictures[0].svg.split(" d=\"").nth(1).unwrap();
    let lines = paper.split('"').next().unwrap().matches('M').count();
    assert_eq!(lines, 34, "{:?}", pictures[0]);
    assert!(first_width(&pictures[0]) < 195.0, "{:?}", pictures[0]);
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
    assert_eq!(letters(&pictures[1], 12.0), (4, 4), "{:?}", pictures[1]);
}

#[test]
fn a_legend_is_drawn_again_unless_it_covers_more_than_in_layout() {
    let deck = |marks: &str, position: &str, classes: &str| {
        let styles = format!("group {{ legend-position: {position}; }}\n{classes}");
        let entry = "      #path((1, 1), (2, 2), label: [Series])\n".repeat(3);
        let text = format!(
            "  = Title\n\n  Above\n\n  #draw(width: 300pt)[\n    #axis((0, 0), (10, 0))\n    \
             #axis((0, 0), (0, 8))\n{marks}    #group(legend: true)[\n{entry}    ]\n  ]\n\n  Below\n"
        );
        let (_, warnings) = compiled(&world(&styles, &text));
        warnings
            .into_iter()
            .map(|(code, _)| code)
            .collect::<Vec<_>>()
    };
    // It stands over a curve in layout already.
    let through = "    #path((0, 6.5), (10, 6.5))\n";
    assert!(deck(through, "top-left", "").is_empty());
    // A filled point without a line that it comes to cover.
    let dot = "    #path((2.7, 5.7), (2.9, 5.7), class: \"dots\")\n";
    let filled = "path.dots { stroke: none; symbol: circle; }\n";
    assert_eq!(deck(dot, "top-left", filled), ["pptx-drawing-scaled"]);
    // One that is hidden covers nothing.
    let hidden = format!("{filled}group {{ display: hidden; }}\n");
    assert!(deck(dot, "top-left", &hidden).is_empty());
}
