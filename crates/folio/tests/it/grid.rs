//! Tables and the grid primitive (SPEC §7.4): cells placed by auto-flow or
//! explicitly, tracks sized from the cells' measures, rows set side by side
//! as bands, broken between pages, inside only with `row-breakable: true`
//! or where a row fits on no page, and header rows set again on every page
//! that continues a grid.

use folio::{Abs, Diagnostic, Fragment, FragmentItem, Page, Pages, Point, Target, World};

/// A5 with 15mm margins: a body of 118mm by 180mm.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; justify: false; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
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

fn codes(world: &World) -> Vec<String> {
    diagnostics(world)
        .iter()
        .filter_map(|d| d.code.as_deref().map(str::to_owned))
        .collect()
}

/// The text runs of a fragment and its descendants, each with where its
/// baseline starts on the page, in painting order.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Point, String)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, here, out),
            FragmentItem::Text(run) => out.push((here, run.text.to_string())),
            _ => {}
        }
    }
}

fn page_runs(page: &Page) -> Vec<(Point, String)> {
    let mut out = Vec::new();
    runs(&page.fragment, Point::zero(), &mut out);
    out
}

/// The run whose text starts with `text` on a page.
fn find(page: &Page, text: &str) -> Option<Point> {
    page_runs(page)
        .into_iter()
        .find(|(_, t)| t.starts_with(text))
        .map(|(p, _)| p)
}

fn close(a: Abs, b: Abs) -> bool {
    (a - b).to_pt().abs() < 1e-3
}

#[test]
fn cells_flow_into_rows_side_by_side() {
    let world = world(
        "",
        "#grid(column-tracks: 3)[\n  #cell[Alpha] #cell[Beta] #cell[Gamma]\n  #cell[Delta]\n]\n",
    );
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
    let page = &pages.pages[0];
    let (a, b, c, d) = (
        find(page, "Alpha").unwrap(),
        find(page, "Beta").unwrap(),
        find(page, "Gamma").unwrap(),
        find(page, "Delta").unwrap(),
    );
    // The first three on one baseline, left to right; the fourth starts
    // the next row, in the first column.
    assert!(close(a.y, b.y) && close(b.y, c.y), "{a:?} {b:?} {c:?}");
    assert!(a.x < b.x && b.x < c.x);
    assert!(d.y > a.y);
    assert!(close(d.x, a.x));
    assert!(diagnostics(&world).is_empty(), "{:?}", diagnostics(&world));
}

/// The first lines of a row stand on one baseline, whatever they hold
/// (D-2057-1).
#[test]
fn a_row_has_one_first_baseline() {
    let world = world(
        "grid { column-tracks: 3cm 3cm 3cm; }\n\
         cell.large { font-size: 16pt; }\n",
        "#grid[\n\
         | Alpha | $245$ | Beta |\n\
         | $312$ | Gamma | #cell(class: \"large\")[Delta] |\n\
         | Eps | #cell[$ x = 1/(1/(1/2)) $] | Zeta |\n\
         | #cell[Eta\n\nTheta] | $678$ | Iota |\n\
         ]\n",
    );
    let pages = pages(&world);
    let page = &pages.pages[0];
    let y = |text: &str| find(page, text).unwrap_or_else(|| panic!("{text}")).y;
    for (row, others) in [
        ("Alpha", ["245", "Beta"]),
        ("312", ["Gamma", "Delta"]),
        ("Eps", ["𝑥", "Zeta"]),
        ("Eta", ["678", "Iota"]),
    ] {
        for other in others {
            assert!(close(y(row), y(other)), "{row}, {other}");
        }
    }
    // A formula makes its row no taller than text does.
    let rows = |world: &World| -> Vec<Abs> {
        let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
        let of = |text: &str| find(&pages.pages[0], text).unwrap().y;
        vec![of("Next") - of("245"), of("End") - of("Next")]
    };
    let table = |cell: &str| format!("#grid[\n| {cell} |\n| Next |\n| End |\n]\n");
    let (formula, text) = (
        rows(&self::world("", &table("$245$"))),
        rows(&self::world("", &table("245"))),
    );
    assert!(close(formula[0], text[0]) && close(formula[1], text[1]));
}

/// Cells that `align-content` places, and lines in boxes of their own, keep
/// their places (D-2057-1).
#[test]
fn placed_and_boxed_cells_do_not_share_the_baseline() {
    let text = "#element card() { kind: block\n body: blocks }\n\n\
                #grid(column-tracks: 3)[\n\
                #cell(class: \"large\")[Large]\n\
                #cell[#card[Boxed]]\n\
                #cell(class: \"foot\")[Placed]\n\
                ]\n";
    let y = |style: &str| {
        let style = format!(
            "cell.large {{ font-size: 30pt; }}\ncell.foot {{ align-content: end; }}\n{style}"
        );
        let pages = pages(&world(&style, text));
        let y = |text: &str| find(&pages.pages[0], text).unwrap().y;
        (y("Large"), y("Boxed"), y("Placed"))
    };
    let (large, boxed, placed) = y("card { border: 1pt solid #000000; }\n");
    assert!(boxed < large, "{boxed:?} {large:?}");
    assert!(placed > large, "{placed:?} {large:?}");
    let (large, plain, _) = y("");
    assert!(close(plain, large), "{plain:?} {large:?}");
}

/// A hidden cell, or hidden content in one, keeps its place in the row, so
/// that nothing moves when it is shown (D-2057-1).
#[test]
fn hidden_content_keeps_the_rows_baseline() {
    let text = "#element card() { kind: block\n body: blocks }\n\n\
                #grid(column-tracks: 3)[\n\
                #cell[Text]\n\
                #cell(class: \"a\")[$ ((a/b)/(c/d))/e $]\n\
                #cell(class: \"b\")[#card[Large]]\n\
                ]\n\nAfter\n";
    let places = |style: &str| {
        let pages = pages(&world(
            &format!("cell.b {{ font-size: 30pt; padding: 6pt; }}\n{style}"),
            text,
        ));
        let y = |text: &str| find(&pages.pages[0], text).unwrap().y;
        (y("Text"), y("After"))
    };
    for least in [
        "",
        "cell { min-height: 60pt; }",
        "cell { min-height: 90pt; }",
    ] {
        let shown = places(least);
        for hidden in ["cell.a", "cell.b", "card", "math"] {
            let (text, after) = places(&format!("{least}\n{hidden} {{ display: hidden; }}"));
            assert!(
                close(text, shown.0) && close(after, shown.1),
                "{least} {hidden}: {text:?}, {after:?}, {shown:?}"
            );
        }
    }
}

/// A cell's `min-height` takes in what its text moves down by (D-2057-1).
#[test]
fn a_least_height_holds_the_shift_to_the_baseline() {
    let after = |cells: &str| {
        let text = format!("#grid(column-tracks: 2)[\n{cells}\n]\n\nAfter\n");
        let style = "cell { min-height: 60pt; }\ncell.large { font-size: 24pt; }";
        let pages = pages(&world(style, &text));
        find(&pages.pages[0], "After").unwrap().y
    };
    let large = "#cell(class: \"large\")[Large]";
    let (even, shifted) = (
        after("#cell[One]\n#cell[Two]"),
        after(&format!("{large}\n#cell[Two]")),
    );
    assert!(close(even, shifted), "{even:?} {shifted:?}");
}

/// The rows of a template's grid share their baselines too.
#[test]
fn a_templates_rows_have_one_first_baseline() {
    let world = world(
        "render pair { header: grid(field(a), field(b), columns: 2); body: slot(body); }\n",
        "#element pair(a: content, b: content) { kind: block\n body: blocks }\n\n\
         #pair(a: [Alpha], b: [$245$])[Text]\n",
    );
    let pages = pages(&world);
    let y = |text: &str| find(&pages.pages[0], text).unwrap().y;
    assert!(close(y("Alpha"), y("245")));
}

#[test]
fn tracks_are_sized_from_the_cells() {
    let world = world(
        "",
        "#grid(column-tracks: (20mm, auto, 1fr, 3fr))[\n  #cell[A] #cell[A longer cell] \
         #cell[x] #cell[y]\n]\n",
    );
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    let grid = &lines.grids[0];
    let body = Abs::mm(118.0);
    assert_eq!(grid.columns.len(), 4);
    assert!(close(grid.columns[0], Abs::mm(20.0)));
    // The `auto` track takes its cell's max-content; the fractions share
    // the rest one to three.
    let rest = body - grid.columns[0] - grid.columns[1];
    assert!(grid.columns[1] > Abs::zero() && grid.columns[1] < Abs::mm(40.0));
    assert!(close(grid.columns[2], rest / 4.0), "{:?}", grid.columns);
    assert!(close(grid.columns[3], rest * 0.75));
    assert!(close(grid.offsets[2], grid.columns[0] + grid.columns[1]));
}

#[test]
fn stylesheet_tracks_and_track_functions() {
    let world = world(
        "grid.t { column-tracks: repeat(2, 30mm) minmax(10mm, 1fr); }\n",
        "#grid(class: \"t\")[\n  #cell[a] #cell[b] #cell[c]\n]\n",
    );
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    let columns = &lines.grids[0].columns;
    assert_eq!(columns.len(), 3);
    assert!(close(columns[0], Abs::mm(30.0)) && close(columns[1], Abs::mm(30.0)));
    assert!(close(columns[2], Abs::mm(58.0)), "{columns:?}");
}

/// The columns of the first grid of a world.
fn columns_of(world: &World) -> Vec<Abs> {
    let lines = folio::lines(world, Target::Pdf, None).unwrap().unwrap();
    lines.grids[0].columns.to_vec()
}

