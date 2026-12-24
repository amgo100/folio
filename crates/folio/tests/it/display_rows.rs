//! Display formulas in a row (SPEC §8.2, D-1981-1): as far apart as
//! paragraphs of one line, wherever they stand, and in Word too.

use std::io::{Cursor, Read};

use folio::{Fragment, FragmentItem, Name, Pages, Target, World};

use crate::docx_cells::twips;

const STYLE: &str = "page { page-size: (100mm, 200mm); margin-inner: 10mm; margin-outer: 10mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

fn world(target: &str, style: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
         [variants.notes]\ntargets = [\"{target}\"]\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{STYLE}{style}"))
        .unwrap();
    let elements = "#element card() { kind: block\n body: blocks }\n\n";
    world
        .set_source("main.fol", &format!("{elements}{text}"))
        .unwrap();
    world
}

fn pages(style: &str, text: &str) -> Pages {
    let world = world("pdf", style, text);
    let variant = Name::new("notes").unwrap();
    folio::pages(&world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap()
}

/// The step pages of `text`'s slides.
fn deck(text: &str) -> Pages {
    let world = world("pdf", "", text);
    let variant = Name::new("notes").unwrap();
    folio::deck_pages(&world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap()
}

/// How far below the top of its page the baseline of the first text that
/// holds `word` stands on page `page`.
#[track_caller]
fn baseline(pages: &Pages, page: usize, word: &str) -> f64 {
    fn walk(fragment: &Fragment, y: f64, word: &str) -> Option<f64> {
        fragment.items.iter().find_map(|(pos, item)| {
            let y = y + pos.y.to_pt();
            match item {
                FragmentItem::Group(group) => walk(group, y, word),
                FragmentItem::Text(run) if run.text.contains(word) => Some(y),
                _ => None,
            }
        })
    }
    walk(&pages.pages[page].fragment, 0.0, word)
        .unwrap_or_else(|| panic!("page {page} does not show {word:?}"))
}

/// How far the baselines of `above` and `below` stand apart on the first
/// page of `text`.
#[track_caller]
fn apart(style: &str, text: &str, above: &str, below: &str) -> f64 {
    let pages = pages(style, text);
    baseline(&pages, 0, below) - baseline(&pages, 0, above)
}

#[track_caller]
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 0.01, "{a} is not {b}");
}

/// How far two paragraphs of one line stand apart.
fn paragraphs(style: &str) -> f64 {
    apart(style, "One.\n\nTwo.\n", "One", "Two")
}

const ROW: &str = "$ 1 $\n\n$ 2 $\n";

#[test]
fn displays_in_a_row_stand_as_far_apart_as_paragraphs() {
    let wanted = paragraphs("");
    near(apart("", ROW, "1", "2"), wanted);
    // Written in one paragraph, and in the reading direction of another
    // language.
    near(apart("", "$ 1 $\n$ 2 $\n", "1", "2"), wanted);
    near(apart("doc { lang: \"ar\"; }", ROW, "1", "2"), wanted);
    // With other lines.
    let style = "doc { leading: 1.5em; font-size: 14pt; }";
    near(apart(style, ROW, "1", "2"), paragraphs(style));
    // With numbers, which are text of the formulas' size.
    let style = "math { numbering: \"(a)\"; }";
    near(apart(style, ROW, "1", "2"), wanted);
}

#[test]
fn a_tall_display_keeps_the_room_between_paragraphs() {
    // The ink of a line of figures reaches less far than the text's line,
    // so that of two fractions stands no nearer than the leading and the
    // space between paragraphs: 0.65em and 0.5em.
    let pages = pages("", "$ frac(1, 2) $\n\n$ frac(3, 4) $\n");
    let gap = baseline(&pages, 0, "3") - baseline(&pages, 0, "2");
    assert!(gap > 11.5 + 6.0, "{gap}");
}

