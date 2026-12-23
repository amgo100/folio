//! Display formulas in a row (SPEC §8.2, D-1981-1): as far apart as
//! paragraphs of one line, wherever they stand, and in Word too.

use std::io::{Cursor, Read};

use folio::{Fragment, FragmentItem, Name, Pages, Target, World};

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
    // The formulas of a footnote are set in 0.7 of the text's size, its
    // paragraphs in 0.8 of it, with the same leading.
    let note = |a: &str, b: &str| format!("Text.#footnote[\n  Note.\n\n  {a}\n\n  {b}\n]\n");
    let style = "footnote { numbering: \"*\"; }";
    let formulas = apart(style, &note("$ 1 $", "$ 2 $"), "1", "2");
    let words = apart(style, &note("One.", "Two."), "One", "Two");
    assert!((formulas - words).abs() < 0.1, "{formulas}, {words}");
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
    (read("word/document.xml"), read("word/styles.xml"))
}

/// The space after the first paragraph of `document` that holds a display,
/// as its style says, in points.
fn space_after(document: &str, styles: &str) -> f64 {
    let before = document.split("<m:oMathPara").next().unwrap();
    let style = before.rsplit("<w:pStyle w:val=\"").next().unwrap();
    let style = &style[..style.find('"').unwrap()];
    let rule = styles
        .split(&format!("w:styleId=\"{style}\""))
        .nth(1)
        .unwrap();
    let rule = &rule[..rule.find("</w:style>").unwrap()];
    let after = rule.split("w:after=\"").nth(1).unwrap();
    after[..after.find('"').unwrap()].parse::<f64>().unwrap() / 20.0
}

#[test]
fn word_sets_displays_in_a_row_as_far_apart() {
    let (document, styles) = word("", ROW);
    // Word's line of a formula reaches 0.95em above its baseline and
    // 0.222em below (measured, #1941).
    let apart = space_after(&document, &styles) + 10.0 * (0.95 + 0.222);
    assert!((apart - paragraphs("")).abs() < 0.1, "{apart}");
}

#[test]
fn word_keeps_the_space_between_displays_on_a_baseline_grid() {
    let (document, styles) = word("page { baseline-grid: 14pt; }", ROW);
    let second = document.split("<m:oMathPara").nth(1).unwrap();
    let style = second.split_once("<w:pStyle w:val=\"").unwrap().1;
    let style = &style[..style.find('"').unwrap()];
    let rule = styles
        .split_once(&format!("w:styleId=\"{style}\""))
        .unwrap();
    let rule = rule.1.split("</w:style>").next().unwrap();
    assert!(rule.contains("w:before=\"100\""), "{rule}");
}
