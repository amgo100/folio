//! Blocks aligned in the body's width (`align-box: body`, SPEC §7.2,
//! D-1646-1), whatever the blocks around them are indented by.

use folio::{Abs, Fragment, FragmentItem, Page, Point, Target, World};

/// A5 with 15mm margins: a body of 118mm, from 15mm.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

const DECLS: &str = "#element chip() {\n  kind: block\n  body: inline\n}\n\n\
                     #element part() {\n  kind: block\n  body: blocks\n}\n\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [components]\nmulticol = {}\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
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
        part_of(&world, Target::Docx, "word/document.xml")
    };
    let paragraph = |xml: &str| {
        let end = xml.find("Chip").unwrap();
        xml[xml[..end].rfind("<w:p>").unwrap()..end].to_owned()
    };
    assert!(paragraph(&document("")).contains("<w:ind"));
    let xml = document("chip { align-box: body; }");
    assert!(!paragraph(&xml).contains("<w:ind"), "{xml}");
}

#[test]
fn a_word_list_that_hangs_leaves_the_lists_around_it() {
    let style = "list-item { marker-position: hanging 8mm; }\n";
    let text = "- Outer\n\n  #part[\n    - Inner\n  ]\n";
    let start = |more: &str| {
        let world = world(&format!("{style}{more}"), text);
        let xml = part_of(&world, Target::Docx, "word/document.xml");
        let end = xml.find("Inner").unwrap();
        let paragraph = &xml[xml[..end].rfind("<w:p>").unwrap()..end];
        let at = paragraph.find("w:start=\"").or(paragraph.find("w:left=\""));
        let value = paragraph[at.unwrap()..].split('"').nth(1).unwrap();
        value.parse::<i32>().unwrap()
    };
    // The inner list as it stands on its own: one gutter and one padding.
    let (nested, body) = (start(""), start("part { align-box: body; }"));
    assert!((nested - 2 * body).abs() <= 1, "{nested} {body}");
}

#[test]
fn powerpoint_leaves_the_levels_of_the_lists_around_it() {
    let text = "#slide[\n  - Item\n\n    - Inner\n\n      #chip[Chip]\n]\n";
    let level = |style: &str| {
        let xml = part_of(&world(style, text), Target::Pptx, "ppt/slides/slide1.xml");
        let end = xml.find("Chip").unwrap();
        xml[xml[..end].rfind("<a:p>").unwrap()..end].contains("lvl=\"1\"")
    };
    assert!(level(""));
    assert!(!level("chip { align-box: body; }"));
}

/// Part `name` of the Office file a build of `target` writes.
fn part_of(world: &World, target: Target, name: &str) -> String {
    let output = folio::compile(world, target, None).unwrap().output.unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(output.to_vec())).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut zip.by_name(name).unwrap(), &mut xml).unwrap();
    xml
}

#[test]
fn in_a_float_the_body_is_the_float() {
    let text = "#part[\n  Before.\n\n  #figure[\n    #part[#chip[Chip]]\n\n    #grid(column-tracks: (1fr, 1fr))[\n      #cell[#chip[a]]\n      #cell[#chip[b]]\n    ]\n  ]\n]\n";
    for place in ["here", "top"] {
        let mut found = boxes(
            &format!(
                "figure {{ placement: {place}; padding: 0pt; }}\n\
                 grid {{ align-box: body; column-gap: 0pt; }} cell {{ padding: 0pt; border: none; }}\n\
                 chip {{ align-box: body; }}"
            ),
            text,
        );
        // Not the grid's rules.
        found.dedup();
        assert!(
            found.iter().any(|b| near_one(*b, (20.0, 93.0))),
            "{place}: {found:?}"
        );
        assert!(
            found.iter().any(|b| near_one(*b, (20.0, 46.5))),
            "{place}: {found:?}"
        );
        assert!(
            found.iter().any(|b| near_one(*b, (66.5, 46.5))),
            "{place}: {found:?}"
        );
    }
}

fn near_one(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
}

#[test]
fn a_tables_columns_are_of_its_set_in_a_column_set() {
    // A set 98mm wide in a body of 118mm. Its table in a part has the
    // columns the same table has right in the set.
    let table = "#grid(column-tracks: (1fr, 1fr))[\n  #cell[#chip[a]]\n  #cell[#chip[b]]\n]";
    let columns = |of: &str, inside: &str| {
        boxes(
            &format!(
                ".cols {{ columns: 2; column-gap: 0pt; padding: 0pt 0pt 0pt 20mm; }}\n\
             grid {{ align-box: {of}; column-gap: 0pt; }} cell {{ padding: 0pt; border: none; }}"
            ),
            &format!("#section(class: \"cols\")[\n{inside}\n]\n"),
        )
    };
    let right = columns("parent", table);
    near(&columns("body", table), &right);
    near(&columns("body", &format!("#part[\n{table}\n]")), &right);
}

