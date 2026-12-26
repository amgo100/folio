//! What a page break inside a block costs (`break-cost`, SPEC §7.1,
//! D-2102-1): against how empty the page before it is left, added up over
//! nested blocks, and below the constraints of `keep-*` and `breakable`.

use folio::complete;
use folio::{BuildKey, Diagnostic, Name, ReportItem, Severity, Target, World};

/// A5 with 15mm margins, its paragraphs without spaces between them, so
/// that every page holds as many one-line paragraphs.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                    paragraph { leading: 8pt; space-before: 0pt; space-after: 0pt; \
                    widows: 1; orphans: 1; }\n";

/// Blocks to nest, without a look of their own.
const BLOCKS: &str = "#element outer()\n#element inner()\n\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                    edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                    styles = [\"styles/main.fsty\"]\n\n[variants.main]\ntargets = [\"pdf\", \"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    let sheet = format!("{PAGE}{style}");
    world.set_source("styles/main.fsty", &sheet).unwrap();
    let text = format!("{BLOCKS}{text}");
    world.set_source("main.fol", &text).unwrap();
    world
}

fn main() -> Option<Name> {
    Some(Name::new("main").unwrap())
}

/// Every diagnostic of the build, the detailed ones of layout included.
fn diagnostics(world: &World) -> Vec<Diagnostic> {
    let compiled = folio::compile(world, Target::Pdf, main().as_ref()).unwrap();
    compiled.diagnostics.to_vec()
}

/// How many lines each page has.
fn lines_of(world: &World) -> Vec<usize> {
    let errors = |d: &Diagnostic| d.severity == Severity::Error;
    let found = diagnostics(world);
    assert!(!found.iter().any(errors), "{found:?}");
    let pages = folio::pages(world, Target::Pdf, main().as_ref())
        .unwrap()
        .unwrap();
    pages.pages.iter().map(|p| p.lines.len()).collect()
}

fn lines(name: &str, n: usize) -> String {
    (0..n).map(|i| format!("{name} {i}.\n\n")).collect()
}

/// How many one-line paragraphs a page holds.
fn capacity() -> usize {
    lines_of(&world("", &lines("Line", 90)))[0]
}

/// The most lines a page may miss for less than `cost`: an empty page
/// costs 1000, and one `e` of its height empty `e * e` of that.
fn missing(page: usize, cost: f64) -> usize {
    ((cost / 1000.0).sqrt() * page as f64).floor() as usize
}

/// A page with `left` lines left, then `body`, a block longer than that.
fn after(page: usize, left: usize, body: &str) -> String {
    format!("{}{body}", lines("Before", page - left))
}

#[test]
fn a_block_moves_where_that_costs_less_than_breaking_it() {
    let page = capacity();
    let most = missing(page, 60.0);
    assert!(most > 2, "{page} lines a page");
    let source = |left: usize| {
        let body = format!("#outer[\n{}]\n", lines("Inside", left + 3));
        after(page, left, &body)
    };
    let costs = "outer { break-cost: 60; }\n";
    // The page it leaves is empty enough to cost less than the break.
    assert_eq!(
        lines_of(&world(costs, &source(most - 1)))[0],
        page - most + 1
    );
    // It would leave a page emptier than its break costs.
    assert_eq!(lines_of(&world(costs, &source(most + 2)))[0], page);
    // Without a cost it breaks wherever the page ends.
    for style in ["", "outer { break-cost: 0; }\n"] {
        assert_eq!(lines_of(&world(style, &source(most - 1)))[0], page);
    }
}

#[test]
fn nested_costs_add_up() {
    let page = capacity();
    // Too much to leave empty for one of them, but not for both.
    let left = missing(page, 100.0) + 2;
    assert!(left < missing(page, 200.0), "{page} lines a page");
    let body = format!("#outer[\n#inner[\n{}]\n]\n", lines("Inside", left + 3));
    let source = after(page, left, &body);
    let first = |style: &str| lines_of(&world(style, &source))[0];
    assert_eq!(first("outer { break-cost: 100; }\n"), page);
    assert_eq!(first("inner { break-cost: 100; }\n"), page);
    assert_eq!(first("outer, inner { break-cost: 100; }\n"), page - left);
}

