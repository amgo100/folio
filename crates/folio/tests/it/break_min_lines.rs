//! The fewest lines of a block that a page break leaves on either side
//! (`break-min-lines`, SPEC §7.1, D-2216-1): counted over all its
//! paragraphs, and a constraint as `widows` and `orphans` are.

use folio::{BuildKey, Diagnostic, Name, ReportItem, Severity, Target, World};

/// A5 with 15mm margins, its paragraphs without spaces between them, so
/// that every page holds as many one-line paragraphs.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; leading: 8pt; }\n\
                    paragraph { space-before: 0pt; space-after: 0pt; \
                    widows: 1; orphans: 1; }\n";

const THREE: &str = "box { break-min-lines: 3; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                    edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                    styles = [\"styles/main.fsty\"]\n\n[variants.main]\ntargets = [\"pdf\", \"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    let sheet = format!("{PAGE}{style}");
    world.set_source("styles/main.fsty", &sheet).unwrap();
    let text = format!("#element box()\n#element inner()\n\n{text}");
    world.set_source("main.fol", &text).unwrap();
    world
}

fn main() -> Option<Name> {
    Some(Name::new("main").unwrap())
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    let compiled = folio::compile(world, Target::Pdf, main().as_ref()).unwrap();
    compiled.diagnostics.to_vec()
}

/// How many lines each page has.
fn lines_of(style: &str, text: &str) -> Vec<usize> {
    let world = world(style, text);
    let found = diagnostics(&world);
    let errors = |d: &Diagnostic| d.severity == Severity::Error;
    assert!(!found.iter().any(errors), "{found:?}");
    let pages = folio::pages(&world, Target::Pdf, main().as_ref())
        .unwrap()
        .unwrap();
    pages.pages.iter().map(|p| p.lines.len()).collect()
}

/// The lowest baseline of page `index`.
fn foot(style: &str, text: &str, index: usize) -> f64 {
    let pages = folio::pages(&world(style, text), Target::Pdf, main().as_ref())
        .unwrap()
        .unwrap();
    let baselines = pages.pages[index].baselines.iter().map(|b| b.to_pt());
    baselines.fold(0.0, f64::max)
}

fn lines(name: &str, n: usize) -> String {
    (0..n).map(|i| format!("{name} {i}.\n\n")).collect()
}

/// How many one-line paragraphs a page holds.
fn capacity() -> usize {
    lines_of("", &lines("Line", 90))[0]
}

/// A page with `left` lines left, then a box of `n` one-line paragraphs.
fn after(page: usize, left: usize, n: usize) -> String {
    let before = lines("Before", page - left);
    format!("{before}#box[\n{}]\n", lines("Inside", n))
}

#[test]
fn a_page_ends_with_enough_lines_of_a_box_or_none() {
    let page = capacity();
    for left in 1..=5 {
        let text = after(page, left, 10);
        assert_eq!(lines_of("", &text)[0], page, "{left} left");
        let first = if left < 3 { page - left } else { page };
        assert_eq!(lines_of(THREE, &text)[0], first, "{left} left");
    }
    // One line on either side is what every break leaves.
    let one = "box { break-min-lines: 1; }\n";
    assert_eq!(lines_of(one, &after(page, 1, 10))[0], page);
}

#[test]
fn the_next_page_starts_with_enough_lines_of_a_box() {
    let page = capacity();
    for over in 1..=4 {
        let text = after(page, 8, 8 + over);
        assert_eq!(lines_of("", &text), [page, over]);
        assert_eq!(
            lines_of(THREE, &text),
            [page - 3usize.saturating_sub(over), over.max(3)],
            "{over} over"
        );
    }
}

#[test]
fn a_box_too_short_to_break_stays_whole() {
    let page = capacity();
    assert_eq!(lines_of(THREE, &after(page, 4, 5)), [page - 4, 5]);
    assert_eq!(lines_of(THREE, &after(page, 4, 7)), [page, 3]);
}

