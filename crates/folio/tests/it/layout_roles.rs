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
    world.set_office_mode(folio::OfficeMode::MatchPdf);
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

/// The part `name` of an Office build without errors, and the build's
/// messages.
#[track_caller]
fn office(world: &World, target: Target, name: &str) -> (String, Vec<String>) {
    use std::io::Read;
    let compiled = folio::compile(world, target, None).unwrap();
    let messages: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled
        .output
        .unwrap_or_else(|| panic!("no output: {messages:?}"));
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut data = String::new();
    archive
        .by_name(name)
        .unwrap()
        .read_to_string(&mut data)
        .unwrap();
    (data, messages)
}

/// The paragraph of `xml` that the last `<w:p>` before `text` starts, to
/// its text.
#[track_caller]
fn up_to<'a>(xml: &'a str, text: &str) -> &'a str {
    let end = xml.find(text).unwrap_or_else(|| panic!("no {text}: {xml}"));
    &xml[..end]
}

const DOCUMENT: &str = "word/document.xml";

#[test]
fn word_sets_a_margin_block_as_a_text_box_beside_the_text() {
    let world = world("", "equipment { placement: margin; }\n", TEXT);
    let (xml, messages) = office(&world, Target::Docx, DOCUMENT);
    assert_eq!(messages, Vec::<String>::new());
    // The block and the declared note, each a text box, no other.
    assert_eq!(xml.matches("<wp:anchor").count(), 2, "{xml}");
    let list = up_to(&xml, "Apparatus list.");
    assert!(
        list.rfind("<w:txbxContent>") > list.rfind("</w:txbxContent>"),
        "in a text box: {xml}"
    );
    // Nor does it leave an empty paragraph where it is written: the body
    // has the three paragraphs of the text.
    let mut body = xml.clone();
    while let (Some(from), Some(to)) = (body.find("<w:txbxContent>"), body.find("</w:txbxContent>"))
    {
        body.replace_range(from..to + "</w:txbxContent>".len(), "");
    }
    assert_eq!(body.matches("</w:p>").count(), 3, "{body}");
}

#[test]
fn word_sets_a_margin_block_as_a_footnote_where_asked() {
    let style = "equipment { placement: margin; docx-note: footnote; }\n";
    let world = world("", style, TEXT);
    let (xml, messages) = office(&world, Target::Docx, DOCUMENT);
    assert_eq!(messages, Vec::<String>::new());
    assert!(!xml.contains("Apparatus list."), "{xml}");
    // Its mark starts the paragraph after it.
    let before = up_to(&xml, "After stands here");
    let mark = before.rfind("<w:footnoteReference").expect("a mark");
    assert!(before.rfind("Before stands here.").unwrap() < mark);
    let (notes, _) = office(&world, Target::Docx, "word/footnotes.xml");
    assert!(notes.contains("Apparatus list."), "{notes}");
    // The last block's ends the paragraph before it.
    let last = "Before stands here.\n\n#equipment[Apparatus list.]\n";
    let (xml, _) = office(&self::world("", style, last), Target::Docx, DOCUMENT);
    let text = xml.find("Before stands here.").unwrap();
    assert!(text < xml.find("<w:footnoteReference").unwrap(), "{xml}");
}

#[test]
fn word_keeps_a_margin_block_with_no_text_beside_it() {
    let world = world(
        "",
        "equipment { placement: margin; }\n",
        "#equipment[Apparatus list.]\n",
    );
    let (xml, messages) = office(&world, Target::Docx, DOCUMENT);
    assert!(xml.contains("Apparatus list."), "{xml}");
    assert!(!xml.contains("<wp:anchor"), "{xml}");
    assert!(
        messages.iter().any(|m| m.contains("as paragraphs")),
        "{messages:?}"
    );
}

#[test]
fn word_sets_a_declared_note_in_the_text_and_a_block_as_a_float() {
    let world = world(
        "",
        "equipment { placement: bottom; }\nrecall { placement: here; }\n",
        TEXT,
    );
    let (xml, messages) = office(&world, Target::Docx, DOCUMENT);
    assert_eq!(messages, Vec::<String>::new());
    assert_eq!(xml.matches("<wp:anchor").count(), 1, "{xml}");
    let list = up_to(&xml, "Apparatus list.");
    assert!(list.rfind("<w:txbxContent>") > list.rfind("</w:txbxContent>"));
    let note = up_to(&xml, "Reminder.");
    assert!(note.rfind("<w:txbxContent>") <= note.rfind("</w:txbxContent>"));
}