#[test]
fn a_page_ends_between_two_inner_blocks_rather_than_inside_one() {
    let page = capacity();
    // The outer block starts the document, so a page ends in it whatever
    // that costs; three lines before the foot of the page a second inner
    // block starts.
    let body = format!(
        "#outer[\n#inner[\n{}]\n\n#inner[\n{}]\n]\n",
        lines("First", page - 3),
        lines("Second", 8)
    );
    let costs = "outer { break-cost: 80; }\ninner { break-cost: 40; }\n";
    assert_eq!(lines_of(&world(costs, &body)), [page - 3, 8]);
    assert_eq!(
        lines_of(&world("outer { break-cost: 80; }\n", &body)),
        [page, 5]
    );
}

#[test]
fn a_break_at_the_edge_of_a_block_is_free() {
    let page = capacity();
    let costs = "outer { break-cost: 1000; }\n";
    // The block ends exactly at the foot of the page.
    let ends = format!("#outer[\n{}]\n\n{}", lines("Inside", 4), lines("After", 3));
    assert_eq!(lines_of(&world(costs, &after(page, 4, &ends))), [page, 3]);
    // It starts exactly at the top of the next.
    let starts = format!("#outer[\n{}]\n", lines("Inside", 4));
    assert_eq!(lines_of(&world(costs, &after(page, 0, &starts))), [page, 4]);
}

#[test]
fn a_block_taller_than_a_page_breaks_without_a_warning() {
    let page = capacity();
    let costs = "outer { break-cost: 1000; }\n";
    let body = format!("#outer[\n{}]\n", lines("Inside", 2 * page + 3));
    // Each page alone, it starts the next page and then fills each.
    let forward = format!("{costs}page {{ page-breaks: forward; }}\n");
    let found = world(&forward, &after(page, 5, &body));
    assert_eq!(lines_of(&found), [page - 5, page, page, 3]);
    assert!(diagnostics(&found).is_empty(), "{:?}", diagnostics(&found));
    // It breaks twice either way, so with the pages ahead in sight it
    // starts at once, and takes a page less.
    let found = world(costs, &after(page, 5, &body));
    assert_eq!(lines_of(&found), [page, page, page - 2]);
    assert!(diagnostics(&found).is_empty(), "{:?}", diagnostics(&found));
}

#[test]
fn widows_are_still_avoided_inside_a_block() {
    let page = capacity();
    // One paragraph a line longer than the page, in a block that must
    // break: not before its last line.
    let long: Vec<String> = (0..=page).map(|i| format!("Line {i}")).collect();
    let body = format!("#outer[\n{}\n]\n", long.join(" \\\n"));
    let style = "outer { break-cost: 100; }\nparagraph { widows: 2; }\n";
    assert_eq!(lines_of(&world(style, &body)), [page - 1, 2]);
}

#[test]
fn costs_never_outrank_a_keep() {
    let page = capacity();
    // Twelve blocks inside each other cost more together than a keep, and
    // the break before them parts a kept block from what follows it.
    let mut body = lines("Inside", page + 2);
    for _ in 0..12 {
        body = format!("#inner[\n{body}]\n");
    }
    let source = format!("#outer[Kept with the next.]\n\n{body}");
    let style = "outer { keep-with-next: true; }\ninner { break-cost: 1000; }\n";
    let found = world(style, &source);
    assert_eq!(lines_of(&found), [page, 3]);
    assert!(diagnostics(&found).is_empty(), "{:?}", diagnostics(&found));
}

#[test]
fn a_table_takes_the_cost_only_where_a_rule_gives_it_one() {
    let page = capacity();
    let table = |rows: usize| -> String {
        let rows: String = (0..rows).map(|i| format!("| {i} | x |\n")).collect();
        format!("#grid(column-tracks: 2)[\n{rows}]\n")
    };
    let cells = "cell { padding: 0pt; }\ngrid { border: none; space-before: 0pt; }\n";
    let source = after(page, 4, &format!("#outer[\n{}]\n", table(10)));
    let first = |style: &str| lines_of(&world(&format!("{cells}{style}"), &source))[0];
    // Two cells a row, each a line.
    assert!(first("") > page - 4);
    assert!(first("inner { break-cost: 1000; }\n") > page - 4);
    assert_eq!(first("grid { break-cost: 1000; }\n"), page - 4);
    assert_eq!(first("outer { break-cost: 1000; }\n"), page - 4);
}

