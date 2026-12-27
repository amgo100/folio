//! Layout containers (SPEC §3.3) through the whole pipeline, with a
//! prototype column container: the component `cols`, whose property
//! `count` opens a column set on any element and whose element `cols.set`
//! holds blocks. Columns are as wide as the region allows with `gap`
//! between them; each takes the child flow where the one before ended, as
//! tall as the region; the set breaks where its last column is full. It is
//! what multicol will be as a component, kept to the interface a component
//! sees (`folio-component`). The tests check that a set breaks across
//! pages, that incremental layout gives what a fresh build gives (the M3
//! exit criterion), and that a container that places nothing on a fresh
//! page cannot stop layout.

use folio::{Diagnostic, Page, Pages, Registry, Severity, World};
use folio_component::{Abs, Fragment, Point, Target};

// The prototype column container, shared with the layout golden tests.
#[path = "../../../folio-testkit/src/columns.rs"]
#[allow(dead_code, unreachable_pub)]
mod columns;
use columns::Columns;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                        [components]\ncols = { version = \"0.0.0\" }\n";

/// A5 with 15mm margins: a body of 118mm by 180mm, and sets of two
/// columns 12pt apart.
const SHEET: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                     margin-inner: 15mm; margin-outer: 15mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                     .two { cols.count: 2; }\n";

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
        "Before the set. {}\n\n#cols.set(class: \"{class}\")[\n",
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

fn world_with(main: &str, broken: bool) -> World {
    let mut registry = Registry::new();
    registry.register(Columns::new(broken)).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

fn world(main: &str) -> World {
    world_with(main, false)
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

fn overflows(diags: &[Diagnostic]) -> Vec<String> {
    diags
        .iter()
        .filter(|d| d.severity == Severity::Warning && d.code.as_deref() == Some("page-overflow"))
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn a_column_set_sets_its_content_side_by_side() {
    let world = world(&document(2, "two"));
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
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
    // The set is balanced: the text after it follows on the page, below
    // both columns.
    let after = runs
        .iter()
        .find(|(_, t)| t.contains("After the set."))
        .unwrap();
    let lowest = runs
        .iter()
        .filter(|(p, _)| (p.x - right).to_pt().abs() < 0.5)
        .map(|(p, _)| p.y)
        .reduce(Abs::max)
        .unwrap();
    assert!(lowest < after.0.y);
    assert!(overflows(&diagnostics(&world)).is_empty());
}

#[test]
fn a_set_of_one_column_is_not_opened() {
    let plain = world(&document(4, "one"));
    let first = &pages(&plain).pages[0];
    let left = x_of(first, "Paragraph 0").unwrap();
    let right = x_of(first, "Paragraph 1").unwrap();
    assert_eq!(left, right);
}

#[test]
fn a_long_set_breaks_across_pages() {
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
    // A page in the middle of the set has both columns.
    let middle = &pages.pages[1];
    let xs: Vec<Abs> = page_runs(middle).iter().map(|(p, _)| p.x).collect();
    let half = Abs::mm(15.0) + Abs::mm(59.0);
    assert!(xs.iter().any(|x| *x < half) && xs.iter().any(|x| *x > half));
    assert!(overflows(&diagnostics(&world)).is_empty());
}

/// An edit inside a set, before it and after it gives, incrementally,
/// what a fresh build gives (SPEC §2.3, the M3 exit criterion), and an
/// edit after the set leaves the pages before it to the cache.
#[test]
fn incremental_layout_of_a_set_matches_a_fresh_build() {
    let source = document(40, "two");
    let mut world = world(&source);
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
        let fresh = self::world(&text);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
        assert_eq!(pdf(&world), pdf(&fresh), "after {from:?}");
    }
    // Back to the start: the pages are those of the first build.
    world.set_source("main.fol", &source).unwrap();
    assert_eq!(pages(&world).hashes, before.hashes);
    // An edit after the set changes only the last page.
    let edited = source.replace("After the set.", "After the set, changed.");
    world.set_source("main.fol", &edited).unwrap();
    let after = pages(&world);
    assert_eq!(after.changed(&before), vec![after.pages.len() - 1]);
}

/// A container that places nothing even on a fresh page is a conformance
/// failure: the core sets the content as one column with a warning, and
/// layout ends.
#[test]
fn a_container_that_never_fits_cannot_stop_layout() {
    let world = world_with(&document(40, "two"), true);
    let pages = pages(&world);
    let all: String = pages.pages.iter().map(page_text).collect();
    assert!(all.contains("Paragraph 39:") && all.contains("After the set."));
    let warnings = overflows(&diagnostics(&world));
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("`cols.columns` placed nothing")),
        "{warnings:?}"
    );
    // One column: the set's paragraphs start where the body does.
    let body = x_of(&pages.pages[0], "Before the set.").unwrap();
    for page in &pages.pages {
        for (at, text) in page_runs(page) {
            if text.starts_with("Paragraph") {
                assert_eq!(at.x, body, "{text}");
            }
        }
    }
}

/// The footnotes anchored in a column set go to the foot of the page,
/// below the set and the text after it, in the order of their anchors
/// (SPEC §7.8, #739).
#[test]
fn the_notes_of_a_set_are_set_at_the_page_foot_in_order() {
    let main = document(2, "two")
        .replace(
            "Paragraph 0:",
            "Paragraph 0#footnote[First note, in the first column.]:",
        )
        .replace(
            "Paragraph 1:",
            "Paragraph 1#footnote[Second note, in the second column.]:",
        );
    let world = world(&main);
    let pages = pages(&world);
    let runs = page_runs(&pages.pages[0]);
    let y = |needle: &str| {
        runs.iter()
            .find(|(_, t)| t.contains(needle))
            .map(|(p, _)| p.y)
            .unwrap_or_else(|| panic!("no {needle:?} on the first page"))
    };
    let (first, second, after) = (y("First note"), y("Second note"), y("After the set"));
    assert!(
        after < first && first < second,
        "{after:?} {first:?} {second:?}"
    );
    // Both notes stand at the body's foot, not under their columns.
    assert!(first > Abs::mm(120.0), "{first:?}");
    assert!(overflows(&diagnostics(&world)).is_empty());
}

/// Notes of a set that do not fit at the page's foot shrink the set, and
/// a note too long for the page continues on the next.
#[test]
fn long_notes_of_a_set_shrink_it_and_continue() {
    let note = prose(7, 400);
    let main = document(12, "two").replace(
        "Paragraph 2:",
        &format!("Paragraph 2#footnote[Long note. {note} Its last words.]:"),
    );
    let world = world(&main);
    let pages = pages(&world);
    let text: Vec<String> = pages.pages.iter().map(page_text).collect();
    let starts = text.iter().position(|t| t.contains("Long note.")).unwrap();
    let ends = text
        .iter()
        .position(|t| t.contains("Its last words."))
        .unwrap();
    assert!(ends > starts, "the note continues on a later page");
    let all = text.concat();
    // Every paragraph of the set is set once, the one with the note too.
    for p in (0..12).filter(|&p| p != 2) {
        assert_eq!(all.matches(&format!("Paragraph {p}:")).count(), 1, "{p}");
    }
    assert_eq!(all.matches("Paragraph 2").count(), 1);
    assert!(overflows(&diagnostics(&world)).is_empty());
}

/// A container that asks for notes in its regions sets each column's
/// notes under the column (D-84-1).
#[test]
fn a_footnote_in_a_column_is_set() {
    let main =
        document(4, "two").replace("Paragraph 1:", "Paragraph 1#footnote[A note in a column.]:");
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.two {{ cols.per-column: true; }}\n"),
        )
        .unwrap();
    let pages = pages(&world);
    let all: String = pages.pages.iter().map(page_text).collect();
    assert!(all.contains("A note in a column."), "{all}");
    assert!(overflows(&diagnostics(&world)).is_empty());
}

/// A set inside a table cell, whose flow is read whole, keeps all its
/// content, and a set after a paragraph with a footnote leaves the note
/// its space on the page.
#[test]
fn a_set_in_a_cell_or_below_a_note_keeps_its_content() {
    let set = format!(
        "#cols.set(class: \"two\")[\n{}\n\nThe last words of the set.\n]",
        prose(5, 80)
    );
    let main = format!(
        "#grid(column-tracks: (1fr, 1fr))[\n#cell[{set}]\n#cell[Beside it.]\n]\n\n\
         A note#footnote[The text of the note.] before a set.\n\n{set}\n"
    );
    let world = world(&main);
    let pages = pages(&world);
    let all: String = pages.pages.iter().map(page_text).collect();
    assert_eq!(
        all.matches("The last words of the set.").count(),
        2,
        "{all}"
    );
    assert!(all.contains("The text of the note."), "{all}");
    assert!(
        overflows(&diagnostics(&world)).is_empty(),
        "{:?}",
        overflows(&diagnostics(&world))
    );
}

/// A set that breaks across pages keeps its element's box open at the
/// foot of every page but its last: the box's bottom border is drawn once.
#[test]
fn a_broken_set_keeps_its_box_open() {
    let mut world = world(&document(40, "two box"));
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.box {{ border-bottom: 2pt solid; }}\n"),
        )
        .unwrap();
    fn strokes(fragment: &Fragment, out: &mut usize) {
        for (_, item) in &fragment.items {
            match item {
                folio::FragmentItem::Group(group) => strokes(group, out),
                folio::FragmentItem::Shape { .. } => *out += 1,
                _ => {}
            }
        }
    }
    let pages = pages(&world);
    assert!(pages.pages.len() >= 3);
    let counts: Vec<usize> = pages
        .pages
        .iter()
        .map(|p| {
            let mut n = 0;
            strokes(&p.fragment, &mut n);
            n
        })
        .collect();
    assert_eq!(counts.iter().sum::<usize>(), 1, "{counts:?}");
    let closing = counts.iter().position(|&n| n == 1);
    let last = pages
        .pages
        .iter()
        .position(|p| page_text(p).contains("Paragraph 39:"));
    assert_eq!(closing, last);
}