#[test]
fn word_keeps_the_order_of_footnotes_from_the_margin_and_the_display_after_them() {
    let style = "equipment { placement: margin; docx-note: footnote; }\n\
                 math { numbering: \"(1)\"; }\n";
    let text = "Before.\n\n#equipment[First list.]\n\n#equipment[Second list.]\n\n\
                $ a = b $\n\nAfter.\n";
    let world = world("", style, text);
    let (xml, _) = office(&world, Target::Docx, DOCUMENT);
    // The marks stand in the text after the formula, not beside it.
    let formula = xml.find("<m:oMathPara").expect("a display");
    assert!(formula < xml.find("<w:footnoteReference").unwrap(), "{xml}");
    let (notes, _) = office(&world, Target::Docx, "word/footnotes.xml");
    assert!(notes.find("First list.") < notes.find("Second list."));
}

#[test]
fn a_margin_block_in_a_cell_is_an_error_in_word_too() {
    let world = world(
        "",
        "equipment { placement: margin; }\n",
        "#grid[#cell[#equipment[Apparatus list.]]]\n",
    );
    let messages: Vec<String> = folio::check(&world, Target::Docx, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("from inside a table cell"));
}

/// A deck whose slides have a margin column beside a narrow body.
const DECK: &str = "slide-master \"M\" { slide-size: 16:9; }\n\
                    slide-layout \"L\" { title: area(5%, 5%, 55%, 15%); body: area(5%, 22%, 55%, 70%); }\n\
                    slide { slide-layout: \"L\"; }\n\
                    page { margin-column: outer, width 60mm; }\n";

#[test]
fn a_margin_note_after_a_pause_waits_for_its_step() {
    let text = "#slide[\nQuestion? #pause Answer.#recall[Forty-two.]\n]\n";
    let (xml, _) = office(
        &world("", DECK, text),
        Target::Pptx,
        "ppt/slides/slide1.xml",
    );
    // Not there on the slide's first step, or brought in by its click.
    if let Some(at) = xml.find("Forty-two.") {
        let group = &xml[xml[..at].rfind("<p:grpSp>").unwrap()..at];
        let id = group.split("<p:cNvPr id=\"").nth(1).unwrap();
        let id = &id[..id.find('"').unwrap()];
        assert!(xml.contains(&format!("spid=\"{id}\"")), "{xml}");
    }
}

#[test]
fn a_margin_picture_keeps_its_caption_beside_it() {
    let mut world = world(
        "",
        &format!("{DECK}figure {{ placement: margin; slide-role: picture; }}\n"),
        "#slide[\nBefore stands here.\n\n\
         #figure(caption: [The rig.])[#image(\"rig.svg\", alt: \"A rig\")]\n]\n",
    );
    world
        .set_file(
            "rig.svg",
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="30"><path d="M0 0H60V30Z"/></svg>"#
                .to_vec(),
        )
        .unwrap();
    let (xml, _) = office(&world, Target::Pptx, "ppt/slides/slide1.xml");
    let body = xml
        .split("<p:sp>")
        .find(|sp| sp.contains("Before stands here."))
        .unwrap();
    assert!(!body.contains("The rig."), "{xml}");
    assert_eq!(xml.matches("The rig.").count(), 1, "{xml}");
    assert_eq!(xml.matches("<p:pic>").count(), 1, "{xml}");
}

#[test]
fn a_tall_margin_block_does_not_hide_that_a_slides_text_overflows() {
    let long = "A line of the text of this slide, long enough to wrap.\n\n".repeat(24);
    let list = format!("#equipment[{}]\n\n", "Item.\n\n".repeat(16));
    let style = format!("{DECK}equipment {{ placement: margin; }}\n");
    let slide = |text: &str| {
        let world = world("", &style, &format!("#slide[\n{text}\n]\n"));
        let xml = office(&world, Target::Pptx, "ppt/slides/slide1.xml").0;
        let at = xml.find("<a:normAutofit").expect("the text is fitted");
        xml[at..at + xml[at..].find('>').unwrap()].to_owned()
    };
    assert_eq!(slide(&long), slide(&format!("{list}{long}")));
}

#[test]
fn a_slide_shows_what_stands_in_the_margin_as_shapes() {
    let style = &format!("{DECK}equipment {{ placement: margin; }}\n");
    let world = world("", style, &format!("#slide[\n{TEXT}]\n"));
    let (xml, messages) = office(&world, Target::Pptx, "ppt/slides/slide1.xml");
    assert_eq!(messages, Vec::<String>::new());
    // The body placeholder holds the text alone.
    let body = xml
        .split("<p:sp>")
        .find(|sp| sp.contains("Before stands here."))
        .unwrap();
    assert!(body.contains("Last stands here."), "{xml}");
    for text in ["Apparatus list.", "Reminder."] {
        assert!(!body.contains(text), "{xml}");
        assert_eq!(xml.matches(text).count(), 1, "{xml}");
        // To the right of the body: past 60% of the slide's width.
        let shape = xml.split("<p:sp>").find(|sp| sp.contains(text)).unwrap();
        let x = shape.split("<a:off x=\"").nth(1).unwrap();
        let x: i64 = x[..x.find('"').unwrap()].parse().unwrap();
        assert!(x > 12_192_000 * 6 / 10, "{x}: {xml}");
    }
}

