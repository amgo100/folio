//! The ruled lines of answer space (`rule-lines`, SPEC §6.3) on PowerPoint
//! slides (§11.3, #1875): behind the text, where Folio's layout of the slide
//! draws them, in the flow, in cells and in elements with a header.

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, ReportItem, Severity, Target, World};
use folio_component::{Fragment, FragmentItem, PathItem};

const ELEMENTS: &str = "#element card() {\n  kind: block\n  body: blocks\n}\n\n\
                        #element answer() {\n  kind: block\n  body: blocks\n}\n\n";

const STYLES: &str = r#"
doc { font: "Source Serif 4"; font-size: 11pt; }
slide-master "M" { slide-size: 400pt 300pt; }
slide-layout "L" { title: area(5%, 5%, 90%, 15%); body: area(5%, 25%, 90%, 65%); }
heading { slide-role: title; }
answer { display: space; rule-lines: 3; rule-spacing: 20pt; rule-stroke: 0.7pt solid #aa0000; }
"#;

/// Lines of the stylesheet's stroke, across from `x` to `x + width` at `y`,
/// in points.
type Lines = Vec<[f64; 3]>;

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.a]\ntargets = [\"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("main.fsty", &format!("{STYLES}{styles}"))
        .unwrap();
    world
        .set_source("main.fol", &format!("{ELEMENTS}#slide[\n{text}\n]\n"))
        .unwrap();
    world
}

fn slides(world: &World) -> Vec<String> {
    let variant = Name::new("a");
    let compiled = folio::compile(world, Target::Pptx, variant.as_ref()).unwrap();
    let errors = compiled.diagnostics.iter();
    let errors: Vec<_> = errors.filter(|d| d.severity == Severity::Error).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let leaks = folio::check_leaks(world, Target::Pptx, variant.as_ref(), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:?}");
    let bytes = compiled.output.expect("a deck");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (1..)
        .map_while(|n| {
            let mut out = String::new();
            let mut file = archive.by_name(&format!("ppt/slides/slide{n}.xml")).ok()?;
            file.read_to_string(&mut out).unwrap();
            Some(out)
        })
        .collect()
}

/// What the export report says is left out, as element and property.
fn left_out(world: &World) -> Vec<(String, String)> {
    let key = BuildKey {
        variant: Name::new("a"),
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let items = reports[0].items.iter();
    items
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } => Some((element.clone(), property.clone())),
            _ => None,
        })
        .collect()
}