/// The glyph runs of a fragment and its descendants, each with where it
/// starts and ends on the page and its text.
fn spans(fragment: &Fragment, at: Point, out: &mut Vec<(Point, Abs, String)>) {
    for (pos, item) in &fragment.items {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            folio::FragmentItem::Group(group) => spans(group, p, out),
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

/// The page with margin notes of the extended-set tests: a body 83mm wide
/// with a margin column 30mm wide 5mm to its right, on A5 with the outer
/// margin on the right of the first page; notes that do not rise.
fn extended_sheet() -> String {
    format!(
        "{SHEET}page {{ margin-outer: 50mm; margin-column: outer, width 30mm, gap 5mm; }}\n\
         .wide {{ extend: outer; }}\n\
         sidenote {{ note-max-raise: 0pt; }}\n"
    )
}

#[test]
fn a_set_in_an_extended_block_spans_the_margin_column_and_keeps_notes_out() {
    // A Tufte-style page (SPEC §7.1, §13.2): notes in the margin, then a
    // two-column set across the body and the margin column, then notes
    // again. A long note anchored at the end of the text before the set,
    // which may not rise, would reach down beside the set: it moves below.
    let mut main = format!(
        "Before the set#sidenote[First note.]. {} Last#sidenote[Long note. {}]\n\n\
         #cols.set(class: \"two wide\")[\n",
        prose(0, 30),
        prose(3, 25)
    );
    for p in 0..2 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 50)));
    }
    main.push_str("]\n\nAfter the set#sidenote[Second note.]. ");
    main.push_str(&prose(99, 30));
    main.push('\n');
    let mut world = world(&main);
    world.set_source("main.fsty", &extended_sheet()).unwrap();
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
    let page = &pages.pages[0];
    let runs = page_runs(page);
    // The columns share the body and the margin column: the second starts
    // half the widened width, past the gap, right of the first.
    let left = x_of(page, "Before the set").unwrap();
    assert_eq!(x_of(page, "Paragraph 0"), Some(left));
    let column = (Abs::mm(83.0 + 35.0) - Abs::pt(12.0)) / 2.0;
    let right = left + column + Abs::pt(12.0);
    assert!(
        runs.iter().any(|(p, _)| (p.x - right).to_pt().abs() < 0.5),
        "{runs:?}"
    );
    // The set runs from its first line to its lowest, in either column:
    // every run between the text before it and the text after it that is
    // not a note's.
    let margin = left + Abs::mm(83.0 + 5.0);
    let y = |needle: &str| {
        runs.iter()
            .find(|(_, t)| t.contains(needle))
            .map(|(p, _)| p.y)
            .unwrap_or_else(|| panic!("no {needle:?}: {runs:?}"))
    };
    let (top, after) = (y("Paragraph 0"), y("After the set"));
    let bottom = runs
        .iter()
        .filter(|(p, _)| p.y < after && (p.x - margin).to_pt().abs() >= 0.5)
        .map(|(p, _)| p.y)
        .reduce(Abs::max)
        .unwrap();
    // Every line of every note stands in the margin column, above or below
    // the set, never beside it.
    let notes: Vec<&(Point, String)> = runs
        .iter()
        .filter(|(p, _)| (p.x - margin).to_pt().abs() < 0.5)
        .collect();
    for (at, text) in &notes {
        assert!(
            at.y < top || at.y > bottom,
            "{text:?} at {at:?} beside the set ({top:?} to {bottom:?})"
        );
    }
    for note in ["First note.", "Long note.", "Second note."] {
        assert!(
            notes.iter().any(|(_, t)| t.contains(note)),
            "{note}: {notes:?}"
        );
    }
    // The long note stands below the set, past its keepout.
    assert!(y("Long note.") > bottom);
    assert!(overflows(&diagnostics(&world)).is_empty());
}

#[test]
fn an_extended_set_breaks_across_pages_and_its_notes_keep_the_body() {
    let sheet = extended_sheet();
    let note = prose(5, 60);
    let main = document(12, "two wide").replace(
        "Paragraph 3:",
        &format!("Paragraph 3#footnote[Footnote. {note}]:"),
    );
    let mut world = world(&main);
    world.set_source("main.fsty", &sheet).unwrap();
    let pages = pages(&world);
    assert!(pages.pages.len() > 1);
    // On the first page the set's second column starts in the widened
    // width.
    let left = x_of(&pages.pages[0], "Before the set").unwrap();
    let column = (Abs::mm(83.0 + 35.0) - Abs::pt(12.0)) / 2.0;
    let right = left + column + Abs::pt(12.0);
    let first = page_runs(&pages.pages[0]);
    assert!(
        first.iter().any(|(p, _)| (p.x - right).to_pt().abs() < 0.5),
        "{first:?}"
    );
    // The footnote's lines stay within the body of its page: they start at
    // its left edge and end before its right one.
    let page = pages
        .pages
        .iter()
        .find(|p| page_text(p).contains("Footnote."))
        .unwrap();
    let mut runs = Vec::new();
    spans(&page.fragment, Point::zero(), &mut runs);
    let body_left = runs.iter().map(|(p, _, _)| p.x).reduce(Abs::min).unwrap();
    let body_right = body_left + Abs::mm(83.0);
    let (at, _, _) = runs
        .iter()
        .find(|(_, _, t)| t.contains("Footnote."))
        .unwrap();
    let lines: Vec<_> = runs.iter().filter(|(p, _, _)| p.y >= at.y).collect();
    assert!(lines.len() > 1, "{lines:?}");
    for (p, end, text) in &lines {
        assert!(p.x >= body_left - Abs::pt(0.5), "{text:?} at {p:?}");
        assert!(
            *end <= body_right + Abs::pt(0.5),
            "{text:?} ends at {end:?}"
        );
    }
    assert!(overflows(&diagnostics(&world)).is_empty());

    // An edit inside the set lays the pages out, and writes the PDF, as a
    // fresh world does.
    let at = main.find("Paragraph 5:").unwrap();
    world
        .edit_source("main.fol", at..at + "Paragraph".len(), "Passage")
        .unwrap();
    let edited = main.replacen("Paragraph 5:", "Passage 5:", 1);
    let mut fresh = self::world(&edited);
    fresh.set_source("main.fsty", &sheet).unwrap();
    assert_eq!(self::pages(&world).hashes, self::pages(&fresh).hashes);
    assert_eq!(pdf(&world), pdf(&fresh));
}

/// Whether `y`, from the page's top, stands on a grid of `step` from the
/// body's top, 15mm down.
fn on_grid(y: Abs, step: f64) -> bool {
    let n = (y - Abs::mm(15.0)).to_pt() / step;
    (n - n.round()).abs() < 1e-3
}

#[test]
fn a_column_set_on_a_page_with_a_grid_sets_every_columns_lines_on_it() {
    // A set that breaks across pages, with text before and after it, on a
    // grid of 15pt that the body's lines would not keep by their leading.
    let mut world = world(&document(14, "two"));
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}page {{ baseline-grid: 15pt; }}\n"),
        )
        .unwrap();
    let pages = pages(&world);
    assert!(pages.pages.len() > 1);
    let column = (Abs::mm(118.0) - Abs::pt(12.0)) / 2.0;
    let mut right = 0;
    for (i, page) in pages.pages.iter().enumerate() {
        let left = x_of(page, "Paragraph")
            .or_else(|| x_of(page, "After"))
            .unwrap();
        for (at, text) in page_runs(page) {
            assert!(
                on_grid(at.y, 15.0),
                "page {i}: {text:?} at {at:?} is off the grid"
            );
            if at.x > left + column {
                right += 1;
            }
        }
        // The page keeps every line of the set among its baselines, for
        // the preview's overlay, each on the grid and in order.
        for b in &page.baselines {
            assert!(on_grid(*b, 15.0), "page {i}: baseline {b:?}");
        }
        assert!(page.baselines.windows(2).all(|w| w[0] < w[1]));
        let lines: std::collections::BTreeSet<i64> = page_runs(page)
            .iter()
            .map(|(p, _)| (p.y.to_pt() * 1000.0).round() as i64)
            .collect();
        let kept: std::collections::BTreeSet<i64> = page
            .baselines
            .iter()
            .map(|b| (b.to_pt() * 1000.0).round() as i64)
            .collect();
        assert_eq!(lines, kept, "page {i}");
    }
    // The right-hand columns hold lines too.
    assert!(right > 20);
    assert!(overflows(&diagnostics(&world)).is_empty());
}

#[test]
fn without_a_grid_a_columns_lines_keep_their_leading() {
    let pages = pages(&world(&document(14, "two")));
    let off = pages
        .pages
        .iter()
        .flat_map(page_runs)
        .filter(|(at, _)| !on_grid(at.y, 15.0))
        .count();
    assert!(off > 10);
}

