//! Blocks sized by `width` (SPEC §7.2, D-1632-1): `fit-content` as wide as
//! the widest line, up to the width there is, a length or a part of that
//! width, each placed by `align`; template parts too. In a column set's
//! columns and in a block that takes in the margin column, each sized and
//! placed in the width there is on its page (#1649).

use folio::{Abs, Diagnostic, Fragment, FragmentItem, Page, Point, Target, World};

/// A5 with 15mm margins: a body of 118mm, from 15mm.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

const DECLS: &str = "#element chip() {\n  kind: block\n  body: inline\n}\n\n\
                     #element card(label: str = \"Key idea\") {\n  kind: block\n  body: blocks\n}\n\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n[components]\nmulticol = {}\n";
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

fn left() -> Abs {
    Abs::mm(15.0)
}

fn body() -> Abs {
    Abs::mm(118.0)
}

fn close(a: Abs, b: Abs) -> bool {
    (a - b).to_pt().abs() < 0.01
}

#[test]
fn fit_content_is_as_wide_as_the_text() {
    let found = backgrounds(
        "chip { width: fit-content; background: #dddddd; padding: 2mm; }\n",
        "#chip[Conserved]\n",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    let (x, width) = found[0];
    assert!(close(x, left()), "{x:?}");
    // One word with its padding: much narrower than the body.
    assert!(width > Abs::mm(4.0) && width < Abs::mm(30.0), "{width:?}");
}

#[test]
fn fit_content_takes_no_more_than_the_width_there_is() {
    let words = "momentum is conserved in every collision ".repeat(8);
    let found = backgrounds(
        "chip { width: fit-content; background: #dddddd; padding: 2mm; }\n",
        &format!("#chip[{words}]\n"),
    );
    let (x, width) = found[0];
    assert!(close(x, left()) && close(width, body()), "{found:?}");
}

#[test]
fn align_places_a_fitted_block() {
    let style = "chip { width: fit-content; background: #dddddd; }\n\
                 chip.c { align: center; }\nchip.e { align: end; }\n";
    let found = backgrounds(
        style,
        "#chip[Word]\n\n#chip(class: \"c\")[Word]\n\n#chip(class: \"e\")[Word]\n",
    );
    assert_eq!(found.len(), 3, "{found:?}");
    let width = found[0].1;
    assert!(found.iter().all(|(_, w)| close(*w, width)), "{found:?}");
    assert!(close(found[0].0, left()), "{found:?}");
    assert!(
        close(found[1].0, left() + (body() - width) * 0.5),
        "{found:?}"
    );
    assert!(close(found[2].0 + width, left() + body()), "{found:?}");
}

#[test]
fn right_to_left_text_starts_at_the_right() {
    let found = backgrounds(
        "chip { width: fit-content; background: #dddddd; lang: \"he\"; }\n",
        "#chip[Word]\n",
    );
    let (x, width) = found[0];
    assert!(close(x + width, left() + body()), "{found:?}");
}

#[test]
fn lengths_ratios_and_numbers_size_a_block() {
    let style = "chip { background: #dddddd; }\nchip.l { width: 30mm; }\n\
                 chip.r { width: 50%; }\nchip.n { width: 1/4; }\nchip.w { width: 300mm; }\n";
    let found = backgrounds(
        style,
        "#chip(class: \"l\")[A]\n\n#chip(class: \"r\")[B]\n\n#chip(class: \"n\")[C]\n\n\
         #chip(class: \"w\")[D]\n",
    );
    let widths: Vec<Abs> = found.iter().map(|(_, w)| *w).collect();
    assert_eq!(widths.len(), 4, "{found:?}");
    assert!(close(widths[0], Abs::mm(30.0)), "{widths:?}");
    assert!(close(widths[1], body() * 0.5), "{widths:?}");
    assert!(close(widths[2], body() * 0.25), "{widths:?}");
    // At most the width there is.
    assert!(close(widths[3], body()), "{widths:?}");
}

#[test]
fn a_template_header_can_be_a_tab() {
    let style = "render card { header: strong(field(label)); body: slot(); }\n\
                 card > header { width: fit-content; background: #1f5fa8; padding: 1mm 3mm; }\n\
                 card > paragraph { background: #e8eef7; }\n";
    let found = backgrounds(
        style,
        "#card[The momentum of a closed system is conserved.]\n",
    );
    assert_eq!(found.len(), 2, "{found:?}");
    let (tab, field) = (found[0], found[1]);
    assert!(close(tab.0, left()) && tab.1 < Abs::mm(30.0), "{found:?}");
    assert!(
        close(field.0, left()) && close(field.1, body()),
        "{found:?}"
    );
}

#[test]
fn a_tab_and_a_tag_in_a_header_row() {
    let style = "render card { header: row(box(strong(field(label))), align-end(badge(\"Core\"))); \
                 body: slot(); }\n\
                 card box { width: fit-content; background: #1f5fa8; }\n\
                 card badge { border: 0.5pt solid #b3541e; }\n";
    let found = backgrounds(style, "#card[Text.]\n");
    // The tab's background: in the corner, as wide as its text.
    let (x, width) = found[0];
    assert!(close(x, left()) && width < Abs::mm(30.0), "{found:?}");
}

#[test]
fn width_on_a_block_is_no_warning_and_on_inline_content_is() {
    let found = diagnostics(&world(
        "chip { width: fit-content; }\nparagraph { width: 50%; }\nstrong { width: 50%; }\n",
        "#chip[A]\n\nSome *bold* text.\n",
    ));
    let width: Vec<&str> = found
        .iter()
        .map(|d| d.message.as_str())
        .filter(|m| m.contains("`width`"))
        .collect();
    assert_eq!(
        width,
        ["`width` does not apply to `strong`, which is inline, so this declaration has no effect"],
        "{found:#?}"
    );
}

#[test]
fn fit_content_on_an_image_is_its_natural_width() {
    // An image is no block: `fit-content` keeps it as `auto` does.
    let found = diagnostics(&world("image { width: fit-content; }\n", "Text.\n"));
    assert!(
        found.iter().all(|d| !d.message.contains("`width`")),
        "{found:#?}"
    );
}

#[test]
fn a_fitted_block_is_as_wide_as_a_block_of_a_length_inside_it() {
    let found = backgrounds(
        "card { width: fit-content; background: #eeeeee; }\n\
         chip { width: 50mm; background: #dddddd; }\n",
        "#card[\n  #chip[Key]\n]\n",
    );
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .all(|(x, w)| close(*x, left()) && close(*w, Abs::mm(50.0))),
        "{found:?}"
    );
}

