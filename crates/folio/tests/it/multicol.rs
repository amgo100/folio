//! The multicol component (SPEC §13.2, #1124) through the whole pipeline:
//! column sets that open at their element, fill their columns in order,
//! break across pages and end with their element, the gap and rule between
//! columns, notes under columns, and incremental layout that matches fresh
//! builds. The prototype column container's tests (`containers.rs`) run
//! here against the first-party component, which every world has.

use folio::{Diagnostic, Page, Pages, World};
use folio_component::{Abs, Fragment, Point, Target};

const MANIFEST: &str = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n";

/// A5 with 15mm margins: a body of 118mm by 180mm, and sets of two
/// columns 12pt apart, filled in order.
const SHEET: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                     margin-inner: 15mm; margin-outer: 15mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                     .two { columns: 2; column-gap: 12pt; column-fill: auto; }\n\
                     .three { columns: 3; column-gap: 12pt; }\n\
                     .one { columns: 1; }\n";

/// The project's element that holds a set, as a teacher declares one.
const ELEMENT: &str = "#element set() {\n  kind: block\n  body: blocks\n}\n\n";

const WORDS: &[&str] = &[
    "force",
    "energy",
    "momentum",
    "the",
    "of",
    "a",
    "field",
    "charge",
    "is",
    "and",
    "wave",
    "particle",
    "mass",
    "velocity",
    "in",
    "acceleration",
];

/// `words` words of prose, different for each seed.
fn prose(seed: usize, words: usize) -> String {
    (0..words)
        .map(|i| WORDS[(seed * 7 + i * 3 + i / 5) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// A paragraph before a column set of `paragraphs` paragraphs, and one
/// after it.
fn document(paragraphs: usize, class: &str) -> String {
    let mut out = format!(
        "{ELEMENT}Before the set. {}\n\n#set(class: \"{class}\")[\n",
        prose(0, 40)
    );
    for p in 0..paragraphs {
        out.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 60)));
    }
    out.push_str("]\n\nAfter the set. ");
    out.push_str(&prose(99, 30));
    out.push('\n');
    out
}

fn world_with(main: &str, sheet: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fsty", sheet).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

fn world(main: &str) -> World {
    world_with(main, SHEET)
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

fn pdf(world: &World) -> Vec<u8> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    compiled.output.expect("a PDF").to_vec()
}

/// The glyph runs of a fragment and its descendants, with their origins on
/// the page.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Point, String)>) {
    for (pos, item) in &fragment.items {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            folio::FragmentItem::Group(group) => runs(group, p, out),
            folio::FragmentItem::Text(run) => out.push((p, run.text.to_string())),
            _ => {}
        }
    }
}

fn page_runs(page: &Page) -> Vec<(Point, String)> {
    let mut out = Vec::new();
    runs(&page.fragment, Point::zero(), &mut out);
    out
}

/// The text of a page's runs, in drawing order.
fn page_text(page: &Page) -> String {
    page_runs(page)
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The leftmost x of the runs of a page that hold `needle`.
fn x_of(page: &Page, needle: &str) -> Option<Abs> {
    page_runs(page)
        .into_iter()
        .filter(|(_, t)| t.contains(needle))
        .map(|(p, _)| p.x)
        .reduce(Abs::min)
}

/// The vertical lines among the shapes of a fragment and its descendants:
/// their x on the page, top and foot.
fn rules(fragment: &Fragment, at: Point, out: &mut Vec<(Abs, Abs, Abs)>) {
    for (pos, item) in &fragment.items {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            folio::FragmentItem::Group(group) => rules(group, p, out),
            folio::FragmentItem::Shape { shape, .. } => {
                let points: Vec<Point> = shape
                    .path
                    .0
                    .iter()
                    .filter_map(|item| match item {
                        folio_component::PathItem::MoveTo(q)
                        | folio_component::PathItem::LineTo(q) => Some(*q),
                        _ => None,
                    })
                    .collect();
                if let [a, b] = points.as_slice()
                    && a.x == b.x
                    && shape.stroke.is_some()
                {
                    out.push((p.x + a.x, p.y + a.y, p.y + b.y));
                }
            }
            _ => {}
        }
    }
}

fn page_rules(page: &Page) -> Vec<(Abs, Abs, Abs)> {
    let mut out = Vec::new();
    rules(&page.fragment, Point::zero(), &mut out);
    out
}

/// The diagnostics of a build but the detail ones that only `folio check
/// --layout` shows (`underfull-line`).
fn warnings(diags: &[Diagnostic]) -> Vec<String> {
    diags
        .iter()
        .filter(|d| d.code.as_deref() != Some("underfull-line"))
        .map(|d| format!("{:?}: {}", d.code, d.message))
        .collect()
}

#[test]
fn a_column_set_opens_below_single_column_text_and_fills_in_order() {
    let world = world(&document(2, "two"));
    let pages = pages(&world);
    let page = &pages.pages[0];
    // The paragraph before the set spans the body; the set's text is in
    // two columns, the second a column and a gap to the right.
    let left = x_of(page, "Before the set.").unwrap();
    assert_eq!(x_of(page, "Paragraph 0"), Some(left));
    let column = (Abs::mm(118.0) - Abs::pt(12.0)) / 2.0;
    let right = left + column + Abs::pt(12.0);
    let runs = page_runs(page);
    assert!(
        runs.iter().any(|(p, _)| (p.x - right).to_pt().abs() < 0.5),
        "{runs:?}"
    );
    // No line of the set reaches into the gap.
    assert!(
        runs.iter()
            .all(|(p, _)| p.x < left + column || p.x >= right - Abs::pt(0.5))
    );
    // The set opens below the paragraph before it, and its second column
    // starts level with its first.
    let y = |needle: &str| runs.iter().find(|(_, t)| t.contains(needle)).unwrap().0.y;
    assert!(y("Before the set.") < y("Paragraph 0"));
    let top_right = runs
        .iter()
        .filter(|(p, _)| p.x >= right - Abs::pt(0.5))
        .map(|(p, _)| p.y)
        .reduce(Abs::min);
    assert_eq!(top_right, Some(y("Paragraph 0")));
    // Filled in order, the first column takes as much as the region holds:
    // the set is as tall as the page's body, and the text after it follows
    // on the next page.
    assert!(!page_text(page).contains("After the set."));
    assert!(page_text(&pages.pages[1]).contains("After the set."));
    assert!(warnings(&diagnostics(&world)).is_empty());
}

#[test]
fn without_columns_or_with_one_the_content_spans_the_body() {
    for class in ["none", "one"] {
        let world = world(&document(2, class));
        let first = &pages(&world).pages[0];
        let left = x_of(first, "Before the set.").unwrap();
        for p in 0..2 {
            assert_eq!(
                x_of(first, &format!("Paragraph {p}")),
                Some(left),
                "{class}"
            );
        }
        assert!(warnings(&diagnostics(&world)).is_empty());
    }
}

#[test]
fn three_columns_share_the_width() {
    let world = world(&document(6, "three"));
    let page = &pages(&world).pages[0];
    let left = x_of(page, "Before the set.").unwrap();
    let column = (Abs::mm(118.0) - Abs::pt(24.0)) / 3.0;
    let mut starts: Vec<f64> = page_runs(page)
        .iter()
        .map(|(p, _)| ((p.x - left).to_pt() * 10.0).round() / 10.0)
        .collect();
    starts.sort_by(f64::total_cmp);
    starts.dedup();
    for i in 0..3 {
        let x = ((column + Abs::pt(12.0)) * i as f64).to_pt();
        assert!(
            starts.iter().any(|s| (s - x).abs() < 0.5),
            "column {i} at {x}: {starts:?}"
        );
    }
}

#[test]
fn a_long_set_breaks_across_pages_and_resumes_in_its_first_column() {
    let world = world(&document(40, "two"));
    let pages = pages(&world);
    assert!(pages.pages.len() >= 3, "{} pages", pages.pages.len());
    // Every paragraph is set once, in order, and the text after the set
    // follows it.
    let all: String = pages.pages.iter().map(page_text).collect();
    let mut at = 0;
    for p in 0..40 {
        let needle = format!("Paragraph {p}:");
        let found = all[at..]
            .find(&needle)
            .unwrap_or_else(|| panic!("{needle} missing or out of order"));
        at += found + needle.len();
        assert!(!all[at..].contains(&needle), "{needle} set twice");
    }
    assert!(all[at..].contains("After the set."));
    // A page in the middle of the set has both columns, the left one
    // starting at the body's top.
    let middle = &pages.pages[1];
    let runs = page_runs(middle);
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    assert!(runs.iter().any(|(p, _)| p.x < half) && runs.iter().any(|(p, _)| p.x > half));
    let top_left = runs.iter().filter(|(p, _)| p.x < half).map(|(p, _)| p.y);
    let top_right = runs.iter().filter(|(p, _)| p.x > half).map(|(p, _)| p.y);
    assert_eq!(top_left.reduce(Abs::min), top_right.reduce(Abs::min));
    // Filled in order: the first page's left column ends at the body's
    // foot, as low as its right column.
    let first = page_runs(&pages.pages[0]);
    let low = |right: bool| {
        first
            .iter()
            .filter(|(p, t)| (p.x > half) == right && !t.contains("Before"))
            .map(|(p, _)| p.y)
            .reduce(Abs::max)
            .unwrap()
    };
    assert!((low(false) - low(true)).to_pt().abs() < 14.0);
    assert!(warnings(&diagnostics(&world)).is_empty());
}

/// An edit inside a set, before it and after it gives, incrementally,
/// what a fresh build gives (SPEC §2.3), and an edit after the set leaves
/// the pages before it to the cache.
#[test]
fn incremental_layout_of_a_set_matches_a_fresh_build() {
    let source = document(40, "two rule");
    let sheet = format!("{SHEET}.rule {{ column-rule: 0.4pt solid; }}\n");
    let mut world = world_with(&source, &sheet);
    let before = pages(&world);
    let edits = [
        (
            "Paragraph 3:",
            "Paragraph three, much longer than before it was:",
        ),
        ("Paragraph 25:", "P25:"),
        (
            "Before the set.",
            "Before the column set, a sentence longer.",
        ),
        ("After the set.", "After the set, edited."),
    ];
    let mut text = source.clone();
    for (from, to) in edits {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), to)
            .unwrap();
        text.replace_range(start..start + from.len(), to);
        let fresh = world_with(&text, &sheet);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
        assert_eq!(pdf(&world), pdf(&fresh), "after {from:?}");
    }
    // A stylesheet edit: three columns, then a wider gap.
    for edited in [
        sheet.replace("columns: 2;", "columns: 3;"),
        sheet.replace("column-gap: 12pt;", "column-gap: 2em;"),
    ] {
        world.set_source("main.fsty", &edited).unwrap();
        let fresh = world_with(&text, &edited);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "{edited}");
        assert_eq!(pdf(&world), pdf(&fresh), "{edited}");
    }
    // Back to the start: the pages are those of the first build.
    world.set_source("main.fsty", &sheet).unwrap();
    world.set_source("main.fol", &source).unwrap();
    assert_eq!(pages(&world).hashes, before.hashes);
    // An edit after the set changes only the last page.
    let edited = source.replace("After the set.", "After the set, changed.");
    world.set_source("main.fol", &edited).unwrap();
    let after = pages(&world);
    assert_eq!(after.changed(&before), vec![after.pages.len() - 1]);
}