/// The messages of a world's diagnostics.
fn messages(world: &World) -> Vec<String> {
    diagnostics(world)
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn track_functions_in_content_as_in_a_stylesheet() {
    let body = "[\n  #cell[a] #cell[b] #cell[c] #cell[d]\n]\n";
    for (hint, declared) in [
        (
            "(repeat(2, 30mm), minmax(10mm, 1fr))",
            "repeat(2, 30mm) minmax(10mm, 1fr)",
        ),
        ("(auto, minmax(2cm, 1fr), 25%)", "auto minmax(2cm, 1fr) 25%"),
        (
            "repeat(2, 1fr, minmax(auto, 2cm))",
            "repeat(2, 1fr, minmax(auto, 2cm))",
        ),
        ("(minmax(1em, auto), 1fr)", "minmax(1em, auto) 1fr"),
    ] {
        let content = world("", &format!("#grid(column-tracks: {hint}){body}"));
        let style = world(
            &format!("grid.t {{ column-tracks: {declared}; }}\n"),
            &format!("#grid(class: \"t\"){body}"),
        );
        assert_eq!(messages(&content), Vec::<String>::new(), "{hint}");
        assert_eq!(messages(&style), Vec::<String>::new(), "{declared}");
        assert_eq!(columns_of(&content), columns_of(&style), "{hint}");
        assert_eq!(pages(&content).hashes, pages(&style).hashes, "{hint}");
    }
    let content = world(
        "",
        "#grid(column-tracks: (repeat(2, 30mm), minmax(10mm, 1fr)))[\n  #cell[a] #cell[b] #cell[c]\n]\n",
    );
    let columns = columns_of(&content);
    assert_eq!(columns.len(), 3);
    assert!(close(columns[0], Abs::mm(30.0)) && close(columns[1], Abs::mm(30.0)));
    assert!(close(columns[2], Abs::mm(58.0)), "{columns:?}");
}

#[test]
fn track_function_errors() {
    let errors = |text: &str| -> Vec<String> {
        diagnostics(&world("", text))
            .iter()
            .filter(|d| d.severity == folio::Severity::Error)
            .map(|d| d.message.to_string())
            .collect()
    };
    let cases = [
        (
            "#grid(column-tracks: minmax(1fr, 2cm))[x]\n",
            "expected a length, a ratio or `auto`, found a fraction",
        ),
        (
            "#grid(column-tracks: minmax(\"a\", 2cm))[x]\n",
            "expected a length, a ratio or `auto`, found a str",
        ),
        (
            "#grid(column-tracks: minmax(1cm))[x]\n",
            "missing argument: the greatest size",
        ),
        (
            "#grid(column-tracks: repeat(-1, 1cm))[x]\n",
            "`repeat` takes a count of zero or more, not -1",
        ),
        (
            "#grid(column-tracks: repeat(2))[x]\n",
            "missing argument: the tracks to repeat",
        ),
        (
            "#grid(column-tracks: repeat(2, repeat(2, 1cm)))[x]\n",
            "`repeat` cannot hold another `repeat`",
        ),
    ];
    for (text, message) in cases {
        let found = errors(text);
        assert!(
            found.iter().any(|m| m.contains(message)),
            "{text}: {found:?}"
        );
    }
    // A track function is a value of its own.
    let world = world("", "#repr(minmax(2cm, 1fr)) #type(repeat(2, auto))\n");
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
    let all: String = page_runs(&pages(&world).pages[0])
        .into_iter()
        .map(|(_, t)| t)
        .collect();
    assert!(
        all.contains("minmax(") && all.contains("track list"),
        "{all}"
    );
}

#[test]
fn a_zero_and_stylesheet_keyword_calls() {
    // A zero without a unit is a length in content.
    let content = world(
        "",
        "#grid(column-tracks: (minmax(0, 1fr), 1fr))[\n  #cell[a] #cell[b]\n]\n",
    );
    let length = world(
        "",
        "#grid(column-tracks: (minmax(0pt, 1fr), 1fr))[\n  #cell[a] #cell[b]\n]\n",
    );
    assert!(messages(&content).is_empty(), "{:?}", messages(&content));
    assert_eq!(columns_of(&content), columns_of(&length));
    // A stylesheet still writes them as keyword calls, whose arguments it
    // does not check.
    let style = world(
        "grid.t { column-tracks: minmax(min-content, 1fr) 2cm; }\n",
        "#grid(class: \"t\")[\n  #cell[a] #cell[b]\n]\n",
    );
    assert!(messages(&style).is_empty(), "{:?}", messages(&style));
}

#[test]
fn a_zero_in_stylesheet_track_functions() {
    // A zero without a unit is a length in a stylesheet too (#484): each
    // sheet lays out as the same sheet with `0pt`, warnings included.
    let tracks = |sheet: &str| {
        let world = world(
            sheet,
            "#grid(class: \"t\")[\n  #cell[a] #cell[b] #cell[c]\n]\n",
        );
        (columns_of(&world), messages(&world))
    };
    for sheet in [
        "grid.t { column-tracks: minmax(0, 1fr) 1fr 2cm; }\n",
        "grid.t { column-tracks: minmax(0.0, 1fr) 1fr 2cm; }\n",
        "grid.t { column-tracks: repeat(2, 0) 1fr; }\n",
    ] {
        let zero = tracks(sheet);
        assert_eq!(zero.0.len(), 3, "{sheet}: {zero:?}");
        let with_unit = sheet
            .replace("(0,", "(0pt,")
            .replace("(0.0,", "(0pt,")
            .replace(", 0)", ", 0pt)");
        assert_eq!(zero, tracks(&with_unit), "{sheet}");
    }
    let (_, warnings) = tracks("grid.t { column-tracks: minmax(0, 1fr) 1fr 2cm; }\n");
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn spans_and_explicit_places() {
    let world = world(
        "",
        "#grid(column-tracks: (1fr, 1fr, 1fr))[\n  #cell(rowspan: 2)[Tall] #cell(colspan: 2)[Wide]\n  \
         #cell[Under] #cell(column: 1, row: 3)[Placed]\n]\n",
    );
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    let places: Vec<(usize, usize, usize, usize)> = lines.grids[0]
        .places
        .iter()
        .map(|p| (p.row, p.column, p.rowspan, p.colspan))
        .collect();
    assert_eq!(
        places,
        [(0, 0, 2, 1), (0, 1, 1, 2), (1, 1, 1, 1), (2, 0, 1, 1)]
    );
    let page = &pages(&world).pages[0];
    let (tall, wide, under) = (
        find(page, "Tall").unwrap(),
        find(page, "Wide").unwrap(),
        find(page, "Under").unwrap(),
    );
    assert!(close(tall.y, wide.y));
    assert!(under.y > wide.y && under.x > tall.x);
}

#[test]
fn an_overfull_grid_is_reported() {
    let world = world(
        "",
        "#grid(column-tracks: (100mm, 50mm, 1fr))[\n  #cell[a] #cell[b] #cell[c]\n]\n",
    );
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    let grid = &lines.grids[0];
    assert_eq!(grid.columns[2], Abs::zero());
    assert!(close(grid.overflow, Abs::mm(32.0)), "{:?}", grid.overflow);
    assert!(codes(&world).contains(&"overfull-line".to_owned()));
}

/// A grid of a header row and `n` rows.
fn long_table(n: usize, extra: &str) -> String {
    let mut out = format!("#grid(column-tracks: (auto, 1fr), header-rows: 1{extra})[\n");
    out.push_str("  #cell[Head] #cell[Value]\n");
    for i in 1..=n {
        out.push_str(&format!("  #cell[Row {i}] #cell[Value {i}]\n"));
    }
    out.push_str("]\n");
    out
}

#[test]
fn header_rows_repeat_on_every_page_the_grid_continues() {
    let world = world("cell { padding: 3pt; }\n", &long_table(80, ""));
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2, "{}", pages.pages.len());
    let mut next = 1;
    for page in &pages.pages {
        let runs = page_runs(page);
        // The header comes first on every page.
        assert!(runs[0].1.starts_with("Head"), "{:?}", &runs[..2]);
        let heads = runs.iter().filter(|(_, t)| t.starts_with("Head")).count();
        assert_eq!(heads, 1);
        // The rows continue in order, none lost or set twice.
        for (_, text) in &runs {
            if let Some(n) = text.strip_prefix("Row ") {
                assert_eq!(n.parse::<usize>().unwrap(), next);
                next += 1;
            }
        }
    }
    assert_eq!(next, 81);
    // The copies of the header are artifacts; the first is content.
    fn artifacts(fragment: &Fragment) -> usize {
        fragment
            .items
            .iter()
            .map(|(_, item)| match item {
                FragmentItem::Group(g) if g.artifact => 1,
                FragmentItem::Group(g) => artifacts(g),
                _ => 0,
            })
            .sum()
    }
    assert_eq!(artifacts(&pages.pages[0].fragment), 0);
    for page in &pages.pages[1..] {
        assert_eq!(artifacts(&page.fragment), 2);
    }
    // Rows are not broken: no row warns.
    assert!(!codes(&world).contains(&"broken-unbreakable".to_owned()));
}

#[test]
fn a_page_does_not_end_right_after_the_header() {
    // A tall paragraph leaves room for the header but not the first row.
    let world = world(
        "cell { padding: 2pt; }\nparagraph { space-after: 0pt; }\n",
        &format!(
            "{}\n\n#grid(header-rows: 1)[\n  #cell[Head]\n  #cell[{}]\n]\n",
            "Lead text. ".repeat(160),
            "Body. ".repeat(10)
        ),
    );
    let pages = pages(&world);
    for page in &pages.pages {
        let runs = page_runs(page);
        if let Some(i) = runs.iter().position(|(_, t)| t.starts_with("Head")) {
            assert!(
                runs[i + 1..].iter().any(|(_, t)| t.starts_with("Body")),
                "the header ends its page"
            );
        }
    }
}

#[test]
fn a_row_breaks_only_with_row_breakable() {
    let tall = |breakable: &str| {
        world(
            &format!("grid {{ {breakable} }}\n"),
            &format!(
                "{}\n\n#grid(column-tracks: (1fr, 1fr))[\n  #cell[{}] #cell[Short]\n]\n",
                "Lead text. ".repeat(100),
                "Long words in a tall cell. ".repeat(60)
            ),
        )
    };
    // Without it, the row moves whole to the next page.
    let whole = pages(&tall(""));
    let first = page_runs(&whole.pages[0]);
    assert!(!first.iter().any(|(_, t)| t.starts_with("Short")));
    assert!(find(&whole.pages[1], "Short").is_some());
    // With it, the row starts on the first page and continues.
    let broken = pages(&tall("row-breakable: true;"));
    assert!(find(&broken.pages[0], "Short").is_some());
    assert!(
        page_runs(&broken.pages[1])
            .iter()
            .any(|(_, t)| t.contains("tall"))
    );
}

#[test]
fn a_row_taller_than_a_page_splits_with_a_warning() {
    let world = world(
        "",
        &format!(
            "#grid(column-tracks: (1fr, 1fr))[\n  #cell[{}] #cell[Short]\n]\n",
            "Long words in a very tall cell. ".repeat(200)
        ),
    );
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2);
    // No content is lost: every word of the cell is set.
    let words: usize = pages
        .pages
        .iter()
        .flat_map(page_runs)
        .map(|(_, t)| t.matches("tall").count())
        .sum();
    assert_eq!(words, 200);
    let warned = diagnostics(&world)
        .iter()
        .filter(|d| d.code.as_deref() == Some("broken-unbreakable"))
        .count();
    assert!(warned >= 1);
    assert!(!codes(&world).contains(&"page-overflow".to_owned()));
}