#[test]
fn a_display_beside_something_else_keeps_its_place() {
    // As without `auto`.
    let none = "math { space-before: 0pt; space-after: 0pt; }";
    for text in [
        "One.\n\n$ 1 $\n\nTwo.\n",
        "= One\n\n$ 1 $\n\n- Two\n",
        "One.\n\n#card[$ 1 $]\n\nTwo.\n",
        "One.\n\n#card[$ 1 $]\n\n#card[Two.]\n",
    ] {
        let style = "card { padding: 4pt; border: 1pt solid; space-after: 3pt; }";
        let (with, without) = (pages(style, text), pages(&format!("{style}{none}"), text));
        for word in ["1", "Two"] {
            near(baseline(&with, 0, word), baseline(&without, 0, word));
        }
    }
}

#[test]
fn a_boxs_padding_or_border_parts_a_row() {
    let text = "#card[$ 1 $]\n\n#card[$ 2 $]\n";
    let none = "math { space-before: 0pt; space-after: 0pt; }";
    let style = "card { padding: 4pt; }";
    near(
        apart(style, text, "1", "2"),
        apart(&format!("{style}{none}"), text, "1", "2"),
    );
    // An empty one does too.
    let empty = "$ 1 $\n\n#card[]\n\n$ 2 $\n";
    near(
        apart(style, empty, "1", "2"),
        apart(&format!("{style}{none}"), empty, "1", "2"),
    );
    // One without them does not.
    near(apart("", text, "1", "2"), paragraphs(""));
}

#[test]
fn a_length_wins_over_auto() {
    let leading = paragraphs("paragraph { space-before: 0pt; space-after: 0pt; }");
    let none = "math { space-before: 0pt; space-after: 0pt; }";
    near(apart(none, ROW, "1", "2"), leading);
    let wide = "math { space-before: 3em; }";
    near(apart(wide, ROW, "1", "2"), leading + 30.0);
}

#[test]
fn displays_in_items_and_cells_and_notes_stand_as_the_text_there() {
    near(
        apart("", "- $ 1 $\n- $ 2 $\n", "1", "2"),
        apart("", "- One\n- Two\n", "One", "Two"),
    );
    near(
        apart(
            "",
            "#grid[\n  #cell[\n    $ 1 $\n\n    $ 2 $\n  ]\n]\n",
            "1",
            "2",
        ),
        paragraphs(""),
    );
    // Those of a note have the size and the leading of its text.
    for (note, style) in [
        ("footnote", "footnote { numbering: \"*\"; }"),
        (
            "sidenote",
            "page { margin-outer: 50mm; margin-column: outer, width 40mm, gap 5mm; }",
        ),
    ] {
        let text = |a: &str, b: &str| format!("Text.#{note}[\n  Note.\n\n  {a}\n\n  {b}\n]\n");
        let formulas = apart(style, &text("$ 1 $", "$ 2 $"), "1", "2");
        near(formulas, apart(style, &text("One.", "Two."), "One", "Two"));
    }
}

#[test]
fn a_page_break_drops_the_room_between_displays() {
    let text = "$ 1 $\n\n#card[$ 2 $]\n";
    let broken = pages("card { break-before: page; }", text);
    let first = pages("card { break-before: page; }", "One.\n\n#card[$ 2 $]\n");
    near(baseline(&broken, 1, "2"), baseline(&first, 1, "2"));
}

#[test]
fn a_hidden_display_keeps_the_room_of_a_shown_one() {
    let text = "$ 1 $\n\n#card[$ 2 $]\n\n$ 3 $\n\nEnd.\n";
    let shown = pages("", text);
    let hidden = pages("card { display: hidden; }", text);
    for word in ["1", "3", "End"] {
        near(baseline(&hidden, 0, word), baseline(&shown, 0, word));
    }
    // In a list too, whose own spaces lie inside the hidden content.
    let list = "$ 1 $\n\n#card[\n- $ 2 $\n]\n\n$ 3 $\n\nEnd.\n";
    let shown = pages("", list);
    let hidden = pages("card { display: hidden; }", list);
    for word in ["1", "3", "End"] {
        near(baseline(&hidden, 0, word), baseline(&shown, 0, word));
    }
}

