//! Graphics (SPEC §9): drawings of graphic primitives, styled by the
//! graphic properties, with labels set in the document's fonts and placed
//! around their anchors, laid out as one object.

use folio::{Diagnostic, FormattingMode, Fragment, FragmentItem, Point, Severity, Target, World};

fn world(style: &str, text: &str) -> World {
    let manifest = "[components]\nunits = {}\nplot = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; }}\n{style}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// A shape on a page: where it is drawn from, its fill and stroke as
/// their debug forms, and the points of its path, on the page.
#[derive(Debug)]
struct Drawn {
    fill: String,
    stroke: String,
    points: Vec<(f64, f64)>,
}

/// The shapes and the text runs (by the position of their baseline's
/// start) drawn on the first page.
fn drawn(world: &World) -> (Vec<Drawn>, Vec<(f64, f64)>) {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut shapes = Vec::new();
    let mut runs = Vec::new();
    walk(
        &pages.pages[0].fragment,
        Point::zero(),
        &mut shapes,
        &mut runs,
    );
    (shapes, runs)
}

fn walk(fragment: &Fragment, at: Point, shapes: &mut Vec<Drawn>, runs: &mut Vec<(f64, f64)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => walk(group, here, shapes, runs),
            FragmentItem::Text(_) => runs.push((here.x.to_pt(), here.y.to_pt())),
            FragmentItem::Shape { shape, .. } => {
                // The path's types are not re-exported: read its points
                // from its debug form (`x: 12.5pt, y: 3pt`).
                let debug = format!("{:?}", shape.path);
                let numbers: Vec<f64> = debug
                    .split(": ")
                    .skip(1)
                    .filter_map(|rest| rest.find("pt").and_then(|end| rest[..end].parse().ok()))
                    .collect();
                let points = numbers
                    .chunks_exact(2)
                    .map(|xy| (xy[0] + here.x.to_pt(), xy[1] + here.y.to_pt()))
                    .collect();
                shapes.push(Drawn {
                    fill: format!("{:?}", shape.fill),
                    stroke: format!("{:?}", shape.stroke),
                    points,
                });
            }
            _ => {}
        }
    }
}

fn span(points: &[(f64, f64)]) -> ((f64, f64), (f64, f64)) {
    let xs = points.iter().map(|p| p.0);
    let ys = points.iter().map(|p| p.1);
    (
        (
            xs.clone().fold(f64::MAX, f64::min),
            xs.fold(f64::MIN, f64::max),
        ),
        (
            ys.clone().fold(f64::MAX, f64::min),
            ys.fold(f64::MIN, f64::max),
        ),
    )
}

const FBD: &str = "#draw(unit: 1cm, alt: \"A block with its reaction R up and its weight W down.\")[\n\
  #shape(rect((0, 0), (3, 1.5)), class: \"block\")\n\
  #arrow((1.5, 1.5), (1.5, 3), class: \"force\", label: $R$)\n\
  #arrow((1.5, 0), (1.5, -1.5), class: \"force weight\", label: $W$)\n\
] <fig:fbd>\n";

const FBD_STYLE: &str = "$ink: #1a1a1a;\n$accent: #c0392b;\n$paper-tint: #eef2f7;\n\
     arrow.force  { stroke: 1.2pt $ink; head: stealth 5pt; label-side: right; }\n\
     arrow.weight { stroke-color: $accent; }\n\
     shape.block  { fill: $paper-tint; stroke: 0.6pt $ink; }\n";

/// The free-body diagram of SPEC §9.1: a block, the reaction up and the
/// weight down in the accent colour, each labelled to its right.
#[test]
fn the_free_body_diagram() {
    let world = world(FBD_STYLE, FBD);
    let diagnostics = diagnostics(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (shapes, runs) = drawn(&world);
    // The block's fill and outline, and each arrow's line and head.
    assert_eq!(shapes.len(), 6, "{shapes:#?}");
    let block = &shapes[0];
    assert!(block.fill.contains("r: 238, g: 242, b: 247"), "{block:?}");
    assert_eq!(block.stroke, "None");
    let outline = &shapes[1];
    assert!(outline.stroke.contains("thickness: 0.6pt"), "{outline:?}");
    let ((x0, x1), (y0, y1)) = span(&block.points);
    // 3cm by 1.5cm.
    assert!((x1 - x0 - 85.039).abs() < 0.01, "{}", x1 - x0);
    assert!((y1 - y0 - 42.520).abs() < 0.01, "{}", y1 - y0);
    // The reaction in ink above the block, the weight in the accent below.
    let reaction = &shapes[2];
    assert!(
        reaction.stroke.contains("r: 26, g: 26, b: 26"),
        "{reaction:?}"
    );
    assert!(reaction.stroke.contains("thickness: 1.2pt"), "{reaction:?}");
    assert!(span(&reaction.points).1.1 <= y0 + 1e-6);
    let head = &shapes[3];
    assert!(head.fill.contains("r: 26, g: 26, b: 26"), "{head:?}");
    let weight = &shapes[4];
    assert!(weight.stroke.contains("r: 192, g: 57, b: 43"), "{weight:?}");
    assert!(span(&weight.points).1.0 >= y1 - 1e-6);
    assert!(shapes[5].fill.contains("r: 192, g: 57, b: 43"));
    // The labels, set in the math font, to the right of the arrows' tips.
    let centre = (x0 + x1) / 2.0;
    let labels: Vec<&(f64, f64)> = runs.iter().filter(|(_, y)| *y < y0 || *y > y1).collect();
    assert_eq!(labels.len(), 2, "{runs:?}");
    for (x, _) in &labels {
        assert!(*x > centre, "{runs:?}");
    }
    assert!(
        labels.iter().any(|(_, y)| *y < y0 - 30.0),
        "R near the top: {runs:?}"
    );
    assert!(
        labels.iter().any(|(_, y)| *y > y1 + 30.0),
        "W near the foot: {runs:?}"
    );
}

/// A greyscale version for photocopying is one token change (SPEC §9.2).
#[test]
fn greyscale_is_one_token_change() {
    let colour = world(FBD_STYLE, FBD);
    let grey = world(&FBD_STYLE.replace("#c0392b", "#666666"), FBD);
    let accent = |w: &World, rgb: &str| {
        drawn(w)
            .0
            .iter()
            .filter(|s| s.stroke.contains(rgb) || s.fill.contains(rgb))
            .count()
    };
    assert_eq!(accent(&colour, "r: 192, g: 57, b: 43"), 2);
    assert_eq!(accent(&grey, "r: 192, g: 57, b: 43"), 0);
    assert_eq!(accent(&grey, "r: 102, g: 102, b: 102"), 2);

    // A palette is a list of colours that a token can hold.
    let plot = "#draw(class: \"plot\")[\n#path((0, 0), (1, 1))\n#path((0, 1), (1, 0))\n\
                #path((0, 0.5), (1, 0.5))\n]\n";
    let colours = "$series: #c0392b, #2e86c1;\ndraw.plot { palette: $series; }\n";
    let strokes = |w: &World| -> Vec<String> {
        drawn(w)
            .0
            .iter()
            .map(|s| {
                let at = s.stroke.find("r: ").unwrap();
                s.stroke[at..at + 22].to_string()
            })
            .collect()
    };
    let w = world(colours, plot);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    // In order, the third taking the first again (`:nth`).
    assert_eq!(
        strokes(&w),
        [
            "r: 192, g: 57, b: 43, ",
            "r: 46, g: 134, b: 193,",
            "r: 192, g: 57, b: 43, "
        ]
    );
    let g = world(
        &colours.replace("#c0392b, #2e86c1", "#000000, #999999"),
        plot,
    );
    assert_eq!(
        strokes(&g),
        [
            "r: 0, g: 0, b: 0, a: 2",
            "r: 153, g: 153, b: 153",
            "r: 0, g: 0, b: 0, a: 2"
        ]
    );
}

/// A label with no free position around its anchor is reported (SPEC
/// §9.3).
#[test]
fn a_crowded_label_is_reported() {
    let labels: String = (0..12).map(|_| "#label((0, 0))[Crowded]\n").collect();
    let w = world("", &format!("#draw[\n{labels}]\n"));
    let found: Vec<_> = diagnostics(&w)
        .into_iter()
        .filter(|d| d.message.starts_with("this label overlaps"))
        .collect();
    assert!(!found.is_empty());
    assert!(found.iter().all(|d| d.severity == Severity::Warning));
    // Two labels at one point both find room, on either side of it.
    let w = world(
        "label { label-side: right; }\n",
        "#draw[\n#label((0, 0))[A]\n#label((0, 0))[B]\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
}

/// Geometry is checked as it is written.
#[test]
fn geometry_errors() {
    let message = |text: &str| -> String {
        let w = world("", text);
        let errors: Vec<String> = diagnostics(&w)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.message.to_string())
            .collect();
        assert_eq!(errors.len(), 1, "{errors:?}");
        errors[0].clone()
    };
    assert_eq!(
        message("#draw[#shape(circle((0, 0)))]\n"),
        "missing argument: a radius"
    );
    assert_eq!(
        message("#draw[#arrow((0, 0))]\n"),
        "an arrow needs two points or more, not 1"
    );
    assert_eq!(
        message("#draw[#shape(rect((0, 0), (1, 2, 3)))]\n"),
        "a point is an array of two numbers, `(x, y)`, not of 3 items"
    );
    // The same shape written with its fields.
    let w = world(
        "",
        "#draw[#shape(geometry: \"ellipse\", points: ((0, 0),), radii: (2, 1))]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    assert_eq!(drawn(&w).0.len(), 1);
}

/// Primitives are drawn only in a drawing, and a drawing draws only
/// primitives.
#[test]
fn primitives_belong_in_drawings() {
    let w = world("", "#arrow((0, 0), (1, 1))\n\n#draw[Some text]\n");
    let messages: Vec<String> = diagnostics(&w)
        .into_iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("is a graphic primitive and is drawn only inside")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("a drawing holds graphic primitives")),
        "{messages:?}"
    );
}

/// Hatching, symbols, groups and axes with ticks.
#[test]
fn hatching_symbols_and_axes() {
    let w = world(
        "shape.ground { hatch: 45deg 2pt; stroke: none; }\n\
         group.data { symbol: circle; symbol-size: 3pt; stroke: none; }\n\
         axis { head: open; }\n",
        "#draw(unit: 1cm)[\n\
         #shape(rect((0, -0.5), (4, 0)), class: \"ground\")\n\
         #group(class: \"data\")[#path((0, 1), (1, 2), (2, 1.5))]\n\
         #axis((0, 0), (4, 0), step: 1, label: [$t$ / s])\n\
         ]\n",
    );
    let diagnostics = diagnostics(&w);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (shapes, runs) = drawn(&w);
    // The hatching: lines inside the ground, and no outline.
    let hatch = &shapes[0];
    assert!(hatch.points.len() > 10, "{hatch:?}");
    // Three symbols, filled, and no line through them.
    let symbols = shapes.iter().filter(|s| s.fill != "None").count();
    assert!(symbols >= 3, "{shapes:#?}");
    // The axis's ticks are labelled 0 to 4, and the axis has its own
    // label: six runs (the label's maths and its text).
    assert!(runs.len() >= 6, "{runs:?}");
}

/// `width` scales a drawing's unit so that its geometry spans it.
#[test]
fn width_scales_a_drawing() {
    let w = world("draw { width: 100pt; }\n", "#draw[#path((0, 0), (4, 1))]\n");
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (shapes, _) = drawn(&w);
    let ((x0, x1), (y0, y1)) = span(&shapes[0].points);
    assert!((x1 - x0 - 100.0).abs() < 1e-6, "{}", x1 - x0);
    assert!((y1 - y0 - 25.0).abs() < 1e-6, "{}", y1 - y0);
}

/// Formatting modes (SPEC §9.5): an override on a primitive applies in
/// local mode and is a violation in strict mode, which takes classes and
/// labels only.
#[test]
fn overrides_on_primitives() {
    const TEXT: &str = "#draw[#arrow((0, 0), (1, 1), override: (stroke-color: tok.warn))]\n";
    let mut w = world("$warn: #ff0000;\n", TEXT);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (shapes, _) = drawn(&w);
    assert!(
        shapes[0].stroke.contains("r: 255, g: 0, b: 0"),
        "{shapes:?}"
    );
    w.set_formatting_mode(FormattingMode::Strict, false);
    let violations: Vec<_> = folio::check(&w, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("strict-mode"))
        .cloned()
        .collect();
    assert_eq!(violations.len(), 1, "{violations:?}");
}

