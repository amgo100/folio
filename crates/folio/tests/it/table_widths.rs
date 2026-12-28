//! Tables as wide as the region they are set in (SPEC §7.1, §7.4, §13.2,
//! #1955, #851): a column of a column set, on an element, on the page of a
//! master or nested, and a block that takes in the margin column.

use folio::{Diagnostic, Fragment, FragmentItem, Pages, Point, Target, World};

/// A page with a body 100mm by 120mm from 20mm on the left, and a margin
/// column 25mm wide 5mm to its right, or to its left on the left-hand
/// pages of a two-sided document.
const PAGE: &str = "page { page-size: 160mm 160mm; margin-top: 20mm; margin-bottom: 20mm; \
                    margin-inner: 20mm; margin-outer: 40mm; \
                    margin-column: outer, width 25mm, gap 5mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n\
                    section.two { columns: 2; column-gap: 10mm; column-fill: auto; }\n\
                    .wide { extend: outer; }\n\
                    cell { align: start; }\n";

const LEFT: f64 = 20.0;
const BODY: f64 = 100.0;
const COLUMN: f64 = 45.0;
const WIDE: f64 = 130.0;

/// A table of two equal tracks, whose first row holds `a` and `b`.
fn table(class: &str, a: &str, b: &str) -> String {
    format!("#grid(class: \"{class}\", column-tracks: (1fr, 1fr))[\n  | {a} | {b} |\n]\n\n")
}

fn world(style: &str, text: &str) -> World {
    let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                    edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                    styles = [\"main.fsty\"]\n\n[variants.a]\ntargets = [\"pdf\"]\n\n[variants.b]\ntargets = [\"pdf\"]\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages_of(world: &World, variant: &str) -> Pages {
    folio::pages(world, Target::Pdf, folio::Name::new(variant).as_ref())
        .unwrap()
        .unwrap()
}

#[track_caller]
fn pages(world: &World) -> Pages {
    let found = diagnostics(world);
    let errors: Vec<_> = (found.iter())
        .filter(|d| d.severity == folio::Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    pages_of(world, "a")
}

/// Where the baseline of the first run that shows `word` starts: its page
/// and its place there, in millimetres.
#[track_caller]
fn find(pages: &Pages, word: &str) -> (usize, f64, f64) {
    fn walk(fragment: &Fragment, at: Point, word: &str) -> Option<Point> {
        fragment.items.iter().find_map(|(pos, item)| {
            let here = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, here, word),
                FragmentItem::Text(run) => run
                    .glyphs
                    .iter()
                    .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                    .collect::<String>()
                    .contains(word)
                    .then_some(here),
                _ => None,
            }
        })
    }
    pages
        .pages
        .iter()
        .enumerate()
        .find_map(|(i, page)| {
            let at = walk(&page.fragment, Point::zero(), word)?;
            let mm = |v: folio::Abs| v.to_pt() * 25.4 / 72.0;
            Some((i, mm(at.x), mm(at.y)))
        })
        .unwrap_or_else(|| panic!("no run shows {word:?}"))
}

/// Checks that the table with `a` and `b` in its two equal tracks is `width`
/// wide from `left` on its page, both in millimetres.
#[track_caller]
fn check(pages: &Pages, (a, b): (&str, &str), left: f64, width: f64) {
    let (page, ax, _) = find(pages, a);
    let (other, bx, _) = find(pages, b);
    assert_eq!(page, other);
    // The base stylesheet's cell padding stands before the text.
    let pad = ax - left;
    assert!(
        (0.0..3.0).contains(&pad),
        "{a} stands {pad}mm from {left}mm"
    );
    assert!(
        ((bx - ax) * 2.0 - width).abs() < 0.01,
        "{a} and {b}: {}mm, not {width}mm",
        (bx - ax) * 2.0
    );
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::check_with(
        world,
        Target::Pdf,
        folio::Name::new("a").as_ref(),
        folio::LayoutDiagnostics::All,
    )
    .unwrap()
    .diagnostics
    .to_vec()
}

fn overfull(world: &World) -> usize {
    let code = |d: &&Diagnostic| d.code.as_deref() == Some("overfull-line");
    diagnostics(world).iter().filter(code).count()
}

#[test]
fn a_table_in_a_column_set_is_as_wide_as_its_column() {
    let text = format!(
        "{}#section(class: \"two\")[\n{}#colbreak[Second]\n\n{}]\n\n{}",
        table("t", "Before", "Set"),
        table("t", "Alpha", "Beta"),
        table("t", "Gamma", "Delta"),
        table("t", "After", "Same"),
    );
    let text = format!("#element colbreak() {{ kind: block; body: blocks }}\n\n{text}");
    let pages = pages(&world("colbreak { break-before: column; }\n", &text));
    check(&pages, ("Before", "Set"), LEFT, BODY);
    check(&pages, ("Alpha", "Beta"), LEFT, COLUMN);
    check(&pages, ("Gamma", "Delta"), LEFT + 55.0, COLUMN);
    check(&pages, ("After", "Same"), LEFT, BODY);
}

#[test]
fn a_table_in_blocks_in_a_column_is_as_wide_as_they_are() {
    let text = format!(
        "#section(class: \"two\")[\n#section(class: \"padded\")[\n{}]\n\n{}{}]\n",
        table("t", "Alpha", "Beta"),
        table("centred", "Gamma", "Delta"),
        table("across", "Kappa", "Lambda"),
    );
    let style = "section.padded { padding: 0pt 5mm; }\n\
                 grid.centred { width: 30mm; align: center; }\n\
                 grid.across { column-span: all; }\n";
    let pages = pages(&world(style, &text));
    check(&pages, ("Alpha", "Beta"), LEFT + 5.0, COLUMN - 10.0);
    // Placed in the column by its `align`, once.
    check(&pages, ("Gamma", "Delta"), LEFT + 55.0 + 7.5, 30.0);
    check(&pages, ("Kappa", "Lambda"), LEFT, BODY);
}