#[test]
fn the_rule_stands_in_the_middle_of_each_gap_between_columns_with_content() {
    let sheet = format!("{SHEET}.rule {{ column-rule: 0.4pt solid #808080; }}\n");
    let world = world_with(&document(40, "three rule"), &sheet);
    let pages = pages(&world);
    let left = x_of(&pages.pages[0], "Before the set.").unwrap();
    let column = (Abs::mm(118.0) - Abs::pt(24.0)) / 3.0;
    let gaps = [
        left + column + Abs::pt(6.0),
        left + column * 2.0 + Abs::pt(18.0),
    ];
    // The set ends, balanced, on the last page, above the text after it.
    let last = pages.pages.len() - 1;
    assert!(page_text(&pages.pages[last]).contains("After the set."));
    assert!(page_rules(&pages.pages[last]).len() <= 2);
    for (i, page) in pages.pages.iter().enumerate() {
        let found = page_rules(page);
        if i < last {
            // A full page of the set: a rule in each of its two gaps, as
            // tall as its columns.
            assert_eq!(found.len(), 2, "page {i}: {found:?}");
            for ((x, top, foot), gap) in found.iter().zip(gaps) {
                assert!((*x - gap).to_pt().abs() < 0.01, "{x:?} {gap:?}");
                assert!(*foot - *top > Abs::mm(100.0));
            }
        }
    }
    // A set whose content fits in its first column draws no rule.
    let short = format!("{ELEMENT}#set(class: \"three rule\")[A short set.]\n");
    let world = world_with(&short, &sheet);
    let pages = self::pages(&world);
    assert!(page_rules(&pages.pages[0]).is_empty());
    assert!(warnings(&diagnostics(&world)).is_empty());
}

#[test]
fn a_gap_in_ems_is_taken_at_the_sets_font_size() {
    let sheet = format!("{SHEET}.wide {{ columns: 2; column-gap: 2em; font-size: 10pt; }}\n");
    let world = world_with(&document(4, "wide"), &sheet);
    let page = &pages(&world).pages[0];
    let left = x_of(page, "Before the set.").unwrap();
    let column = (Abs::mm(118.0) - Abs::pt(20.0)) / 2.0;
    let right = left + column + Abs::pt(20.0);
    assert!(
        page_runs(page)
            .iter()
            .any(|(p, _)| (p.x - right).to_pt().abs() < 0.5)
    );
}

#[test]
fn the_notes_of_a_set_go_to_the_page_foot_or_under_their_columns() {
    let main = document(2, "two")
        .replace(
            "Paragraph 0:",
            "Paragraph 0#footnote[First note, in the first column.]:",
        )
        .replace(
            "\n\n]\n\nAfter",
            "#footnote[Second note, in the second column.]\n\n]\n\nAfter",
        );
    // At the page's foot, below both columns, in the order of their
    // anchors, by default.
    let world = world(&main);
    let page = &pages(&world).pages[0];
    let runs = page_runs(page);
    let at = |needle: &str| runs.iter().find(|(_, t)| t.contains(needle)).unwrap().0;
    let lowest = runs
        .iter()
        .filter(|(_, t)| t.contains("Paragraph"))
        .map(|(p, _)| p.y)
        .reduce(Abs::max)
        .unwrap();
    assert!(lowest < at("First note").y);
    assert!(at("First note").y < at("Second note").y);
    assert_eq!(at("First note").x, at("Second note").x);
    assert!(warnings(&diagnostics(&world)).is_empty());
    // Under their columns with `footnote-columns: per-column`: the second
    // note beside the first, at the foot of its column.
    let sheet = format!("{SHEET}.two {{ footnote-columns: per-column; }}\n");
    let world = world_with(&main, &sheet);
    let page = &pages(&world).pages[0];
    let runs = page_runs(page);
    let at = |needle: &str| runs.iter().find(|(_, t)| t.contains(needle)).unwrap().0;
    assert!(at("First note").x < at("Second note").x);
    assert!((at("First note").y - at("Second note").y).to_pt().abs() < 14.0);
    assert!(warnings(&diagnostics(&world)).is_empty());
}

#[test]
fn an_empty_set_or_a_set_in_a_set_lays_out() {
    let main = format!(
        "{ELEMENT}Before.\n\n#set(class: \"two\")[]\n\n\
         #set(class: \"two\")[\n{}\n\n#set(class: \"three\")[\n{}\n]\n\n{}\n]\n\nAfter.\n",
        prose(1, 120),
        prose(2, 120),
        prose(3, 120)
    );
    let world = world(&main);
    let pages = pages(&world);
    let all: String = pages.pages.iter().map(page_text).collect();
    assert!(all.contains("Before.") && all.contains("After."));
    assert!(
        warnings(&diagnostics(&world)).is_empty(),
        "{:?}",
        warnings(&diagnostics(&world))
    );
}

#[test]
fn a_teachers_two_column_rule_lays_out_on_a_section() {
    // A rule on the section a heading of class `two-col` opens, selected
    // through its heading's class rather than written with
    // `#section(class: ..)` (SPEC §13.2).
    let mut main =
        String::from("Single-column text first.\n\n#heading(class: \"two-col\")[Notes]\n\n");
    for p in 0..30 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p, 50)));
    }
    let sheet = format!(
        "{SHEET}$rule: #7a7a7a;\n\
         section:has(heading.two-col) {{ columns: 2; column-gap: 6mm; column-rule: 0.4pt $rule; }}\n"
    );
    let world = world_with(&main, &sheet);
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2);
    assert!(!page_rules(&pages.pages[0]).is_empty());
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    assert!(page_runs(&pages.pages[1]).iter().any(|(p, _)| p.x > half));
    assert!(
        warnings(&diagnostics(&world)).is_empty(),
        "{:?}",
        warnings(&diagnostics(&world))
    );
}

#[test]
fn a_rule_of_the_wrong_kind_is_reported_at_its_declaration() {
    for wrong in ["0.4pt dashd #808080", "3", "double"] {
        let sheet = format!("{SHEET}.rule {{ column-rule: {wrong}; }}\n");
        let world = world_with(&document(12, "two rule"), &sheet);
        let reported = warnings(&diagnostics(&world));
        assert!(
            reported.iter().any(|w| w.contains("column-rule")),
            "{wrong}: {reported:?}"
        );
        // The declaration is ignored: no rule.
        assert!(pages(&world).pages.iter().all(|p| page_rules(p).is_empty()));
    }
}

#[test]
fn columns_whose_gaps_fill_the_width_keep_inside_it() {
    // 32 columns with gaps of 5mm in a body 118mm wide: 23 columns fit.
    let sheet = format!("{SHEET}.many {{ columns: 32; column-gap: 5mm; }}\n");
    let world = world_with(&document(2, "many"), &sheet);
    let pages = pages(&world);
    let right = Abs::mm(15.0 + 118.0);
    for page in &pages.pages {
        for (p, t) in page_runs(page) {
            assert!(p.x < right, "{t} at {:?}", p.x);
        }
    }
    let all: String = pages.pages.iter().map(page_text).collect();
    assert!(all.contains("After the set."));
}

#[test]
fn a_set_that_ends_in_its_region_is_balanced() {
    let sheet = format!("{SHEET}.bal {{ columns: 2; column-gap: 12pt; }}\n");
    let world = world_with(&document(2, "bal"), &sheet);
    let pages = pages(&world);
    // Balanced, the set is short enough for the text after it to follow
    // on its page, which filled in order it is not.
    assert!(page_text(&pages.pages[0]).contains("After the set."));
    let runs = page_runs(&pages.pages[0]);
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let after = runs
        .iter()
        .find(|(_, t)| t.contains("After the set."))
        .unwrap()
        .0
        .y;
    let foot = |right: bool| {
        runs.iter()
            .filter(|(p, _)| (p.x > half) == right && p.y < after)
            .map(|(p, _)| p.y)
            .reduce(Abs::max)
            .unwrap()
    };
    // The columns end within a line (22pt here) and the space between two
    // paragraphs of each other.
    assert!((foot(false) - foot(true)).to_pt().abs() <= 30.0);
    assert!(warnings(&diagnostics(&world)).is_empty());
}

#[test]
fn a_balanced_set_on_a_grid_keeps_its_lines_and_what_follows_on_the_grid() {
    let sheet = format!(
        "{SHEET}page {{ baseline-grid: 14pt; }}\ndoc {{ font-size: 10pt; leading: 3pt; }}\n\
         .bal {{ columns: 2; column-gap: 12pt; }}\n"
    );
    let world = world_with(&document(2, "bal"), &sheet);
    let pages = pages(&world);
    let page = &pages.pages[0];
    let first = page.baselines.first().copied().unwrap();
    for baseline in page.baselines.iter() {
        let lines = (*baseline - first).to_pt() / 14.0;
        assert!(
            (lines - lines.round()).abs() < 1e-3,
            "{baseline:?} off the grid"
        );
    }
    assert!(page_text(page).contains("After the set."));
}

#[test]
fn incremental_layout_of_a_balanced_set_matches_a_fresh_build() {
    let sheet = format!("{SHEET}.bal {{ columns: 3; column-gap: 12pt; }}\n");
    let source = document(12, "bal");
    let mut world = world_with(&source, &sheet);
    let mut text = source.clone();
    for (from, to) in [
        (
            "Paragraph 3:",
            "Paragraph three, much longer than before it was:",
        ),
        ("Paragraph 11:", "P11:"),
        ("Before the set.", "Before."),
    ] {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), to)
            .unwrap();
        text.replace_range(start..start + from.len(), to);
        let fresh = world_with(&text, &sheet);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
        assert_eq!(pdf(&world), pdf(&fresh), "after {from:?}");
    }
}

#[test]
fn in_a_language_written_right_to_left_the_first_column_is_on_the_right() {
    let sheet = format!("{SHEET}.rtl {{ lang: \"he\"; column-rule: 0.4pt solid; }}\n");
    let world = world_with(&document(2, "two rtl"), &sheet);
    let pages = pages(&world);
    let page = &pages.pages[0];
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    // The set starts in the right-hand column, and continues in the left.
    assert!(x_of(page, "Paragraph 0").unwrap() > half);
    assert!(
        page_runs(page)
            .iter()
            .any(|(p, t)| p.x < half && !t.contains("Before") && !t.contains("After"))
    );
    // The rule stands in the middle of the gap all the same.
    let left = Abs::mm(15.0);
    let column = (Abs::mm(118.0) - Abs::pt(12.0)) / 2.0;
    let rules = page_rules(page);
    assert_eq!(rules.len(), 1);
    assert!((rules[0].0 - (left + column + Abs::pt(6.0))).to_pt().abs() < 0.01);
}

#[test]
fn a_balanced_set_keeps_its_notes_under_their_columns_without_a_word() {
    let note = prose(5, 60);
    let main = document(3, "bal")
        .replace(
            "Paragraph 0:",
            &format!("Paragraph 0#footnote[Long note. {note} Its end.]:"),
        )
        .replace(
            "\n\n]\n\nAfter",
            &format!(
                "#footnote[Late note. {} Its end too.]\n\n]\n\nAfter",
                prose(6, 40)
            ),
        );
    let sheet = format!("{SHEET}.bal {{ columns: 2; footnote-columns: per-column; }}\n");
    let world = world_with(&main, &sheet);
    let all: String = pages(&world).pages.iter().map(page_text).collect();
    assert!(
        all.contains("Its end.") && all.contains("Its end too."),
        "{all}"
    );
    let reported = warnings(&diagnostics(&world));
    assert!(reported.is_empty(), "{reported:?}");
}