#[test]
fn steps_move_no_display() {
    let text = "#slide[\n$ 1 $\n\n#uncover(\"2-\")[$ 2 $]\n\n#pause\n\n$ 3 $\n]\n";
    let pages = deck(text);
    assert_eq!(pages.pages.len(), 2);
    near(baseline(&pages, 0, "1"), baseline(&pages, 1, "1"));
    near(
        baseline(&pages, 1, "2") - baseline(&pages, 1, "1"),
        paragraphs(""),
    );
    // Past a pause as text there is.
    let words = deck("#slide[\nOne.\n\n#pause\n\nTwo.\n]\n");
    near(
        baseline(&pages, 1, "3") - baseline(&pages, 1, "2"),
        baseline(&words, 1, "Two") - baseline(&words, 1, "One"),
    );
}

#[test]
fn hidden_content_that_ends_with_a_pause_keeps_its_room() {
    let text = "#slide[\n$ 1 $\n\n#uncover(\"2-\")[\n$ 2 $\n\n#pause\n]\n\n$ 3 $\n]\n";
    let pages = deck(text);
    let last = pages.pages.len() - 1;
    assert!(last > 0);
    near(baseline(&pages, last, "3") - baseline(&pages, last, "1"), {
        let shown = deck(&text.replace("#uncover(\"2-\")", "#uncover(\"1-\")"));
        let last = shown.pages.len() - 1;
        baseline(&shown, last, "3") - baseline(&shown, last, "1")
    });
}

/// The document and styles parts of the Word file of `text`.
fn word(style: &str, text: &str) -> (String, String) {
    parts(style, text, "word/document.xml")
}

/// The part `name` and the styles of the Word file of `text`.
fn parts(style: &str, text: &str, name: &str) -> (String, String) {
    let variant = Name::new("notes").unwrap();
    let world = world("docx", style, text);
    let compiled = folio::compile(&world, Target::Docx, Some(&variant)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let mut text = String::new();
        let mut part = archive.by_name(name).unwrap();
        part.read_to_string(&mut text).unwrap();
        text
    };
    (read(name), read("word/styles.xml"))
}

#[test]
fn word_sets_displays_in_a_row_as_far_apart() {
    let (document, styles) = word("", &format!("Text.\n\n{ROW}"));
    // Word's line of a formula reaches 0.95em above its baseline and
    // 0.222em below (measured, #1941).
    let after = f64::from(twips(&document, &styles, ">1</m:t>", "after"));
    let apart = after / 20.0 + 10.0 * (0.95 + 0.222);
    assert!((apart - paragraphs("")).abs() < 0.1, "{apart}");
}

#[test]
fn word_keeps_the_space_between_displays_on_a_baseline_grid() {
    let (document, styles) = word("page { baseline-grid: 14pt; }", ROW);
    let after = twips(&document, &styles, ">1</m:t>", "after");
    let before = twips(&document, &styles, ">2</m:t>", "before");
    assert!(after.max(before) >= 100, "{after}, {before}");
}

/// Word sets a formula lower by what its own space before adds (measured,
/// #1981).
#[test]
fn word_keeps_the_space_above_a_formula_on_the_paragraph_before_it() {
    let (document, styles) = word("math { space-before: 2em; }", "One.\n\n$ 1 $\n");
    assert!(twips(&document, &styles, "One.", "after") > 300);
    assert_eq!(twips(&document, &styles, ">1</m:t>", "before"), 0);
}