#[test]
fn a_table_in_a_nested_set_is_as_wide_as_the_inner_column() {
    let text = format!(
        "#section(class: \"two\")[\n#section(class: \"inner\")[\n{}]\n]\n",
        table("t", "Ab", "Cd"),
    );
    let pages = pages(&world(
        "section.inner { columns: 2; column-gap: 5mm; }\n",
        &text,
    ));
    check(&pages, ("Ab", "Cd"), LEFT, 20.0);
}

#[test]
fn a_table_on_a_page_of_columns_is_as_wide_as_its_column() {
    let text = format!(
        "{}#section(class: \"plain\")[\n{}]\n\n#section(class: \"three\")[\n{}]\n",
        table("t", "Alpha", "Beta"),
        table("t", "Gamma", "Delta"),
        table("t", "Ab", "Cd"),
    );
    // The default master's body in two columns, a master without columns
    // and one of three, whose body is wider.
    let style = "page { columns: 2; column-gap: 10mm; }\n\
                 page.plain { columns: 1; }\n\
                 page.three { columns: 3; column-gap: 5mm; margin-outer: 20mm; \
                              margin-column: none; }\n\
                 section.plain { break-before: page(plain); }\n\
                 section.three { break-before: page(three); }\n";
    let pages = pages(&world(style, &text));
    check(&pages, ("Alpha", "Beta"), LEFT, COLUMN);
    check(&pages, ("Gamma", "Delta"), LEFT, BODY);
    check(&pages, ("Ab", "Cd"), LEFT, 110.0 / 3.0);
}

#[test]
fn a_float_in_a_set_is_as_wide_as_the_area_it_stands_in() {
    let figure = |class: &str, a: &str, b: &str| {
        format!("#figure(class: \"{class}\")[\n{}]\n\n", table("t", a, b))
    };
    let text = format!(
        "#section(class: \"two\")[\nText first.\n\n{}{}]\n",
        figure("column", "Alpha", "Beta"),
        figure("page", "Gamma", "Delta"),
    );
    let style = "figure { placement: top; }\nfigure.page { float-area: page; }\n";
    let pages = pages(&world(style, &text));
    check(&pages, ("Alpha", "Beta"), LEFT, COLUMN);
    check(&pages, ("Gamma", "Delta"), LEFT, BODY);
}

/// A set too short for columns (`column-min-lines`) is one column, and a
/// table in it as wide as that.
#[test]
fn a_table_in_a_short_set_is_as_wide_as_its_one_column() {
    let text = format!(
        "#section(class: \"two\")[\n{}]\n",
        table("t", "Alpha", "Beta")
    );
    let style = "section.two { column-min-lines: 6; column-fill: balance; }\n";
    let pages = pages(&world(style, &text));
    check(&pages, ("Alpha", "Beta"), LEFT, BODY);
}

#[test]
fn a_table_in_an_extended_block_takes_in_the_margin_column() {
    let block = |a: &str, b: &str| format!("#section(class: \"wide\")[\n{}]\n\n", table("t", a, b));
    let text = format!(
        "{}#section(class: \"next\")[\n{}{}]\n",
        block("Alpha", "Beta"),
        block("Gamma", "Delta"),
        table("wide", "Kappa", "Lambda"),
    );
    let style = "page { sides: two; }\nsection.next { break-before: page; }\n";
    let pages = pages(&world(style, &text));
    check(&pages, ("Alpha", "Beta"), LEFT, WIDE);
    // The outer margin is on the left there, as wide as the inner one.
    check(&pages, ("Gamma", "Delta"), 10.0, WIDE);
    check(&pages, ("Kappa", "Lambda"), 10.0, WIDE);
}

#[test]
fn a_table_in_an_extended_block_keeps_the_body_where_the_page_has_no_column() {
    let text = format!(
        "#section(class: \"wide\")[\n{}\n#section(class: \"bare\")[\n{}]\n]\n",
        table("t", "Alpha", "Beta"),
        table("t", "Gamma", "Delta"),
    );
    let style = "page.bare { margin-column: none; }\nsection.bare { break-before: page(bare); }\n";
    let world = world(style, &text);
    let pages = pages(&world);
    check(&pages, ("Alpha", "Beta"), LEFT, WIDE);
    check(&pages, ("Gamma", "Delta"), LEFT, BODY);
}

#[test]
fn a_set_in_an_extended_block_has_tables_as_wide_as_its_columns() {
    let text = format!(
        "#section(class: \"wide\")[\n#section(class: \"two\")[\n{}{}]\n]\n",
        table("t", "Alpha", "Beta"),
        table("across", "Gamma", "Delta"),
    );
    let pages = pages(&world("grid.across { column-span: all; }\n", &text));
    check(&pages, ("Alpha", "Beta"), LEFT, 60.0);
    check(&pages, ("Gamma", "Delta"), LEFT, WIDE);
}

/// Sixty words of prose.
fn prose() -> String {
    ["force", "energy", "momentum", "field", "charge", "wave"]
        .repeat(10)
        .join(" ")
}

