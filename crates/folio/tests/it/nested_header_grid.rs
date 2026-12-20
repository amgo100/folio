//! A grid with header rows in a cell of another grid, whose header and
//! first data row do not fit on one page (#833): every page that continues
//! the inner grid sets its header again, and the page takes the row after
//! it all the same (SPEC §7.4), so layout ends. The cell's part used to end
//! right after the repeated header, which left the cell where it started,
//! and the page builder made pages without end.
//!
//! Each test lays out through a bounded page ([`folio::pages_through`]), so
//! that a regression fails here rather than running out of memory.

use folio::{Fragment, FragmentItem, Pages, Target, World};

/// More pages than any document here needs: a layout that makes more has
/// stopped making progress.
const BOUND: usize = 9;

/// A4, with every paragraph at least 500pt tall: an inner grid's header and
/// its first data row are taller than the page body.
const STYLE: &str = "page { page-size: A4; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                     paragraph { min-height: 500pt; }\n";

fn world(text: &str) -> World {
    let manifest = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", STYLE).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The text the pages show, page by page.
fn texts(pages: &Pages) -> Vec<String> {
    fn walk(fragment: &Fragment, out: &mut String) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => {
                    out.push_str(&run.text);
                    out.push(' ');
                }
                _ => {}
            }
        }
    }
    pages
        .pages
        .iter()
        .map(|page| {
            let mut out = String::new();
            walk(&page.fragment, &mut out);
            out
        })
        .collect()
}

/// Lays the document out through page [`BOUND`] and checks that it ends
/// before it and shows its data row once, with its header on the same
/// page, and no page its header twice.
#[track_caller]
fn ends(text: &str) {
    let world = world(text);
    let first = folio::pages_through(&world, Target::Pdf, None, BOUND)
        .expect("not cancelled")
        .expect("the document is styled");
    let texts = texts(&first.pages);
    assert!(
        first.complete,
        "layout made {} pages without ending: {texts:?}",
        first.pages.pages.len()
    );
    let shown = texts.concat();
    assert_eq!(shown.matches("Datarow").count(), 1, "{texts:?}");
    assert!(shown.contains("Headrow"), "{texts:?}");
    // At most one header a page, and the header on the data row's page.
    // The header may also stand alone at the foot of the page before,
    // where the grid starts (a follow-up of #833).
    for text in &texts {
        assert!(text.matches("Headrow").count() <= 1, "{texts:?}");
        if text.contains("Datarow") {
            assert!(
                text.contains("Headrow"),
                "the data row without its header: {texts:?}"
            );
        }
    }
    // The whole build ends too, with its PDF.
    let compiled = folio::compile(&world, Target::Pdf, None).expect("not cancelled");
    assert!(compiled.output.is_some(), "{:?}", compiled.diagnostics);
}

#[test]
fn a_nested_grid_with_a_tall_header_ends() {
    ends(
        "#grid(column-tracks: (8mm, 1fr))[\n  #cell[1]\n  #cell[\n    \
         #grid(header-rows: 1)[\n      | Headrow |\n      | Datarow |\n    ]\n  ]\n]\n",
    );
}

#[test]
fn a_table_in_a_question_with_a_tall_header_ends() {
    // A question's template sets its body in a grid cell, beside its
    // number, so a table in a question is a nested grid (SPEC §13.1).
    ends("#question[\n  #grid(header-rows: 1)[\n    | Headrow |\n    | Datarow |\n  ]\n]\n");
}