/// The space of a hidden display is as high as the display, and has the room
/// of a shown one on both sides (#1993).
#[test]
fn word_keeps_the_room_beside_a_hidden_display() {
    let row = "Text.\n\n$ 1 $\n\n#card[$ 2 $]\n\n$ 3 $\n";
    for style in [
        "card { display: hidden; }",
        "card math { display: hidden; }",
    ] {
        let laid = pages(style, row);
        let wanted = baseline(&laid, 0, "3") - baseline(&laid, 0, "1");
        let (document, styles) = word(style, row);
        let line = |document: &str| {
            let (_, rest) = document.split_once("w:line=\"")?;
            rest.split_once("\" w:lineRule=\"exact\"")?.0.parse().ok()
        };
        let line: u32 = line(&document).expect("the space has an exact line");
        let hidden = format!("w:line=\"{line}\"");
        let after = twips(&document, &styles, ">1</m:t>", "after");
        let below = twips(&document, &styles, &hidden, "after");
        let apart = f64::from(after + line + below) / 20.0 + 10.0 * (0.95 + 0.222);
        assert!(
            (apart - wanted).abs() < 0.2,
            "{style}: {apart}, not {wanted}"
        );
    }
    // Only the end of a hidden block that has a display there takes it.
    let text = "$ 1 $\n\n#card[Two.\n\n$ 2 $]\n\n$ 3 $\n";
    let (document, styles) = word("card { display: hidden; }", text);
    let after = twips(&document, &styles, ">1</m:t>", "after");
    assert!(after < 200, "{after}");
}

/// How far Word sets the baseline of the formula that shows `1`, of `size`,
/// which comes first, below the top of its line, by what was measured (#1993):
/// of what a multiple below single spacing takes off, 0.79 comes off above it,
/// and it goes down by twice its space before.
fn first(document: &str, styles: &str, size: f64) -> f64 {
    let read = |side| f64::from(twips(document, styles, ">1</m:t>", side));
    let off = 1.172 * size * (1.0 - read("line") / 240.0);
    0.95 * size - 0.79 * off + read("before") / 10.0
}

#[test]
fn word_sets_a_formula_at_a_pages_top_as_high() {
    let text = "Text.\n\n#styled(break-before: page)[$ 1 $]\n\nAfter.\n";
    let laid = pages("", text);
    // The page's margin is 20mm.
    let wanted = baseline(&laid, 1, "1") - 20.0 * 72.0 / 25.4;
    let (document, styles) = word("", text);
    let stands = first(&document, &styles, 10.0);
    assert!((stands - wanted).abs() < 0.2, "{stands}, not {wanted}");
    // Its space before goes there, as Folio drops it.
    let style = "math { space-before: 2em; }";
    let (document, styles) = word(style, text);
    assert_eq!(twips(&document, &styles, ">1</m:t>", "before"), 0);
}

#[test]
fn word_sets_a_formula_that_starts_a_cell_as_high() {
    let text = "#grid(column-tracks: (1fr, 1fr))[\n#cell[$ 1 $\n\nMore.]\n#cell[Text]\n]\n";
    let style = "cell { padding: 8pt; }";
    let laid = pages(style, text);
    let wanted = baseline(&laid, 0, "1") - baseline(&laid, 0, "Text");
    let (document, styles) = word(style, text);
    let stands = first(&document, &styles, 10.0);
    // The text's line, of 10pt, has all of its leading above it.
    let line = f64::from(twips(&document, &styles, "Text", "line")) / 20.0;
    let descent = 10.0 * 0.335;
    let text = line - descent;
    assert!(
        (stands - text - wanted).abs() < 0.5,
        "{stands}, {text}, {wanted}"
    );
}

#[test]
fn word_cuts_nothing_off_a_high_formula_that_starts_a_cell() {
    let style = "cell { padding: 8pt; }";
    let read = |math: &str| {
        let text = format!("#grid(column-tracks: (1fr,))[\n#cell[$ {math} $]\n]\n");
        let (document, styles) = word(style, &text);
        let line = twips(&document, &styles, ">1=</m:t>", "line");
        let top = document.split("<w:top w:w=\"").nth(1).unwrap();
        let top: u32 = top[..top.find('"').unwrap()].parse().unwrap();
        (line, top)
    };
    // A fraction goes up 0.13em in its line, by 0.44 of what that loses, and
    // the margin gives the rest of the 0.24em it reaches further.
    let (line, top) = read("1 = frac(s, t)");
    let up = 0.44 * 11.72 * (1.0 - f64::from(line) / 240.0);
    assert!((up - 1.3).abs() < 0.1, "{up}");
    assert!((i64::from(top) - (160 - 22)).abs() <= 1, "{top}");
    // Its line would not move a sum, so the margin gives all.
    let (line, top) = read("1 = sum_(i = 2)^n i");
    assert_eq!(line, 240);
    assert!((i64::from(top) - (160 - 91)).abs() <= 1, "{top}");
}

