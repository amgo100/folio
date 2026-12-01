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
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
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
/// before it, shows its data row once and its header no more than once per
/// page.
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
    let headers = shown.matches("Headrow").count();
    assert!(
        (1..=texts.len()).contains(&headers),
        "{headers} headers on {} pages: {texts:?}",
        texts.len()
    );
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
fn a_nested_grid_with_a_tall_header_after_text_ends() {
    // The inner grid starts below text in its cell, so the header and the
    // data row break onto the next page together.
    ends(
        "#grid(column-tracks: (8mm, 1fr))[\n  #cell[1]\n  #cell[\n    Before.\n\n    \
         #grid(header-rows: 1)[\n      | Headrow |\n      | Datarow |\n    ]\n  ]\n]\n",
    );
}