#[test]
fn a_block_in_a_row_that_may_break_counts() {
    let page = capacity();
    let source = format!(
        "#grid(column-tracks: 2)[\n#cell[a]\n#cell[\n{}#inner[\n{}]\n]\n]\n",
        lines("First", page - 5),
        lines("Second", 8)
    );
    let row = "cell { padding: 0pt; }\ngrid { row-breakable: true; }\n";
    let pages = |style: &str| lines_of(&world(&format!("{row}{style}"), &source));
    assert_eq!(pages("inner { break-cost: 1000; }\n").last(), Some(&8));
    assert_ne!(pages("").last(), Some(&8));
}

#[test]
fn ruled_lines_that_may_break_count_too() {
    let page = capacity();
    let ruled = "outer { rule-lines: 8; rule-spacing: 20pt; rule-breakable: true; }\n";
    let source = after(page, 6, "#outer[Write here.]\n\nAfter.\n");
    let first = |style: &str| lines_of(&world(&format!("{ruled}{style}"), &source))[0];
    assert_eq!(first(""), page - 5);
    assert_eq!(first("outer { break-cost: 1000; }\n"), page - 6);
}

#[test]
fn hidden_content_breaks_where_it_would_shown() {
    let page = capacity();
    let body = format!("#outer[\n#inner[\n{}]\n]\n\nAfter.\n", lines("Inside", 8));
    let source = after(page, 4, &body);
    let last = |style: &str| {
        let found = lines_of(&world(style, &source));
        (found.len(), found[0])
    };
    let costs = "inner { break-cost: 1000; }\n";
    assert_eq!(last(costs), (2, page - 4));
    assert_eq!(
        last(&format!("{costs}outer {{ display: hidden; }}\n")),
        (2, page - 4)
    );
    // What follows it stands as far down the second page as where it is
    // shown.
    let foot = |style: &str| {
        let world = world(style, &source);
        let pages = folio::pages(&world, Target::Pdf, main().as_ref())
            .unwrap()
            .unwrap();
        pages.pages[1].baselines.last().copied().unwrap().to_pt()
    };
    let hidden = format!("{costs}outer {{ display: hidden; }}\n");
    assert!((foot(costs) - foot(&hidden)).abs() < 0.01);
}

#[test]
fn a_block_moves_to_the_next_column() {
    let page = capacity();
    let source = format!(
        "#outer[\n{}#inner[\n{}]\n]\n",
        lines("First", page - 3),
        lines("Second", 8)
    );
    // The last baseline of the first column, against that of the second.
    let columns = "outer { columns: 2; column-fill: auto; }\n";
    let foot = |style: &str| {
        let world = world(&format!("{columns}{style}"), &source);
        assert_eq!(lines_of(&world).len(), 1);
        let pages = folio::pages(&world, Target::Pdf, main().as_ref())
            .unwrap()
            .unwrap();
        let baselines = pages.pages[0].baselines.iter().map(|b| b.to_pt());
        baselines.fold(0.0, f64::max)
    };
    assert!(foot("inner { break-cost: 1000; }\n") < foot("") - 10.0);
}

#[test]
fn a_cost_is_a_number_up_to_an_empty_page() {
    for (value, said) in [
        ("-1", "`break-cost` is at least 0"),
        ("1001", "at most 1000"),
        ("40%", "break-cost"),
    ] {
        let world = world(&format!("outer {{ break-cost: {value}; }}\n"), "Text.\n");
        let found = diagnostics(&world);
        assert!(
            found.iter().any(|d| d.message.contains(said)),
            "{value}: {found:?}"
        );
    }
}

#[test]
fn stylesheets_complete_it() {
    let mut world = world("", "Text.\n");
    let text = "outer { break-c";
    world.set_source("styles/main.fsty", text).unwrap();
    let found = complete::complete(&world, "styles/main.fsty", text.len()).unwrap();
    assert!(found.items.iter().any(|i| i.label == "break-cost"));
}

#[test]
fn word_has_no_cost_and_the_export_report_says_so() {
    let source = "#outer[One.]\n\n#outer[Two.]\n\n#inner[Three.]\n";
    let reported = |style: &str| -> Vec<String> {
        let key = BuildKey {
            variant: main(),
            version: None,
            target: Target::Docx,
        };
        let reports = folio::export_report(&world(style, source), [key]).unwrap();
        let items = reports[0].items.iter();
        items
            .filter_map(|item| match &item.item {
                ReportItem::Unsupported {
                    property, element, ..
                } if property == "break-cost" => Some(element.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(reported("outer { break-cost: 40; }\n"), ["project.outer"]);
    assert!(reported("").is_empty());
}
