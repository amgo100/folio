//! Block trailers (SPEC §5.1, §5.2): an `align-end` trailer stands flush
//! with the end of the last line of its block's first paragraphs, a gap
//! after the text, or on a line of its own where it does not fit.

use folio::{Abs, Fragment, FragmentItem, Page, Point, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n";

/// A5 with 15mm margins, blocks set flush left, trailers in brackets.
const SHEET: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                     margin-inner: 15mm; margin-outer: 15mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 11pt; justify: false; }\n\
                     figure { align: start; }\n\
                     .t { trailer: align-end(\"[\" \"2\" \"]\"); }\n";

fn world(main: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

/// The glyph runs of a page, with their origins.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Point, String, Abs)>) {
    for (pos, item) in &fragment.items {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, p, out),
            FragmentItem::Text(run) => {
                let width = run
                    .glyphs
                    .iter()
                    .map(|g| g.x_advance.at(run.size))
                    .fold(Abs::zero(), |a, b| a + b);
                out.push((p, run.text.to_string(), width));
            }
            _ => {}
        }
    }
}

fn page_runs(world: &World) -> Vec<(Point, String, Abs)> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let page: &Page = &pages.pages[0];
    let mut out = Vec::new();
    runs(&page.fragment, Point::zero(), &mut out);
    out
}

#[test]
fn a_trailer_stands_flush_right_on_the_last_line() {
    let long = "Words in a longer text that fills several lines. ".repeat(3);
    let full = "x ".repeat(80);
    let world = world(&format!(
        "#figure(class: \"t\")[A short line.]\n\n#figure(class: \"t\")[{long}]\n\n\
         #figure(class: \"t\")[{full}]\n\n#figure[Plain.]\n"
    ));
    let runs = page_runs(&world);
    let trailers: Vec<&(Point, String, Abs)> =
        runs.iter().filter(|(_, t, _)| t.contains("[2]")).collect();
    assert_eq!(trailers.len(), 3, "{runs:?}");
    // Each ends at the right edge of the body.
    let right = Abs::mm(148.0 - 15.0);
    for (at, _, width) in &trailers {
        assert!(
            ((at.x + *width) - right).to_pt().abs() < 0.5,
            "{trailers:?}"
        );
    }
    // The first stands on its text's line, clear of the text.
    let short = runs
        .iter()
        .find(|(_, t, _)| t.starts_with("A short"))
        .unwrap();
    assert!((short.0.y - trailers[0].0.y).to_pt().abs() < 0.01);
    assert!(short.0.x + short.2 + Abs::pt(5.0) < trailers[0].0.x);
    // The third does not fit on its text's full last line: it stands on a
    // line of its own below.
    let last_x = runs
        .iter()
        .filter(|(_, t, _)| t.starts_with('x') && !t.contains('['))
        .map(|(p, _, _)| p.y)
        .fold(Abs::zero(), Abs::max);
    assert!(trailers[2].0.y >= last_x - Abs::pt(0.01), "{runs:?}");
    // A block without a trailer has none.
    assert_eq!(runs.iter().filter(|(_, t, _)| t.contains('[')).count(), 3);
    // Trailers are no longer reported as not laid out.
    let diagnostics = folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics;
    assert!(
        diagnostics
            .iter()
            .all(|d| !d.message.contains("block trailers")),
        "{diagnostics:?}"
    );
}

/// A body that starts with another block takes the trailer in a paragraph
/// of its own before it, flush right; the trailer's glyphs name its
/// element.
#[test]
fn a_body_that_starts_with_a_block_takes_the_trailer_first() {
    let world = world("#figure(class: \"t\")[#figure[Inner text.]]\n");
    let runs = page_runs(&world);
    let trailer = runs.iter().find(|(_, t, _)| t.contains("[2]")).unwrap();
    let inner = runs
        .iter()
        .find(|(_, t, _)| t.starts_with("Inner"))
        .unwrap();
    assert!(trailer.0.y < inner.0.y, "{runs:?}");
    let right = Abs::mm(148.0 - 15.0);
    assert!(
        ((trailer.0.x + trailer.2) - right).to_pt().abs() < 0.5,
        "{runs:?}"
    );
}