/// A row broken across a page with the margin column and one without keeps
/// the width it started at, and the rows after it take the page's; so do
/// the header rows set again above each.
#[test]
fn a_row_that_goes_on_keeps_its_width_and_the_next_takes_the_pages() {
    let text = format!(
        "#section(class: \"wide\")[\n#grid(column-tracks: (1fr, 1fr))[\n  | Head | Foot |\n  \
         |---|---|\n  | Long#footnote[Remark] {} | Side |\n  | Last | End |\n]\n]\n",
        format!("{} ", prose()).repeat(3)
    );
    // The column stands in the outer margin on odd pages alone.
    let style = "page { margin-outer: 40mm; }\npage:left { margin-column: none; }\n\
                 grid { row-breakable: true; }\n";
    let pages = pages(&world(style, &text));
    let (first, long, _) = find(&pages, "Long");
    let (last, x, _) = find(&pages, "Last");
    let (_, end, _) = find(&pages, "End");
    assert_eq!((first, last), (0, 1));
    assert!((x - long).abs() < 0.01);
    assert!(((end - x) * 2.0 - BODY).abs() < 0.01, "{x} {end}");
    let (_, side, _) = find(&pages, "Side");
    assert!(((side - long) * 2.0 - WIDE).abs() < 0.01);
    // The note anchored in the wide row stands on its page.
    assert_eq!(find(&pages, "Remark").0, 0);
}

#[test]
fn a_table_is_reported_overfull_at_the_width_it_is_set_at() {
    let fixed = "#grid(column-tracks: (55mm, 55mm))[\n  | A | B |\n]\n\n";
    let narrow = "#grid(column-tracks: (30mm, 30mm))[\n  | A | B |\n]\n\n";
    let wide = |text: &str| format!("#section(class: \"wide\")[\n{text}]\n");
    let two = |text: &str| format!("#section(class: \"two\")[\n{text}]\n");
    assert_eq!(overfull(&world("", fixed)), 1);
    assert_eq!(overfull(&world("", &wide(fixed))), 0);
    let bare = "page { margin-column: none; }\n";
    assert_eq!(overfull(&world(bare, &wide(fixed))), 1);
    assert_eq!(overfull(&world("", narrow)), 0);
    assert_eq!(overfull(&world("", &two(narrow))), 1);
}

/// Hidden content in a column is measured with its tables as wide as the
/// column, so that what follows it stands where it does when shown.
#[test]
fn hidden_tables_in_a_column_are_as_tall_as_shown() {
    let long = "a cell with enough words for several lines in a narrow column of a set";
    let text = format!(
        "#element answer() {{ kind: block; body: blocks }}\n\n\
         #section(class: \"two\")[\n#answer[\n{}]\n\nFollowing.\n]\n",
        table("t", long, long)
    );
    let world = world("@variant a { answer { display: hidden; } }\n", &text);
    let (hidden, shown) = (pages_of(&world, "a"), pages_of(&world, "b"));
    let (a, b) = (find(&hidden, "Following"), find(&shown, "Following"));
    assert_eq!(a.0, b.0);
    assert!((a.2 - b.2).abs() < 0.01, "{a:?} {b:?}");
}

/// Edits that change the width of the region of a table, or what stands in
/// it, give the pages a fresh build gives (SPEC §2.3).
#[test]
fn edits_lay_tables_out_as_a_fresh_world_does() {
    let rows = |last: &str| {
        let rows: String = (0..40)
            .map(|i| format!("  | Row {i} | value {i} |\n"))
            .collect();
        format!(
            "#section(class: \"wide\")[\n#grid(column-tracks: (1fr, 1fr))[\n  | Head | Foot |\n  \
             |---|---|\n{rows}  | {last} | end |\n]\n]\n\n#section(class: \"two\")[\n{}{}]\n",
            table("t", "Alpha", "Beta"),
            prose(),
        )
    };
    let styles = [
        "",
        "page { sides: two; }\n",
        "page { margin-column: outer, width 20mm, gap 10mm; }\n",
        "page { margin-column: none; }\n",
        "section.two { columns: 3; column-gap: 5mm; }\n",
        ".wide { extend: none; }\n",
        "",
    ];
    let mut edited = world("", &rows("Last"));
    pages(&edited);
    for style in styles {
        for last in ["Last", "Changed"] {
            edited
                .set_source("main.fsty", &format!("{PAGE}{style}"))
                .unwrap();
            edited.set_source("main.fol", &rows(last)).unwrap();
            let fresh = world(style, &rows(last));
            assert_eq!(
                pages(&edited).hashes,
                pages(&fresh).hashes,
                "{style:?} {last}"
            );
        }
    }
}

#[test]
fn a_figure_in_a_short_set_is_as_wide_as_its_one_column() {
    let text = format!(
        "#section(class: \"two\")[\nWords.\n\n#figure[\n{}]\n]\n",
        table("t", "Alpha", "Beta")
    );
    let style = "section.two { column-min-lines: 20; column-fill: balance; }\n";
    let pages = pages(&world(style, &text));
    let (_, a, _) = find(&pages, "Alpha");
    let (_, b, _) = find(&pages, "Beta");
    assert!(((b - a) * 2.0 - BODY).abs() < 0.01, "{}mm", (b - a) * 2.0);
}

