//! Blocks to be seen on one spread (`keep-on-spread`, SPEC §7.1, D-1340-1):
//! the penalty of a page break that parts two spreads inside one, the
//! warning at a block that crosses spreads, and the page cache.

use folio::{Diagnostic, Pages, Severity, Target, Text, World};

/// A5 with 15mm margins, its paragraphs without spaces between them.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                    paragraph { leading: 8pt; space-before: 0pt; space-after: 0pt; \
                    widows: 1; orphans: 1; }\n\
                    figure { placement: here; }\n";
const TWO: &str = "page { sides: two; }\n";
const KEEP: &str = "section { keep-on-spread: true; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    let sheet = format!("{PAGE}{style}");
    world.set_source("styles/main.fsty", &sheet).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

fn text(world: &World) -> Text {
    folio::text(world, Target::Pdf, None).unwrap().unwrap()
}

fn crossings(world: &World) -> Vec<Diagnostic> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let errors = |d: &&Diagnostic| d.severity == Severity::Error;
    assert_eq!(compiled.diagnostics.iter().find(errors), None);
    let all = compiled.diagnostics.iter();
    all.filter(|d| d.code.as_deref() == Some("crosses-spread"))
        .cloned()
        .collect()
}

/// The page, from 1, of the first line that starts with `start`.
fn page_of(world: &World, start: &str) -> usize {
    let text = text(world);
    let starts = |p: usize| text.paragraphs[p].shaped.text().starts_with(start);
    let mut pages = pages(world).pages.into_iter();
    let at = pages.position(|p| p.lines.iter().any(|l| starts(l.paragraph)));
    at.unwrap() + 1
}

/// The page, from 1, and the baseline of the first line that starts with
/// `start`, which stands last on its page.
fn page_and_line(world: &World, start: &str) -> (usize, folio::Abs) {
    let page = page_of(world, start);
    let last = pages(world).pages[page - 1].baselines.last().copied();
    (page, last.unwrap())
}

fn lines(name: &str, n: usize) -> String {
    (0..n).map(|i| format!("{name} {i}.\n\n")).collect()
}

/// How many one-line paragraphs a page holds.
fn capacity() -> usize {
    pages(&world("", &lines("Line", 90))).pages[0].lines.len()
}

/// `before` lines, a section of `long` lines, and lines after it.
fn document(before: usize, long: usize) -> String {
    let (before, long) = (lines("Before", before), lines("Inside", long));
    format!("{before}#section[\n{long}]\n\nAfter.\n")
}

#[test]
fn a_block_moves_past_the_break_between_spreads() {
    let page = capacity();
    // It would start half-way down page 1, a right-hand page, and end on
    // page 2: it starts page 2 and has a spread to itself.
    let source = document(page / 2, page + page / 2);
    let kept = world(&format!("{TWO}{KEEP}"), &source);
    assert_eq!(page_of(&kept, "Inside 0."), 2);
    assert_eq!(
        page_of(&kept, &format!("Inside {}.", page + page / 2 - 1)),
        3
    );
    assert!(crossings(&kept).is_empty());
    // Without the property, and in a one-sided document, whose pages have
    // no spreads, it stays where it falls, and nothing is said.
    for style in [TWO, KEEP] {
        let plain = world(style, &source);
        assert_eq!(page_of(&plain, "Inside 0."), 1);
        assert!(crossings(&plain).is_empty());
    }
}

#[test]
fn a_block_may_break_inside_its_spread() {
    let page = capacity();
    // From half-way down page 2 to page 3.
    let world = world(&format!("{TWO}{KEEP}"), &document(page + page / 2, page));
    assert_eq!(page_of(&world, "Inside 0."), 2);
    assert_eq!(page_of(&world, &format!("Inside {}.", page - 1)), 3);
    assert!(crossings(&world).is_empty());
}

#[test]
fn a_block_that_crosses_spreads_is_a_warning_at_it() {
    let page = capacity();
    let source = document(page + page / 2, 2 * page);
    let world = world(&format!("{TWO}{KEEP}"), &source);
    let found = crossings(&world);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(
        found[0].message,
        "this block runs from page 2 to page 4, which are not on one spread, despite \
         `keep-on-spread`"
    );
    assert!(found[0].hints[0].contains("`break-before: even-page`"));
    let location = folio::diag::resolve(&world, &found[0]).location.unwrap();
    let line = source[..source.find("#section").unwrap()].lines().count() + 1;
    assert_eq!(location.start.line, line);
}