/// A two-column set with a gap of 6mm: columns of 56mm, from 15mm and 77mm.
const COLUMNS: &str = ".two { columns: 2; column-gap: 6mm; }\n";

fn column() -> Abs {
    Abs::mm(56.0)
}

/// The left edge of the column a box starting at `x` is in.
fn column_at(x: Abs) -> Abs {
    if x < left() + column() {
        left()
    } else {
        left() + column() + Abs::mm(6.0)
    }
}

#[test]
fn a_fitted_block_in_a_column_is_sized_and_placed_in_its_column() {
    let style = format!(
        "{COLUMNS}chip {{ width: fit-content; background: #dddddd; }}\n\
         chip.e {{ align: end; }}\nchip.c {{ align: center; }}\nchip.h {{ width: 50%; }}\n"
    );
    let long = "momentum is conserved in every collision ".repeat(4);
    let found = backgrounds(
        &style,
        &format!(
            "#section(class: \"two\")[\n#chip[Word]\n\n#chip(class: \"e\")[Word]\n\n\
             #chip(class: \"c\")[Word]\n\n#chip(class: \"h\")[Half]\n\n#chip[{long}]\n]\n"
        ),
    );
    assert_eq!(found.len(), 5, "{found:?}");
    let word = found[0].1;
    assert!(word < Abs::mm(20.0), "{found:?}");
    for (i, &(x, width)) in found.iter().enumerate() {
        let start = column_at(x);
        // Never wider than its column, and inside it.
        assert!(
            width <= column() + Abs::pt(0.01) && x + width <= start + column() + Abs::pt(0.01),
            "{i}: {found:?}"
        );
        let expected = match i {
            0 => start,
            1 => start + column() - word,
            2 => start + (column() - word) * 0.5,
            _ => start,
        };
        assert!(close(x, expected), "{i}: {found:?}");
    }
    assert!(close(found[3].1, column() * 0.5), "{found:?}");
    // A chip longer than a line is as wide as its column.
    assert!(close(found[4].1, column()), "{found:?}");
}