#[test]
fn footnotes_in_cells_go_to_the_page_foot() {
    let world = world(
        "",
        "#grid(column-tracks: (1fr, 1fr))[\n  #cell[One#footnote[First note.]] \
         #cell[Two#footnote[Second note.]]\n]\n",
    );
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
    let page = &pages.pages[0];
    let first = find(page, "First").unwrap();
    let second = find(page, "Second").unwrap();
    let one = find(page, "One").unwrap();
    // Below the table, in the order of the cells.
    assert!(first.y > one.y + Abs::mm(50.0));
    assert!(second.y > first.y);
}

#[test]
fn cells_carry_their_boxes() {
    let world = world(
        "grid { border-top: none; border-bottom: none; }\ncell { background: #eeeeee; padding: 4pt; }\n",
        "#grid(column-tracks: (1fr, 1fr))[\n  #cell[Short] #cell[A cell with much more text \
         in it than the other, so that it runs onto several lines.]\n]\n",
    );
    let page = &pages(&world).pages[0];
    // Both cells' boxes are as tall as the row.
    fn boxes(fragment: &Fragment, out: &mut Vec<Abs>) {
        for (_, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                if group
                    .items
                    .iter()
                    .any(|(_, i)| matches!(i, FragmentItem::Shape { .. }))
                {
                    out.push(group.size.height);
                }
                boxes(group, out);
            }
        }
    }
    let mut heights = Vec::new();
    boxes(&page.fragment, &mut heights);
    assert_eq!(heights.len(), 2, "{heights:?}");
    assert!(close(heights[0], heights[1]), "{heights:?}");
}

#[test]
fn an_edit_after_a_long_table_reuses_its_pages() {
    let mut world = world("cell { padding: 3pt; }\n", &long_table(80, ""));
    let before = pages(&world);
    let text = format!("{}\nAfter the table.\n", long_table(80, ""));
    world.set_source("main.fol", &text).unwrap();
    let after = pages(&world);
    // The table's pages look as they did.
    for i in 0..before.pages.len() - 1 {
        assert_eq!(before.hashes[i], after.hashes[i], "page {i}");
    }
}

#[test]
fn footnotes_in_nested_grids_go_to_the_page_foot() {
    let world = world(
        "",
        "#grid(column-tracks: (1fr, 1fr))[\n  #cell[Outer] #cell[\n    #grid(column-tracks: 2)[\n      \
         #cell[Inner#footnote[Nested note.]] #cell[x]\n    ]\n  ]\n]\n",
    );
    let pages = pages(&world);
    let page = &pages.pages[0];
    let note = find(page, "Nested").expect("the note is placed");
    assert!(note.y > find(page, "Inner").unwrap().y + Abs::mm(50.0));
    // The nested cell's lines are among the page's lines.
    let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
    let inner = text
        .paragraphs
        .iter()
        .position(|p| p.shaped.text().starts_with("Inner"))
        .unwrap();
    assert!(page.lines.iter().any(|l| l.paragraph == inner));
}

#[test]
fn a_header_cell_spanning_rows_makes_them_header_rows() {
    let world = world(
        "",
        "#grid(column-tracks: 2, header-rows: 1)[\n  #cell(rowspan: 2)[Head] #cell[a]\n  \
         #cell[b] #cell[c] #cell[d]\n]\n",
    );
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(lines.grids[0].header_rows, 2);
}

#[test]
fn a_row_continued_on_the_next_page_is_not_padded_to_parity() {
    let world = world(
        "grid { break-before: odd-page; row-breakable: true; }\n",
        &format!(
            "Intro.\n\n#grid(column-tracks: (1fr, 1fr))[\n  #cell[{}] #cell[Short]\n]\n",
            "Long words in a very tall cell. ".repeat(150)
        ),
    );
    let pages = pages(&world);
    // The intro, a blank page before the grid's odd page, then the row
    // on every page after it.
    assert!(pages.pages.len() >= 4, "{}", pages.pages.len());
    assert!(page_runs(&pages.pages[1]).is_empty());
    for page in &pages.pages[2..] {
        assert!(!page_runs(page).is_empty());
    }
}

#[test]
fn blocks_stand_for_cells() {
    let world = world(
        "",
        "#grid(column-tracks: 2)[\n  First cell.\n\n  Second cell.\n\n  - an item\n  - another\n\n  \
         #cell[Last]\n]\n",
    );
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(lines.grids[0].places.len(), 4);
    let page = &pages(&world).pages[0];
    let (a, b) = (find(page, "First").unwrap(), find(page, "Second").unwrap());
    assert!(close(a.y, b.y) && a.x < b.x);
    let pdf = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(pdf.diagnostics.is_empty(), "{:?}", pdf.diagnostics);
}

/// A header row looks the same on every page that repeats it (D-2049-1).
#[test]
fn repeated_header_rows_keep_the_look_of_their_cells() {
    let world = world(
        "cell:header { background: #112233; }\n",
        &format!(
            "#grid(column-tracks: 2)[\n| A | B |\n|---|---|\n{}]\n",
            "| 1 | 2 |\n".repeat(120)
        ),
    );
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2);
    for page in &pages.pages {
        let mut found = Vec::new();
        fills(&page.fragment, Point::zero(), &mut found);
        assert_eq!(found.len(), 2);
    }
}

#[test]
fn a_finished_cell_keeps_its_box_where_its_row_continues() {
    let world = world(
        "grid { row-breakable: true; border-top: none; border-bottom: none; }\ncell { background: #eeeeee; }\n",
        &format!(
            "#grid(column-tracks: (1fr, 1fr))[\n  #cell[Short] #cell[{}]\n]\n",
            "Long words in a very tall cell. ".repeat(150)
        ),
    );
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2);
    // Two cell boxes, each with its background, on every page.
    fn filled(fragment: &Fragment, out: &mut usize) {
        for (_, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                if group
                    .items
                    .iter()
                    .any(|(_, i)| matches!(i, FragmentItem::Shape { .. }))
                {
                    *out += 1;
                }
                filled(group, out);
            }
        }
    }
    for page in &pages.pages {
        let mut n = 0;
        filled(&page.fragment, &mut n);
        assert_eq!(n, 2);
    }
}

#[test]
fn ratio_tracks_of_a_nested_grid_need_no_width() {
    let world = world(
        "",
        "#grid(column-tracks: (auto, auto))[\n  #cell[#grid(column-tracks: (50%, 50%))[#cell[a] \
         #cell[b]]] #cell[Some words in the second column]\n]\n",
    );
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    let outer = lines
        .grids
        .iter()
        .find(|g| g.columns.len() == 2 && g.places.len() == 2);
    let outer = outer.unwrap();
    assert_eq!(outer.overflow, Abs::zero());
    assert!(outer.columns[0] < Abs::mm(60.0), "{:?}", outer.columns);
}

#[test]
fn the_base_look_rules_the_header_on_every_page() {
    let world = world("", &long_table(80, ""));
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2);
    // Each page has the rule under its header: a line as wide as the grid.
    fn rules(fragment: &Fragment, out: &mut usize) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(g) => rules(g, out),
                FragmentItem::Shape { .. } => *out += 1,
                _ => {}
            }
        }
    }
    let mut first = 0;
    rules(&pages.pages[0].fragment, &mut first);
    // The top border and the header rule.
    assert_eq!(first, 2);
    for page in &pages.pages[1..pages.pages.len() - 1] {
        let mut n = 0;
        rules(&page.fragment, &mut n);
        assert_eq!(n, 1, "the header rule alone");
    }
}

// ---- Pipe rows and data rows (#440) ----

/// Asserts that two documents lay out to the same pages, and builds both
/// without diagnostics.
#[track_caller]
fn same_pages(a: &str, b: &str, files: &[(&str, &str)]) {
    let build = |text: &str| {
        let mut world = world("", text);
        for (path, data) in files {
            world.set_file(path, data.as_bytes().to_vec()).unwrap();
        }
        let messages: Vec<String> = diagnostics(&world)
            .iter()
            .map(|d| d.message.to_string())
            .collect();
        assert!(
            messages.is_empty(),
            "diagnostics for {text:?}: {messages:?}"
        );
        pages(&world).hashes.to_vec()
    };
    assert_eq!(build(a), build(b), "{a}\n---\n{b}");
}

