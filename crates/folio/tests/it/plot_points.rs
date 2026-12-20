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
    let first_red = drawn.iter().position(|c| *c == red).unwrap();
    assert!(drawn[first_red..].iter().all(|c| *c != blue), "{drawn:?}");
}