#[test]
fn a_tables_columns_are_of_the_set_of_its_master() {
    // As above, the set opened by the page of the section's own master.
    let table = "#grid(column-tracks: (1fr, 1fr))[\n  #cell[#chip[a]]\n  #cell[#chip[b]]\n]";
    let columns = |of: &str, inside: &str| {
        boxes(
            &format!(
                "page.wide {{ columns: 2; column-gap: 0pt; }}\n\
             .cols {{ break-before: page(wide); padding: 0pt 0pt 0pt 20mm; }}\n\
             grid {{ align-box: {of}; column-gap: 0pt; }} cell {{ padding: 0pt; border: none; }}"
            ),
            &format!("#section(class: \"cols\")[\n{inside}\n]\n"),
        )
    };
    let right = columns("parent", table);
    near(&columns("body", table), &right);
    near(&columns("body", &format!("#part[\n{table}\n]")), &right);
}

#[test]
fn an_automatic_column_does_not_count_the_insets_between() {
    let text = "#grid(column-tracks: (auto, 1fr))[\n  #cell[\n    #part[\n      #chip[A chip wider than the part's padding]\n    ]\n  ]\n  #cell[#chip[Beside]]\n]\n";
    let style = "grid { column-gap: 0pt; } cell { padding: 0pt; border: none; }\n";
    let first = |of: &str| {
        let mut found = boxes(&format!("{style}chip {{ align-box: {of}; }}"), text);
        found.retain(|(_, width)| *width < 117.0);
        found
    };
    let (parent, body) = (first("parent"), first("body"));
    // As wide as its text both times, the column without the part's 25mm.
    assert!(
        (parent[0].1 - body[0].1).abs() < 0.01,
        "{parent:?} {body:?}"
    );
    assert!(
        (parent[1].0 - body[1].0 - 25.0).abs() < 0.01,
        "{parent:?} {body:?}"
    );
}

#[test]
fn a_page_places_it_in_the_region_it_is_on() {
    // Columns of 56mm; the part inside is sized and placed at the end.
    let at = |rule: &str| {
        boxes(
            &format!(
                ".cols {{ columns: 2; column-gap: 6mm; }}\n\
                 part {{ width: 80%; align: end; }}\nchip {{ align-box: body; {rule} }}"
            ),
            "#section(class: \"cols\")[\n#part[\n#chip[Chip]\n]\n]\n",
        )
    };
    near(&at(""), &[(0.0, 56.0)]);
    near(&at("width: 50%; align: center;"), &[(14.0, 28.0)]);
    near(&at("width: 50%; align: end;"), &[(28.0, 28.0)]);
}

#[test]
fn in_an_extended_block_it_stays_in_the_body() {
    let at = |rule: &str, text: &str| {
        boxes(
            &format!(
                "page {{ margin-column: outer, width 30mm, gap 5mm; }}\n\
                 part {{ extend: outer; }}\nchip {{ align-box: body; {rule} }}"
            ),
            text,
        )
    };
    for rule in ["", "width: 50%; align: center;", "extend: outer;"] {
        let alone = at(rule, "#chip[Chip]\n");
        assert_eq!(alone.len(), 1);
        near(&at(rule, "#part[\n#chip[Chip]\n]\n"), &alone);
    }
}

#[test]
fn an_automatic_column_holds_one_wider_than_the_sized_block_around_it() {
    let text = "#grid(column-tracks: (auto, 1fr))[\n  #cell[\n    #part[\n      #chip[Chip]\n    ]\n  ]\n  #cell[Beside]\n]\n";
    let style = "grid { column-gap: 0pt; } cell { padding: 0pt; border: none; }\n\
                 part { padding: 0pt; width: 20mm; }\nchip { align-box: body; width: 60mm; }";
    let mut found = boxes(style, text);
    // Without the table's own rules.
    found.retain(|(_, width)| *width < 117.0);
    near(&found, &[(0.0, 60.0)]);
}

#[test]
fn word_leaves_the_width_of_the_block_around_it() {
    let indent = |style: &str| {
        let world = world(&format!("part {{ width: 50%; }}\n{style}"), TEXT);
        let xml = part_of(&world, Target::Docx, "word/document.xml");
        let paragraph = |text: &str| {
            let end = xml.find(text).unwrap();
            xml[xml[..end].rfind("<w:p>").unwrap()..end].contains("<w:ind")
        };
        (paragraph("Before."), paragraph("Chip"), paragraph("After."))
    };
    assert_eq!(indent(""), (true, true, true));
    let body = "chip { align-box: body; }";
    assert_eq!(indent(body), (true, false, true));
    assert_eq!(
        indent("chip { align-box: body; width: 50%; align: end; }"),
        (true, true, true)
    );
}
