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