/// The left edge and the top of the shape that holds `text`, in EMU.
fn shape_at(xml: &str, text: &str) -> (i64, i64) {
    assert_eq!(xml.matches(text).count(), 1, "{text}: {xml}");
    let shape = xml.split("<p:sp>").find(|sp| sp.contains(text)).unwrap();
    let off = shape.split("<a:off ").nth(1).unwrap();
    let side = |name: &str| {
        let at = off.split(name).nth(1).unwrap();
        at[..at.find('"').unwrap()].parse().unwrap()
    };
    (side("x=\""), side("y=\""))
}

#[test]
fn a_slide_set_by_areas_keeps_the_margin_beside_them() {
    // The text of each area starts where it does without the margin block.
    let style = format!(
        "{DECK}equipment {{ placement: margin; }}
        slide-layout \"Task\" {{
            title: area(5%, 5%, 60%, 12%);
            body: area(5%, 25%, 60%, 40%);
            foot: area(5%, 70%, 60%, 20%);
        }}
        slide {{ slide-layout: \"Task\"; }}
        equipment.foot {{ placement: here; slide-area: foot; }}\n"
    );
    let slide = |list: &str| {
        let text = format!("{list}The body text.\n\n#equipment(class: \"foot\")[The foot text.]\n");
        let world = world("", &style, &format!("#slide[\n{text}]\n"));
        let (xml, messages) = office(&world, Target::Pptx, "ppt/slides/slide1.xml");
        assert_eq!(messages, Vec::<String>::new());
        xml
    };
    let (with, without) = (slide("#equipment[Apparatus list.]\n\n"), slide(""));
    assert!(shape_at(&with, "Apparatus list.").0 > 12_192_000 * 6 / 10);
    let shape = |xml: &str, text: &str| {
        let shape = xml.split("<p:sp>").find(|sp| sp.contains(text)).unwrap();
        shape.split("</p:sp>").next().unwrap().to_owned()
    };
    for text in ["The body text.", "The foot text."] {
        assert_eq!(shape(&with, text), shape(&without, text));
    }
}

#[test]
fn a_margin_note_of_a_grid_written_as_shapes_is_left_out_with_a_warning() {
    let style = format!("{DECK}grid {{ pptx-grid: shapes; }}\n");
    let text = "#grid[\n#cell[The cell's text.#recall[Reminder.]]\n#cell[Another cell.]\n]\n";
    let world = world("", &style, &format!("#slide[\n{text}]\n"));
    let (xml, messages) = office(&world, Target::Pptx, "ppt/slides/slide1.xml");
    assert!(xml.contains("Another cell."), "{xml}");
    assert!(!xml.contains("Reminder."), "{xml}");
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].starts_with("PowerPoint gets no margin note from inside a table"),
        "{messages:?}"
    );
}

/// The paragraph of a Word document that holds `text`.
#[track_caller]
fn paragraph<'a>(xml: &'a str, text: &str) -> &'a str {
    let at = xml.find(text).unwrap_or_else(|| panic!("no {text}: {xml}"));
    let start = xml[..at]
        .rfind("<w:p>")
        .max(xml[..at].rfind("<w:p "))
        .unwrap();
    &xml[start..at]
}

#[test]
fn what_stands_in_the_margin_of_a_pictured_element_is_written() {
    let style = "equipment { placement: margin; }\n\
                 render drawn { body: slot() shape(rect((0, 0), (1, 1))); }\n";
    let text = "#element drawn() { kind: block\n body: blocks }\n\n\
                Before.\n\n#drawn[A drawn note.\n\n#equipment[Apparatus list.]\n\nIts end.]\n\nAfter.\n";
    let (xml, _) = office(&world("", style, text), Target::Docx, DOCUMENT);
    assert!(xml.contains("Apparatus list."), "{xml}");
    let slide = format!(
        "{}#slide[\n{}]\n",
        &text[..text.find("Before").unwrap()],
        &text[text.find("Before").unwrap()..]
    );
    let (xml, messages) = office(
        &world("", &format!("{DECK}{style}"), &slide),
        Target::Pptx,
        "ppt/slides/slide1.xml",
    );
    assert!(xml.contains("Apparatus list."), "{messages:?} {xml}");
}