/// A note of a set at the foot of a page goes on, on a page of another
/// master, with the text that page ended before (SPEC §7.8, D-1967-1).
#[test]
fn a_note_of_a_set_continues_whole_on_a_page_of_another_master() {
    let note: String = (0..600).map(|i| format!("word{i} ")).collect();
    let main = format!(
        "{ELEMENT}#section(class: \"wide\")[\n#set(class: \"two\")[\nNoted#footnote[{note}] \
         here. {}\n]\n]\n\n#section(class: \"plain\")[\nAfter it.\n]\n",
        prose(1, 60)
    );
    let sheet = format!(
        "{SHEET}page.wide {{ page-size: A5 landscape; }}\n\
         section.wide {{ break-before: page(wide); }}\n\
         section.plain {{ break-before: page(default); }}\n"
    );
    let shown: Vec<String> = pages(&world_with(&main, &sheet))
        .pages
        .iter()
        .map(page_text)
        .collect();
    assert!(shown[1].contains("(cont.)"), "{shown:?}");
    let plain = |text: &str| -> String { text.chars().filter(|c| c.is_alphanumeric()).collect() };
    let all = plain(
        &shown
            .concat()
            .replace("(cont.)", "")
            .replace("After it.", ""),
    );
    assert!(all.contains(&plain(&note)), "{shown:?}");
}

/// `footnote-columns: page`, the initial value, sets a set's notes at the
/// page's foot, as no declaration does (D-1124-1 = A).
#[test]
fn footnote_columns_page_is_the_initial_value() {
    let main = document(2, "two").replace(
        "Paragraph 0:",
        "Paragraph 0#footnote[A note at the page's foot.]:",
    );
    let plain = world(&main);
    let page = world_with(
        &main,
        &format!("{SHEET}.two {{ footnote-columns: page; }}\n"),
    );
    assert_eq!(pages(&plain).hashes, pages(&page).hashes);
    assert!(warnings(&diagnostics(&page)).is_empty());
}

/// `break-before: column` inside a set starts the next column, and from
/// the last column the first of the next page (SPEC §13.2, #1180).
#[test]
fn a_column_break_starts_the_next_column() {
    let sheet = format!("{SHEET}.next {{ break-before: column; }}\n");
    let main = format!(
        "{ELEMENT}Before the set.\n\n#set(class: \"two\")[\nFirst short paragraph.\n\n\
         #set(class: \"next\")[Second paragraph, in the next column.]\n\n\
         #set(class: \"next\")[Third paragraph, on the next page.]\n]\n\nAfter the set.\n"
    );
    let world = world_with(&main, &sheet);
    let pages = pages(&world);
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let first = &pages.pages[0];
    assert!(x_of(first, "First short").unwrap() < half);
    assert!(x_of(first, "Second paragraph").unwrap() > half);
    let y = |page: &Page, needle: &str| {
        page_runs(page)
            .into_iter()
            .find(|(_, t)| t.contains(needle))
            .unwrap()
            .0
            .y
    };
    assert_eq!(y(first, "First short"), y(first, "Second paragraph"));
    assert!(!page_text(first).contains("Third paragraph"));
    assert!(x_of(&pages.pages[1], "Third paragraph").unwrap() < half);
    assert!(warnings(&diagnostics(&world)).is_empty());
}

/// Where each glyph run of a page starts, where it ends, and its text.
fn line_ends(page: &Page) -> Vec<(Point, Abs, String)> {
    fn walk(fragment: &Fragment, at: Point, out: &mut Vec<(Point, Abs, String)>) {
        for (pos, item) in &fragment.items {
            let p = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                folio::FragmentItem::Group(group) => walk(group, p, out),
                folio::FragmentItem::Text(run) => {
                    let width = run
                        .glyphs
                        .iter()
                        .map(|g| g.x_advance.at(run.size))
                        .fold(Abs::zero(), |a, b| a + b);
                    out.push((p, p.x + width, run.text.to_string()));
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&page.fragment, Point::zero(), &mut out);
    out
}

/// A set of two balanced columns, a block across them, and the rest of
/// the set below it in columns again (SPEC §13.2, #1126).
fn spanned(before: usize, after: usize) -> String {
    spanned_with(before, after, 30)
}

/// [`spanned`], with a banner of `words` words after its first sentence.
fn spanned_with(before: usize, after: usize, words: usize) -> String {
    let mut out = format!(
        "{ELEMENT}#element banner() {{\n  kind: block\n  body: blocks\n}}\n\n\
         Before the set.\n\n#set(class: \"two\")[\n"
    );
    for p in 0..before {
        out.push_str(&format!("Above {p}: {}\n\n", prose(p + 1, 40)));
    }
    out.push_str("#banner(class: \"wide\")[The banner spans both columns. ");
    out.push_str(&prose(50, words));
    out.push_str(" The banner ends.]\n\n");
    for p in 0..after {
        out.push_str(&format!("Below {p}: {}\n\n", prose(p + 20, 40)));
    }
    out.push_str("]\n\nAfter the set.\n");
    out
}

const SPAN_SHEET: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                          margin-inner: 15mm; margin-outer: 15mm; }\n\
                          doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                          .two { columns: 2; column-gap: 12pt; column-rule: 0.4pt solid; }\n\
                          .wide { column-span: all; }\n";

#[test]
fn a_spanning_block_splits_a_set_into_segments() {
    let world = world_with(&spanned(3, 3), SPAN_SHEET);
    let pages = pages(&world);
    let page = &pages.pages[0];
    let left = x_of(page, "Before the set.").unwrap();
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let runs = page_runs(page);
    let y = |needle: &str| runs.iter().find(|(_, t)| t.contains(needle)).unwrap().0.y;
    // The banner starts at the body's left and runs past its middle.
    assert_eq!(x_of(page, "The banner spans"), Some(left));
    let ends = line_ends(page);
    assert!(
        ends.iter()
            .any(|(at, end, t)| t.contains("The banner spans") && at.x == left && *end > half),
        "the banner's first line runs past the body's middle"
    );
    // Above it, the segment is balanced in two columns; below it, the rest
    // is in two columns again.
    let banner = y("The banner spans");
    let above: Vec<_> = runs
        .iter()
        .filter(|(p, _)| p.y < banner && p.y > y("Before"))
        .collect();
    assert!(above.iter().any(|(p, _)| p.x < half) && above.iter().any(|(p, _)| p.x > half));
    assert!(y("Above 0") < banner && banner < y("Below 0"));
    assert!(runs.iter().any(|(p, _)| p.y > banner && p.x > half));
    // The rules stand beside each segment, not across the banner.
    for (_, top, foot) in page_rules(page) {
        assert!(
            foot <= banner - Abs::pt(5.0) || top >= banner,
            "{top:?}..{foot:?} {banner:?}"
        );
    }
    assert!(
        warnings(&diagnostics(&world)).is_empty(),
        "{:?}",
        warnings(&diagnostics(&world))
    );
}

#[test]
fn a_spanning_block_that_does_not_fit_starts_the_next_page() {
    // A banner of some ten full-width lines after a segment that leaves
    // less room than that on its page: it moves to the next page whole,
    // as an unbreakable block would, rather than break.
    for before in 8..14 {
        let world = world_with(&spanned_with(before, 2, 140), SPAN_SHEET);
        let pages = pages(&world);
        let text: Vec<String> = pages.pages.iter().map(page_text).collect();
        let starts = text
            .iter()
            .position(|t| t.contains("The banner spans"))
            .unwrap();
        let ends = text
            .iter()
            .position(|t| t.contains("The banner ends."))
            .unwrap();
        assert_eq!(starts, ends, "{before}: the banner broke across pages");
        // Every paragraph once, in order.
        let all = text.concat();
        let mut at = 0;
        for needle in (0..before)
            .map(|p| format!("Above {p}:"))
            .chain(["The banner spans".to_string()])
            .chain((0..2).map(|p| format!("Below {p}:")))
        {
            let found = all[at..]
                .find(&needle)
                .unwrap_or_else(|| panic!("{needle}"));
            at += found + needle.len();
        }
        assert!(
            warnings(&diagnostics(&world)).is_empty(),
            "{:?}",
            warnings(&diagnostics(&world))
        );
    }
}

#[test]
fn incremental_layout_of_a_spanned_set_matches_a_fresh_build() {
    let source = spanned(8, 6);
    let mut world = world_with(&source, SPAN_SHEET);
    let mut text = source.clone();
    for (from, to) in [
        (
            "Above 2:",
            "Above two, a good deal longer than it was before:",
        ),
        ("The banner spans", "The banner, edited, spans"),
        ("Below 4:", "B4:"),
    ] {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), to)
            .unwrap();
        text.replace_range(start..start + from.len(), to);
        let fresh = world_with(&text, SPAN_SHEET);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
        assert_eq!(pdf(&world), pdf(&fresh), "after {from:?}");
    }
}

/// The done-criterion of #1126: a two-column set whose content is in
/// sections, where a spanning heading, which opens a section of its own,
/// and a spanning block in the middle of a section are set across the
/// columns, with the columns above each balanced and the set going on in
/// columns below (#1197). A figure is a float, which the look-ahead does
/// not see: spanning floats are #1127's.
#[test]
fn a_spanning_heading_and_block_inside_sections_span_the_columns() {
    let mut main = format!("{ELEMENT}Before the set.\n\n#set(class: \"two\")[\n= Notes\n\n");
    for p in 0..3 {
        main.push_str(&format!("Para {p}: {}\n\n", prose(p, 40)));
    }
    main.push_str("#heading(level: 2, class: \"wide\")[A heading across the columns]\n\n");
    for p in 3..6 {
        main.push_str(&format!("Para {p}: {}\n\n", prose(p, 40)));
    }
    main.push_str(
        "#set(class: \"wide\")[A block across the columns, a sentence long enough to \
         need more than one column's width.]\n\n",
    );
    for p in 6..9 {
        main.push_str(&format!("Para {p}: {}\n\n", prose(p, 40)));
    }
    main.push_str("]\n\nAfter the set.\n");
    let world = world_with(&main, SPAN_SHEET);
    let pages = pages(&world);
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let left = Abs::mm(15.0);
    for needle in ["A heading across the columns", "A block across the columns"] {
        let (page, at) = find(&pages, needle);
        // It starts at the body's left and runs past its middle.
        let ends = line_ends(&pages.pages[page]);
        let line = ends.iter().find(|(_, _, t)| t.contains(needle)).unwrap();
        assert!(
            (line.0.x - left).to_pt().abs() < 0.5,
            "{needle} at {:?}",
            line.0.x
        );
        assert!(line.1 > half, "{needle} ends at {:?}", line.1);
        // Columns above it and below it on its page.
        // Columns above it, unless it moved whole to the top of its page.
        let runs = page_runs(&pages.pages[page]);
        let tops_page = runs.iter().all(|(p, _)| p.y >= at.y);
        assert!(
            tops_page || runs.iter().any(|(p, _)| p.y < at.y && p.x > half),
            "{needle}: no second column above"
        );
        assert!(
            runs.iter()
                .any(|(p, _)| p.y > at.y + Abs::pt(30.0) && p.x > half),
            "{needle}: no second column below"
        );
    }
    let all: String = pages.pages.iter().map(page_text).collect();
    for p in 0..9 {
        assert_eq!(all.matches(&format!("Para {p}:")).count(), 1, "{p}");
    }
    assert!(
        warnings(&diagnostics(&world)).is_empty(),
        "{:?}",
        warnings(&diagnostics(&world))
    );
}

/// The page and position of the first run that holds `needle`.
fn find(pages: &Pages, needle: &str) -> (usize, Point) {
    for (i, page) in pages.pages.iter().enumerate() {
        if let Some((p, _)) = page_runs(page)
            .into_iter()
            .find(|(_, t)| t.contains(needle))
        {
            return (i, p);
        }
    }
    panic!("no {needle:?}");
}

/// A glossary of `entries` terms, set wholly in columns by its page.
fn glossary(entries: usize) -> String {
    let mut out = String::from("= Glossary\n\n");
    for e in 0..entries {
        out.push_str(&format!("/ Entry {e}.: {}\n\n", prose(e + 3, 18)));
    }
    out
}

