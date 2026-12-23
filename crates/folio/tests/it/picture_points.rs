//! The points of pictures (`center`, `baseline`, and `align-point` on a
//! picture in a line, SPEC §7.1, D-965-3).

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

const PAGE: &str = "page { page-size: 120mm 148mm; margin-inner: 10mm; margin-outer: 10mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n\
                    paragraph { space-after: 0pt; leading: 0pt; }\n";

/// 60 by 40 CSS pixels, 45 by 30pt.
const SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"40\">\
                   <rect width=\"60\" height=\"40\"/></svg>";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world.set_file("a.svg", SVG.as_bytes()).unwrap();
    world
}

fn pages(style: &str, text: &str) -> Pages {
    folio::pages(&world(style, text), Target::Pdf, None)
        .unwrap()
        .unwrap()
}

/// Calls `see` with every item of the first page and where it stands.
fn walk(fragment: &Fragment, at: Point, see: &mut dyn FnMut(Point, &FragmentItem)) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        see(here, item);
        if let FragmentItem::Group(group) = item {
            walk(group, here, see);
        }
    }
}

/// The baseline of the first run that shows `word`.
#[track_caller]
fn baseline(pages: &Pages, word: &str) -> f64 {
    let mut found = None;
    walk(&pages.pages[0].fragment, Point::zero(), &mut |at, item| {
        if let FragmentItem::Text(run) = item
            && run.text.contains(word)
        {
            found.get_or_insert(at.y.to_pt());
        }
    });
    found.unwrap_or_else(|| panic!("no run shows {word:?}"))
}

/// The left, top, right and bottom edges of the first picture: an image, or
/// the box of a drawing.
#[track_caller]
fn picture(pages: &Pages) -> [f64; 4] {
    let mut found = None;
    walk(&pages.pages[0].fragment, Point::zero(), &mut |at, item| {
        let edges = match item {
            FragmentItem::Image(image) => [
                Abs::zero(),
                Abs::zero(),
                image.size.width,
                image.size.height,
            ],
            FragmentItem::Group(group)
                if !group.items.is_empty()
                    && (group.items.iter())
                        .all(|(_, item)| matches!(item, FragmentItem::Shape { .. })) =>
            {
                [
                    Abs::zero(),
                    Abs::zero(),
                    group.size.width,
                    group.size.height,
                ]
            }
            _ => return,
        };
        let [l, t, r, b] = edges;
        found.get_or_insert([at.x + l, at.y + t, at.x + r, at.y + b].map(Abs::to_pt));
    });
    found.expect("a picture")
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.05, "{a} is not {b}");
}

/// The middle of the body, 100mm wide from 10mm.
fn middle() -> f64 {
    Abs::mm(60.0).to_pt()
}

const CENTRED: &str = "doc { align: center; }\n";

#[test]
fn a_centred_picture_is_centred_by_its_own_centre() {
    let image = |fields: &str| {
        picture(&pages(
            CENTRED,
            &format!("#image(\"a.svg\", alt: \"A box.\"{fields})\n"),
        ))
    };
    let [left, _, right, _] = image("");
    close((left + right) / 2.0, middle());
    let [left, _, right, _] = image(", center: (20%, 50%)");
    close(right - left, 45.0);
    close(left + 9.0, middle());
    // Marks hung in the margin take no room beside it.
    let [marked, ..] = picture(&pages(
        &format!(
            "{CENTRED}paragraph {{ trailer: align-end(\"(2)\"); trailer-position: margin; }}\n"
        ),
        "#image(\"a.svg\", alt: \"A box.\", center: (20%, 50%))\n",
    ));
    close(marked, left);
    // The coordinate 1 of a drawing 4 units wide.
    let drawing = |fields: &str| {
        picture(&pages(
            CENTRED,
            &format!(
                "#draw(unit: 10pt, alt: \"A box.\"{fields})[\
                 #shape(rect((0, 0), (4, 3)))]\n"
            ),
        ))
    };
    let [plain, ..] = drawing("");
    let [moved, ..] = drawing(", center: (1, 0)");
    close(moved - plain, 10.0);
}

#[test]
fn a_picture_with_words_beside_it_is_centred_with_them() {
    let line = |fields: &str| {
        picture(&pages(
            CENTRED,
            &format!("Words #image(\"a.svg\", alt: \"A box.\"{fields}) beside.\n"),
        ))[0]
    };
    close(line(""), line(", center: (20%, 50%)"));
}