#[test]
fn word_sets_a_formula_below_a_table_as_high() {
    let text = "#grid(column-tracks: (1fr,))[\n#cell[Text]\n]\n\n$ 1 $\n\nAfter.\n";
    let style = "cell { padding: 8pt; } math { space-before: 15pt; }";
    let laid = pages(style, text);
    let (document, styles) = word(style, text);
    // The row reaches as far below its text in both, with a rule of 0.8pt.
    let line = f64::from(twips(&document, &styles, "Text", "line")) / 20.0;
    let below = 10.0 * 0.335 + (line - 10.0 * 1.371) / 2.0 + 8.0 + 0.8;
    let wanted = baseline(&laid, 0, "1") - baseline(&laid, 0, "Text") - below;
    let stands = first(&document, &styles, 10.0);
    assert!((stands - wanted).abs() < 0.6, "{stands}, not {wanted}");
}

#[test]
fn word_adds_nothing_below_a_formula_whose_space_the_one_above_holds() {
    let text = "$ 2 $\n\n$ 1 $\n\nAfter.\n";
    let after = |space: &str| {
        let style = format!("math {{ space-before: {space}; space-after: 20pt; }}");
        let (document, styles) = word(&style, text);
        twips(&document, &styles, ">1</m:t>", "after")
    };
    assert_eq!(after("10pt"), after("0pt"));
}

#[test]
fn word_sets_a_formula_in_a_footnote_as_high() {
    // One that Folio sets lower than Word's least line would, and one that it
    // sets higher.
    for style in ["", "footnote paragraph { leading: 0.2em; }"] {
        let text = "Text.#footnote[\n  Note\n\n  $ 1 $\n\n  $ 2 $\n]\n";
        // No mark is a figure.
        let style = &format!("footnote {{ numbering: \"a\"; }}\n{style}");
        let laid = pages(style, text);
        let wanted = baseline(&laid, 0, "1") - baseline(&laid, 0, "Note");
        let (notes, styles) = parts(style, text, "word/footnotes.xml");
        let after = |word| f64::from(twips(&notes, &styles, word, "after")) / 20.0;
        // Both are of 8pt.
        let stands = 8.0 * 0.335 + after("Note") + first(&notes, &styles, 8.0);
        assert!(
            (stands - wanted).abs() < 0.6,
            "{style}: {stands}, not {wanted}"
        );
        let row = baseline(&laid, 0, "2") - baseline(&laid, 0, "1");
        let line = f64::from(twips(&notes, &styles, ">1</m:t>", "line")) / 240.0;
        let below = after(">1</m:t>") - 0.21 * 1.172 * 8.0 * (1.0 - line);
        let apart = 1.172 * 8.0 + below;
        assert!((apart - row).abs() < 0.3, "{style}: {apart}, not {row}");
    }
}

/// How far the baseline of the display `2` stands below that of `1` in Word,
/// both of `size`, the second at single spacing or less.
fn in_word(document: &str, styles: &str, size: f64) -> f64 {
    let read = |word, side| f64::from(twips(document, styles, word, side));
    let after = read(">1</m:t>", "after") / 20.0;
    let off = 1.172 * size * (1.0 - read(">2</m:t>", "line") / 240.0);
    after + 1.172 * size - 0.79 * off
}