/// Without a grid to snap them, a set's columns start level: the spaces
/// before the first column's first paragraph collapse with those before
/// the set, as they would without a container, rather than push the first
/// column below the second (#876).
#[test]
fn without_a_grid_a_sets_columns_start_level() {
    let sheet = format!("{SHEET}paragraph {{ space-before: 9pt; }}\n");
    let first_line = |class: &str| {
        let mut world = world(&document(3, class));
        world.set_source("main.fsty", &sheet).unwrap();
        let runs = page_runs(&pages(&world).pages[0]);
        let first = runs
            .iter()
            .find(|(_, t)| t.starts_with("Paragraph 0"))
            .map(|(p, _)| p.y)
            .expect("the set's first line");
        (runs, first)
    };
    // Where the first line stands when the element opens no container.
    let (_, plain) = first_line("plain");
    let (runs, first) = first_line("two");
    assert!(
        (first - plain).to_pt().abs() < 0.01,
        "the set's first line at {first:?}, without columns at {plain:?}"
    );
    // The second column's first line: the topmost line right of the middle
    // of the body (15mm and 59mm), below the paragraph before the set.
    let before = runs
        .iter()
        .filter(|(p, t)| t.starts_with("Before") || p.x < Abs::mm(74.0) && p.y < first)
        .map(|(p, _)| p.y)
        .max_by(|a, b| a.to_pt().total_cmp(&b.to_pt()))
        .expect("the paragraph before the set");
    let second = runs
        .iter()
        .filter(|(p, t)| p.x > Abs::mm(74.0) && t.chars().count() > 3 && p.y > before)
        .map(|(p, _)| p.y)
        .min_by(|a, b| a.to_pt().total_cmp(&b.to_pt()))
        .expect("a second column");
    assert!(
        (first - second).to_pt().abs() < 0.01,
        "first column at {first:?}, second at {second:?}"
    );
}

/// The spaces before a paragraph that starts a padded block at the top of
/// a set stay inside the block's padding, as they would without the
/// container, and drop where the set starts a page, as they would at the
/// page's top: only those that collapse with the spaces before the set
/// leave the child flow (#876).
#[test]
fn a_padded_block_that_starts_a_set_keeps_its_first_paragraphs_space() {
    let sheet = format!(
        "{SHEET}paragraph {{ space-before: 9pt; }}\n.boxed {{ padding: 4pt; }}\n\
         .page {{ break-before: page; }}\n"
    );
    let first_line = |class: &str, page: usize| {
        let main = document(3, class).replacen(
            "Paragraph 0:",
            "#cols.set(class: \"boxed\")[Paragraph 0:",
            1,
        );
        let main = main.replacen("\n\nParagraph 1:", "]\n\nParagraph 1:", 1);
        let mut world = world(&main);
        world.set_source("main.fsty", &sheet).unwrap();
        page_runs(&pages(&world).pages[page])
            .into_iter()
            .find(|(_, t)| t.starts_with("Paragraph 0"))
            .map(|(p, _)| p.y)
            .expect("the set's first line")
    };
    for (class, page) in [("", 0), (" page", 1)] {
        let plain = first_line(&format!("plain{class}"), page);
        let first = first_line(&format!("two{class}"), page);
        assert!(
            (first - plain).to_pt().abs() < 0.01,
            "{class}: the set's first line at {first:?}, without columns at {plain:?}"
        );
    }
}

/// Whether `fragment` or a group inside it draws text holding `needle`.
fn holds(fragment: &Fragment, needle: &str) -> bool {
    fragment.items.iter().any(|(_, item)| match item {
        folio::FragmentItem::Group(group) => holds(group, needle),
        folio::FragmentItem::Text(run) => run.text.contains(needle),
        _ => false,
    })
}

/// The groups of `fragment` and those inside them that draw text holding
/// `needle` themselves, not in a group of their own.
fn drawing<'f>(fragment: &'f Fragment, needle: &str, out: &mut Vec<&'f Fragment>) {
    for (_, item) in &fragment.items {
        match item {
            folio::FragmentItem::Group(group) => drawing(group, needle, out),
            folio::FragmentItem::Text(run) if run.text.contains(needle) => {
                out.push(fragment);
            }
            _ => {}
        }
    }
}

/// A note set under a column is drawn inside the box of the paragraph
/// that anchors it, as a page's footnotes are (SPEC §3.3, §7.8), so that
/// PDF tags it after its anchor (#876).
#[test]
fn a_note_under_a_column_is_drawn_in_its_anchors_paragraph() {
    let main = document(3, "two").replace(
        "Paragraph 1:",
        "Paragraph 1#footnote[Underneath the column.]:",
    );
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.two {{ cols.per-column: true; }}\n"),
        )
        .unwrap();
    let pages = pages(&world);
    let mut boxes = Vec::new();
    for page in &pages.pages {
        drawing(&page.fragment, "Paragraph 1", &mut boxes);
    }
    let [paragraph] = boxes.as_slice() else {
        panic!("one box draws the anchor's line: {}", boxes.len());
    };
    assert!(holds(paragraph, "Underneath the column."));
}

/// A world of `main` on a 15pt grid, with `style` added and a box 30mm by
/// 40mm (`box.svg`) for a figure that text wraps around.
fn grid_world(main: &str, style: &str) -> World {
    let mut world = world(main);
    world
        .set_source(
            "main.fsty",
            &format!(
                "{SHEET}page {{ baseline-grid: 15pt; }}\nfigure {{ placement: wrap; }}\n{style}"
            ),
        )
        .unwrap();
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"30mm\" height=\"40mm\" \
               viewBox=\"0 0 30 40\"><rect width=\"30\" height=\"40\" fill=\"none\" \
               stroke=\"black\"/></svg>";
    world.set_file("box.svg", svg.as_bytes().to_vec()).unwrap();
    world
}

/// The lines of a set's paragraphs that stand off the 15pt grid.
fn off_grid(world: &World) -> Vec<(usize, Point, String)> {
    pages(world)
        .pages
        .iter()
        .enumerate()
        .flat_map(|(i, page)| page_runs(page).into_iter().map(move |(p, t)| (i, p, t)))
        .filter(|(_, at, text)| text.starts_with("Paragraph") && !on_grid(at.y, 15.0))
        .collect()
}

#[test]
fn a_set_that_starts_the_document_inside_its_padding_has_its_lines_on_the_grid() {
    let mut main = String::from("#cols.set(class: \"two pad\")[\n");
    for p in 0..4 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 60)));
    }
    main.push_str("]\n\nAfter the set.\n");
    let world = grid_world(&main, ".pad { padding: 7pt; }\n");
    assert_eq!(off_grid(&world), vec![]);
}

#[test]
fn a_set_whose_excess_goes_above_it_is_not_moved_off_the_grid() {
    for align in ["above", "centre"] {
        let world = grid_world(
            &document(3, "two"),
            &format!(".two {{ grid-snap-align: {align}; }}\n"),
        );
        assert_eq!(off_grid(&world), vec![], "{align}");
    }
}

#[test]
fn a_set_that_clears_a_wrapped_figure_has_its_lines_on_the_grid() {
    let mut main = format!(
        "#figure[#image(\"box.svg\", alt: \"A box\", width: 30mm)][A box.] {}\n\n\
         #cols.set(class: \"two\")[\n",
        prose(3, 12)
    );
    for p in 0..4 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 60)));
    }
    main.push_str("]\n");
    let world = grid_world(&main, "");
    let pages = pages(&world);
    // The set stands below the figure's caption.
    let runs = page_runs(&pages.pages[0]);
    let caption = runs.iter().find(|(_, t)| t.contains("A box")).unwrap().0;
    let first = runs
        .iter()
        .find(|(_, t)| t.starts_with("Paragraph 0"))
        .unwrap()
        .0;
    assert!(first.y > caption.y, "{caption:?} {first:?}");
    assert_eq!(off_grid(&world), vec![]);
}

#[test]
fn notes_under_a_column_stand_on_the_grid_of_notes() {
    let note = vec!["notetext"; 40].join(" ");
    let main =
        document(4, "two").replace("Paragraph 1:", &format!("Paragraph 1#footnote[{note}]:"));
    let lines = |style: &str| {
        let mut world = world(&main);
        world
            .set_source(
                "main.fsty",
                &format!("{SHEET}.two {{ cols.per-column: true; }}\n{style}"),
            )
            .unwrap();
        let mut ys: Vec<Abs> = page_runs(&pages(&world).pages[0])
            .into_iter()
            .filter(|(_, t)| t.contains("notetext"))
            .map(|(p, _)| p.y)
            .collect();
        ys.sort_by(|a, b| a.to_pt().total_cmp(&b.to_pt()));
        ys.dedup();
        ys
    };
    let plain = lines("");
    let gridded = lines("page { footnote-grid: 14pt; }\n");
    assert!(gridded.len() > 2, "{gridded:?}");
    for w in gridded.windows(2) {
        assert!(((w[1] - w[0]).to_pt() - 14.0).abs() < 1e-3, "{gridded:?}");
    }
    assert!(
        plain
            .windows(2)
            .all(|w| ((w[1] - w[0]).to_pt() - 14.0).abs() > 1e-3),
        "{plain:?}"
    );
}

/// Figures for the float tests: a box 30mm tall, at the top of its area.
const FIGURES: &str = "figure.box { min-height: 30mm; border: 0.5pt; }\n\
                       figure.top { placement: top; }\n\
                       figure.page-area { float-area: page; }\n";