#[test]
fn a_picture_never_leaves_its_line_to_be_centred() {
    let text = "#image(\"a.svg\", alt: \"A box.\", width: 90%, center: (0%, 50%))\n";
    let world = world(
        &format!("{CENTRED}image {{ width: 90%; }}\n"),
        &text.replace(", width: 90%", ""),
    );
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let [_, _, right, _] = picture(&pages);
    close(right, Abs::mm(110.0).to_pt());
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    let limited: Vec<_> = (checked.diagnostics.iter())
        .filter(|d| d.code.as_deref() == Some("align-center-limited"))
        .collect();
    assert_eq!(limited.len(), 1, "{:?}", checked.diagnostics);
}

#[test]
fn a_picture_in_a_line_stands_by_its_point() {
    let at = |value: &str, fields: &str| {
        let pages = pages(
            &format!("image {{ align-point: {value}; }}\n"),
            &format!("Anchor #image(\"a.svg\", alt: \"A box.\"{fields}) after.\n"),
        );
        let [_, top, _, bottom] = picture(&pages);
        close(bottom - top, 30.0);
        let line = baseline(&pages, "Anchor");
        (line - top, line - bottom)
    };
    close(at("auto", "").1, 0.0);
    close(at("bottom", ", baseline: 50%").1, 0.0);
    // Source Serif 4's capitals are 0.67em tall, its "x" 0.475em.
    close(at("top", "").0, 9.0 * 0.67);
    let (up, down) = at("center", "");
    close((up + down) / 2.0, 9.0 * 0.475 / 2.0);
    // Its own centre, a third from its top.
    close(
        at("center", ", center: (50%, 30%)").0 - 9.0,
        9.0 * 0.475 / 2.0,
    );
    // Its own baseline, given from its top.
    close(at("auto", ", baseline: 80%").1, -6.0);
    close(at("baseline", ", baseline: 80%").1, -6.0);
}

#[test]
fn a_lowered_picture_makes_room_below_its_line() {
    let below = |fields: &str| {
        let pages = pages(
            "",
            &format!("Anchor #image(\"a.svg\", alt: \"A box.\"{fields}) after. \\ Below.\n"),
        );
        (
            picture(&pages)[3],
            baseline(&pages, "Below"),
            baseline(&pages, "Anchor"),
        )
    };
    let (foot, next, _) = below(", baseline: 0%");
    assert!(next > foot, "{next} {foot}");
    let (_, plain, line) = below("");
    assert!(plain - line < 15.0);
}

#[test]
fn a_drawing_s_baseline_is_in_its_coordinates_and_a_marker_stands_on_it() {
    let list = |fields: &str| {
        let pages = pages(
            "",
            &format!(
                "+ #draw(unit: 10pt, alt: \"A box.\"{fields})[\
                 #shape(rect((0, 0), (4, 3)))]\n"
            ),
        );
        baseline(&pages, "1") - picture(&pages)[1]
    };
    // Half the line's thickness is above the drawing's top edge.
    let [one, three] = [", baseline: 1", ", baseline: 3"].map(list);
    close(one - three, 20.0);
    assert!((0.0..1.0).contains(&three), "{three}");
    assert!(list("") > 30.0);
}

#[test]
fn points_that_are_no_points_are_errors_at_the_picture() {
    for (text, wants) in [
        ("#image(\"a.svg\", alt: \"A.\", center: 3)", "two shares"),
        (
            "#image(\"a.svg\", alt: \"A.\", baseline: 3pt)",
            "share of its height",
        ),
        (
            "#image(\"a.svg\", alt: \"A.\", baseline: 100000%)",
            "within ±1,000%",
        ),
        (
            "#draw(alt: \"A.\", center: (1, 2, 3))[]",
            "array of two numbers",
        ),
        (
            "#draw(alt: \"A.\", baseline: 2000000)[]",
            "within ±1,000,000",
        ),
    ] {
        let checked = folio::check(&world("", &format!("{text}\n")), Target::Pdf, None).unwrap();
        assert!(
            checked
                .diagnostics
                .iter()
                .any(|d| d.message.contains(wants)),
            "{text}: {:?}",
            checked.diagnostics
        );
    }
}

#[test]
fn a_part_named_on_a_picture_is_warned_of() {
    let world = world(
        "image { align-point: baseline(caption); }\n",
        "#image(\"a.svg\", alt: \"A box.\")\n",
    );
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(
        (checked.diagnostics.iter()).any(|d| d.code.as_deref() == Some("align-point")),
        "{:?}",
        checked.diagnostics
    );
}