/// The lines on the page Folio lays the slide out on.
fn laid(world: &World) -> Lines {
    fn walk(fragment: &Fragment, (x, y): (f64, f64), out: &mut Lines) {
        for (at, item) in &fragment.items {
            let (x, y) = (x + at.x.to_pt(), y + at.y.to_pt());
            match item {
                FragmentItem::Group(group) => walk(group, (x, y), out),
                FragmentItem::Shape { shape, .. } => {
                    if let [PathItem::MoveTo(a), PathItem::LineTo(b)] = &shape.path.0[..]
                        && a.y == b.y
                        && let Some(stroke) = &shape.stroke
                        && (stroke.thickness.to_pt() - 0.7).abs() < 1e-6
                    {
                        out.push([x + a.x.to_pt(), y + a.y.to_pt(), (b.x - a.x).to_pt()]);
                    }
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pptx, Name::new("a").as_ref());
    let pages = pages.unwrap().unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, (0.0, 0.0), &mut out);
    out
}

/// The value of `name` in the first tag `tag` of `xml`, in points.
fn number(xml: &str, tag: &str, name: &str) -> f64 {
    let tag = xml.split(tag).nth(1).unwrap_or_else(|| panic!("{xml}"));
    let value = tag.split(&format!(" {name}=\"")).nth(1).unwrap();
    value.split('"').next().unwrap().parse::<f64>().unwrap() / 12700.0
}

/// The shapes of ruled lines on a slide, each with its lines where the
/// groups around it, written at their own size, place them.
fn drawn(slide: &str) -> Lines {
    let slide = slide.split("<mc:Fallback").next().unwrap();
    let mut out = Vec::new();
    for (at, _) in slide.match_indices("ruled lines\"/><p:cNvSpPr") {
        let shape = slide[at..].split("</p:sp>").next().unwrap();
        // The innermost group around it: its place on the slide, and where
        // its own coordinates start.
        let group = slide[..at].rfind("<p:grpSpPr>").unwrap();
        let group = &slide[group..at];
        let moved = |axis: &str| number(group, "<a:off", axis) - number(group, "<a:chOff", axis);
        let across = number(shape, "<a:off", "x") + moved("x");
        let down = number(shape, "<a:off", "y") + moved("y");
        let points = |tag: &str| -> Vec<(f64, f64)> {
            let from = shape.split(tag).skip(1);
            from.map(|p| (number(p, "<a:pt", "x"), number(p, "<a:pt", "y")))
                .collect()
        };
        for (a, b) in points("<a:moveTo>").into_iter().zip(points("<a:lnTo>")) {
            assert_eq!(a.1, b.1, "{shape}");
            out.push([across + a.0, down + a.1, b.0 - a.0]);
        }
    }
    out
}

/// Asserts that a slide draws the lines layout does, `count` of them.
#[track_caller]
fn assert_lines(world: &World, count: usize) -> String {
    let slide = slides(world).remove(0);
    let sorted = |mut lines: Lines| {
        lines.sort_by(|a, b| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
        lines
    };
    let (laid, drawn) = (sorted(laid(world)), sorted(drawn(&slide)));
    assert_eq!(laid.len(), count, "{laid:?}");
    assert_eq!(drawn.len(), count, "{drawn:?} {slide}");
    for (a, b) in laid.iter().zip(&drawn) {
        let near = a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.02);
        assert!(near, "{laid:?}\n{drawn:?}\n{slide}");
    }
    assert!(slide.contains("AA0000"), "{slide}");
    let lines = left_out(world);
    assert!(lines.iter().all(|(_, p)| p != "rule-lines"), "{lines:?}");
    slide
}

/// Where the shape or group that `what` is in starts among the slide's.
fn place(slide: &str, what: &str) -> usize {
    slide
        .find(what)
        .unwrap_or_else(|| panic!("no {what}: {slide}"))
}

#[test]
fn the_lines_of_an_answer_space_stand_where_layout_sets_them() {
    let text = "Question\n\n#answer[SECRET]\n\nAfter";
    let slide = assert_lines(&world("", text), 3);
    assert!(!slide.contains("SECRET"), "{slide}");
    assert!(place(&slide, "ruled lines") < place(&slide, "Question"));
    // One shape, all of its lines one path.
    assert_eq!(slide.matches("answer ruled lines").count(), 1, "{slide}");

    // Inside a box of its own, over its colour.
    let boxed = "answer { padding: 6pt 14pt; background: #eeeeff; border: 2pt solid #0000aa; }\n";
    let slide = assert_lines(&world(boxed, text), 3);
    assert!(place(&slide, "EEEEFF") < place(&slide, "ruled lines"));

    // In an element that draws a box.
    let card = "card { background: #eeeeff; padding: 10pt; }\n";
    let slide = assert_lines(&world(card, &format!("#card[\n{text}\n]")), 3);
    assert!(place(&slide, "EEEEFF") < place(&slide, "ruled lines"));

    // Alone on its slide.
    assert_lines(&world("", "#answer[SECRET]"), 3);
}

#[test]
fn an_answer_stands_on_its_lines() {
    let over = "answer { display: overlay; }\n";
    let slide = assert_lines(&world(over, "Question\n\n#answer[Shown here]\n\nAfter"), 3);
    assert!(place(&slide, "ruled lines") < place(&slide, "Shown here"));

    // One longer than its space goes on over more lines.
    let long = "word ".repeat(120);
    let of = world(over, &format!("#answer[{long}]"));
    let count = laid(&of).len();
    assert!(count > 3, "{count}");
    assert_lines(&of, count);
}

#[test]
fn a_border_as_wide_as_the_lines_is_no_line() {
    let styles =
        "answer { border-top: 0.7pt solid #aa0000; border-bottom: 0.7pt solid #aa0000; }\n";
    let of = world(styles, "Question\n\n#answer[SECRET]");
    let slide = slides(&of).remove(0);
    assert_eq!(laid(&of).len(), 5);
    assert_eq!(drawn(&slide).len(), 3, "{slide}");
}

#[test]
fn a_cells_lines_stand_between_its_box_and_its_text() {
    let grid = "#grid[\n  | Term | Meaning |\n  | Force | #answer[SECRET] |\n]";
    let slide = assert_lines(&world("cell { background: #eeeeff; }\n", grid), 3);
    assert!(!slide.contains("<a:tbl>"), "{slide}");
    assert!(place(&slide, "EEEEFF") < place(&slide, "ruled lines"));
    assert!(place(&slide, "ruled lines") < place(&slide, "Force"));

    // The cell's own.
    let own = "cell { rule-lines: 2; rule-stroke: 0.7pt solid #aa0000; }\n";
    let cell = "#grid[\n  #cell[One]\n  #cell[Two]\n]";
    assert_lines(&world(own, cell), 4);

    // A grid's own are left out, however it is written.
    for form in ["table", "shapes"] {
        let own = format!("grid {{ rule-lines: 2; pptx-grid: {form}; }}\n");
        let lines = left_out(&world(&own, "#grid[\n  | One | Two |\n]"));
        assert!(lines.iter().any(|(_, p)| p == "rule-lines"), "{lines:?}");
    }

    // A PowerPoint table has no place for them.
    let table = world("grid { pptx-grid: table; }\n", grid);
    let slide = slides(&table).remove(0);
    assert!(slide.contains("<a:tbl>"), "{slide}");
    assert!(drawn(&slide).is_empty(), "{slide}");
    let lines = left_out(&table);
    assert!(lines.iter().any(|(_, p)| p == "rule-lines"), "{lines:?}");
}

#[test]
fn an_element_with_a_header_draws_the_lines_in_it() {
    let card = "card { background: #eeeeff; padding: 8pt; }\n\
                card header { background: #ccffcc; padding: 4pt; }\n\
                render card { header: strong(\"Head\"); body: slot(); }\n";
    let text = "#card[\nInside\n\n#answer[SECRET]\n\nBelow\n]";
    let slide = assert_lines(&world(card, text), 3);
    for fill in ["EEEEFF", "CCFFCC"] {
        assert!(place(&slide, fill) < place(&slide, "ruled lines"), "{fill}");
    }
    assert!(place(&slide, "ruled lines") < place(&slide, "Inside"));
    assert!(place(&slide, "ruled lines") < place(&slide, "Head"));

    // The header's, and the element's own.
    let rules = "rule-lines: 2; rule-stroke: 0.7pt solid #aa0000;";
    let header = format!("{card}card header {{ display: space; {rules} }}\n");
    let slide = assert_lines(&world(&header, "#card[Inside]"), 2);
    assert!(!slide.contains("Head"), "{slide}");
    assert!(place(&slide, "CCFFCC") < place(&slide, "ruled lines"));
    assert_lines(
        &world(&format!("{card}card {{ {rules} }}\n"), "#card[Inside]"),
        2,
    );
}

#[test]
fn a_templates_box_has_its_lines() {
    let card = "card { padding: 8pt; }\n\
                card box { display: space; rule-lines: 2; rule-stroke: 0.7pt solid #aa0000; }\n\
                render card { body: \"Name\" box(slot()); }\n";
    let slide = assert_lines(&world(card, "Before\n\n#card[SECRET]"), 2);
    assert!(!slide.contains("SECRET"), "{slide}");
}

#[test]
fn lines_come_with_their_step() {
    let text = "Question\n\n#uncover(\"2-\")[\n#answer[SECRET]\n]\n\nAfter";
    let of = world("", text);
    let slides = slides(&of);
    assert_eq!(slides.len(), 1, "one slide with a click");
    assert_eq!(drawn(&slides[0]).len(), 3, "{}", slides[0]);
    assert!(slides[0].contains("<p:timing"), "{}", slides[0]);
    // An answer that comes in on them leaves them in place.
    let over = "answer { display: overlay; }\n";
    let text = "#answer[First\n\n#pause\n\nSecond]\n\nAfter";
    let slide = assert_lines(&world(over, text), 3);
    assert!(slide.contains("<p:timing"), "{slide}");
}

#[test]
fn hidden_and_blank_lines_are_not_drawn() {
    for styles in [
        "answer { display: hidden; }\n",
        "answer { rule-stroke: none; }\n",
    ] {
        let of = world(styles, "Question\n\n#answer[SECRET]\n\nAfter");
        let slide = slides(&of).remove(0);
        assert!(!slide.contains("ruled lines"), "{styles}: {slide}");
        assert!(left_out(&of).is_empty(), "{styles}");
    }
}

#[test]
fn the_cells_of_a_templates_grid_have_their_lines() {
    let card = "card cell { background: #eeeeff; padding: 6pt; rule-lines: 2; \
                rule-spacing: 20pt; rule-stroke: 0.7pt solid #aa0000; }\n\
                render card { body: grid(columns: 2, \"Name\", slot()); }\n";
    let text = "Before\n\n#card[Inside]";
    let slide = assert_lines(&world(card, text), 4);
    // Over the cells' boxes, under their text.
    assert!(slide.rfind("EEEEFF").unwrap() < place(&slide, "ruled lines"));
    assert!(place(&slide, "ruled lines") < place(&slide, "Inside"));

    let table = world(&format!("{card}card grid {{ pptx-grid: table; }}\n"), text);
    let slide = slides(&table).remove(0);
    assert!(drawn(&slide).is_empty(), "{slide}");
    let lines = left_out(&table);
    assert!(lines.iter().any(|(_, p)| p == "rule-lines"), "{lines:?}");
}

#[test]
fn a_titles_lines_are_left_out() {
    let card = "card header { slide-role: title; rule-lines: 2; \
                rule-stroke: 0.7pt solid #aa0000; }\n\
                render card { header: \"Head\"; body: slot(); }\n";
    let of = world(card, "#card[Inside]");
    let slide = slides(&of).remove(0);
    assert!(drawn(&slide).is_empty(), "{slide}");
    let lines = left_out(&of);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].1, "rule-lines");
}

