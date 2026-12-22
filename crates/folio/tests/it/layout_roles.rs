//! Layout roles (SPEC §4.3, §7.5, #966): an element's kind says where
//! layout puts it unless a stylesheet's `placement` says otherwise, so one
//! source sets a block in the margin of one layout and in the text of
//! another.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A page with a margin column 27mm wide, 5mm right of a body of 63mm.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 10mm; margin-outer: 32mm; \
                    margin-column: outer, width 27mm, gap 5mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n";

/// A block and a margin note the project declares.
const DECLARED: &str = "#element equipment() { kind: block }\n\
                        #element recall() { kind: note }\n\n";

const TEXT: &str = "Before stands here.\n\n\
                    #equipment[Apparatus list.]\n\n\
                    After stands here#recall[Reminder.] and goes on.\n\n\
                    Last stands here.\n";

fn world(manifest: &str, style: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"main.fsty\"]\n{manifest}"
    );
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world
        .set_source("main.fol", &format!("{DECLARED}{text}"))
        .unwrap();
    world
}

/// The pages of a build without errors.
#[track_caller]
fn pages(world: &World) -> Pages {
    assert_eq!(errors(world), Vec::<String>::new());
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

#[track_caller]
fn set(style: &str, text: &str) -> Pages {
    pages(&world("", style, text))
}

/// The errors of the build, each with its hints.
fn errors(world: &World) -> Vec<String> {
    folio::check(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| {
            let hints: Vec<&str> = d.hints.iter().map(|h| h.as_str()).collect();
            format!("{} ({})", d.message, hints.join("; "))
        })
        .collect()
}

/// Every glyph run: its page, where its baseline starts, and its text.
fn runs(pages: &Pages) -> Vec<(usize, Point, String)> {
    fn walk(fragment: &Fragment, at: Point, page: usize, out: &mut Vec<(usize, Point, String)>) {
        for (pos, item) in &fragment.items {
            let here = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, here, page, out),
                FragmentItem::Text(run) => {
                    let text = run
                        .glyphs
                        .iter()
                        .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                        .collect();
                    out.push((page, here, text));
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (i, page) in pages.pages.iter().enumerate() {
        walk(&page.fragment, Point::zero(), i, &mut out);
    }
    out
}

/// The page and the baseline of the first run that shows `word`.
#[track_caller]
fn find(pages: &Pages, word: &str) -> (usize, Point) {
    runs(pages)
        .into_iter()
        .find(|(.., text)| text.contains(word))
        .map(|(page, at, _)| (page, at))
        .unwrap_or_else(|| panic!("no run shows {word:?}: {:?}", runs(pages)))
}

fn in_margin(at: Point) -> bool {
    at.x >= Abs::mm(10.0 + 63.0 + 5.0) - Abs::pt(0.01)
}

fn close(a: Abs, b: Abs) -> bool {
    (a.to_pt() - b.to_pt()).abs() < 0.01
}

/// The baselines of the runs in the body, top to bottom.
fn body(pages: &Pages) -> Vec<(usize, Point)> {
    runs(pages)
        .into_iter()
        .filter(|(_, at, _)| !in_margin(*at))
        .map(|(page, at, _)| (page, at))
        .collect()
}

#[test]
fn a_block_in_the_margin_stands_level_with_the_block_after_it() {
    let pages = set("equipment { placement: margin; }\n", TEXT);
    let (_, apparatus) = find(&pages, "Apparatus");
    let (_, after) = find(&pages, "After");
    assert!(in_margin(apparatus), "{apparatus:?}");
    assert!(close(apparatus.y, after.y), "{apparatus:?} {after:?}");
    // The body is what it is without the block.
    let without = TEXT.replace("#equipment[Apparatus list.]\n\n", "");
    assert_eq!(body(&pages), body(&set("", &without)));
}

#[test]
fn a_margin_block_at_the_end_stands_level_with_the_line_before_it() {
    for ending in [
        "#equipment[Apparatus list.]\n",
        "#recall[Apparatus list.]\n",
    ] {
        let pages = set(
            "equipment { placement: margin; }\n",
            &format!("First stands here.\n\nLast stands here.\n\n{ending}"),
        );
        let (_, note) = find(&pages, "Apparatus");
        assert!(in_margin(note), "{ending}: {note:?}");
        assert!(
            close(note.y, find(&pages, "Last").1.y),
            "{ending}: {note:?}"
        );
        assert_eq!(
            body(&pages),
            body(&set("", "First stands here.\n\nLast stands here.\n"))
        );
    }
}

#[test]
fn a_margin_block_that_ends_an_answer_stands_beside_its_last_line() {
    for space in ["rule-lines: 6;", "space-height: 60mm;"] {
        let pages = set(
            &format!(
                "equipment {{ placement: margin; }}\n\
                 figure {{ display: overlay; {space} }}\n"
            ),
            "Before stands here.\n\n#figure[First stands here.\n\nLast stands here.\n\n\
             #equipment[Apparatus list.]]\n\nAfter stands here.\n",
        );
        let [last, note] = ["Last", "Apparatus"].map(|w| find(&pages, w).1);
        assert!(in_margin(note), "{space}: {note:?}");
        assert!(close(note.y, last.y), "{space}: {note:?} {last:?}");
    }
}

#[test]
fn a_margin_figure_with_bleed_leaves_an_answers_lines_alone() {
    let answer = |inside: &str| {
        set(
            "figure.rig { placement: margin; bleed: body 20mm; }\n\
             figure.answer { display: overlay; rule-lines: 6; }\n",
            &format!(
                "Before stands here.\n\n#figure(class: \"answer\")[{inside}First stands here.\n\n\
                 Last stands here.]\n\nAfter stands here.\n"
            ),
        )
    };
    let pages = answer("#figure(class: \"rig\")[Apparatus list.]\n\n");
    assert!(in_margin(find(&pages, "Apparatus").1));
    assert_eq!(body(&pages), body(&answer("")));
    // Nor does one written before the answer, which stands where the
    // paper's empty space does.
    let outside = |bleed: &str| {
        let pages = set(
            &format!(
                "figure.rig {{ placement: margin; {bleed} }}\n\
                 figure.answer {{ display: overlay; rule-lines: 6; }}\n"
            ),
            "Before stands here.\n\n#figure(class: \"rig\")[Apparatus list.]\n\n\
             #figure(class: \"answer\")[First stands here.]\n",
        );
        assert!(in_margin(find(&pages, "Apparatus").1));
        body(&pages)
    };
    assert_eq!(outside("bleed: body 20mm;"), outside(""));
}

#[test]
fn a_margin_note_on_its_own_leaves_no_empty_line() {
    let alone = set(
        "",
        "One stands here.\n\n#recall[Reminder.]\n\nTwo stands here.\n",
    );
    let (_, note) = find(&alone, "Reminder");
    assert!(in_margin(note));
    assert!(close(note.y, find(&alone, "Two").1.y));
    assert_eq!(
        body(&alone),
        body(&set("", "One stands here.\n\nTwo stands here.\n"))
    );
}

#[test]
fn a_margin_block_before_a_table_stands_level_with_its_top() {
    let pages = set(
        "equipment { placement: margin; }\n",
        "Before stands here.\n\n#equipment[Apparatus list.]\n\n\
         #grid[\n  #cell[One.]\n]\n\nAfter stands here.\n",
    );
    let [before, note, after] = ["Before", "Apparatus", "After"].map(|w| find(&pages, w).1);
    assert!(in_margin(note), "{note:?}");
    assert!(before.y < note.y && note.y < after.y, "{note:?}");
}

#[test]
fn a_document_of_a_margin_block_alone_shows_it() {
    let pages = set(
        "equipment { placement: margin; }\n",
        "#equipment[Apparatus list.]\n",
    );
    assert!(in_margin(find(&pages, "Apparatus").1));
}

#[test]
fn a_note_placed_here_is_a_block_after_its_paragraph() {
    let pages = set("recall { placement: here; }\n", TEXT);
    let [after, note, last] = ["After", "Reminder", "Last"].map(|w| find(&pages, w).1);
    assert!(!in_margin(note), "{note:?}");
    assert!(
        after.y < note.y && note.y < last.y,
        "{after:?} {note:?} {last:?}"
    );
}

#[test]
fn a_block_floats_where_its_placement_says() {
    // `top` puts it above the text before it, `bottom` below what follows.
    let top = set("equipment { placement: top; }\n", TEXT);
    assert!(find(&top, "Apparatus").1.y < find(&top, "Before").1.y);
    let bottom = set("equipment { placement: bottom; }\n", TEXT);
    assert!(find(&bottom, "Apparatus").1.y > find(&bottom, "Last").1.y);
    // `float` is what `auto` is for a figure.
    let filler = "Filler stands here.\n\n".repeat(18);
    let text = format!(
        "{filler}#equipment[Apparatus list.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.]\n\nAfter it.\n"
    );
    let float = set("equipment { placement: float; }\n", &text);
    let auto = text.replace("#equipment[", "#figure[");
    let auto = set(
        "figure { placement: auto; space-before: 0pt; space-after: 0pt; }\n",
        &auto,
    );
    assert_eq!(find(&float, "After").0, find(&auto, "After").0);
    assert_eq!(find(&float, "Apparatus").0, find(&auto, "Apparatus").0);
}

#[test]
fn a_figure_in_the_margin_is_numbered_with_the_figures() {
    let text = "One @a and @b.\n\n#figure(caption: [Beside.])[Drawn] <a>\n\n\
                Middle stands here.\n\n#figure(class: \"wide\", caption: [Within.])[Set] <b>\n";
    let pages = set(
        "figure { placement: margin; }\nfigure.wide { placement: here; }\n",
        text,
    );
    assert!(in_margin(find(&pages, "Beside").1));
    assert!(!in_margin(find(&pages, "Within").1));
    let all: String = runs(&pages).into_iter().map(|(.., text)| text).collect();
    assert!(
        all.replace('\u{a0}', " ").contains("Figure 1 and Figure 2"),
        "{all}"
    );
}

#[test]
fn variants_place_one_element_each_their_own_way() {
    let manifest = "\n[variants.notes]\ntargets = [\"pdf\"]\nstyles = [\"notes.fsty\"]\n\n\
                    [variants.sheet]\ntargets = [\"pdf\"]\nstyles = [\"sheet.fsty\"]\n";
    let mut world = world(manifest, "", TEXT);
    world
        .set_source("notes.fsty", "equipment { placement: margin; }\n")
        .unwrap();
    world
        .set_source(
            "sheet.fsty",
            "page { margin-column: none; }\nrecall { placement: here; }\n",
        )
        .unwrap();
    for (variant, margin) in [("notes", true), ("sheet", false)] {
        let name = &folio::Name::new(variant).unwrap();
        let checked = folio::check(&world, Target::Pdf, Some(name)).unwrap();
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        let pages = folio::pages(&world, Target::Pdf, Some(name))
            .unwrap()
            .unwrap();
        for word in ["Apparatus", "Reminder"] {
            assert_eq!(in_margin(find(&pages, word).1), margin, "{variant} {word}");
        }
    }
}

#[test]
fn a_margin_block_without_a_margin_column_is_an_error() {
    let world = world(
        "",
        "page { margin-column: none; }\nequipment { placement: margin; }\n",
        "Before.\n\n#equipment[Apparatus list.]\n\nAfter.\n",
    );
    let errors = errors(&world);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("no margin column"), "{errors:?}");
    assert!(errors[0].contains("placement: here"), "{errors:?}");
}

#[test]
fn a_margin_block_in_a_table_cell_is_an_error() {
    let world = world(
        "",
        "equipment { placement: margin; }\n",
        "#grid[\n  #cell[#equipment[Apparatus list.]]\n  #cell[Other.]\n]\n",
    );
    let errors = errors(&world);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("from inside a table cell"), "{errors:?}");
}

#[test]
fn margin_blocks_are_laid_out_the_same_after_an_edit() {
    // The page cache tells margin blocks apart: an edit to one, or beside
    // one, gives what a fresh world gives.
    let long = |note: &str, tail: &str| {
        let mut text = String::new();
        for i in 0..30 {
            text.push_str(&format!("Paragraph {i} stands here.\n\n"));
            if i % 7 == 3 {
                text.push_str(&format!("#equipment[Apparatus {i} {note}.]\n\n"));
            }
        }
        text + tail
    };
    let style = "equipment { placement: margin; }\n";
    let mut kept = world("", style, &long("list", "End.\n"));
    pages(&kept);
    for (note, tail) in [
        ("list which is longer now, over lines", "End.\n"),
        ("list", "End.\n\n#equipment[Closing.]\n"),
        ("", "End of it.\n"),
    ] {
        let text = long(note, tail);
        kept.set_source("main.fol", &format!("{DECLARED}{text}"))
            .unwrap();
        assert_eq!(runs(&pages(&kept)), runs(&set(style, &text)), "{note:?}");
    }
    // So does an edit that only moves a block between the margin and the
    // text.
    for placement in ["here", "margin", "float"] {
        let style = format!("equipment {{ placement: {placement}; }}\n");
        kept.set_source("main.fsty", &format!("{PAGE}{style}"))
            .unwrap();
        assert_eq!(
            runs(&pages(&kept)),
            runs(&set(&style, &long("", "End of it.\n"))),
            "{placement}"
        );
    }
}

#[test]
fn a_margin_block_in_a_column_set_goes_to_the_page_margin() {
    let mut world = world(
        "\n[components]\nmulticol = {}\n",
        "equipment { placement: margin; }\n.two { columns: 2; column-gap: 12pt; }\n",
        "#section(class: \"two\")[\n= Columns\n\nOne stands here.\n\n\
         #equipment[Apparatus list.]\n\nTwo stands here.\n\nThree stands here.\n]\n",
    );
    let first = pages(&world);
    let (_, note) = find(&first, "Apparatus");
    assert!(in_margin(note), "{note:?}");
    assert!(close(note.y, find(&first, "Two").1.y), "{note:?}");
    let text = "#section(class: \"two\")[\n= Columns\n\nOne stands here.\n\nTwo stands here.\n\n\
                Three stands here.\n\n#equipment[Apparatus list.]\n]\n";
    world
        .set_source("main.fol", &format!("{DECLARED}{text}"))
        .unwrap();
    let last = pages(&world);
    let (_, note) = find(&last, "Apparatus");
    assert!(in_margin(note), "{note:?}");
    assert!(close(note.y, find(&last, "Three").1.y), "{note:?}");
}

#[test]
fn on_slides_blocks_stay_where_they_are_written() {
    let world = world(
        "",
        "equipment { placement: top; }\n",
        "#slide[\n= Title\n\nBefore stands here.\n\n#equipment[Apparatus list.]\n\n\
         After stands here.\n]\n",
    );
    let pages = pages(&world);
    let [before, block, after] = ["Before", "Apparatus", "After"].map(|w| find(&pages, w).1);
    assert!(before.y < block.y && block.y < after.y, "{block:?}");
}

#[test]
fn a_margin_block_after_a_column_set_is_set_once_beside_its_end() {
    let mut text = String::from("#section(class: \"two\")[\n= Columns\n\n");
    for i in 0..60 {
        text.push_str(&format!("Paragraph {i} stands here over two lines.\n\n"));
    }
    text.push_str("]\n\n#equipment[Apparatus list.]\n");
    let world = world(
        "\n[components]\nmulticol = {}\n",
        "equipment { placement: margin; }\n.two { columns: 2; column-gap: 12pt; }\n",
        &text,
    );
    let pages = pages(&world);
    assert!(pages.pages.len() > 1);
    let shown: Vec<usize> = runs(&pages)
        .into_iter()
        .filter(|(.., text)| text.contains("Apparatus"))
        .map(|(page, ..)| page)
        .collect();
    assert_eq!(shown, [pages.pages.len() - 1]);
}

#[test]
fn an_edit_to_a_margin_block_that_ends_a_column_set_shows() {
    let style = "equipment { placement: margin; }\n.two { columns: 2; column-gap: 12pt; }\n";
    let manifest = "\n[components]\nmulticol = {}\n";
    let text = |note: &str| {
        format!(
            "#section(class: \"two\")[\nOne stands here.\n\nTwo.\n\n#equipment[{note} list.]\n]\n"
        )
    };
    let mut kept = world(manifest, style, &text("Apparatus"));
    pages(&kept);
    kept.set_source("main.fol", &format!("{DECLARED}{}", text("Safety")))
        .unwrap();
    assert!(in_margin(find(&pages(&kept), "Safety").1));
}

#[test]
fn a_margin_block_inside_a_note_is_a_block_of_the_note() {
    for note in ["equipment", "marginfigure"] {
        let pages = set(
            "equipment, figure { placement: margin; }\n",
            &format!(
                "Before stands here.\n\n#{note}[\n  Outer.\n\n  #figure(caption: [Within.])[Drawn]\n]\n\nAfter.\n"
            ),
        );
        let [outer, inner] = ["Outer", "Within"].map(|w| find(&pages, w).1);
        assert!(in_margin(inner) && inner.y > outer.y, "{note}: {inner:?}");
    }
}

#[test]
fn a_margin_block_inside_a_float_is_an_error() {
    let text =
        "Before.\n\n#figure(caption: [Rig.])[\n  Drawn.\n\n  #equipment[Apparatus list.]\n]\n";
    let errors = errors(&world(
        "",
        "equipment { placement: margin; }\nfigure { placement: auto; }\n",
        text,
    ));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("from inside a float"), "{errors:?}");
    // A figure kept in the text is no such float.
    let pages = set("equipment { placement: margin; }\n", text);
    assert!(in_margin(find(&pages, "Apparatus").1));
}