#[test]
fn lines_count_over_paragraphs_and_the_blocks_inside() {
    let page = capacity();
    let long = "Words that go on for a few lines of the box. ".repeat(12);
    // Two lines of the box stand above the paragraph, so one of its own is
    // enough; without them, three are.
    let text = |above: usize, left: usize| {
        let before = lines("Before", page - left);
        let inside = lines("Title", above);
        format!("{before}#box[\n{inside}#inner[\n{long}\n]\n]\n")
    };
    assert_eq!(lines_of(THREE, &text(2, 3))[0], page);
    assert_eq!(lines_of(THREE, &text(2, 2))[0], page - 2);
    assert_eq!(lines_of(THREE, &text(0, 2))[0], page - 2);
    assert_eq!(lines_of(THREE, &text(0, 3))[0], page);
    // The lines below it count too: the page ends with all but one of the
    // paragraph's lines, or all but two.
    let own = lines_of("", &format!("#box[\n{long}\n]\n"))[0];
    let ends = |below: usize| {
        let before = lines("Before", page - own + 1);
        let text = format!("{before}#box[\n{long}\n\n{}]\n", lines("End", below));
        lines_of(THREE, &text)[0]
    };
    assert_eq!(ends(2), page);
    assert_eq!(ends(1), page - 1);
    assert_eq!(ends(0), page - 2);
}

#[test]
fn something_tall_counts_as_the_lines_it_takes_the_place_of() {
    let page = capacity();
    let text = |height: &str| {
        let before = lines("Before", page - 6);
        let inside = lines("Inside", 12);
        let style = format!("{THREE}inner {{ min-height: {height}; }}\n");
        let text = format!("{before}#box[\nTitle.\n\n#inner[]\n\n{inside}]\n");
        (style, text)
    };
    // Room for the title, the block and one or no line after it.
    let (style, tall) = text("85pt");
    assert!(lines_of(&style, &tall)[0] > page - 6);
    let (style, low) = text("5pt");
    assert!(lines_of(&style, &low)[0] >= page - 1);
}

#[test]
fn a_table_in_a_box_breaks_with_enough_lines_on_both_sides() {
    let page = capacity();
    let rows = |n: usize| {
        (0..n)
            .map(|i| format!("#cell[Row {i}.]\n"))
            .collect::<String>()
    };
    let grid = "grid { space-before: 0pt; space-after: 0pt; }\n\
                cell { padding: 0pt; border: none; }\n";
    let style = format!("{THREE}{grid}");
    let text = |left: usize| {
        let before = lines("Before", page - left);
        format!(
            "{before}#box[\n#grid(column-tracks: 1)[\n{}]\n]\n",
            rows(12)
        )
    };
    let used = |style: &str, left: usize| lines_of(style, &text(left))[0];
    let without = used(grid, 5);
    assert!(without > page - 5, "{without} of {page}");
    // Only two rows would fit.
    assert_eq!(used(&style, 2), page - 2);
    // Between two rows, far enough from both ends.
    assert_eq!(used(&style, 5), without);
}

#[test]
fn a_row_that_breaks_leaves_enough_lines_of_its_box() {
    let page = capacity();
    let style = |own: &str| {
        format!(
            "{own}grid {{ row-breakable: true; space-before: 0pt; space-after: 0pt; }}\n\
             cell {{ padding: 0pt; border: none; }}\n"
        )
    };
    let text = |left: usize| {
        let before = lines("Before", page - left);
        let cell = lines("Inside", 9);
        format!("{before}#box[\n#grid(column-tracks: 1)[\n#cell[\n{cell}]\n]\n]\n")
    };
    let used = |own: &str, left: usize| lines_of(&style(own), &text(left))[0];
    assert_eq!(used("", 2), page);
    assert_eq!(used(THREE, 2), page - 2);
    assert_eq!(used(THREE, 3), page);
    assert_eq!(used(THREE, 5), page);
}

#[test]
fn hidden_content_breaks_as_it_would_shown() {
    let page = capacity();
    let text = format!("{}\nAfter.\n", after(page, 2, 10));
    let last = |style: &str| lines_of(style, &text).last().copied();
    let count = |style: &str| lines_of(style, &text).len();
    let hidden = format!("{THREE}box {{ display: hidden; }}\n");
    assert_eq!(count(&hidden), count(THREE));
    assert_eq!(last(&hidden), Some(1));
    // What follows stands as far down its page as where the box is shown.
    let shown = foot(THREE, &text, 1);
    assert!((foot(&hidden, &text, 1) - shown).abs() < 0.01);
}