#[test]
fn lines_on_another_page_of_a_slide_are_left_out() {
    let long = "#card[\nWord\n\n".to_owned() + &"More\n\n".repeat(20) + "#answer[SECRET]\n]";
    for template in [
        "",
        "card { background: #eeeeff; }\nrender card { header: \"Head\"; body: slot(); }\n",
    ] {
        let of = world(template, &long);
        let slide = slides(&of).remove(0);
        assert!(drawn(&slide).is_empty(), "{template}: {slide}");
        let lines = left_out(&of);
        let count = lines.iter().filter(|(_, p)| p == "rule-lines").count();
        assert_eq!(count, 1, "{template}: {lines:?}");
    }
}

#[test]
fn a_tall_picture_is_fitted_above_an_answer_space() {
    let text = "Question\n\n#image(\"tall.svg\", alt: \"A\")\n\n#answer[SECRET]\n\nAfter";
    let mut of = world("image { width: 100pt; }\n", text);
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"160\">\
               <rect width=\"100\" height=\"160\"/></svg>";
    of.set_file("tall.svg", svg.as_bytes().to_vec()).unwrap();
    let slide = slides(&of).remove(0);
    let lines = drawn(&slide);
    assert_eq!(lines.len(), 3, "{slide}");
    let picture = slide.split("<p:pic>").nth(1).expect("a picture");
    let (top, height) = (
        number(picture, "<a:off", "y"),
        number(picture, "<a:xfrm>", "cy"),
    );
    assert!(height < 159.0, "{height}");
    assert!(
        lines.iter().all(|l| l[1] > top + height && l[1] < 270.0),
        "{lines:?} {top} {height}"
    );
    assert!(left_out(&of).is_empty(), "{:?}", left_out(&of));
}

