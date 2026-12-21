//! Inline boxes (SPEC §7.2, #1631): an inline element's background,
//! borders and padding drawn around its text, its padding and borders at
//! its start and end taking room in the line, split where its lines break
//! as `box-decoration-break` says.

use folio::{Fragment, FragmentItem, Name, Target, World};
use folio_component::{PathItem, Point};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["styles/main.fsty"]

[variants.a]
targets = ["pdf"]

[variants.b]
targets = ["pdf"]

[numbering-groups.both]
variants = ["a", "b"]
"#;

const PILL: &str = "#element pill() {\n  kind: inline\n  body: inline\n}\n\n";

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world
        .set_source("main.fol", &format!("{PILL}{main}"))
        .unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n{sheet}"),
        )
        .unwrap();
    world
}

/// What the first page draws: each glyph run's text with its start, and
/// each shape's bounds, whether it is filled, and its source.
#[derive(Debug, Default)]
struct Drawn {
    runs: Vec<(String, Point)>,
    shapes: Vec<(f64, f64, f64, f64, bool, folio_component::SourceRef)>,
}

fn drawn(world: &World, variant: &str) -> Drawn {
    fn walk(fragment: &Fragment, at: Point, out: &mut Drawn) {
        for (pos, item) in &fragment.items {
            let origin = at + *pos;
            match item {
                FragmentItem::Group(group) => walk(group, origin, out),
                FragmentItem::Text(run) => out.runs.push((run.text.to_string(), origin)),
                FragmentItem::Shape { shape, source, .. } => {
                    let points: Vec<Point> = shape
                        .path
                        .0
                        .iter()
                        .filter_map(|i| match i {
                            PathItem::MoveTo(p) | PathItem::LineTo(p) => Some(origin + *p),
                            _ => None,
                        })
                        .collect();
                    let xs = points.iter().map(|p| p.x.to_pt());
                    let ys = points.iter().map(|p| p.y.to_pt());
                    out.shapes.push((
                        xs.clone().fold(f64::INFINITY, f64::min),
                        ys.clone().fold(f64::INFINITY, f64::min),
                        xs.fold(f64::NEG_INFINITY, f64::max),
                        ys.fold(f64::NEG_INFINITY, f64::max),
                        shape.fill.is_some(),
                        *source,
                    ));
                }
                _ => {}
            }
        }
    }
    let name = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&name)).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:#?}",
        compiled.diagnostics
    );
    let pages = folio::pages(world, Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    let mut out = Drawn::default();
    walk(&pages.pages[0].fragment, Point::zero(), &mut out);
    out
}

fn run(drawn: &Drawn, text: &str) -> Point {
    drawn
        .runs
        .iter()
        .find(|(t, _)| t.contains(text))
        .unwrap_or_else(|| panic!("no run shows {text:?}: {:?}", drawn.runs))
        .1
}

#[test]
fn a_pill_draws_its_background_and_border_around_its_text() {
    let world = world(
        "A tag #pill[Higher] in a line.\n",
        "pill { background: #dde6ff; border: 1pt solid #3355aa; padding: 1pt 4pt; }\n",
    );
    let d = drawn(&world, "a");
    let fills: Vec<_> = d.shapes.iter().filter(|s| s.4).collect();
    assert_eq!(fills.len(), 1, "{:?}", d.shapes);
    // Four sides of border.
    assert_eq!(d.shapes.len(), 5, "{:?}", d.shapes);
    let (x0, y0, x1, y1, _, source) = *fills[0];
    let text = run(&d, "Higher");
    // The text starts inside the left border and padding, and the baseline
    // lies within the box.
    assert!((text.x.to_pt() - (x0 + 5.0)).abs() < 0.01, "{text:?} {x0}");
    assert!(y0 < text.y.to_pt() && text.y.to_pt() < y1);
    // The text after it, from the space after it, starts after the right
    // padding and border.
    let after = run(&d, "in a line");
    assert!((after.x.to_pt() - x1).abs() < 0.01, "{after:?} {x1}");
    // The shapes name the element, for the span map and the leak check.
    assert!(!source.is_detached());
    assert!(d.shapes.iter().all(|s| s.5 == source));
}