const PAGE_SHEET: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                          margin-inner: 15mm; margin-outer: 15mm; columns: 3; \
                          column-gap: 4mm; column-rule: 0.4pt solid; }\n\
                          doc { font: \"Source Serif 4\"; font-size: 9pt; }\n";

/// The width of a column of a three-column page.
fn third_width() -> Abs {
    (Abs::mm(118.0) - Abs::mm(8.0)) / 3.0
}

/// The x at which the columns of a three-column page start.
fn third(i: usize) -> Abs {
    Abs::mm(15.0) + (third_width() + Abs::mm(4.0)) * i as f64
}

/// Whether `x` is inside column `i` of a three-column page.
fn in_third(x: Abs, i: usize) -> bool {
    x >= third(i) - Abs::pt(0.5) && x < third(i) + third_width()
}

/// `page { columns: 3; }` sets the whole body in three columns through the
/// core's page trigger (#1120, #1128), with the page's gap and rule, and
/// balances them on the last page.
#[test]
fn a_glossary_set_wholly_in_three_columns_balances_on_its_last_page() {
    let world = world_with(&glossary(126), PAGE_SHEET);
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2, "{} pages", pages.pages.len());
    for (i, page) in pages.pages.iter().enumerate() {
        let runs = page_runs(page);
        // Each column starts where three columns 4mm apart do.
        for col in 0..3 {
            assert!(
                runs.iter().any(|(p, _)| in_third(p.x, col)),
                "page {i}: nothing in column {col}"
            );
        }
        // Nothing in the gaps.
        assert!(runs.iter().all(|(p, _)| (0..3).any(|c| in_third(p.x, c))));
        // The page's rule, in the middle of each gap.
        assert_eq!(page_rules(page).len(), 2, "page {i}");
    }
    // The last page is balanced: its columns end within a few lines of
    // each other, well above the body's foot.
    let last = page_runs(pages.pages.last().unwrap());
    let foot = |col: usize| {
        last.iter()
            .filter(|(p, _)| in_third(p.x, col))
            .map(|(p, _)| p.y)
            .reduce(Abs::max)
            .unwrap()
    };
    let (a, c) = (foot(0), foot(2));
    assert!((a - c).to_pt().abs() < 40.0, "{a:?} {c:?}");
    assert!(
        warnings(&diagnostics(&world)).is_empty(),
        "{:?}",
        warnings(&diagnostics(&world))
    );
    // Every term once.
    let all: String = pages.pages.iter().map(page_text).collect();
    for e in 0..126 {
        assert_eq!(all.matches(&format!("Entry {e}.")).count(), 1, "{e}");
    }
}

#[test]
fn incremental_layout_of_a_body_in_columns_matches_a_fresh_build() {
    let source = glossary(120);
    let mut world = world_with(&source, PAGE_SHEET);
    let mut text = source.clone();
    for (from, to) in [
        ("Entry 5.:", "Entry five, with a longer name.:"),
        ("Entry 100.:", "E100.:"),
        ("= Glossary", "= Glossary of terms"),
    ] {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), to)
            .unwrap();
        text.replace_range(start..start + from.len(), to);
        let fresh = world_with(&text, PAGE_SHEET);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
        assert_eq!(pdf(&world), pdf(&fresh), "after {from:?}");
    }
    // And a stylesheet edit: two columns.
    let two = PAGE_SHEET.replace("columns: 3;", "columns: 2;");
    world.set_source("main.fsty", &two).unwrap();
    let fresh = world_with(&text, &two);
    assert_eq!(pages(&world).hashes, pages(&fresh).hashes);
}

/// A named master changes the column count where it starts (#1128): the
/// notes in two columns, then the glossary's pages in three.
#[test]
fn a_named_master_changes_the_column_count_where_it_starts() {
    let mut main = ELEMENT.to_string();
    for p in 0..8 {
        main.push_str(&format!("Note {p}: {}\n\n", prose(p, 50)));
    }
    main.push_str("#set(class: \"glossary\")[\n");
    main.push_str(&glossary(60));
    main.push_str("]\n");
    let sheet = format!(
        "{}page {{ columns: 2; }}\npage.glossary {{ columns: 3; }}\n\
         .glossary {{ break-before: page(glossary); }}\n",
        PAGE_SHEET.replace(" columns: 3;", "")
    );
    let world = world_with(&main, &sheet);
    let pages = pages(&world);
    let index = |needle: &str| {
        pages
            .pages
            .iter()
            .position(|p| page_text(p).contains(needle))
            .unwrap()
    };
    let (notes, terms) = (index("Note 0:"), index("Entry 0."));
    assert!(terms > notes);
    // Two columns on the notes' first page: the second column starts
    // halfway across.
    let half = Abs::mm(15.0) + (Abs::mm(118.0) + Abs::mm(4.0)) / 2.0;
    assert!(
        page_runs(&pages.pages[notes])
            .iter()
            .any(|(p, _)| (p.x - half).to_pt().abs() < 0.5)
    );
    // Three on the glossary's first page.
    let runs = page_runs(&pages.pages[terms]);
    for col in 0..3 {
        assert!(runs.iter().any(|(p, _)| in_third(p.x, col)), "column {col}");
    }
    assert!(
        warnings(&diagnostics(&world)).is_empty(),
        "{:?}",
        warnings(&diagnostics(&world))
    );
}

const FLOAT_SHEET: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                           margin-inner: 15mm; margin-outer: 50mm; \
                           margin-column: outer, width 30mm, gap 5mm; }\n\
                           doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                           .two { columns: 2; column-gap: 12pt; }\n\
                           figure { placement: auto; }\n\
                           figure.box { min-height: 30mm; border: 0.5pt; }\n\
                           figure.top { placement: top; }\n\
                           figure.page-area { float-area: page; }\n\
                           sidenote { note-max-raise: 0pt; }\n\
                           .wide { extend: outer; }\n";

/// Two-column notes of six short paragraphs with a figure of `class`
/// anchored before the fifth, a footnote and a sidenote (#1127).
fn floated(class: &str, set: &str) -> String {
    let mut out = format!(
        "{ELEMENT}Before the set. {}\n\n#set(class: \"{set}\")[\n",
        prose(0, 30)
    );
    for p in 0..6 {
        if p == 4 {
            out.push_str(&format!(
                "#figure(class: \"{class}\")[][Caption of the figure]\n\n"
            ));
        }
        let mark = match p {
            1 => "#footnote[A footnote of the set.]",
            3 => "#sidenote[A remark in the margin.]",
            _ => "",
        };
        out.push_str(&format!("Paragraph {p}{mark}: {}\n\n", prose(p + 1, 25)));
    }
    out.push_str("]\n\nAfter the set.\n");
    out
}

/// A body 83mm wide on the first, right-hand page: the middle of the body,
/// and where the margin column starts.
fn middle() -> Abs {
    Abs::mm(15.0) + Abs::mm(83.0) / 2.0
}

/// A figure anchored in a set's column floats to the top of that column,
/// at the column's width, through the set's float areas (D-1121-1, #1127),
/// and the balanced set counts it toward its column's height.
#[test]
fn a_column_figure_floats_to_the_top_of_its_column() {
    let world = world_with(&floated("box top", "two"), FLOAT_SHEET);
    let pages = pages(&world);
    let (page, caption) = find(&pages, "Caption of the figure");
    let (set_page, _) = find(&pages, "Paragraph 0");
    let (_, before) = find(&pages, "Before the set.");
    assert_eq!(page, set_page);
    assert!(caption.y > before.y, "{caption:?} {before:?}");
    // The caption is narrower than a column: it ends before the middle or
    // starts after it.
    let ends = line_ends(&pages.pages[page]);
    let line = ends
        .iter()
        .find(|(_, _, t)| t.contains("Caption of the figure"))
        .unwrap();
    assert!(
        line.1 <= middle() || line.0.x >= middle() - Abs::pt(6.0),
        "{line:?}"
    );
    // Above every line of its column.
    let right = line.0.x >= middle() - Abs::pt(6.0);
    let column: Vec<_> = page_runs(&pages.pages[page])
        .into_iter()
        .filter(|(p, t)| {
            (p.x >= middle() - Abs::pt(6.0)) == right
                && p.y > before.y + Abs::pt(1.0)
                && t.chars().count() > 3
                && !t.contains("Caption")
                && !t.contains("After")
                && p.x < Abs::mm(98.0)
        })
        .map(|(p, _)| p.y)
        .collect();
    assert!(
        column.iter().all(|&y| y > caption.y),
        "{column:?} {caption:?}"
    );
    let all: String = pages.pages.iter().map(page_text).collect();
    for p in 0..6 {
        assert_eq!(all.matches(&format!("Paragraph {p}")).count(), 1, "{p}");
    }
    assert!(
        warnings(&diagnostics(&world)).is_empty(),
        "{:?}",
        warnings(&diagnostics(&world))
    );
}

/// A figure with `float-area: page` runs across the body at the top of the
/// page its anchor is on, above the set's text there, and the set is laid
/// out in the room below it (D-1121-1, #1127).
#[test]
fn a_page_area_figure_runs_across_the_body_above_the_set() {
    let world = world_with(&floated("box top page-area", "two"), FLOAT_SHEET);
    let pages = pages(&world);
    let (page, caption) = find(&pages, "Caption of the figure");
    // Above everything else on its page, the set's text included.
    let runs = page_runs(&pages.pages[page]);
    assert!(
        runs.iter()
            .filter(|(p, t)| !t.contains("Caption") && p.x < Abs::mm(98.0))
            .all(|(p, _)| p.y > caption.y),
        "{caption:?}"
    );
    // Across the body: the caption is centred on the body, not a column.
    let ends = line_ends(&pages.pages[page]);
    let line = ends
        .iter()
        .find(|(_, _, t)| t.contains("Caption of the figure"))
        .unwrap();
    assert!(line.0.x < middle() && line.1 > middle(), "{line:?}");
    let all: String = pages.pages.iter().map(page_text).collect();
    for p in 0..6 {
        assert_eq!(all.matches(&format!("Paragraph {p}")).count(), 1, "{p}");
    }
}

/// A float takes no `column-span`: a figure that spans a set's columns is
/// written with `float-area: page`, at the top or foot of the page, never
/// in the middle of the set, and `column-span: all` on one is warned of
/// with that hint (D-1127-1 = C).
#[test]
fn a_figure_with_column_span_is_warned_toward_float_area_page() {
    let sheet = format!("{FLOAT_SHEET}figure.span {{ column-span: all; }}\n");
    let world = world_with(&floated("box span", "two"), &sheet);
    let all = diagnostics(&world);
    let found: Vec<&Diagnostic> = all
        .iter()
        .filter(|d| {
            d.message
                .starts_with("`column-span` does nothing on a float")
        })
        .collect();
    assert_eq!(found.len(), 1, "{all:?}");
    assert!(
        found[0]
            .hints
            .iter()
            .any(|h| h.contains("`placement: auto` and `float-area: page`")),
        "{:?}",
        found[0]
    );
    // It lays out as the same figure without the property: in its column.
    let plain = world_with(&floated("box", "two"), FLOAT_SHEET);
    assert_eq!(pages(&world).hashes, pages(&plain).hashes);
    // Written with `float-area: page`, it spans the body and nothing is
    // warned of.
    let page = world_with(&floated("box page-area", "two"), FLOAT_SHEET);
    assert!(
        diagnostics(&page)
            .iter()
            .all(|d| !d.message.contains("does nothing on a float")),
        "{:?}",
        diagnostics(&page)
    );
    // A block that is not a float spans as before, without a warning.
    let block = world_with(
        &document(6, "two"),
        &format!("{sheet}heading {{ column-span: all; }}\n"),
    );
    assert!(
        diagnostics(&block)
            .iter()
            .all(|d| !d.message.contains("does nothing on a float")),
        "{:?}",
        diagnostics(&block)
    );
}