/// A set of six short paragraphs with a figure of `class` anchored
/// before its fifth, which the balanced set puts in its second column.
fn figure_document(class: &str) -> String {
    let mut out = format!(
        "Before the set. {}\n\n#cols.set(class: \"two\")[\n",
        prose(0, 40)
    );
    for p in 0..6 {
        if p == 4 {
            out.push_str(&format!(
                "#figure(class: \"{class}\")[][Caption of the figure]\n\n"
            ));
        }
        out.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 25)));
    }
    out.push_str("]\n\nAfter the set. ");
    out.push_str(&prose(99, 30));
    out.push('\n');
    out
}

fn figure_world(class: &str) -> World {
    let mut world = world(&figure_document(class));
    world
        .set_source("main.fsty", &format!("{SHEET}{FIGURES}"))
        .unwrap();
    world
}

/// The page, place and text of the run holding `needle`.
fn find(pages: &Pages, needle: &str) -> (usize, Point) {
    pages
        .pages
        .iter()
        .enumerate()
        .find_map(|(i, page)| {
            page_runs(page)
                .into_iter()
                .find(|(_, t)| t.contains(needle))
                .map(|(p, _)| (i, p))
        })
        .unwrap_or_else(|| panic!("no run holds {needle:?}"))
}

/// A figure anchored in a set's second column floats to the top of that
/// column, at the column's width, by default (`float-area: container`,
/// D-1121-1): below the text before the set, beside the first column.
#[test]
fn a_figure_in_a_column_floats_to_the_top_of_its_column() {
    let pages = pages(&figure_world("box top"));
    let (page, caption) = find(&pages, "Caption of the figure");
    let (set_page, _) = find(&pages, "Paragraph 0:");
    let (_, before) = find(&pages, "Before the set.");
    assert_eq!(page, set_page);
    // In the second column: right of the middle of the body (15mm, 59mm).
    assert!(caption.x > Abs::mm(74.0), "{caption:?}");
    // At its top: below the text before the set, and above every line of
    // the second column.
    assert!(caption.y > before.y, "{caption:?}");
    let column_two: Vec<_> = page_runs(&pages.pages[page])
        .into_iter()
        .filter(|(p, t)| p.x > Abs::mm(74.0) && t.chars().count() > 3 && !t.contains("Caption"))
        .map(|(p, _)| p.y)
        .collect();
    assert!(
        column_two.iter().all(|&y| y > caption.y),
        "{column_two:?} {caption:?}"
    );
}

/// With `float-area: page` the figure goes to the top of the page's body,
/// above the text before the set (D-1121-1).
#[test]
fn a_figure_with_float_area_page_floats_to_the_top_of_the_page() {
    let pages = pages(&figure_world("box top page-area"));
    let (page, caption) = find(&pages, "Caption of the figure");
    let (before_page, before) = find(&pages, "Before the set.");
    assert_eq!(page, before_page);
    assert!(caption.y < before.y, "{caption:?} {before:?}");
    // The text of the set is still all there, once.
    let all: String = pages.pages.iter().map(page_text).collect();
    for p in 0..6 {
        assert_eq!(all.matches(&format!("Paragraph {p}:")).count(), 1, "{p}");
    }
}

/// Edits to a set that holds a column float, and to the float itself, give
/// what a fresh build gives (SPEC §3.3).
#[test]
fn incremental_layout_of_a_set_with_floats_matches_a_fresh_build() {
    for class in ["box top", "box top page-area", "box"] {
        let source = figure_document(class);
        let mut world = figure_world(class);
        let edits = [
            ("Paragraph 1:", "Paragraph one, longer than it was:"),
            ("Caption of the figure", "Caption of the figure, edited"),
            ("Paragraph 5:", "P5:"),
        ];
        let mut text = source.clone();
        for (from, to) in edits {
            let start = text.find(from).unwrap();
            world
                .edit_source("main.fol", start..start + from.len(), to)
                .unwrap();
            text.replace_range(start..start + from.len(), to);
            let mut fresh = self::world(&text);
            fresh
                .set_source("main.fsty", &format!("{SHEET}{FIGURES}"))
                .unwrap();
            assert_eq!(
                pages(&world).hashes,
                pages(&fresh).hashes,
                "{class}: after {from:?}"
            );
            assert_eq!(pdf(&world), pdf(&fresh), "{class}: after {from:?}");
        }
    }
}

/// A sidenote anchored in a set's second column is set in the page's
/// margin column, level with its anchor line, as one in the body is (SPEC
/// §3.3, §7.6); with no margin column it is an error, as one in the body
/// is (D-81-1).
#[test]
fn a_sidenote_in_a_column_is_set_in_the_margin_beside_its_line() {
    let main =
        document(4, "two").replace("Paragraph 3:", "Paragraph#sidenote[Marginal remark.] 3:");
    let mut world = world(&main);
    world.set_source("main.fsty", &extended_sheet()).unwrap();
    let pages = pages(&world);
    let (page, note) = find(&pages, "Marginal remark.");
    // The run after the anchor, on its line.
    let (anchor_page, anchor) = find(&pages, " 3: ");
    assert_eq!(page, anchor_page);
    // In the margin column: right of the body (15mm and 83mm).
    assert!(note.x > Abs::mm(98.0), "{note:?}");
    assert!(
        (note.y - anchor.y).to_pt().abs() < 0.01,
        "{note:?} {anchor:?}"
    );
    assert!(
        diagnostics(&world)
            .iter()
            .all(|d| d.severity != Severity::Error),
        "{:?}",
        diagnostics(&world)
    );
    // Without a margin column, the note is an error.
    let mut world = self::world(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}page {{ margin-column: none; }}\n"),
        )
        .unwrap();
    assert!(
        diagnostics(&world)
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("margin-column")),
        "{:?}",
        diagnostics(&world)
    );
}

/// A column float too tall for any column's float area waits, region by
/// region, and after `max-defer` regions gets a column of its own, as a
/// float that waits `max-defer` pages gets a page of floats (SPEC §7.5):
/// layout ends, and every paragraph, the figure and the set's footnote
/// are set once.
#[test]
fn a_column_float_that_fits_no_area_waits_and_gets_a_column_of_its_own() {
    // A footnote in the set, which only the page that sets its anchor
    // sets, even where the set's floats wait past its text.
    let main = figure_document("tall").replace(
        "Paragraph 5:",
        "Paragraph 5#footnote[The only note of the set.]:",
    );
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}figure.tall {{ min-height: 140mm; border: 0.5pt; }}\n"),
        )
        .unwrap();
    let pages = pages(&world);
    let all: String = pages.pages.iter().map(page_text).collect();
    assert_eq!(all.matches("Caption of the figure").count(), 1, "{all}");
    assert_eq!(all.matches("The only note of the set.").count(), 1, "{all}");
    for p in 0..5 {
        assert_eq!(all.matches(&format!("Paragraph {p}:")).count(), 1, "{p}");
    }
    assert_eq!(all.matches("Paragraph 5").count(), 1, "{all}");
}

/// The footnote in a column float is set, once, as the footnotes of the
/// set are (SPEC §7.5, §7.8).
#[test]
fn a_footnote_in_a_column_float_is_set() {
    let main = figure_document("box top").replace(
        "Caption of the figure",
        "Caption of the figure#footnote[A note in the caption.]",
    );
    let mut world = world(&main);
    world
        .set_source("main.fsty", &format!("{SHEET}{FIGURES}"))
        .unwrap();
    let all: String = pages(&world).pages.iter().map(page_text).collect();
    assert_eq!(all.matches("A note in the caption.").count(), 1, "{all}");
}

/// A figure that starts a set at the top of a later page is set, in the
/// container's area or the page's (#1121 review).
#[test]
fn a_figure_that_starts_a_set_at_a_page_top_is_set() {
    for class in ["box top", "box top page-area"] {
        let main = format!(
            "Before the set.\n\n#cols.set(class: \"two page\")[\n\
             #figure(class: \"{class}\")[][Caption of the figure]\n\n{}\n\n]\n",
            prose(3, 200)
        );
        let mut world = world(&main);
        world
            .set_source(
                "main.fsty",
                &format!("{SHEET}{FIGURES}.page {{ break-before: page; }}\n"),
            )
            .unwrap();
        let pages = pages(&world);
        let (page, _) = find(&pages, "Caption of the figure");
        assert_eq!(page, 1, "{class}");
        let all: String = pages.pages.iter().map(page_text).collect();
        assert_eq!(all.matches("Caption of the figure").count(), 1, "{class}");
    }
}

/// The lines of a set's child flow are among its pages' lines, in reading
/// order: each column top to bottom, the first column first (#1180).
#[test]
fn a_sets_lines_are_its_pages_lines_in_reading_order() {
    let world = world(&document(40, "two"));
    let pages = pages(&world);
    let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
    let paragraph = |p: usize| {
        text.paragraphs
            .iter()
            .position(|t| t.shaped.text().starts_with(&format!("Paragraph {p}:")))
            .unwrap()
    };
    let order: Vec<usize> = (0..40).map(paragraph).collect();
    let mut seen = Vec::new();
    for (i, page) in pages.pages.iter().enumerate() {
        assert!(!page.lines.is_empty(), "page {i} reports no lines");
        for line in &page.lines {
            if let Some(at) = order.iter().position(|&p| p == line.paragraph) {
                seen.push((at, line.line));
            }
        }
    }
    // Every line of the set, once, in order.
    let mut sorted = seen.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(seen, sorted);
    assert_eq!(seen.first(), Some(&(0, 0)));
    assert_eq!(seen.last().map(|l| l.0), Some(39));
}