#[test]
fn padding_takes_room_in_the_line_but_not_height() {
    let plain = drawn(&world("A tag #pill[Higher] in a line.\n\nNext.\n", ""), "a");
    let padded = drawn(
        &world(
            "A tag #pill[Higher] in a line.\n\nNext.\n",
            "pill { padding: 6pt 4pt; border: 1pt solid; }\n",
        ),
        "a",
    );
    let shift = run(&padded, "in a line").x - run(&plain, "in a line").x;
    assert!((shift.to_pt() - 10.0).abs() < 0.01, "{shift:?}");
    // The lines are where they were: padding above and below does not make
    // a line taller.
    assert_eq!(run(&padded, "Next").y, run(&plain, "Next").y);
    assert_eq!(run(&padded, "A tag").y, run(&plain, "A tag").y);
}

const LONG: &str = "Some words #pill[highlighted across a line break, as a passage long \
                    enough to reach the end of the line and run on into the next one does] \
                    before the end.\n";

#[test]
fn a_box_broken_across_lines_is_sliced_or_cloned() {
    let sheet = "pill { background: #fff27a; border: 1pt solid; padding: 0pt 3pt; }\n";
    let sliced = drawn(&world(LONG, sheet), "a");
    let fills = sliced.shapes.iter().filter(|s| s.4).count();
    assert_eq!(fills, 2, "{:?}", sliced.shapes);
    // Top and bottom on each part, the left side only where it starts and
    // the right only where it ends.
    assert_eq!(sliced.shapes.len(), 2 + 4 + 2, "{:?}", sliced.shapes);

    let cloned = drawn(
        &world(
            LONG,
            &format!("{sheet}pill {{ box-decoration-break: clone; }}\n"),
        ),
        "a",
    );
    assert_eq!(cloned.shapes.len(), 2 + 4 + 4, "{:?}", cloned.shapes);
    // The second part starts with the box's padding and border, which a
    // sliced box leaves out.
    let second = |d: &Drawn| {
        d.shapes
            .iter()
            .filter(|s| s.4)
            .map(|s| s.0)
            .fold(f64::INFINITY, f64::min)
    };
    let next_line = |d: &Drawn| {
        let first = d.runs[0].1.y;
        d.runs
            .iter()
            .find(|(_, at)| at.y > first)
            .unwrap()
            .1
            .x
            .to_pt()
    };
    assert!((next_line(&sliced) - second(&sliced)).abs() < 0.01);
    assert!((next_line(&cloned) - second(&cloned) - 4.0).abs() < 0.01);
}

#[test]
fn the_spaces_at_a_box_s_ends_stay_outside_it() {
    let sheet = "pill { background: #dde6ff; }\n";
    let tight = drawn(&world("A #pill[tag] here.\n", sheet), "a");
    let spaced = drawn(&world("A #pill[ tag ] here.\n", sheet), "a");
    let width = |d: &Drawn| d.shapes.iter().map(|s| s.2 - s.0).next().unwrap();
    assert!((width(&tight) - width(&spaced)).abs() < 0.01);
}

#[test]
fn a_box_in_content_a_variant_hides_does_not_leak() {
    let world = world(
        "Shown #pill[always]. #in-variant(\"a\")[Only #pill[secret words in a box here] in a.]\n",
        "pill { background: #dde6ff; border: 1pt solid; }\n",
    );
    let a = drawn(&world, "a");
    let b = drawn(&world, "b");
    assert_eq!(a.shapes.iter().filter(|s| s.4).count(), 2);
    assert_eq!(b.shapes.iter().filter(|s| s.4).count(), 1);
    for variant in ["a", "b"] {
        let leaks = folio::check_leaks(
            &world,
            Target::Pdf,
            Some(&Name::new(variant).unwrap()),
            None,
        )
        .unwrap();
        assert!(leaks.is_empty(), "{variant}: {leaks:#?}");
    }
}

#[test]
fn nested_boxes_of_the_same_text_draw_the_outer_one_first() {
    let world = world(
        "A #pill[*bold*] word.\n",
        "pill { background: #dde6ff; padding: 0pt 4pt; }\n\
         strong { background: #fff27a; padding: 0pt 1pt; }\n",
    );
    let d = drawn(&world, "a");
    let fills: Vec<_> = d.shapes.iter().filter(|s| s.4).collect();
    assert_eq!(fills.len(), 2, "{:?}", d.shapes);
    let (outer, inner) = (fills[0], fills[1]);
    assert!(
        (inner.0 - outer.0 - 4.0).abs() < 0.01,
        "{outer:?} {inner:?}"
    );
    assert!(
        (outer.2 - inner.2 - 4.0).abs() < 0.01,
        "{outer:?} {inner:?}"
    );
    assert!((run(&d, "bold").x.to_pt() - inner.0 - 1.0).abs() < 0.01);
}

