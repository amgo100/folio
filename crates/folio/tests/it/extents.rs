//! Block extents and keepouts (SPEC §7.1, §7.6): a block with `extend` is
//! laid out across the body and the margin column on that side, and margin
//! notes keep out of the stretch of the column it covers.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A small one-sided page with a margin column 27mm wide on the right,
/// beside a body of 63mm by 124mm; its notes do not rise above their
/// anchors unless a test says so.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 10mm; margin-outer: 32mm; \
                    margin-column: outer, width 27mm, gap 5mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n\
                    sidenote { note-max-raise: 0pt; }\n";

/// A block element of the project's own, which the tests widen.
const WIDE: &str = "#element wide() {\n  kind: block\n  body: blocks\n}\n\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world
        .set_source("main.fol", &format!("{WIDE}{text}"))
        .unwrap();
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

/// Every glyph run on the pages: its page, where its baseline starts on
/// the page, and its text.
fn runs(pages: &Pages) -> Vec<(usize, Point, String)> {
    fn walk(fragment: &Fragment, at: Point, page: usize, out: &mut Vec<(usize, Point, String)>) {
        for (pos, item) in &fragment.items {
            let here = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, here, page, out),
                FragmentItem::Text(run) => {
                    let text: String = run
                        .glyphs
                        .iter()
                        .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                        .collect();
                    out.push((page, here, text));
                }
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

/// The first run that shows `word`: its page and where its baseline starts.
#[track_caller]
fn find(pages: &Pages, word: &str) -> (usize, Point) {
    runs(pages)
        .into_iter()
        .find(|(.., text)| text.contains(word))
        .map(|(page, at, _)| (page, at))
        .unwrap_or_else(|| panic!("no run shows {word:?}"))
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

/// The left edge of the margin column, on the page.
fn column_x() -> Abs {
    Abs::mm(78.0)
}

/// The codes of the diagnostics of a check that shows every layout
/// diagnostic.
fn codes(world: &World) -> Vec<String> {
    folio::check_with(world, Target::Pdf, None, folio::LayoutDiagnostics::All)
        .unwrap()
        .diagnostics
        .iter()
        .filter_map(|d| d.code.as_deref().map(str::to_owned))
        .collect()
}

/// A paragraph, a wide block and a paragraph after it.
fn wide_text() -> String {
    format!(
        "{}\n\n#wide[{}]\n\n{}\n",
        prose("Opening", 20),
        prose("Widened", 60),
        prose("Closing", 10)
    )
}

#[test]
fn an_extended_block_spans_the_margin_column() {
    let text = wide_text();
    let narrow = pages(&world("", &text));
    let wide = pages(&world("wide { extend: outer; }\n", &text));
    // Its lines run into the margin column, so it takes fewer of them and
    // the text after it stands higher.
    let (_, before) = find(&narrow, "Closing");
    let (_, after) = find(&wide, "Closing");
    assert!(after.y < before.y, "{after:?} is not above {before:?}");
    // The text before it is where it was.
    assert_eq!(find(&narrow, "Opening"), find(&wide, "Opening"));
    // It starts at the body's left edge.
    assert_eq!(find(&narrow, "Widened"), find(&wide, "Widened"));
}

#[test]
fn an_extended_block_reaches_to_the_left_where_the_column_is() {
    let text = wide_text();
    let style = "page { margin-inner: 32mm; margin-outer: 10mm; \
                 margin-column: inner, width 27mm, gap 5mm; }\n";
    let narrow = pages(&world(style, &text));
    let wide = pages(&world(
        &format!("{style}wide {{ extend: inner; }}\n"),
        &text,
    ));
    // It starts at the margin column's left edge, 32mm left of the body.
    let (_, body) = find(&narrow, "Widened");
    let (_, column) = find(&wide, "Widened");
    assert!(
        (body.x - column.x - Abs::mm(32.0)).to_pt().abs() < 0.01,
        "{column:?} is not 32mm left of {body:?}"
    );
    // `outer` takes in no column there, and says so once.
    let world = world(&format!("{style}wide {{ extend: outer; }}\n"), &text);
    assert_eq!(runs(&pages(&world)), runs(&narrow));
    let ignored = codes(&world)
        .iter()
        .filter(|c| *c == "extend-ignored")
        .count();
    assert_eq!(ignored, 1);
}

#[test]
fn notes_keep_out_of_the_column_beside_an_extended_block() {
    // A note anchored on the line before the wide block, which may not
    // rise, would reach down beside it.
    let text = format!(
        "{} Anchor#sidenote[{}]\n\n#wide[{}]\n\n{}\n",
        prose("Opening", 20),
        prose("Remark", 8),
        prose("Widened", 60),
        prose("Closing", 10)
    );
    let world = world("wide { extend: outer; }\n", &text);
    let pages = pages(&world);
    let (page, top) = find(&pages, "Widened");
    let (_, bottom) = find(&pages, "Closing");
    // The note's lines start at the column's left edge; the wide block's
    // run on into the column from the body.
    let note: Vec<Point> = runs(&pages)
        .into_iter()
        .filter(|(p, at, _)| *p == page && (at.x - column_x()).to_pt().abs() < 0.01)
        .map(|(_, at, _)| at)
        .collect();
    assert!(!note.is_empty());
    for at in &note {
        assert!(
            at.y < top.y || at.y.to_pt() + 0.01 >= bottom.y.to_pt(),
            "the note's line at {at:?} stands beside the wide block"
        );
    }
    // It moves past the block, level with the first line after it.
    let (_, remark) = find(&pages, "Remark");
    assert!((remark.y - bottom.y).to_pt().abs() < 0.01, "{remark:?}");
    assert!(codes(&world).iter().any(|c| c == "note-displaced"));
    // Free to rise, it stands above the block instead.
    let world = self::world(
        "wide { extend: outer; }\nsidenote { note-max-raise: auto; }\n",
        &text,
    );
    let pages = self::pages(&world);
    let (_, remark) = find(&pages, "Remark");
    assert!(remark.y < top.y, "{remark:?}");
    assert!(!codes(&world).iter().any(|c| c == "note-displaced"));
}

#[test]
fn a_note_anchored_in_an_extended_block_stands_below_it() {
    let text = format!(
        "{}\n\n#wide[{} Anchor#sidenote[Remark on the wide block.] {}]\n\n{}\n",
        prose("Opening", 10),
        prose("Widened", 20),
        prose("Further", 20),
        prose("Closing", 30)
    );
    let world = world("wide { extend: outer; }\n", &text);
    let pages = pages(&world);
    let (page, note) = find(&pages, "Remark");
    let (_, last) = find(&pages, "Closing");
    assert_eq!(page, 0);
    assert!(note.x >= column_x(), "{note:?}");
    // Below the wide block: level with the first line after it.
    assert!(
        (note.y - last.y).to_pt().abs() < 0.01,
        "{note:?} is not level with {last:?}"
    );
    assert!(codes(&world).iter().any(|c| c == "note-displaced"));
    // A plain check leaves the detail out.
    let plain =
        folio::check_with(&world, Target::Pdf, None, folio::LayoutDiagnostics::Serious).unwrap();
    assert!(
        !plain
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("note-displaced"))
    );
}

#[test]
fn notes_are_not_displaced_without_extended_blocks() {
    let text = format!(
        "{}\n\n#wide[{} Anchor#sidenote[Remark.] {}]\n\n{}\n",
        prose("Opening", 10),
        prose("Widened", 20),
        prose("Further", 20),
        prose("Closing", 30)
    );
    let world = world("", &text);
    assert!(!codes(&world).iter().any(|c| c == "note-displaced"));
    let (_, note) = find(&pages(&world), "Remark");
    let (_, anchor) = find(&pages(&world), "Anchor");
    assert!((note.y - anchor.y).to_pt().abs() < 0.01);
}

#[test]
fn an_edit_to_extend_lays_the_pages_out_as_a_fresh_world_does() {
    let text = wide_text();
    let mut edited = world("wide { extend: none; }\n", &text);
    let before = runs(&pages(&edited));
    edited
        .set_source("main.fsty", &format!("{PAGE}wide {{ extend: outer; }}\n"))
        .unwrap();
    let after = runs(&pages(&edited));
    let fresh = runs(&pages(&world("wide { extend: outer; }\n", &text)));
    assert_ne!(before, after);
    assert_eq!(after, fresh);
}

#[test]
fn a_table_inside_an_extended_block_keeps_its_columns() {
    let text =
        "#wide[#grid(column-tracks: (1fr, 1fr))[\n  | Alpha | Beta |\n  | Gamma | Delta |\n]]\n";
    let narrow = runs(&pages(&world("", text)));
    let wide = runs(&pages(&world("wide { extend: outer; }\n", text)));
    assert_eq!(narrow, wide);
}

#[test]
fn the_lines_of_an_extended_block_are_reported_at_its_width() {
    // A word wider than the body that fits the body and the column.
    let text = "#wide[A Pneumonoultramicroscopicsilicovolcanoconiosis case.]\n";
    let style = "paragraph { hyphenate: false; }\nwide { extend: outer; }\n";
    let overfull = |style: &str| {
        codes(&world(style, text))
            .iter()
            .filter(|c| *c == "overfull-line")
            .count()
    };
    assert_eq!(overfull("paragraph { hyphenate: false; }\n"), 1);
    assert_eq!(overfull(style), 0);
}

#[test]
fn a_block_on_a_later_page_without_the_column_is_reported() {
    let text = format!(
        "{}\n\n{}\n\n#wide[{}]\n",
        prose("Opening", 200),
        prose("Further", 200),
        prose("Widened", 20)
    );
    let world = world(
        "page { margin-column: inner, width 27mm, gap 5mm; }\nwide { extend: outer; }\n",
        &text,
    );
    let (page, _) = find(&pages(&world), "Widened");
    assert!(page > 0);
    let ignored = codes(&world)
        .iter()
        .filter(|c| *c == "extend-ignored")
        .count();
    assert_eq!(ignored, 1);
}