#[test]
fn a_table_in_the_margin_of_a_slide_leaves_its_text_alone() {
    let style = format!("{DECK}grid {{ placement: margin; column-tracks: 1fr; }}\n");
    let slide = |table: &str| {
        let text = format!("#slide[\n{table}The body text.\n]\n");
        let (xml, _) = office(
            &world("", &style, &text),
            Target::Pptx,
            "ppt/slides/slide1.xml",
        );
        let body = xml
            .split("<p:sp>")
            .find(|sp| sp.contains("The body text."))
            .unwrap();
        (body.split("</p:sp>").next().unwrap().to_owned(), xml)
    };
    let (with, xml) = slide("#grid[#cell[A cell.]#cell[Another cell.]]\n\n");
    assert!(
        xml.contains("<a:tbl>") && xml.contains("Another cell."),
        "{xml}"
    );
    assert_eq!(with, slide("").0);
}

#[test]
fn a_picture_in_a_margin_block_stays_in_it() {
    let style =
        format!("{DECK}equipment {{ placement: margin; }}\nfigure {{ slide-role: picture; }}\n");
    let slide = |list: &str| {
        let text = format!("#slide[\n{list}The body text.\n]\n");
        let mut world = world("", &style, &text);
        world
            .set_file(
                "rig.svg",
                br#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="30"><path d="M0 0H60V30Z"/></svg>"#
                    .to_vec(),
            )
            .unwrap();
        office(&world, Target::Pptx, "ppt/slides/slide1.xml").0
    };
    let with =
        slide("#equipment[#figure(caption: [The rig.])[#image(\"rig.svg\", alt: \"A rig\")]]\n\n");
    let body = |xml: &str| {
        let sp = xml.split("<p:sp>").find(|sp| sp.contains("The body text."));
        sp.unwrap().split("</p:sp>").next().unwrap().to_owned()
    };
    assert_eq!(body(&with), body(&slide("")));
    let picture = with.split("<p:pic>").nth(1).expect("the picture");
    let x = picture.split("<a:off x=\"").nth(1).unwrap();
    let x: i64 = x[..x.find('"').unwrap()].parse().unwrap();
    assert!(x > 12_192_000 * 6 / 10, "{x}: {with}");
}

#[test]
fn the_mark_of_a_margin_block_that_ends_a_section_stays_in_it() {
    let style = "equipment { placement: margin; docx-note: footnote; }\n\
                 heading { break-before: page; }\n";
    let text = "= One\n\nLast line.\n\n#equipment[Apparatus list.]\n\n= Two\n\nMore.\n";
    let (xml, _) = office(&world("", style, text), Target::Docx, DOCUMENT);
    let mark = xml.find("<w:footnoteReference").unwrap();
    assert!(xml.find("Last line.").unwrap() < mark, "{xml}");
    assert!(mark < xml.find("Two").unwrap(), "{xml}");
    assert!(
        !paragraph(&xml, "Two").contains("<w:footnoteReference"),
        "{xml}"
    );
}

#[test]
fn a_margin_block_before_a_heading_that_starts_a_page_starts_none() {
    let style = "equipment { placement: margin; }\nheading { break-before: page; }\n";
    // The style of the first heading, or the paragraph, that breaks.
    let breaks = |list: &str| {
        let text = format!("{list}= One\n\nText.\n");
        let world = world("", style, &text);
        let (xml, _) = office(&world, Target::Docx, DOCUMENT);
        let (styles, _) = office(&world, Target::Docx, "word/styles.xml");
        let heading = &xml[..xml.find(">One<").unwrap()];
        let on = |xml: &str| {
            xml.contains("<w:pageBreakBefore/>") && !xml.contains("<w:pageBreakBefore w:val=\"0\"")
        };
        let style = heading.split("<w:pStyle w:val=\"").last().unwrap();
        let style = &style[..style.find('"').unwrap()];
        let of = styles
            .split("<w:style ")
            .find(|s| s.contains(&format!("w:styleId=\"{style}\"")))
            .unwrap();
        (on(heading), on(of))
    };
    assert_eq!(breaks("#equipment[Apparatus list.]\n\n"), breaks(""));
}

#[test]
fn a_page_break_passes_a_margin_block_to_the_text_after_it() {
    let style = "equipment { placement: margin; }\n\
                 aside { break-before: page; display: space; space-height: 0pt; }\n";
    let text = "#element aside() { kind: block\n body: blocks }\n\nBefore.\n\n\
                #aside[Hidden.]\n\n#equipment[Apparatus list.]\n\nAfter.\n";
    let (xml, _) = office(&world("", style, text), Target::Docx, DOCUMENT);
    // The paragraph that holds the text box and "After.", not the box's own.
    let host = "<w:pageBreakBefore/></w:pPr><w:r><mc:AlternateContent>";
    assert!(xml.contains(host), "{xml}");
    assert_eq!(xml.matches("<w:pageBreakBefore/>").count(), 1, "{xml}");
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