/// The five tables of `docs/design/table-syntax.md`, written with cells
/// (option A) and with pipe rows and data rows (option B).
#[test]
fn the_design_examples_lay_out_alike_in_both_forms() {
    // (a) A data table with a header row and units.
    same_pages(
        "#grid(column-tracks: (auto, 1fr, 1fr), header-rows: 1)[\n\
         \x20 #cell[Length $l$ / m] #cell[Period $T$ / s] #cell[$T^2$ / s²]\n\
         \x20 #cell[0.200] #cell[0.897] #cell[0.805]\n\
         \x20 #cell[0.250] #cell[1.003] #cell[1.006]\n]\n",
        "#grid(column-tracks: (auto, 1fr, 1fr), header-rows: 1)[\n\
         \x20 | Length $l$ / m | Period $T$ / s | $T^2$ / s² |\n\
         \x20 | 0.200          | 0.897          | 0.805      |\n\
         \x20 | 0.250          | 1.003          | 1.006      |\n]\n",
        &[],
    );
    // (b) A mark scheme whose cells hold paragraphs, a list and formulas.
    same_pages(
        "#grid(class: \"markscheme\", column-tracks: (auto, 1fr, auto), header-rows: 1)[\n\
         \x20 #cell[Question] #cell[Answer] #cell[Marks]\n\
         \x20 #cell[3(a)] #cell[\n    Use of $v = u + a t$.\n\n    $a = 18 / 6.0$\n  ] #cell[2]\n\
         \x20 #cell[3(b)] #cell[\n    Any two of:\n    - air resistance is ignored;\n    - $g$ is uniform.\n  ] #cell[2]\n]\n",
        "#grid(class: \"markscheme\", column-tracks: (auto, 1fr, auto))[\n\
         \x20 | Question | Answer | Marks |\n\
         \x20 |----------|--------|-------|\n\
         \x20 | 3(a) | #cell[\n      Use of $v = u + a t$.\n\n      $a = 18 / 6.0$\n    ] | 2 |\n\
         \x20 | 3(b) | #cell[\n      Any two of:\n      - air resistance is ignored;\n      - $g$ is uniform.\n    ] | 2 |\n]\n",
        &[],
    );
    // (c) Spans across columns and rows.
    same_pages(
        "#grid(column-tracks: 3, header-rows: 1)[\n\
         \x20 #cell[Kind] #cell[Source] #cell[Remedy]\n\
         \x20 #cell(rowspan: 2)[Random] #cell[Reaction time] #cell[Time ten swings]\n\
         \x20 #cell[Amplitude varies] #cell[Release from a mark]\n\
         \x20 #cell(colspan: 3)[Systematic errors are discussed below.]\n]\n",
        "#grid(column-tracks: 3, header-rows: 1)[\n\
         \x20 | Kind                      | Source           | Remedy              |\n\
         \x20 | #cell(rowspan: 2)[Random] | Reaction time    | Time ten swings     |\n\
         \x20                             | Amplitude varies | Release from a mark |\n\
         \x20 | #cell(colspan: 3)[Systematic errors are discussed below.] |\n]\n",
        &[],
    );
    // (d) A sparse table.
    same_pages(
        "#grid(column-tracks: 6, header-rows: 1)[\n\
         \x20 #cell[] #cell[Mon] #cell[Tue] #cell[Wed] #cell[Thu] #cell[Fri]\n\
         \x20 #cell[9:00] #cell[] #cell[Physics] #cell[] #cell[] #cell[Lab]\n\
         \x20 #cell[10:00] #cell[] #cell[] #cell[Maths] #cell[] #cell[]\n]\n",
        "#grid(column-tracks: 6, header-rows: 1)[\n\
         \x20 |       | Mon | Tue     | Wed   | Thu | Fri |\n\
         \x20 | 9:00  ||       Physics ||| Lab |\n\
         \x20 | 10:00 |     |         | Maths |     |     |\n]\n",
        &[],
    );
    // (e) A table from a data file, header included.
    let csv = [(
        "results.csv",
        "l,T,T2\n0.200,0.897,0.805\n0.250,1.003,1.006\n",
    )];
    same_pages(
        "#let data = csv(\"results.csv\")\n\
         #grid(column-tracks: data.first().len(), header-rows: 1)[\n\
         \x20 #for row in data { for value in row [#cell[#value]] }\n]\n",
        "#grid(rows: csv(\"results.csv\"), header: auto)\n",
        &csv,
    );
}

#[test]
fn data_rows_take_a_header_and_come_before_the_body() {
    same_pages(
        "#grid(column-tracks: 2, header-rows: 1)[\n\
         \x20 #cell[a] #cell[b]\n  #cell[1] #cell[2]\n  #cell[3] #cell[]\n  #cell[x] #cell[y]\n]\n",
        "#grid(header: ([a], \"b\"), rows: ((1, 2), (3,)))[\n  | x | y |\n]\n",
        &[],
    );
    // A row under a cell that spans rows leaves out its place.
    same_pages(
        "#grid(column-tracks: 2)[\n\
         \x20 #cell(rowspan: 2)[a] #cell[b]\n  #cell[c]\n]\n",
        "#grid(rows: ((cell(rowspan: 2)[a], [b]), ([c],)))\n",
        &[],
    );
}

#[test]
fn a_separator_line_marks_header_rows() {
    let long = |separator: bool, header: &str| {
        let mut text = format!("#grid(column-tracks: 2{header})[\n  | Head | Er |\n");
        if separator {
            text.push_str("  |------|----|\n");
        }
        for i in 0..80 {
            text.push_str(&format!("  | Row {i} | x |\n"));
        }
        text.push_str("]\n");
        text
    };
    same_pages(&long(true, ""), &long(false, ", header-rows: 1"), &[]);
    // It agrees with `header-rows`, or is an error.
    same_pages(
        &long(true, ", header-rows: 1"),
        &long(false, ", header-rows: 1"),
        &[],
    );
    let world = world("", &long(true, ", header-rows: 2"));
    let messages: Vec<String> = diagnostics(&world)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("marks 1 header row, but `header-rows` is 2")),
        "{messages:?}"
    );
}

#[test]
fn pipe_row_errors() {
    let errors = |text: &str| -> Vec<String> {
        diagnostics(&world("", text))
            .iter()
            .filter(|d| d.severity == folio::Severity::Error)
            .map(|d| d.message.to_string())
            .collect()
    };
    // Outside a grid's body, and in a cell inside one.
    assert_eq!(
        errors("| a | b |\n"),
        ["a pipe row makes cells only in a grid's body"]
    );
    assert_eq!(
        errors("#grid[#cell[\n| a |\n]]\n"),
        ["a pipe row makes cells only in a grid's body"]
    );
    // An escaped pipe is text.
    assert!(errors("\\| a | b |\n").is_empty());
    assert!(errors("#grid[\n  | a \\| b |\n]\n").is_empty());
    // Separator lines.
    assert_eq!(
        errors("#grid[\n  |---|\n  | a |\n]\n"),
        ["a `|---|` line marks the rows above it as header rows, but there are none"]
    );
    // A later line like it is a row of em dashes.
    same_pages(
        "#grid(header-rows: 1)[\n  | a |\n  | b |\n  | — |\n]\n",
        "#grid[\n  | a |\n  |---|\n  | b |\n  | --- |\n]\n",
        &[],
    );
    assert_eq!(
        errors("#grid[\n  #cell[a]\n  |---|\n]\n"),
        ["the rows above a `|---|` line must all be pipe rows"]
    );
    assert_eq!(
        errors("#grid(header: ([A], [B]))[\n  | H | I |\n  |---|---|\n  | 1 | 2 |\n]\n"),
        [
            "a `|---|` line cannot mark header rows in a grid with `rows` or `header`, whose rows \
             come before the body's"
        ]
    );
    assert_eq!(
        errors("#let t = grid.with(rows: ((1,),))\n#t[\n  | H |\n  |---|\n  | x |\n]\n"),
        [
            "a `|---|` line cannot mark header rows in a grid with `rows` or `header`, whose rows \
             come before the body's"
        ]
    );
    // Pipes after a block's `[` or a list marker are text.
    assert!(errors("#let n(v) = [|#v|]\n#n[x] #strong[|x|]\n- |v| is the speed\n").is_empty());
    // Data rows.
    for text in [
        "#grid(rows: ((cell(column: 2)[x],),))\n",
        "#grid(rows: ((cell(row: 1, column: 2)[x], [a]),))\n",
    ] {
        assert_eq!(
            errors(text),
            ["a cell of a row is placed by the row, not by `row` or `column`"]
        );
    }
    assert_eq!(
        errors("#grid(rows: (1, 2))\n"),
        ["row 1 of `rows`: a row is an array of cells, not an int"]
    );
    assert_eq!(
        errors("#grid(header: auto)\n"),
        ["`header: auto` makes the first row of `rows` the header row, but there is none"]
    );
    assert_eq!(
        errors("#grid(rows: ((1,),), header: auto, header-rows: 2)\n"),
        ["`header` makes one header row, but `header-rows` is 2"]
    );
}

#[test]
fn rows_in_a_named_body_and_through_with() {
    same_pages(
        "#grid(column-tracks: 2, body: [\n  | a | b |\n])\n",
        "#grid(column-tracks: 2)[\n  | a | b |\n]\n",
        &[],
    );
    // A `|---|` line agrees with `header-rows` applied through `.with`.
    same_pages(
        "#let t = grid.with(column-tracks: 2, header-rows: 1)\n#t[\n  | H | I |\n  |---|---|\n  | a | b |\n]\n",
        "#grid(column-tracks: 2, header-rows: 1)[\n  | H | I |\n  | a | b |\n]\n",
        &[],
    );
}

#[test]
fn a_body_of_pipe_rows_gives_the_grid_its_columns() {
    // Without `column-tracks`, each line is a row, as wide as the widest;
    // a short row ends with empty cells, and `|---|` marks the lines above.
    same_pages(
        "#grid(column-tracks: 3, header-rows: 1)[\n\
         \x20 #cell[A] #cell[B] #cell[]\n  #cell[1] #cell[2] #cell[3]\n]\n",
        "#grid[\n  | A | B |\n  |---|---|\n  | 1 | 2 | 3 |\n]\n",
        &[],
    );
    // Data rows and then the body's rows, with wider tracks: each row
    // starts a row of the grid.
    same_pages(
        "#grid(column-tracks: 3)[\n\
         \x20 #cell[1] #cell[2]\n  #cell(column: 1)[3] #cell[4]\n  #cell(column: 1)[a] #cell[b] #cell[c]\n]\n",
        "#grid(column-tracks: 3, rows: ((1, 2), (3, 4)))[\n  | a | b | c |\n]\n",
        &[],
    );
}