#[test]
fn hidden_blocks_count_the_lines_they_hold_not_their_padding() {
    let page = capacity();
    // Where the page ends below the padded line, it holds two lines of the
    // box, however tall the padding is.
    let text = |left: usize| {
        let (before, inside) = (lines("Before", page - left), lines("Inside", 12));
        format!("{before}#box[\n#inner[\nOne.\n\n#pad[\nTwo.\n]\n\n{inside}]\n]\n\nAfter.\n")
    };
    let style = format!(
        "{THREE}pad {{ padding: 30pt 0pt; }}\ninner {{ space-before: 0pt; space-after: 0pt; }}\n"
    );
    let hidden = format!("{style}inner {{ display: hidden; }}\n");
    let elements = "#element pad()\n\n";
    for left in 3..=9 {
        let text = format!("{elements}{}", text(left));
        let (shown, hidden) = (foot(&style, &text, 1), foot(&hidden, &text, 1));
        assert!(
            (shown - hidden).abs() < 0.01,
            "{left}: {shown} against {hidden}"
        );
    }
}

#[test]
fn a_hidden_block_kept_whole_asks_nothing_of_its_lines() {
    let page = capacity();
    let text = format!("#box[\n{}]\n\nAfter.\n", lines("Inside", page + 1));
    let kept = format!("{THREE}box {{ keep-together: true; }}\n");
    let hidden = format!("{kept}box {{ display: hidden; }}\n");
    assert!((foot(&kept, &text, 1) - foot(&hidden, &text, 1)).abs() < 0.01);
}

#[test]
fn a_column_ends_by_the_same_rule() {
    let page = capacity();
    let set = "outer { columns: 2; column-fill: auto; }\n";
    let text = format!(
        "#element outer()\n\n#outer[\n{}#box[\n{}]\n]\n",
        lines("Before", page - 2),
        lines("Inside", 10)
    );
    // The foot of the first column, the longer one, is two lines higher.
    let foot = |own: &str| foot(&format!("{set}{own}"), &text, 0);
    let line = foot("") / page as f64;
    let higher = foot("") - foot(THREE);
    assert!(higher > 1.5 * line && higher < 2.5 * line, "{higher}");
}

#[test]
fn a_break_that_cannot_keep_it_is_a_detail_diagnostic() {
    let page = capacity();
    // Longer than a page, with nothing else to break before.
    let text = format!("#box[\n{}]\n", lines("Inside", page + 1));
    let asked = format!("box {{ break-min-lines: {}; }}\n", page - 2);
    let found = diagnostics(&world(&asked, &text));
    let codes: Vec<_> = found.iter().filter_map(|d| d.code.as_deref()).collect();
    assert!(codes.contains(&"widow"), "{found:?}");
    assert!(found.iter().any(|d| d.message.contains("break-min-lines")));
    assert!(diagnostics(&world(THREE, &text)).is_empty());
}

#[test]
fn it_counts_lines() {
    for (value, said) in [("-1", "must not be negative"), ("2.5", "break-min-lines")] {
        let world = world(&format!("box {{ break-min-lines: {value}; }}\n"), "Text.\n");
        let found = diagnostics(&world);
        assert!(
            found.iter().any(|d| d.message.contains(said)),
            "{value}: {found:?}"
        );
    }
}

#[test]
fn word_does_not_know_it_and_the_export_report_says_so() {
    let reported = |style: &str| -> usize {
        let key = BuildKey {
            variant: main(),
            version: None,
            target: Target::Docx,
        };
        let reports = folio::export_report(&world(style, "#box[One.]\n"), [key]).unwrap();
        let of = |item: &&_| matches!(item, ReportItem::Unsupported { property, .. } if property == "break-min-lines");
        reports[0].items.iter().map(|i| &i.item).filter(of).count()
    };
    assert_eq!(reported(THREE), 1);
    assert_eq!(reported("box { break-min-lines: 1; }\n"), 0);
}
