//! Blocks aligned in the body's width (`align-box: body`, SPEC §7.2,
//! D-1646-1), whatever the blocks around them are indented by.

use folio::{Abs, Diagnostic, Fragment, FragmentItem, Page, Point, Target, World};

/// A5 with 15mm margins: a body of 118mm, from 15mm.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

const DECLS: &str = "#element chip() {\n  kind: block\n  body: inline\n}\n\n\
                     #element part() {\n  kind: block\n  body: blocks\n}\n\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world
        .set_source("main.fol", &format!("{DECLS}{text}"))
        .unwrap();
    world
}

fn first_page(world: &World) -> Page {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    pages.pages[0].clone()
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// The left edge and width of each shape of a fragment and its
/// descendants, in page coordinates.
fn shapes(fragment: &Fragment, at: Point, out: &mut Vec<(Abs, Abs)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => shapes(group, here, out),
            FragmentItem::Shape { shape, .. } => {
                // The crate's path types are not re-exported: read the
                // points from their debug form (`x: 12.5pt`).
                let debug = format!("{:?}", shape.path);
                let xs: Vec<f64> = debug
                    .split("x: ")
                    .skip(1)
                    .map(|rest| rest[..rest.find("pt").unwrap()].parse().unwrap())
                    .collect();
                let max = xs.iter().copied().fold(f64::MIN, f64::max);
                let min = xs.iter().copied().fold(f64::MAX, f64::min);
                out.push((here.x + Abs::pt(min), Abs::pt(max - min)));
            }
            _ => {}
        }
    }
}

/// The boxes of the backgrounds on the first page, top to bottom.
fn backgrounds(style: &str, text: &str) -> Vec<(Abs, Abs)> {
    let page = first_page(&world(style, text));
    let mut out = Vec::new();
    shapes(&page.fragment, Point::zero(), &mut out);
    out
}

/// A part indented by 20mm, and a chip whose box is drawn.
const PART: &str = "part { padding: 0pt 5mm 0pt 20mm; }\nchip { background: #eee; }\n";

const TEXT: &str = "#part[\n  Before.\n\n  #chip[Chip]\n\n  After.\n]\n";

/// The boxes, in millimetres from the left of the body, and their widths.
fn boxes(style: &str, text: &str) -> Vec<(f64, f64)> {
    backgrounds(&format!("{PART}{style}"), text)
        .into_iter()
        .map(|(x, w)| (x.to_pt() * 25.4 / 72.0 - 15.0, w.to_pt() * 25.4 / 72.0))
        .collect()
}

fn near(found: &[(f64, f64)], expected: &[(f64, f64)]) {
    let close = found.len() == expected.len()
        && found
            .iter()
            .zip(expected)
            .all(|(a, b)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01);
    assert!(close, "{found:?} is not {expected:?}");
}

#[test]
fn a_block_spans_the_body_and_not_its_parent() {
    near(&boxes("", TEXT), &[(20.0, 93.0)]);
    near(&boxes("chip { align-box: parent; }", TEXT), &[(20.0, 93.0)]);
    near(&boxes("chip { align-box: body; }", TEXT), &[(0.0, 118.0)]);
}

#[test]
fn width_and_align_are_of_the_body() {
    let at = |align: &str| {
        boxes(
            &format!("chip {{ align-box: body; width: 50%; align: {align}; }}"),
            TEXT,
        )
    };
    near(&at("start"), &[(0.0, 59.0)]);
    near(&at("center"), &[(29.5, 59.0)]);
    near(&at("end"), &[(59.0, 59.0)]);
}

#[test]
fn it_does_not_inherit_and_keeps_its_place() {
    // The part takes it, the chip in it does not.
    let nested = "#part[\n  #part[\n    #chip[Chip]\n  ]\n]\n";
    near(
        &boxes("part > part { align-box: body; }", nested),
        &[(20.0, 93.0)],
    );
    let lines = |style: &str| {
        let page = first_page(&world(&format!("{PART}{style}"), TEXT));
        let mut out = Vec::new();
        texts(&page.fragment, Point::zero(), &mut out);
        out
    };
    let (parent, body) = (lines(""), lines("chip { align-box: body; }"));
    let words = |lines: &[(String, f64, f64)]| -> Vec<(String, f64)> {
        lines.iter().map(|(t, _, y)| (t.clone(), *y)).collect()
    };
    assert_eq!(words(&parent), words(&body));
    assert!((parent[1].1 - body[1].1 - Abs::mm(20.0).to_pt()).abs() < 0.01);
    assert_eq!(parent[2], body[2]);
}

/// The runs of a page with where they start.
fn texts(fragment: &Fragment, at: Point, out: &mut Vec<(String, f64, f64)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => texts(group, here, out),
            FragmentItem::Text(run) => {
                out.push((run.text.to_string(), here.x.to_pt(), here.y.to_pt()));
            }
            _ => {}
        }
    }
}

#[test]
fn in_a_cell_the_body_is_the_cell() {
    let text = "#grid(column-tracks: (1fr, 1fr))[\n  #cell[\n    #part[\n      #chip[Chip]\n    ]\n  ]\n  #cell[Beside]\n]\n";
    let style = "grid { column-gap: 0pt; } cell { padding: 0pt; border: none; }\n";
    // The grid's rules are as wide as the body.
    let mut found = boxes(&format!("{style}chip {{ align-box: body; }}"), text);
    found.retain(|(_, width)| *width < 100.0);
    near(&found, &[(0.0, 59.0)]);
}

#[test]
fn a_space_measures_the_content_at_the_bodys_width() {
    // Text of one line in the body and of two in the part: the space that
    // hides it is as tall as the lines it hides.
    let text = "#part[\n  #part[#chip[This text is a little longer than the part is wide, so in it, it takes two lines.]]\n\n  After.\n]\n";
    let y = |style: &str| {
        let page = first_page(&world(&format!("{PART}{style}"), text));
        let mut out = Vec::new();
        texts(&page.fragment, Point::zero(), &mut out);
        out.iter().find(|(t, ..)| t == "After.").unwrap().2
    };
    for of in ["parent", "body"] {
        let chip = format!("chip {{ align-box: {of}; }}\n");
        let shown = y(&chip);
        let hidden = y(&format!("{chip}part > part {{ display: hidden; }}"));
        assert!((shown - hidden).abs() < 0.01, "{of}: {shown} {hidden}");
    }
    assert!(y("chip { align-box: body; }") < y("") - 5.0);
}

#[test]
fn word_leaves_the_indents_of_the_lists_around_it() {
    let text = "- Item\n\n  #chip[Chip]\n\n  After.\n";
    let document = |style: &str| {
        let world = world(style, text);
        let output = folio::compile(&world, Target::Docx, None)
            .unwrap()
            .output
            .unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(output.to_vec())).unwrap();
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut xml)
            .unwrap();
        xml
    };
    let paragraph = |xml: &str| {
        let end = xml.find("Chip").unwrap();
        xml[xml[..end].rfind("<w:p>").unwrap()..end].to_owned()
    };
    assert!(paragraph(&document("")).contains("<w:ind"));
    let xml = document("chip { align-box: body; }");
    assert!(!paragraph(&xml).contains("<w:ind"), "{xml}");
}
