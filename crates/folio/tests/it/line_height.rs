//! `line-height` (SPEC §7.2, D-2052-1): lines a set distance apart, closer
//! than the font's own height too.

use folio::{Fragment, FragmentItem, Name, Pages, Target, World};

const STYLE: &str = "page { page-size: (100mm, 200mm); margin-inner: 10mm; margin-outer: 10mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 20pt; hyphenate: false; }\n\
                     paragraph { space-before: 0pt; space-after: 0pt; }\n";

/// Three lines, by forced breaks.
const LINES: &str = "One\\\nTwo\\\nThree\n";

fn world(target: &str, style: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n[components]\nmulticol = {{}}\n\n\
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

fn notes() -> Name {
    Name::new("notes").unwrap()
}

#[track_caller]
fn pages(style: &str, text: &str) -> Pages {
    folio::pages(&world("pdf", style, text), Target::Pdf, Some(&notes()))
        .unwrap()
        .unwrap()
}

/// How far below the top of the first page the baseline of the first text
/// that holds `word` stands.
#[track_caller]
fn baseline(pages: &Pages, word: &str) -> f64 {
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
    walk(&pages.pages[0].fragment, 0.0, word).unwrap_or_else(|| panic!("no {word:?}"))
}

#[track_caller]
fn apart(style: &str, text: &str, above: &str, below: &str) -> f64 {
    let pages = pages(style, text);
    baseline(&pages, below) - baseline(&pages, above)
}

#[track_caller]
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 0.01, "{a} is not {b}");
}

/// Source Serif 4 reaches 1.036 em above the baseline and 0.335 em below.
const FONT: (f64, f64) = (1.036, 0.335);

#[test]
fn lines_stand_the_height_apart() {
    for (value, pt) in [
        ("1.1", 22.0),
        ("1", 20.0),
        ("1.6", 32.0),
        ("23pt", 23.0),
        ("1.25em", 25.0),
    ] {
        let style = format!("doc {{ line-height: {value}; }}\n");
        near(apart(&style, LINES, "One", "Two"), pt);
        near(apart(&style, LINES, "Two", "Three"), pt);
        // Paragraphs without space between them too.
        near(apart(&style, "One\n\nTwo\n", "One", "Two"), pt);
    }
}

#[test]
fn auto_is_the_font_s_height_and_leading() {
    let style = "doc { leading: 3pt; line-height: 1; }\nparagraph { line-height: auto; }\n";
    near(
        apart(style, LINES, "One", "Two"),
        20.0 * (FONT.0 + FONT.1) + 3.0,
    );
}

#[test]
fn a_number_goes_by_each_element_s_font_size() {
    let by = |value| {
        let style = format!("doc {{ line-height: {value}; }}\n.big {{ font-size: 40pt; }}\n");
        apart(
            &style,
            &format!("#card(class: \"big\")[{LINES}]"),
            "One",
            "Two",
        )
    };
    near(by("1.1"), 44.0);
    near(by("30pt"), 30.0);
}

#[test]
fn another_face_or_smaller_text_keeps_the_distance() {
    let style = "doc { line-height: 1.1; }\n.small { font-size: 10pt; }\n\
                 .other { font: \"New Computer Modern\"; }\n";
    let text = "One\\\nTwo #styled(class: \"other\")[other] *bold*\\\n\
                #styled(class: \"small\")[Three]\n";
    near(apart(style, text, "One", "Two"), 22.0);
    near(apart(style, text, "Two", "Three"), 22.0);
}

#[test]
fn a_note_s_marker_does_not_move_its_line() {
    let style = "doc { line-height: 1.1; }\n";
    near(
        apart(style, "One\\\nTwo#footnote[Note.]\\\nThree\n", "One", "Two"),
        22.0,
    );
}

#[test]
fn larger_text_and_tall_formulas_make_their_line_taller() {
    let style = "doc { line-height: 1.1; }\n.big { font-size: 40pt; }\n";
    let larger = "One\\\nTwo #styled(class: \"big\")[big]\\\nThree\n";
    // 0.1 more each side of the larger text's own line.
    let up = 1.1 * FONT.0 / (FONT.0 + FONT.1);
    near(apart(style, larger, "One", "Two"), 22.0 + 20.0 * up);
    // Lines further apart than the font is tall too.
    let loose = "doc { line-height: 1.6; }\n.big { font-size: 40pt; }\n";
    let both = "#styled(class: \"big\")[One]\\\n#styled(class: \"big\")[Two]\\\nThree\n";
    near(apart(loose, both, "One", "Two"), 64.0);
    // A letter fits in the line; a fraction does not, and keeps clear.
    near(
        apart(style, "One\\\nTwo $x$\\\nThree\n", "One", "Two"),
        22.0,
    );
    let fraction = "One\\\nTwo $a / (b / c)$\\\nThree\n";
    assert!(apart(style, fraction, "Two", "Three") > 24.0);
}

