//! What keeps together where a page ends: a box's header with what follows
//! it (SPEC §5.3, D-2027-3), the first lines of a row's cells (§7.4,
//! D-1206-2), and header rows that a rule hides, which leave the next row an
//! ordinary one (§7.4, D-2049-2).

use folio::{Fragment, FragmentItem, Name, Page, Pages, Severity, Target, World};

/// A5 pages of evenly spaced lines.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; page-breaks: forward; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; justify: false; }\n\
                    paragraph { leading: 8pt; space-before: 0pt; space-after: 0pt; }\n\
                    grid { space-before: 0pt; space-after: 0pt; border-top: none; \
                    border-bottom: none; row-breakable: true; }\n\
                    cell { padding: 0pt; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.sheet]\ntargets = [\"pdf\", \"docx\"]\n\n\
                    [variants.key]\ntargets = [\"pdf\", \"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages_of(world: &World, variant: &str) -> Pages {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    let found = &compiled.diagnostics;
    assert!(
        !found.iter().any(|d| d.severity == Severity::Error),
        "{found:?}"
    );
    folio::pages(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap()
}

fn pages(world: &World) -> Pages {
    pages_of(world, "sheet")
}

/// The text runs of a page, in painting order.
fn texts(page: &Page) -> Vec<String> {
    fn walk(fragment: &Fragment, out: &mut Vec<String>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => out.push(run.text.to_string()),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&page.fragment, &mut out);
    out
}

/// The page, from 0, that first shows `text`.
fn page_of(pages: &Pages, text: &str) -> usize {
    let shows = |page: &Page| texts(page).iter().any(|t| t.contains(text));
    (pages.pages.iter())
        .position(shows)
        .unwrap_or_else(|| panic!("no page shows {text}"))
}

fn lines(n: usize) -> String {
    (0..n).map(|i| format!("Before {i}.\n\n")).collect()
}

/// How many one-line paragraphs a page holds.
fn capacity() -> usize {
    pages(&world("", &lines(90))).pages[0].lines.len()
}

const NOTE: &str = "#element note(title: content = none) {\n  kind: block\n  body: blocks\n}\n\n";
const RENDER: &str = "render note { header: field(title); body: slot(); }\n\
                      note header { space-after: 0pt; }\n";

#[test]
fn a_box_does_not_leave_its_title_at_the_foot_of_a_page() {
    let page = capacity();
    let note = "#note(title: [Remember])[Efficiency has no unit.]\n";
    let text = format!("{NOTE}{}{note}", lines(page - 1));
    let kept = pages(&world(RENDER, &text));
    assert_eq!(page_of(&kept, "Remember"), 1);
    assert_eq!(page_of(&kept, "Efficiency"), 1);
    // Where both fit, both stay.
    let text = format!("{NOTE}{}{note}", lines(page - 2));
    assert_eq!(page_of(&pages(&world(RENDER, &text)), "Efficiency"), 0);
}

#[test]
fn a_title_with_nothing_below_it_is_kept_with_nothing() {
    let page = capacity();
    let notes: String = (0..8)
        .map(|i| format!("#note(title: [Title {i}])[#in-variant(\"key\")[Text.]]\n\n"))
        .collect();
    let world = world(RENDER, &format!("{NOTE}{}{notes}", lines(page - 4)));
    let sheet = pages_of(&world, "sheet");
    assert_eq!(page_of(&sheet, "Title 3"), 0);
    assert_eq!(page_of(&sheet, "Title 4"), 1);
    let key = pages_of(&world, "key");
    assert_eq!(page_of(&key, "Title 1"), 0);
    assert_eq!(page_of(&key, "Title 2"), 1);
}

/// A figure or a note that leaves the flow is nothing below the title, and a
/// field that has the name `header` is not the header of a template.
#[test]
fn only_a_templates_header_above_content_is_kept() {
    let page = capacity();
    let bodies = [
        "#sidenote[Side]",
        "#figure(placement: \"bottom\")[Figure]",
        "#figure(placement: \"margin\")[Figure]",
    ];
    let column = "page { margin-outer: 45mm; margin-column: outer width 30mm gap 5mm; }\n";
    let sheet = format!("{RENDER}{column}");
    for body in bodies {
        // On some page the title is the last line, wherever the figure
        // leaves it room, and what comes after the box starts the next.
        let ends = (page - 8..page).any(|above| {
            let note = format!("#note(title: [Remember])[{body}]\n\nAfter.\n");
            let text = format!("{NOTE}{}{note}", lines(above));
            let pages = pages(&world(&sheet, &text));
            page_of(&pages, "Remember") == 0 && page_of(&pages, "After") == 1
        });
        assert!(ends, "{body}");
    }
    let field = "#element card(header: content = none) {\n  kind: block\n  body: blocks\n}\n\n";
    let text = format!("{field}{}#card(header: [Top])[Below.]\n", lines(page - 1));
    assert_eq!(page_of(&pages(&world("", &text)), "Top"), 0);
}

#[test]
fn a_box_without_a_title_starts_where_it_did() {
    let page = capacity();
    let note = "#note[Efficiency has no unit.]\n";
    let text = format!("{NOTE}{}{note}", lines(page));
    let pages = pages(&world(RENDER, &text));
    assert_eq!(pages.pages[0].lines.len(), page);
    assert_eq!(page_of(&pages, "Efficiency"), 1);
}

/// A row of a large number beside words that take many small lines, after
/// `above` lines and a space of `space` points.
fn numbered(number: &str, above: usize, space: usize) -> World {
    let sheet = format!(
        "grid {{ space-before: {space}pt; }}\ncell.number {{ font-size: 60pt; }}\ncell.words {{ font-size: 6pt; }}\n\
         cell.words > paragraph {{ leading: 1pt; }}\n"
    );
    world(
        &sheet,
        &format!(
            "{}#grid(column-tracks: (30mm, 1fr))[\n  #cell(class: \"number\")[{number}] \
             #cell(class: \"words\")[{}]\n]\n",
            lines(above),
            "Words beside the number. ".repeat(200)
        ),
    )
}

#[test]
fn a_tall_number_stays_with_the_text_beside_it() {
    let page = capacity();
    // As text, in a grid of its own and as a formula.
    for number in ["Q", "#grid[#cell[Q]]", "$ upright(Q) $"] {
        for above in page - 5..page - 2 {
            for space in (0..20).step_by(2) {
                let pages = pages(&numbered(number, above, space));
                let (q, words) = (page_of(&pages, "Q"), page_of(&pages, "Words"));
                assert_eq!(q, words, "{number} below {above} lines and {space}pt");
            }
        }
    }
    // The row still breaks where the number fits.
    let pages = pages(&numbered("Q", page - 6, 0));
    assert_eq!(page_of(&pages, "Q"), 0);
    assert!(texts(&pages.pages[1]).iter().any(|t| t.contains("Words")));
}

/// A table of a header row and `n` others.
fn table(header: &str, n: usize) -> String {
    let rows: String = (0..n).map(|i| format!("| Row {i} | value |\n")).collect();
    format!("#grid(class: \"t\", column-tracks: 2)[\n{header}{rows}]\n")
}

const HEADER: &str = "| #cell(class: \"h\")[Head] | #cell(class: \"h\")[Unit] |\n|---|---|\n";

/// How many pages show `text`.
fn times(pages: &Pages, text: &str) -> usize {
    let count = |page: &Page| texts(page).iter().filter(|t| t.as_str() == text).count();
    pages.pages.iter().map(count).sum()
}

#[test]
fn a_hidden_header_row_makes_no_other_row_the_header() {
    let n = capacity() + 10;
    // By its class, by its place, and by its row.
    for rule in ["cell.h", "cell:header", "cell:nth-row(1)"] {
        let shown = pages(&world("", &table(HEADER, n)));
        assert_eq!(times(&shown, "Head"), 2, "a header is set again");
        let hidden = world(&format!("{rule} {{ display: none; }}\n"), &table(HEADER, n));
        let hidden = pages(&hidden);
        assert_eq!(times(&hidden, "Head"), 0, "{rule}");
        assert_eq!(times(&hidden, "Row 0"), 1, "{rule}");
        assert_eq!(times(&hidden, "Row 1"), 1, "{rule}");
    }
}

#[test]
fn a_header_with_one_of_its_rows_hidden_keeps_the_other() {
    let n = capacity() + 10;
    let header = "| #cell(class: \"h\")[Head] | #cell(class: \"h\")[Unit] |\n| Second | s |\n\
                  |---|---|\n";
    let hidden = pages(&world("cell.h { display: none; }\n", &table(header, n)));
    assert_eq!(times(&hidden, "Second"), 2);
    assert_eq!(times(&hidden, "Row 0"), 1);
}

#[test]
fn a_header_row_of_each_variant_stays_one() {
    let n = capacity() + 10;
    let rows: String = (0..n).map(|i| format!("  #cell[Row {i}]\n")).collect();
    let text = format!(
        "#grid(header-rows: 1)[\n  #in-variant(\"sheet\")[#cell[Sheet]]\n  \
         #in-variant(\"key\")[#cell[Key]]\n{rows}]\n"
    );
    let world = world("", &text);
    for (variant, header) in [("sheet", "Sheet"), ("key", "Key")] {
        let pages = pages_of(&world, variant);
        assert_eq!(times(&pages, header), 2, "{variant}");
        assert_eq!(times(&pages, "Row 0"), 1, "{variant}");
    }
}