/// A set's footnote goes to the page's foot, or under its column with
/// `footnote-columns: per-column`, and a sidenote anchored in a column
/// stands in the margin column level with its anchor line (§7.6, #1127).
#[test]
fn a_sets_footnote_and_sidenote_go_where_section_13_2_says() {
    for per_column in [false, true] {
        let sheet = if per_column {
            format!("{FLOAT_SHEET}.two {{ footnote-columns: per-column; }}\n")
        } else {
            FLOAT_SHEET.to_string()
        };
        let world = world_with(&floated("box", "two"), &sheet);
        let pages = pages(&world);
        let (page, note) = find(&pages, "A footnote of the set.");
        let runs = page_runs(&pages.pages[page]);
        let after = runs.iter().find(|(_, t)| t.contains("After the set."));
        if per_column {
            // Under its column, inside the set: above the text after it.
            if let Some((after, _)) = after {
                assert!(note.y < after.y, "{note:?} {after:?}");
            }
            assert!(note.x < middle(), "{note:?}");
        } else {
            // At the page's foot, below everything else in the body.
            let lowest = runs
                .iter()
                .filter(|(p, t)| !t.contains("A footnote") && p.x < Abs::mm(98.0))
                .map(|(p, _)| p.y)
                .reduce(Abs::max)
                .unwrap();
            assert!(note.y >= lowest, "{note:?} {lowest:?}");
        }
        let (page, remark) = find(&pages, "A remark");
        let (anchor_page, anchor) = find(&pages, "Paragraph 3");
        assert_eq!(page, anchor_page);
        assert!(remark.x > Abs::mm(98.0), "{remark:?}");
        assert!(
            (remark.y - anchor.y).to_pt().abs() < 0.01,
            "{remark:?} {anchor:?}"
        );
        assert!(
            warnings(&diagnostics(&world)).is_empty(),
            "{:?}",
            warnings(&diagnostics(&world))
        );
    }
}

/// A set takes the extent of its element: with `extend: outer` its columns
/// run across the body and the margin column, its paragraphs are broken at
/// the wider columns, and margin notes keep out of it (§7.1, §7.6, #1127).
#[test]
fn an_extended_set_spans_the_margin_column() {
    let world = world_with(&floated("box", "two wide"), FLOAT_SHEET);
    let pages = pages(&world);
    let page = &pages.pages[0];
    // The second column starts halfway across the body and the margin
    // column together: past the middle of the body alone.
    let wide_middle = Abs::mm(15.0) + (Abs::mm(83.0) + Abs::mm(35.0)) / 2.0;
    let runs = page_runs(page);
    assert!(
        runs.iter()
            .any(|(p, t)| t.starts_with("Paragraph") && (p.x - wide_middle).to_pt().abs() < 8.0),
        "{:?}",
        runs.iter()
            .map(|(p, t)| (p.x.to_pt(), t.chars().take(10).collect::<String>()))
            .collect::<Vec<_>>()
    );
    // The sidenote anchored in it is not set beside it: it moves below
    // the set, with a `note-displaced` detail (§7.6).
    let (_, remark) = find(&pages, "A remark");
    assert!(remark.x > Abs::mm(98.0), "{remark:?}");
    assert!(
        diagnostics(&world)
            .iter()
            .any(|d| d.code.as_deref() == Some("note-displaced")),
        "{:?}",
        warnings(&diagnostics(&world))
    );
}

#[test]
fn incremental_layout_of_a_set_with_floats_and_notes_matches_a_fresh_build() {
    for class in ["box top", "box top page-area"] {
        let source = floated(class, "two");
        let mut world = world_with(&source, FLOAT_SHEET);
        let mut text = source.clone();
        for (from, to) in [
            ("Paragraph 2:", "Paragraph two, longer than it was:"),
            ("Caption of the figure", "Caption of the figure, edited"),
            ("A remark in the margin.", "A remark."),
        ] {
            let start = text.find(from).unwrap();
            world
                .edit_source("main.fol", start..start + from.len(), to)
                .unwrap();
            text.replace_range(start..start + from.len(), to);
            let fresh = world_with(&text, FLOAT_SHEET);
            assert_eq!(
                pages(&world).hashes,
                pages(&fresh).hashes,
                "{class}: after {from:?}"
            );
            assert_eq!(pdf(&world), pdf(&fresh), "{class}: after {from:?}");
        }
    }
}

/// SPEC §13.2's rule as written: `section.two-col` sets in columns the
/// section a `#section(class: "two-col")[..]` call makes, the section of
/// the heading it starts with, up to its closing bracket (D-1176-1 = B,
/// D-1176-2 = A).
#[test]
fn the_spec_section_rule_sets_a_written_section_in_columns() {
    let mut main = format!(
        "Before. {}\n\n#section(class: \"two-col\")[\n= Notes\n\n",
        prose(0, 30)
    );
    for p in 0..6 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 50)));
    }
    main.push_str("]\n\nAfter the section. ");
    main.push_str(&prose(9, 30));
    let sheet = format!("{SHEET}section.two-col {{ columns: 2; column-gap: 6mm; }}\n");
    let world = world_with(&main, &sheet);
    assert!(diagnostics(&world).is_empty(), "{:?}", diagnostics(&world));
    let pages = pages(&world);
    let page = &pages.pages[0];
    // The heading spans nothing: it is in the first column, as is the
    // first paragraph; a later paragraph stands in the second column.
    let first = x_of(page, "Paragraph 0").unwrap();
    let later: Vec<Abs> = (1..6)
        .filter_map(|p| x_of(page, &format!("Paragraph {p}")))
        .collect();
    assert!(later.iter().any(|x| *x > middle()), "{first:?} {later:?}");
    assert!(first < middle(), "{first:?}");
    // After the closing bracket, the text runs across the body again.
    let all: String = pages.pages.iter().map(page_text).collect();
    assert!(all.contains("After the section."));
}

/// A sheet whose sets of class `short` are balanced in two columns of six
/// lines at least, with `extra` rules.
fn short_sheet(extra: &str) -> String {
    format!(
        "{SHEET}doc {{ font-size: 10pt; leading: 1pt; }}\n\
         .bal {{ columns: 2; column-gap: 12pt; }}\n\
         .short {{ column-min-lines: 6; }}\n\
         .next {{ break-before: column; }}\n\
         .across {{ column-span: all; }}\n{extra}"
    )
}

/// The baselines of the lines of each column of the set on `page`, whose
/// paragraphs hold only the words `prose` writes: those left of the body's
/// middle and those right of it.
fn column_lines(page: &Page) -> [Vec<f64>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    let half = (Abs::mm(15.0) + Abs::mm(59.0)).to_pt();
    let runs = page_runs(page);
    let top = runs.iter().find(|(_, t)| t.contains("Before")).unwrap().0.y;
    let foot = runs.iter().find(|(_, t)| t.contains("After")).unwrap().0.y;
    for (at, _) in runs.iter().filter(|(p, _)| p.y > top && p.y < foot) {
        let column = &mut out[usize::from(at.x.to_pt() > half)];
        if !column.iter().any(|y: &f64| (y - at.y.to_pt()).abs() < 1e-3) {
            // To a thousandth of a point: sums of the same lengths in
            // another order differ below that.
            column.push((at.y.to_pt() * 1000.0).round() / 1000.0);
        }
    }
    out.iter_mut().for_each(|c| c.sort_by(f64::total_cmp));
    out
}

/// A set of class `class` that holds `body`, between two short paragraphs.
fn set_of(class: &str, body: &str) -> String {
    format!("{ELEMENT}Before it.\n\n#set(class: \"{class}\")[\n{body}\n]\n\nAfter it.\n")
}

/// `column-min-lines: 6` sets a set as one column exactly where its
/// balanced columns are shorter than six lines, on a grid and off it (SPEC
/// §13.2, D-1344-1).
#[test]
fn a_set_whose_columns_would_be_short_is_one_column() {
    for grid in ["", "page { baseline-grid: 15pt; }\n"] {
        let sheet = short_sheet(grid);
        let (mut one, mut two) = (0, 0);
        for words in (10..130).step_by(6) {
            let body = format!("{}\n\n{}", prose(words, words), prose(3, 12));
            let lay = |class: &str| {
                let world = world_with(&set_of(class, &body), &sheet);
                assert!(warnings(&diagnostics(&world)).is_empty());
                column_lines(&pages(&world).pages[0])
            };
            let balanced = lay("bal");
            let tallest = balanced[0].len().max(balanced[1].len());
            let set = lay("bal short");
            let whole = world_with(&set_of("plain", &body), &sheet);
            if tallest < 6 {
                // As a set of no columns.
                assert_eq!(set, column_lines(&pages(&whole).pages[0]), "{words} words");
                one += 1;
            } else {
                assert_eq!(set, balanced, "{words} words");
                two += 1;
            }
        }
        assert!(one > 3 && two > 3, "{one} in one column, {two} in two");
    }
}

/// What a short set decides by, and where it ends, in the cases that a
/// column's height alone does not tell (SPEC §13.2, D-1344-1).
#[test]
fn a_short_set_counts_the_lines_of_its_text() {
    let lay = |rules: &str, body: &str| {
        let world = world_with(&set_of("bal", body), &short_sheet(rules));
        pages(&world)
    };
    let columns = |rules: &str, body: &str| {
        let [_, right] = column_lines(&lay(rules, body).pages[0]);
        if right.is_empty() { 1 } else { 2 }
    };
    // Paragraphs of a leading other than the set's: their lines count.
    let text = "wave ".repeat(120);
    let start = |rules: &str| {
        let page = &lay(rules, &text).pages[0];
        let [left, right] = column_lines(page);
        assert!(!right.is_empty());
        left.len().max(right.len())
    };
    for leading in ["1pt", "14pt"] {
        let loose = format!("paragraph {{ leading: {leading}; hyphens: none; }}\n");
        let lines = start(&loose);
        let at = |n: usize| {
            let rules = format!("{loose}.bal {{ column-min-lines: {n}; }}\n");
            lay(&rules, &text).hashes == lay(&loose, &text).hashes
        };
        assert!(at(lines), "{leading}: {lines} lines are enough");
        assert!(!at(lines + 1), "{leading}: {lines} lines are too few");
    }
    // One column taller than a page.
    let items: String = (0..60).map(|i| format!("Item{i}.\n\n")).collect();
    let tight = "paragraph { space-before: 0pt; space-after: 0pt; }\n";
    assert_eq!(columns(tight, &items), 2);
    let short = format!("{tight}.bal {{ column-min-lines: 40; }}\n");
    let laid = lay(&short, &items);
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let mut runs = laid.pages.iter().flat_map(page_runs);
    assert!(laid.pages.len() > 1 && runs.all(|(at, _)| at.x < half));
    // Notes under their columns are no lines of them.
    let noted = format!("{} Noted.#footnote[A note.]", prose(3, 60));
    let per = "footnote-columns: per-column;";
    let plain = format!(".bal {{ {per} }}\n");
    let page = &lay(&plain, &noted).pages[0];
    let text = "Noted.";
    assert!(x_of(page, text).is_some());
    let lines = {
        let bare = lay("", &noted.replace("#footnote[A note.]", ""));
        let [left, right] = column_lines(&bare.pages[0]);
        left.len().max(right.len())
    };
    let short = format!(".bal {{ {per} column-min-lines: {}; }}\n", lines + 1);
    let laid = lay(&short, &noted);
    assert_eq!(laid.pages.len(), 1);
    let right = page_runs(&laid.pages[0]);
    let start = |t: &str| right.iter().find(|(_, r)| r.contains(t)).unwrap().0;
    assert!(start("A note").x < half, "the note is under the one column");
    // And the set ends below its note, not at the page's foot.
    let gap = start("After").y - start("A note").y;
    assert!(gap > Abs::zero() && gap < Abs::pt(60.0), "{gap:?}");
}

