//! The baseline grid (SPEC §7.3): body lines on the page's grid, blocks
//! that snap as a whole, and what the excess after them does.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A5 pages with a body 20mm from the top, text 10pt on an 18pt grid whose
/// leading would put lines 16.7pt apart.
const PAGE: &str = "page { page-size: A5; margin-top: 20mm; margin-bottom: 20mm; \
                    margin-inner: 15mm; margin-outer: 15mm; baseline-grid: 18pt; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; leading: 3pt; }\n\
                    heading { font-size: 15pt; }\n\
                    grid cell { font-size: 9pt; }\n\
                    figure { font-size: 9pt; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

/// Every glyph run: its page, its baseline's start on the page, its font
/// size and its text.
fn runs(pages: &Pages) -> Vec<(usize, Point, Abs, String)> {
    fn walk(f: &Fragment, at: Point, page: usize, out: &mut Vec<(usize, Point, Abs, String)>) {
        for (pos, item) in &f.items {
            let here = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, here, page, out),
                FragmentItem::Text(run) => out.push((page, here, run.size, run.text.to_string())),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (i, page) in pages.pages.iter().enumerate() {
        walk(&page.fragment, Point::zero(), i, &mut out);
    }
    out
}

/// Whether a run is of the body's prose.
fn prose_run(size: Abs, text: &str) -> bool {
    size == Abs::pt(10.0)
        && ["force", "energy", "momentum", "field", "charge", "wave"]
            .iter()
            .any(|w| text.contains(w))
}

/// Whether `y`, on the page, is a line of a grid of `step` from the body's
/// top, 20mm down, and `offset`.
fn on_grid(y: Abs, step: Abs, offset: Abs) -> bool {
    let from = (y - Abs::mm(20.0) - offset).to_pt() / step.to_pt();
    (from - from.round()).abs() < 1e-3
}

/// A paragraph of `n` words starting with `first`.
fn prose(first: &str, n: usize) -> String {
    let words = ["force", "energy", "momentum", "field", "charge", "wave"];
    let mut out = String::from(first);
    for i in 0..n {
        out.push(' ');
        out.push_str(words[i % words.len()]);
    }
    out.push('.');
    out
}

/// Headings, display maths, a table and a figure among paragraphs, over
/// several pages.
fn document() -> String {
    let mut out = String::new();
    for s in 0..4 {
        out.push_str(&format!("= Section {s}\n\n{}\n\n", prose("Opening", 80)));
        out.push_str("$ integral_0^1 x^2 dif x = 1 / 3 $\n\n");
        out.push_str(&format!("{}\n\n", prose("Middle", 60)));
        out.push_str("#grid(column-tracks: (1fr, 1fr))[\n  | A | B |\n  | C | D |\n]\n\n");
        out.push_str(&format!("{}\n\n", prose("Closing", 70)));
    }
    out
}

#[test]
fn every_body_line_stands_on_the_grid() {
    let pages = pages(&world("", &document()));
    assert!(pages.pages.len() > 2);
    let body: Vec<_> = runs(&pages)
        .into_iter()
        .filter(|(_, _, size, text)| prose_run(*size, text))
        .collect();
    assert!(body.len() > 50);
    for (page, at, _, text) in &body {
        assert!(
            on_grid(at.y, Abs::pt(18.0), Abs::zero()),
            "page {page}: {text:?} at {at:?} is off the grid"
        );
    }
}

#[test]
fn without_a_grid_lines_keep_their_leading() {
    let style = "page { baseline-grid: none; }\n";
    let pages = pages(&world(style, &document()));
    let body: Vec<Abs> = runs(&pages)
        .into_iter()
        .filter(|(p, _, size, text)| *p == 0 && prose_run(*size, text))
        .map(|(_, at, _, _)| at.y)
        .collect();
    // Lines are 16.7pt apart: their leading, not the grid.
    assert!(
        body.windows(2)
            .any(|w| ((w[1] - w[0]).to_pt() - 16.71).abs() < 0.05)
    );
}

#[test]
fn an_offset_moves_the_grid() {
    let pages = pages(&world("page { grid-offset: 5pt; }\n", &document()));
    for (page, at, size, text) in runs(&pages) {
        if prose_run(size, &text) {
            assert!(
                on_grid(at.y, Abs::pt(18.0), Abs::pt(5.0)),
                "page {page}: {text:?} at {at:?}"
            );
        }
    }
}

#[test]
fn a_heading_that_snaps_above_moves_down_and_the_line_after_it_stays() {
    let text = format!(
        "{}\n\n= A heading\n\n{}\n",
        prose("Before", 30),
        prose("After", 30)
    );
    let y = |style: &str, word: &str| {
        runs(&pages(&world(style, &text)))
            .into_iter()
            .find(|(_, _, _, t)| t.contains(word))
            .map(|(_, at, _, _)| at.y)
            .unwrap()
    };
    // A heading whose spaces are no whole number of grid lines.
    let base = "heading { space-before: 11pt; space-after: 5pt; }\n";
    let below = base;
    let above = &format!("{base}heading {{ grid-snap-align: above; }}\n");
    // The line after the heading is on the grid either way, at the same
    // place; the heading moves down with `above`.
    assert_eq!(y(below, "After"), y(above, "After"));
    assert!(
        y(above, "heading") > y(below, "heading"),
        "{:?} {:?} {:?}",
        y(below, "heading"),
        y(above, "heading"),
        y(below, "After")
    );
    // `none` leaves the line after it off the grid where its leading puts it.
    let none = &format!("{base}heading {{ grid-snap: none; }} paragraph {{ grid-snap: none; }}\n");
    assert!(!on_grid(y(none, "After"), Abs::pt(18.0), Abs::zero()));
}

#[test]
fn a_paragraphs_lines_are_one_grid_line_apart_whatever_their_leading() {
    // Lines 16.7pt apart by their leading, on a 14pt grid.
    let pages = pages(&world(
        "page { baseline-grid: 14pt; }\n",
        &format!("{}\n", prose("Opening", 120)),
    ));
    let ys: Vec<Abs> = runs(&pages)
        .into_iter()
        .filter(|(p, _, size, text)| *p == 0 && prose_run(*size, text))
        .map(|(_, at, _, _)| at.y)
        .collect();
    assert!(ys.len() > 3);
    for w in ys.windows(2) {
        assert!(((w[1] - w[0]).to_pt() - 14.0).abs() < 1e-3, "{ys:?}");
    }
    assert!(on_grid(ys[0], Abs::pt(14.0), Abs::zero()));
}

#[test]
fn a_block_that_snaps_as_a_whole_leaves_its_paragraphs_their_lines() {
    // `grid-snap` is not inherited: the paragraphs of a section that snaps
    // as a block still put every line on the grid.
    let text = format!(
        "= Section\n\n{}\n\n{}\n",
        prose("Opening", 80),
        prose("Closing", 80)
    );
    let pages = pages(&world("section { grid-snap: block; }\n", &text));
    for (page, at, size, text) in runs(&pages) {
        if prose_run(size, &text) {
            assert!(
                on_grid(at.y, Abs::pt(18.0), Abs::zero()),
                "page {page}: {text:?} at {at:?}"
            );
        }
    }
}

/// The baselines of the runs at `size` whose text holds `word`, in order.
fn baselines(pages: &Pages, size: f64, word: &str) -> Vec<(usize, Abs)> {
    let mut out: Vec<(usize, Abs)> = runs(pages)
        .into_iter()
        .filter(|(_, _, s, t)| (s.to_pt() - size).abs() < 1e-3 && t.contains(word))
        .map(|(p, at, _, _)| (p, at.y))
        .collect();
    out.dedup();
    out
}

/// Whether `d` is a whole number of `step`s.
fn whole(d: Abs, step: f64) -> bool {
    let n = d.to_pt() / step;
    (n - n.round()).abs() < 1e-3
}

#[test]
fn a_heading_on_a_finer_grid_has_its_lines_closer_and_the_text_after_it_on_the_grid() {
    // A heading of two lines, 15pt, on a 13pt grid: its lines are taller
    // than 19.5pt with their leading, so whole grid lines put them 26pt
    // apart, quarter lines 22.75pt.
    let text = format!(
        "= Heading heading heading heading heading heading heading heading heading heading\n\n{}\n",
        prose("After", 40)
    );
    let lines = |snap: &str| {
        let style = format!("page {{ baseline-grid: 13pt; }}\nheading {{ grid-snap: {snap}; }}\n");
        let pages = pages(&world(&style, &text));
        let heading = baselines(&pages, 15.0, "heading");
        let body: Vec<Abs> = runs(&pages)
            .into_iter()
            .filter(|(p, _, size, text)| *p == 0 && prose_run(*size, text))
            .map(|(_, at, _, _)| at.y)
            .collect();
        (heading, body)
    };
    let (full, _) = lines("lines");
    assert!(full.len() >= 2, "{full:?}");
    for w in full.windows(2) {
        assert!(((w[1].1 - w[0].1).to_pt() - 26.0).abs() < 1e-3, "{full:?}");
    }
    for snap in ["1/4", "25%", "0.25"] {
        let (fine, body) = lines(snap);
        assert_eq!(fine.len(), full.len(), "{snap}");
        for (_, y) in &fine {
            assert!(on_grid(*y, Abs::pt(3.25), Abs::zero()), "{snap}: {fine:?}");
        }
        for w in fine.windows(2) {
            assert!(
                ((w[1].1 - w[0].1).to_pt() - 22.75).abs() < 1e-3,
                "{snap}: {fine:?}"
            );
        }
        assert!(body.len() > 1);
        for y in &body {
            assert!(on_grid(*y, Abs::pt(13.0), Abs::zero()), "{snap}: {body:?}");
        }
    }
}

#[test]
fn a_fraction_of_the_grid_outside_its_range_is_an_error() {
    for value in ["2", "0", "150%"] {
        let world = world(
            &format!("heading {{ grid-snap: {value}; }}\n"),
            "= Heading\n",
        );
        let messages: Vec<String> = folio::check(&world, Target::Pdf, None)
            .unwrap()
            .diagnostics
            .iter()
            .map(|d| d.message.to_string())
            .collect();
        assert!(
            messages
                .iter()
                .any(|m| m.contains("`grid-snap` as a fraction of the grid")),
            "{value}: {messages:?}"
        );
    }
}

#[test]
fn table_rows_and_fractions_of_the_grid_do_not_warn() {
    let world = world(
        "grid { grid-snap: rows; }\nheading { grid-snap: 50%; }\npage { footnote-grid: 10pt; }\n",
        "= Heading\n\n#grid[| a | b |]\n",
    );
    let warnings: Vec<String> = folio::check(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .filter(|m| m.contains("not implemented"))
        .collect();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_table_with_rows_on_the_grid_has_rows_of_whole_grid_lines() {
    let mut text = format!(
        "{}\n\n#grid(column-tracks: (1fr, 1fr))[\n",
        prose("Before", 20)
    );
    for r in 0..6 {
        text.push_str(&format!("  | Row{r} | Cell |\n"));
    }
    text.push_str(&format!("]\n\n{}\n", prose("After", 30)));
    let rows = |style: &str| {
        let pages = pages(&world(style, &text));
        let rows: Vec<Abs> = (0..6)
            .map(|r| baselines(&pages, 9.0, &format!("Row{r}"))[0].1)
            .collect();
        let after: Vec<Abs> = runs(&pages)
            .into_iter()
            .filter(|(_, _, size, text)| prose_run(*size, text))
            .map(|(_, at, _, _)| at.y)
            .collect();
        (rows, after)
    };
    // Rows of 9pt text are not whole lines of an 18pt grid by themselves.
    let (plain, _) = rows("");
    assert!(
        plain.windows(2).any(|w| !whole(w[1] - w[0], 18.0)),
        "{plain:?}"
    );
    let (snapped, after) = rows("grid { grid-snap: rows; }\n");
    for w in snapped.windows(2) {
        assert!(whole(w[1] - w[0], 18.0), "{snapped:?}");
        assert!((w[1] - w[0]).to_pt() > 1.0);
    }
    for y in after {
        assert!(on_grid(y, Abs::pt(18.0), Abs::zero()), "{y:?}");
    }
}

#[test]
fn footnotes_stand_on_their_grid_from_the_foot_of_the_body() {
    let mut text = String::new();
    for i in 0..3 {
        text.push_str(&format!(
            "{}#footnote[Note{i} {}]\n\n",
            prose("Body", 20),
            prose("text", 30)
        ));
    }
    let style = "page { footnote-grid: 11pt; }\n";
    let gridded = pages(&world(style, &text));
    // Every line of the notes, at 8pt, on the first page.
    let lines: Vec<Abs> = runs(&gridded)
        .into_iter()
        .filter(|(p, _, size, _)| *p == 0 && (size.to_pt() - 8.0).abs() < 1e-3)
        .map(|(_, at, _, _)| at.y)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(lines.len() > 4, "{lines:?}");
    // The body's foot: 20mm above the A5 page's.
    let foot = Abs::mm(190.0);
    for y in &lines {
        assert!(whole(foot - *y, 11.0), "{y:?} in {lines:?}");
    }
    // Without the grid, they keep their leading.
    let plain = pages(&world("", &text));
    let lines: Vec<Abs> = runs(&plain)
        .into_iter()
        .filter(|(p, _, size, _)| *p == 0 && (size.to_pt() - 8.0).abs() < 1e-3)
        .map(|(_, at, _, _)| at.y)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(lines.iter().any(|y| !whole(foot - *y, 11.0)), "{lines:?}");
}

#[test]
fn a_margin_notes_lines_stand_on_the_grid_of_notes_below_its_anchor() {
    let text = format!(
        "{}#sidenote[Side {}] {}\n",
        prose("Body", 10),
        prose("note", 30),
        prose("More", 40)
    );
    let lines = |style: &str| {
        let style = format!(
            "page {{ margin-outer: 35mm; margin-column: outer, width 27mm, gap 5mm; }}\n{style}"
        );
        let pages = pages(&world(&style, &text));
        runs(&pages)
            .into_iter()
            .filter(|(p, _, size, _)| *p == 0 && (size.to_pt() - 8.0).abs() < 1e-3)
            .map(|(_, at, _, _)| at.y)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<Abs>>()
    };
    let plain = lines("");
    let gridded = lines("page { footnote-grid: 11pt; }\n");
    assert!(gridded.len() > 3, "{gridded:?}");
    // Its first line stays level with its anchor's.
    assert!(
        (plain[0] - gridded[0]).to_pt().abs() < 1e-6,
        "{plain:?} {gridded:?}"
    );
    for w in gridded.windows(2) {
        assert!(((w[1] - w[0]).to_pt() - 11.0).abs() < 1e-3, "{gridded:?}");
    }
    assert!(
        plain
            .windows(2)
            .all(|w| ((w[1] - w[0]).to_pt() - 11.0).abs() > 1e-3),
        "{plain:?}"
    );
}

#[test]
fn changing_the_grid_of_notes_lays_out_as_a_fresh_world_does() {
    let mut text = String::new();
    for i in 0..3 {
        text.push_str(&format!(
            "{}#footnote[Note{i} {}]\n\n",
            prose("Body", 20),
            prose("text", 30)
        ));
    }
    let mut live = world("page { footnote-grid: 11pt; }\n", &text);
    let before = pages(&live);
    let changed = format!("{PAGE}page {{ footnote-grid: 13pt; }}\n");
    live.set_source("main.fsty", &changed).unwrap();
    let after = pages(&live);
    let fresh = pages(&world("page { footnote-grid: 13pt; }\n", &text));
    assert_eq!(after.hashes, fresh.hashes);
    assert_ne!(before.hashes, after.hashes);
}

#[test]
fn a_margin_note_by_the_first_line_stays_level_with_it() {
    // The anchor's line stands less than one step of the grid of notes
    // below the column's top, on a page without a baseline grid.
    let text = format!(
        "Body#sidenote[Side {}] {}\n",
        prose("note", 30),
        prose("More", 40)
    );
    let style = "page { baseline-grid: none; footnote-grid: 11pt; margin-outer: 35mm; \
                 margin-column: outer, width 27mm, gap 5mm; }\n";
    let pages = pages(&world(style, &text));
    let all = runs(&pages);
    let anchor = all
        .iter()
        .find(|(p, _, size, text)| *p == 0 && *size == Abs::pt(10.0) && text.contains("Body"))
        .map(|(_, at, _, _)| at.y)
        .unwrap();
    let note: Vec<Abs> = all
        .iter()
        .filter(|(p, _, size, _)| *p == 0 && (size.to_pt() - 8.0).abs() < 1e-3)
        .map(|(_, at, _, _)| at.y)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(note.len() > 2, "{note:?}");
    assert!(
        (note[0] - anchor).to_pt().abs() < 1e-6,
        "{anchor:?} {note:?}"
    );
    for w in note.windows(2) {
        assert!(((w[1] - w[0]).to_pt() - 11.0).abs() < 1e-3, "{note:?}");
    }
}