/// The boxes of the blocks with a background: their tops and heights.
fn boxes(pages: &Pages) -> Vec<(f64, f64)> {
    fn walk(fragment: &Fragment, y: f64, out: &mut Vec<(f64, f64)>) {
        for (pos, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                let y = y + pos.y.to_pt();
                if matches!(group.items.first(), Some((_, FragmentItem::Shape { .. }))) {
                    out.push((y, group.size.height.to_pt()));
                }
                walk(group, y, out);
            }
        }
    }
    let mut out = vec![];
    walk(&pages.pages[0].fragment, 0.0, &mut out);
    out
}

#[test]
fn a_box_is_as_tall_as_its_lines_and_holds_their_letters() {
    let style = "doc { line-height: 1.1; }\ncard { background: #eeeeee; }\n";
    let pages = pages(style, &format!("#card[{LINES}]"));
    let (top, height) = boxes(&pages)[0];
    near(height, 66.0);
    // Descenders of Source Serif 4 reach about 0.24 em.
    let below = top + height - baseline(&pages, "Three");
    assert!(below > 0.24 * 20.0, "{below}");
    assert!(baseline(&pages, "One") - top > 0.75 * 20.0);
}

#[test]
fn lines_on_a_grid_stay_on_it() {
    let grid = "page { baseline-grid: 24pt; }\n";
    let style = format!("{grid}doc {{ line-height: 1.1; }}\n");
    near(apart(&style, LINES, "One", "Two"), 24.0);
    // The font alone is too tall for one grid line.
    near(apart(grid, LINES, "One", "Two"), 48.0);
}

#[test]
fn a_column_set_balances_tight_lines() {
    let style = "doc { line-height: 1; }\ncard { columns: 2; }\n";
    let pages = pages(style, "#card[A1\\\nA2\\\nA3\\\nB1\\\nB2\\\nB3]\n");
    near(baseline(&pages, "A1"), baseline(&pages, "B1"));
    near(baseline(&pages, "A3") - baseline(&pages, "A1"), 40.0);
}

/// Answers over ruled lines stand on the rules, as without a line height.
#[test]
fn answers_over_rules_keep_their_place() {
    let style = "card { rule-lines: 4; rule-spacing: 24pt; rule-stroke: 0.5pt solid black; \
                 display: overlay; }\n";
    let text = format!("Before.\n\n#card[{LINES}]\n");
    let plain = apart(style, &text, "One", "Three");
    let tight = apart(
        &format!("{style}card {{ line-height: 1; }}\n"),
        &text,
        "One",
        "Three",
    );
    near(plain, 48.0);
    near(tight, plain);
}

/// A larger word on one line does not move the lines after it further down.
#[test]
fn a_larger_word_over_rules_takes_its_own_line_s_room() {
    let style = "doc { font-size: 10pt; }\n.big { font-size: 30pt; }\n\
                 card { rule-lines: 6; rule-spacing: 24pt; rule-stroke: 0.5pt solid black; \
                 display: overlay; }\n";
    let text = "#card[One #styled(class: \"big\")[big]\\\nTwo\\\nThree]\n";
    near(apart(style, text, "Two", "Three"), 24.0);
    let tight = format!("{style}card {{ line-height: 1.1; }}\n");
    near(apart(&tight, text, "Two", "Three"), 24.0);
}

#[test]
fn a_line_height_is_positive() {
    for value in ["0", "-1", "0pt", "1em - 2pt", "auto 1"] {
        let world = world("pdf", &format!("doc {{ line-height: {value}; }}\n"), LINES);
        let compiled = folio::compile(&world, Target::Pdf, Some(&notes())).unwrap();
        assert!(!compiled.diagnostics.is_empty(), "{value}");
    }
}

/// Word and PowerPoint files are as without it, and say so.
#[test]
fn office_files_report_it() {
    for (name, target) in [("docx", Target::Docx), ("pptx", Target::Pptx)] {
        let text = format!("#slide[\n= One\n\n{LINES}]\n");
        let world = world(name, "doc { line-height: 1.1; }\n", &text);
        let compiled = folio::compile(&world, target, Some(&notes())).unwrap();
        assert!(compiled.output.is_some(), "{:?}", compiled.diagnostics);
        let build = folio::BuildKey {
            target,
            variant: Some(notes()),
            version: None,
        };
        let reports = folio::export_report(&world, [build]).unwrap();
        let of = |name: &str| {
            reports[0].items.iter().any(|item| {
                item.span.is_some()
                    && matches!(&item.item,
                        folio::ReportItem::Unsupported { property, element, .. }
                            if property == "line-height" && element == name)
            })
        };
        assert!(of("paragraph") && of("heading"), "{:?}", reports[0].items);
    }
}
