//! A plot's data points and error bars (SPEC §13.3): wrappers the
//! generator makes inside a series, which the core draws with what they
//! hold in the series' palette colour.

use folio::{Diagnostic, Target, World};
use folio_component::{Color, Fragment, FragmentItem, Paint};

const MANIFEST: &str = "[components]\nplot = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n";

fn world(text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// The stroke colours of the page's shapes, in the order drawn.
fn strokes(world: &World) -> Vec<Color> {
    fn walk(fragment: &Fragment, out: &mut Vec<Color>) {
        for (_, item) in fragment.items.iter() {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Shape { shape, .. } => {
                    if let Some(stroke) = &shape.stroke {
                        let Paint::Solid(color) = stroke.paint;
                        out.push(color);
                    }
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, &mut out);
    out
}

#[test]
fn points_and_error_bars_are_drawn_in_their_series_colour() {
    let text = "#rule point { symbol: cross 3pt; }\n\n\
                #plot(x: (0, 4), y: (0, 10))[\n  \
                #series(data: ((\"t\", \"v\", \"dv\"), (1, 2, 0.5), (2, 3, 0.5)), \
                x: \"t\", y: \"v\", errors: \"dv\")\n  \
                #series(data: ((\"t\", \"v\", \"dv\"), (1, 6, 1), (3, 8, 1)), \
                x: \"t\", y: \"v\", errors: \"dv\")\n]\n";
    let w = world(text);
    // Nothing is left out as "not drawn".
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    // The palette's first two colours (the component's default sheet).
    let blue = Color {
        r: 0x1f,
        g: 0x5f,
        b: 0xa8,
        a: 0xff,
    };
    let red = Color {
        r: 0xc0,
        g: 0x39,
        b: 0x2b,
        a: 0xff,
    };
    let drawn = strokes(&w);
    // Each series: two crosses and two error bars in its colour, and its
    // line; the first series' all blue, the second's all red.
    let blues = drawn.iter().filter(|c| **c == blue).count();
    let reds = drawn.iter().filter(|c| **c == red).count();
    assert!(blues >= 5, "{drawn:?}");
    assert!(reds >= 5, "{drawn:?}");
    // The error bars and line of the first series, those of the second,
    // and then the crosses of each: points stand on top.
    let runs = |drawn: &[Color]| {
        let mut runs: Vec<Color> = drawn
            .iter()
            .filter(|c| **c == blue || **c == red)
            .copied()
            .collect();
        runs.dedup();
        runs
    };
    assert_eq!(runs(&drawn), [blue, red, blue, red], "{drawn:?}");
}

/// What the shapes of the page are drawn with, back to front: each one's
/// fill and the colour of its line.
fn paints(world: &World) -> Vec<(Option<Color>, Option<Color>)> {
    fn walk(fragment: &Fragment, out: &mut Vec<(Option<Color>, Option<Color>)>) {
        for (_, item) in fragment.items.iter() {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Shape { shape, .. } => out.push((
                    shape.fill.as_ref().map(|Paint::Solid(c)| *c),
                    shape.stroke.as_ref().map(|s| {
                        let Paint::Solid(c) = s.paint;
                        c
                    }),
                )),
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, &mut out);
    out
}

/// Hollow points (#1223): no line, error bar or fit of the plot is drawn
/// over them and `point:nth(n)` counts them still.
#[test]
fn hollow_points_are_drawn_over_every_line() {
    let white = Color::rgb(0xff, 0xff, 0xff);
    let red = Color::rgb(0xc0, 0x39, 0x2b);
    let ringed = Color::rgb(0x0a, 0x0b, 0x0c);
    let text = "#rule point { symbol: circle 4pt; fill: #ffffff; }\n\
                #rule point:nth(2) { stroke-color: #0a0b0c; }\n\
                \n\
                #plot(x: (0, 4), y: (0, 10))[\n  \
                #series(data: ((\"t\", \"v\", \"dv\"), (1, 2, 0.5), (2, 5, 0.5), (3, 6, 0.5)), \
                x: \"t\", y: \"v\", errors: \"dv\", class: \"a\")\n  \
                #fit(of: \"a\", model: \"linear\")\n  \
                #series(fn: t => 2 * t)\n]\n";
    let w = world(text);
    let drawn = paints(&w);
    // The three points, outlined, the second in the colour of its rule,
    // which counts the points alone.
    let hollow: Vec<usize> = (0..drawn.len())
        .filter(|&i| drawn[i].0 == Some(white) && drawn[i].1.is_some())
        .collect();
    assert_eq!(hollow.len(), 3, "{drawn:?}");
    let ringed: Vec<bool> = hollow.iter().map(|&i| drawn[i].1 == Some(ringed)).collect();
    assert_eq!(ringed, [false, true, false], "{drawn:?}");
    // After the second series' line, the last of the plot's lines: only the
    // points' own paths, of one point each, stand between them.
    let line = drawn.iter().rposition(|p| p.1 == Some(red)).unwrap();
    assert_eq!(hollow[2] - line, 6, "{drawn:?}");
}

/// A symbol with a `fill` of its own has an outline where its path has a
/// line, and none without one.
#[test]
fn a_filled_symbol_is_outlined_in_its_line() {
    let white = Color::rgb(0xff, 0xff, 0xff);
    let ink = Color::rgb(0x0a, 0x0b, 0x0c);
    let symbols = |style: &str| -> Vec<(Option<Color>, Option<Color>)> {
        let w = world(&format!(
            "#rule path {{ symbol: circle 4pt; {style} }}\n\n#draw[#path((0, 0), (1, 1))]\n"
        ));
        let mut drawn = paints(&w);
        drawn.retain(|p| p.0.is_some());
        drawn
    };
    assert_eq!(
        symbols("stroke: 1pt dashed #0a0b0c; fill: #ffffff;"),
        [(Some(white), Some(ink)); 2]
    );
    assert_eq!(
        symbols("stroke: none; fill: #ffffff;"),
        [(Some(white), None); 2]
    );
    assert_eq!(symbols("stroke: 1pt #0a0b0c;"), [(Some(ink), None); 2]);
}
