//! Alignment points (`align-point`, SPEC §7.1, D-965-2): which point of a
//! margin note or margin figure is level with the line it stands beside.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A page with a margin column 27mm wide, 78mm from its left edge.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 10mm; margin-outer: 32mm; \
                    margin-column: outer, width 27mm, gap 5mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n\
                    paragraph { space-after: 0pt; }\n";

/// A drawing 40pt tall.
const PICTURE: &str = "#draw(unit: 1pt, alt: \"A box.\")[#shape(rect((0, 0), (60, 40)))]";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n\
                    [components]\nmulticol = {}\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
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

/// The baseline of the first run of the first page that shows `word`.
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

/// The top and foot of the first note in the margin column.
#[track_caller]
fn note(pages: &Pages) -> (f64, f64) {
    let mut found = None;
    walk(&pages.pages[0].fragment, Point::zero(), &mut |at, item| {
        if let FragmentItem::Group(group) = item
            && (at.x - Abs::mm(78.0)).to_pt().abs() < 0.01
            && group.size.height < Abs::mm(100.0)
        {
            found.get_or_insert((at.y.to_pt(), (at.y + group.size.height).to_pt()));
        }
    });
    found.expect("a note in the margin")
}

/// The top of the capitals of the line whose baseline is at `baseline`:
/// those of Source Serif 4 are 0.67 of its size tall.
fn cap_top(baseline: f64) -> f64 {
    baseline - 9.0 * 0.67
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.02, "{a} is not {b}");
}

/// The lines before the anchor's, so that a note can stand above it.
const BEFORE: &str = "One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.\n\nSix.\n\nSeven.\n\n";

#[test]
fn each_value_takes_its_point_and_its_partner_on_the_line() {
    let text = format!("{BEFORE}Anchor#sidenote[First words of a note that takes a few lines.].\n");
    let at = |value: &str| {
        let pages = pages(&world(
            &format!("sidenote {{ align-point: {value}; }}\n"),
            &text,
        ));
        (
            note(&pages),
            baseline(&pages, "Anchor"),
            baseline(&pages, "First"),
        )
    };
    let ((top, _), line, first) = at("auto");
    close(first, line);
    let auto = top;
    let ((top, _), line, first) = at("baseline");
    close(first, line);
    close(top, auto);
    let ((top, _), line, _) = at("top");
    close(top, cap_top(line));
    let ((_, foot), line, _) = at("bottom");
    close(foot, line);
    // Half of the face's x-height, 0.475 of its size, above the baseline.
    let ((top, foot), line, _) = at("center");
    close((top + foot) / 2.0, line - 9.0 * 0.475 / 2.0);
}

#[test]
fn a_figure_stands_by_the_baseline_of_its_caption() {
    let text = format!("{BEFORE}Anchor#marginfigure[{PICTURE}][Caption].\n");
    let world = world("marginfigure { align-point: baseline(caption); }\n", &text);
    let pages = pages(&world);
    close(baseline(&pages, "Caption"), baseline(&pages, "Anchor"));
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
}

#[test]
fn a_part_the_element_lacks_is_its_first_baseline_with_a_warning() {
    let text = format!("{BEFORE}Anchor#sidenote[First words.].\n");
    let world = world("sidenote { align-point: baseline(caption); }\n", &text);
    let pages = pages(&world);
    close(baseline(&pages, "First"), baseline(&pages, "Anchor"));
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    let codes: Vec<_> = (checked.diagnostics.iter())
        .map(|d| d.code.as_deref().unwrap_or_default().to_string())
        .collect();
    assert_eq!(codes, ["align-point"]);
}

#[test]
fn a_figure_between_paragraphs_takes_the_line_after_it() {
    let text = format!("{BEFORE}#marginfigure[{PICTURE}][Caption]\n\nAnchor.\n");
    let by_default = pages(&world("", &text));
    close(
        note(&by_default).0,
        cap_top(baseline(&by_default, "Anchor")),
    );
    let by_caption = pages(&world(
        "marginfigure { align-point: baseline(caption); }\n",
        &text,
    ));
    close(
        baseline(&by_caption, "Caption"),
        baseline(&by_caption, "Anchor"),
    );
}

#[test]
fn the_top_of_a_line_is_that_of_its_text() {
    // A fraction makes the line taller, not its text.
    let text = format!("{BEFORE}Anchor $a/(b/c)$#sidenote[First words.].\n");
    let pages = pages(&world("sidenote { align-point: top; }\n", &text));
    close(note(&pages).0, cap_top(baseline(&pages, "Anchor")));
}

#[test]
fn a_point_never_lifts_a_note_above_the_column() {
    let text = format!("Anchor#marginfigure[{PICTURE}][Caption].\n");
    let pages = pages(&world(
        "marginfigure { align-point: bottom; space-before: 0pt; }\n",
        &text,
    ));
    close(note(&pages).0, Abs::mm(12.0).to_pt());
}

