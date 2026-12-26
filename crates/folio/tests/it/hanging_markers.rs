//! Hanging markers (SPEC §4.5, #1332): `marker-position: hanging <length>`
//! sets an element's marker at the start of a gutter that starts its box,
//! with its text, and every line after its first, after the gutter.

use folio::{Fragment, FragmentItem, Target, World};
use folio_component::Point;

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["styles/main.fsty"]
"#;

/// The body starts 72pt from the page's left edge.
const PAGE: &str = "page { page-size: (300pt, 400pt); margin-inner: 72pt; margin-outer: 72pt; }\n\
    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
    list, enum { padding-start: 0; }\n";

const LEFT: f64 = 72.0;

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("main.fol", main).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world
}

/// Each glyph run the first page draws: its text and where it starts.
fn runs(world: &World) -> Vec<(String, Point)> {
    fn walk(fragment: &Fragment, at: Point, out: &mut Vec<(String, Point)>) {
        for (pos, item) in &fragment.items {
            let origin = at + *pos;
            match item {
                FragmentItem::Group(group) => walk(group, origin, out),
                FragmentItem::Text(run) => out.push((run.text.to_string(), origin)),
                _ => {}
            }
        }
    }
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:#?}",
        compiled.diagnostics
    );
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, Point::zero(), &mut out);
    out
}

