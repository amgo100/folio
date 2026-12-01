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

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ecow::EcoVec;
use folio::{Diagnostic, Page, Pages, Registry, Severity, World};
use folio_component::{
    Abs, Body, ChildFlow, Component, ComponentManifest, ComponentName, ContainerDecl,
    ContainerResult, ContainerState, ContentKind, Declarations, ElementKind, ElementSchema,
    FlowPosition, Fragment, LayoutContainer, LayoutCx, Name, Point, PropertyDecl, PropertyType,
    Regions, Size, Target, Value,
};

/// The most columns a set has.
const MAX_COLUMNS: i64 = 16;

/// The gap between columns where `cols.gap` gives none.
const GAP: Abs = Abs::pt(12.0);

/// The component: register it in a world's registry to lay out columns.
/// With `broken` set, its container places nothing in any region, as a
/// faulty component might.
#[derive(Default)]
struct Columns {
    set: ColumnSet,
}

/// The column set container.
#[derive(Default)]
struct ColumnSet {
    broken: Arc<AtomicBool>,
}

fn name(text: &str) -> Name {
    Name::new(text).expect("a valid name")
}

impl Component for Columns {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("cols").expect("a valid component name"),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut set = ElementSchema::new(name("set"), ElementKind::Block);
        set.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([set]);
        declarations.properties = EcoVec::from([
            PropertyDecl::new(name("count"), PropertyType::Int, Value::Int(1)),
            PropertyDecl::new(name("gap"), PropertyType::Length, Value::Length(GAP)),
            PropertyDecl::new(name("per-column"), PropertyType::Bool, Value::Bool(false)),
        ]);
        declarations.containers =
            EcoVec::from([ContainerDecl::new(name("columns"), name("count"))]);
        declarations
    }

    fn layout_container(&self, name: &str) -> Option<&dyn LayoutContainer> {
        (name == "columns").then_some(&self.set as &dyn LayoutContainer)
    }
}

impl LayoutContainer for ColumnSet {
    fn layout(
        &self,
        flow: &ChildFlow,
        regions: &Regions,
        resume: Option<&ContainerState>,
        cx: &mut dyn LayoutCx,
    ) -> ContainerResult {
        if self.broken.load(Ordering::SeqCst) {
            return ContainerResult::NoFit;
        }
        let count = match flow.trigger {
            Value::Int(n) => n.clamp(1, MAX_COLUMNS),
            _ => 1,
        };
        // Notes under each column, as `footnote-columns: per-column` asks.
        if matches!(cx.value(flow, "per-column"), Some(Value::Bool(true))) {
            cx.notes_in_regions();
        }
        let gap = match cx.value(flow, "gap") {
            Some(Value::Length(gap)) => gap.max(Abs::zero()),
            _ => GAP,
        };
        let width = regions.size.width;
        let column = ((width - gap * (count - 1) as f64) / count as f64).max(Abs::zero());
        let at = resume.and_then(|r| r.positions.first().cloned());
        let fill = |cx: &mut dyn LayoutCx, height: Abs| {
            fill(
                cx,
                flow,
                at.clone(),
                (count, column, gap, width),
                height,
                regions.must_progress,
            )
        };
        let Some((fragment, next)) = fill(cx, regions.size.height) else {
            return ContainerResult::NoFit;
        };
        if let Some(next) = next {
            return ContainerResult::Break {
                fragment,
                resume: ContainerState::new(EcoVec::from([next]), EcoVec::new()),
            };
        }
        // A set that ends in the region is balanced: its columns as short
        // as they can be while they still hold it all.
        let (mut low, mut high, mut best) = (Abs::zero(), fragment.size.height, fragment);
        while (high - low).to_pt() > 1.0 && count > 1 {
            let mid = (low + high) / 2.0;
            match fill(cx, mid) {
                Some((fragment, None)) => {
                    high = mid;
                    best = fragment;
                }
                _ => low = mid,
            }
        }
        ContainerResult::Done(best)
    }
}

/// Fills `count` columns `column` wide and `gap` apart, in a region
/// `width` wide, each `height` tall, from `at`: the set's fragment and
/// where the flow continues, or `None` when not even the first column
/// takes anything.
fn fill(
    cx: &mut dyn LayoutCx,
    flow: &ChildFlow,
    mut at: Option<FlowPosition>,
    (count, column, gap, width): (i64, Abs, Abs, Abs),
    height: Abs,
    must: bool,
) -> Option<(Fragment, Option<FlowPosition>)> {
    let mut fragment = Fragment::new(Size::new(width, Abs::zero())).with_location(flow.location);
    let mut tallest = Abs::zero();
    for i in 0..count {
        let piece = cx.flow_into(flow, at.as_ref(), Size::new(column, height), must && i == 0);
        if piece.empty {
            if i == 0 {
                return None;
            }
            break;
        }
        if i == 0 {
            fragment.first_baseline = piece.fragment.first_baseline;
            fragment.last_baseline = piece.fragment.last_baseline;
        }
        tallest = tallest.max(piece.fragment.size.height);
        let x = (column + gap) * i as f64;
        fragment.push_fragment(Point::new(x, Abs::zero()), piece.fragment);
        at = piece.next;
        if at.is_none() {
            break;
        }
    }
    fragment.size.height = tallest;
    Some((fragment, at))
}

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
    let columns = Columns::default();
    columns.set.broken.store(broken, Ordering::SeqCst);
    registry.register(columns).unwrap();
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
