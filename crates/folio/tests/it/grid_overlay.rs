//! The baseline grid as a preview shows it (SPEC §7.3): the grid of each
//! page and the body's lines that are off it.

use std::fs;
use std::path::Path;

use folio::{Abs, Fragment, FragmentItem, Page, Pages, Target, World, grid_overlay};

/// A world of the corpus project `name`, whose sources are `main.fol`
/// and its stylesheets in `styles/`.
fn corpus(name: &str) -> World {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    let mut world = World::new(&read("folio.toml")).unwrap();
    world.set_source("main.fol", &read("main.fol")).unwrap();
    for entry in fs::read_dir(root.join("styles")).unwrap() {
        let name = entry.unwrap().file_name();
        let path = format!("styles/{}", name.to_str().unwrap());
        world.set_source(&path, &read(&path)).unwrap();
    }
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

/// The baseline (from the page's top) and text of every glyph run.
fn runs(page: &Page) -> Vec<(f32, String)> {
    fn walk(f: &Fragment, y: f64, out: &mut Vec<(f32, String)>) {
        for (pos, item) in &f.items {
            let y = y + pos.y.to_pt();
            match item {
                FragmentItem::Group(g) => walk(g, y, out),
                FragmentItem::Text(r) => out.push((y as f32, r.text.to_string())),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&page.fragment, 0.0, &mut out);
    out
}

/// The grid project's pages have its grid, over the body and the margin
/// column. The body's paragraphs are on it, and its headings, which snap
/// as blocks, are off it; a table's cells and a display are not lines of
/// the body's text, and are left out.
#[test]
fn the_grid_and_the_lines_off_it() {
    let world = corpus("grid");
    let pages = pages(&world);
    for page in pages.pages.iter() {
        let overlay = grid_overlay(page).expect("a grid");
        assert!((overlay.step - 14.0).abs() < 1e-4);
        let body = page.master.body;
        assert!((overlay.first - body.origin.y.to_pt() as f32).abs() < 1e-3);
        assert!((overlay.rect[1] - body.origin.y.to_pt() as f32).abs() < 1e-3);
        // Wider than the body: the margin column shares the grid.
        assert!(overlay.rect[2] > body.size.width.to_pt() as f32 + 1.0);
        let mut deduped = overlay.off.clone();
        deduped.dedup();
        assert_eq!(deduped, overlay.off);
    }
    let page = &pages.pages[0];
    let overlay = grid_overlay(page).unwrap();
    let runs = runs(page);
    let at = |text: &str| {
        runs.iter()
            .find(|(_, t)| t.starts_with(text))
            .map(|&(y, _)| y)
            .unwrap_or_else(|| panic!("no run of {text}"))
    };
    for text in ["Every line", "whatever its", "A display", "the next lin"] {
        assert!(!overlay.off.contains(&at(text)), "{text}: {overlay:?}");
    }
    for text in ["Lines on the", "Tables and"] {
        assert!(overlay.off.contains(&at(text)), "{text}: {overlay:?}");
    }
    let baselines: Vec<f32> = page.baselines.iter().map(|b| b.to_pt() as f32).collect();
    for text in ["Run", "100 Hz", "(1)"] {
        assert!(!baselines.contains(&at(text)), "{text}: {baselines:?}");
    }
    // In order.
    assert!(baselines.windows(2).all(|w| w[0] < w[1]), "{baselines:?}");
}

/// `grid-snap: none` leaves a paragraph's lines where its leading puts
/// them, off the grid; without a grid there is no overlay.
#[test]
fn lines_that_do_not_snap_are_off_the_grid() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let style = "page { page-size: A5; margin-top: 20mm; baseline-grid: 18pt; }\n\
                 doc { font: \"Source Serif 4\"; font-size: 10pt; leading: 3pt; }\n\
                 paragraph { grid-snap: none; }\n";
    let text = "Off the grid: wave velocity time momentum particle acceleration force field \
                mass displacement energy charge velocity time momentum wave acceleration force \
                field particle displacement energy charge mass time momentum wave velocity force \
                field particle acceleration energy charge mass displacement momentum wave.\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    let pages = pages(&world);
    let page = &pages.pages[0];
    let overlay = grid_overlay(page).unwrap();
    assert!(page.baselines.len() >= 3, "{:?}", page.baselines);
    // Its lines are about 13pt apart, so those after the first are off
    // the 18pt grid.
    for b in &page.baselines[1..] {
        assert!(overlay.off.contains(&(b.to_pt() as f32)), "{overlay:?}");
    }

    world
        .set_source("main.fsty", &style.replace("baseline-grid: 18pt;", ""))
        .unwrap();
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert!(grid_overlay(&pages.pages[0]).is_none());
}

/// The baselines are not part of a page's content hash, which the
/// preview compares to choose the pages it sends again (`Pages::changed`):
/// pages that differ only in their baselines are the same.
#[test]
fn baselines_leave_the_hashes_alone() {
    let world = corpus("grid");
    let pages = pages(&world);
    assert!(pages.pages.iter().any(|p| !p.baselines.is_empty()));
    let mut moved = pages.clone();
    for page in moved.pages.make_mut() {
        page.baselines = page.baselines.iter().map(|&b| b + Abs::pt(1.0)).collect();
    }
    assert_eq!(pages.hashes, moved.hashes);
    assert!(moved.changed(&pages).is_empty());
    assert_ne!(pages.pages, moved.pages);
}