#[test]
fn more_pipe_row_errors() {
    let errors = |text: &str| -> Vec<String> {
        diagnostics(&world("", text))
            .iter()
            .filter(|d| d.severity == folio::Severity::Error)
            .map(|d| d.message.to_string())
            .collect()
    };
    assert_eq!(
        errors("#let t = grid.with(rows: ((1, 2),))\n#t(rows: ((3, 4, 5),))\n"),
        ["duplicate field `rows`"]
    );
    for text in [
        "#grid(column-tracks: 2)[\n  | #cell[a] #cell[b] |\n]\n",
        "#grid[\n  | a | x #cell(colspan: 2)[b] |\n]\n",
    ] {
        assert_eq!(
            errors(text),
            ["a cell of a pipe row that holds `#cell(..)[..]` holds nothing else"]
        );
    }
    assert_eq!(
        errors("#grid[\n  | a | #cell(column: 3)[b] |\n  #cell[c]\n]\n"),
        ["a cell of a row is placed by the row, not by `row` or `column`"]
    );
    // A span past the rows it is written with.
    for text in [
        "#grid(rows: ((cell(rowspan: 2)[A], [b]),))[\n  | c |\n]\n",
        "#grid[\n  | #cell(rowspan: 2)[A] | b |\n  #cell[c]\n]\n",
    ] {
        assert_eq!(
            errors(text),
            ["this cell spans 2 rows, past the last of the rows it is in"]
        );
    }
    assert_eq!(
        errors("#grid(rows: (([#cell[a] #cell[b]], [c]),))\n"),
        ["a cell of `rows` that holds `cell(..)[..]` holds nothing else"]
    );
    // Labels.
    assert_eq!(
        errors("#grid[\n  | a | b |\n  | c |\n  <t>\n]\n"),
        ["a label after a pipe row has no cell"]
    );
    assert!(errors("#grid[\n  | a | b | <t>\n]\nSee @t.\n").is_empty());
    assert_eq!(
        errors("#grid[\n  | a | #cell[b] <x> | <t>\n]\n"),
        ["this element already has a label"]
    );
    // A label at the end of a cell is the cell's, not the strong text's.
    let all = |text: &str| -> Vec<String> {
        diagnostics(&world("", text))
            .iter()
            .map(|d| d.message.to_string())
            .collect()
    };
    assert!(
        !all("#grid[\n  | *Total* <t> | 3 |\n]\nSee @t.\n")
            .iter()
            .any(|m| m.contains("strong")),
    );
    // A figure in a cell keeps its label.
    assert!(
        !all(
            "#grid(column-tracks: 2)[\n  | #figure(caption: [A])[x] <fig:a> | b |\n]\nSee @fig:a.\n"
        )
        .iter()
        .any(|m| m.contains("cell")),
    );
    // A pipe in brackets around strong text, in a cell.
    assert!(errors("#grid(column-tracks: 2)[\n  | [*a | b*] | c |\n]\n").is_empty());
    // A blank line ends a run of rows, and a span with it.
    assert_eq!(
        errors("#grid[\n  | #cell(rowspan: 2)[A] | b |\n\n  | c |\n]\n"),
        ["this cell spans 2 rows, past the last of the rows it is in"]
    );
    // A binding above a header line, and a row of dashes below it.
    assert!(
        errors(
            "#grid[\n  #let u = \"m\"\n  | L | #u |\n  |---|---|\n  | 1 | 2 |\n  | - | - |\n]\n"
        )
        .is_empty()
    );
    // Strong text in a cell keeps a pipe inside brackets.
    assert!(errors("#grid(column-tracks: 2)[\n  | *a [x | y]* | b |\n]\n").is_empty());
    // A `break` ends the row and the loop.
    assert!(
        errors("#for i in (1, 2) {\n  grid[\n| #if i == 1 { break } | #undefined |\n]\n}\n")
            .is_empty()
    );
}

#[test]
fn pipe_rows_among_other_blocks_keep_their_rows() {
    same_pages(
        "#grid(column-tracks: 3, header-rows: 1)[\n\
         \x20 #cell[Name] #cell[Mass] #cell[Unit]\n  #cell[Ann] #cell[3] #cell[kg]\n\
         \x20 #cell(colspan: 3)[Total]\n]\n",
        "#grid[\n  | Name | Mass | Unit |\n  |---|---|---|\n  | Ann | 3 | kg |\n\
         \x20 #cell(colspan: 3)[Total]\n]\n",
        &[],
    );
}

#[test]
fn more_than_a_thousand_data_rows() {
    let world = world("", "#grid(rows: range(1005).map(i => (str(i), \"x\")))\n");
    let messages: Vec<String> = diagnostics(&world)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(messages.is_empty(), "{messages:?}");
    // The last row is below the one before it.
    let pages = pages(&world);
    let last = pages.pages.last().unwrap();
    let (a, b) = (find(last, "1003").unwrap(), find(last, "1004").unwrap());
    assert!(b.y > a.y, "{a:?} {b:?}");
}

/// Pipe rows and cells in the body of a `#for`, `#while` or `#if` that
/// stands directly in a grid's body are that grid's rows and cells
/// (SPEC §7.4, D-596-1).
#[test]
fn rows_in_loops_and_conditions_are_the_grids() {
    let csv = [("results.csv", "l,T\n0.200,0.897\n0.250,1.003\n")];
    // A table from a loop, under a header row.
    same_pages(
        "#grid(column-tracks: 2, header-rows: 1)[\n\
         \x20 | $l$ / m | $T$ / s |\n\
         \x20 | 0.200 | 0.897 |\n\
         \x20 | 0.250 | 1.003 |\n]\n",
        "#let data = csv(\"results.csv\").slice(1)\n\
         #grid(column-tracks: 2)[\n\
         \x20 | $l$ / m | $T$ / s |\n\
         \x20 |---|---|\n\
         \x20 #for row in data [\n\
         \x20   | #row.at(0) | #row.at(1) |\n\
         \x20 ]\n]\n",
        &csv,
    );
    // Each iteration's rows are a run of their own, as rows that blank
    // lines part are: each row starts a row of the grid, even after a
    // shorter one. A condition in the loop chooses rows too.
    same_pages(
        "#grid(column-tracks: 2)[\n  | a | b |\n\n  | c |\n\n  | d | e |\n]\n",
        "#grid(column-tracks: 2)[\n  #for r in ((\"a\", \"b\"), (\"c\",), (\"d\", \"e\")) [\n    \
         #if r.len() == 2 [\n      | #r.at(0) | #r.at(1) |\n    ] else [\n      | #r.at(0) |\n    ]\n  ]\n]\n",
        &[],
    );
    // A condition, its `else if` and `else`, a `while` loop, and cells.
    same_pages(
        "#grid(column-tracks: 2)[\n  | a | b |\n  | e | f |\n  | 0 | 0 |\n  | 1 | 1 |\n  #cell[g] #cell[h]\n]\n",
        "#let n = 0\n\
         #grid(column-tracks: 2)[\n\
         \x20 #if n > 0 [ | x | y | ] else if n == 0 [\n\
         \x20   | a | b |\n\
         \x20   | e | f |\n\
         \x20 ] else [ | z | z | ]\n\
         \x20 #while n < 2 [\n    | #n | #n |\n    #(n += 1)\n  ]\n\
         \x20 #if true [#cell[g] #cell[h]]\n]\n",
        &[],
    );
    // In a project with variants, a row for one variant only.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#grid(column-tracks: 2)[\n  | a | b |\n  #if variant == \"markscheme\" [\n    | c | d |\n  ]\n]\n",
        )
        .unwrap();
    for variant in ["exam", "markscheme"] {
        let name = folio::Name::new(variant).unwrap();
        let compiled = folio::compile(&world, Target::Pdf, Some(&name)).unwrap();
        let errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == folio::Severity::Error)
            .map(|d| d.message.to_string())
            .collect();
        assert!(errors.is_empty(), "{variant}: {errors:?}");
    }
}

#[test]
fn rows_in_loops_are_checked() {
    let errors = |text: &str| -> Vec<String> {
        diagnostics(&world("", text))
            .iter()
            .filter(|d| d.severity == folio::Severity::Error)
            .map(|d| d.message.to_string())
            .collect()
    };
    // A `|---|` line in a loop.
    assert_eq!(
        errors("#grid[\n  #for i in (1, 2) [\n    | a |\n    |---|\n  ]\n]\n"),
        ["a `|---|` line marks header rows only directly in a grid's body"]
    );
    // A loop that is not directly in a grid's body: in a cell, or as an
    // argument.
    assert_eq!(
        errors("#grid[\n  | #for i in (1,) [\n    | a |\n  ] |\n]\n"),
        ["a pipe row makes cells only in a grid's body"]
    );
    assert_eq!(
        errors("#for i in (1,) [\n  | a |\n]\n"),
        ["a pipe row makes cells only in a grid's body"]
    );
    // A grid in a loop's body is a grid of its own.
    assert!(errors("#grid[\n  #for i in (1,) [\n    #grid[\n      | a |\n      |---|\n      | b |\n    ]\n  ]\n]\n").is_empty());
}