#[test]
fn an_element_and_its_part_have_their_own_lines() {
    let card = "card { rule-lines: 2; rule-stroke: 0.7pt solid #aa0000; }\n\
                card box { rule-lines: 1; rule-stroke: 2pt solid #0000aa; }\n\
                render card { body: box(\"Name\") slot(); }\n";
    for part in ["", "card box { rule-stroke: 0.7pt solid #aa0000; }\n"] {
        let of = world(&format!("{card}{part}"), "Before\n\n#card[Inside]");
        let slide = slides(&of).remove(0);
        assert_eq!(drawn(&slide).len(), 3, "{slide}");
        assert_eq!(slide.contains("0000AA"), part.is_empty(), "{slide}");
        assert!(left_out(&of).is_empty(), "{part}: {:?}", left_out(&of));
    }
}

#[test]
fn a_step_shows_its_own_lines() {
    let styles = "answer { rule-stroke: none; }\n\
                  answer:step(2-) { rule-stroke: 0.7pt solid #aa0000; }\n";
    let text = "Question\n\n#answer[SECRET]\n\n#pause\n\nAfter";
    let of = world(styles, text);
    let slides = slides(&of);
    let count: Vec<usize> = slides.iter().map(|s| drawn(s).len()).collect();
    assert_eq!(count.iter().sum::<usize>(), 3, "{count:?}");
    assert!(left_out(&of).is_empty(), "{:?}", left_out(&of));

    // And as many as it has.
    let styles = "answer:step(2-) { rule-lines: 5; }\n";
    let slides = self::slides(&world(styles, text));
    let count: Vec<usize> = slides.iter().map(|s| drawn(s).len()).collect();
    assert!(count == [3, 5] || count == [8], "{count:?}");

    // The box around them grows with them, and no other change of style
    // changes a box that fills up.
    let card = "card { background: #eeeeff; }\n";
    let within = "#card[\nQuestion\n\n#answer[SECRET]\n]\n\n#pause\n\nAfter";
    let of = world(&format!("{styles}{card}"), within);
    let slides = self::slides(&of);
    let all = slides.join("");
    let deepest = drawn(slides.last().unwrap())
        .iter()
        .map(|l| l[1])
        .fold(0.0, f64::max);
    let foot = all
        .match_indices("card backdrop")
        .map(|(at, _)| number(&all[at..], "<a:off", "y") + number(&all[at..], "<a:ext cx", "cy"));
    let foot = foot.fold(0.0, f64::max);
    assert!(foot >= deepest - 0.5, "{foot} {deepest}");
    let red = "card:step(2-) { color: #ff0000; }\n";
    let grows = "#card[First\n\n#pause\n\nSecond]\n\nAfter";
    let count = |lines: &str| self::slides(&world(&format!("{card}{red}{lines}"), grows)).len();
    assert_eq!(count("card { rule-lines: 2; }\n"), count(""));
}