/// The glyph runs on a page: where each starts and how wide it is, in page
/// coordinates.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Abs, Abs)>) {
    for (x, _, width) in placed_runs(fragment, at) {
        out.push((x, width));
    }
}

/// The glyph runs on a page: where each starts, its baseline and how wide
/// it is, in page coordinates.
fn placed_runs(fragment: &Fragment, at: Point) -> Vec<(Abs, Abs, Abs)> {
    let mut out = Vec::new();
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => out.extend(placed_runs(group, here)),
            FragmentItem::Text(run) => out.push((here.x, here.y, run.width())),
            _ => {}
        }
    }
    out
}

#[test]
fn a_sized_block_in_a_column_breaks_its_lines_at_its_own_width() {
    let style = format!("{COLUMNS}chip {{ width: 50%; align: end; }}\n");
    // Long enough to continue in the second column, where its lines keep
    // its width.
    let words = "momentum is conserved in every collision ".repeat(12);
    let world = world(
        &style,
        &format!("#section(class: \"two\")[\n#chip[{words}]\n]\n"),
    );
    let page = first_page(&world);
    let mut found = Vec::new();
    runs(&page.fragment, Point::zero(), &mut found);
    assert!(found.len() > 2, "{found:?}");
    let second = left() + column() + Abs::mm(6.0);
    // Its lines in the second column are broken at its width there, as in
    // the first: the widest spans most of the half column, not a word.
    let mut widest = Abs::zero();
    let placed = placed_runs(&page.fragment, Point::zero());
    for &(_, y, _) in placed.iter().filter(|&&(x, _, _)| x >= second) {
        let line: Vec<_> = placed
            .iter()
            .filter(|&&(x, ry, _)| x >= second && ry == y)
            .collect();
        let start = line
            .iter()
            .map(|&&(x, _, _)| x)
            .fold(Abs::pt(f64::MAX), Abs::min);
        let end = line
            .iter()
            .map(|&&(x, _, w)| x + w)
            .fold(Abs::zero(), Abs::max);
        widest = widest.max(end - start);
    }
    assert!(widest > column() * 0.5 * 0.8, "{widest:?}");
    assert!(found.iter().any(|&(x, _)| x < second), "{found:?}");
    assert!(found.iter().any(|&(x, _)| x >= second), "{found:?}");
    for &(x, width) in &found {
        let start = column_at(x);
        // Each line in the right half of its column.
        assert!(
            x >= start + column() * 0.5 - Abs::pt(0.01)
                && x + width <= start + column() + Abs::pt(0.5),
            "{found:?}"
        );
    }
}

#[test]
fn a_fitted_block_in_an_extended_block_is_placed_in_the_widened_width() {
    let style = "page { margin-column: outer, width 30mm, gap 5mm; }\n\
                 card { extend: outer; background: #eeeeee; }\n\
                 chip { width: fit-content; background: #dddddd; }\n\
                 chip.e { align: end; }\nchip.h { width: 50%; }\n";
    let found = backgrounds(
        style,
        "#card[\n  #chip(class: \"e\")[Word]\n\n  #chip(class: \"h\")[Half]\n]\n",
    );
    assert_eq!(found.len(), 3, "{found:?}");
    let (card, end, half) = (found[0], found[1], found[2]);
    // The card takes in the margin column: it is wider than the body
    // without one.
    assert!(card.1 > body(), "{found:?}");
    assert!(end.1 < Abs::mm(20.0), "{found:?}");
    assert!(close(end.0 + end.1, card.0 + card.1), "{found:?}");
    assert!(
        close(half.0, card.0) && close(half.1, card.1 * 0.5),
        "{found:?}"
    );
}