#[test]
fn a_note_in_a_column_set_and_one_past_a_wide_block_keep_their_point() {
    let style = "sidenote { align-point: top; }\n\
                 cols { columns: 2; }\nwide { extend: outer; }\n";
    let declared = "#element cols() { kind: block\n body: blocks }\n\
                    #element wide() { kind: block\n body: blocks }\n\n";
    let text = format!("{declared}{BEFORE}#cols[Anchor#sidenote[First words.].]\n");
    let columns = pages(&world(style, &text));
    close(note(&columns).0, cap_top(baseline(&columns, "Anchor")));
    let text =
        format!("{declared}{BEFORE}#wide[Inside#sidenote[First words.].]\n\nAfter the block.\n");
    let past = pages(&world(style, &text));
    close(note(&past).0, cap_top(baseline(&past, "After")));
}

#[test]
fn baseline_names_one_part() {
    let world = world(
        "sidenote { align-point: baseline(\"caption\"); }\n",
        "Text.\n",
    );
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.message.contains("names one part of the element")),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn a_margin_figure_stands_level_by_its_top() {
    // D-965-1: a picture's first baseline is its foot.
    let text = format!("{BEFORE}Anchor#marginfigure[{PICTURE}][Caption].\n");
    let figure = pages(&world("", &text));
    close(note(&figure).0, cap_top(baseline(&figure, "Anchor")));
    let foot = pages(&world("marginfigure { align-point: baseline; }\n", &text));
    assert!(note(&foot).0 < note(&figure).0 - 30.0);
    // One that starts with text is level by it, as a sidenote is.
    let text = format!("{BEFORE}Anchor#marginfigure[Words first.][Caption].\n");
    let words = pages(&world("", &text));
    close(baseline(&words, "Words"), baseline(&words, "Anchor"));
}

#[test]
fn beside_a_picture_or_a_table_a_note_takes_its_edges() {
    // The picture is 40pt tall, and half its line's thickness more at each
    // edge.
    let picture = format!("{BEFORE}#marginfigure[Words.][Caption]\n\n{PICTURE}\n\nAfter.\n");
    let at = |value: &str, text: &str| {
        note(&pages(&world(
            &format!("paragraph {{ leading: 0pt; }}\nmarginfigure {{ align-point: {value}; }}\n"),
            text,
        )))
    };
    let (top, _) = at("auto", &picture);
    close(at("top", &picture).0, top);
    let (_, foot) = at("bottom", &picture);
    assert!((40.0..41.0).contains(&(foot - top)), "{top} {foot}");
    let (from, to) = at("center", &picture);
    close((from + to) / 2.0, (top + foot) / 2.0);
    // A row of a table, broken into the parts of its six lines or whole.
    for breaks in ["true", "false"] {
        let lines = "One\n\ntwo\n\nthree\n\nfour\n\nfive\n\nsix";
        let table = format!(
            "{BEFORE}#marginfigure[Words.][Caption]\n\n\
             #grid(column-tracks: (1fr,))[#cell[{lines}]]\n\nAfter.\n"
        );
        let at = |value: &str| {
            at(
                &format!("{value}; }}\ngrid {{ row-breakable: {breaks}"),
                &table,
            )
        };
        let (top, _) = at("auto");
        let (_, foot) = at("bottom");
        assert!(foot > top + 50.0, "{top} {foot}");
        let (from, to) = at("center");
        close((from + to) / 2.0, (top + foot) / 2.0);
    }
}

#[test]
fn space_beside_an_image_does_not_make_its_line_one_of_text() {
    let image = "#image(\"a.svg\", alt: \"A box.\")";
    // The second is shorter than the text: SVG lengths are CSS pixels.
    for (space, height) in [40, 4]
        .into_iter()
        .flat_map(|h| ["", "#h(18pt)", "~"].map(|space| (space, h)))
    {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"{height}\">\
             <rect width=\"60\" height=\"{height}\"/></svg>"
        );
        let text = format!(
            "{BEFORE}First. \\ {space}{image}{space}#marginfigure[Words.][Caption] \\ Last.\n"
        );
        let at = |value: &str| {
            let mut world = world(
                &format!("marginfigure {{ align-point: {value}; }}\n"),
                &text,
            );
            world.set_file("a.svg", svg.as_bytes()).unwrap();
            note(&pages(&world))
        };
        let (top, _) = at("top");
        let (_, foot) = at("bottom");
        close(foot - top, f64::from(height) * 0.75);
        let (from, to) = at("center");
        close((from + to) / 2.0, (top + foot) / 2.0);
    }
}