#[test]
fn a_block_longer_than_a_spread_is_told_to_be_shorter() {
    let page = capacity();
    let style = format!("{TWO}{KEEP}section {{ break-before: even-page; }}\n");
    let found = crossings(&world(&style, &document(1, 2 * page + 2)));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("from page 2 to page 4"));
    assert_eq!(
        found[0].hints[0],
        "it does not fit on two facing pages: shorten it"
    );
}

#[test]
fn a_page_break_asked_for_inside_a_block_crosses_too() {
    let source = "#section[\nInside.\n\n#figure(class: \"new\")[Overleaf.]\n]\n";
    let style = format!("{TWO}{KEEP}.new {{ break-before: page; }}\n");
    let found = crossings(&world(&style, source));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("from page 1 to page 2"));
}

#[test]
fn a_figure_that_floats_overleaf_crosses_too() {
    let page = capacity();
    let body = lines("Graph", page / 2);
    let source = format!(
        "{}#section[\nRead the graph.\n\n#figure[\n{body}]\n]\n",
        lines("Before", page * 3 / 4)
    );
    let style = format!("{TWO}{KEEP}figure {{ placement: top; max-floats-top: 1; }}\n");
    let world = world(&style, &source);
    let found = crossings(&world);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("from page 1 to page 2"));
}

#[test]
fn a_part_with_the_property_answers_for_its_own_content() {
    let page = capacity();
    let sheet = "figure { keep-together: false; }\n\
                 figure > caption { keep-on-spread: true; }\n";
    let sheet = format!("{TWO}{sheet}");
    // The figure runs from page 1 to page 2, its caption all on page 2.
    let source = format!("#figure[\n{}][Caption.]\n", lines("Row", page + 3));
    let short = world(&sheet, &source);
    assert_eq!(page_of(&short, "Row 0."), 1);
    assert_eq!(page_of(&short, "Caption."), 2);
    assert!(crossings(&short).is_empty());
    // And with the caption the longer of the two.
    let source = format!("#figure[Row.][{}]\n", "Caption words. ".repeat(page * 12));
    assert_eq!(crossings(&world(&sheet, &source)).len(), 1);
}

#[test]
fn hidden_content_keeps_to_a_spread_as_shown_content_does() {
    let page = capacity();
    let answer = "#figure(class: \"answer\")[\nLead.\n\n#section[\n";
    let source = format!(
        "{}{answer}{}]\n]\n\nAfter.\n",
        lines("Before", page / 2),
        lines("Inside", page * 3 / 4)
    );
    let after = |display: &str| {
        let style = format!("{TWO}{KEEP}figure.answer {{ display: {display}; }}\n");
        page_and_line(&world(&style, &source), "After.")
    };
    assert_eq!(after("block").0, 2);
    assert_eq!(after("block"), after("hidden"));
    // Shown, the section is whole on page 2: the text after it stands
    // lower there than where it breaks.
    let plain = world(TWO, &source);
    assert_ne!(page_and_line(&plain, "After."), after("block"));
}

#[test]
fn an_edit_that_moves_a_block_to_the_other_side_lays_it_out_again() {
    let page = capacity();
    let style = format!("{TWO}{KEEP}.new {{ break-before: page; }}\n");
    // Each page's content stays the same as a page is added before it, but
    // a right-hand page becomes a left-hand one.
    let tail = document(page / 2, page).replace("Before 0.", "#figure(class: \"new\")[Start.]");
    let source = |pages: usize| {
        let mut out = String::from("Cover.\n\n");
        for i in 0..pages {
            out.push_str(&format!("#figure(class: \"new\")[Extra {i}.]\n\n"));
        }
        out + &tail
    };
    let mut edited = world(&style, &source(0));
    let _ = pages(&edited);
    for n in [1, 0, 2, 1] {
        edited.set_source("main.fol", &source(n)).unwrap();
        let fresh = world(&style, &source(n));
        assert_eq!(pages(&edited).hashes, pages(&fresh).hashes, "{n} pages");
        let start = n + 2;
        let first = page_of(&edited, "Inside 0.");
        assert_eq!(first, if start % 2 == 0 { start } else { start + 1 });
        assert!(crossings(&edited).is_empty());
    }
}

#[test]
fn a_table_moves_past_the_break_too() {
    let page = capacity();
    let rows: String = (0..page).map(|i| format!("| {i} | x |\n")).collect();
    let before = lines("Before", page / 2);
    let source = format!("{before}#grid(column-tracks: 2)[\n{rows}]\n\nAfter.\n");
    let kept = format!("{TWO}grid {{ keep-on-spread: true; }}\n");
    let found = world(&kept, &source);
    let first = pages(&found).pages[0].lines.len();
    assert_eq!(first, page / 2, "the table starts the next page");
    assert!(crossings(&found).is_empty());
}