#[test]
fn a_column_set_in_a_sized_block_in_an_extended_block_stays_in_its_box() {
    let style = format!(
        "{COLUMNS}page {{ margin-column: outer, width 30mm, gap 5mm; }}\n\
         .wide {{ extend: outer; }}\ncard {{ width: 60mm; background: #eeeeee; }}\n"
    );
    let words = "momentum is conserved in every collision ".repeat(4);
    let world = world(
        &style,
        &format!("#section(class: \"wide\")[\n#card[\n#section(class: \"two\")[{words}]\n]\n]\n"),
    );
    let page = first_page(&world);
    let mut boxes = Vec::new();
    shapes(&page.fragment, Point::zero(), &mut boxes);
    assert_eq!(boxes.len(), 1, "{boxes:?}");
    let (x0, width) = boxes[0];
    assert!(close(width, Abs::mm(60.0)), "{boxes:?}");
    let mut found = Vec::new();
    runs(&page.fragment, Point::zero(), &mut found);
    assert!(found.len() > 2, "{found:?}");
    for &(x, w) in &found {
        assert!(
            x >= x0 - Abs::pt(0.01) && x + w <= x0 + width + Abs::pt(0.5),
            "{boxes:?} {found:?}"
        );
    }
}

#[test]
fn a_grid_in_a_sized_block_in_a_column_moves_with_it() {
    let style = format!("{COLUMNS}card {{ width: 60%; align: center; background: #eeeeee; }}\n");
    let world = world(
        &style,
        "#section(class: \"two\")[\n#card[\n#grid[\n| Mass | Speed |\n| 2 kg | 3 m/s |\n]\n]\n]\n",
    );
    let page = first_page(&world);
    let mut boxes = Vec::new();
    shapes(&page.fragment, Point::zero(), &mut boxes);
    // The card's backgrounds, centred in their columns.
    let cards: Vec<_> = boxes
        .iter()
        .filter(|(_, w)| close(*w, column() * 0.6))
        .collect();
    assert!(!cards.is_empty(), "{boxes:?}");
    for &&(x, _) in &cards {
        assert!(close(x, column_at(x) + column() * 0.2), "{boxes:?}");
    }
    // The grid's text inside them.
    let mut found = Vec::new();
    runs(&page.fragment, Point::zero(), &mut found);
    assert!(found.len() >= 4, "{found:?}");
    for &(x, w) in &found {
        let start = column_at(x) + column() * 0.2;
        assert!(
            x >= start - Abs::pt(0.01) && x + w <= start + column() * 0.6 + Abs::pt(0.5),
            "{boxes:?} {found:?}"
        );
    }
}

#[test]
fn a_grid_in_a_sized_block_in_a_block_widened_to_the_left_moves_with_it() {
    // Where the card's background starts, and how far into it the grid's
    // text starts.
    let card_and_grid = |extend: &str| {
        let style = format!(
            "page {{ margin-column: inner, width 30mm, gap 5mm; }}\n\
             .wide {{ extend: {extend}; }}\n\
             card {{ width: 60%; align: center; background: #eeeeee; }}\n"
        );
        let world = world(
            &style,
            "#section(class: \"wide\")[\n#card[\n#grid[\n| Mass | Speed |\n| 2 kg | 3 m/s |\n]\n]\n]\n",
        );
        let page = first_page(&world);
        let mut boxes = Vec::new();
        shapes(&page.fragment, Point::zero(), &mut boxes);
        let mut found = Vec::new();
        runs(&page.fragment, Point::zero(), &mut found);
        let first = found
            .iter()
            .map(|&(x, _)| x)
            .fold(Abs::pt(f64::MAX), Abs::min);
        (boxes[0].0, first - boxes[0].0)
    };
    let (body_x, body_in) = card_and_grid("none");
    let (wide_x, wide_in) = card_and_grid("inner");
    // Centred in the width widened to the left, with its grid in the same
    // place inside it.
    assert!(wide_x < body_x, "{wide_x:?} {body_x:?}");
    assert!(close(wide_in, body_in), "{wide_in:?} {body_in:?}");
}

/// The text of a part of a zip package.
fn zip_part(bytes: &[u8], name: &str) -> String {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name(name).unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    text
}

/// Word's document part of a build.
fn document(style: &str, text: &str) -> String {
    let w = world(style, text);
    let docx = folio::compile(&w, Target::Docx, None).unwrap();
    zip_part(&docx.output.expect("a DOCX file"), "word/document.xml")
}