/// With `trailer-position: margin` a trailer stands past the end of the
/// line, a gap of an em after it, and takes no width there: the text
/// breaks as without one, and the trailer stays on its last line
/// (D-1343-1).
#[test]
fn a_trailer_hangs_in_the_margin() {
    let long = "Words in a longer text that fills several lines. ".repeat(3);
    let full = "x ".repeat(80);
    let main = format!(
        "#figure(class: \"t\")[A short line.]\n\n#figure(class: \"t\")[{long}]\n\n\
         #figure(class: \"t\")[{full}]\n\n#figure(class: \"t\")[- An item.]\n"
    );
    let hung = {
        let mut world = world(&main);
        let sheet = format!("{SHEET}.t {{ trailer-position: margin; }}\n");
        world.set_source("main.fsty", &sheet).unwrap();
        world
    };
    let plain = {
        let mut world = world(&main);
        let sheet = SHEET.replace(".t { trailer", ".none { trailer");
        world.set_source("main.fsty", &sheet).unwrap();
        world
    };
    let runs = page_runs(&hung);
    let trailers: Vec<&(Point, String, Abs)> =
        runs.iter().filter(|(_, t, _)| t.contains("[2]")).collect();
    assert_eq!(trailers.len(), 4, "{runs:?}");
    let right = Abs::mm(148.0 - 15.0) + Abs::pt(11.0);
    for (at, _, _) in &trailers {
        assert!((at.x - right).to_pt().abs() < 0.5, "{trailers:?}");
    }
    // The lines of text are those of the same blocks without a trailer; the
    // list has no text of the block's own, so its trailer stands above it.
    let texts = |runs: &[(Point, String, Abs)]| -> Vec<(i64, String)> {
        runs.iter()
            .filter(|(_, t, _)| !t.contains("[2]") && !t.contains("An item") && !t.contains('•'))
            .map(|(at, t, _)| {
                (
                    (at.y.to_pt() * 100.0).round() as i64,
                    t.trim_end_matches('\u{2003}').to_owned(),
                )
            })
            .filter(|(_, t)| !t.trim().is_empty())
            .collect()
    };
    assert_eq!(texts(&runs), texts(&page_runs(&plain)));
    // The third stands on its text's full last line.
    let last_x = runs
        .iter()
        .filter(|(_, t, _)| t.starts_with('x'))
        .map(|(p, _, _)| p.y)
        .fold(Abs::zero(), Abs::max);
    assert!((trailers[2].0.y - last_x).to_pt().abs() < 0.01, "{runs:?}");
    let found = folio::compile(&hung, Target::Pdf, None)
        .unwrap()
        .diagnostics;
    assert!(found.is_empty(), "{found:?}");
}

/// Text that runs right to left keeps its trailer after the gap.
#[test]
fn right_to_left_text_hangs_nothing() {
    let mut world = world("#figure(class: \"t\")[\u{5e9}\u{5dc}\u{5d5}\u{5dd}.]\n");
    let line = |world: &World| {
        let lines = folio::lines(world, Target::Pdf, None).unwrap().unwrap();
        lines.paragraphs[0].lines[0].width
    };
    let inside = line(&world);
    let sheet = format!("{SHEET}.t {{ trailer-position: margin; }}\n");
    world.set_source("main.fsty", &sheet).unwrap();
    assert_eq!(line(&world), inside);
}

/// A text that ends right to left keeps its trailer too, which the line's
/// order would set before that end.
#[test]
fn text_that_ends_right_to_left_hangs_nothing() {
    let mut world = world("#figure(class: \"t\")[Translate \u{5e9}\u{5dc}\u{5d5}\u{5dd}]\n");
    let inside = page_runs(&world);
    let sheet = format!("{SHEET}.t {{ trailer-position: margin; }}\n");
    world.set_source("main.fsty", &sheet).unwrap();
    assert_eq!(page_runs(&world), inside);
}

/// Beside a float on the right, a trailer still hangs in the margin.
#[test]
fn a_trailer_hangs_past_a_float_beside_its_text() {
    let mut world = world(
        "#figure(class: \"w\")[Beside.]\n\n#figure(class: \"t\")[Short text.]\n\n\
         Text after it, long enough to stand beside the float as well.\n",
    );
    let sheet = format!(
        "{SHEET}figure {{ placement: here; }}\n.w {{ placement: wrap; side: right; width: 40mm; \
         min-height: 30mm; }}\n.t {{ trailer-position: margin; }}\n"
    );
    world.set_source("main.fsty", &sheet).unwrap();
    let runs = page_runs(&world);
    let (at, ..) = runs.iter().find(|(_, t, _)| t.contains("[2]")).unwrap();
    let right = Abs::mm(148.0 - 15.0) + Abs::pt(11.0);
    assert!((at.x - right).to_pt().abs() < 0.5, "{runs:?}");
}

/// The marks stay on the line of a text that ends in a formula too wide
/// for it.
#[test]
fn a_trailer_stays_on_a_line_that_a_formula_overfills() {
    let formula = "a + ".repeat(60);
    let mut world = world(&format!("#figure(class: \"t\")[Show $\"{formula}b\"$]\n"));
    let sheet = format!("{SHEET}.t {{ trailer-position: margin; }}\n");
    world.set_source("main.fsty", &sheet).unwrap();
    let lines = |world: &World| {
        let lines = folio::lines(world, Target::Pdf, None).unwrap().unwrap();
        lines.paragraphs[0].lines.len()
    };
    let hung = lines(&world);
    world
        .set_source(
            "main.fsty",
            &SHEET.replace(".t { trailer", ".none { trailer"),
        )
        .unwrap();
    assert_eq!(hung, lines(&world));
}