/// A short set with a figure at its foot is as tall as what it holds, and
/// the text after it follows (SPEC §13.2, D-1344-1).
#[test]
fn a_short_set_ends_below_its_figure() {
    let body = "One.\n\n#figure(class: \"box\")[][Its caption]\n\nTwo.";
    let sheet = short_sheet(
        "figure { placement: bottom; }\nfigure.box { min-height: 30mm; }\n\
         .bal { column-min-lines: 30; }\n",
    );
    let laid = pages(&world_with(&set_of("bal", body), &sheet));
    assert_eq!(laid.pages.len(), 1);
    let runs = page_runs(&laid.pages[0]);
    let at = |t: &str| runs.iter().find(|(_, r)| r.contains(t)).unwrap().0;
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    assert!(at("Two").x < half && at("Two").y > at("One").y);
    assert!(at("caption").y > at("Two").y, "the figure is at the foot");
    // The box stands as far below its caption as it is tall, 85pt.
    let gap = at("After").y - at("caption").y;
    assert!(gap > Abs::zero() && gap < Abs::pt(100.0), "{gap:?}");
}

/// A short set with a note under its column, filled in order or in a table
/// cell, keeps the note with its text (SPEC §13.2, D-1344-1).
#[test]
fn a_short_set_with_notes_ends_below_them() {
    let noted = format!("{} Noted.#footnote[A note.]", prose(3, 30));
    let rules = "footnote-columns: per-column; column-min-lines: 8;";
    let set = set_of("bal", &noted);
    let cell = format!(
        "{ELEMENT}Before it.\n\n#grid[\n#cell[#set(class: \"bal\")[{noted}]]\n]\n\nAfter it.\n"
    );
    for (main, fill) in [(&set, "auto"), (&set, "balance"), (&cell, "balance")] {
        let sheet = short_sheet(&format!(".bal {{ {rules} column-fill: {fill}; }}\n"));
        let world = world_with(main, &sheet);
        let reported = warnings(&diagnostics(&world));
        assert!(reported.is_empty(), "{reported:?}");
        let laid = pages(&world);
        assert_eq!(laid.pages.len(), 1, "{fill}");
        let runs = page_runs(&laid.pages[0]);
        let at = |t: &str| runs.iter().find(|(_, r)| r.contains(t)).unwrap().0;
        assert!(at("A note").y > at("Noted").y, "{fill}");
        let gap = at("After").y - at("A note").y;
        assert!(gap > Abs::zero() && gap < Abs::pt(60.0), "{fill}: {gap:?}");
    }
}

/// Notes under its columns count as no lines of a set in a table cell, and
/// a set around one with such notes leaves none of them out.
#[test]
fn notes_in_nested_layouts_count_for_what_they_are() {
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let per = "footnote-columns: per-column;";
    let noted = format!("{} Noted.#footnote[{}]", prose(3, 40), prose(5, 30));
    let cell = format!(
        "{ELEMENT}Before it.\n\n#grid[\n#cell[#set(class: \"bal\")[{noted}]]\n]\n\nAfter it.\n"
    );
    let lay = |main: &str, rules: &str| {
        let world = world_with(main, &short_sheet(rules));
        let reported = warnings(&diagnostics(&world));
        assert!(reported.is_empty(), "{reported:?}");
        page_runs(&pages(&world).pages[0])
    };
    let plain = lay(&cell, &format!(".bal {{ {per} }}\n"));
    // The lines of its text: all of its first column, and those above the
    // note in the second.
    let note = plain.iter().find(|(_, t)| t.starts_with("1\u{a0}"));
    let note = note.unwrap().0;
    assert!(note.x > half, "{plain:?}");
    let mut lines: Vec<(bool, i64)> = (plain.iter())
        .filter(|(_, t)| !t.contains(" it.") && t != "1")
        .filter(|(at, _)| at.x < half || at.y < note.y)
        .map(|(at, _)| (at.x < half, at.y.to_pt().round() as i64))
        .collect();
    lines.sort_unstable();
    lines.dedup();
    let words = |runs: &[(Point, String)]| {
        let text: String = runs.iter().map(|(_, t)| t.replace('-', "")).collect();
        text.matches("energy").count()
    };
    let rules = format!(".bal {{ {per} column-min-lines: {}; }}\n", lines.len() + 1);
    let runs = lay(&cell, &rules);
    // In one column, no line starts past the middle.
    let right = runs.iter().filter(|(at, t)| at.x > half && t.len() > 12);
    assert_eq!(right.count(), 0, "{} lines: {runs:?}", lines.len());
    // Neither leaves any of the note out.
    assert_eq!(words(&plain), words(&runs));
    // A set in a set, with a note of several lines.
    let inner = format!(
        "{}\n\n#set(class: \"in\")[{} Noted.#footnote[{} Its end.]]\n\n{}",
        prose(1, 30),
        prose(2, 20),
        prose(5, 40),
        prose(4, 20)
    );
    let runs = lay(
        &set_of("bal", &inner),
        &format!(".in {{ columns: 1; {per} }}\n"),
    );
    assert!(runs.iter().any(|(_, t)| t.contains("end.")), "{runs:?}");
}

/// A set in a table cell takes room for its notes, and no more; and one
/// whose note is longer than its page is balanced where it ends, not filled
/// in order.
#[test]
fn a_set_gives_its_notes_the_room_they_take() {
    let per = "footnote-columns: per-column;";
    let noted = format!("{} Noted.#footnote[A note.]", prose(3, 60));
    let cell = format!(
        "{ELEMENT}Before it.\n\n#grid[\n#cell[#set(class: \"bal\")[{noted}]]\n]\n\nAfter it.\n"
    );
    for rules in ["columns: 1;", "column-fill: auto;"] {
        let sheet = short_sheet(&format!(".bal {{ {per} {rules} }}\n"));
        let laid = pages(&world_with(&cell, &sheet));
        let runs = page_runs(&laid.pages[0]);
        let at = |t: &str| runs.iter().find(|(_, r)| r.contains(t)).unwrap().0.y;
        let gap = at("A note") - at("Noted");
        assert!(gap > Abs::zero() && gap < Abs::pt(45.0), "{rules} {gap:?}");
    }
    let long = format!("{}.#footnote[{}]", prose(3, 60), prose(5, 900));
    let sheet = short_sheet(&format!(".bal {{ {per} }}\n"));
    let laid = pages(&world_with(&set_of("bal", &long), &sheet));
    let runs = page_runs(laid.pages.last().unwrap());
    // Not filled in order down to the page's foot, 552pt below its top.
    let after = runs.iter().find(|(_, t)| t.contains("After")).unwrap().0.y;
    assert!(after < Abs::pt(400.0), "{after:?}");
}

/// A set in a table cell uses its columns where the note of its text's
/// last line finds no room below that line: the line moves on to the next
/// column with its note, on a baseline grid too (SPEC §13.2, D-2003-1).
#[test]
fn a_set_laid_out_alone_moves_a_line_on_with_its_note() {
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    for (words, long) in [(20, 60), (26, 30), (26, 60), (32, 60), (38, 60)] {
        let (text, noted) = (prose(3, words), prose(5, long));
        let set = format!("#set(class: \"bal\")[{text} Noted.#footnote[{noted} Its end.]]");
        let main = format!("{ELEMENT}Before it.\n\n#grid[\n#cell[{set}]\n]\n\nAfter it.\n");
        for grid in ["", "page { baseline-grid: 12pt; }\n"] {
            let laid = pages(&world_with(&main, &short_sheet(grid)));
            let runs = page_runs(&laid.pages[0]);
            let case = format!("{words} words, a note of {long}, {grid:?}: {runs:?}");
            assert!(runs.iter().any(|(at, _)| at.x > half), "{case}");
            assert!(runs.iter().any(|(_, t)| t.contains("end.")), "{case}");
        }
    }

    // But not where a heading would be left alone.
    let noted = prose(5, 60);
    let set = format!("#set(class: \"bal\")[= Mass\n\nNoted.#footnote[{noted}]]");
    let grid = format!("#grid(column-tracks: (1fr,))[\n#cell[{set}]\n]");
    let main = format!("{ELEMENT}Before it.\n\n{grid}\n\nAfter it.\n");
    let page = &pages(&world_with(&main, &short_sheet(""))).pages[0];
    assert!(x_of(page, "Mass").unwrap() < half);
    assert!(x_of(page, "Noted.").unwrap() < half);

    // Nor is a set's `column-min-lines` lost to a note taller than a few
    // lines.
    let (text, noted) = (prose(3, 24), prose(5, 60));
    let set = format!("#set(class: \"bal\")[{text} Noted.#footnote[{noted}]]");
    let grid = format!("#grid(column-tracks: (1fr,))[\n#cell[{set}]\n]");
    let main = format!("{ELEMENT}Before it.\n\n{grid}\n\nAfter it.\n");
    let sheet = short_sheet(".bal { column-min-lines: 6; }\n");
    let laid = pages(&world_with(&main, &sheet));
    let runs = page_runs(&laid.pages[0]);
    let widest = runs.iter().filter(|(_, t)| t.starts_with("a is particle"));
    assert!(widest.clone().any(|(_, t)| t.len() > 45), "{runs:?}");
}

/// A set in the page's body with its notes under its columns uses its
/// columns where its text's last line anchors a note, on a baseline grid
/// too; where the page has no room for both, the line goes on to the next
/// page with its note (SPEC §13.2, D-2012-1).
#[test]
fn a_set_in_the_body_moves_a_line_on_with_its_note() {
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let per = ".bal { footnote-columns: per-column; }\n";
    let grid = "page { baseline-grid: 12pt; }\n";
    let lay = |before: usize, words: usize, long: usize, sheet: &str| {
        let (text, noted) = (prose(3, words), prose(5, long));
        let set = set_of("bal", &format!("{text} Noted.#footnote[{noted} Its end.]"));
        let main = set.replace("Before it.", &format!("{} Before it.", prose(7, before)));
        let world = world_with(&main, sheet);
        let reported = warnings(&diagnostics(&world));
        assert!(reported.is_empty(), "{before} {words} {long}: {reported:?}");
        pages(&world)
            .pages
            .iter()
            .map(page_runs)
            .collect::<Vec<_>>()
    };
    for sheet in [short_sheet(per), short_sheet(&format!("{per}{grid}"))] {
        for (words, long) in [(20, 12), (20, 60), (26, 30), (38, 60), (80, 60)] {
            let laid = lay(0, words, long, &sheet);
            let case = format!("{words} words, a note of {long}: {laid:?}");
            assert_eq!(laid.len(), 1, "{case}");
            let noted = laid[0].iter().find(|(_, t)| t.contains("Noted."));
            assert!(noted.unwrap().0.x > half, "{case}");
            assert!(laid[0].iter().any(|(_, t)| t.contains("end.")), "{case}");
        }
    }
    // At a page's foot.
    let laid = lay(440, 68, 30, &short_sheet(&format!("{per}{grid}")));
    let page = |needle: &str| {
        let holds = |runs: &Vec<(Point, String)>| runs.iter().any(|(_, t)| t.contains(needle));
        laid.iter().position(holds).unwrap()
    };
    assert!(page("Before it.") < page("Noted."), "{laid:?}");
    assert_eq!(page("Noted."), page("end."), "{laid:?}");
}