/// `break-before: column` in a set moves its block to the top of the next
/// column; in the page's own flow it falls where it falls, without a
/// warning (#1180, SPEC §13.2).
#[test]
fn a_column_break_moves_a_block_to_the_next_column() {
    let main = document(3, "two").replace(
        "Paragraph 1:",
        "#cols.set(class: \"brk\")[Broken off.]\n\nParagraph 1:",
    );
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.brk {{ break-before: column; }}\n"),
        )
        .unwrap();
    let pages = pages(&world);
    let (page, broken) = find(&pages, "Broken off.");
    let (_, first) = find(&pages, "Paragraph 0:");
    assert_eq!(page, 0);
    // At the top of the second column, level with the set's first line.
    assert!(broken.x > Abs::mm(74.0), "{broken:?}");
    assert!(
        (broken.y - first.y).to_pt().abs() < 0.01,
        "{broken:?} {first:?}"
    );
    let warned = |world: &World| {
        diagnostics(world)
            .iter()
            .any(|d| d.message.contains("column breaks"))
    };
    assert!(!warned(&world));
    // In the page's own flow, nothing moves.
    let plain = main.replace("class: \"two\"", "class: \"plain\"");
    let mut world = self::world(&plain);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.brk {{ break-before: column; }}\n"),
        )
        .unwrap();
    let pages = self::pages(&world);
    let (page, _) = find(&pages, "Broken off.");
    assert_eq!(page, 0);
    assert!(!warned(&world));
}

/// Where the core sets a container's flow as one column itself, a column
/// break falls where it falls: no page breaks, nothing left out (#1180).
#[test]
fn a_column_break_in_a_flow_the_core_sets_as_one_column_is_ignored() {
    let main = document(6, "two")
        .replace(
            "Paragraph 2:",
            "#cols.set(class: \"brk\")[Broken off.]\n\nParagraph 2:",
        )
        .replace(
            "Paragraph 4:",
            "#cols.set(class: \"brk\")[Broken again.]\n\nParagraph 4:",
        );
    let mut world = world_with(&main, true);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.brk {{ break-before: column; }}\n"),
        )
        .unwrap();
    let pages = pages(&world);
    let mut plain = world_with(&main, true);
    plain.set_source("main.fsty", SHEET).unwrap();
    assert_eq!(pages.pages.len(), self::pages(&plain).pages.len());
    let all: String = pages.pages.iter().map(page_text).collect();
    for needle in [
        "Broken off.",
        "Broken again.",
        "Paragraph 5:",
        "After the set.",
    ] {
        assert_eq!(all.matches(needle).count(), 1, "{needle}");
    }
}

/// A block with `span: true` stops the columns before it, is set across
/// them, and the set goes on in columns below it: the prototype through
/// `peek`, `flow_into_before` and `flow_block` (D-1126-1).
#[test]
fn a_spanning_block_stops_the_columns_and_is_set_across_them() {
    let mut main = String::from("Before the set.\n\n#cols.set(class: \"two\")[\n");
    for p in 0..6 {
        if p == 3 {
            main.push_str(&format!(
                "#cols.set(class: \"wide\")[Spanning: {}]\n\n",
                prose(7, 40)
            ));
        }
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 25)));
    }
    main.push_str("]\n\nAfter the set.\n");
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.wide {{ cols.span: true; }}\n"),
        )
        .unwrap();
    let pages = pages(&world);
    let (page, _) = find(&pages, "Spanning:");
    let runs = page_runs(&pages.pages[page]);
    // Across the columns: its first line reaches past the first column.
    let line = runs.iter().find(|(_, t)| t.contains("Spanning:")).unwrap();
    assert!(line.1.chars().count() > 60, "{line:?}");
    // What comes before it stands above it, and what comes after it below
    // it.
    let place = |needle: &str| {
        let (page, at) = find(&pages, needle);
        (page, at.y.to_pt())
    };
    let span_at = place("Spanning:");
    for p in 0..3 {
        assert!(place(&format!("Paragraph {p}:")) < span_at, "{p}");
    }
    // The prototype fills its columns in turn and does not balance the
    // segment above the block; multicol does (#1125, #1126).
    for p in 3..6 {
        assert!(place(&format!("Paragraph {p}:")) > span_at, "{p}");
    }
    let all: String = pages.pages.iter().map(page_text).collect();
    assert_eq!(all.matches("Spanning:").count(), 1);
}

/// Each column break a container makes reports what it costs and the
/// height of the last line before it (D-1125-1): a break inside a block
/// that keeps together costs what breaking it does.
#[test]
fn a_column_break_reports_its_cost_and_last_line() {
    let columns = Columns::new(false);
    let mut registry = Registry::new();
    registry.register(columns.clone()).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}paragraph {{ keep-together: true; }}\n"),
        )
        .unwrap();
    // Paragraphs taller than a column, which must break inside.
    let mut main = String::from("#cols.set(class: \"two\")[\n");
    for p in 0..3 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p, 700)));
    }
    main.push_str("]\n");
    world.set_source("main.fol", &main).unwrap();
    pages(&world);
    let breaks = columns.breaks();
    assert!(!breaks.is_empty());
    assert!(
        breaks
            .iter()
            .all(|(cost, _)| cost.is_finite() && *cost >= 0.0)
    );
    assert!(breaks.iter().any(|(_, line)| *line > Abs::zero()));
    assert!(breaks.iter().any(|(cost, _)| *cost >= 1000.0), "{breaks:?}");
}

/// A set that starts with a spanning block sets it across the columns
/// first and goes on in columns below it (#1189 review).
#[test]
fn a_set_that_starts_with_a_spanning_block_sets_it_first() {
    let mut main = format!(
        "#cols.set(class: \"two\")[\n#cols.set(class: \"wide\")[Spanning: {}]\n\n",
        prose(7, 40)
    );
    for p in 0..4 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 25)));
    }
    main.push_str("]\n");
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.wide {{ cols.span: true; }}\n"),
        )
        .unwrap();
    let pages = pages(&world);
    let (page, spanning) = find(&pages, "Spanning:");
    for p in 0..4 {
        let (at_page, at) = find(&pages, &format!("Paragraph {p}:"));
        assert!((at_page, at.y.to_pt()) > (page, spanning.y.to_pt()), "{p}");
    }
    assert!(
        diagnostics(&world)
            .iter()
            .all(|d| !d.message.contains("placed nothing")),
        "{:?}",
        diagnostics(&world)
    );
}

/// A page master whose page opens the column container sets the whole
/// body in columns, page after page (#1120); edits give what a fresh build
/// gives.
#[test]
fn a_master_that_opens_columns_sets_the_body_in_columns() {
    let source = document(30, "plain");
    let sheet = format!("{SHEET}page {{ cols.count: 2; }}\n");
    let make = |text: &str| {
        let mut world = world(text);
        world.set_source("main.fsty", &sheet).unwrap();
        world
    };
    let mut world = make(&source);
    let pages = pages(&world);
    assert!(pages.pages.len() > 2);
    // Every page has text in its second column, but for the last.
    for (i, page) in pages.pages.iter().enumerate().take(pages.pages.len() - 1) {
        let right = page_runs(page)
            .iter()
            .any(|(p, t)| p.x > Abs::mm(74.0) && t.chars().count() > 3);
        assert!(right, "page {i} has no second column");
    }
    // Everything is there, once.
    let all: String = pages.pages.iter().map(page_text).collect();
    for p in 0..30 {
        assert_eq!(all.matches(&format!("Paragraph {p}:")).count(), 1, "{p}");
    }
    assert!(
        diagnostics(&world)
            .iter()
            .all(|d| d.severity != Severity::Error),
        "{:?}",
        diagnostics(&world)
    );
    // Incremental edits match fresh builds.
    let mut text = source.clone();
    for (from, to) in [
        ("Paragraph 20:", "P20:"),
        ("Paragraph 2:", "Paragraph two, longer:"),
    ] {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), to)
            .unwrap();
        text.replace_range(start..start + from.len(), to);
        let fresh = make(&text);
        assert_eq!(
            self::pages(&world).hashes,
            self::pages(&fresh).hashes,
            "after {from:?}"
        );
    }
}

/// A block that starts pages of a named master whose page opens no
/// container is set as one column on its own pages, and the body goes on
/// in columns after it (#1120).
#[test]
fn a_master_change_closes_and_reopens_the_body_columns() {
    let mut main = String::new();
    for p in 0..6 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 40)));
    }
    main.push_str(&format!(
        "#cols.set(class: \"single\")[Single: {}]\n\n",
        prose(9, 60)
    ));
    for p in 6..12 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 40)));
    }
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!(
                "{SHEET}page {{ cols.count: 2; }}\npage.single {{ cols.count: 1; }}\n\
                 .single {{ break-before: page(single); }}\n"
            ),
        )
        .unwrap();
    let pages = pages(&world);
    let (single, _) = find(&pages, "Single:");
    let runs = page_runs(&pages.pages[single]);
    // On its own page, across the body.
    let line = runs.iter().find(|(_, t)| t.contains("Single:")).unwrap();
    assert!(line.1.chars().count() > 60, "{line:?}");
    let (before, _) = find(&pages, "Paragraph 5:");
    let (after, _) = find(&pages, "Paragraph 6:");
    assert!(
        before < single && after > single,
        "{before} {single} {after}"
    );
    // The pages before and after it are in columns.
    for page in [before, after] {
        let right = page_runs(&pages.pages[page])
            .iter()
            .any(|(p, t)| p.x > Abs::mm(74.0) && t.chars().count() > 3);
        assert!(right, "page {page}");
    }
}