/// A world with the variants `exam` and `markscheme`, built for one.
fn variant_hashes(text: &str, variant: &str) -> (Vec<u64>, Vec<String>) {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", PAGE).unwrap();
    world.set_source("main.fol", text).unwrap();
    let name = folio::Name::new(variant).unwrap();
    let compiled = folio::compile(&world, Target::Pdf, Some(&name)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let pages = folio::pages(&world, Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    (pages.hashes.to_vec(), messages)
}

/// `#in-variant` and `#except-variant` directly in a grid's body give
/// their rows and cells to the grid in the variants they name, and nothing
/// in the others (SPEC §7.4, D-596-2).
#[test]
fn rows_and_cells_for_some_variants_are_the_grids() {
    let source = "#grid(column-tracks: 2)[\n\
                  \x20 | a | b |\n\
                  \x20 #in-variant(\"markscheme\")[\n    | c | d |\n  ]\n\
                  \x20 #except-variant(variant: \"markscheme\", body: [#cell[e] #cell[f]])\n\
                  \x20 | g | h |\n]\n";
    let (exam, messages) = variant_hashes(source, "exam");
    assert!(messages.is_empty(), "{messages:?}");
    let (written, _) = variant_hashes(
        "#grid(column-tracks: 2)[\n  | a | b |\n  #cell[e] #cell[f]\n  | g | h |\n]\n",
        "exam",
    );
    assert_eq!(exam, written);
    let (scheme, messages) = variant_hashes(source, "markscheme");
    assert!(messages.is_empty(), "{messages:?}");
    let (written, _) = variant_hashes(
        "#grid(column-tracks: 2)[\n  | a | b |\n\n  | c | d |\n\n  | g | h |\n]\n",
        "markscheme",
    );
    assert_eq!(scheme, written);

    // A name no variant has, and fields the call cannot give.
    let (_, messages) = variant_hashes("#grid[\n  #in-variant(\"slides\")[| a |]\n]\n", "exam");
    assert_eq!(messages, ["no variant `slides` is declared"]);
    let (_, messages) = variant_hashes(
        "#grid[\n  #in-variant(\"exam\", class: \"x\")[| a |]\n]\n",
        "exam",
    );
    assert_eq!(
        messages,
        ["in a grid's body, `#in-variant` takes only variants or switches, and its rows or cells"]
    );
    // Elsewhere, and in a cell, `#in-variant` is the element it was.
    let (_, messages) = variant_hashes(
        "#in-variant(\"slides\")[a]\n\n#grid[\n  | #in-variant(\"slides\")[b] |\n]\n",
        "exam",
    );
    assert_eq!(
        messages,
        [
            "no variant `slides` is declared, so this `in-variant` is never shown",
            "no variant `slides` is declared, so this `in-variant` is never shown"
        ]
    );
}

/// The stroked lines of a page, each with how far below the top of the
/// box it is drawn in it lies.
fn strokes(fragment: &Fragment, out: &mut Vec<Abs>) {
    for (pos, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => strokes(group, out),
            FragmentItem::Shape { shape, .. } if shape.stroke.is_some() => {
                let y = shape
                    .path
                    .0
                    .iter()
                    .map(|el| match el {
                        folio_component::PathItem::MoveTo(p)
                        | folio_component::PathItem::LineTo(p) => p.y,
                        _ => Abs::zero(),
                    })
                    .fold(Abs::zero(), Abs::max);
                out.push(pos.y + y);
            }
            _ => {}
        }
    }
}

/// A nested grid that breaks across pages is open at the foot of every
/// page but its last: neither it nor the cell around it draws its bottom
/// border there (#593).
#[test]
fn a_nested_grid_across_pages_stays_open() {
    let mut inner = String::from("#grid(column-tracks: (auto, 1fr))[\n");
    for i in 1..=50 {
        inner.push_str(&format!("#cell[In {i}] #cell[V {i}]\n"));
    }
    inner.push_str("]\n");
    let world = world(
        "grid { row-breakable: true; }\n.outer { border-bottom: 2pt solid #ff0000; }\n",
        &format!(
            "#grid(column-tracks: (1fr, 1fr))[\n#cell(class: \"outer\")[{inner}] #cell[Beside]\n]\n"
        ),
    );
    let pages = pages(&world);
    assert!(pages.pages.len() >= 3, "{} pages", pages.pages.len());
    for (i, page) in pages.pages.iter().enumerate() {
        let mut lines = Vec::new();
        strokes(&page.fragment, &mut lines);
        let bottoms = lines.iter().filter(|y| y.to_pt() > 1.0).count();
        if i + 1 < pages.pages.len() {
            assert_eq!(bottoms, 0, "page {i}: {lines:?}");
        } else {
            // The outer cell's border, the inner grid's and the outer
            // grid's close on the last page.
            assert!(bottoms >= 3, "page {i}: {lines:?}");
        }
    }
    let last = pages.pages.len() - 1;
    assert!(find(&pages.pages[last], "In 50").is_some());
}

fn page_of(pages: &Pages, text: &str) -> Option<usize> {
    pages.pages.iter().position(|p| find(p, text).is_some())
}

/// `break-before: page` on a block at the start of a cell breaks before
/// its row; inside a cell, it breaks the row where rows may break, and is reported where they may not (#593).
#[test]
fn a_page_break_in_a_cell_breaks_its_row_or_is_reported() {
    let style = ".pb { break-before: page; }\n";
    let at_start = world(
        style,
        "#grid(column-tracks: (1fr, 1fr))[\n#cell[Alpha] #cell[Beta]\n\
         #cell[#figure(class: \"pb\")[Moved.]] #cell[Delta]\n]\n",
    );
    let pages_a = pages(&at_start);
    assert_eq!(page_of(&pages_a, "Alpha"), Some(0));
    assert_eq!(page_of(&pages_a, "Moved."), Some(1));
    assert_eq!(page_of(&pages_a, "Delta"), Some(1));

    let text = "#grid(column-tracks: (1fr, 1fr))[\n#cell[First words.\n\n\
                #figure(class: \"pb\")[Moved.]] #cell[Beside]\n]\n";
    let breaking = world(&format!("{style}grid {{ row-breakable: true; }}\n"), text);
    let pages_b = pages(&breaking);
    assert_eq!(page_of(&pages_b, "First"), Some(0));
    assert_eq!(page_of(&pages_b, "Beside"), Some(0));
    assert_eq!(page_of(&pages_b, "Moved."), Some(1));
    assert!(!codes(&breaking).contains(&"page-overflow".to_owned()));

    let unbreaking = world(style, text);
    let pages_c = pages(&unbreaking);
    assert_eq!(page_of(&pages_c, "Moved."), Some(0));
    let warned: Vec<String> = diagnostics(&unbreaking)
        .iter()
        .filter(|d| d.message.contains("asks for a page break inside a row"))
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
}

/// The cells beside one that asks for a page break inside it go on as far
/// as the page has room, and on the next pages, whichever of them is the
/// tallest; and where two cells ask for one, each stops at its own (#1206).
#[test]
fn cells_beside_a_page_break_go_on() {
    let style = ".pb { break-before: page; }\ngrid { row-breakable: true; }\n";
    let broken = "First.\n\n#figure(class: \"pb\")[Moved.]\n\nAfter.";
    let make = |cells: &[&str]| {
        let cells: String = cells.iter().map(|c| format!("#cell[{c}]\n")).collect();
        let text = format!("#grid(column-tracks: (1fr, 1fr))[\n{cells}]\n\nBelow.\n");
        pages(&world(style, &text))
    };
    let lines = |n: usize| -> String { (0..n).map(|i| format!("Line{i}.\n\n")).collect() };
    let places = |pages: &Pages, texts: &[&str]| -> Vec<Option<usize>> {
        texts.iter().map(|t| page_of(pages, t)).collect()
    };
    // A cell taller than all of the other, which ends on the first page.
    let tall = lines(8);
    for cells in [[broken, tall.as_str()], [tall.as_str(), broken]] {
        let laid = make(&cells);
        assert_eq!(
            places(
                &laid,
                &["First.", "Line0.", "Line7.", "Moved.", "After.", "Below."]
            ),
            [Some(0), Some(0), Some(0), Some(1), Some(1), Some(1)]
        );
        assert_eq!(laid.pages.len(), 2);
    }
    // One that goes on past the page: the rest of both share the next.
    let long = lines(150);
    let laid = make(&[broken, &long]);
    let first = (0..150)
        .take_while(|i| page_of(&laid, &format!("Line{i}.")) == Some(0))
        .count();
    let alone = make(&["First.", &long]);
    let plain = (0..150)
        .take_while(|i| page_of(&alone, &format!("Line{i}.")) == Some(0))
        .count();
    assert!(first > 10, "{first}");
    assert_eq!(first, plain);
    assert_eq!(places(&laid, &["Moved.", "After."]), [Some(1), Some(1)]);
    assert_eq!(laid.pages.len(), alone.pages.len());
    // Two breaks at different heights end the same page.
    let later = format!("{}#figure(class: \"pb\")[Later.]", lines(5));
    let laid = make(&[broken, &later]);
    assert_eq!(
        places(&laid, &["First.", "Line4.", "Moved.", "Later."]),
        [Some(0), Some(0), Some(1), Some(1)]
    );
    assert_eq!(laid.pages.len(), 2);
    // After a block that adds no height, at the top of cells without padding.
    let bare = "cell { padding: 0pt; }\n.e { space-before: 0pt; space-after: 0pt; }\n";
    let empty = world(
        &format!("{style}{bare}"),
        "#grid(column-tracks: (1fr, 1fr))[\n\
         #cell[#figure(class: \"e\")[]\n\n#figure(class: \"pb e\")[Moved.]] #cell[]\n]\n",
    );
    assert_eq!(page_of(&pages(&empty), "Moved."), Some(1));
    // Inside a grid nested in a cell of another.
    let inner = format!("#grid(column-tracks: (1fr, 1fr))[#cell[{broken}] #cell[Inner.]]");
    let laid = make(&[&inner, &tall]);
    assert_eq!(
        places(&laid, &["First.", "Inner.", "Line7.", "Moved.", "Below."]),
        [Some(0), Some(0), Some(0), Some(1), Some(1)]
    );
    assert_eq!(laid.pages.len(), 2);
}

/// A cell that waits at its page break costs the row nothing, though the
/// block before the break keeps with it, and its content past the break
/// takes no room beside the other cells (#1206).
#[test]
fn a_cell_that_waits_at_its_page_break_is_free() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 .tall { min-height: 150mm; keep-together: true; }\n\
                 grid { row-breakable: true; }\ncell { background: #dddddd; }\n";
    let lines = |n: usize| -> String { (0..n).map(|i| format!("Line{i}.\n\n")).collect() };
    let make = |before: &str, first: &str, second: &str| {
        let text = format!(
            "{before}#grid(column-tracks: (1fr, 1fr))[\n#cell[{first}]\n#cell[{second}]\n]\n"
        );
        pages(&world(style, &text))
    };
    let broken = "Head.\n\n= Title\n\n#figure(class: \"pb\")[Moved.]";
    let laid = make("", broken, &lines(80));
    let alone = make("", "Head.", &lines(80));
    assert_eq!(laid.pages.len(), alone.pages.len());
    assert_eq!(page_of(&laid, "Title"), Some(0));
    assert_eq!(page_of(&laid, "Moved."), Some(1));

    let before = lines(8);
    let broken = format!("Head.\n\n#figure(class: \"pb\")[Moved.]\n\n{}", lines(60));
    let second = "Short.\n\n#figure(class: \"tall\")[Tall.]";
    let laid = make(&before, &broken, second);
    assert_eq!(page_of(&laid, "Short."), Some(0));
    assert_eq!(page_of(&laid, "Tall."), Some(1));
    let mut boxes = Vec::new();
    fills(
        &laid.pages[0].fragment,
        Point::new(Abs::zero(), Abs::zero()),
        &mut boxes,
    );
    let text = find(&laid.pages[0], "Short.").unwrap();
    let foot = boxes.iter().map(|(b, _)| b[3]).fold(0.0, f64::max);
    assert!(foot > text.y.to_pt(), "{boxes:?}");
    assert!(foot < text.y.to_pt() + 30.0, "{foot} {text:?}");
}

/// A page break in a cell moves the rows below it, which a spanning cell
/// joins to its row, on to the next page with the rest of the cell, below
/// it; the spanning cell goes on (#1206).
#[test]
fn rows_below_a_page_break_wait_for_the_rest_of_its_cell() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 grid { row-breakable: true; }\n";
    let lines =
        |name: &str, n: usize| -> String { (0..n).map(|i| format!("{name}{i}.\n\n")).collect() };
    for below in [1, 40] {
        for spanning in [1, 12] {
            let text = format!(
                "#grid(column-tracks: (1fr, 1fr))[\n#cell(rowspan: 2)[{}]\n\
                 #cell[First.\n\n#figure(class: \"pb\")[Moved.]\n\n{}]\n#cell[{}]\n]\n",
                lines("Span", spanning),
                lines("After", 3),
                lines("Second", below)
            );
            let laid = pages(&world(style, &text));
            assert_eq!(page_of(&laid, "First."), Some(0));
            let last = format!("Span{}.", spanning - 1);
            assert_eq!(page_of(&laid, &last), Some(0));
            for text in ["Moved.", "After2.", "Second0."] {
                assert_eq!(page_of(&laid, text), Some(1), "{text}");
            }
            let y = |text: &str| find(&laid.pages[1], text).unwrap().y.to_pt();
            let gap = y("Second0.") - y("After2.");
            assert!((10.0..60.0).contains(&gap), "{gap}");
        }
    }
}