#[test]
fn lines_cut_by_a_page_in_a_cell_are_reported() {
    let styles = "grid { row-breakable: true; }\n\
                  answer { rule-lines: 20; rule-breakable: true; }\n";
    let grid = "#grid[\n  | Force | #answer[SECRET] |\n]";
    let lines = left_out(&world(styles, grid));
    assert!(lines.iter().any(|(_, p)| p == "rule-lines"), "{lines:?}");
}

#[test]
fn the_lines_of_a_split_slide_go_with_their_question() {
    // Four questions, whose text alone needs more than its placeholder.
    let long = "word ".repeat(70);
    let question = |n: u32| format!("Question {n} {long}\n\n#answer[SECRET]\n\n");
    let text: String = (1..=4).map(question).collect();
    let styles = "doc { slide-overflow: split; }\nanswer { rule-lines: 1; }\n";
    let of = world(styles, &text);
    let slides = slides(&of);
    assert!(slides.len() > 1);
    // No more lines on the first slide than questions, none lost silently.
    let questions = slides[0].matches("Question ").count();
    let lines: usize = slides.iter().map(|s| drawn(s).len()).sum();
    assert!(lines <= questions, "{lines} {questions}");
    assert!((1..4).contains(&lines), "{lines}");
    let missing = left_out(&of);
    assert!(
        missing.iter().any(|(_, p)| p == "rule-lines"),
        "{missing:?}"
    );
}