/// Where the run that starts with `text` starts, from the body's left.
fn at(runs: &[(String, Point)], text: &str) -> (f64, f64) {
    let p = runs
        .iter()
        .find(|(t, _)| t.starts_with(text))
        .unwrap_or_else(|| panic!("no run starts with {text:?}: {runs:?}"))
        .1;
    (p.x.to_pt() - LEFT, p.y.to_pt())
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

const LONG: &str = "A ball is thrown upwards from the edge of a cliff and lands in the sea \
    below it some seconds later.";

#[test]
fn a_hanging_number_starts_the_gutter_and_its_text_and_lines_follow_it() {
    let w = world(
        &format!("+ {LONG}\n+ Two\n"),
        "enum-item { marker-position: hanging 20pt; }\n",
    );
    let r = runs(&w);
    let (marker, base) = at(&r, "1.");
    let (text, text_base) = at(&r, "A ball");
    assert!(close(marker, 0.0), "{r:?}");
    assert!(close(text, 20.0), "{r:?}");
    assert!(close(base, text_base));
    let (two, two_base) = at(&r, "2.");
    // The wrapped line starts where the text does, not under the number.
    let wrapped: Vec<f64> = r
        .iter()
        .filter(|(_, p)| p.y.to_pt() > base + 1.0 && p.y.to_pt() < two_base - 1.0)
        .map(|(_, p)| p.x.to_pt() - LEFT)
        .collect();
    assert!(!wrapped.is_empty() && close(wrapped[0], 20.0), "{r:?}");
    let (two_text, _) = at(&r, "Two");
    assert!(close(two, 0.0) && close(two_text, 20.0), "{r:?}");
}

#[test]
fn a_marker_wider_than_its_gutter_pushes_only_its_first_line() {
    let w = world(
        &format!("+ {LONG}\n"),
        "enum-item { marker-position: hanging 2pt; }\n",
    );
    let r = runs(&w);
    let (marker, base) = at(&r, "1.");
    let (text, _) = at(&r, "A ball");
    assert!(close(marker, 0.0), "{r:?}");
    // After the number and its space.
    assert!(text > 5.0, "{r:?}");
    let wrapped = r
        .iter()
        .filter(|(_, p)| p.y.to_pt() > base + 1.0)
        .map(|(_, p)| p.x.to_pt() - LEFT)
        .fold(f64::INFINITY, f64::min);
    assert!(close(wrapped, 2.0), "{r:?}");
}

#[test]
fn hanging_alone_takes_a_gutter_of_one_and_a_half_ems() {
    let w = world("+ One\n", "enum-item { marker-position: hanging; }\n");
    let r = runs(&w);
    assert!(close(at(&r, "1.").0, 0.0), "{r:?}");
    assert!(close(at(&r, "One").0, 15.0), "{r:?}");
}

#[test]
fn nested_items_hang_in_their_own_gutters() {
    let w = world(
        "+ Outer\n  + Inner\n",
        "enum-item { marker-position: hanging 20pt; }\n",
    );
    let r = runs(&w);
    assert!(close(at(&r, "1.").0, 0.0), "{r:?}");
    assert!(close(at(&r, "Outer").0, 20.0), "{r:?}");
    assert!(close(at(&r, "(a)").0, 20.0), "{r:?}");
    assert!(close(at(&r, "Inner").0, 40.0), "{r:?}");
}

#[test]
fn a_marker_hangs_beside_a_display() {
    let w = world(
        "+ $ x = 1 $\n+ Text\n",
        "enum-item { marker-position: hanging 20pt; }\nmath { align: start; }\n",
    );
    let r = runs(&w);
    let (marker, _) = at(&r, "1.");
    assert!(close(marker, 0.0), "{r:?}");
    // The formula stays in the item's content, after the gutter.
    let formula = r
        .iter()
        .filter(|(t, _)| !t.starts_with("1.") && !t.starts_with("2.") && !t.starts_with("Text"))
        .map(|(_, p)| p.x.to_pt() - LEFT)
        .fold(f64::INFINITY, f64::min);
    assert!(formula >= 20.0 - 0.01, "{r:?}");
    assert!(
        close(at(&r, "2.").0, 0.0) && close(at(&r, "Text").0, 20.0),
        "{r:?}"
    );
}

#[test]
fn inside_markers_stay_in_the_line() {
    let w = world("+ One\n", "enum-item { marker-position: inside; }\n");
    let r = runs(&w);
    // The text follows the number and its space, in no gutter.
    assert!(close(at(&r, "1.").0, 0.0), "{r:?}");
    let text = at(&r, "One").0;
    assert!(text > 5.0 && text < 15.0, "{r:?}");
}

/// The parts of a Word or PowerPoint build, by name.
fn office(main: &str, sheet: &str, target: Target) -> Vec<(String, String)> {
    use std::io::{Cursor, Read};
    let w = world(main, sheet);
    let compiled = folio::compile(&w, target, None).unwrap();
    let bytes = compiled.output.expect("a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap_or_default().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect()
}

fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts.iter().find(|(n, _)| n == name).unwrap().1
}

#[test]
fn word_hangs_the_number_in_the_gutter_with_a_tab() {
    let parts = office(
        "+ One\n  + Inner\n",
        "enum-item { marker-position: hanging 20pt; }\n",
        Target::Docx,
    );
    let document = part(&parts, "word/document.xml");
    // 20pt is 400 twentieths: the outer item's text at 400, hanging 400;
    // the inner item's at 800, as Folio sets them.
    assert!(
        document.contains(r#"<w:ind w:start="400" w:hanging="400"/>"#)
            || document.contains(r#"<w:ind w:left="400" w:hanging="400"/>"#),
        "{document}"
    );
    assert!(
        document.contains(r#"w:hanging="400"/>"#) && document.contains(r#""800""#),
        "{document}"
    );
    // The label is a list's, followed by a tab (Word's default suffix).
    let numbering = part(&parts, "word/numbering.xml");
    assert!(!numbering.contains(r#"<w:suff "#), "{numbering}");
}

#[test]
fn powerpoint_hangs_the_number_back_from_where_the_text_starts() {
    let parts = office(
        "#slide[\n+ One\n+ Two\n]\n",
        "enum-item { marker-position: hanging 20pt; }\n",
        Target::Pptx,
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    // 20pt is 254,000 EMU.
    assert!(
        slide.contains(r#"marL="254000" indent="-254000""#),
        "{slide}"
    );
}

#[test]
fn right_to_left_items_keep_their_markers_in_the_line_and_no_gutter() {
    let hung = world(
        "+ One\n",
        "enum { lang: \"he\"; }\nenum-item { marker-position: hanging 20pt; }\n",
    );
    let inside = world("+ One\n", "enum { lang: \"he\"; }\n");
    let text = folio::text(&hung, Target::Pdf, None).unwrap().unwrap();
    assert!(text.paragraphs.iter().all(|p| p.hang.is_none()));
    assert_eq!(runs(&hung), runs(&inside));
}

#[test]
fn an_element_with_a_template_has_no_gutter() {
    // The template says where the number stands (D-1924-1).
    let left = |template: &str| {
        let w = world(
            "#element task() {\n  kind: block\n  body: blocks\n  counter: auto\n}\n\n\
             #task[Alpha]\n",
            &format!(
                "task {{ numbering: \"1\"; marker-position: hanging 20pt; }}\n\
                 task > grid > cell {{ padding: 0pt; }}\n\
                 render task {{ {template} }}\n"
            ),
        );
        at(&runs(&w), "Alpha").0
    };
    assert!(close(
        left("body: grid(counter(), slot(), columns: 30pt 1fr);"),
        30.0
    ));
    // Nor one that shows no number, as no marker is set.
    assert!(close(left("body: box(slot());"), 0.0));
    // A backdrop alone leaves the content, and its gutter, as they are.
    let backdrop = "backdrop: shape(rect((0%, 0%), (0% + 6pt, 100%)));";
    assert!(close(left(backdrop), 20.0));
}

#[test]
fn a_placeholder_for_an_element_with_a_template_keeps_the_gutter() {
    // No template shows it, and its marker is set beside the text (D-1924-1).
    let w = world(
        "#element task() {\n  kind: block\n  body: blocks\n  counter: auto\n}\n\n\
         #task[Alpha]\n",
        "task { numbering: \"1\"; marker-position: hanging 20pt;\n\
               display: placeholder(\"Withheld\"); }\n\
         render task { body: grid(counter(), slot(), columns: 30pt 1fr); }\n",
    );
    assert!(close(at(&runs(&w), "Withheld").0, 20.0));
}