#[test]
fn word_keeps_the_room_below_a_formula_that_starts_a_footnote() {
    let text = "Text.#footnote[$ 1 $\n\n$ 2 $]\n";
    let style = "footnote { numbering: \"a\"; }";
    let laid = pages(style, text);
    let wanted = baseline(&laid, 0, "2") - baseline(&laid, 0, "1");
    let (notes, styles) = parts(style, text, "word/footnotes.xml");
    let stands = in_word(&notes, &styles, 8.0);
    assert!((stands - wanted).abs() < 0.5, "{stands}, not {wanted}");
}

#[test]
fn word_sets_a_formula_in_a_sidenote_that_is_a_footnote_as_one() {
    let read = |note: &str| {
        let text = format!("Text.#{note}[Note\n\n$ 1 $]\n");
        let style = "page { margin-column: outer width 20mm; } sidenote { docx-note: footnote; }";
        let (notes, styles) = parts(style, &text, "word/footnotes.xml");
        twips(&notes, &styles, ">1</m:t>", "line")
    };
    assert_eq!(read("footnote"), read("sidenote"));
}

#[test]
fn word_takes_its_room_off_once_below_an_item_that_is_a_formula() {
    let text = "- $ 1 $\n\n$ 2 $\n";
    let laid = pages("", text);
    let wanted = baseline(&laid, 0, "2") - baseline(&laid, 0, "1");
    let (document, styles) = word("", text);
    // Word counts its space before twice.
    let before = f64::from(twips(&document, &styles, ">2</m:t>", "before")) / 10.0;
    // The item is in the middle of its row, whose least height is a line's.
    let row = document.split("<w:trHeight w:val=\"").nth(1).unwrap();
    let row: f64 = row[..row.find('"').unwrap()].parse().unwrap();
    let middle = (row / 20.0 - 11.72) / 2.0;
    let stands = middle + before + in_word(&document, &styles, 10.0);
    assert!((stands - wanted).abs() < 0.5, "{stands}, not {wanted}");
}

#[test]
fn word_keeps_the_space_above_a_formula_on_a_page_that_its_block_shares() {
    let style = "page wide { page-size: A4; } .w { break-before: page(wide); } \
                 math { space-before: 20pt; }";
    let text = "#section(class: \"w\")[One.]\n\n#section(class: \"w\")[$ 1 $]\n";
    let (document, styles) = word(style, text);
    assert_eq!(twips(&document, &styles, ">1</m:t>", "line"), 240);
    assert!(twips(&document, &styles, "One.", "after") >= 300);
}

#[test]
fn word_keeps_a_later_line_of_a_formula_in_a_footnote_whole() {
    let style = "math { numbering: \"(1)\"; leading: 0pt; }";
    let text = "Text.#footnote[Note\n\n$ a = b #<one> \\ 1 + sum_(k = 2)^n k #<two> $]\n";
    let (notes, styles) = parts(style, text, "word/footnotes.xml");
    assert_eq!(twips(&notes, &styles, ">1+", "line"), 240);
}

#[test]
fn word_draws_a_box_behind_a_formula_where_it_draws_one_behind_text() {
    let offset = |above: &str, body: &str| {
        let style = "cell { padding: 8pt; } card { space-before: 40pt; } \
                     render card { backdrop: shape(rect((0%, 0%), (100%, 100%))); } \
                     card > backdrop shape { stroke: 1pt #ff0000; }";
        let text = format!("{above}#card[{body}]\n");
        let (document, _) = word(style, &text);
        let at = document.find("<wp:positionV").expect("a drawn box");
        let at = &document[at..];
        let at = &at[at.find("<wp:posOffset>").unwrap() + 14..];
        at[..at.find('<').unwrap()].parse::<i64>().unwrap()
    };
    // Below a table, and at the document's start.
    let table = "#grid(column-tracks: (1fr,))[\n#cell[Text]\n]\n\n";
    for above in [table, ""] {
        assert_eq!(offset(above, "$ 1 $"), offset(above, "Words."));
    }
}