/// Fixed tracks fit the column a table really has: that of a set in a
/// widened block, or the one column of a short set.
#[test]
fn a_table_in_a_set_is_reported_overfull_in_the_columns_the_page_has() {
    let grid = "#grid(column-tracks: (25mm, 25mm))[\n  | a | b |\n]\n";
    let set = |class: &str, body: &str| format!("#section(class: \"{class}\")[\n{body}\n]\n");
    let two = set("two", grid);
    assert_eq!(overfull(&world("", &two)), 1);
    assert_eq!(overfull(&world("", &set("wide", &two))), 0);
    let short = "section.two { column-min-lines: 20; column-fill: balance; }\n";
    assert_eq!(overfull(&world(short, &two)), 0);
    let figure = set("two", &format!("Words.\n\n#figure[\n{grid}\n]"));
    assert_eq!(overfull(&world("", &figure)), 1);
    assert_eq!(overfull(&world(short, &figure)), 0);
    // Of a page in columns, and of one it goes on to without.
    let columns = "page { columns: 2; column-gap: 10mm; }\npage.plain { columns: 1; }\n\
                   section.plain { break-before: page(plain); }\n";
    assert_eq!(overfull(&world(columns, grid)), 1);
    assert_eq!(overfull(&world(columns, &set("plain", grid))), 0);
    let wide_grid = grid.replace("25mm", "55mm");
    assert_eq!(overfull(&world(columns, &set("plain", &wide_grid))), 1);
    // A set nested in one, and one in a cell.
    assert_eq!(overfull(&world("", &set("two", &two))), 1);
    let cell = format!("#grid(column-tracks: 1fr)[\n#cell[\n{two}\n]\n]\n");
    assert_eq!(overfull(&world("", &cell)), 1);
    assert_eq!(overfull(&world("", &set("wide", &cell))), 0);
    assert_eq!(overfull(&world(short, &cell)), 0);
    // One in a figure, and in the text area of a slide.
    let figure = format!("#figure[\n{two}\n]");
    assert_eq!(overfull(&world("", &figure)), 1);
    assert_eq!(overfull(&world(short, &figure)), 0);
}

/// Nor does a table of a figure that a short set widens set its footnotes
/// in the figure too.
#[test]
fn a_footnote_in_a_figure_of_a_short_set_is_set_once() {
    let text = "#section(class: \"two\")[\nWords.\n\n#figure[\n#grid(column-tracks: (1fr, 1fr))[\n\
                #cell[One#footnote[Marginalia.]]\n#cell[Two]\n]\n]\n]\n";
    let short = "section.two { column-min-lines: 20; column-fill: balance; }\n";
    let pages = pages(&world(short, text));
    let (_, _, note) = find(&pages, "Marginalia");
    assert!(note > 125.0, "the note stands {note}mm down");
}

/// The lines of a set in a cell are reported in a widened block too.
#[test]
fn lines_of_a_set_in_a_cell_of_an_extended_table_are_reported() {
    let word = "Wide words ".to_owned() + &"n".repeat(70);
    let cell =
        format!("#grid(column-tracks: 1fr)[\n#cell[\n#section(class: \"two\")[\n{word}\n]\n]\n]\n");
    let in_body = diagnostics(&world("", &cell)).len();
    assert!(in_body > 0);
    let wide = format!("#section(class: \"wide\")[\n{cell}\n]\n");
    assert_eq!(diagnostics(&world("", &wide)).len(), in_body);
}

/// A table in a footnote anchored in a cell of a widened table keeps its
/// columns, as wide as the body.
#[test]
fn a_table_in_a_note_of_an_extended_table_keeps_its_columns() {
    let text = "#section(class: \"wide\")[\n#grid(column-tracks: (1fr, 1fr))[\n\
                #cell[Main#footnote[Note.\n\n#grid(column-tracks: (1fr, 1fr))[\n  | Alpha | Beta |\n]\n]]\n\
                #cell[Right]\n]\n]\n";
    let pages = pages(&world("", text));
    let (_, ax, ay) = find(&pages, "Alpha");
    let (_, bx, by) = find(&pages, "Beta");
    assert!((ay - by).abs() < 0.01, "{ay} and {by}");
    assert!(((bx - ax) * 2.0 - BODY).abs() < 0.01);
}