/// The same holds for a set in the columns of another, in the body and in
/// a table cell (SPEC §13.2, D-2012-1).
#[test]
fn a_set_in_a_set_moves_a_line_on_with_its_note() {
    let (text, noted) = (prose(3, 26), prose(5, 12));
    let inner = format!("#set(class: \"in\")[{text} Noted.#footnote[{noted} Its end.]]");
    let body = set_of("bal", &inner);
    let set = format!("#grid(column-tracks: (1fr,))[\n#cell[#set(class: \"bal\")[{inner}]]\n]");
    let cell = format!("{ELEMENT}Before it.\n\n{set}\n\nAfter it.\n");
    let rules = ".in { columns: 2; footnote-columns: per-column; }\n.bal { columns: 1; }\n";
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    for main in [body, cell] {
        let world = world_with(&main, &short_sheet(rules));
        let reported = warnings(&diagnostics(&world));
        assert!(reported.is_empty(), "{reported:?}");
        let runs = page_runs(&pages(&world).pages[0]);
        let noted = runs.iter().find(|(_, t)| t.contains("Noted."));
        assert!(noted.unwrap().0.x > half, "{runs:?}");
        assert!(runs.iter().any(|(_, t)| t.contains("end.")), "{runs:?}");
    }
}

/// `words` words of a note that no other text holds, each its own.
fn note_words(name: &str, words: usize) -> String {
    (0..words)
        .map(|i| format!("{name}{i}x"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether the pages show each of the words of [`note_words`] once, in
/// order, and with no warning; what is wrong else.
fn whole_note(world: &World, name: &str, words: usize) -> Result<Pages, String> {
    let reported = warnings(&diagnostics(world));
    if !reported.is_empty() {
        return Err(format!("{reported:?}"));
    }
    let laid = pages(world);
    let text = (laid.pages.iter().map(page_text))
        .collect::<Vec<_>>()
        .join(" ");
    let shown: Vec<&str> = (text.split_whitespace())
        .filter(|w| {
            let rest = w.strip_prefix(name).and_then(|w| w.strip_suffix('x'));
            rest.is_some_and(|n| n.parse::<usize>().is_ok())
        })
        .collect();
    let all = note_words(name, words);
    if shown != all.split(' ').collect::<Vec<_>>() {
        return Err(format!(
            "{} of {words} words of {name}: {shown:?}",
            shown.len()
        ));
    }
    Ok(laid)
}

/// What of a note finds no room under its column goes on under the next
/// one, and from the last column of a page under the first of the next: no
/// word of it is left out (SPEC §13.2, D-2017-1).
#[test]
fn a_long_note_goes_on_under_the_next_column() {
    let per = ".bal, .in { footnote-columns: per-column; }\n";
    let grid = "page { baseline-grid: 12pt; }\n";
    let set = |before: usize, body: &str| {
        let before = format!("{} Before it.", prose(7, before));
        set_of("bal", body).replace("Before it.", &before)
    };
    let noted = |words: usize, long: usize| {
        let note = note_words("n", long);
        format!("{} Noted.#footnote[{note}]", prose(3, words))
    };
    let across = |body: &str| format!("#set(class: \"across\")[Spanner {body}]");
    let on_grid = |rules: &str| short_sheet(&format!("{per}{grid}{rules}"));
    let plain = |rules: &str| short_sheet(&format!("{per}{rules}"));
    let in_set = format!(
        "Some words.\n\n#set(class: \"in\")[{}]\n\nMore words {}.",
        noted(20, 250),
        prose(4, 30)
    );
    let cases = [
        // The samples of #2017: near a page's end, on a baseline grid.
        (set(440, &noted(20, 60)), 60, on_grid("")),
        (set(440, &noted(50, 60)), 60, on_grid("")),
        (set(470, &noted(20, 60)), 60, on_grid("")),
        // In the middle of a set.
        (
            set(300, &format!("{} {}", noted(50, 250), prose(4, 150))),
            250,
            on_grid("footnote { font-size: 8pt; }\n"),
        ),
        // Longer than a page.
        (set(0, &noted(50, 900)), 900, plain("")),
        (
            set(300, &noted(50, 900)),
            900,
            on_grid(".bal { column-fill: auto; columns: 3; }\n"),
        ),
        // Above a block that spans the columns, and in one.
        (
            set(
                300,
                &format!(
                    "{}\n\n{}\n\n{}",
                    noted(50, 250),
                    across("ends."),
                    prose(8, 40)
                ),
            ),
            250,
            on_grid(""),
        ),
        (
            set(
                440,
                &format!(
                    "{}\n\n{}\n\n{}",
                    prose(6, 20),
                    across(&noted(50, 400)),
                    prose(8, 40)
                ),
            ),
            400,
            plain(""),
        ),
        // In a set in a set.
        (set(440, &in_set), 250, plain(".in { columns: 2; }\n")),
    ];
    for (i, (main, words, sheet)) in cases.iter().enumerate() {
        let world = world_with(main, sheet);
        let laid = whole_note(&world, "n", *words).unwrap_or_else(|e| panic!("case {i}: {e}"));
        let text: String = laid.pages.iter().map(page_text).collect();
        assert!(text.contains("(cont.)"), "case {i}: {text}");
        assert!(text.contains("After it."), "case {i}: {text}");
    }
}

/// Two long notes of a set go on in the order of their marks (D-2017-1).
#[test]
fn two_long_notes_of_a_set_go_on_in_order() {
    let body = format!(
        "{} One.#footnote[{}] {} Two.#footnote[{}] {}",
        prose(5, 20),
        note_words("m", 200),
        prose(3, 10),
        note_words("n", 200),
        prose(4, 60)
    );
    let sheet = short_sheet(".bal { footnote-columns: per-column; }\n");
    let world = world_with(&set_of("bal", &body), &sheet);
    whole_note(&world, "m", 200).unwrap();
    let laid = whole_note(&world, "n", 200).unwrap();
    // By page, then column, then height on it.
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let place = |needle: &str| {
        let on = |(i, page): (usize, &Page)| {
            let runs = page_runs(page);
            let (at, _) = runs.iter().find(|(_, t)| t.contains(needle))?;
            Some((i, at.x > half, at.y.to_pt()))
        };
        laid.pages.iter().enumerate().find_map(on).unwrap()
    };
    let (first, second) = (place("m199x"), place("n0x"));
    assert!(first < second, "{first:?} {second:?}");
}

/// A set in a table cell holds its notes whole under their columns, but
/// where that would make it taller than the page they go on from column to
/// column (D-2017-1).
#[test]
fn a_set_in_a_cell_splits_a_note_rather_than_outgrow_the_page() {
    for (long, split) in [(60, false), (250, true)] {
        let note = note_words("n", long);
        let set = format!(
            "#set(class: \"bal\")[{} Noted.#footnote[{note}]]",
            prose(3, 50)
        );
        let main = format!("{ELEMENT}Before it.\n\n#grid[\n#cell[{set}]\n]\n\nAfter it.\n");
        let world = world_with(&main, &short_sheet(""));
        let laid = whole_note(&world, "n", long).unwrap_or_else(|e| panic!("{long}: {e}"));
        let text: String = laid.pages.iter().map(page_text).collect();
        assert_eq!(text.contains("(cont.)"), split, "{long}: {text}");
    }
    // In a column near the page's foot, which holds less than the page, the
    // cell goes on whole in the next column.
    let note = note_words("n", 60);
    let set = format!(
        "#set(class: \"in\")[{} Noted.#footnote[{note}]]",
        prose(3, 20)
    );
    let grid = format!("#grid(column-tracks: (1fr,))[\n#cell[{set}]\n]");
    for before in [300, 400, 440] {
        let body = set_of("bal", &format!("Some words.\n\n{grid}\n\n{}", prose(4, 80)));
        let main = body.replace("Before it.", &format!("{} Before it.", prose(7, before)));
        let rules = ".in { columns: 1; footnote-columns: per-column; }\n";
        let world = world_with(&main, &short_sheet(rules));
        let laid = whole_note(&world, "n", 60).unwrap_or_else(|e| panic!("{before}: {e}"));
        let text: String = laid.pages.iter().map(page_text).collect();
        assert!(!text.contains("(cont.)"), "{before}: {text}");
    }
}

/// Edits around a note that goes on from a set on the next page, and of the
/// note, lay the pages out as a fresh build does.
#[test]
fn incremental_layout_of_a_note_carried_between_columns_matches_a_fresh_build() {
    let sheet =
        short_sheet(".bal { footnote-columns: per-column; }\npage { baseline-grid: 12pt; }\n");
    let body = format!(
        "Start {} Noted.#footnote[Note {} Its end.] {}",
        prose(3, 50),
        prose(5, 500),
        prose(4, 60)
    );
    let mut text =
        set_of("bal", &body).replace("Before it.", &format!("Before it. {}", prose(7, 400)));
    let mut world = world_with(&text, &sheet);
    pages(&world);
    let longer = prose(9, 30);
    let edits = [
        ("Its end.", "Its other end.".to_string()),
        ("[Note ", format!("[Note {longer} ")),
        (
            "Start ",
            "Start one.\n\nAnother.#footnote[Short.] ".to_string(),
        ),
        ("Before it. ", format!("Before it. {longer} ")),
        ("Before it. ", "Before it.\n\n".to_string()),
        ("After it.", "After all of it.".to_string()),
    ];
    for (from, to) in edits {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), &to)
            .unwrap();
        text.replace_range(start..start + from.len(), &to);
        let fresh = world_with(&text, &sheet);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
        assert_eq!(pdf(&world), pdf(&fresh), "after {from:?}");
    }
}

/// Edits of a set in the body with a note under its last line, of the text
/// above it and of the note, lay it out as a fresh build does.
#[test]
fn incremental_layout_of_a_set_with_its_own_notes_matches_a_fresh_build() {
    let sheet =
        short_sheet(".bal { footnote-columns: per-column; }\npage { baseline-grid: 12pt; }\n");
    let body = format!(
        "Start {} Noted.#footnote[Note {}]",
        prose(3, 38),
        prose(5, 30)
    );
    let mut text =
        set_of("bal", &body).replace("Before it.", &format!("Before it. {}", prose(7, 440)));
    let mut world = world_with(&text, &sheet);
    pages(&world);
    let longer = prose(9, 30);
    let edits = [
        ("Start ", format!("Start {longer} ")),
        ("[Note ", format!("[Note {longer} ")),
        ("Before it. ", format!("Before it. {longer} ")),
        ("Noted.#", "Noted. More words.#".to_string()),
        ("Before it. ", "Before it.\n\n".to_string()),
    ];
    for (from, to) in edits {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), &to)
            .unwrap();
        text.replace_range(start..start + from.len(), &to);
        let fresh = world_with(&text, &sheet);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
        assert_eq!(pdf(&world), pdf(&fresh), "after {from:?}");
    }
}

/// A set with its notes under its columns, in another set in a table cell,
/// is as tall as its text and its notes (#2011).
#[test]
fn a_noted_set_in_a_set_in_a_cell_keeps_its_height() {
    let (text, noted) = (prose(3, 30), prose(5, 30));
    let inner = format!("#set(class: \"in\")[{text} Noted.#footnote[{noted} Its end.]]");
    let outer = format!("#set(class: \"bal\")[Some words.\n\n{inner}\n\nMore words.]");
    let grid = format!("#grid(column-tracks: (1fr,))[\n#cell[{outer}]\n]");
    let main = format!("{ELEMENT}Before it.\n\n{grid}\n\nAfter it.\n");
    for (inner, outer) in [(2, 1), (2, 2), (1, 2)] {
        let rules = format!(
            ".in {{ columns: {inner}; footnote-columns: per-column; }}\n\
             .bal {{ columns: {outer}; }}\n"
        );
        let world = world_with(&main, &short_sheet(&rules));
        let reported = warnings(&diagnostics(&world));
        assert!(reported.is_empty(), "{reported:?}");
        let laid = pages(&world);
        assert_eq!(laid.pages.len(), 1);
        let runs = page_runs(&laid.pages[0]);
        assert!(runs.iter().any(|(_, t)| t.contains("end.")), "{runs:?}");
    }
}