/// In Word, a fitted block's paragraphs are indented to the box layout
/// gives it, so its lines, frame and shading stand where Folio's do
/// (D-1632-1): from the end for a block at the start, from both sides for
/// a centred one.
#[test]
fn word_indents_a_fitted_block_to_its_box() {
    let style = "chip { width: 50mm; background: #e0e0e0; }\n";
    // A 118mm body: 68mm (3855 twentieths of a point) beside a 50mm chip.
    let start = document(style, "#chip[Kinetic energy]\n");
    assert!(start.contains(r#"w:right="3855""#), "{start}");
    let centred = document(
        &format!("{style}chip {{ align: center; }}\n"),
        "#chip[Kinetic energy]\n",
    );
    assert!(centred.contains(r#"w:left="1928""#), "{centred}");
    assert!(centred.contains(r#"w:right="1928""#), "{centred}");
    // A block that spans its column is not indented.
    let plain = document("chip { background: #e0e0e0; }\n", "#chip[Kinetic energy]\n");
    assert!(!plain.contains("w:ind "), "{plain}");
}

/// A framed element's fitted header is a cell as wide as its tab beside an
/// empty one, and a fitted box in a template's row cell is indented from
/// the cell's sides (D-1632-1).
#[test]
fn word_cuts_a_fitted_tab_and_indents_a_box_in_a_cell() {
    let tab = document(
        "render card { header: strong(field(label)); body: slot(); }\n\
         card > header { width: 40mm; background: #1f5fa8; padding: 0pt; }\n\
         card > paragraph { background: #e8eef7; }\n",
        "#card[Momentum is conserved.]\n",
    );
    // 40mm is 2268 twentieths of a point: the tab's cell, with its fill.
    assert!(tab.contains(r#"<w:gridCol w:w="2268"/>"#), "{tab}");
    assert!(
        tab.contains(r#"<w:tcW w:w="2268" w:type="dxa"/><w:shd w:val="clear" w:color="auto" w:fill="1F5FA8"/>"#),
        "{tab}"
    );
    let cell = document(
        "render card { header: row(box(strong(field(label))), field(label)); body: slot(); }\n\
         card box { width: 40mm; }\n",
        "#card[Momentum is conserved.]\n",
    );
    // The box stands at the start of its cell, the rest of the cell after it.
    let at = cell.find("Key idea").expect("the box's text");
    let before = &cell[..at];
    let ind = &before[before.rfind("<w:ind ").expect("an indent")..];
    assert!(ind.starts_with(r#"<w:ind w:left="0" w:right=""#), "{ind}");
}

/// A chip as wide as its text keeps it on one line in Word, its indents
/// giving way beside it: at its end, at its start for one at the end of the
/// line, on both sides alike for a centred one (#1727).
#[test]
fn word_keeps_a_fitted_chip_on_one_line() {
    const TEXT: &str = "#chip[Elastic: kinetic energy conserved too]\n";
    let sides = |align: &str| {
        let style = format!("chip {{ width: fit-content; align: {align}; padding: 2pt 6pt; }}\n");
        let laid = placed_runs(&first_page(&world(&style, TEXT)).fragment, Point::zero());
        let (from, to) = laid
            .iter()
            .fold((f64::MAX, f64::MIN), |(from, to), (x, _, wide)| {
                (from.min(x.to_pt()), to.max((*x + *wide).to_pt()))
            });
        let xml = document(&style, TEXT);
        let indent = |side: &str| -> f64 {
            let Some((_, rest)) = xml.split_once(&format!("w:{side}=\"")) else {
                return 0.0;
            };
            rest[..rest.find('"').unwrap()].parse::<f64>().unwrap() / 20.0
        };
        (from, to, indent("left"), indent("right"))
    };
    for align in ["start", "center", "end"] {
        let (from, to, left, right) = sides(align);
        // Its padding, 6pt on each side, is in the indents (D-1752-1).
        let room = body().to_pt() - left - right;
        let wanted = (to - from) * 1.05 + 2.0;
        assert!((room - wanted).abs() < 0.2, "{align}: {room} {wanted}");
        match align {
            "start" => assert_eq!(left, 6.0),
            "end" => assert_eq!(right, 6.0),
            _ => assert!((left - right).abs() < 0.2, "{left} {right}"),
        }
    }
}

/// A tab as wide as its label keeps it on one line in Word, which sets text
/// a little wider than Folio (#1727): the cell's margin after the label
/// gives way, then the empty cell beside it.
#[test]
fn word_keeps_a_fitted_tabs_label_on_one_line() {
    const LABEL: &str = "#card(label: \"Common mistake: momentum is a vector\")[Text.]\n";
    let tab = |padding: &str| {
        let style = format!(
            "render card {{ header: strong(field(label)); body: slot(); }}\n\
             card > header {{ width: fit-content; background: #1f5fa8; padding: {padding}; }}\n\
             card > paragraph {{ background: #e8eef7; }}\n"
        );
        let xml = document(&style, LABEL);
        let cell = &xml[..xml.find("Common").unwrap()];
        let cell = &cell[cell.rfind("<w:tcPr>").unwrap()..];
        let number = |from: &str| -> f64 {
            let (_, rest) = cell.split_once(from).unwrap_or_else(|| panic!("{cell}"));
            rest[..rest.find('"').unwrap()].parse::<f64>().unwrap() / 20.0
        };
        let margins = number("<w:left w:w=\"") + number("<w:right w:w=\"");
        (number("<w:tcW w:w=\""), margins, number("<w:left w:w=\""))
    };
    // The label's width, from the tab's own box.
    let tight = backgrounds(
        "render card { header: strong(field(label)); body: slot(); }\n\
         card > header { width: fit-content; background: #1f5fa8; }\n",
        LABEL,
    )[0]
    .1
    .to_pt();
    for (padding, start) in [("0pt", 0.0), ("2pt 9pt", 9.0)] {
        let (width, margins, left) = tab(padding);
        assert!(
            width - margins >= tight * 1.05 + 1.9,
            "{padding}: {width}pt less {margins}pt for {tight}pt of text"
        );
        assert_eq!(left, start, "{padding}");
    }
}

/// Word's indents of a fitted block are measured where Word measures them
/// (D-1632-1): a chip in a list item from the body, its item's indent
/// counted once; in a column set from the sides of its column (#1732);
/// and not at all for a block written as a table, which Word sets as wide
/// as its column.
#[test]
fn word_indents_fitted_blocks_only_where_it_measures_them() {
    let style = "chip { width: 50mm; background: #e0e0e0; }\n";
    let listed = document(style, "- Energy\n\n  #chip[Kinetic energy]\n");
    let at = listed.find("Kinetic energy").expect("the chip");
    let before = &listed[..at];
    let ind = &before[before.rfind("<w:ind ").expect("an indent")..];
    // The item's text starts at 360 twentieths; the chip there, once.
    let left: i32 = ind
        .split(r#"w:left=""#)
        .nth(1)
        .and_then(|r| r.split('"').next())
        .and_then(|v| v.parse().ok())
        .expect("a start indent");
    assert!(left < 720, "{ind}");
    let mut world = World::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n[components]\nmulticol = {}\n",
    )
    .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!("{PAGE}{style}doc {{ columns: 2; }}\n"),
        )
        .unwrap();
    world
        .set_source("main.fol", &format!("{DECLS}#chip[Kinetic energy]\n"))
        .unwrap();
    let docx = folio::compile(&world, Target::Docx, None).unwrap();
    let columns = zip_part(&docx.output.expect("a DOCX file"), "word/document.xml");
    assert!(columns.contains("<w:cols "), "{columns}");
    // Two columns 3,245 twentieths wide, less the chip's 2,835.
    assert!(
        columns.contains(r#"<w:ind w:left="0" w:right="410"/>"#),
        "{columns}"
    );
    let framed = document(
        "render card { header: strong(field(label)); body: slot(); }\n\
         card { width: 60mm; align: center; }\n",
        "#card[Momentum is conserved.]\n",
    );
    assert!(!framed.contains("<w:ind "), "{framed}");
}

/// A footnote anchored in a fitted block keeps its own indents in Word,
/// and a list inside a fitted block indents its items from the box's side
/// (D-1632-1).
#[test]
fn word_leaves_notes_and_keeps_lists_in_a_fitted_block() {
    let style = "card { width: 50mm; background: #e0e0e0; }\n";
    let noted = folio::compile(
        &world(style, "#card[Energy#footnote[See page 3.] is conserved.]\n"),
        Target::Docx,
        None,
    )
    .unwrap();
    let notes = zip_part(&noted.output.expect("a DOCX file"), "word/footnotes.xml");
    // The line above the notes has an indent of its own (D-1925-1).
    let note = &notes[notes.find("FootnoteText").expect("the note")..];
    assert!(!note.contains("<w:ind "), "{note}");
    let listed = document(
        &format!("{style}card {{ align: end; }}\n"),
        "#card[\n  - Kinetic\n  - Potential\n]\n",
    );
    let at = listed.find("Kinetic").expect("the item");
    let before = &listed[..at];
    let ind = &before[before.rfind("<w:ind ").expect("an indent")..];
    // 68mm beside the box, then the item's own indent.
    let left: i32 = ind
        .split(r#"w:left=""#)
        .nth(1)
        .and_then(|r| r.split('"').next())
        .and_then(|v| v.parse().ok())
        .expect("a start indent");
    assert!(left > 3855, "{ind}");
}

/// A template row's `box(..)` draws its background in Office files as in
/// PDF (#1689): in Word its paragraph is shaded, in PowerPoint a filled
/// shape of the box's width stands in the element's group with the box's
/// text set in it.
#[test]
fn office_files_draw_a_template_rows_box() {
    let style = "render card { header: row(box(strong(field(label))), field(label)); body: slot(); }\n\
                 card box { width: fit-content; background: #1f5fa8; color: #ffffff; padding: 1mm 3mm; }\n";
    let word = document(style, "#card[Momentum is conserved.]\n");
    let docx = folio::compile(
        &world(style, "#card[Momentum is conserved.]\n"),
        Target::Docx,
        None,
    )
    .unwrap();
    let styles = zip_part(&docx.output.expect("a DOCX file"), "word/styles.xml");
    assert!(
        word.contains(r#"w:fill="1F5FA8""#) || styles.contains(r#"w:fill="1F5FA8""#),
        "{word}\n{styles}"
    );
    // A rounded card too, whose box Word draws behind it or as a text box.
    let rounded = format!("{style}card {{ border: 1pt solid #1f5fa8; border-radius: 2mm; }}\n");
    let docx = folio::compile(
        &world(&rounded, "#card[Momentum is conserved.]\n"),
        Target::Docx,
        None,
    )
    .unwrap();
    let bytes = docx.output.expect("a DOCX file");
    let body = zip_part(&bytes, "word/document.xml");
    let styles = zip_part(&bytes, "word/styles.xml");
    assert!(
        body.contains(r#"w:fill="1F5FA8""#) || styles.contains(r#"w:fill="1F5FA8""#),
        "{body}\n{styles}"
    );
    let pptx = folio::compile(
        &world(style, "#card[Momentum is conserved.]\n"),
        Target::Pptx,
        None,
    )
    .unwrap();
    let slide = zip_part(&pptx.output.expect("a PPTX file"), "ppt/slides/slide1.xml");
    let fill = slide
        .find(r#"<a:solidFill><a:srgbClr val="1F5FA8"/></a:solidFill><a:ln>"#)
        .expect("the box's shape");
    // The box's text in the shape after it, not on one line with the rest.
    let after = &slide[fill..];
    let text = after.find("Key idea").expect("the box's text");
    assert!(!after[text..].starts_with("Key idea Key idea"), "{slide}");
}

#[test]
fn the_rules_an_answer_in_a_column_lies_over_are_as_wide_as_the_column() {
    let style = format!("{COLUMNS}figure {{ display: overlay; rule-lines: 4; }}\n");
    let world = world(
        &style,
        "#section(class: \"two\")[\n#figure[Nine.]\n\n#figure[Ten.]\n]\n",
    );
    let mut rules = Vec::new();
    shapes(&first_page(&world).fragment, Point::zero(), &mut rules);
    assert_eq!(rules.len(), 8, "{rules:?}");
    for (x, width) in rules {
        assert!(
            close(x, column_at(x)) && close(width, column()),
            "{x:?} {width:?}"
        );
    }
}
