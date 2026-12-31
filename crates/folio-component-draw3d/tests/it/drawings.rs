//! Drawings built with `folio` (SPEC §13.11): what hides what, the lines
//! that are dashed, the room a drawing takes, and its problems.

use folio::{FragmentItem, Target, World};
use folio_component::{Fragment, Point, Shape};

pub(super) fn world(styles: &str, text: &str) -> World {
    let mut world = World::new(
        "[components]\ndraw3d = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
         compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"s.fsty\"]\n",
    )
    .unwrap();
    world.set_source("s.fsty", styles).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// What a page draws: its text and its shapes, each with its place, in the
/// order they are painted.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Drawn {
    pub(super) texts: Vec<(String, Point)>,
    pub(super) shapes: Vec<(Point, Shape)>,
}

impl Drawn {
    pub(super) fn of(fragment: &Fragment) -> Self {
        let mut out = Self::default();
        out.collect(fragment, Point::default());
        out
    }

    fn collect(&mut self, fragment: &Fragment, at: Point) {
        for (pos, item) in fragment.items.iter() {
            let at = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(inner) => self.collect(inner, at),
                FragmentItem::Text(run) if !run.text.trim().is_empty() => {
                    self.texts.push((run.text.to_string(), at));
                }
                FragmentItem::Shape { shape, .. } => self.shapes.push((at, shape.clone())),
                _ => {}
            }
        }
    }

    /// How many lines it draws that are solid, and how many dashed.
    fn lines(&self) -> (usize, usize) {
        let strokes: Vec<bool> = self
            .shapes
            .iter()
            .filter_map(|(_, shape)| shape.stroke.as_ref())
            .map(|stroke| stroke.dash.is_some())
            .collect();
        let dashed = strokes.iter().filter(|dashed| **dashed).count();
        (strokes.len() - dashed, dashed)
    }

    /// How many shapes it fills.
    fn fills(&self) -> usize {
        self.shapes.iter().filter(|(_, s)| s.fill.is_some()).count()
    }
}

fn drawn(styles: &str, drawing: &str) -> Drawn {
    let world = world(styles, drawing);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(problems(styles, drawing), Vec::<String>::new());
    Drawn::of(&pages.pages[0].fragment)
}

fn problems(styles: &str, drawing: &str) -> Vec<String> {
    let compiled = folio::compile(&world(styles, drawing), Target::Pdf, None).unwrap();
    let messages = compiled.diagnostics.iter();
    messages.map(|d| d.message.to_string()).collect()
}

const OPEN: &str = ".open { fill: none; }";

#[test]
fn a_solid_shows_the_faces_that_face_the_reader() {
    let cuboid = "#draw3d(alt: \"A\")[#cuboid((0, 0, 0), (2, 3, 1))]";
    let drawing = drawn("", cuboid);
    assert_eq!(drawing.fills(), 3);
    assert_eq!(drawing.lines(), (1, 0), "its hidden edges are not drawn");
    // From above, one.
    let above = cuboid.replace("alt", "elevation: 90, alt");
    assert_eq!(drawn("", &above).fills(), 1);
}

#[test]
fn the_edges_at_the_back_of_an_open_solid_are_dashed() {
    let open = "#draw3d(alt: \"A\")[#cuboid((0, 0, 0), (2, 3, 1), class: \"open\")]";
    assert_eq!(drawn(OPEN, open).lines(), (1, 1));
    // Set on the drawing, it holds for all of it.
    for subject in ["cuboid", "draw3d"] {
        let none = format!("{OPEN} {subject} {{ hidden-lines: none; }}");
        assert_eq!(drawn(&none, open).lines(), (1, 0));
    }
}

#[test]
fn a_line_behind_a_solid_is_cut_and_dashed_where_a_rule_says() {
    // Seen along `x`: the line goes behind the cuboid and out again.
    let text = "#draw3d(azimuth: 0, elevation: 0, alt: \"A\")[
        #cuboid((0, 0, 0), (1, 1, 1))
        #curve(((-1, -1, 0.5), (-1, 2, 0.5)))
    ]";
    assert_eq!(drawn("", text).lines(), (2, 0));
    let dashed = "curve { hidden-lines: dashed; }";
    assert_eq!(drawn(dashed, text).lines(), (2, 1));
}

#[test]
fn a_nearer_solid_is_painted_over_a_farther_one_however_they_are_written() {
    let near = "#cuboid((3, 0, 0), (4, 1, 1), class: \"near\")";
    let far = "#sphere((0, 0.5, 0.5), 0.5, class: \"far\")";
    let styles = ".near { fill: #ff0000; shading: 0; } .far { fill: #0000ff; shading: 0; }";
    for solids in [[near, far], [far, near]] {
        let text = format!(
            "#draw3d(azimuth: 0, elevation: 10, alt: \"A\")[{}]",
            solids.join("\n")
        );
        let drawing = drawn(styles, &text);
        let mut fills = drawing.shapes.iter().filter_map(|(_, s)| s.fill.clone());
        let last = format!("{:?}", fills.next_back().unwrap());
        assert!(last.contains("r: 255"), "{last}");
    }
}

#[test]
fn a_drawing_that_turns_takes_the_same_room_from_every_side() {
    let size = |rotate: bool, azimuth: i32| {
        let text = format!(
            "#draw3d(rotate: {rotate}, azimuth: {azimuth}, unit: 1cm, alt: \"A\")[
              #cuboid((0, 0, 0), (1, 5, 1))
            ]\n\nAfter."
        );
        let texts = drawn("", &text).texts;
        texts.last().unwrap().1.y
    };
    // What stands under a drawing seen flat from the side and from its end.
    assert_eq!(size(true, 0), size(true, 77));
    assert_ne!(size(false, 0), size(false, 77));
}

#[test]
fn a_label_is_drawn_where_it_is_given() {
    let text = "#draw3d(alt: \"A\")[
        #vector((0, 0, 0), (1, 1, 1), label: [Force])
        #vector((0, 0, 0), (1, -1, 1))
        #axes(labels: none)
    ]";
    let texts = drawn("", text).texts;
    let words: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(words, ["Force"]);
}

#[test]
fn what_is_wrong_with_a_child_is_said_at_the_child() {
    let said = |child: &str| {
        let text = format!("#draw3d(alt: \"A\")[#spot((0, 0, 0))\n{child}]");
        problems("", &text).join("\n")
    };
    for (child, part) in [
        ("#vector((0, 0), (1, 1, 1))", "`from` is a point in space"),
        ("#vector((1, 1, 1), (1, 1, 1))", "ends somewhere else"),
        ("#sphere((0, 0, 0), -1)", "`radius` is a number above 0"),
        ("#cuboid((0, 0, 0), (1, 1, 0))", "two opposite corners"),
        (
            "#face(((0, 0, 0), (1, 0, 0), (2, 0, 0)))",
            "not in one line",
        ),
        (
            "#face(((0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 1)))",
            "in one plane",
        ),
        ("#curve()", "a curve has `points`"),
        (
            "#surface((x, y) => (x, y), x: (0, 1), y: (0, 1))",
            "to its height",
        ),
        (
            "#surface((x, y) => x, x: (0, 1), y: (0, 1), squares: 500)",
            "from 1 to",
        ),
    ] {
        let found = said(child);
        assert!(found.contains(part), "{child}: {found}");
    }
}

#[test]
fn a_function_that_fails_is_reported_once() {
    let text = "#draw3d(alt: \"A\")[#curve(fn: t => nothing(t), domain: (0, 1))]";
    assert_eq!(problems("", text).len(), 1, "{:?}", problems("", text));
}