#[test]
fn text_stays_clear_of_the_lines_on_a_full_slide() {
    // The body is 195pt high, less the 5% kept free.
    let styles = |n: u32| format!("answer {{ rule-lines: {n}; rule-spacing: 10pt; }}\n");
    let text = "Question\n\n#answer[SECRET]\n\nAfter";
    let mut full = 0;
    for n in 8..20 {
        let of = world(&styles(n), text);
        let slide = slides(&of).remove(0);
        let lines = drawn(&slide).len();
        if lines == 0 {
            let out = left_out(&of);
            assert!(out.iter().any(|(_, p)| p == "rule-lines"), "{n}: {out:?}");
            continue;
        }
        // The text after them keeps their room above it.
        let after = slide.split("<a:p>").find(|p| p.contains("After")).unwrap();
        let space = after.split("<a:spcBef><a:spcPts val=\"").nth(1);
        let space = space.and_then(|s| s.split('"').next()?.parse::<f64>().ok());
        assert!(
            space.is_some_and(|s| s / 100.0 >= f64::from(n) * 10.0),
            "{n}: {after}"
        );
        full = n;
    }
    assert!(full >= 12, "{full}");
}

#[test]
fn a_full_area_keeps_the_lines_of_another() {
    let styles = "slide-layout \"Two\" { title: area(5%, 5%, 90%, 15%); \
                  body: area(5%, 25%, 43%, 65%); side: area(52%, 25%, 43%, 65%); }\n\
                  slide { slide-layout: \"Two\"; slide-overflow: shrink; }\n\
                  card { slide-area: side; }\n";
    let shapes = "#draw(width: 100pt)[\n  #shape(rect((0, 0), (10, 12)))\n]\n\n";
    let text = "Word\n\n".to_owned()
        + &shapes.repeat(2)
        + "End\n\n#card[\nQuestion\n\n#answer[SECRET]\n\nAfter\n]";
    let of = world(styles, &text);
    let slide = slides(&of).remove(0);
    assert_eq!(drawn(&slide).len(), 3, "{:?} {slide}", left_out(&of));
}

#[test]
fn a_box_loses_only_its_lines() {
    // Too full to keep its room.
    let styles = "answer { rule-spacing: 10pt; rule-lines: 10; background: #eeeeff; }\n";
    let text = "= Title\n\nQuestion\n\n#answer[SECRET]\n\n".to_owned() + &"word ".repeat(150);
    let of = world(styles, &text);
    let slide = slides(&of).remove(0);
    assert!(drawn(&slide).is_empty(), "{slide}");
    assert!(slide.contains("EEEEFF"), "{slide}");
    let lines = left_out(&of);
    assert!(lines.iter().any(|(_, p)| p == "rule-lines"), "{lines:?}");
}

#[test]
fn a_split_body_leaves_the_boxes_of_another_area() {
    let styles = "slide-layout \"Two\" { body: area(5%, 5%, 90%, 60%); \
                  foot: area(5%, 70%, 90%, 25%); }\n\
                  slide { slide-layout: \"Two\"; slide-overflow: split; }\n\
                  card { slide-area: foot; background: #eeeeff; }\n";
    let long = format!("{}\n\n", "word ".repeat(90)).repeat(3);
    let of = world(
        styles,
        &format!("{long}#card[\nQuestion\n\n#answer[SECRET]\n]"),
    );
    let slides = slides(&of);
    assert!(slides.len() > 1);
    assert!(slides[0].contains("EEEEFF"), "{}", slides[0]);
}