/// What a variant hides is not drawn (SPEC §6.4): a hidden primitive is
/// left out of its drawing, and a hidden drawing draws nothing where its
/// space stands.
#[test]
fn hidden_primitives_and_drawings() {
    let w = world(
        "arrow.answer { display: hidden; }\n",
        "#draw[\n#shape(rect((0, 0), (1, 1)))\n\
         #arrow((0, 0), (1, 1), class: \"answer\", label: [Answer])\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (shapes, runs) = drawn(&w);
    assert_eq!(shapes.len(), 1, "{shapes:#?}");
    assert!(runs.is_empty(), "{runs:?}");
    // It keeps its place: the drawing is as large as where it is shown.
    let size = |w: &World| {
        let text = folio::text(w, Target::Pdf, None).unwrap().unwrap();
        let lines = folio::lines(w, Target::Pdf, None).unwrap().unwrap();
        let object = text.paragraphs[0].objects[0].clone();
        lines.maths.object(&object).unwrap().0.width
    };
    let shown = world(
        "",
        "#draw[\n#shape(rect((0, 0), (1, 1)))\n\
         #arrow((0, 0), (3, 1), class: \"answer\")\n]\n",
    );
    let hidden = world(
        "arrow.answer { display: hidden; }\n",
        "#draw[\n#shape(rect((0, 0), (1, 1)))\n\
         #arrow((0, 0), (3, 1), class: \"answer\")\n]\n",
    );
    assert_eq!(size(&shown), size(&hidden));
    let w = world(
        "draw.answer { display: hidden; }\n",
        "Before.\n\n#draw(class: \"answer\", alt: \"The answer.\")[\n\
         #arrow((0, 0), (1, 1), label: [Answer])\n]\n\nAfter.\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (shapes, runs) = drawn(&w);
    assert!(shapes.is_empty(), "{shapes:#?}");
    // The two paragraphs, with the drawing's space between them.
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(runs[1].1 - runs[0].1 > 28.0, "{runs:?}");
}

/// `stroke: none` draws no line, whatever an inherited longhand says; the
/// longhands win over the parts of `stroke`.
#[test]
fn stroke_none_and_the_longhands() {
    let w = world(
        "draw { stroke-width: 2pt; stroke-color: #00ff00; }\n\
         path.points { stroke: none; symbol: square; }\n\
         path.line { stroke: 1pt #ff0000; }\n",
        "#draw[\n#path((0, 0), (1, 1), class: \"points\")\n\
         #path((0, 1), (1, 0), class: \"line\")\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (shapes, _) = drawn(&w);
    // Two symbols, filled, then the second path's line.
    assert_eq!(shapes.len(), 3, "{shapes:#?}");
    assert!(
        shapes[..2].iter().all(|s| s.stroke == "None"),
        "{shapes:#?}"
    );
    let line = &shapes[2];
    assert!(line.stroke.contains("r: 0, g: 255, b: 0"), "{line:?}");
    assert!(line.stroke.contains("thickness: 2.0pt"), "{line:?}");
}

/// Limits: coordinates, the unit, hatching and ticks.
#[test]
fn limits() {
    let errors = |text: &str| -> Vec<String> {
        let w = world("", text);
        diagnostics(&w)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.message.to_string())
            .collect()
    };
    assert_eq!(
        errors("#draw[#path((0, 0), (1e7, 1))]\n"),
        ["a drawing's coordinates and sizes lie within ±1,000,000 of its units"]
    );
    assert_eq!(
        errors("#draw(unit: -1cm)[#path((0, 0), (1, 1))]\n"),
        ["a drawing's `unit` is a positive length of at most 1000pt, such as `1cm`"]
    );
    let warnings = |style: &str, text: &str| -> Vec<String> {
        let w = world(style, text);
        diagnostics(&w)
            .into_iter()
            .map(|d| d.message.to_string())
            .collect()
    };
    let found = warnings(
        "shape { hatch: 0deg 0.01pt; }\n",
        "#draw[#shape(rect((0, 0), (2, 2)))]\n",
    );
    assert!(
        found[0].starts_with("this hatching would take more than 2000 lines"),
        "{found:?}"
    );
    let found = warnings("", "#draw[#axis((0, 0), (5, 0), ticks: range(0, 300))]\n");
    assert!(
        found[0].starts_with("this axis would have more than 200 ticks"),
        "{found:?}"
    );
    let found = warnings("", "#draw(unit: 1000pt)[#path((0, 0), (100, 0))]\n");
    assert!(
        found[0].starts_with("this drawing would be more than 14400pt across"),
        "{found:?}"
    );
}

/// A label wider than the body is set on one line, and none of the lines
/// the body's width would break it into is reported: only the drawing,
/// which is wider than its line, is overfull.
#[test]
fn long_labels_are_not_overfull_lines() {
    let long = "a long label ".repeat(30);
    let w = world("", &format!("#draw[#label((0, 0))[{long}]]\n"));
    let found: Vec<String> = diagnostics(&w)
        .into_iter()
        .map(|d| d.message.to_string())
        .filter(|m| m.contains("overfull"))
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
}

/// A length alone in `head` sizes the arrow's own stealth head.
#[test]
fn a_head_of_a_length() {
    let w = world("arrow { head: 10pt; }\n", "#draw[#arrow((0, 0), (3, 0))]\n");
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let (shapes, _) = drawn(&w);
    assert_eq!(shapes.len(), 2, "{shapes:#?}");
    let ((x0, x1), (y0, y1)) = span(&shapes[1].points);
    assert!((x1 - x0 - 10.0).abs() < 1e-6, "{}", x1 - x0);
    assert!((y1 - y0 - 8.0).abs() < 1e-6, "{}", y1 - y0);
}

/// A footnote in a label is an error: it has no text to follow.
#[test]
fn a_footnote_in_a_label() {
    let w = world(
        "",
        "#draw[#shape(rect((0, 0), (1, 1)), label: [F#footnote[The net force.]])]\n",
    );
    let errors: Vec<String> = diagnostics(&w)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with("a drawing's label cannot hold a footnote"));
}

/// An element of a project, shown with a render template that draws (SPEC
/// §5.3): a title and a body.
const EXAMPLE: &str = "#doc(title: [Drawn templates])\n\n\
     #element example(title: content = none, subtitle: content = none) {\n  kind: block\n  body: blocks\n}\n\n\
     #example(title: [Ball])[A ball falls.]\n";

/// The shapes a template draws, with what [`diagnostics`] reports.
fn template_shapes(style: &str) -> (Vec<Drawn>, Vec<(f64, f64)>, Vec<Diagnostic>) {
    let w = world(style, EXAMPLE);
    let diagnostics = diagnostics(&w);
    let (shapes, runs) = drawn(&w);
    (shapes, runs, diagnostics)
}

/// The template of #887's example: a dot before the title, styled through
/// its class, drawn on the baseline of the title, one unit 1em.
#[test]
fn a_template_draws_its_primitives() {
    let (shapes, runs, diagnostics) = template_shapes(
        "$accent: #1f5fa8;\n\
         render example { header: row(shape(circle((0, 0), 0.3), class: \"dot\") field(title)); }\n\
         example shape.dot { fill: $accent; }\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // Its fill, and its line in the default stroke.
    assert_eq!(shapes.len(), 2, "{shapes:#?}");
    let dot = &shapes[0];
    assert!(dot.fill.contains("r: 31, g: 95, b: 168"), "{dot:?}");
    // 0.6em across at the default 11pt.
    let ((x0, x1), (y0, y1)) = span(&dot.points);
    assert!((x1 - x0 - 6.6).abs() < 1e-6, "{}", x1 - x0);
    assert!((y1 - y0 - 6.6).abs() < 1e-6, "{}", y1 - y0);
    // Its lowest point, its line's included, on the baseline of the
    // title after it: the run that starts first after it on the page.
    let (_, baseline) = runs
        .iter()
        .copied()
        .filter(|&(x, y)| x >= x1 - 1e-6 && y > y0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("the title");
    // Its fill stops half its 0.6pt line above it.
    assert!(
        (baseline - y1 - 0.3).abs() < 1e-6,
        "{y1} {baseline} {runs:?}"
    );
}

/// Primitives next to each other are one drawing, and text between them
/// starts another; `unit:` sets a drawing's unit.
#[test]
fn a_template_draws_primitives_together() {
    let w = world(
        "render example { header: row(shape(rect((0, 0), (1, 1))) \
           path((0, 0), (1, 1), unit: 1em) field(title) arrow((0, 0), (2, 0), unit: 5pt)); }\n",
        EXAMPLE,
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let text = folio::text(&w, Target::Pdf, None).unwrap().unwrap();
    let drawings: Vec<_> = text
        .paragraphs
        .iter()
        .flat_map(|p| &p.objects)
        .filter_map(|o| o.drawing.as_deref())
        .collect();
    assert_eq!(drawings.len(), 2, "{drawings:#?}");
    assert_eq!(drawings[0].items.len(), 2);
    assert_eq!(drawings[0].unit.to_pt(), 11.0);
    assert_eq!(drawings[1].items.len(), 1);
    assert_eq!(drawings[1].unit.to_pt(), 5.0);
    assert!(drawings.iter().all(|d| d.decorative));
    // Both are laid out: the arrow, its line and its head, is 10pt long.
    let (shapes, _) = drawn(&w);
    assert_eq!(shapes.len(), 4, "{shapes:#?}");
    let arrow: Vec<(f64, f64)> = shapes[2..].iter().flat_map(|s| s.points.clone()).collect();
    let ((x0, x1), _) = span(&arrow);
    assert!((x1 - x0 - 10.0).abs() < 1e-6, "{}", x1 - x0);
}

/// A field between two primitives starts a new drawing, even when it is
/// not set.
#[test]
fn a_field_between_primitives_parts_them() {
    let w = world(
        "render example { header: row(shape(rect((0, 0), (1, 1))) field(subtitle) \
           shape(rect((0, 0), (1, 1))) field(title)); }\n",
        EXAMPLE,
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let text = folio::text(&w, Target::Pdf, None).unwrap().unwrap();
    let drawings = text
        .paragraphs
        .iter()
        .flat_map(|p| &p.objects)
        .filter(|o| o.drawing.is_some())
        .count();
    assert_eq!(drawings, 2);
}

/// A trailer shows text: its graphic primitives are left out, with a
/// warning.
#[test]
fn a_trailer_does_not_draw() {
    let w = world(
        "example { trailer: shape(circle((0, 0), 0.3)) \"!\"; }\n",
        EXAMPLE,
    );
    let messages: Vec<String> = diagnostics(&w)
        .into_iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        ["a trailer shows text, so its graphic primitives are left out"]
    );
}

/// A group's style reaches the primitives it holds, and `display: none`
/// leaves a primitive out.
#[test]
fn a_template_styles_groups_and_hides() {
    let (shapes, _, diagnostics) = template_shapes(
        "render example { header: row(group(shape(rect((0, 0), (1, 1))), \
           shape(circle((0, 0), 1), class: \"gone\"), class: \"keys\") field(title)); }\n\
         example group.keys { fill: #ff0000; }\n\
         example shape.gone { display: none; }\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // The square's fill and its line; no circle.
    assert_eq!(shapes.len(), 2, "{shapes:#?}");
    assert!(shapes[0].fill.contains("r: 255, g: 0, b: 0"), "{shapes:?}");
    assert_eq!(span(&shapes[0].points), span(&shapes[1].points));
}

/// A template's drawing decorates its element: the PDF stays PDF/UA-1,
/// the drawing an artifact, an axis's tick numbers included.
#[test]
fn a_template_drawing_keeps_pdf_ua() {
    let w = world(
        "render example { header: row(shape(circle((0, 0), 0.3)) field(title) \
           axis((0, 0), (4, 0), step: 1, unit: 0.5em)); }\n",
        EXAMPLE,
    );
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    fn artifacts(fragment: &Fragment, out: &mut (usize, usize)) {
        for (_, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                if group.artifact {
                    out.0 += 1;
                    out.1 += nested_runs(group);
                } else {
                    artifacts(group, out);
                }
            }
        }
    }
    let mut found = (0, 0);
    artifacts(&pages.pages[0].fragment, &mut found);
    // Both drawings, and the axis's five numbers in the second.
    assert_eq!(found, (2, 5));
    let compiled = folio::compile(&w, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let pdf = compiled.output.clone().expect("a PDF");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"));
    assert!(!text.contains("/S/Figure"));
}

/// A template's primitives are checked as content's are, at the call.
#[test]
fn template_primitives_are_checked() {
    let cases = [
        ("shape(frob((0, 0)))", "`frob` is not a geometry function"),
        ("shape(circle((0, 0)))", "missing argument: a radius"),
        ("shape()", "`shape` needs `geometry`"),
        (
            "path((0, 0), smooth: 3)",
            "expected a boolean, found an int",
        ),
        ("arrow((0, 0))", "an arrow needs two points or more, not 1"),
        (
            "shape(rect((0, 0), (1, 1)), label: 3)",
            "a label's text is text in quotes, a field",
        ),
        (
            "shape(rect((0, 0), (1, 1)), label: field(nosuch))",
            "`example` has no field `nosuch`",
        ),
        ("label((0, 0))", "`label` takes a point and its text"),
        (
            "shape(rect((0, 0), (1, 1)), unit: 0pt)",
            "a drawing's `unit` is a positive length",
        ),
        (
            "group(field(title))",
            "a `group` holds graphic primitives only",
        ),
        (
            "group(shape(rect((0, 0), (1, 1)), unit: 5pt))",
            "a primitive in a group is drawn in the group's unit",
        ),
        (
            "shape(rect((0, 0), (1, 1)), class: \"a\", class: \"b\")",
            "duplicate argument: class",
        ),
    ];
    for (call, expected) in cases {
        let w = world(
            &format!("render example {{ header: row({call} field(title)); }}\n"),
            EXAMPLE,
        );
        let errors: Vec<String> = diagnostics(&w)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.message.to_string())
            .collect();
        assert!(
            errors.iter().any(|e| e.starts_with(expected)),
            "{call}: {errors:?}"
        );
    }
}

/// A template draws labels (#960): a primitive's `label`, styled as its
/// part `label`, and a `label` primitive; their text is text in quotes or
/// a field's value, and the drawing, labels included, stays decoration
/// (D-960-1).
#[test]
fn template_labels() {
    let template = |extra: &str| {
        format!(
            "render example {{ header: row(shape(circle((0, 0), 0.3), label: \"1\") \
             field(title)); }}\n{extra}"
        )
    };
    // The dot's label is a run of its own, beside the dot.
    let (_, plain_runs, diagnostics) = template_shapes(&template(""));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (_, no_label_runs, _) = template_shapes(
        "render example { header: row(shape(circle((0, 0), 0.3)) field(title)); }\n",
    );
    assert_eq!(plain_runs.len(), no_label_runs.len() + 1);
    // Styled through `example shape label`: on the other side of the dot.
    let (_, right, _) = template_shapes(&template("example shape label { label-side: right; }"));
    let (_, left, _) = template_shapes(&template("example shape label { label-side: left; }"));
    // The label's run is the one that moves; it stands further left on
    // the left of the dot.
    let moved: Vec<(f64, f64)> = left
        .iter()
        .zip(&right)
        .filter(|(l, r)| l != r)
        .map(|(l, r)| (l.0, r.0))
        .collect();
    assert_eq!(moved.len(), 1, "{left:?} {right:?}");
    assert!(moved[0].0 < moved[0].1, "{moved:?}");
    // A label `display: none` hides draws nothing.
    let (_, hidden, _) = template_shapes(&template("example shape label { display: none; }"));
    assert_eq!(hidden.len(), no_label_runs.len());
    // A `label` primitive, whose text is a field's value. A drawing is
    // decoration, which no target reads, so a field shown only in a label
    // is warned of (D-960-1 = B) ..
    let only_label =
        "render example { header: row(label((0, 0), field(title)) text(\" falls\")); }\n";
    let (_, runs, diagnostics) = template_shapes(only_label);
    assert!(!runs.is_empty());
    let messages: Vec<String> = diagnostics.iter().map(|d| d.message.to_string()).collect();
    assert_eq!(
        messages,
        [
            "this label shows `title`, which is drawn but not read: a template's drawing is decoration"
        ]
    );
    assert_eq!(diagnostics[0].severity, Severity::Warning);
    // .. and is an error under `--strict-a11y`.
    let mut w = world(only_label, EXAMPLE);
    w.set_strict_a11y(true);
    let strict = self::diagnostics(&w);
    assert!(
        strict
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("drawn but not read")),
        "{strict:?}"
    );
    // A field the template shows as text too is read there: no warning.
    let (_, _, diagnostics) = template_shapes(
        "render example { header: row(label((0, 0), field(title)) field(title)); }\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // The label is drawn in the drawing, which is an artifact (D-960-1).
    let w = world(&template(""), EXAMPLE);
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    fn artifact_runs(fragment: &Fragment) -> usize {
        fragment
            .items
            .iter()
            .map(|(_, item)| match item {
                FragmentItem::Group(group) if group.artifact => nested_runs(group),
                FragmentItem::Group(group) => artifact_runs(group),
                _ => 0,
            })
            .sum()
    }
    assert_eq!(artifact_runs(&pages.pages[0].fragment), 1);
}

/// A template's backdrop (SPEC §5.3, #1134): primitives drawn in the
/// element's border box, behind its content, fitted to each slice.
#[test]
fn backdrops() {
    const FRAME: &str = "render example { backdrop: shape(rect((0%, 0%), (100%, 100%)), class: \"frame\") \
                         path((0%, 100% - 6pt), (30%, 100% - 6pt), class: \"tab\"); }\n\
                         example > backdrop shape.frame { stroke: 1pt #ff0000; }\n\
                         example { backdrop-break: clone; padding: 6pt; }\n";
    let w = world(FRAME, EXAMPLE);
    let found = diagnostics(&w);
    assert!(found.is_empty(), "{found:?}");
    let (shapes, runs) = drawn(&w);
    let frames: Vec<&Drawn> = shapes
        .iter()
        .filter(|s| s.stroke.contains("r: 255, g: 0, b: 0"))
        .collect();
    assert_eq!(frames.len(), 1, "{shapes:?}");
    // The frame spans the block's border box: as wide as the body, and as
    // tall as the padded text it holds, which stays text.
    let ((x0, x1), (y0, y1)) = span(&frames[0].points);
    assert!(x1 - x0 > 300.0, "{:?}", frames[0].points);
    let inside = runs
        .iter()
        .filter(|(x, y)| *x > x0 && *x < x1 && *y > y0 && *y < y1)
        .count();
    assert!(inside >= 1, "{runs:?} {:?}", frames[0].points);

    // A block broken across pages draws its backdrop on each slice.
    let long = format!(
        "#element example(title: content = none) {{\n  kind: block\n  body: blocks\n}}\n\n\
         #example[{}]\n",
        "A line of the callout that runs on. ".repeat(400)
    );
    let w = world(FRAME, &long);
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert!(pages.pages.len() >= 2);
    for page in &pages.pages[..2] {
        let mut shapes = Vec::new();
        let mut runs = Vec::new();
        walk(&page.fragment, Point::zero(), &mut shapes, &mut runs);
        assert!(
            shapes
                .iter()
                .any(|s| s.stroke.contains("r: 255, g: 0, b: 0")),
            "{shapes:?}"
        );
    }

    // With `slice`, the initial value, no warning: the backdrop is fitted
    // to the slices stacked and cut at the breaks (#1212). The tab on the
    // box's top edge stands on the first page only, and the frame is open
    // where the page breaks: its cut outline paints nothing above the
    // break on the second page, and its sides run to the break on the
    // first.
    let sliced = FRAME.replace("backdrop-break: clone; ", "")
        + "example > backdrop path.tab { stroke: 2pt #00ff00; }\n";
    let w = world(&sliced, EXAMPLE);
    let messages: Vec<String> = diagnostics(&w)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        !messages.iter().any(|m| m.contains("not implemented")),
        "{messages:?}"
    );
    let w = world(&sliced, &long);
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert!(pages.pages.len() >= 3);
    let red = |s: &Drawn| {
        s.stroke.contains("r: 255, g: 0, b: 0") || s.fill.contains("r: 255, g: 0, b: 0")
    };
    let green = |s: &Drawn| {
        s.stroke.contains("r: 0, g: 255, b: 0") || s.fill.contains("r: 0, g: 255, b: 0")
    };
    let mut tops = Vec::new();
    for (i, page) in pages.pages.iter().enumerate().take(3) {
        let mut shapes = Vec::new();
        let mut runs = Vec::new();
        walk(&page.fragment, Point::zero(), &mut shapes, &mut runs);
        let frame: Vec<&Drawn> = shapes.iter().filter(|s| red(s)).collect();
        assert!(!frame.is_empty(), "page {i}: {shapes:?}");
        // The tab only where the block starts.
        assert_eq!(shapes.iter().any(&green), i == 0, "page {i}: {shapes:?}");
        let top = frame
            .iter()
            .flat_map(|s| s.points.iter().map(|p| p.1))
            .fold(f64::INFINITY, f64::min);
        tops.push(top);
    }
    // On a page the block continues on, nothing of the frame stands above
    // the top of the body, where the slice starts: it is cut there.
    let body_top = pages.pages[1].master.body.origin.y.to_pt();
    assert!((tops[1] - body_top).abs() < 0.01, "{tops:?} {body_top}");
    // The same backdrop drawn whole on each slice (`clone`) keeps its frame
    // closed on every page, as before.
    let w = world(FRAME, &long);
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    let mut shapes = Vec::new();
    walk(
        &pages.pages[1].fragment,
        Point::zero(),
        &mut shapes,
        &mut Vec::new(),
    );
    assert!(
        shapes
            .iter()
            .any(|s| s.stroke.contains("r: 255, g: 0, b: 0")),
        "{shapes:?}"
    );

    // Word draws it as a group of shapes behind the element's text, its
    // picture the fallback (#1144).
    let w = world(FRAME, EXAMPLE);
    let docx = folio::compile(&w, Target::Docx, None).unwrap();
    assert!(
        docx.diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "{:?}",
        docx.diagnostics
    );
    let bytes = docx.output.expect("a DOCX file");
    let document = zip_part(&bytes, "word/document.xml");
    assert!(document.contains("<wpg:wgp>"), "{document}");
    assert!(document.contains(r#"behindDoc="1""#), "{document}");
    assert!(
        document.contains(r#"name="example backdrop""#),
        "{document}"
    );
    assert!(document.contains(r#"name="shape.frame""#), "{document}");

    // A leading minus negates a relative length, and a primitive reaching
    // too far around its box is left out with a warning, the others kept.
    let far = "render example { backdrop: shape(rect((0%, -(0% - 2pt)), (100%, 100%)), class: \"frame\") \
               path((0%, 0%), (10000%, 0%)); }\n\
               example { backdrop-break: clone; }\n";
    let w = world(far, EXAMPLE);
    let messages: Vec<String> = diagnostics(&w)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("this backdrop primitive reaches far outside its box")),
        "{messages:?}"
    );
    assert!(
        diagnostics(&w)
            .iter()
            .all(|d| d.severity != Severity::Error),
        "{messages:?}"
    );
    let (shapes, _) = drawn(&w);
    let wide = shapes
        .iter()
        .filter(|s| span(&s.points).0.1 > 2000.0)
        .count();
    let frames = shapes.iter().filter(|s| s.points.len() >= 4).count();
    assert!(wide == 0 && frames >= 1, "{shapes:?}");

    // In a table's cell Word anchors no drawing: the backdrop is left out,
    // with a warning once per build.
    let in_cell = format!(
        "{EXAMPLE}\n#grid(column-tracks: (1fr, 1fr))[\n  #cell[#example(title: [Cup])[A cup.]]\n  #cell[Beside it.]\n]\n"
    );
    let w = world(FRAME, &in_cell);
    let docx = folio::compile(&w, Target::Docx, None).unwrap();
    let warned = docx
        .diagnostics
        .iter()
        .filter(|d| d.message.starts_with("Word anchors no drawing in a float"))
        .count();
    assert_eq!(warned, 1, "{:?}", docx.diagnostics);
    let document = zip_part(&docx.output.expect("a DOCX file"), "word/document.xml");
    // The backdrop of the element in the flow only.
    assert_eq!(document.matches("<wpg:wgp>").count(), 1, "{document}");

    // A backdrop draws primitives only, at points of its box.
    for (part, expected) in [
        ("\"x\"", "a backdrop holds graphic primitives only"),
        ("field(title)", "a backdrop does not draw `field`"),
        ("label((0%, 0%), \"x\")", "a backdrop does not draw `label`"),
        (
            "shape(rect((0, 0), (1, 1)))",
            "a backdrop's coordinate is a ratio of its box",
        ),
        ("path((0%, 0%))", "`path` needs two points or more"),
        (
            "arrow((0%, 0%), (1%, 1%), label: \"x\")",
            "a backdrop takes no `label`",
        ),
        (
            "shape(circle((50%, 50%), 10%, fill: red))",
            "a backdrop's `circle` takes only points and radii",
        ),
        (
            "shape(polygon((0%, 0%), (1%, 1%), (..(2%, 2%))))",
            "a backdrop's point is two coordinates",
        ),
    ] {
        let w = world(
            &format!("render example {{ backdrop: {part}; }}\n"),
            EXAMPLE,
        );
        let errors: Vec<String> = diagnostics(&w)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.message.to_string())
            .collect();
        assert!(
            errors.iter().any(|e| e.starts_with(expected)),
            "{part}: {errors:?}"
        );
    }
}

/// A later slice of a decorated block broken across pages reaches up, in
/// Word, over the lines of a paragraph that goes on from the page before,
/// so that every line Folio frames is framed (#1241); and the export
/// report says the frame follows Folio's pages (D-1241-1).
#[test]
fn a_continued_slice_frames_the_lines_carried_over() {
    const FRAME: &str = "render example { backdrop: shape(rect((0%, 0%), (100%, 100%)), class: \"frame\"); }\n\
                         example > backdrop shape.frame { stroke: 1pt #ff0000; }\n\
                         example { padding: 6pt; backdrop-break: clone; }\n";
    // Paragraphs of 4 to 12 sentences, so that pages do not break
    // between them alone.
    let sentence = "A step of the reasoning that runs on for several lines of the callout. ";
    let paragraphs: String = (0..30)
        .map(|i| format!("  {}\n\n", sentence.repeat(4 + (i * 7) % 9)))
        .collect();
    let text = format!(
        "#element example(title: content = none) {{\n  kind: block\n  body: blocks\n}}\n\n\
         #example[\n{paragraphs}]\n"
    );
    let w = world(FRAME, &text);
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    // The pages Folio starts inside a paragraph, which the test needs.
    let continued: Vec<usize> = pages
        .pages
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, p)| p.lines.first().is_some_and(|l| l.line > 0))
        .map(|(i, _)| i)
        .collect();
    assert!(
        !continued.is_empty(),
        "no page starts inside a paragraph: {:?}",
        pages
            .pages
            .iter()
            .map(|p| p.lines.iter().take(2).copied().collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );
    let docx = folio::compile(&w, Target::Docx, None).unwrap();
    let document = zip_part(&docx.output.expect("a DOCX file"), "word/document.xml");
    // Each slice's group, in order: what it is placed from down the page,
    // and how far.
    let mut offsets = Vec::new();
    for anchor in document.split("<wp:anchor ").skip(1) {
        let anchor = &anchor[..anchor.find("</wp:anchor>").unwrap()];
        if !anchor.contains(r#"name="example backdrop""#) {
            continue;
        }
        let (_, vertical) = anchor
            .split_once(r#"<wp:positionV relativeFrom=""#)
            .unwrap();
        let (from, rest) = vertical.split_once(r#""><wp:posOffset>"#).unwrap();
        let (offset, _) = rest.split_once("</wp:posOffset>").unwrap();
        offsets.push((from.to_owned(), offset.parse::<i64>().unwrap()));
    }
    // Each group is in `mc:AlternateContent`, anchored again in its
    // fallback.
    let offsets: Vec<(String, i64)> = offsets.into_iter().step_by(2).collect();
    assert_eq!(
        offsets.len(),
        pages.pages.len(),
        "{offsets:?} {:?}",
        docx.diagnostics
            .iter()
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
    );
    // The first slice up by the padding from its text, which stands 5.5pt of
    // space below where Word measures from (#1730); the others from
    // the top of their page's body, which the lines carried over start at,
    // wherever Word breaks them (#1727).
    assert_eq!(offsets[0], ("paragraph".to_owned(), -12_700 / 2));
    for (k, offset) in offsets.iter().enumerate().skip(1) {
        assert_eq!(*offset, ("margin".to_owned(), 0), "slice {k}: {offsets:?}");
    }
    let report = folio::export_report(
        &w,
        [folio::BuildKey {
            variant: None,
            version: None,
            target: Target::Docx,
        }],
    )
    .unwrap();
    let placed: Vec<(String, u32)> = report[0]
        .items
        .iter()
        .filter_map(|i| match &i.item {
            folio::ReportItem::FromPages { element, count, .. } => Some((element.clone(), *count)),
            _ => None,
        })
        .collect();
    assert_eq!(placed, [("example".to_owned(), 1)], "{:?}", report[0].items);
}

/// Block decorations in Office (#1228): in Word, an element's background
/// at the back of its backdrop's group rather than shading, and a
/// backdrop of rectangles along the box's edges as borders; in
/// PowerPoint, a backdrop left out of a table's cell with a warning.
#[test]
fn backdrops_in_office() {
    let docx = |style: &str, text: &str| {
        let w = world(style, text);
        let built = folio::compile(&w, Target::Docx, None).unwrap();
        let messages: Vec<String> = built
            .diagnostics
            .iter()
            .map(|d| d.message.to_string())
            .collect();
        let bytes = built.output.expect("a DOCX file");
        (
            zip_part(&bytes, "word/document.xml"),
            zip_part(&bytes, "word/styles.xml"),
            messages,
        )
    };
    const FRAME: &str = "render example { backdrop: shape(rect((0%, 0%), (100%, 100%)), class: \"frame\"); }\n\
                         example > backdrop shape.frame { stroke: 1pt #ff0000; }\n\
                         example { padding: 6pt; background: #00ff00; }\n";
    // The background is a shape at the back of the group, not shading,
    // which Word would draw over the group.
    let (document, styles, _) = docx(FRAME, EXAMPLE);
    let background = document.find(r#"name="example background""#);
    let frame = document.find(r#"name="shape.frame""#);
    assert!(background.is_some() && background < frame, "{document}");
    assert!(!styles.contains(r#"w:fill="00FF00""#), "{styles}");
    assert!(!document.contains(r#"w:fill="00FF00""#), "{document}");
    // Where Word anchors no backdrop, the background stays shading.
    let in_cell = format!(
        "{EXAMPLE}\n#grid(column-tracks: (1fr, 1fr))[\n  #cell[#example(title: [Cup])[A cup.]]\n  #cell[Beside it.]\n]\n"
    );
    let (document, styles, _) = docx(FRAME, &in_cell);
    assert_eq!(
        document.matches(r#"name="example background""#).count(),
        1,
        "{document}"
    );
    assert!(
        styles.contains(r#"w:fill="00FF00""#) || document.contains(r#"w:fill="00FF00""#),
        "{styles}"
    );

    // A bar along the box's left edge is the paragraphs' left border, as
    // far from the text as the bar's inner side; no group is written.
    const BAR: &str = "render example { backdrop: shape(rect((0%, 0%), (0% + 2pt, 100%)), class: \"bar\"); }\n\
                       example > backdrop shape.bar { stroke: none; fill: #0000ff; }\n\
                       example { padding: 6pt; }\n";
    let (document, styles, _) = docx(BAR, EXAMPLE);
    assert!(!document.contains("<wpg:wgp>"), "{document}");
    assert!(
        styles.contains(r#"<w:left w:val="single" w:sz="16" w:space="4" w:color="0000FF"/>"#),
        "{styles}"
    );
    // One that stops short of the corners, or has a line, is shapes.
    for bar in [
        BAR.replace("(0% + 2pt, 100%)", "(0% + 2pt, 90%)"),
        BAR.replace("stroke: none", "stroke: 1pt #000000"),
        BAR.replace(
            "example { padding: 6pt; }",
            "example { padding: 6pt; border: 1pt solid #000000; }",
        ),
    ] {
        let (document, _, _) = docx(&bar, EXAMPLE);
        assert!(document.contains("<wpg:wgp>"), "{bar}\n{document}");
    }
    // So is one around a block that fills its own box, which Word frames
    // by its own frame alone.
    let nested = EXAMPLE.replace("[A ball falls.]", "[A ball falls.\n\n- It speeds up.\n]");
    let (document, _, _) = docx(&format!("{BAR}list {{ background: #eeeeee; }}\n"), &nested);
    assert!(document.contains("<wpg:wgp>"), "{document}");

    // PowerPoint holds a table cell's text in the cell, where no backdrop
    // goes: such a grid is shapes (#1639), and as a table, where asked, it
    // leaves the backdrop out with a warning once per build.
    let warned = |style: &str| {
        let w = world(style, &in_cell);
        let pptx = folio::compile(&w, Target::Pptx, None).unwrap();
        let slide = zip_part(&pptx.output.expect("a PPTX file"), "ppt/slides/slide1.xml");
        let left_out = pptx.diagnostics.iter().filter(|d| {
            d.message
                .starts_with("PowerPoint holds this element's text")
        });
        (left_out.count(), slide.matches("example backdrop").count())
    };
    // The example outside the grid keeps its own in both, once: the
    // document's title no longer names the whole document (#1687).
    assert_eq!(warned(FRAME), (0, 2));
    let table = format!("{FRAME}grid {{ pptx-grid: table; }}\n");
    assert_eq!(warned(&table), (1, 1));
}

/// The text of a part of a zip package.
fn zip_part(bytes: &[u8], name: &str) -> String {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name(name).unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    text
}

/// `export-as: native` (SPEC §5.3, §9.4): a template's inline drawing is a
/// group of shapes in Word, its element's text staying text, where without
/// it the element is a picture.
#[test]
fn a_template_drawing_with_native_export_is_shapes() {
    let template = "render example { header: row(shape(circle((0, 0), 0.3), class: \"dot\") \
                    field(title)); body: slot(); }\n";
    let document = |style: &str| {
        let w = world(style, EXAMPLE);
        let docx = folio::compile(&w, Target::Docx, None).unwrap();
        assert!(
            docx.diagnostics
                .iter()
                .all(|d| d.severity != Severity::Error),
            "{:?}",
            docx.diagnostics
        );
        zip_part(&docx.output.expect("a DOCX file"), "word/document.xml")
    };
    let picture = document(template);
    assert!(!picture.contains("<wpg:wgp>"), "{picture}");
    // Its text is in the picture, as its description.
    assert!(!picture.contains(">A ball falls.<"), "{picture}");
    let native = document(&format!("{template}example {{ export-as: native; }}\n"));
    assert!(native.contains("<wpg:wgp>"), "{native}");
    assert!(native.contains(r#"name="shape""#), "{native}");
    assert!(native.contains(">A ball falls.<"), "{native}");
}

/// A label in the middle of its shape is the shape's own text in Word and
/// PowerPoint, centred in it, so a disc's number is edited inside the disc
/// (#1644); a label beside its shape stays a text box of its own.
#[test]
fn a_label_in_the_middle_of_its_shape_is_its_text() {
    let template = "render example { header: row(shape(circle((0, 0), 0.75), class: \"disc\", \
                    label: \"3\") field(title)); body: slot(); }\n\
                    example { export-as: native; }\n";
    let document = |style: &str| {
        let w = world(&format!("{template}{style}"), EXAMPLE);
        let docx = folio::compile(&w, Target::Docx, None).unwrap();
        assert!(
            docx.diagnostics
                .iter()
                .all(|d| d.severity != Severity::Error),
            "{:?}",
            docx.diagnostics
        );
        zip_part(&docx.output.expect("a DOCX file"), "word/document.xml")
    };
    let inside = document("example shape label { label-side: center; font-size: 7pt; }\n");
    // One shape, the disc, holding its number centred; no text box.
    assert!(!inside.contains(r#"txBox="1""#), "{inside}");
    assert!(inside.contains(r#"prst="ellipse""#), "{inside}");
    assert!(inside.contains(r#"anchor="ctr""#), "{inside}");
    assert!(inside.contains(r#"<w:jc w:val="center"/>"#), "{inside}");
    let beside = document("example shape label { label-side: right; }\n");
    assert!(beside.contains(r#"txBox="1""#), "{beside}");
    assert!(!beside.contains(r#"anchor="ctr""#), "{beside}");
}

#[test]
fn an_axis_styles_its_ticks_as_its_parts() {
    let text = "#draw(unit: 1cm)[\n  #axis((0, 0), (4, 0), ticks: (0, 2, 4), minor: (1, 3))\n]\n";
    // The line and its ticks; minor ticks are hidden by default.
    let plain = world("", text);
    assert!(diagnostics(&plain).is_empty(), "{:?}", diagnostics(&plain));
    let (shapes, runs) = drawn(&plain);
    assert_eq!(shapes.len(), 2, "{shapes:?}");
    assert_eq!(runs.len(), 3, "the three numbers");
    // Shown, minor ticks are a mark of their own, shorter than the ticks.
    let minor = world("axis > minor-tick { display: block; }", text);
    let (shapes, runs) = drawn(&minor);
    assert_eq!(shapes.len(), 3, "{shapes:?}");
    assert_eq!(runs.len(), 3, "minor ticks have no numbers");
    let reach = |d: &Drawn| {
        let (lo, hi) = d.points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (lo.min(p.1), hi.max(p.1))
        });
        hi - lo
    };
    assert!(reach(&shapes[2]) < reach(&shapes[1]), "{shapes:?}");
    // The ticks take their part's style; the axis keeps its own.
    let red = world("axis > tick { stroke-color: #ff0000; }", text);
    let (shapes, _) = drawn(&red);
    assert!(!shapes[0].stroke.contains("255, g: 0, b: 0"), "{shapes:?}");
    assert!(
        shapes[1].stroke.contains("r: 255, g: 0, b: 0"),
        "{shapes:?}"
    );
    // Ticks a rule hides draw no marks; their numbers stay.
    let none = world("axis > tick { display: none; }", text);
    let (shapes, runs) = drawn(&none);
    assert_eq!(shapes.len(), 1, "{shapes:?}");
    assert_eq!(runs.len(), 3);
}

#[test]
fn tick_length_sets_how_far_ticks_reach() {
    let text = "#draw(unit: 1cm)[\n  #axis((0, 0), (4, 0), ticks: (0, 2, 4), minor: (1, 3))\n]\n";
    let reach = |d: &Drawn| {
        let (lo, hi) = d.points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (lo.min(p.1), hi.max(p.1))
        });
        hi - lo
    };
    // By default a tick reaches 2pt each side and a minor tick 1pt.
    let plain = world("axis > minor-tick { display: block; }", text);
    let (shapes, _) = drawn(&plain);
    assert!((reach(&shapes[1]) - 4.0).abs() < 0.01, "{shapes:?}");
    assert!((reach(&shapes[2]) - 2.0).abs() < 0.01, "{shapes:?}");
    // On the part `tick` it lengthens the ticks and leaves the minor ones.
    let long = world(
        "axis > minor-tick { display: block; } axis > tick { tick-length: 3pt; }",
        text,
    );
    assert!(diagnostics(&long).is_empty(), "{:?}", diagnostics(&long));
    let (shapes, _) = drawn(&long);
    assert!((reach(&shapes[1]) - 6.0).abs() < 0.01, "{shapes:?}");
    assert!((reach(&shapes[2]) - 2.0).abs() < 0.01, "{shapes:?}");
    // On the axis it reaches the ticks, which inherit it.
    let axis = world("axis { tick-length: 4pt; }", text);
    let (shapes, _) = drawn(&axis);
    assert!((reach(&shapes[1]) - 8.0).abs() < 0.01, "{shapes:?}");
}

#[test]
fn an_axis_ticks_follow_scoped_rules_variants_and_their_length() {
    let axis = "#axis((0, 0), (4, 0), ticks: (0, 2, 4), minor: (1, 3))";
    // A scoped rule in content reaches an axis's ticks, as a stylesheet's
    // does.
    let scoped = world(
        "",
        &format!(
            "#rule axis > tick {{ stroke-color: #ff0000; }}\n#draw(unit: 1cm)[\n  {axis}\n]\n"
        ),
    );
    let (shapes, _) = drawn(&scoped);
    assert!(
        shapes[1].stroke.contains("r: 255, g: 0, b: 0"),
        "{shapes:?}"
    );
    // Ticks shown as `hidden` draw no marks, as with `display: none`.
    let text = format!("#draw(unit: 1cm)[\n  {axis}\n]\n");
    let hidden = world("axis > tick { display: hidden; }", &text);
    let (shapes, runs) = drawn(&hidden);
    assert_eq!(shapes.len(), 1, "{shapes:?}");
    assert_eq!(runs.len(), 3);
    // A hidden tick's number still stands its length from the axis.
    let near = world("axis > tick { display: none; }", &text);
    let far = world("axis > tick { display: none; tick-length: 6pt; }", &text);
    let (_, near) = drawn(&near);
    let (_, far) = drawn(&far);
    assert!(
        (far[0].1 - near[0].1 - 4.0).abs() < 0.01,
        "{near:?} {far:?}"
    );
}

#[test]
fn an_axis_with_too_many_minor_ticks_warns() {
    let minor: Vec<String> = (0..1050)
        .map(|i| format!("{}", f64::from(i) / 500.0))
        .collect();
    let text = format!(
        "#draw(unit: 1cm)[\n  #axis((0, 0), (4, 0), ticks: (0, 4), minor: ({}))\n]\n",
        minor.join(", ")
    );
    let world = world("", &text);
    let diagnostics = diagnostics(&world);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("more than 1000 ticks")),
        "{diagnostics:?}"
    );
}

/// A native drawing in a figure is shapes in Word where the figure stays
/// in the flow; in one layout places out of it, a text box, it is a
/// picture, and the export report says why (#1242).
#[test]
fn a_native_drawing_in_a_figure_is_shapes_unless_in_a_text_box() {
    let text = "Before.\n\n#figure(caption: [A force.])[\n  \
                #draw(unit: 1cm)[#arrow((0, 0), (2, 0))]\n]\n\nAfter.\n";
    let document = |style: &str| {
        let w = world(&format!("draw {{ export-as: native; }}\n{style}"), text);
        let docx = folio::compile(&w, Target::Docx, None).unwrap();
        let report = folio::export_report(
            &w,
            [folio::BuildKey {
                variant: None,
                version: None,
                target: Target::Docx,
            }],
        )
        .unwrap();
        (
            zip_part(&docx.output.expect("a DOCX file"), "word/document.xml"),
            report[0]
                .items
                .iter()
                .filter_map(|i| match &i.item {
                    folio::ReportItem::Picture { reason, .. } => Some(reason.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
        )
    };
    let (flow, pictures) = document("figure { placement: here; }");
    assert!(flow.contains("<wpg:wgp>"), "{flow}");
    assert!(pictures.is_empty(), "{pictures:?}");
    // A float layout sets where it is written stays in the flow too.
    let (auto, pictures) = document("");
    assert!(auto.contains("<wpg:wgp>"), "{auto}");
    assert!(pictures.is_empty(), "{pictures:?}");
    let (boxed, pictures) = document("figure { placement: top; }");
    assert!(!boxed.contains("<wpg:wgp>"), "{boxed}");
    assert!(
        pictures.iter().any(|r| r.contains("text box")),
        "{pictures:?}"
    );
}

/// A native drawing in a note's text box is its picture, reported; in a
/// Word footnote, shapes (#1242).
#[test]
fn a_native_drawing_in_a_note_s_text_box_is_a_picture() {
    let document = |style: &str, text: &str| {
        let w = world(&format!("draw {{ export-as: native; }}\n{style}"), text);
        let docx = folio::compile(&w, Target::Docx, None).unwrap();
        let report = folio::export_report(
            &w,
            [folio::BuildKey {
                variant: None,
                version: None,
                target: Target::Docx,
            }],
        )
        .unwrap();
        let bytes = docx.output.expect("a DOCX file");
        (
            {
                // The footnotes' part, where the document has one.
                let has_notes = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec()))
                    .unwrap()
                    .by_name("word/footnotes.xml")
                    .is_ok();
                let mut text = zip_part(&bytes, "word/document.xml");
                if has_notes {
                    text += &zip_part(&bytes, "word/footnotes.xml");
                }
                text
            },
            report[0]
                .items
                .iter()
                .any(|i| matches!(&i.item, folio::ReportItem::Picture { reason, .. } if reason.contains("text box"))),
        )
    };
    let text = "Text.#footnote[A force: #draw(unit: 1cm)[#arrow((0, 0), (1, 0))]]\n";
    let (footnote, reported) = document("", text);
    assert!(footnote.contains("<wpg:wgp>"), "{footnote}");
    assert!(!reported);
    let boxed = "footnote { docx-note: text-box; }";
    let (in_box, reported) = document(boxed, text);
    assert!(!in_box.contains("<wpg:wgp>"), "{in_box}");
    assert!(reported);
    // A note that holds a table stays in the body, its drawing shapes.
    let text = "Text.#footnote[A force: #draw(unit: 1cm)[#arrow((0, 0), (1, 0))]\n\n\
                #grid(column-tracks: (auto, 1fr))[\n#cell[A] #cell[B]\n]]\n";
    let (kept, reported) = document(boxed, text);
    assert!(kept.contains("<wpg:wgp>"), "{kept}");
    assert!(!reported);
}

/// A drawing with a rising line and a legend of two entries.
const LEGEND: &str = "#draw(unit: 1cm)[
  #path((0, 0), (4, 3))
  #group(legend: true)[
    #group[#path((0, 0), (1, 0)) #label((0, 0))[Measured]]
    #group[#shape(rect((0, 0), (1, 1))) #label((0, 0))[Model]]
  ]
]
";

#[test]
fn a_legend_stands_in_the_freest_corner() {
    let plain = world("", LEGEND);
    assert!(diagnostics(&plain).is_empty(), "{:?}", diagnostics(&plain));
    let (shapes, runs) = drawn(&plain);
    // The line, the legend's frame, its two samples (a swatch drawn as a
    // fill-less outline).
    assert_eq!(runs.len(), 2, "{runs:?}");
    // The line rises to the top right, so the legend stands at the top
    // left: its texts above the drawing's middle and left of it.
    let line = &shapes[0];
    let (lx0, lx1) = line
        .points
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    let (ly0, ly1) = line
        .points
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
    let (mx, my) = ((lx0 + lx1) / 2.0, (ly0 + ly1) / 2.0);
    for (x, y) in &runs {
        assert!(*x < mx && *y < my, "{runs:?} {mx} {my}");
    }
    // The two texts stand one above the other.
    assert!((runs[0].0 - runs[1].0).abs() < 0.01, "{runs:?}");
    assert!(runs[1].1 > runs[0].1, "{runs:?}");
    // `legend-position` names a corner: bottom right.
    let named = world("group { legend-position: bottom-right; }", LEGEND);
    let (_, runs) = drawn(&named);
    for (x, y) in &runs {
        assert!(*x > mx && *y > my, "{runs:?} {mx} {my}");
    }
}

#[test]
fn a_legend_texts_take_their_styled_font_size() {
    let small = world("", LEGEND);
    let large = world("group label { font-size: 20pt; }", LEGEND);
    let (_, small) = drawn(&small);
    let (_, large) = drawn(&large);
    let gap = |r: &[(f64, f64)]| r[1].1 - r[0].1;
    assert!(gap(&large) > gap(&small) + 5.0, "{small:?} {large:?}");
}

#[test]
fn a_label_prefers_its_own_side_unless_a_rule_names_one() {
    let text = |side: &str| {
        format!("#draw(unit: 1cm)[\n  #path((0, 0), (4, 0))\n  #label((2, 2){side})[Mid]\n]\n")
    };
    // The label's baseline, from the line's.
    let y = |world: &World| {
        let (shapes, runs) = drawn(world);
        runs[0].1 - shapes[0].points[0].1
    };
    // Centred on its point by default; below it with `label-side: "below"`.
    let centred = y(&world("", &text("")));
    let below = world("", &text(", label-side: \"below\""));
    assert!(diagnostics(&below).is_empty(), "{:?}", diagnostics(&below));
    assert!(y(&below) > centred + 3.0, "{} {centred}", y(&below));
    // A rule's `label-side` wins over the field.
    let above = y(&world(
        "label { label-side: above; }",
        &text(", label-side: \"below\""),
    ));
    assert!(above < centred - 3.0, "{above} {centred}");
}

#[test]
fn legend_samples_follow_their_primitive_kind() {
    let text = "#draw(unit: 1cm)[
  #path((0, 0), (4, 0))
  #group(legend: true)[
    #group[#path((0, 0), (1, 1), class: \"dots\") #label((0, 0))[Data]]
    #group[#shape(rect((0, 0), (1, 1))) #label((0, 0))[Bar]]
  ]
]
";
    // Points with no line: the sample is their symbol alone; a rule's
    // symbol reaches the shape too, whose swatch draws none.
    let world = world(
        "group { stroke: none; symbol: circle; } path.dots { stroke: none; }",
        text,
    );
    assert!(diagnostics(&world).is_empty(), "{:?}", diagnostics(&world));
    let (shapes, runs) = drawn(&world);
    assert_eq!(runs.len(), 2);
    // The line, the dots' symbol and the bar's swatch (its line drawn by
    // the `stroke: none` group as none, so only a fill-less outline is
    // absent): the line and one symbol at least.
    let symbols = shapes.iter().filter(|s| s.fill != "None").count();
    assert_eq!(symbols, 1, "{shapes:?}");
}

#[test]
fn two_legends_take_corners_of_their_own() {
    let text = "#draw(unit: 1cm)[
  #path((0, 0), (4, 0))
  #path((0, 3), (4, 3))
  #group(legend: true)[#group[#path((0, 0), (1, 0)) #label((0, 0))[One]]]
  #group(legend: true)[#group[#path((0, 0), (1, 0)) #label((0, 0))[Two]]]
]
";
    let world = world("", text);
    let (_, runs) = drawn(&world);
    assert_eq!(runs.len(), 2);
    let apart = (runs[0].0 - runs[1].0).abs() > 10.0 || (runs[0].1 - runs[1].1).abs() > 10.0;
    assert!(apart, "{runs:?}");
}

/// The glyph runs a box holds, in the boxes it holds too, as a drawing's
/// label holds its text in a box of its own (#1276).
fn nested_runs(fragment: &Fragment) -> usize {
    fragment
        .items
        .iter()
        .map(|(_, item)| match item {
            FragmentItem::Text(_) => 1,
            FragmentItem::Group(group) => nested_runs(group),
            _ => 0,
        })
        .sum()
}

#[test]
fn a_drawing_s_width_may_be_a_part_of_its_line() {
    // D-1141-1 = A: a drawing's `width` is a length, a ratio or a number
    // of line widths, as an image's is, its geometry scaled to it and its
    // height keeping its shape. The body is 160mm wide.
    let page = "page { page-size: 210mm 297mm; margin-inner: 25mm; margin-outer: 25mm; }\n";
    let text = "#draw(unit: 1cm)[#shape(rect((0, 0), (4, 2)))]\n";
    let span = |style: &str| {
        let w = world(&format!("{page}{style}"), text);
        assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
        let (shapes, _) = drawn(&w);
        let points = &shapes[0].points;
        let (x0, x1) = points
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
        let (y0, y1) = points
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        (x1 - x0, y1 - y0)
    };
    let body = 160.0 * 72.0 / 25.4;
    for (style, part) in [
        ("draw { width: 100%; }", 1.0),
        ("draw { width: 1/2; }", 0.5),
        ("draw { width: 0.25; }", 0.25),
    ] {
        let (w, h) = span(style);
        // The rectangle spans the drawing, its stroke aside.
        assert!(
            (w - body * part).abs() < 1.5,
            "{style}: {w} {}",
            body * part
        );
        assert!((h - w / 2.0).abs() < 1.5, "{style}: {w} {h}");
    }
}

#[test]
fn a_plot_s_width_may_be_its_line_and_office_gets_the_same_size() {
    // D-1141-1 = A: `plot { width: 100%; }`, as SPEC §13.3 writes it,
    // fills the line, its labels included, with no warning; a Word file
    // gets the drawing at the size the PDF has.
    let page = "page { page-size: 210mm 297mm; margin-inner: 25mm; margin-outer: 25mm; }\n";
    let text = "#plot(x: (0, 4, \"t\", \"s\"), y: (0, 8, \"v\", \"m s^-1\"))[\n  \
                #series(fn: t => 2 * t, domain: (0, 4))\n]\n";
    let w = world(&format!("{page}plot {{ width: 100%; }}\n"), text);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let body = 160.0 * 72.0 / 25.4;
    let shapes = drawn(&w).0;
    let (x0, x1) = shapes
        .iter()
        .flat_map(|s| s.points.iter())
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    assert!(x1 - x0 <= body + 0.5, "{} {body}", x1 - x0);
    assert!(x1 - x0 > body * 0.8, "{} {body}", x1 - x0);
    // In Word, a picture of the drawing's box: as wide as the line.
    let built = folio::compile(&w, Target::Docx, None).unwrap();
    let document = zip_part(&built.output.expect("a DOCX file"), "word/document.xml");
    let cx: i64 = document
        .split(r#"<wp:extent cx=""#)
        .nth(1)
        .and_then(|r| r.split('"').next())
        .expect(&document)
        .parse()
        .unwrap();
    let emu = body * 12_700.0;
    assert!((cx as f64 - emu).abs() < 12_700.0, "{cx} {emu}");
}

#[test]
fn a_drawing_its_labels_keep_wider_than_its_part_warns() {
    // D-1141-1: a part of the line too small for a drawing's labels keeps
    // some geometry, and says so.
    let text =
        "#draw(unit: 1cm)[#path((0, 0), (4, 0), label: [A label far wider than its part])]\n";
    let w = world("draw { width: 0.02; }", text);
    let messages: Vec<String> = diagnostics(&w)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("wider than the part of its line")),
        "{messages:?}"
    );
    let (shapes, _) = drawn(&w);
    let (x0, x1) = shapes[0]
        .points
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    assert!(x1 - x0 > 0.5, "{shapes:?}");
}

/// How far a shape's points reach across and up.
fn reaches(d: &Drawn) -> (f64, f64) {
    let ((x0, x1), (y0, y1)) = span(&d.points);
    (x1 - x0, y1 - y0)
}

/// Three levels of graph paper, each with a line of its own.
const LEVELS: &str = "grid-levels: 2mm 0.3pt #c4c4c4, 10mm 0.5pt #a4a4a4, 20mm 0.8pt #808080;";

#[test]
fn graph_paper_draws_its_levels_at_their_printed_size() {
    let mm = 72.0 / 25.4;
    // Whatever scales the drawing, its squares keep their size.
    let text = "#draw(unit: 1cm)[\n  #grid-paper((0, 0), (5, 3))\n]\n";
    for (style, w, h) in [("", 50.0, 30.0), ("width: 100mm;", 100.0, 60.0)] {
        let world = world(&format!("draw {{ {LEVELS} {style} }}"), text);
        assert!(diagnostics(&world).is_empty(), "{:?}", diagnostics(&world));
        let (shapes, _) = drawn(&world);
        // A path per level, the coarsest last.
        assert_eq!(shapes.len(), 3, "{shapes:?}");
        let widths: Vec<bool> = [("0.3", 0), ("0.5", 1), ("0.8", 2)]
            .iter()
            .map(|(pt, i)| shapes[*i].stroke.contains(&format!("thickness: {pt}pt")))
            .collect();
        assert_eq!(widths, [true; 3], "{shapes:?}");
        for shape in &shapes {
            let (across, up) = reaches(shape);
            assert!((across - w * mm).abs() < 0.01, "{across} {w}");
            assert!((up - h * mm).abs() < 0.01, "{up} {h}");
        }
        // Two points a line, each line drawn once.
        let lines: usize = shapes.iter().map(|s| s.points.len() / 2).sum();
        assert_eq!(lines as f64, w / 2.0 + h / 2.0 + 2.0);
    }
}

#[test]
fn graph_paper_takes_any_levels() {
    // The lines of each level and how they look.
    let levels = |style: &str| {
        let world = world(
            style,
            "#draw(unit: 1cm)[\n  #grid-paper((0, 0), (4, 4))\n]\n",
        );
        assert!(diagnostics(&world).is_empty(), "{:?}", diagnostics(&world));
        drawn(&world).0
    };
    let count = |style: &str| {
        levels(style)
            .iter()
            .map(|s| s.points.len() / 2)
            .collect::<Vec<_>>()
    };
    // One plain level of 5 mm squares until a stylesheet gives others.
    assert_eq!(count(""), [18]);
    assert_eq!(count("draw { grid-levels: 2mm, 10mm, 20mm; }"), [32, 4, 6]);
    assert_eq!(count("grid-paper { grid-levels: 1mm, 10mm; }"), [72, 10]);
    assert_eq!(
        count("$a: 1mm, 5mm; $b: 0.6pt; draw { grid-levels: $a, 10mm $b, 40mm; }"),
        [64, 8, 6, 4]
    );
    assert!(count("draw { grid-levels: none; }").is_empty());
    assert!(count("grid-paper { stroke: none; }").is_empty());
    // A level's line is its own where it says, else the paper's.
    let shapes = levels(
        "grid-paper { stroke: 0.4pt #ff0000; grid-levels: 5mm, 10mm 0.7pt, 20mm #0000ff dashed; }",
    );
    let has = |i: usize, text: &str| assert!(shapes[i].stroke.contains(text), "{shapes:?}");
    has(0, "thickness: 0.4pt");
    has(1, "thickness: 0.7pt");
    has(2, "thickness: 0.4pt");
    assert_eq!(
        shapes[0].stroke.replace("0.4pt", "0.7pt"),
        shapes[1].stroke,
        "one colour"
    );
    assert_ne!(shapes[0].stroke, shapes[2].stroke);
}

#[test]
fn graph_paper_that_cannot_be_drawn_says_why() {
    let messages = |style: &str, args: &str| {
        let world = world(
            style,
            &format!("#draw(unit: 1cm)[\n  #grid-paper({args})\n]\n"),
        );
        diagnostics(&world)
            .iter()
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let sheet = "(0, 0), (4, 4)";
    assert!(messages("", "(0, 0)").contains("a grid-paper needs two points, opposite corners"));
    assert!(messages("", "(0, 0), (4, 0.1)").contains("smaller than one of its squares"));
    for (levels, why) in [
        ("0mm", "at least 0.5mm apart"),
        ("0.1mm", "at least 0.5mm apart"),
        ("10mm, 1mm", "finest first"),
        ("10mm 0pt", "finest first"),
        ("#ff0000", "a grid is a list of levels"),
        ("5mm wavy", "a grid is a list of levels"),
        ("5mm 1pt 1pt", "a grid is a list of levels"),
    ] {
        for property in ["grid-levels", "background-grid"] {
            let said = messages(&format!("grid-paper {{ {property}: {levels}; }}"), sheet);
            assert!(said.contains(why), "{property}: {levels}: {said}");
        }
    }
}

#[test]
fn a_block_has_a_grid_behind_it_and_so_has_answer_space() {
    let mm = 72.0 / 25.4;
    let text =
        "#element working() {\n  kind: block\n  body: blocks\n}\n\n#working[Hidden words.]\n";
    let shapes = |style: &str| {
        let world = world(&format!("working {{ {style} }}"), text);
        assert!(diagnostics(&world).is_empty(), "{:?}", diagnostics(&world));
        drawn(&world)
    };
    // A space draws it, and its lines fill the box to its sides.
    let (space, runs) =
        shapes("display: space; space-height: 32mm; width: 61mm; background-grid: 5mm, 10mm;");
    assert!(runs.is_empty(), "{runs:?}");
    assert_eq!(space.len(), 2, "{space:?}");
    // At 0 to 60 across and 0 to 30 down, every other line the coarser's.
    assert_eq!(space[0].points.len() / 2, 6 + 3);
    assert_eq!(space[1].points.len() / 2, 7 + 4);
    let (across, up) = reaches(&space[1]);
    assert!((across - 61.0 * mm).abs() < 0.01, "{across}");
    assert!((up - 32.0 * mm).abs() < 0.01, "{up}");
    // Shown, the block has it behind its text, over the box its background
    // fills.
    let (shown, runs) =
        shapes("min-height: 32mm; width: 61mm; background: #eeeeee; background-grid: 5mm, 10mm;");
    assert!(!runs.is_empty());
    assert_eq!(shown.len(), 3, "{shown:?}");
    let ((x0, y0), (x1, y1)) = (reaches(&shown[0]), reaches(&shown[2]));
    assert!(
        (x0 - x1).abs() < 0.01 && (y0 - y1).abs() < 0.01,
        "{shown:?}"
    );
    // A hidden block draws nothing, and what a block holds has none.
    assert!(
        shapes("display: hidden; background-grid: 5mm;")
            .0
            .is_empty()
    );
    assert_eq!(shapes("background-grid: 5mm;").0.len(), 1);
}

#[test]
fn graph_paper_is_an_answer_space_the_answer_is_drawn_on() {
    // The paper has the blank sheet, the mark scheme the answer on it, in
    // the same place and of the same size.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.key]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "main.fol",
            "#draw(unit: 1cm)[\n  #grid-paper((0, 0), (8, 6))\n  \
             #in-variant(\"key\")[#path((1, 1), (7, 5))]\n]\n",
        )
        .unwrap();
    let shapes = |variant: &str| {
        let variant = folio::Name::new(variant).unwrap();
        let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).unwrap();
        assert!(
            compiled.diagnostics.is_empty(),
            "{:?}",
            compiled.diagnostics
        );
        let pages = folio::pages(&world, Target::Pdf, Some(&variant))
            .unwrap()
            .unwrap();
        let (mut shapes, mut runs) = (Vec::new(), Vec::new());
        walk(
            &pages.pages[0].fragment,
            Point::zero(),
            &mut shapes,
            &mut runs,
        );
        shapes
    };
    let (exam, key) = (shapes("exam"), shapes("key"));
    assert_eq!((exam.len(), key.len()), (1, 2));
    for (a, b) in exam.iter().zip(&key) {
        assert_eq!(a.points, b.points);
    }
}

#[test]
fn native_graph_paper_is_one_shape_per_level() {
    let world = world(
        &format!("draw {{ export-as: native; {LEVELS} }}"),
        "#draw(unit: 1cm)[\n  #grid-paper((0, 0), (4, 4))\n]\n",
    );
    let out = folio::compile(&world, Target::Docx, None).unwrap();
    let bytes = out.output.expect("a document");
    let xml = zip_part(&bytes, "word/document.xml");
    for level in 1..=3 {
        assert_eq!(
            xml.matches(&format!(r#"name="grid-paper level {level}""#))
                .count(),
            1,
            "{level}: {xml}"
        );
    }
}

#[test]
fn a_plot_with_square_puts_its_ticks_on_the_paper() {
    let plot = |args: &str| {
        format!(
            "#plot(x: (0, 4), y: (0, 18){args}, alt: \"a line\")[\n  \
             #series(fn: t => 4 * t, domain: (0, 4))\n]\n"
        )
    };
    let style = &format!(
        "plot {{ width: 30mm; {LEVELS} }} plot grid-paper {{ display: block; }} \
         series {{ display: none; }} plot axis {{ stroke: none; }}"
    );
    let mm = 72.0 / 25.4;
    // The paper is 4 squares by the 4 that hold 18, whatever `width` says,
    // each 20 mm.
    let squared = world(style, &plot(", square: (1, 5)"));
    assert!(
        diagnostics(&squared).is_empty(),
        "{:?}",
        diagnostics(&squared)
    );
    let (shapes, _) = drawn(&squared);
    assert_eq!(shapes.len(), 3, "{shapes:?}");
    let (across, up) = reaches(&shapes[2]);
    assert!((across - 80.0 * mm).abs() < 0.01, "{across}");
    assert!((up - 80.0 * mm).abs() < 0.01, "{up}");
    // Its ticks stand on the lines of the coarsest level.
    let ticked = world(
        &format!("{style} plot axis > tick {{ stroke: 1pt #ff0000; }}"),
        &plot(", square: (1, 5)"),
    );
    let (shapes, _) = drawn(&ticked);
    let major: Vec<f64> = shapes[2].points.iter().map(|p| p.0).collect();
    let ticks: Vec<f64> = shapes[3]
        .points
        .chunks(2)
        .filter(|p| (p[0].0 - p[1].0).abs() < 1e-6)
        .map(|p| p[0].0)
        .collect();
    assert_eq!(ticks.len(), 5, "{shapes:?}");
    for x in ticks {
        assert!(major.iter().any(|m| (m - x).abs() < 0.01), "{x}: {major:?}");
    }
    // Without it the plot is as wide as `width` says.
    let plain = world(style, &plot(""));
    let (shapes, _) = drawn(&plain);
    assert!(shapes.iter().all(|s| reaches(s).0 < 30.0 * mm + 0.01));
    // No plot shows the paper until a rule does.
    let hidden = world("", &plot(", square: (1, 5)"));
    let (shapes, _) = drawn(&hidden);
    assert!(
        shapes
            .iter()
            .all(|s| !s.stroke.contains("thickness: 0.3pt"))
    );
}

#[test]
fn a_plot_on_graph_paper_shows_all_of_its_squares() {
    let plot = |levels: &str, args: &str, body: &str| {
        let world = world(
            &format!(
                "plot {{ grid-levels: {levels}; }} plot grid-paper {{ display: block; }} \
                 plot axis {{ stroke: none; }}"
            ),
            &format!("#plot({args}, alt: \"a line\")[{body}]\n"),
        );
        drawn(&world)
    };
    // A finest level that does not divide the coarsest: the paper still
    // reaches the last tick.
    let mm = 72.0 / 25.4;
    let args = "x: (0, 5), y: (0, 20), square: (1, 10)";
    let line = "#series(fn: t => t, domain: (0, 5))";
    let (shapes, _) = plot("4mm, 10mm, 25mm", args, line);
    let (across, up) = reaches(&shapes[2]);
    assert!((across - 125.0 * mm).abs() < 0.01, "{across}");
    assert!((up - 50.0 * mm).abs() < 0.01, "{up}");
    // Too many squares leave its scale out, ranges and all.
    let ranges = |args: &str| plot("5mm", args, line).1.len();
    assert_eq!(
        ranges("x: (0, 5), y: (0, 20), square: (0.01, 1000)"),
        ranges("x: (0, 5), y: (0, 20)")
    );
    // A range of a sliver of a square is a square.
    let (shapes, _) = plot("5mm", "x: (0, 5), y: (0, 1e-10), square: (1, 1)", line);
    assert!(!shapes.is_empty());
    // A hundred squares have a hundred and one ticks.
    let (_, runs) = plot(
        "1.5mm",
        "x: (0, 100), y: (0, 2), square: (1, 1)",
        "#series(fn: t => 1, domain: (0, 100))",
    );
    assert_eq!(runs.len(), 101 + 3, "{runs:?}");
    // A range rounded out to whole squares shows the curve in all of it: a
    // peak above the range written is as smooth as in a range that holds
    // it.
    let peak = "#series(fn: t => 19 * calc.exp(-300 * calc.pow(t - 2.52, 2)), domain: (0, 5))";
    let points = |y: &str| {
        let (shapes, _) = plot("25mm", &format!("x: (0, 5), y: {y}, square: (1, 10)"), peak);
        shapes.last().unwrap().points.clone()
    };
    assert_eq!(points("(0, 11)"), points("(0, 20)"));
}

#[test]
fn a_background_grid_lies_between_the_background_and_the_borders() {
    let text = "#element working() {\n  kind: block\n  body: blocks\n}\n\n#working[Words.]\n";
    let world = world(
        "working { display: space; space-height: 20mm; background: #eeeeee; \
         border: 3pt solid #000000; background-grid: 5mm 0.4pt #cccccc; }",
        text,
    );
    let (shapes, _) = drawn(&world);
    let widths: Vec<bool> = shapes.iter().map(|s| s.stroke.contains("0.4pt")).collect();
    assert_eq!(
        widths,
        [false, true, false, false, false, false],
        "{shapes:?}"
    );
    // Over many pages, on each of them.
    let long = format!(
        "#element working() {{\n  kind: block\n  body: blocks\n}}\n\n#working[{}]\n",
        "Words on squares.\n\n".repeat(600)
    );
    let world = self::world("working { background-grid: 0.5mm, 1mm; }", &long);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert!(pages.pages.len() > 10, "{}", pages.pages.len());
    for page in &pages.pages {
        let (mut shapes, mut runs) = (Vec::new(), Vec::new());
        walk(&page.fragment, Point::zero(), &mut shapes, &mut runs);
        assert_eq!(shapes.len(), 2);
    }
}

/// A part's box stands at its element's location: each one's grid is drawn
/// in its own box on every page the two break over, below its content, and
/// goes on where it stopped (#1337).
#[test]
fn a_part_s_grid_goes_on_across_pages_in_its_own_box() {
    fn check(fragment: &Fragment, grids: &mut Vec<(f64, usize)>) {
        let mut content = false;
        for (at, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => {
                    content = true;
                    check(group, grids);
                }
                FragmentItem::Shape { .. } => {
                    assert!(!content, "a grid over the text of its box");
                    let mut drawn = (Vec::new(), Vec::new());
                    let mut alone = Fragment::new(fragment.size);
                    alone.push(*at, item.clone());
                    walk(&alone, Point::zero(), &mut drawn.0, &mut drawn.1);
                    let foot = drawn.0[0].points.iter().map(|p| p.1).fold(0.0, f64::max);
                    assert!(foot <= fragment.size.height.to_pt() + 0.01, "{foot}");
                    grids.push((foot, drawn.0[0].points.len()));
                }
                _ => {}
            }
        }
    }
    let long = EXAMPLE.replace("A ball falls.", &"A ball falls.\n\n".repeat(120));
    let of = |style: &str| -> Vec<Vec<(f64, usize)>> {
        let w = world(
            &format!("render example {{ body: box(slot()); }}\n{style}"),
            &long,
        );
        let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
        assert!(pages.pages.len() > 2);
        pages
            .pages
            .iter()
            .map(|page| {
                let mut grids = Vec::new();
                check(&page.fragment, &mut grids);
                grids
            })
            .collect()
    };
    let part = of("example > box { background-grid: 5mm; }");
    assert!(part.iter().all(|g| g.len() == 1), "{part:?}");
    // Both: as each alone.
    let both = of("example { background-grid: 5mm; } example > box { background-grid: 5mm; }");
    for (alone, both) in part.iter().zip(&both) {
        assert_eq!(both, &[alone[0], alone[0]]);
    }
    // The whole document's, inside the page's own boxes.
    let root = of("doc { background-grid: 5mm; }");
    assert!(root.iter().all(|g| g.len() == 1), "{root:?}");
}

#[test]
fn a_background_grid_keeps_inside_rounded_corners() {
    let text = "#element working() {\n  kind: block\n  body: blocks\n}\n\n#working[Words.]\n";
    let world = world(
        "working { display: space; space-height: 20mm; width: 40mm; border-radius: 10mm; \
         background-grid: 10mm; }",
        text,
    );
    let (shapes, _) = drawn(&world);
    let mm = 72.0 / 25.4;
    let points = &shapes[0].points;
    let (x0, y0) = (20.0 * mm, 20.0 * mm);
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    // The first line across starts where the corner ends, and the line
    // down 10 mm in is whole.
    assert!(
        !points.iter().any(|p| near(p.0, x0) && near(p.1, y0)),
        "{points:?}"
    );
    assert!(
        points
            .iter()
            .any(|p| near(p.0, x0 + 10.0 * mm) && near(p.1, y0)),
        "{points:?}"
    );
}

#[test]
fn a_grid_s_dots_fit_each_level_and_em_lengths_are_checked_at_their_size() {
    let sheet = "#draw(unit: 1cm)[\n  #grid-paper((0, 0), (4, 4))\n]\n";
    let style =
        "grid-paper { stroke: 0.3pt dotted #ff0000; grid-levels: 5mm, 10mm 1.2pt, 20mm solid; }";
    let (shapes, _) = drawn(&world(style, sheet));
    assert!(shapes[1].stroke.contains("2.4pt"), "{shapes:?}");
    assert!(shapes[1].stroke.contains("Round"), "{shapes:?}");
    assert!(!shapes[2].stroke.contains("Round"), "{shapes:?}");
    // Dots stay round in Office.
    let native = world(&format!("{style} draw {{ export-as: native; }}"), sheet);
    let out = folio::compile(&native, Target::Docx, None).unwrap();
    let xml = zip_part(&out.output.expect("a document"), "word/document.xml");
    assert_eq!(xml.matches(r#"cap="rnd""#).count(), 2, "{xml}");
    // 1em is above 4mm at 14pt, though not at 10pt.
    let larger = world(
        "grid-paper { font-size: 14pt; grid-levels: 4mm, 1em; }",
        sheet,
    );
    assert!(
        diagnostics(&larger).is_empty(),
        "{:?}",
        diagnostics(&larger)
    );
    for (size, ok) in [("10pt", true), ("16pt", false)] {
        let world = world(
            &format!("grid-paper {{ font-size: {size}; grid-levels: 1em, 5mm; }}"),
            sheet,
        );
        assert_eq!(
            diagnostics(&world).is_empty(),
            ok,
            "{:?}",
            diagnostics(&world)
        );
    }
}

/// Steps numbered in discs (#1644, D-1644-1): a template's primitive
/// labelled with the element's number, `counter()`, or its marker,
/// `marker()`, as Resolve gives them after styling.
const STEPS: &str = "#doc(title: [Steps])\n\n\
     #element step() {\n  kind: block\n  body: blocks\n  counter: auto\n}\n\n\
     #step[First.]\n\n#step[Second.]\n\n#step[Third.]\n";

/// The text of the PDF a world builds.
fn pdf_text(w: &World) -> String {
    let compiled = folio::compile(w, Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    folio_pdf::extract_text(&pdf).unwrap().pages.join(" ")
}

#[test]
fn template_labels_show_the_element_number() {
    for label in ["counter()", "counter(step)"] {
        let w = world(
            &format!(
                "render step {{ body: row(shape(circle((0, 0), 0.6), label: {label}) \
                 text(\"Step \") counter() slot()); }}\n"
            ),
            STEPS,
        );
        let diagnostics = diagnostics(&w);
        assert!(diagnostics.is_empty(), "{label}: {diagnostics:?}");
        let text = pdf_text(&w);
        // Each disc's label, and the number the template sets as text.
        for n in ["1", "2", "3"] {
            assert!(
                text.matches(n).count() >= 2,
                "{label}: {n} twice in {text:?}"
            );
        }
    }
    // The marker, without the space after it.
    let w = world(
        "step { numbering: \"(a)\"; }\n\
         render step { body: row(shape(circle((0, 0), 0.6), label: marker()) counter() slot()); }\n",
        STEPS,
    );
    let text = pdf_text(&w);
    assert!(text.matches("(b)").count() >= 2, "{text:?}");
}

#[test]
fn a_number_only_in_a_label_is_warned_of() {
    let w = world(
        "render step { body: row(shape(circle((0, 0), 0.6), label: counter()) slot()); }\n",
        STEPS,
    );
    let messages: Vec<String> = diagnostics(&w)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        [
            "this label shows the element's number, which is drawn but not read: a template's \
             drawing is decoration"
        ]
    );
    // Another element's counter is no label of this one's.
    let w = world(
        "render step { body: row(shape(circle((0, 0), 0.6), label: counter(heading)) \
         counter() slot()); }\n",
        STEPS,
    );
    let errors: Vec<String> = diagnostics(&w)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(errors, ["a label shows the element's own number"]);
}

#[test]
fn disc_numbers_follow_the_numbering_group() {
    // A step the worksheet hides keeps its number, so the disc after it
    // reads 3 in both variants.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.worksheet]\ntargets = [\"pdf\"]\n\n\
                    [variants.answers]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.sheet]\nvariants = [\"worksheet\", \"answers\"]\n\
                    shared-counters = [\"step\"]\n";
    let mut w = World::new(manifest).unwrap();
    w.set_office_mode(folio::OfficeMode::MatchPdf);
    w.set_source(
        "styles/main.fsty",
        "render step { body: row(shape(circle((0, 0), 0.6), label: counter()) \
         text(\"Step \") counter() slot()); }\n\
         step.hint { display: hidden; }\n\
         @variant answers { step.hint { display: block; } }\n",
    )
    .unwrap();
    w.set_source(
        "main.fol",
        "#element step() {\n  kind: block\n  body: blocks\n  counter: auto\n}\n\n\
         #step[First.]\n\n#step(class: \"hint\")[Hint.]\n\n#step[Last.]\n",
    )
    .unwrap();
    for variant in ["worksheet", "answers"] {
        let compiled =
            folio::compile(&w, Target::Pdf, Some(&folio::Name::new(variant).unwrap())).unwrap();
        let pdf = compiled.output.expect("a PDF");
        let text = folio_pdf::extract_text(&pdf).unwrap().pages.join(" ");
        assert!(text.contains("Step 3"), "{variant}: {text:?}");
        assert!(text.matches('3').count() >= 2, "{variant}: {text:?}");
    }
}

/// The document part of a build's Word file, or its first slide, with the
/// messages of the build.
fn office(world: &World, target: Target) -> (String, Vec<String>) {
    let built = folio::compile(world, target, None).unwrap();
    let part = match target {
        Target::Docx => "word/document.xml",
        _ => "ppt/slides/slide1.xml",
    };
    let messages = built
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    (zip_part(&built.output.expect("a file"), part), messages)
}

/// Where each of `names` first stands in `text`, which holds them in order.
fn in_order(text: &str, names: &[&str]) {
    let places: Vec<Option<usize>> = names
        .iter()
        .map(|n| text.find(&format!(r#"name="{n}""#)))
        .collect();
    assert!(
        places.iter().all(Option::is_some) && places.is_sorted(),
        "{names:?} {places:?}\n{text}"
    );
}

/// An answer space's grid in Word and PowerPoint: a shape for each level,
/// all of its lines one path, behind the room it keeps (SPEC §7.2, §11.2).
#[test]
fn an_answer_space_has_its_grid_in_office() {
    let style = "working { display: space; space-height: 40mm; background: #eeeeee; \
                 border: 1pt solid #000000; background-grid: 5mm, 10mm; }";
    let (word, messages) = office(&world(style, WORKING), Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    in_order(
        &word,
        &[
            "working background",
            "grid-paper level 1",
            "grid-paper level 2",
        ],
    );
    for level in 1..=2 {
        let name = format!(r#"name="grid-paper level {level}""#);
        assert_eq!(word.matches(&name).count(), 1, "{word}");
    }
    // Its group stands at the paragraph that keeps the room.
    let group = word.find("<wpg:wgp>").unwrap();
    let room = word[..group].rfind("<w:p>").unwrap();
    assert!(
        word[room..group].contains(r#"w:lineRule="exact""#),
        "{word}"
    );
    // Shading would hide the group below it.
    assert!(!word[room..].contains("<w:shd"), "{word}");
    let (slide, _) = office(
        &world(
            style,
            &WORKING.replace(
                "#working[Words.]",
                "#slide[\n= Paper\n\n#working[Words.]\n]",
            ),
        ),
        Target::Pptx,
    );
    in_order(
        &slide,
        &[
            "working background",
            "grid-paper level 1",
            "grid-paper level 2",
            "working border",
        ],
    );
}

const WORKING: &str =
    "#element working() {\n  kind: block\n  body: blocks\n}\n\n#working[Words.]\n";

/// The heights, in points, of the lines down a grid's level in a file.
fn heights(text: &str, name: &str) -> Vec<f64> {
    text.split(&format!(r#"name="{name}""#))
        .skip(1)
        .map(|shape| {
            let path = shape.split("</a:path>").next().unwrap();
            path.split(r#" y=""#)
                .skip(1)
                .filter_map(|y| y.split('"').next()?.parse::<f64>().ok())
                .fold(0.0, f64::max)
                / 12_700.0
        })
        .collect()
}

/// A grid behind a block that Folio breaks across pages is a group on each,
/// its lines ending at the break, and no picture (#1337).
#[test]
fn a_grid_broken_across_pages_is_shapes_on_each_in_word() {
    let text = WORKING.replace("Words.", &"Words on squares.\n\n".repeat(90));
    let style = "working { background-grid: 5mm; background: #eeeeee; }";
    let w = world(style, &text);
    let pages = folio::pages(&w, Target::Docx, None).unwrap().unwrap();
    let (word, messages) = office(&w, Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    let levels = heights(&word, "grid-paper level 1");
    assert!(pages.pages.len() > 1);
    assert_eq!(levels.len(), pages.pages.len(), "{word}");
    assert!(!word.contains("backdrop cut"), "{word}");
    // The first page's lines reach the foot of its text and no further.
    assert!(levels.iter().all(|h| *h < 800.0), "{levels:?}");
}

/// The grid of an answer space taller than Word sets a line starts at the
/// space's top, and the space is no text for the next one to keep with.
#[test]
fn a_tall_answer_space_has_its_grid_from_its_top_in_word() {
    let style = "working { display: space; space-height: 600mm; space-breakable: true; \
                 background-grid: 5mm; }";
    let (word, _) = office(&world(style, WORKING), Target::Docx);
    let group = word.find("<wpg:wgp>").expect(&word);
    let first = word.find(r#"w:line="31680""#).expect(&word);
    assert!(word[..group].rfind("<w:p>") < Some(first), "{word}");
    assert!(!word[first..group].contains("</w:p>"), "{word}");

    // A rounded block around such a space has its box as tall as the grid.
    let wrapped = WORKING.replace("#working[Words.]", "")
        + "#element sheet() {\n  kind: block\n  body: blocks\n}\n\n#sheet[#working[Words.]]\n";
    let style = "sheet { background-grid: 5mm; background: #eeeeee; border-radius: 6mm; } \
                 working { display: space; space-height: 600mm; space-breakable: true; }";
    let (word, messages) = office(&world(style, &wrapped), Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    let grid = heights(&word, "grid-paper level 1");
    let fill = heights(&word, "sheet border");
    assert!(grid.first().is_some_and(|h| *h > 1600.0), "{word}");
    assert_eq!(fill.len(), 1, "{word}");
    assert!((fill[0] - grid[0]).abs() < 1.0, "{fill:?} {grid:?}");

    let style = "working { display: space; space-height: 20mm; background-grid: 5mm; }";
    let two = format!("{WORKING}\n#working[Words.]\n");
    let (word, _) = office(&world(style, &two), Target::Docx);
    assert_eq!(word.matches("<wpg:wgp>").count(), 2, "{word}");
    assert!(!word.contains("<w:keepNext"), "{word}");

    // A block that holds only spaces, across pages: a group on each, at the
    // first space of its page.
    let style = "sheet { background-grid: 5mm; } \
                 working { display: space; space-height: 100mm; }";
    let text = WORKING.replace("#working[Words.]", "")
        + "#element sheet() {\n  kind: block\n  body: blocks\n}\n\n#sheet["
        + &"#working[Words.]\n\n".repeat(4)
        + "]\n";
    let w = world(style, &text);
    let pages = folio::pages(&w, Target::Docx, None).unwrap().unwrap();
    let (word, messages) = office(&w, Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(pages.pages.len() > 1);
    let grids = heights(&word, "grid-paper level 1");
    assert_eq!(grids.len(), pages.pages.len(), "{word}");
    assert!(grids.iter().all(|h| *h < 800.0), "{grids:?}");

    // At a space with room: one of no height is no paragraph.
    let first = text.replacen("#working[", "#working(class: \"none\")[", 1);
    let style = format!("{style} working.none {{ space-height: 0mm; }}");
    let w = world(&style, &first);
    let pages = folio::pages(&w, Target::Docx, None).unwrap().unwrap();
    let (word, messages) = office(&w, Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    let grids = heights(&word, "grid-paper level 1");
    assert_eq!(grids.len(), pages.pages.len(), "{word}");
}

/// The grid of a rounded block lies over its background and below its
/// border in Word, and over its fill in PowerPoint.
#[test]
fn a_grid_lies_over_the_fill_and_below_the_border_in_office() {
    let style = "working { background-grid: 5mm; background: #eeeeee; border-radius: 6mm; \
                 border: 1pt solid #000000; }";
    let (word, _) = office(&world(style, WORKING), Target::Docx);
    let grid = word.find(r#"name="grid-paper level 1""#).expect(&word);
    let border = r#"name="working border""#;
    assert_eq!(word[..grid].matches(border).count(), 1, "{word}");
    assert!(word[grid..].contains(border), "{word}");

    let panels = "render example { header: strong(field(title)); body: slot(); }\n\
                  example { background: #ffeeaa; padding: 6pt; background-grid: 5mm; }\n";
    let slide = EXAMPLE
        .replace("#example(title", "#slide[\n= Paper\n\n#example(title")
        .trim_end()
        .to_owned()
        + "\n]\n";
    let (deck, _) = office(&world(panels, &slide), Target::Pptx);
    in_order(&deck, &["example background", "grid-paper level 1"]);
    // The colour is under the grid once, and in no panel over it.
    assert_eq!(deck.matches("FFEEAA").count(), 1, "{deck}");
}

/// A part's own grid is left out of Word with an entry in the export
/// report, and of PowerPoint with a warning.
#[test]
fn a_part_s_grid_is_reported_in_office() {
    let style = "render example { header: strong(field(title)); body: slot(); }\n\
                 example > header { background-grid: 5mm; }\n";
    let w = world(style, EXAMPLE);
    let report = folio::export_report(
        &w,
        [folio::BuildKey {
            variant: None,
            version: None,
            target: Target::Docx,
        }],
    )
    .unwrap();
    assert!(
        format!("{report:?}").contains("background-grid"),
        "{report:?}"
    );
    let warned = |style: &str, text: &str| {
        let (_, messages) = office(&world(style, text), Target::Pptx);
        assert!(
            messages.iter().any(|m| m.contains("grid is left out")),
            "{messages:?}"
        );
    };
    let slide = EXAMPLE
        .replace("#example(title", "#slide[\n= Paper\n\n#example(title")
        .trim_end()
        .to_owned()
        + "\n]\n";
    warned(style, &slide);
    // A part that is a table, and one that is the slide's title.
    warned(
        "render example { body: grid(field(title), slot(), columns: 2); }\n\
         example > grid { background-grid: 5mm; }\n",
        &slide,
    );
}

/// The equation of a fit on a gridded plot stands on the paper, beside its
/// line, with no warning, where it stands without them (SPEC §9.3,
/// D-1230-1).
#[test]
fn labels_stand_on_a_plot_s_gridlines() {
    let text = "#plot(x: (0, 4, \"t\", \"s\"), y: (0, 8, \"v\", \"m s^-1\"), alt: \"a fit\")[\n  \
                #series(name: \"v\", data: ((x: 0, y: 0.1), (x: 1, y: 2), (x: 2, y: 3.9), (x: 4, y: 8)), \
                x: \"x\", y: \"y\")\n  #fit(of: \"v\", model: \"linear\")\n]\n";
    let style = "plot { width: 90mm; } plot gridline { display: block; } \
                 fit { show-equation: true; }";
    let crowded = |world: &World| {
        diagnostics(world)
            .iter()
            .filter(|d| d.message.contains("overlaps the drawing"))
            .count()
    };
    let gridded = world(style, text);
    assert_eq!(crowded(&gridded), 0, "{:?}", diagnostics(&gridded));
    // Where the equation stands is where it stands with no gridlines: they
    // move no label.
    let plain = world(&style.replace("display: block", "display: none"), text);
    assert_eq!(drawn(&gridded).1, drawn(&plain).1);
}

/// `label-avoid: none` lets a label stand on a primitive's lines, and
/// `auto` on graph paper keeps labels off it.
#[test]
fn label_avoid_says_which_lines_labels_clear() {
    let text = "#draw(unit: 1cm)[\n  #group(class: \"grid\")[#for i in range(0, 9) [\n    \
                #path((0, i / 4), (4, i / 4))\n  ]]\n  #label((2, 1))[here]\n]\n";
    let overlaps = |style: &str, text: &str| {
        diagnostics(&world(style, text))
            .iter()
            .any(|d| d.message.contains("overlaps the drawing"))
    };
    assert!(overlaps("", text));
    assert!(!overlaps(".grid { label-avoid: none; }", text));
    let paper = "#draw(unit: 1cm)[\n  #grid-paper((0, 0), (4, 2))\n  #label((2, 1))[here]\n]\n";
    assert!(!overlaps("draw { grid-levels: 2mm; }", paper));
    assert!(overlaps(
        "draw { grid-levels: 2mm; } grid-paper { label-avoid: auto; }",
        paper
    ));
}

/// A grid behind a cell of a grid written as shapes lies over the cell's
/// colour, drawn once and as the step shows it, and below its borders,
/// all following the corners of the grid the cell stands in.
#[test]
fn a_cell_s_grid_lies_over_its_box_in_powerpoint() {
    let text = "#slide[\n= Paper\n\n#grid(column-tracks: (1fr, 1fr))[\n  #cell[One] #cell[Two]\n  \
                #cell[Three] #cell[Four]\n]\n\n#pause\n\nWords.\n]\n";
    let deck_of = |style: &str, text: &str| office(&world(style, text), Target::Pptx).0;
    let deck = |style: &str| deck_of(style, text);
    let style = "grid { pptx-grid: shapes; border-radius: 6mm; }\n\
                 cell { background: #ff000080; border: 1pt solid #112233; \
                 background-grid: 2mm; }\n";
    let drawn = deck(style);
    // Composited over the slide once.
    assert!(!drawn.contains("FF3F3F"), "{drawn}");
    assert_eq!(drawn.matches("FF7F7F").count(), 4, "{drawn}");
    in_order(
        &drawn,
        &["cell background", "grid-paper level 1", "cell border"],
    );
    // The corner cells are rounded.
    for part in ["cell background", "cell border"] {
        let shape = drawn.split(part).nth(1).expect(&drawn);
        let shape = &shape[..shape.find("</p:sp>").expect(shape)];
        assert!(shape.contains("cubicBezTo"), "{shape}");
    }

    let stepped = deck(&format!("{style}cell:step(2) {{ background: #ffeeaa; }}\n"));
    assert!(stepped.contains("FFEEAA"), "{stepped}");
    // The rule below a header row lies over its cells' colour, which is the
    // theme's where the stylesheet maps it.
    let header = text.replace("fr))[", "fr), header-rows: 1)[");
    let style = "$accent: #1f5fa8;\n@export theme { accent1: $accent; }\n\
                 grid { pptx-grid: shapes; header-rule: 1pt solid #445566; }\n\
                 cell { background: $accent; background-grid: 2mm; }\n";
    let ruled = deck_of(style, &header);
    let rule = ruled.find("445566").expect(&ruled);
    assert!(ruled.rfind("cell background") < Some(rule), "{ruled}");
    let fill = &ruled[ruled.find("cell background").expect(&ruled)..];
    let fill = &fill[..fill.find("</p:sp>").expect(fill)];
    assert!(fill.contains(r#"schemeClr val="accent1""#), "{fill}");

    // A step that colours the grid's box, which draws nothing before it,
    // changes neither the rule nor the words.
    let stepped = deck_of(
        &format!(
            "{style}grid {{ border-top: none; border-bottom: none; }}\ngrid:step(2) {{ background: #eeeeee; }}\n"
        ),
        &header,
    );
    let filled = stepped.find("EEEEEE").expect(&stepped);
    assert!(Some(filled) < stepped.find("cell background"), "{stepped}");
    assert_eq!(stepped.matches("445566").count(), 1, "{stepped}");
    assert_eq!(stepped.matches("<a:t>One</a:t>").count(), 1, "{stepped}");

    // The words stay as they are when a step gives their cell a colour.
    let plain = "grid { pptx-grid: shapes; }\n\
                 cell { border: 1pt solid #112233; background-grid: 2mm; }\n\
                 cell:step(2) { background: #ffeeaa; }\n";
    let stepped = deck(plain);
    assert!(stepped.contains("FFEEAA"), "{stepped}");
    assert_eq!(stepped.matches("<a:t>One</a:t>").count(), 1, "{stepped}");

    // A part's grid, which no slide has, leaves a table a table.
    let table = EXAMPLE
        .replace(
            "#example(title: [Ball])",
            "#slide[\n= Paper\n\n#grid[\n  #cell[#example(title: [Ball])",
        )
        .trim_end()
        .to_owned()
        + "]\n  #cell[Beside.]\n]\n]\n";
    let style = "render example { body: box(slot()); }\n\
                 example > box { background-grid: 5mm; }\n";
    let (deck, messages) = office(&world(style, &table), Target::Pptx);
    assert!(deck.contains("<a:tbl>"), "{deck}");
    assert!(
        messages.iter().any(|m| m.contains("grid is left out")),
        "{messages:?}"
    );
}

/// `fill: palette` fills a closed primitive with its entry of the palette,
/// whatever colour its line has, and nothing where it takes none (SPEC
/// §9.2, #1231).
#[test]
fn a_fill_in_the_palette_colour() {
    const RED: &str = "r: 192, g: 57, b: 43,";
    const BLUE: &str = "r: 46, g: 134, b: 193,";
    let text = "#draw(class: \"plot\")[\n#shape(rect((0, 0), (1, 1)))\n#shape(rect((2, 0), (3, 1)))\n\
                #shape(rect((4, 0), (5, 1)))\n#path((0, 2), (1, 3), (2, 2))\n]\n";
    let fills = |rules: &str| -> Vec<String> {
        let w = world(&format!("draw.plot {{ {rules} }}\n"), text);
        assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
        // A fill and its outline are shapes of their own.
        let fills = drawn(&w).0.into_iter().map(|s| s.fill);
        fills.filter(|f| f != "None").collect()
    };
    for line in ["", "stroke-color: #000000;", "stroke: none;"] {
        let found = fills(&format!("palette: #c0392b, #2e86c1; fill: palette; {line}"));
        // The third shape takes the first entry again; an open line, the
        // fourth primitive, is not filled.
        assert_eq!(found.len(), 3, "{line}: {found:?}");
        for (fill, colour) in found.iter().zip([RED, BLUE, RED]) {
            assert!(fill.contains(colour), "{line}: {found:?}");
        }
    }
    // Without a palette there is no entry to fill with.
    assert!(fills("fill: palette;").is_empty());
}