/// The rows that wait start right below what is left of the cells above
/// them, however tall a cell of those rows was that has ended (#1206).
#[test]
fn rows_that_wait_start_below_what_is_left_above() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 grid { row-breakable: true; }\n";
    let lines: String = (0..14).map(|i| format!("Beside{i}.\n\n")).collect();
    let late = format!("{lines}#figure(class: \"pb\")[Late.]");
    for beside in [&lines, &late] {
        let text = format!(
            "#grid(column-tracks: (1fr, 1fr, 1fr))[\n#cell(rowspan: 2)[Span.]\n\
             #cell[First.\n\n#figure(class: \"pb\")[Moved.]\n\nAfter.]\n#cell[{beside}]\n\
             #cell[Second.] #cell[Third.]\n]\n"
        );
        let laid = pages(&world(style, &text));
        assert_eq!(laid.pages.len(), 2);
        assert_eq!(page_of(&laid, "Beside13."), Some(0));
        let y = |text: &str| find(&laid.pages[1], text).unwrap().y.to_pt();
        let gap = y("Second.") - y("After.");
        assert!((10.0..60.0).contains(&gap), "{gap}");
        assert!((y("Second.") - y("Third.")).abs() < 0.01);
    }
}

/// Where a row goes on after a page break in one of its cells, the boxes of
/// its other cells reach the foot of its part too (#1206).
#[test]
fn boxes_beside_a_page_break_reach_the_foot_of_the_row() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 grid { row-breakable: true; }\ncell { background: #dddddd; }\n";
    let lines: String = (0..6).map(|i| format!("Span{i}.\n\n")).collect();
    let text = format!(
        "#grid(column-tracks: (1fr, 1fr, 1fr))[\n#cell(rowspan: 2)[{lines}]\n\
         #cell[First.\n\n#figure(class: \"pb\")[Moved.]\n\nAfter.]\n#cell[Mid.]\n\
         #cell[Second.] #cell[Third.]\n]\n"
    );
    let laid = pages(&world(style, &text));
    let mut boxes = Vec::new();
    let origin = Point::new(Abs::zero(), Abs::zero());
    fills(&laid.pages[0].fragment, origin, &mut boxes);
    assert_eq!(boxes.len(), 3, "{boxes:?}");
    assert!(
        boxes
            .iter()
            .all(|(b, _)| (b[3] - boxes[0].0[3]).abs() < 0.01),
        "{boxes:?}"
    );
    // On the next page too, where the rest of the row stands: its two boxes
    // are level, and end where the next row's start.
    let mut boxes = Vec::new();
    fills(&laid.pages[1].fragment, origin, &mut boxes);
    let right: Vec<[f64; 4]> = {
        let left = boxes
            .iter()
            .map(|(b, _)| b[0])
            .fold(f64::INFINITY, f64::min);
        (boxes.iter().map(|(b, _)| *b))
            .filter(|b| b[0] > left + 1.0)
            .collect()
    };
    assert_eq!(right.len(), 4, "{boxes:?}");
    let top = right.iter().map(|b| b[1]).fold(f64::INFINITY, f64::min);
    let (rest, next): (Vec<[f64; 4]>, Vec<[f64; 4]>) =
        right.iter().partition(|b| b[1] < top + 0.01);
    assert_eq!((rest.len(), next.len()), (2, 2), "{boxes:?}");
    for b in rest {
        assert!((b[3] - next[0][1]).abs() < 0.01, "{boxes:?}");
    }
}

/// The rows that wait keep the heights the grid gives them (#1206).
#[test]
fn rows_that_wait_keep_their_heights() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 grid { row-breakable: true; row-tracks: auto 100pt auto; }\n";
    let text = "#grid(column-tracks: (1fr, 1fr))[\n#cell(rowspan: 3)[Span.]\n\
                #cell[First.\n\n#figure(class: \"pb\")[Moved.]]\n#cell[Second.]\n\
                #cell[Third.]\n]\n";
    let laid = pages(&world(style, text));
    let y = |text: &str| find(&laid.pages[1], text).unwrap().y.to_pt();
    let gap = y("Third.") - y("Second.");
    assert!((gap - 100.0).abs() < 0.1, "{gap}");
    assert!((10.0..60.0).contains(&(y("Second.") - y("Moved."))));
}

/// So does the row that breaks: what is left of its height stands above
/// the rows that wait (#1206).
#[test]
fn a_row_that_breaks_keeps_its_height() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 grid { row-breakable: true; row-tracks: 200pt auto; }\n";
    let text = "#grid(column-tracks: (1fr, 1fr))[\n#cell(rowspan: 2)[Span.]\n\
                #cell[First.\n\n#figure(class: \"pb\")[Moved.]]\n#cell[Second.]\n]\n";
    let laid = pages(&world(style, text));
    let y = |text: &str| find(&laid.pages[1], text).unwrap().y.to_pt();
    let gap = y("Second.") - y("Moved.");
    assert!((130.0..200.0).contains(&gap), "{gap}");
}

/// The box of a cell that ended beside a page break goes on with its row
/// on the next page, also where only a spanning cell holds the row below
/// (#1206).
#[test]
fn a_box_goes_on_above_a_row_of_spanning_cells() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 grid { row-breakable: true; }\ncell { background: #dddddd; }\n";
    let text = "#grid(column-tracks: (1fr, 1fr, 1fr))[\n#cell(rowspan: 2)[Span.]\n\
                #cell[First.\n\n#figure(class: \"pb\")[Moved.]\n\nAfter.]\n#cell[Mid.]\n]\n";
    let laid = pages(&world(style, text));
    let mut boxes = Vec::new();
    let origin = Point::new(Abs::zero(), Abs::zero());
    fills(&laid.pages[1].fragment, origin, &mut boxes);
    assert_eq!(boxes.len(), 3, "{boxes:?}");
}

