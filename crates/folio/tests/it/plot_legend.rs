//! A plot's legend (SPEC §13.3, #1138): an entry for each series and fit
//! that has a `name`, in a `legend` element that rules hide and place.

use folio::{Target, World};
use folio_component::{Color, Fragment, FragmentItem, Paint, Point};

const MANIFEST: &str = "[components]\nplot = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n";

/// A plot of a rising and a falling line, named, after `rules`.
fn world(rules: &str) -> World {
    let text = format!(
        "{rules}\n\n#plot(x: (0, 4), y: (0, 10))[\n  \
         #series(fn: t => 2 * t, domain: (0, 4), name: \"Rising\")\n  \
         #series(fn: t => 10 - 2 * t, domain: (0, 4))\n  \
         #series(fn: t => 5, domain: (0, 4), name: \"Level\")\n]\n"
    );
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", &text).unwrap();
    world
}

/// The texts on the first page with where each starts.
fn texts(world: &World) -> Vec<(String, Point)> {
    fn walk(fragment: &Fragment, at: Point, out: &mut Vec<(String, Point)>) {
        for (pos, item) in fragment.items.iter() {
            let here = at + *pos;
            match item {
                FragmentItem::Group(group) => walk(group, here, out),
                FragmentItem::Text(run) => out.push((run.text.to_string(), here)),
                _ => {}
            }
        }
    }
    let built = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, Point::zero(), &mut out);
    out
}

fn find(texts: &[(String, Point)], text: &str) -> Option<Point> {
    texts.iter().find(|(t, _)| t == text).map(|(_, p)| *p)
}

#[test]
fn a_legend_lists_the_named_series() {
    let shown = texts(&world(""));
    let rising = find(&shown, "Rising").expect("an entry for the named series");
    let level = find(&shown, "Level").expect("an entry for the named series");
    // One entry a row, in the order the series are written.
    assert!(level.y > rising.y, "{shown:?}");

    // `legend { display: none; }` hides it.
    let hidden = texts(&world("#rule legend { display: none; }"));
    assert!(find(&hidden, "Rising").is_none(), "{hidden:?}");
    assert!(find(&hidden, "Level").is_none(), "{hidden:?}");

    // `legend-position` on the legend places it, in the corner it names.
    let left = texts(&world("#rule legend { legend-position: bottom-left; }"));
    let right = texts(&world("#rule legend { legend-position: top-right; }"));
    let (l, r) = (
        find(&left, "Rising").unwrap(),
        find(&right, "Rising").unwrap(),
    );
    assert!(l.x < r.x && l.y > r.y, "{l:?} {r:?}");
}

/// A legend stands inside the box the axes enclose, clear of the axes and
/// their numbers (D-1138-2): at the top left, its text is to the right of
/// the y axis's numbers and below the top of the axis.
#[test]
fn a_legend_stands_inside_the_axes() {
    let shown = texts(&world("#rule legend { legend-position: top-left; }"));
    let rising = find(&shown, "Rising").unwrap();
    // The y axis's numbers: the numbers in the leftmost column.
    let all: Vec<Point> = shown
        .iter()
        .filter(|(t, _)| t.parse::<f64>().is_ok())
        .map(|(_, p)| *p)
        .collect();
    let left = all.iter().map(|p| p.x.to_pt()).fold(f64::MAX, f64::min);
    let numbers: Vec<Point> = all
        .into_iter()
        .filter(|p| p.x.to_pt() < left + 10.0)
        .collect();
    assert!(!numbers.is_empty(), "{shown:?}");
    let right_of_numbers = numbers.iter().map(|p| p.x.to_pt()).fold(f64::MIN, f64::max);
    let top_number = numbers.iter().map(|p| p.y.to_pt()).fold(f64::MAX, f64::min);
    // Its text stands 24pt into its frame (padding, sample, gap), and the
    // frame right of the y axis and its ticks, which stand right of the
    // axis's numbers: not over them, as in a corner of everything drawn.
    assert!(rising.x.to_pt() > right_of_numbers + 30.0, "{shown:?}");
    // Below the top of the y axis, which reaches the "10".
    assert!(rising.y.to_pt() > top_number, "{shown:?}");
}

/// A legend placed on the data hides what it stands on:
/// its frame is drawn after every line and point of the plot, and its
/// samples after its frame.
#[test]
fn a_legend_is_drawn_over_the_data() {
    fn walk(fragment: &Fragment, at: Point, out: &mut Vec<Drawn>) {
        for (pos, item) in fragment.items.iter() {
            let here = at + *pos;
            match item {
                FragmentItem::Group(group) => walk(group, here, out),
                FragmentItem::Shape { shape, .. } => out.push(Drawn {
                    fill: shape.fill.as_ref().map(|Paint::Solid(c)| *c),
                    line: shape.stroke.as_ref().map(|s| {
                        let Paint::Solid(c) = s.paint;
                        c
                    }),
                }),
                _ => {}
            }
        }
    }
    #[derive(Debug)]
    struct Drawn {
        fill: Option<Color>,
        line: Option<Color>,
    }
    let blue = Color::rgb(0x1f, 0x5f, 0xa8);
    let red = Color::rgb(0xc0, 0x39, 0x2b);
    let frame = Color::rgb(0xfe, 0xfe, 0xfe);
    let mut world = World::new(MANIFEST).unwrap();
    let text = "#rule legend { legend-position: top-left; fill: #fefefe; }\n\
                #rule series { symbol: circle 4pt; }\n\n\
                #plot(x: (0, 4), y: (0, 10))[\n  \
                #series(data: ((\"t\", \"v\"), (0.5, 9), (1, 9), (3, 8)), \
                x: \"t\", y: \"v\", name: \"Measured\")\n  \
                #series(fn: t => 9 - t / 2, domain: (0, 4))\n]\n";
    world.set_source("main.fol", text).unwrap();
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut drawn = Vec::new();
    walk(&pages.pages[0].fragment, Point::zero(), &mut drawn);
    let framed = drawn.iter().position(|d| d.fill == Some(frame)).unwrap();
    let (data, legend) = drawn.split_at(framed);
    // The points and both lines stand before the frame.
    let points = data.iter().filter(|d| d.fill == Some(blue)).count();
    assert_eq!(points, 3, "{drawn:?}");
    for color in [blue, red] {
        assert!(data.iter().any(|d| d.line == Some(color)), "{drawn:?}");
    }
    // After it, only the sample of the named series: its line and symbol.
    let coloured: Vec<_> = legend
        .iter()
        .filter(|d| {
            [d.fill, d.line]
                .iter()
                .flatten()
                .any(|c| [blue, red].contains(c))
        })
        .collect();
    assert_eq!(coloured.len(), 2, "{drawn:?}");
}