/// The `align-point` of a drawing with text wrapped around it is the
/// float's, which says once that it has no such part.
#[test]
fn a_part_named_on_a_wrapped_drawing_is_warned_of_once() {
    let world = world(
        "draw { placement: wrap; width: 45pt; align-point: baseline(caption); }\n",
        "#draw(alt: \"A box.\")[#shape(rect((0, 0), (3, 2)))]\n\nWords beside it.\n",
    );
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    let found = (checked.diagnostics.iter())
        .filter(|d| d.code.as_deref() == Some("align-point"))
        .count();
    assert_eq!(found, 1, "{:?}", checked.diagnostics);
    // An image in a line does not leave it, and keeps its own point.
    let top = |style: &str| {
        let text = "Words #image(\"a.svg\", alt: \"A box.\") beside.\n";
        picture(&pages(
            &format!("image {{ align-point: top; {style} }}\n"),
            text,
        ))
    };
    assert_eq!(top("placement: wrap;"), top(""));
}

#[test]
fn an_indent_does_not_move_a_picture_off_the_middle() {
    let left = |style: &str| {
        let text = "#image(\"a.svg\", alt: \"A box.\", center: (20%, 50%))\n";
        picture(&pages(&format!("{CENTRED}{style}"), text))[0]
    };
    close(left("paragraph { indent: 20pt; }\n") + 9.0, middle());
    let boxed = "image { padding: 0pt 4pt 0pt 12pt; }\n";
    close(left(boxed) + 9.0, middle());
}

#[test]
fn a_picture_alone_on_its_line_stands_by_its_own_baseline() {
    let bottom = |value: &str, fields: &str| {
        let pages = pages(
            &format!("image {{ align-point: {value}; }}\n"),
            &format!("#image(\"a.svg\", alt: \"A box.\"{fields})\n\nBelow.\n"),
        );
        baseline(&pages, "Below") - picture(&pages)[3]
    };
    let plain = bottom("auto", "");
    for value in ["top", "center", "bottom"] {
        close(bottom(value, ""), plain);
    }
    close(
        bottom("top", ", baseline: 50%"),
        bottom("auto", ", baseline: 50%"),
    );
}

#[test]
fn a_picture_is_level_with_the_tallest_text_of_its_own_line() {
    let top = |text: &str, word: &str| {
        let pages = pages(
            "image { align-point: top; }\n.big { font-size: 20pt; }\n",
            &text.replace("IMG", "#image(\"a.svg\", alt: \"A box.\")"),
        );
        baseline(&pages, word) - picture(&pages)[1]
    };
    close(
        top("#styled(class: \"big\")[Tall] low IMG.\n", "Tall"),
        20.0 * 0.67,
    );
    // The first line's text is another line's.
    let second = "#styled(class: \"big\")[Tall] \\ IMG low.\n";
    close(top(second, "low"), 9.0 * 0.67);
}

#[test]
fn a_note_beside_a_centred_picture_does_not_move_it() {
    let column = "page { margin-inner: 10mm; margin-outer: 60mm; \
                  margin-column: outer, width 40mm, gap 5mm; }\n";
    let at = |style: &str, before: &str, after: &str| {
        let text =
            format!("{before}#image(\"a.svg\", alt: \"A box.\", center: (20%, 50%)){after}\n");
        picture(&pages(&format!("{CENTRED}{column}{style}"), &text))
    };
    let note = "#sidenote[A note.]";
    let boxed = "image { padding: 0pt 4pt 0pt 12pt; }\n";
    let hung = "paragraph { trailer: align-end(\"(2)\"); trailer-position: margin; }\n";
    for style in ["", boxed, hung, "paragraph { indent: 20pt; }\n"] {
        let alone = at(style, "", "");
        for (before, after) in [(note, ""), ("", note), (note, note)] {
            assert_eq!(at(style, before, after), alone, "{style} {before} {after}");
        }
    }
    // The warning of a picture without room still names it.
    let world = world(
        &format!("{CENTRED}{column}image {{ width: 90%; }}\n"),
        &format!("{note}#image(\"a.svg\", alt: \"A box.\", center: (0%, 50%))\n"),
    );
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(
        (checked.diagnostics.iter()).any(|d| d.code.as_deref() == Some("align-center-limited")),
        "{:?}",
        checked.diagnostics
    );
}