/// A cell that ends beside a page break has no bottom border at the page's
/// foot, as its row goes on: the page draws as much border for it as for
/// the cell that breaks (SPEC §7.4, #1206).
#[test]
fn a_box_beside_a_page_break_stays_open_at_the_foot() {
    let count = |mid: &str| {
        let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                     grid { row-breakable: true; border-top: none; border-bottom: none; }\n\
                     cell { border: 3pt solid #ff0000; }\n";
        let text = format!(
            "#grid(column-tracks: (1fr, 1fr))[\n\
             #cell[First.\n\n#figure(class: \"pb\")[Moved.]]\n#cell[{mid}]\n]\n"
        );
        let laid = pages(&world(style, &text));
        shapes(&laid.pages[0].fragment)
    };
    // The same boxes, once around a cell that ends and once around one
    // that breaks too.
    let ends = count("Mid.");
    let breaks = count("Mid.\n\n#figure(class: \"pb\")[More.]");
    assert_eq!(ends, breaks);
}

/// The boxes inside a cell that breaks, of blocks and of the cells of a
/// grid nested in it, reach the foot of the cell's part (SPEC §7.4, #1206).
#[test]
fn boxes_inside_a_cell_that_breaks_reach_its_foot() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 grid { row-breakable: true; }\ncell { padding: 4pt; background: #dddddd; }\n\
                 .bx { padding: 4pt; background: #eeeeee; }\n";
    let lines: String = (0..10).map(|i| format!("Line{i}.\n\n")).collect();
    let broken = "First.\n\n#figure(class: \"pb\")[Moved.]\n\nAfter.";
    for inner in [
        format!("#section(class: \"bx\")[{broken}]"),
        format!("#grid(column-tracks: (1fr, 1fr))[#cell[{broken}] #cell[Inner.]]"),
    ] {
        let text =
            format!("#grid(column-tracks: (1fr, 1fr))[\n#cell[{inner}]\n#cell[{lines}]\n]\n");
        let laid = pages(&world(style, &text));
        assert_eq!(page_of(&laid, "Line9."), Some(0));
        assert_eq!(page_of(&laid, "Moved."), Some(1));
        let mut boxes = Vec::new();
        let origin = Point::new(Abs::zero(), Abs::zero());
        fills(&laid.pages[0].fragment, origin, &mut boxes);
        assert!(boxes.len() >= 3, "{boxes:?}");
        assert!(
            boxes
                .iter()
                .all(|(b, _)| (b[3] - boxes[0].0[3]).abs() < 0.01),
            "{boxes:?}"
        );
    }
}

/// How many shapes a fragment and its descendants draw.
fn shapes(fragment: &Fragment) -> usize {
    (fragment.items.iter())
        .map(|(_, item)| match item {
            FragmentItem::Group(group) => shapes(group),
            FragmentItem::Shape { .. } => 1,
            _ => 0,
        })
        .sum()
}

/// A page break in a breakable row nested in one that may not break is not
/// made where the outer row, too tall for its page, breaks all the same
/// (#593, #1206).
#[test]
fn no_break_in_a_row_nested_in_one_that_may_not_break() {
    let style = "page { page-size: A5; }\n.pb { break-before: page; }\n\
                 .rows { row-breakable: true; }\n";
    let lines: String = (0..60).map(|i| format!("Line{i}.\n\n")).collect();
    let text = format!(
        "#grid(column-tracks: (1fr,))[\n#cell[#grid(class: \"rows\", column-tracks: (1fr, 1fr))[\
         #cell[First.\n\n#figure(class: \"pb\")[Moved.]\n\nAfter.] #cell[{lines}]]]\n]\n"
    );
    let laid = pages(&world(style, &text));
    for text in ["First.", "Moved.", "After."] {
        assert_eq!(page_of(&laid, text), Some(0), "{text}");
    }
    assert!(page_of(&laid, "Line59.") > Some(0));
}

/// A page break asked for at the start of a grid nested at a cell's start
/// breaks before the row; one inside a nested grid whose rows may not
/// break is reported; and one on a block that adds no height inside a
/// breakable row still breaks it (#593).
#[test]
fn page_breaks_in_nested_cells() {
    let style = ".pb { break-before: page; }\n";
    let at_start = world(
        style,
        "Before.\n\n#grid(column-tracks: (1fr, 1fr))[\n#cell[#grid(column-tracks: (1fr))[\
         #cell[#figure(class: \"pb\")[Moved.]]]] #cell[Delta]\n]\n",
    );
    let pages_a = pages(&at_start);
    assert_eq!(page_of(&pages_a, "Before."), Some(0));
    assert_eq!(page_of(&pages_a, "Moved."), Some(1));

    let nested = world(
        style,
        "#grid(column-tracks: (1fr, 1fr))[\n#cell[First.\n\n#grid(column-tracks: (1fr))[\
         #cell[Inner.\n\n#figure(class: \"pb\")[Moved.]]]] #cell[Delta]\n]\n",
    );
    assert_eq!(page_of(&pages(&nested), "Moved."), Some(0));
    let warned = diagnostics(&nested)
        .iter()
        .filter(|d| d.message.contains("asks for a page break inside a row"))
        .count();
    assert_eq!(warned, 1);

    let empty = world(
        &format!(
            "{style}grid {{ row-breakable: true; }}\n.e {{ space-before: 0pt; space-after: 0pt; }}\n"
        ),
        "#grid(column-tracks: (1fr, 1fr))[\n#cell[First.\n\n#figure(class: \"pb e\")[]\n\n\
         Second.] #cell[Beside]\n]\n",
    );
    let pages_e = pages(&empty);
    assert_eq!(page_of(&pages_e, "First."), Some(0));
    assert_eq!(page_of(&pages_e, "Second."), Some(1));
}

/// A block that `display: none` hides by the rules that do not test
/// columns takes no column and stays hidden, though a rule that sees the
/// column of the block before it would show it again: it has no column to
/// be shown in (SPEC §7.4, #753).
#[test]
fn a_block_hidden_without_columns_stays_hidden() {
    let shown = |style: &str, text: &str| -> Vec<String> {
        let world = world(style, text);
        let pages = pages(&world);
        page_runs(&pages.pages[0])
            .into_iter()
            .map(|(_, t)| t)
            .collect()
    };
    let has = |runs: &[String], text: &str| runs.iter().any(|t| t.starts_with(text));
    let runs = shown(
        "cell + cell { display: none; }\n\
         cell:nth-col(1) + cell { display: block; }\n",
        "#grid(column-tracks: 2)[\n  #cell[Alpha] #cell[Beta] #cell[Gamma]\n]\n",
    );
    assert!(has(&runs, "Alpha"), "{runs:?}");
    assert!(!has(&runs, "Beta") && !has(&runs, "Gamma"), "{runs:?}");
    // Nor does a rule on its own column show it: it has none.
    let runs = shown(
        "cell + cell { display: none; }\n\
         cell:nth-col(2) { display: block; }\n",
        "#grid(column-tracks: 2)[\n  #cell[Alpha] #cell[Beta]\n]\n",
    );
    assert!(has(&runs, "Alpha"), "{runs:?}");
    assert!(!has(&runs, "Beta"), "{runs:?}");
}

/// The filled shapes of a fragment and its descendants: each one's bounds
/// on the page and where its outline starts, in painting order.
fn fills(fragment: &Fragment, at: Point, out: &mut Vec<([f64; 4], Point)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => fills(group, here, out),
            FragmentItem::Shape { shape, .. } if shape.fill.is_some() => {
                let points: Vec<Point> = shape
                    .path
                    .0
                    .iter()
                    .filter_map(|i| match i {
                        folio_component::PathItem::MoveTo(p)
                        | folio_component::PathItem::LineTo(p) => Some(here + *p),
                        _ => None,
                    })
                    .collect();
                let xs = points.iter().map(|p| p.x.to_pt());
                let ys = points.iter().map(|p| p.y.to_pt());
                let bounds = [
                    xs.clone().fold(f64::INFINITY, f64::min),
                    ys.clone().fold(f64::INFINITY, f64::min),
                    xs.fold(f64::NEG_INFINITY, f64::max),
                    ys.fold(f64::NEG_INFINITY, f64::max),
                ];
                out.push((bounds, points[0]));
            }
            _ => {}
        }
    }
}

/// A ratio radius on a grid that stands whole on its page is of its box's
/// shorter side, as the grid's own box takes it, so that the background of
/// a cell in its corner follows the grid's corner and does not spill out
/// of it (SPEC §7.2, D-1630-1).
#[test]
fn corner_cells_follow_a_whole_grids_ratio_radius() {
    assert_corner_cell_follows_grid("");
}

/// So do they where `grid-snap: rows` makes the grid's rows whole lines
/// of the baseline grid tall, taller than their cells (#1668).
#[test]
fn corner_cells_follow_a_snapped_grids_ratio_radius() {
    assert_corner_cell_follows_grid("page { baseline-grid: 17pt; }\ngrid { grid-snap: rows; }\n");
}

/// Checks that the top-left cell of a wide grid with `border-radius: 50%`,
/// styled further by `style`, is rounded as the grid's corner is.
fn assert_corner_cell_follows_grid(style: &str) {
    let world = world(
        &format!(
            "grid {{ background: #eeeeee; border: none; padding: 0pt; border-radius: 50%; }}\n\
             cell {{ background: #ff0000; padding: 2pt; }}\n{style}"
        ),
        "#grid(column-tracks: (1fr, 1fr))[\n  | A \\ A \\ A \\ A | B |\n  | C | D |\n]\n",
    );
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
    let mut out = Vec::new();
    fills(&pages.pages[0].fragment, Point::zero(), &mut out);
    let area = |b: &[f64; 4]| (b[2] - b[0]) * (b[3] - b[1]);
    let (grid, grid_start) = *out
        .iter()
        .max_by(|a, b| area(&a.0).total_cmp(&area(&b.0)))
        .unwrap();
    // The grid is far wider than it is tall, its radii half its height,
    // and its first row more than half of it, so that a ratio of its width
    // would round the corner cell more than the grid's corner.
    assert!(grid[2] - grid[0] > 2.0 * (grid[3] - grid[1]), "{grid:?}");
    let (cell, cell_start) = *out
        .iter()
        .find(|(b, _)| {
            area(b) < area(&grid) && (b[0] - grid[0]).abs() < 1e-3 && (b[1] - grid[1]).abs() < 2.0
        })
        .unwrap_or_else(|| panic!("no cell in the grid's top-left corner: {out:?}"));
    assert!(cell[3] - cell[1] > (grid[3] - grid[1]) / 2.0, "{cell:?}");
    // Both outlines start where their top-left corner's curve meets the
    // top side, as far along it as the corner's radius: the cell's, the
    // grid's less the grid's top border, on which the cell stands.
    let radius = |start: Point, b: &[f64; 4]| start.x.to_pt() - b[0];
    let (g, c) = (radius(grid_start, &grid), radius(cell_start, &cell));
    let border = cell[1] - grid[1];
    assert!(
        (g - border - c).abs() < 1e-3,
        "grid {g} cell {c} border {border} ({grid:?}, {cell:?})"
    );
}