/// A table that goes on in the next column sets its header again there, as
/// wide as the column.
#[test]
fn a_header_set_again_in_the_next_column_is_as_wide_as_it() {
    let rows: String = (0..30)
        .map(|n| format!("  | Row{n:02} | End{n:02} |\n"))
        .collect();
    let world = world(
        "",
        &format!(
            "#section(class: \"two\")[\n#grid(column-tracks: (1fr, 1fr))[\n  \
             | Left | Right |\n  |---|---|\n{rows}]\n]\n"
        ),
    );
    fn walk(fragment: &Fragment, x: f64, out: &mut Vec<f64>) {
        for (pos, item) in fragment.items.iter() {
            let x = x + pos.x.to_pt() * 25.4 / 72.0;
            match item {
                FragmentItem::Text(run) if run.text.as_str() == "Right" => out.push(x),
                FragmentItem::Group(group) => walk(group, x, out),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    walk(&pages(&world).pages[0].fragment, 0.0, &mut found);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        (found[1] - found[0] - COLUMN - 10.0).abs() < 0.01,
        "{found:?}"
    );
    let track = found[0] - LEFT - COLUMN / 2.0;
    assert!((0.0..5.0).contains(&track), "{found:?}");
}

/// The masters of the notes below: beside the default one, a wider page
/// with a wider margin column and a narrower one with a narrower column.
const MASTERS: &str = "page.broad { page-size: 220mm 160mm; margin-outer: 60mm; \
                       margin-column: outer, width 45mm, gap 5mm; }\n\
                       page.slim { page-size: 124mm 160mm; margin-outer: 34mm; \
                       margin-column: outer, width 22mm, gap 5mm; }\n\
                       section.broad { break-before: page(broad); }\n\
                       section.slim { break-before: page(slim); }\n\
                       section.plain { break-before: page(default); }\n";

/// The width of the body and of the margin column of each master's pages.
const SIZES: [(&str, f64, f64); 3] = [
    ("broad", 140.0, 45.0),
    ("plain", BODY, 25.0),
    ("slim", 70.0, 22.0),
];

fn on(class: &str, body: &str) -> String {
    format!("#section(class: \"{class}\")[\n{body}\n]\n\n")
}

/// The rows of a table from `from` to `to`, whose cells are `a1x`, `b1x` …
fn rows(from: usize, to: usize) -> String {
    let row = |i| format!("| a{i}x | b{i}x |\n");
    format!(
        "\n\n#grid(column-tracks: (1fr, 1fr))[\n{}]\n\n",
        (from..to).map(row).collect::<String>()
    )
}

/// #1988: a table in a footnote that goes on to a page of another master is
/// as wide as the body of each page.
#[test]
fn a_table_in_a_continued_footnote_is_as_wide_as_each_page() {
    for (from, width, _) in SIZES {
        for (to, next, _) in SIZES.into_iter().filter(|(to, ..)| *to != from) {
            let note = format!("Text#footnote[Note.{}] here.", rows(0, 60));
            let world = world(MASTERS, &(on(from, &note) + &on(to, "Landing.")));
            let pages = pages(&world);
            check(&pages, ("a0x", "b0x"), LEFT, width);
            check(&pages, ("a59x", "b59x"), LEFT, next);
            assert_eq!(find(&pages, "a0x").0, 0);
            let on_next = (0..60).filter(|i| find(&pages, &format!("a{i}x")).0 == 1);
            assert!(on_next.count() > 5, "{from} to {to}");
        }
    }
}

/// A table in a margin note is as wide as the column, also in a note that
/// moves on to a page of another master, and beside a `bleed`.
#[test]
fn a_table_in_a_margin_note_is_as_wide_as_its_column() {
    let small = "#grid(column-tracks: (1fr, 1fr))[\n| ax | bx |\n]";
    let page = |width: f64| LEFT + width + 5.0;
    for (from, width, column) in SIZES {
        let text = on(from, &format!("Text#sidenote[Note.\n\n{small}\n] here."));
        let set = pages(&world(MASTERS, &text));
        check(&set, ("ax", "bx"), page(width), column);
        let long = format!("Text#sidenote[{}]", "Filling. ".repeat(110));
        for (to, next, column) in SIZES.into_iter().filter(|(to, ..)| *to != from) {
            let text = on(from, &format!("{long}#sidenote[Moved.\n\n{small}\n] here."));
            let moved = pages(&world(MASTERS, &(text + &on(to, "Landing."))));
            assert_eq!(find(&moved, "ax").0, 1, "{from} to {to}");
            check(&moved, ("ax", "bx"), page(next), column);
        }
    }
    let figure = format!("#marginfigure[{small}][Caption.]Text here.\n");
    let bleeding = pages(&world("marginfigure { bleed: body 10mm; }\n", &figure));
    check(&bleeding, ("ax", "bx"), LEFT + BODY - 10.0, 40.0);
}

/// A row that a page breaks goes on at its width, and the rows after it
/// take the next page's.
#[test]
fn a_row_of_a_footnote_that_goes_on_keeps_its_width() {
    let note = format!(
        "Text#footnote[Note.\n\n#grid(column-tracks: (1fr, 1fr))[\n#cell[ax {} zx]\n#cell[bx]\n\
         | cx | dx |\n]] here.",
        "words of a long cell ".repeat(90)
    );
    let text = on("broad", &note) + &on("slim", "Landing.");
    let pages = pages(&world(
        &format!("{MASTERS}grid {{ row-breakable: true; }}\n"),
        &text,
    ));
    check(&pages, ("ax", "bx"), LEFT, 140.0);
    assert_eq!(find(&pages, "ax").0, 0);
    assert_eq!(find(&pages, "zx").0, 1);
    check(&pages, ("cx", "dx"), LEFT, 70.0);
}

/// A table in a note is reported overfull where the page or the margin
/// column that sets it is too narrow for it, and only there.
#[test]
fn a_table_in_a_note_is_reported_overfull_at_the_width_it_is_set_at() {
    let table = |width: u32| {
        format!(
            "\n\n#grid(column-tracks: ({width}mm,))[\n| {} |\n]\n\n",
            "x"
        )
    };
    let foot = |width: u32| format!("Text#footnote[Note.{}] here.", table(width));
    let side = |width: u32| format!("Text#sidenote[Note.{}] here.", table(width));
    let count = |text: &str| overfull(&world(MASTERS, text));
    for (class, body, column) in SIZES {
        let (body, column) = (body as u32, column as u32);
        assert_eq!(count(&on(class, &foot(body - 1))), 0, "{class}");
        assert_eq!(count(&on(class, &foot(body + 1))), 1, "{class}");
        assert_eq!(count(&on(class, &side(column - 1))), 0, "{class}");
        assert_eq!(count(&on(class, &side(column + 1))), 1, "{class}");
    }
    // Without other masters, once too.
    assert_eq!(overfull(&world("", &foot(101))), 1);
    assert_eq!(overfull(&world("", &side(26))), 1);
}

/// The lines of the cells are reported at the width of the margin column.
#[test]
fn lines_of_a_table_in_a_margin_note_are_reported_in_its_column() {
    let word = "Pneumonoultramicroscopicsilicovolcanoconiosis";
    let text = format!(
        "Text#sidenote[Note.\n\n#grid(column-tracks: (100%,))[\n| {word} |\n]\n\n] here.\n"
    );
    let style = "sidenote cell { hyphenate: false; }\ncell { hyphenate: false; }\n";
    assert_eq!(overfull(&world(style, &text)), 1);
}

/// A table that fits the page a footnote starts on is reported where it
/// goes on to pages too narrow for it, once for each width.
#[test]
fn a_table_that_goes_on_is_reported_overfull_where_the_page_is_narrower() {
    let table = |rows: usize| {
        let rows = "| x |\n".repeat(rows);
        format!("Text#footnote[Note.\n\n#grid(column-tracks: (105mm,))[\n{rows}]\n\n] here.")
    };
    let count = |text: &str| overfull(&world(MASTERS, text));
    let landing = |class| on(class, "Landing.");
    assert_eq!(count(&(on("broad", &table(60)) + &landing("slim"))), 1);
    assert_eq!(count(&(on("broad", &table(30)) + &landing("broad"))), 0);
    assert_eq!(count(&(on("slim", &table(60)) + &landing("broad"))), 1);
    // On two pages as narrow, once.
    assert_eq!(count(&(on("broad", &table(100)) + &landing("slim"))), 1);
}

/// The rest of a row keeps the width it started at, and is reported where
/// the page it goes on to is too narrow for it.
#[test]
fn the_rest_of_a_row_is_reported_where_the_page_is_narrower() {
    let style = format!("{MASTERS}grid {{ row-breakable: true; }}\n");
    let count = |from, to, tracks: &str, words: usize, after: &str| {
        let text = "words of a long cell ".repeat(words);
        let table = format!("#grid(column-tracks: ({tracks},))[\n#cell[{text}]\n{after}]");
        let text = on(from, &format!("Text#footnote[Note.\n\n{table}\n\n] here."));
        overfull(&world(&style, &(text + &on(to, "Landing."))))
    };
    assert_eq!(count("broad", "slim", "105mm", 180, ""), 1);
    // Over several pages as narrow, once.
    assert_eq!(count("broad", "slim", "105mm", 600, ""), 1);
    assert_eq!(count("broad", "slim", "1fr", 180, ""), 1);
    // The rows after it are as wide, and part of the same report.
    assert_eq!(count("broad", "slim", "105mm", 180, "| x |\n"), 1);
    let fixed = "35mm, 45mm, 25mm";
    assert_eq!(count("broad", "slim", fixed, 80, "#cell[y]\n"), 1);
    let three = "#cell[y]\n#cell[z]\n| x | y | z |\n";
    assert_eq!(count("broad", "slim", fixed, 80, three), 1);
    let two = "#cell[y]\n#cell(column: 1)[x]\n#cell[y]\n#cell[z]\n";
    assert_eq!(count("broad", "slim", fixed, 80, two), 1);
    assert_eq!(count("broad", "slim", "60mm", 400, ""), 0);
    // Hidden, it reports nothing.
    let hidden = "words of a long cell ".repeat(300);
    let text = on(
        "plain",
        &format!(
            "Text#footnote[Note.\n\n#section(class: \"gone\")[\n#grid(column-tracks: (110mm,))[\n\
         #cell[{hidden}]\n]\n]\n\n] here."
        ),
    );
    let gone = format!("{style}.gone {{ display: hidden; }}\n");
    assert_eq!(overfull(&world(&gone, &text)), 0);
    assert_eq!(overfull(&world(&style, &text)), 1);
    // Wider by less than an overfull table is.
    assert_eq!(count("slim", "slim", "70.02mm", 400, ""), 0);
    assert_eq!(count("broad", "broad", "105mm", 180, ""), 0);
    assert_eq!(count("slim", "broad", "1fr", 180, ""), 0);
}

/// A table in a header is reported where the header is set again on a page
/// too narrow for it.
#[test]
fn a_table_in_a_header_set_again_is_reported() {
    let count = |from, to, width: u32| {
        let inner = format!("#grid(column-tracks: ({width}mm,))[\n| x |\n]");
        let rows = "| x |\n".repeat(90);
        let table =
            format!("#grid(column-tracks: (100%,), header-rows: 1)[\n#cell[{inner}]\n{rows}]");
        let text = on(from, &format!("Text#footnote[Note.\n\n{table}\n\n] here."));
        overfull(&world(MASTERS, &(text + &on(to, "Landing."))))
    };
    assert_eq!(count("broad", "slim", 105), 1);
    assert_eq!(count("broad", "slim", 60), 0);
    assert_eq!(count("broad", "broad", 105), 0);
    assert_eq!(count("slim", "slim", 105), 1);
    // So are the lines of a column set in it.
    let style = format!("{MASTERS}doc {{ hyphenate: false; }}\n");
    let count = |from, to, letters: usize| {
        let word = "nominative".repeat(8)[..letters].to_owned();
        let rows = "| x |\n".repeat(90);
        let table = format!(
            "#grid(column-tracks: (100%,), header-rows: 1)[\n#cell[\n\
             #section(class: \"two\")[\n\n{word}\n\n]\n]\n{rows}]"
        );
        let text = on(from, &format!("Text#footnote[Note.\n\n{table}\n\n] here."));
        overfull(&world(&style, &(text + &on(to, "Landing."))))
    };
    assert_eq!(count("broad", "slim", 30), 1);
    assert_eq!(count("broad", "slim", 12), 0);
    assert_eq!(count("broad", "broad", 30), 0);
    assert_eq!(count("slim", "slim", 30), 1);
}

/// The lines of the cells of a footnote's table are reported at the width
/// of the page or column that sets them.
#[test]
fn lines_of_a_table_in_a_footnote_are_reported_where_they_are_set() {
    let word = "Pneumonoultramicroscopicsilicovolcanoconiosis";
    let note = format!(
        "Text#footnote[Note.\n\n#grid(column-tracks: (100%,))[\n| {word}{word} |\n]\n\n] here.\n"
    );
    let style = format!("{MASTERS}cell {{ hyphenate: false; font-size: 6.3pt; }}\n");
    let count = |style: &str, text: &str| overfull(&world(style, text));
    // Wider than the slim page's body, narrower than the others'.
    assert_eq!(count(&style, &on("slim", &note)), 1);
    assert_eq!(count(&style, &on("plain", &note)), 0);
    let longer = note.replace(word, &format!("{word}pneumo"));
    assert_eq!(count(&style, &on("plain", &longer)), 1);
    assert_eq!(count(&style, &on("broad", &longer)), 0);
    let note = note.replace(&format!("{word}{word}"), word);
    assert_eq!(count(&style, &on("slim", &note)), 0);
    let text = format!("#section(class: \"two\")[\n{note}]\n");
    let per_column = "section.two { footnote-columns: per-column; }\n";
    assert_eq!(count(&style, &text), 0);
    assert_eq!(count(&format!("{style}{per_column}"), &text), 1);
}

/// Content that stands in a footnote's table and beside it is reported in
/// both places.
#[test]
fn content_in_a_table_and_beside_it_is_reported_in_both() {
    let word = "nominative".repeat(8);
    let text =
        |note: &str| format!("#let w = [{word}]\n\nText#footnote[Note.\n\n{note}\n\n] here.");
    let table = "#grid(column-tracks: (30mm,))[\n#cell[#w]\n]";
    let count = |note: &str| overfull(&world("doc { hyphenate: false; }\n", &text(note)));
    let alone = count("#w");
    assert_eq!(count(table), 1);
    assert_eq!(count(&format!("#w\n\n{table}")), alone + 1);
}

/// A header row set again on a narrower page is reported there too, once.
#[test]
fn lines_of_a_header_set_again_in_a_footnote_are_reported() {
    let word = "Pneumonoultramicroscopicsilicovolcanoconiosis";
    let style = format!("{MASTERS}cell {{ hyphenate: false; }}\n");
    let note = |tracks: &str| {
        let rows = "| x | y |\n".repeat(80);
        let table = format!("| {word} | B |\n|---|---|\n{rows}");
        format!("Text#footnote[Note.\n\n#grid(column-tracks: ({tracks}))[\n{table}]\n\n] here.")
    };
    let count = |from, to, tracks: &str| {
        let text = on(from, &note(tracks)) + &on(to, "Landing.");
        overfull(&world(&style, &text))
    };
    assert_eq!(count("broad", "slim", "2fr, 1fr"), 1);
    assert_eq!(count("broad", "broad", "2fr, 1fr"), 0);
    // As wide on both pages, once.
    assert_eq!(count("broad", "slim", "30mm, 30mm"), 1);
}

/// The lines of a column set in a note, those of its tables among them, are
/// reported at the width of its columns there.
#[test]
fn lines_of_a_set_in_a_note_are_reported_in_its_columns() {
    let style = format!("{MASTERS}doc {{ hyphenate: false; }}\n");
    let word = |letters: usize| "nominative".repeat(8)[..letters].to_owned();
    let count = |class: &str, note: &str, content: String| {
        let set = format!("#section(class: \"two\")[\n\n{content}\n\n]");
        let text = on(class, &format!("Text#{note}[Note.\n\n{set}\n\n] here."));
        overfull(&world(&style, &text))
    };
    let table = |word: String| format!("#grid(column-tracks: (100%,))[\n| {word} |\n]");
    // Columns of 30mm, 45mm and 65mm at the foot of a page.
    for (class, fits, wide) in [("slim", 12, 30), ("plain", 22, 40), ("broad", 30, 60)] {
        for content in [&table as &dyn Fn(String) -> String, &|word| word] {
            assert_eq!(count(class, "footnote", content(word(fits))), 0, "{class}");
            assert_eq!(count(class, "footnote", content(word(wide))), 1, "{class}");
        }
    }
    // Columns of 6mm and 17.5mm in a margin column.
    for (class, fits, wide) in [("slim", 2, 8), ("broad", 7, 20)] {
        for content in [&table as &dyn Fn(String) -> String, &|word| word] {
            assert_eq!(count(class, "sidenote", content(word(fits))), 0, "{class}");
            assert_eq!(count(class, "sidenote", content(word(wide))), 1, "{class}");
        }
    }
}

/// The displays in the tables and column sets of a note are reported at the
/// width they are set at.
#[test]
fn displays_of_a_table_or_set_in_a_note_are_reported_where_they_are_set() {
    let table =
        |math: &str| format!("#grid(column-tracks: (1fr, 1fr))[\n#cell[{math}]\n#cell[x]\n]");
    let set = |math: &str| format!("#section(class: \"two\")[\n\n{math}\n\n]");
    let count = |class: &str, note: &str, wrap: &dyn Fn(&str) -> String, terms: usize| {
        let math = wrap(&format!("$ {} $", vec!["a"; terms].join(" + ")));
        let text = on(class, &format!("Text#{note}[Note.\n\n{math}\n\n] here."));
        overfull(&world(MASTERS, &text))
    };
    for wrap in [&table as &dyn Fn(&str) -> String, &set] {
        // As wide as a cell or column of 50mm.
        assert_eq!(count("broad", "footnote", wrap, 12), 0);
        assert_eq!(count("slim", "footnote", wrap, 12), 1);
        assert_eq!(count("broad", "footnote", wrap, 25), 1);
        assert_eq!(count("broad", "sidenote", wrap, 2), 0);
        assert_eq!(count("slim", "sidenote", wrap, 5), 1);
        assert_eq!(count("broad", "sidenote", wrap, 9), 1);
    }
    let plain = |math: &str| math.to_owned();
    assert_eq!(count("broad", "sidenote", &plain, 8), 0);
    assert_eq!(count("slim", "sidenote", &plain, 8), 1);
}

/// A table that runs through the columns of a note's set is reported once.
#[test]
fn a_table_through_the_columns_of_a_note_is_reported_once() {
    let table = format!("#grid(column-tracks: (60mm,))[\n{}]", "| x |\n".repeat(8));
    let set = format!("#section(class: \"bal\")[\n\n{table}\n\n]");
    let style = "section.bal { columns: 2; column-gap: 2mm; }\n";
    for note in ["footnote", "sidenote"] {
        let text = format!("Text#{note}[Note.\n\n{set}\n\n] here.");
        assert_eq!(overfull(&world(style, &text)), 1, "{note}");
    }
}

/// What fits a block of a note that has a `width` of its own is not
/// reported, and an object too wide for its cell is named as in the body.
#[test]
fn reports_in_notes_know_blocks_and_objects() {
    let style = "section.w { width: 20mm; }\n";
    let narrow = "#section(class: \"w\")[\n\n$ a + b $\n\nHi yo.\n\n]";
    let side = format!("Text#sidenote[Note.\n\n{narrow}\n\n] here.");
    assert_eq!(overfull(&world(style, &side)), 0);
    let set = format!("#section(class: \"two\")[\n\n{narrow}\n\n]");
    let foot = format!("Text#footnote[Note.\n\n{set}\n\n] here.");
    assert_eq!(overfull(&world(style, &foot)), 0);

    let terms = vec!["a"; 20].join(" + ");
    let cell = format!("#grid(column-tracks: (20mm,))[\n| $sqrt({terms})$ |\n]");
    for note in ["footnote", "sidenote"] {
        let text = format!("Text#{note}[Note.\n\n{cell}\n\n] here.");
        let found = diagnostics(&world("", &text));
        let hints: Vec<_> = found.iter().flat_map(|d| &d.hints).collect();
        assert!(
            hints.iter().any(|h| h.contains("inline formula breaks")),
            "{note}: {found:?}"
        );
    }
}

/// A column set in a cell gives the footnotes it keeps in its columns the
/// room they take there, tables and text.
#[test]
fn footnotes_of_a_set_in_a_cell_are_set_whole() {
    let words = "words of a long cell ".repeat(12);
    let table = format!("#grid(column-tracks: (1fr, 1fr))[\n| {words} | {words} zx |\n]");
    for note in [table, format!("{} zx", words.repeat(3))] {
        let text = format!(
            "#grid(column-tracks: (100%,))[\n#cell[\n#section(class: \"two\")[\n\
             Text#footnote[Note.\n\n{note}\n\n] here.\n]\n]\n]\n"
        );
        let world = world("section.two { footnote-columns: per-column; }\n", &text);
        find(&pages(&world), "zx");
        assert_eq!(overfull(&world), 0);
    }
}

/// A table in a footnote that a column set keeps in its columns is as wide
/// as the column.
#[test]
fn a_table_in_a_footnote_of_a_column_is_as_wide_as_the_column() {
    let text = format!(
        "#section(class: \"two\")[\nText#footnote[Note.\n\n{}\n] here.\n]\n",
        table("t", "Alpha", "Beta")
    );
    let set = pages(&world(
        "section.two { footnote-columns: per-column; }\n",
        &text,
    ));
    check(&set, ("Alpha", "Beta"), LEFT, COLUMN);
    // At the page's foot, as wide as the body.
    check(&pages(&world("", &text)), ("Alpha", "Beta"), LEFT, BODY);
}

/// Edits of a note with a table that move where it goes on give the pages a
/// fresh world does.
#[test]
fn edits_lay_tables_in_notes_out_as_a_fresh_world_does() {
    let text = |words: usize, first: &str| {
        let words = "words ".repeat(words);
        on(
            "broad",
            &format!(
                "{first}#footnote[Note {words}.{}]#sidenote[Side {words}]\
                 #sidenote[Moved.\n\n#grid(column-tracks: (1fr, 1fr))[\n| ax | bx |\n]\n] here.",
                rows(0, 50)
            ),
        ) + &on("slim", "Landing.")
            + &on("plain", "End.")
    };
    let mut edited = world(MASTERS, &text(10, "Text"));
    pages(&edited);
    let slimmer = MASTERS.replace("124mm", "114mm");
    for (style, words, first) in [
        (MASTERS, 200, "Text"),
        (MASTERS, 200, "More text"),
        (&*slimmer, 200, "More text"),
        (MASTERS, 10, "Text"),
    ] {
        let text = text(words, first);
        let sheet = format!("{PAGE}{style}");
        edited.set_source("main.fsty", &sheet).unwrap();
        edited.set_source("main.fol", &text).unwrap();
        let fresh = world(style, &text);
        assert_eq!(pages(&edited).hashes, pages(&fresh).hashes);
        assert_eq!(diagnostics(&edited).len(), diagnostics(&fresh).len());
    }
}