/// Levelling columns breaks no paragraph that fits a line, and leaves no
/// word alone (SPEC §13.2, D-1344-2).
#[test]
fn level_columns_strand_no_word() {
    let sheet = short_sheet(
        "page { baseline-grid: 15pt; }\n\
         paragraph { space-before: 0pt; space-after: 0pt; justify: false; }\n",
    );
    let body = "Force.\n\nEnergy and momentum of a wave.\n\nMass.\n\nCharge.\n\nField.";
    let world = world_with(&set_of("bal", body), &sheet);
    let [left, right] = column_lines(&pages(&world).pages[0]);
    assert_eq!((left.len(), right.len()), (3, 2));
}

/// A short set stays one column where a page breaks it, every segment of a
/// set decides with the others, and a set that asks for a column break
/// keeps its columns (SPEC §13.2, D-1344-1).
#[test]
fn a_short_set_is_one_column_as_a_whole() {
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    let sheet = short_sheet("");
    // Broken across two pages: on each, its lines are those of the set in
    // no columns.
    let mut broken = false;
    for lines in 15..40 {
        let above = "Above.\n\n".repeat(lines);
        let lay = |class: &str| {
            let set = format!(
                "#set(class: \"{class}\")[\nStart {} end.\n]\n",
                prose(5, 50)
            );
            pages(&world_with(&format!("{ELEMENT}{above}{set}"), &sheet))
        };
        let short = lay("bal short");
        assert_eq!(short.pages.len(), lay("plain").pages.len());
        if short.pages.len() < 2 || x_of(&short.pages[0], "Start").is_none() {
            continue;
        }
        broken = true;
        for (page, plain) in short.pages.iter().zip(&lay("plain").pages) {
            assert_eq!(page_text(page), page_text(plain));
            let (a, b) = (page_runs(page), page_runs(plain));
            assert!(
                a.iter()
                    .zip(&b)
                    .all(|(a, b)| (a.0.y - b.0.y).to_pt().abs() < 1e-3)
            );
        }
    }
    assert!(broken, "no set broke across the pages");
    // Two segments, both short, and then one of them long.
    for (words, columns) in [(40, false), (200, true)] {
        let body = format!(
            "First {}\n\n#set(class: \"across\")[Across.]\n\nSecond {}",
            prose(1, 40),
            prose(2, words)
        );
        let lay = |class: &str| {
            let laid = pages(&world_with(&set_of(class, &body), &sheet));
            let mut runs = page_runs(&laid.pages[0]);
            // A set ends without the leading below its last line.
            runs.retain(|(_, text)| text != "After it.");
            runs
        };
        // One column has no columns for a block to span.
        let expected = if columns { "bal" } else { "plain" };
        assert_eq!(lay("bal short"), lay(expected), "{words} words");
    }
    // However long a block across the columns is.
    let body = format!(
        "First.\n\nSecond.\n\n#set(class: \"across\")[\n{}]",
        format!("{}\n\n", prose(3, 300)).repeat(30)
    );
    let laid = pages(&world_with(&set_of("bal short", &body), &sheet));
    assert!(laid.pages.len() > 5, "{}", laid.pages.len());
    assert!(x_of(&laid.pages[0], "Second.").unwrap() < half);
    // A column break asks for columns.
    let body = "First.\n\n#set(class: \"next\")[Second.]";
    let world = world_with(&set_of("bal short", body), &sheet);
    let page = &pages(&world).pages[0];
    assert!(x_of(page, "First.").unwrap() < half);
    assert!(x_of(page, "Second.").unwrap() > half);
    // And so does one before a block that spans them, which does not move
    // it to the next page.
    let body = "First.\n\n#set(class: \"across next\")[Across.]\n\nSecond.";
    let lay = |class: &str| pages(&world_with(&set_of(class, body), &sheet));
    assert_eq!(lay("bal short").pages.len(), 1);
    assert_eq!(
        page_runs(&lay("bal short").pages[0]),
        page_runs(&lay("bal").pages[0])
    );
}

/// `words` words in no pattern, the same for each seed: prose whose lines
/// differ, as `prose` repeats its words.
fn varied(seed: usize, words: usize) -> String {
    let mut state = seed as u32 * 7919 + 17;
    let mut word = || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        WORDS[(state >> 16) as usize % WORDS.len()]
    };
    (0..words).map(|_| word()).collect::<Vec<_>>().join(" ")
}

/// On a baseline grid, the balanced columns of a set that would end a line
/// apart end level: by a line of space between two paragraphs, or, where
/// there is no space between them, by a paragraph set a line longer, as
/// often as its lines stretch that far (SPEC §13.2, D-1344-2).
#[test]
fn columns_a_line_apart_on_a_grid_end_level() {
    // Ten sets, each of `paragraphs` paragraphs of `words` words or more:
    // how many end level, how many a line apart, and how many have a gap
    // between two lines of a column.
    let count = |rules: &str, paragraphs: usize, words: usize| {
        let sheet = short_sheet(&format!(
            "page {{ baseline-grid: 15pt; }}\nparagraph {{ space-after: 0pt; {rules} }}\n"
        ));
        let (mut level, mut near, mut gaps) = (0, 0, 0);
        for seed in 0..10 {
            let body: Vec<String> = (0..paragraphs)
                .map(|i| varied(seed * 9 + i, words + (seed * 5 + i * 11) % 30))
                .collect();
            let world = world_with(&set_of("bal", &body.join("\n\n")), &sheet);
            assert!(warnings(&diagnostics(&world)).is_empty());
            let columns = column_lines(&pages(&world).pages[0]);
            let first = columns[0][0];
            let ends = columns.each_ref().map(|c| (c[c.len() - 1] - first) / 15.0);
            for y in columns.iter().flatten() {
                let lines = (y - first) / 15.0;
                assert!((lines - lines.round()).abs() < 1e-3, "off the grid: {y}");
            }
            match (ends[0] - ends[1]).abs().round() as i64 {
                0 => level += 1,
                1 => near += 1,
                _ => {}
            }
            let gap = |c: &Vec<f64>| c.windows(2).any(|w| w[1] - w[0] > 15.5);
            gaps += usize::from(columns.iter().any(gap));
        }
        (level, near, gaps)
    };
    // A space always takes a line: no two columns end a line apart.
    let (level, near, gaps) = count("space-before: 15pt;", 5, 21);
    assert!(level >= 6 && near == 0, "{level} level, {near} near");
    assert_eq!(gaps, 10);
    // Nor where the first column is the shorter one and the last holds many
    // spaces.
    let (level, near, _) = count("space-before: 15pt;", 9, 6);
    assert!(level >= 4 && near == 0, "{level} level, {near} near");
    // Without spaces none is made, and most of the sets have a paragraph that
    // stretches.
    let (level, _, gaps) = count("space-before: 0pt; justify: false;", 2, 60);
    assert!(level >= 6, "{level} level");
    assert_eq!(gaps, 0);
    let (_, _, gaps) = count("space-before: 0pt; justify: true;", 2, 60);
    assert_eq!(gaps, 0);
}

/// Short sets and level columns are laid out after an edit as in a fresh
/// build.
#[test]
fn incremental_layout_of_short_and_level_sets_matches_a_fresh_build() {
    let sheet = short_sheet("page { baseline-grid: 15pt; }\n");
    let mut text = set_of(
        "bal short",
        &format!("Start {}\n\nThen {}", prose(1, 60), prose(2, 40)),
    );
    let mut world = world_with(&text, &sheet);
    pages(&world);
    for (from, to) in [
        (
            "Start",
            "Start with a sentence that is a good deal longer than it was before",
        ),
        (
            "Then",
            "Then with another one of about the same length as the one above it",
        ),
        (
            "Start with a sentence that is a good deal longer than it was before",
            "S",
        ),
        ("Before it.", "Before the set."),
    ] {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), to)
            .unwrap();
        text.replace_range(start..start + from.len(), to);
        let fresh = world_with(&text, &sheet);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
        assert_eq!(pdf(&world), pdf(&fresh), "after {from:?}");
    }
}

/// Where the first line on a page of `sheet` and `main` that starts with
/// `text` stands, from the page's top left corner.
fn line_at(sheet: &str, main: &str, text: &str) -> Point {
    let world = world_with(main, &format!("{SHEET}{sheet}"));
    let pages = pages(&world);
    let runs = pages.pages.iter().flat_map(page_runs);
    (runs.into_iter().find(|(_, t)| t.starts_with(text)))
        .unwrap_or_else(|| panic!("a line that starts with {text:?}"))
        .0
}

/// The spaces after the last paragraph of a column set collapse with those
/// after the set, as they would without columns (#1166).
#[test]
fn the_space_after_a_set_is_as_without_columns() {
    let gap = |sheet: &str, class: &str| {
        let main = format!(
            "{ELEMENT}#set(class: \"{class}\")[\nLeft column.\n\n\
             #set(class: \"cut\")[Right column.]\n]\n\n#set(class: \"after\")[After.]\n"
        );
        (line_at(sheet, &main, "After").y - line_at(sheet, &main, "Right").y).to_pt()
    };
    let spaces = "paragraph { space-before: 0pt; space-after: 9pt; }\n\
                  .after { space-before: 4pt; }\n.cut { break-before: column; }\n";
    for sheet in [
        spaces.to_string(),
        // The larger space is outside the set.
        spaces.replace("space-before: 4pt", "space-before: 20pt"),
        // Inside the padding of the set's element.
        format!("{spaces}.one, .two {{ padding: 5pt; }}\n"),
        // Held in the box of the set's last block.
        format!("{spaces}.cut {{ padding: 5pt; }}\n"),
        // A box that shows, without padding.
        format!("{spaces}.cut {{ background: #eeeeee; }}\n"),
    ] {
        let (one, two) = (gap(&sheet, "one"), gap(&sheet, "two"));
        assert!(
            (two - one).abs() < 0.01,
            "{one}pt, in columns {two}pt: {sheet}"
        );
    }
}

/// A set in a table cell that starts or ends with a padded block keeps its
/// columns: the room it is laid out in counts the spaces that the padding
/// holds (#1167).
#[test]
fn a_set_in_a_cell_with_padded_blocks_keeps_its_columns() {
    let sheet = "paragraph { space-before: 9pt; space-after: 9pt; }\n.boxed { padding: 4pt; }\n\
                 .right { break-before: column; }\n";
    let main = format!(
        "{ELEMENT}#grid(column-tracks: (1fr,))[#cell[#set(class: \"two\")[\n\
         #set(class: \"boxed\")[Left column.]\n\n\
         #set(class: \"boxed right\")[Right column.]\n]]]\n"
    );
    let left = line_at(sheet, &main, "Left");
    let right = line_at(sheet, &main, "Right");
    assert!(
        right.x.to_pt() > left.x.to_pt() + 100.0,
        "{left:?} {right:?}"
    );
    assert!(
        (right.y - left.y).to_pt().abs() < 0.01,
        "{left:?} {right:?}"
    );
}

/// An answer over its space that ends in a column set takes the space the
/// blank one has: the space after the set's last paragraph does not come
/// below it.
#[test]
fn a_set_that_ends_an_answer_over_its_space_adds_no_space() {
    let main = format!(
        "{ELEMENT}#set(class: \"answer\")[\n#set(class: \"two\")[\nLeft column.\n\n\
         #set(class: \"cut\")[Right column.]\n]\n]\n\nAfter.\n"
    );
    let after = |space: &str| {
        let sheet = format!(
            "paragraph {{ space-before: 0pt; }}\n.cut {{ break-before: column; }}\n\
             .cut paragraph {{ space-after: {space}; }}\n\
             .answer {{ display: overlay; space-after: 0pt; }}\n"
        );
        line_at(&sheet, &main, "After").y.to_pt()
    };
    let (without, with) = (after("0pt"), after("9pt"));
    assert!((with - without).abs() < 0.01, "{without}pt, {with}pt");
}