/// In a body set in columns, a page's header prints the running marks of
/// the headings that page sets, not all the document's at its first page
/// (SPEC §7.8, #1120).
#[test]
fn a_body_in_columns_sets_each_pages_running_marks() {
    let mut main = String::new();
    for c in 0..6 {
        main.push_str(&format!("= Chapter {c}\n\n"));
        for p in 0..4 {
            main.push_str(&format!("Paragraph {c}.{p}: {}\n\n", prose(c + p, 60)));
        }
    }
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!(
                "{SHEET}page {{ cols.count: 2; }}\n\
                 page header {{ content: \"Head \" last-mark(heading); }}\n"
            ),
        )
        .unwrap();
    let pages = pages(&world);
    assert!(pages.pages.len() > 2);
    let heads: Vec<String> = pages
        .pages
        .iter()
        .map(|page| {
            page_runs(page)
                .into_iter()
                .find(|(_, t)| t.starts_with("Head"))
                .map(|(_, t)| t)
                .unwrap_or_default()
        })
        .collect();
    // The first page's last mark is not the document's last chapter, and
    // the marks move on from page to page.
    assert!(!heads[0].contains("Chapter 5"), "{heads:?}");
    assert!(heads.last().unwrap().contains("Chapter 5"), "{heads:?}");
    let mut distinct = heads.clone();
    distinct.dedup();
    assert!(distinct.len() > 2, "{heads:?}");
}

/// The header each page prints: the first and last heading that it sets,
/// or that the pages before it set last.
fn headers(main: &str) -> Vec<String> {
    let mut world = world(main);
    world
        .set_source(
            "main.fsty",
            &format!(
                "{SHEET}page header {{ content: \"Head \" first-mark(heading) \" to \" \
                 last-mark(heading); }}\n"
            ),
        )
        .unwrap();
    let pages = pages(&world);
    (pages.pages.iter())
        .map(|page| {
            page_runs(page)
                .into_iter()
                .find(|(_, t)| t.starts_with("Head"))
                .map(|(_, t)| t)
                .unwrap_or_default()
        })
        .collect()
}

/// A page sets the marks of a container nested in another's child flow
/// that it sets, each once, at whatever depth (SPEC §7.8, #1207).
#[test]
fn a_nested_container_sets_running_marks() {
    let main = format!(
        "= Early\n\n#cols.set(class: \"two\")[\n{}\n\n#cols.set(class: \"two\")[\n{}\n\n#cols.set(class: \"two\")[\n= Middle\n\n{}\n]\n\n\
         = Late\n\nThe end.\n]\n]\n",
        prose(1, 200),
        prose(2, 200),
        prose(3, 500),
    );
    let heads = headers(&main);
    let (first, last) = (heads.first().unwrap(), heads.last().unwrap());
    assert_eq!(first, "Head Early to Early", "{heads:?}");
    assert_eq!(last, "Head Late to Late", "{heads:?}");
    let set = heads.iter().filter(|h| h.contains(" to Middle"));
    assert!(set.count() >= 2, "{heads:?}");
}

/// The marks of a page stand in document order, whether they are set in a
/// container, nested or not, or beside one (SPEC §7.8, #1207).
#[test]
fn marks_in_and_beside_containers_keep_document_order() {
    let after = "#cols.set(class: \"two\")[\n= One\n\nWords.\n]\n\n= Two\n\nWords.\n";
    assert_eq!(headers(after), ["Head One to Two"]);
    let between = "= One\n\n#cols.set(class: \"two\")[\n= Two\n\n#cols.set(class: \"two\")[\n= Three\n\nWords.\n]\n\n\
                   = Four\n\nWords.\n]\n";
    assert_eq!(headers(between), ["Head One to Four"]);
}

/// The marks of a container in a table's cell are set where its row
/// starts, as the cell's own are, in document order (SPEC §7.8, #1207).
#[test]
fn a_container_in_a_cell_sets_running_marks() {
    let grid = "#grid(column-tracks: (1fr, 1fr))[\n\
                #cell[#cols.set(class: \"two\")[\n= One\n\n#cols.set(class: \"two\")[\n= Two\n\nWords.\n]\n]\n\nMore.]\n\
                #cell[Beside.]\n]\n";
    assert_eq!(headers(grid), ["Head One to Two"]);
    let nested = format!("= Zero\n\n#cols.set(class: \"two\")[\n{grid}\n= Three\n\nWords.\n]\n");
    assert_eq!(headers(&nested), ["Head Zero to Three"]);
    let last = format!("= Zero\n\n#cols.set(class: \"two\")[\n{grid}\n]\n");
    assert_eq!(headers(&last), ["Head Zero to Two"]);
}

/// A world with the column container `columns` (#1122).
fn world_of(main: &str, columns: &Columns) -> World {
    let mut registry = Registry::new();
    registry.register(columns.clone()).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

/// A column set in an `auto` table track is as wide as its container
/// measures it: two columns of its content and the gap between them, not
/// one (SPEC §3.3, §7.4, #1122). A layout after an edit elsewhere measures
/// nothing again.
#[test]
fn a_set_in_an_auto_track_is_as_wide_as_its_container_measures_it() {
    let table = |class: &str| {
        format!(
            "#grid(column-tracks: (auto, 1fr))[\n\
             #cell[#cols.set(class: \"{class}\")[Short words.]]\n\
             #cell[Beside it.]\n]\n\n"
        )
    };
    let after = |text: &str| format!("A paragraph after the table, {text}.\n");
    let plain = Columns::new(false);
    let one = world_of(&(table("none") + &after("first")), &plain);
    let one = x_of(&pages(&one).pages[0], "Beside").expect("the second cell");
    let columns = Columns::new(false);
    let mut world = world_of(&(table("two") + &after("first")), &columns);
    let two = x_of(&pages(&world).pages[0], "Beside").expect("the second cell");
    assert!(columns.measured() > 0, "the container measured nothing");
    // One more column of the words and the 12pt gap between them.
    assert!(two - one > Abs::pt(30.0), "{one:?} → {two:?}");
    let short = all_text(&pages(&world));
    assert!(short.contains("Short words."), "{short}");
    assert!(overflows(&diagnostics(&world)).is_empty());

    let measured = columns.measured();
    world
        .set_source("main.fol", &(table("two") + &after("then edited")))
        .unwrap();
    let edited = pages(&world);
    assert!(all_text(&edited).contains("then edited"));
    assert_eq!(
        x_of(&edited.pages[0], "Beside"),
        Some(two),
        "the cell moved after an edit outside the table"
    );
    assert_eq!(columns.measured(), measured, "the set was measured again");
}

fn all_text(pages: &Pages) -> String {
    pages.pages.iter().map(page_text).collect()
}

/// A cell that opens a column set itself is measured by its container as
/// a set nested in a cell is (#1122).
#[test]
fn a_cell_that_opens_a_set_is_as_wide_as_its_container_measures_it() {
    let table = |class: &str| {
        format!(
            "#grid(column-tracks: (auto, 1fr))[\n\
             #cell(class: \"{class}\")[Short words.]\n\
             #cell[Beside it.]\n]\n"
        )
    };
    let one = world_of(&table("none"), &Columns::new(false));
    let one = x_of(&pages(&one).pages[0], "Beside").expect("the second cell");
    let columns = Columns::new(false);
    let world = world_of(&table("two"), &columns);
    let two = x_of(&pages(&world).pages[0], "Beside").expect("the second cell");
    assert!(columns.measured() > 0, "the container measured nothing");
    assert!(two - one > Abs::pt(30.0), "{one:?} → {two:?}");
    assert!(all_text(&pages(&world)).contains("Short words."));
    assert!(overflows(&diagnostics(&world)).is_empty());
}

/// The world of a set with sections: paragraphs, then `= Section` with
/// `head` as its heading markup and more paragraphs, and `inner` in the
/// middle of that section, the style adding `.wide` spanning and `.box`
/// padding (#1197).
fn section_world(head: &str, inner: &str) -> (World, String) {
    let mut main = String::from("#cols.set(class: \"two\")[\n");
    for p in 0..3 {
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 25)));
    }
    main.push_str(head);
    main.push_str("\n\n");
    for p in 3..8 {
        if p == 5 {
            main.push_str(inner);
            main.push_str("\n\n");
        }
        main.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 25)));
    }
    main.push_str("]\n");
    let mut world = world(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.wide {{ cols.span: true; }}\n.box {{ padding: 4pt; }}\n"),
        )
        .unwrap();
    (world, main)
}

/// Where the run holding `needle` stands, by page and height.
fn at(pages: &Pages, needle: &str) -> (usize, f64) {
    let (page, p) = find(pages, needle);
    (page, p.y.to_pt())
}

/// A heading that spans the columns as the first child of its section is
/// seen through the section and spans them: what follows it stands below
/// it, what comes before above it (#1197).
#[test]
fn a_spanning_heading_that_starts_a_section_spans_the_set() {
    let (world, _) = section_world("#heading(level: 1, class: \"wide\")[Wide heading]", "");
    let pages = pages(&world);
    let head = at(&pages, "Wide heading");
    for p in 0..3 {
        assert!(at(&pages, &format!("Paragraph {p}:")) < head, "{p}");
    }
    for p in 3..8 {
        assert!(at(&pages, &format!("Paragraph {p}:")) > head, "{p}");
    }
}