#[test]
fn an_image_that_is_a_share_of_its_line_has_the_height_it_is_placed_at() {
    // The figure at the side makes the lines of the paragraph shorter, and
    // the image with them.
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"40\">\
               <rect width=\"60\" height=\"40\"/></svg>";
    let text = format!(
        "{BEFORE}#figure[{PICTURE}][Side]\n\nFirst. \\ #image(\"a.svg\", alt: \"A box.\", width: 50%)\
         #marginfigure[Words.][Caption] \\ Last.\n"
    );
    let at = |value: &str| {
        let style = format!(
            "figure {{ placement: wrap; width: 60%; }}\nmarginfigure {{ align-point: {value}; }}\n"
        );
        let mut world = world(&style, &text);
        world.set_file("a.svg", svg.as_bytes()).unwrap();
        pages(&world)
    };
    let (pages, mut height) = (at("top"), None);
    walk(&pages.pages[0].fragment, Point::zero(), &mut |_, item| {
        if let FragmentItem::Image(image) = item {
            height = Some(image.size.height.to_pt());
        }
    });
    let height = height.expect("the image");
    assert!(height < 50.0, "{height}");
    close(note(&at("bottom")).1 - note(&pages).0, height);
}

#[test]
fn a_note_beside_a_row_before_a_wide_block_stays_there() {
    let style = "wide { extend: outer; space-before: 6pt; }\n";
    let text = format!(
        "#element wide() {{ kind: block\n body: blocks }}\n\n{BEFORE}\
         #marginfigure[Words.][C]\n\n#grid(column-tracks: (1fr,))[#cell[One\n\ntwo\n\nthree\n\nfour]]\n\n\
         #wide[Inside.]\n\nAfter.\n"
    );
    let pages = pages(&world(style, &text));
    assert!(baseline(&pages, "Words") < baseline(&pages, "Inside"));
}

#[test]
fn a_line_that_is_a_formula_alone_has_its_baseline() {
    let text = format!("{BEFORE}$17 = (a/b)/c$#sidenote[Words.]\n");
    let formula = pages(&world("", &text));
    close(baseline(&formula, "Words"), baseline(&formula, "17"));
}

#[test]
fn a_picture_beside_a_formula_leaves_its_line_one_of_text() {
    let image = "#image(\"a.svg\", alt: \"A box.\")";
    let text = format!("{BEFORE}$17 = (a/b)/c$ {image}#sidenote[Words.]\n");
    let mut world = world("", &text);
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"80\">\
               <rect width=\"60\" height=\"80\"/></svg>";
    world.set_file("a.svg", svg.as_bytes()).unwrap();
    let pages = pages(&world);
    close(baseline(&pages, "Words"), baseline(&pages, "17"));
}

#[test]
fn the_mark_of_a_note_does_not_make_a_pictures_line_one_of_text() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"80\">\
               <rect width=\"60\" height=\"80\"/></svg>";
    let top = |numbering: &str| {
        let style = format!(
            "sidenote {{ align-point: top; baseline-shift: 0.35em; font-size: 0.7em; {numbering} }}\n"
        );
        let text = format!(
            "{BEFORE}First. \\ #image(\"a.svg\", alt: \"A box.\")#sidenote[Words.] \\ Last.\n"
        );
        let mut world = world(&style, &text);
        world.set_file("a.svg", svg.as_bytes()).unwrap();
        note(&pages(&world)).0
    };
    close(top("numbering: \"1\";"), top(""));
}

/// The mark is the only text a picture's own point can go by, and the note
/// goes with the picture.
#[test]
fn a_note_follows_a_picture_that_hangs_from_a_mark() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"80\">\
               <rect width=\"60\" height=\"80\"/></svg>";
    let style = "image { align-point: top; }\nparagraph { leading: 0pt; }\n\
                 sidenote { align-point: top; numbering: \"1\"; baseline-shift: 0.35em; \
                 font-size: 0.7em; }\n";
    let text =
        format!("{BEFORE}First. \\ #image(\"a.svg\", alt: \"A box.\")#sidenote[Words.] \\ Last.\n");
    let mut world = world(style, &text);
    world.set_file("a.svg", svg.as_bytes()).unwrap();
    let pages = pages(&world);
    let mut picture = None;
    walk(&pages.pages[0].fragment, Point::zero(), &mut |at, item| {
        if let FragmentItem::Image(_) = item {
            picture.get_or_insert(at.y.to_pt());
        }
    });
    let (top, picture) = (note(&pages).0, picture.unwrap());
    // The note's own capitals start a little below its box.
    assert!((picture - 5.0..=picture).contains(&top), "{top} {picture}");
}

#[test]
fn a_figure_stays_below_the_wide_block_before_its_line() {
    let style = "wide { extend: outer; }\nmarginfigure { align-point: bottom; }\n";
    let text = format!(
        "#element wide() {{ kind: block\n body: blocks }}\n\n{BEFORE}\
         #wide[Inside.]\n\nAfter#marginfigure[{PICTURE}][Caption].\n"
    );
    let pages = pages(&world(style, &text));
    assert!(note(&pages).0 > baseline(&pages, "Inside"));
}

#[test]
fn a_picture_after_the_first_words_leaves_a_figure_level_by_them() {
    let text = format!("{BEFORE}Anchor#marginfigure[Some words before {PICTURE}][Caption].\n");
    // The picture is on the second line, in the column's width.
    let pages = pages(&world(
        "marginfigure paragraph { font-size: 12pt; }\n",
        &text,
    ));
    close(baseline(&pages, "Some"), baseline(&pages, "Anchor"));
}
