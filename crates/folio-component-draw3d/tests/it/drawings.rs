//! Drawings built with `folio` (SPEC §13.11): what hides what, the lines
//! that are dashed, the room a drawing takes, and its problems.

use folio::{FragmentItem, Target, World};
use folio_component::{FillRule, Fragment, Point, Shape};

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
        ("#curve(domain: (0, 1))", "a curve has `points`"),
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
fn what_is_wrong_with_the_drawing_is_said_at_it() {
    for (field, part) in [
        ("elevation: 120", "from `-90deg` to `90deg`"),
        ("azimuth: \"left\"", "`azimuth` is an angle"),
        ("unit: 2em", "depends on no font size"),
        ("unit: 0pt", "`unit` is a length above 0"),
        ("center: (0, 1)", "`center` is a point"),
    ] {
        let text = format!("#draw3d({field}, alt: \"A\")[#spot((0, 0, 0))]");
        let found = problems("", &text).join("\n");
        assert!(found.contains(part), "{field}: {found}");
    }
}

#[test]
fn a_solid_that_is_seen_through_stands_behind_a_face() {
    let text = "#draw3d(azimuth: 0, elevation: 0, alt: \"A\")[
        #cuboid((0, 0, 0), (1, 1, 1), class: \"glass\")
        #face(((5, -2, -2), (5, 3, -2), (5, 3, 3), (5, -2, 3)), class: \"wall\")
    ]";
    let styles = ".glass { fill: #0000ff80; } .wall { fill: #ff0000; }";
    assert_eq!(drawn(styles, text).fills(), 1);
    // And over what is behind it.
    assert_eq!(drawn(styles, &text.replace("5,", "-5,")).fills(), 2);
}

#[test]
fn a_piece_that_folds_over_itself_is_filled_where_it_does() {
    let text = "#draw3d(azimuth: -90, elevation: 10, alt: \"A\")[
        #surface((x, y) => if x + y == 0 { 1 } else { 0 }, x: (0, 1), y: (0, 1), squares: 1)
    ]";
    let drawing = drawn("", text);
    let filled = drawing.shapes.iter().find(|(_, s)| s.fill.is_some());
    assert_eq!(filled.unwrap().1.fill_rule, FillRule::NonZero);
}

#[test]
fn a_solid_of_one_variant_keeps_its_look_and_hides_nothing() {
    let mut world = world("", "");
    world
        .set_manifest(
            "[components]\ndraw3d = {}\n\n[project]\nentry = \"main.fol\"\n\
             edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\n\n\
             [variants.a]\ntargets = [\"pdf\"]\n\n[variants.b]\ntargets = [\"pdf\"]\n\n\
             [numbering-groups.all]\nvariants = [\"a\", \"b\"]\nshared-counters = []\n",
        )
        .unwrap();
    let text = "#draw3d(azimuth: 0, elevation: 5, alt: \"A\")[
        #in-variant(\"b\")[#cuboid((0, 0, 0), (1, 1, 1))]
        #curve(((-1, -1, 0.5), (-1, 2, 0.5)))
    ]";
    world.set_source("main.fol", text).unwrap();
    let lines = |variant: &str| {
        let variant = folio::Name::new(variant).unwrap();
        let pages = folio::pages(&world, Target::Pdf, Some(&variant));
        Drawn::of(&pages.unwrap().unwrap().pages[0].fragment).lines()
    };
    // The curve is whole in both, under the cuboid's fill in one.
    assert_eq!(lines("a").1, 0);
    assert_eq!(lines("b").1, 0);
}

#[test]
fn an_axis_is_named_by_a_letter_or_a_word() {
    let text = "#draw3d(alt: \"A\")[#axes(labels: (\"Re\", \"Im\", \"t\"))]";
    let texts = drawn("", text).texts;
    let words: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(words, ["Re", "Im", "\u{1d461}"]);
}

#[test]
fn a_function_that_fails_is_reported_once() {
    let text = "#draw3d(alt: \"A\")[#curve(fn: t => nothing(t), domain: (0, 1))]";
    assert_eq!(problems("", text).len(), 1, "{:?}", problems("", text));
}

#[test]
fn a_line_is_hidden_where_the_pieces_of_a_body_meet() {
    // Under a flat surface seen from above: along its grid, across it, and
    // along the diagonals of its squares. Its own lines stay.
    let surface = "#surface((x, y) => 0, x: (-2, 2), y: (-2, 2), squares: 4)";
    let text = |more: &str| format!("#draw3d(elevation: 60, alt: \"A\")[{surface}{more}]");
    let alone = drawn("", &text(""));
    for (from, to) in [
        // Straight under a line of the grid as it is seen from there.
        ("(-1.5, 0.3, -0.5)", "(1.5, 0.3, -0.5)"),
        ("(-1.2, -1.2, -0.3)", "(1.2, 1.1, -0.3)"),
        ("(0, -1.5, -0.001)", "(0, 1.5, -0.001)"),
        ("(-1.5, -1.5, -0.001)", "(1.5, 1.5, -0.001)"),
    ] {
        let under = drawn("", &text(&format!("#curve(({from}, {to}))")));
        assert_eq!(under.lines(), alone.lines(), "{from} to {to}");
    }
    // Seen from straight above, the lines are exactly under the seams.
    let above = |more: &str| text(more).replace("60", "90");
    let alone = drawn("", &above(""));
    let along = "#curve(((0, -1.5, -1), (0, 1.5, -1)))#curve(((-1, -1, -1), (1, 1, -1)))";
    assert_eq!(drawn("", &above(along)).lines(), alone.lines());
}

#[test]
fn a_label_goes_with_what_it_names() {
    let text = "#draw3d(azimuth: 0, elevation: 0, alt: \"A\")[
        #cuboid((0, 0, 0), (1, 1, 1))
        #spot((-1, 0.5, 0.5), label: [P])
        #vector((-1, 0.2, 0.5), (-1, 0.8, 0.5), label: [V])
        #vector((-1, 0.5, 0.2), (-1, 0.5, 2), label: [W], label-at: 0.1)
    ]";
    let names = |styles: &str| {
        let texts = drawn(styles, text).texts;
        texts.into_iter().map(|(text, _)| text).collect::<Vec<_>>()
    };
    assert_eq!(names(""), ["W"], "some of it is seen");
    // One that goes into the solid from its surface leaves only a trace.
    let into = "#draw3d(elevation: 60, alt: \"A\")[
        #cuboid((0, 0, 0), (1, 1, 1))
        #cylinder((3, 0, 0), (3, 0, 1), 0.5)
        #vector((0.5, 0.5, 1), (0.5, 0.5, 0.2), label: [F])
        #vector((3, 0, 1), (3, 0, 0.2), label: [G])
    ]";
    assert_eq!(drawn("", into).texts, []);
    let dashed = "spot, vector { hidden-lines: dashed; }";
    assert_eq!(names(dashed), ["P", "V", "W"]);
}

#[test]
fn a_vector_seen_end_on_has_no_head_and_no_label() {
    let text = |to: &str| {
        format!(
            "#draw3d(azimuth: 0, elevation: 0, alt: \"A\")[#vector((0, 0, 0), {to}, label: [F])#spot((0, 1, 0))]"
        )
    };
    let across = drawn("", &text("(0, 0, 1)"));
    let end_on = drawn("", &text("(1, 0, 0)"));
    assert_eq!(end_on.fills(), across.fills() - 1);
    assert_eq!((across.texts.len(), end_on.texts.len()), (1, 0));
}