/// A spanning block in the middle of a section spans the set; one inside a
/// block with a box of its own stays in its column (#1197).
#[test]
fn a_spanning_block_inside_a_section_spans_unless_boxed() {
    let wide = format!("#cols.set(class: \"wide\")[Spanning: {}]", prose(7, 40));
    let (world, _) = section_world("= Section", &wide);
    let pages = pages(&world);
    let (page, _) = find(&pages, "Spanning:");
    let line = page_runs(&pages.pages[page])
        .into_iter()
        .find(|(_, t)| t.contains("Spanning:"))
        .unwrap();
    assert!(line.1.chars().count() > 60, "{line:?}");
    let span = at(&pages, "Spanning:");
    for p in 5..8 {
        assert!(at(&pages, &format!("Paragraph {p}:")) > span, "{p}");
    }
    // Inside a padded block, it is part of that block, in its column.
    let boxed = format!("#cols.set(class: \"box\")[{wide}]");
    let (world, _) = section_world("= Section", &boxed);
    let pages = self::pages(&world);
    let (page, _) = find(&pages, "Spanning:");
    let line = page_runs(&pages.pages[page])
        .into_iter()
        .find(|(_, t)| t.contains("Spanning:"))
        .unwrap();
    assert!(line.1.chars().count() < 45, "{line:?}");
}

/// Edits to a set whose spanning heading is in a section give what a
/// fresh build gives (#1197).
#[test]
fn incremental_layout_of_a_set_with_sections_matches_a_fresh_build() {
    let head = "#heading(level: 1, class: \"wide\")[Wide heading]";
    let (mut world, source) = section_world(head, "");
    let mut text = source.clone();
    for (from, to) in [
        ("Paragraph 1:", "Paragraph one, longer than it was:"),
        ("Wide heading", "Wide heading, edited"),
        ("Paragraph 6:", "P6:"),
    ] {
        let start = text.find(from).unwrap();
        world
            .edit_source("main.fol", start..start + from.len(), to)
            .unwrap();
        text.replace_range(start..start + from.len(), to);
        let mut fresh = self::world(&text);
        fresh
            .set_source(
                "main.fsty",
                &format!("{SHEET}.wide {{ cols.span: true; }}\n.box {{ padding: 4pt; }}\n"),
            )
            .unwrap();
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {from:?}");
    }
}

/// A page reference to a heading late in a column set nested in another,
/// both breaking across pages, gives the page that sets the heading, not
/// the first page of the nested set: page references are found by the
/// locations the pages' fragments name (#1185).
#[test]
fn a_page_reference_into_a_nested_set_gives_the_page_that_sets_it() {
    let mut inner = String::new();
    for p in 0..36 {
        if p == 30 {
            inner.push_str("= The late heading <late>\n\n");
        }
        inner.push_str(&format!("Paragraph {p}: {}\n\n", prose(p + 1, 50)));
    }
    let main = format!(
        "#cols.set(class: \"two\")[\nOuter words. {}\n\n#cols.set(class: \"two\")[\n{inner}]\n]\n\n\
         The heading is on page REF #ref(<late>, form: \"page\") END.\n",
        prose(3, 30)
    );
    let world = world(&main);
    let pages = pages(&world);
    let texts: Vec<String> = pages.pages.iter().map(page_text).collect();
    let on = texts
        .iter()
        .position(|t| t.contains("The late heading"))
        .expect("the heading is set");
    assert!(on > 0, "the nested set breaks before the heading");
    let all = texts.concat();
    let start = all.find("REF").expect("the reference") + 3;
    let end = all[start..].find("END").unwrap() + start;
    let number: String = all[start..end]
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    assert_eq!(number, (on + 1).to_string(), "{}", &all[start..end]);
}

/// `break-before: column` inside a grid's cell in a set ends the column
/// there: in the middle of a row that may break, the row breaks there, and
/// at the start of a cell, the row starts the next column (#1185).
#[test]
fn a_column_break_inside_a_cell_ends_the_column() {
    let sheet =
        format!("{SHEET}.brk {{ break-before: column; }}\n.rows {{ row-breakable: true; }}\n");
    let make = |cell: &str| {
        // A set that goes on past its first page, which is not balanced.
        let rest: String = (0..30)
            .map(|p| format!("Paragraph {p}: {}\n\n", prose(p + 1, 60)))
            .collect();
        let main = format!(
            "#cols.set(class: \"two\")[\nFirst words.\n\n\
             #grid(class: \"rows\", column-tracks: (1fr, 1fr))[\n{cell}\n#cell[Beside.]\n]\n\n{rest}]\n"
        );
        let mut world = world(&main);
        world.set_source("main.fsty", &sheet).unwrap();
        world
    };
    // In the middle of a cell.
    let world = make("#cell[Before the break.\n\n#cols.set(class: \"brk\")[Broken off.]]");
    let pages = pages(&world);
    let (page, broken) = find(&pages, "Broken off.");
    let (_, first) = find(&pages, "First words.");
    assert_eq!(page, 0);
    assert!(broken.x > Abs::mm(74.0), "{broken:?}");
    assert!(
        (broken.y - first.y).to_pt().abs() < 0.01,
        "{broken:?} {first:?}"
    );
    let (_, before) = find(&pages, "Before the break.");
    assert!(before.x < Abs::mm(74.0), "{before:?}");
    // The cell beside it stays in the row's first part, level with what
    // comes before the break (#1206).
    let (on, beside) = find(&pages, "Beside.");
    assert_eq!(on, 0);
    assert!(
        (beside.y - before.y).to_pt().abs() < 0.01,
        "{beside:?} {before:?}"
    );
    // At the start of a later row's cell.
    let world = make(
        "#cell[The first row.]\n#cell[Its other cell.]\n\
         #cell[#cols.set(class: \"brk\")[Broken off.] More of it.]",
    );
    let laid = self::pages(&world);
    let (_, broken) = find(&laid, "Broken off.");
    let (_, row) = find(&laid, "The first row.");
    assert!(row.x < Abs::mm(74.0), "{row:?}");
    assert!(broken.x > Abs::mm(74.0), "{broken:?}");
    // A row that may not break makes no break inside it, and says so.
    let mut world = make("#cell[Before the break.\n\n#cols.set(class: \"brk\")[Broken off.]]");
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}.brk {{ break-before: column; }}\n"),
        )
        .unwrap();
    let laid = self::pages(&world);
    let (_, broken) = find(&laid, "Broken off.");
    assert!(broken.x < Abs::mm(74.0), "{broken:?}");
    assert!(
        diagnostics(&world)
            .iter()
            .any(|d| d.message.contains("asks for a column break inside a row")),
        "{:?}",
        diagnostics(&world)
    );
}

/// The pages list the paragraphs a set's child flow sets, whose lines they
/// number as the set's columns break them, so that the DOCX writer does not
/// read those numbers as the build's lines' (#1185).
#[test]
fn the_pages_list_the_paragraphs_a_set_sets() {
    let world = world(&document(6, "two"));
    let pages = pages(&world);
    let first = &pages.pages[0];
    assert!(!first.contained.is_empty());
    // The paragraph before the set is the body's.
    let body = first.lines.first().expect("a line").paragraph;
    assert!(!first.contained.contains(&body), "{:?}", first.contained);
    for p in &first.contained {
        assert!(first.lines.iter().any(|l| l.paragraph == *p), "{p}");
    }
    let plain = self::world(&document(6, "plain"));
    assert!(
        self::pages(&plain)
            .pages
            .iter()
            .all(|p| p.contained.is_empty())
    );
}

/// The pointer of the body of `page`, which the page cache shares between
/// builds where it keeps the page.
fn body_of(page: &Page) -> *const (Point, folio::FragmentItem) {
    let body = page
        .fragment
        .items
        .iter()
        .find_map(|(_, item)| match item {
            folio::FragmentItem::Group(body) => Some(body),
            _ => None,
        })
        .expect("a page holds its body");
    assert!(!body.items.is_empty(), "an empty page");
    body.items.as_ptr()
}

/// An edit late in a long column set lays out again only the pages from
/// the one it is on: the pages before it are found in the page cache by
/// the part of the child flow their layout read (#1195). The pages match
/// a fresh build's.
#[test]
fn an_edit_late_in_a_set_keeps_the_pages_before_it() {
    for (sheet, source, late) in [
        // A body set in columns by its page master (#1120).
        (
            format!("{SHEET}page {{ cols.count: 2; }}\n"),
            document(30, "plain"),
            27,
        ),
        // A long set in the body.
        (SHEET.to_string(), document(40, "two"), 37),
    ] {
        let make = |text: &str| {
            let mut world = world(text);
            world.set_source("main.fsty", &sheet).unwrap();
            world
        };
        let mut world = make(&source);
        let before = pages(&world);
        assert!(before.pages.len() >= 5, "{} pages", before.pages.len());
        // A capital made small in a late paragraph: its lines change.
        let at = source.find(&format!("Paragraph {late}:")).unwrap();
        world.edit_source("main.fol", at..at + 1, "p").unwrap();
        let after = pages(&world);
        let page = after
            .pages
            .iter()
            .position(|p| page_text(p).contains(&source[at + 1..at + 14]))
            .expect("the edited paragraph");
        assert!(page >= 3, "the edit is on page {page}");
        for i in 0..page.min(before.pages.len()) {
            assert_eq!(
                body_of(&before.pages[i]),
                body_of(&after.pages[i]),
                "page {i} was laid out again for an edit on page {page}"
            );
        }
        let mut text = source.clone();
        text.replace_range(at..at + 1, "p");
        assert_eq!(after.hashes, pages(&make(&text)).hashes);
    }
}