#[test]
fn a_page_break_in_a_sibling_cell_is_kept() {
    // The row breaks across pages. Its first cell's grid continues on the
    // third page, which sets its header again; the second cell asks for a
    // page break on every page. A break it asks for ends a part of the row
    // even where the repeated header and the next data row reach further
    // (#593, #833), so each of its blocks starts a page of its own.
    let mut world = world(
        "#grid(column-tracks: (1fr, 1fr))[\n  #cell[\n    \
         #grid(header-rows: 1)[\n      | Headrow |\n      | Dataone |\n      | Datatwo |\n    ]\n  ]\n  \
         #cell[\n    Bone.\n\n    #figure(class: \"pb\")[Btwo.]\n\n    \
         #figure(class: \"pb\")[Bthree.]\n\n    #figure(class: \"pb\")[Bfour.]\n  ]\n]\n",
    );
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "{STYLE}grid {{ row-breakable: true; }}\nfigure {{ placement: here; }}\n\
                 .pb {{ break-before: page; }}\ngrid grid paragraph {{ min-height: 300pt; }}\n"
            ),
        )
        .unwrap();
    let first = folio::pages_through(&world, Target::Pdf, None, BOUND)
        .expect("not cancelled")
        .expect("the document is styled");
    let texts = texts(&first.pages);
    assert!(first.complete, "{texts:?}");
    let page = |word: &str| {
        texts
            .iter()
            .position(|t| t.contains(word))
            .unwrap_or_else(|| panic!("{word} is not shown: {texts:?}"))
    };
    // The grid continues with its header set again.
    assert!(page("Datatwo") > page("Dataone"), "{texts:?}");
    assert!(texts[page("Datatwo")].contains("Headrow"), "{texts:?}");
    let blocks = ["Bone", "Btwo", "Bthree", "Bfour"].map(page);
    assert!(
        blocks.windows(2).all(|w| w[0] < w[1]),
        "a page break was lost: {blocks:?} in {texts:?}"
    );
}

#[test]
fn a_nested_grid_with_a_tall_header_after_text_ends() {
    // The inner grid starts below text in its cell: the header stands
    // with the data row, wherever they break.
    ends(
        "#grid(column-tracks: (8mm, 1fr))[\n  #cell[1]\n  #cell[\n    Before.\n\n    \
         #grid(header-rows: 1)[\n      | Headrow |\n      | Datarow |\n    ]\n  ]\n]\n",
    );
}

/// A grid's header stays with its first data row wherever the two fit on a
/// page, in a cell as at the top level (#835): the page breaks before the
/// grid. Where they fit on no page, the break directly after the header,
/// which costs `KEEP` (SPEC §7.4), is the only one that fits, so the header
/// stands alone at a page's foot and is set again above the row on the
/// next page, in a cell and at the top level alike.
#[test]
fn a_nested_grid_keeps_its_header_as_the_top_level_does() {
    let grid = "#grid(class: \"t\", header-rows: 1)[\n  | Headrow |\n  | Datarow |\n]\n";
    let top = format!("#figure(class: \"tall\")[Before.]\n\n{grid}");
    let nested = format!(
        "#grid(column-tracks: (8mm, 1fr))[\n  #cell[1]\n  #cell[\n    \
         #figure(class: \"tall\")[Before.]\n\n    {grid}  ]\n]\n"
    );
    // What each page shows: the block before, how many headers, the row.
    let shape = |text: &str, rows: &str| {
        let mut world = world(text);
        world
            .set_source(
                "styles/main.fsty",
                &format!(
                    "page {{ page-size: A4; }}\ndoc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n\
                     figure.tall {{ placement: here; min-height: 600pt; }}\n\
                     grid {{ row-breakable: true; }}\ngrid.t paragraph {{ min-height: {rows}; }}\n"
                ),
            )
            .unwrap();
        let first = folio::pages_through(&world, Target::Pdf, None, BOUND)
            .expect("not cancelled")
            .expect("the document is styled");
        assert!(first.complete);
        texts(&first.pages)
            .iter()
            .map(|t| {
                (
                    t.contains("Before"),
                    t.matches("Headrow").count(),
                    t.contains("Datarow"),
                )
            })
            .collect::<Vec<_>>()
    };
    // They fit on a page: the header and the row move together.
    let fits = shape(&top, "100pt");
    assert_eq!(fits, [(true, 0, false), (false, 1, true)]);
    assert_eq!(shape(&nested, "100pt"), fits);
    // They fit on no page: the header alone, then set again with the row.
    let never = shape(&top, "500pt");
    assert_eq!(
        never,
        [(true, 0, false), (false, 1, false), (false, 1, true)]
    );
    assert_eq!(shape(&nested, "500pt"), never);
}