#[test]
fn a_margin_block_does_not_widen_a_fitted_block() {
    let style = "equipment { placement: margin; }\nsection.fit { width: fit-content; \
                 align: end; }\n";
    let x = |text: &str| find(&set(style, text), "Short").1.x;
    let alone = x("#section(class: \"fit\")[Short.]\n");
    let with = x(
        "#section(class: \"fit\")[Short.\n\n#equipment[A long list of the apparatus you need.]]\n",
    );
    assert!(close(alone, with), "{alone:?} {with:?}");
}

#[test]
fn word_and_powerpoint_say_they_place_by_kind() {
    let world = world(
        "",
        "equipment { placement: margin; }\nrecall { placement: here; }\n\
         figure { placement: here; }\n",
        &format!("{TEXT}\n#figure[Drawn]\n"),
    );
    let messages: Vec<String> = folio::check(&world, Target::Docx, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .filter(|m| m.contains("placement"))
        .collect();
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages[0].contains("it is set in the text"),
        "{messages:?}"
    );
    assert!(
        messages[1].contains("it is set as a margin note"),
        "{messages:?}"
    );
}

#[test]
fn declared_notes_and_margin_blocks_are_notes_in_pdf() {
    let notes = |style: &str| {
        let compiled = folio::compile(&world("", style, TEXT), Target::Pdf, None).unwrap();
        let output = compiled.output.expect("the build has no errors");
        String::from_utf8_lossy(&output).matches("/S/Note").count()
    };
    assert_eq!(notes(""), 1);
    assert_eq!(notes("recall { placement: here; }\n"), 1);
    assert_eq!(notes("equipment { placement: margin; }\n"), 2);
}