/// Edits a container's look-ahead sees far ahead of a page, such as a
/// late block that comes to span the set, give what a fresh build gives,
/// though the pages before them read only what the look-ahead tells of
/// that block (#1195).
#[test]
fn an_edit_the_look_ahead_sees_late_in_a_set_matches_a_fresh_build() {
    let sheet = format!("{SHEET}.wide {{ cols.span: true; }}\n");
    let source = document(40, "two");
    let make = |text: &str| {
        let mut world = world(text);
        world.set_source("main.fsty", &sheet).unwrap();
        world
    };
    let mut world = make(&source);
    let _ = pages(&world);
    let mut text = source.clone();
    let late = text.find("Paragraph 33:").unwrap();
    for (at, from, to) in [
        // The paragraph becomes a spanning block, then a plain one again.
        (late, "", "#cols.set(class: \"wide\")[Spanning. "),
        (late, "#cols.set(class: \"wide\")[Spanning. ", ""),
    ] {
        world
            .edit_source("main.fol", at..at + from.len(), to)
            .unwrap();
        text.replace_range(at..at + from.len(), to);
        if to.starts_with("#cols") {
            // Close the block at the end of the paragraph.
            let end = text[at..].find("\n\n").unwrap() + at;
            world.edit_source("main.fol", end..end, "]").unwrap();
            text.insert(end, ']');
        } else {
            let end = text[at..].find("]\n\n").unwrap() + at;
            world.edit_source("main.fol", end..end + 1, "").unwrap();
            text.remove(end);
        }
        let fresh = make(&text);
        assert_eq!(pages(&world).hashes, pages(&fresh).hashes, "after {to:?}");
        let all: String = pages(&world).pages.iter().map(page_text).collect();
        assert_eq!(all.contains("Spanning."), to.starts_with("#cols"));
    }
}

/// Edits to the notes of a set whose page lays it out again in less room
/// for them give what a fresh build gives: the page depends on what its
/// first layout of the set read too (#1195).
#[test]
fn edits_to_the_notes_of_a_set_laid_out_again_match_a_fresh_build() {
    let mut text = document(16, "two");
    for p in 0..16 {
        let at = format!("Paragraph {p}:");
        text = text.replace(
            &at,
            &format!("Paragraph {p}#footnote[Note {p}. {}]:", prose(p, 60)),
        );
    }
    let mut world = world(&text);
    let _ = pages(&world);
    for (p, words) in (0..16).map(|p| (p, if p % 2 == 0 { 4 } else { 110 })) {
        let start = text.find(&format!("Note {p}. ")).unwrap() + format!("Note {p}. ").len();
        let end = text[start..].find(']').unwrap() + start;
        let new = prose(p + words, words);
        world.edit_source("main.fol", start..end, &new).unwrap();
        text.replace_range(start..end, &new);
        let fresh = self::world(&text);
        assert_eq!(
            pages(&world).hashes,
            pages(&fresh).hashes,
            "after note {p} became {words} words"
        );
    }
}

/// A section that declares none of the container's properties is seen
/// through though one of them has an initial value in `em`, which
/// computes to a length on every block, at the section's own font size
/// too; one that declares it is a block of its own (#1204).
#[test]
fn a_section_is_seen_through_unless_it_declares_a_containers_property() {
    let wide = format!("#cols.set(class: \"wide\")[Spanning: {}]", prose(7, 40));
    // How many characters the first line of the block holds, with the
    // block spanning the set or not.
    let first_line = |rules: &str, span: bool| {
        let (mut world, _) = section_world("= Section", &wide);
        world
            .set_source(
                "main.fsty",
                &format!("{SHEET}.wide {{ cols.span: {span}; }}\n{rules}\n"),
            )
            .unwrap();
        let pages = pages(&world);
        let (page, _) = find(&pages, "Spanning:");
        let line = page_runs(&pages.pages[page])
            .into_iter()
            .find(|(_, t)| t.contains("Spanning:"))
            .unwrap();
        line.1.chars().count()
    };
    // Spanning, its lines are about twice as long as in a column.
    let spans = |rules: &str| first_line(rules, true) > first_line(rules, false) * 3 / 2;
    assert!(spans(""), "a section that declares nothing");
    assert!(
        spans("section { font-size: 14pt; }"),
        "at its own font size"
    );
    assert!(
        !spans("section { cols.indent: 2em; }"),
        "a section that declares it"
    );
}

/// A test component whose container sets a `cols.set` in two columns of
/// unequal widths, a third and the rest, through the frozen interface:
/// each call of `flow_into` takes the size of its own column (SPEC §3.3,
/// #1123).
mod unequal {
    use ecow::EcoVec;
    use folio_component::{
        Abs, ChildFlow, Component, ComponentManifest, ComponentName, ContainerDecl,
        ContainerResult, ContainerState, Declarations, Fragment, LayoutContainer, LayoutCx, Name,
        Point, PropertyDecl, PropertyType, Regions, Size, Target, Value,
    };

    /// The gap between the columns.
    pub(super) const GAP: Abs = Abs::pt(12.0);

    #[derive(Debug, Default)]
    pub(super) struct Unequal;

    impl Component for Unequal {
        fn manifest(&self) -> ComponentManifest {
            ComponentManifest::new(
                ComponentName::new("uneq").unwrap(),
                semver::Version::new(0, 0, 0),
                [Target::Pdf],
            )
        }

        fn declarations(&self) -> Declarations {
            let mut declarations = Declarations::new();
            declarations.properties = EcoVec::from([PropertyDecl::new(
                Name::new("on").unwrap(),
                PropertyType::Bool,
                Value::Bool(false),
            )]);
            declarations.containers = EcoVec::from([ContainerDecl::new(
                Name::new("columns").unwrap(),
                Name::new("on").unwrap(),
            )]);
            declarations
        }

        fn layout_container(&self, name: &str) -> Option<&dyn LayoutContainer> {
            (name == "columns").then_some(self as &dyn LayoutContainer)
        }
    }

    impl LayoutContainer for Unequal {
        fn layout(
            &self,
            flow: &ChildFlow,
            regions: &Regions,
            resume: Option<&ContainerState>,
            cx: &mut dyn LayoutCx,
        ) -> ContainerResult {
            let width = regions.size.width;
            let first = (width - GAP) / 3.0;
            let widths = [first, width - GAP - first];
            let mut at = resume.and_then(|s| s.positions.first().cloned());
            let mut fragment =
                Fragment::new(Size::new(width, Abs::zero())).with_location(flow.location);
            let mut x = Abs::zero();
            for (i, w) in widths.into_iter().enumerate() {
                let force = regions.must_progress && i == 0;
                let piece =
                    cx.flow_into(flow, at.as_ref(), Size::new(w, regions.size.height), force);
                if piece.empty {
                    if fragment.items.is_empty() {
                        return ContainerResult::NoFit;
                    }
                    break;
                }
                fragment.size.height = fragment.size.height.max(piece.fragment.size.height);
                fragment.push_fragment(Point::new(x, Abs::zero()), piece.fragment);
                x += w + GAP;
                at = piece.next;
                if at.is_none() {
                    return ContainerResult::Done(fragment);
                }
            }
            match at {
                Some(next) => ContainerResult::Break {
                    fragment,
                    resume: ContainerState::new(EcoVec::from([next]), EcoVec::new()),
                },
                None => ContainerResult::Done(fragment),
            }
        }
    }
}

/// Columns of unequal widths need nothing more of the interface than a
/// size per region: the narrow first column and the wide second each hold
/// lines broken at their own width (SPEC §3.3, #1123).
#[test]
fn a_container_sets_columns_of_unequal_widths() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                    [components]\ncols = { version = \"0.0.0\" }\nuneq = { version = \"0.0.0\" }\n";
    let mut registry = Registry::new();
    registry.register(Columns::new(false)).unwrap();
    registry.register(unequal::Unequal).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(manifest, None)
        .unwrap();
    world
        .set_source("main.fsty", &format!("{SHEET}.uneq {{ uneq.on: true; }}\n"))
        .unwrap();
    world.set_source("main.fol", &document(30, "uneq")).unwrap();
    let pages = pages(&world);
    assert!(pages.pages.len() > 1, "the set breaks across pages");
    // The body is 118mm wide from 15mm: the first column a third of it less
    // the gap, the second the rest.
    let body = Abs::mm(118.0);
    let left = Abs::mm(15.0);
    let first = (body - unequal::GAP) / 3.0;
    let second_x = left + first + unequal::GAP;
    let runs = page_runs(&pages.pages[1]);
    let at = |x: Abs| {
        runs.iter()
            .filter(|(p, _)| (p.x - x).to_pt().abs() < 0.5)
            .map(|(_, t)| t.chars().count())
            .max()
            .unwrap_or(0)
    };
    let (narrow, wide) = (at(left), at(second_x));
    assert!(narrow > 0 && wide > 0, "{runs:?}");
    // The wide column's lines are about twice as long.
    assert!(wide > narrow * 3 / 2, "{narrow} {wide}");
    assert!(
        diagnostics(&world)
            .iter()
            .all(|d| d.severity != Severity::Error),
        "{:?}",
        diagnostics(&world)
    );
}