#[test]
fn a_box_around_a_formula_reaches_as_far_as_the_formula() {
    let sheet = "pill { background: #dde6ff; }\n";
    let text = drawn(&world("A #pill[x] here.\n", sheet), "a");
    let maths = drawn(
        &world("A #pill[$frac(frac(a, b^2), frac(c^2, d))$] here.\n", sheet),
        "a",
    );
    let height = |d: &Drawn| {
        let s = d.shapes.iter().find(|s| s.4).unwrap();
        s.3 - s.1
    };
    assert!(
        height(&maths) > height(&text) + 2.0,
        "{} {}",
        height(&maths),
        height(&text)
    );
}

/// Whether a shape of the first page curves: a rounded corner.
fn curved(world: &World) -> Vec<bool> {
    let name = Name::new("a").unwrap();
    let pages = folio::pages(world, Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    fn walk(fragment: &Fragment, out: &mut Vec<bool>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Shape { shape, .. } => out.push(
                    shape
                        .path
                        .0
                        .iter()
                        .any(|i| matches!(i, PathItem::CubicTo(..))),
                ),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, &mut out);
    out
}

#[test]
fn a_rounded_pill_draws_one_rounded_fill_and_outline() {
    let world = world(
        "A tag #pill[Higher] in a line.\n",
        "pill { background: #dde6ff; border: 1pt solid #3355aa; padding: 1pt 4pt; \
         border-radius: 50%; }\n",
    );
    let shapes = curved(&world);
    // The fill and one closed outline, both rounded.
    assert_eq!(shapes, vec![true, true]);
    // The text stands where a square pill's does.
    let square = drawn(
        &self::world(
            "A tag #pill[Higher] in a line.\n",
            "pill { background: #dde6ff; border: 1pt solid #3355aa; padding: 1pt 4pt; }\n",
        ),
        "a",
    );
    let round = drawn(&world, "a");
    assert_eq!(run(&round, "Higher"), run(&square, "Higher"));
}

#[test]
fn a_rounded_box_broken_across_lines_rounds_only_its_closed_sides() {
    let sheet = "pill { background: #fff27a; border: 1pt solid; padding: 0pt 3pt; \
                 border-radius: 4pt; }\n";
    let shapes = curved(&world(LONG, sheet));
    // Two fills, each rounded on the side its part closes, and the borders
    // of each part, which curve round its closed corners.
    assert!(shapes.len() >= 4, "{shapes:?}");
    assert!(shapes.iter().filter(|c| **c).count() >= 4, "{shapes:?}");
}

/// A pill in capitals (`text-transform`, D-1339-1) is as wide as the
/// capitals it shows: its box fits the cased text, and the text after it
/// starts at the box's end.
#[test]
fn a_pill_in_capitals_fits_its_capitals() {
    let sheet = "pill { background: #dde6ff; padding: 0pt 4pt; }\n";
    let plain = drawn(&world("A tag #pill[Higher] in a line.\n", sheet), "a");
    let upper = drawn(
        &world(
            "A tag #pill[Higher] in a line.\n",
            &format!("{sheet}pill {{ text-transform: uppercase; }}\n"),
        ),
        "a",
    );
    let width = |d: &Drawn| {
        let fill = d.shapes.iter().find(|s| s.4).expect("a background");
        (fill.0, fill.2)
    };
    let (x0, x1) = width(&upper);
    let (p0, p1) = width(&plain);
    // The capitals are wider than the small letters.
    assert!(x1 - x0 > p1 - p0 + 5.0, "{x0} {x1} {p0} {p1}");
    // The text, still as written, starts inside the padding, and the text
    // after the pill at its end.
    let text = run(&upper, "Higher");
    assert!((text.x.to_pt() - (x0 + 4.0)).abs() < 0.01, "{text:?} {x0}");
    let after = run(&upper, "in a line");
    assert!((after.x.to_pt() - x1).abs() < 0.01, "{after:?} {x1}");
}
