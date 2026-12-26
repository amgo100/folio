//! Tables in DOCX builds (SPEC §11.2, §7.4): a grid is a Word table whose
//! columns are as wide as Folio's layout makes them, its cells spanning
//! columns and rows, its header rows repeated and its rows kept whole
//! unless `row-breakable`, in a table style named by its `export-name` or
//! its element's name; the base stylesheet's light rules are the default
//! table style, and a cell keeps the images, formulas and tables it holds.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.notes]\ntargets = [\"docx\"]\n";

fn world(styles: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "page {{ page-size: A4; margin-inner: 25mm; margin-outer: 25mm; }}\n\
                 doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}"
            ),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The document and styles parts of the compiled file, and the build's
/// diagnostics.
fn compile(world: &World) -> (String, String, Vec<String>) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let mut file = archive.by_name(name).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    };
    (read("word/document.xml"), read("word/styles.xml"), messages)
}

/// The widths of a table's columns, in twentieths of a point.
fn columns(table: &str) -> Vec<u32> {
    table
        .split(r#"<w:gridCol w:w=""#)
        .skip(1)
        .map(|rest| rest[..rest.find('"').unwrap()].parse().unwrap())
        .collect()
}

#[test]
fn grids_are_tables_with_layouts_tracks_spans_and_header_rows() {
    let world = world(
        "",
        "#grid(column-tracks: (2cm, 1fr, 1fr), header-rows: 1)[\n\
         | Run | Length | Period |\n\
         | #cell(rowspan: 2)[1] | 0.2 m | 0.9 s |\n\
         | 0.3 m | 1.1 s |\n\
         | #cell(colspan: 3)[Mean] |\n\
         ]\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(document.matches("<w:tbl>").count(), 1, "{document}");
    // The first column as wide as its track; the columns fill the 160 mm
    // between the margins (4,535 twentieths of a point), the fractions
    // sharing the rest.
    let widths = columns(&document);
    assert_eq!(widths.len(), 3);
    assert_eq!(widths[0], 1134);
    assert!(widths[1].abs_diff(widths[2]) <= 1, "{widths:?}");
    assert!(widths.iter().sum::<u32>().abs_diff(9071) <= 2, "{widths:?}");
    assert!(document.contains(r#"<w:tblStyle w:val="grid"/>"#));
    // Four rows, the first a header row repeated on every page, each kept
    // on one page.
    assert_eq!(document.matches("<w:tr>").count(), 4);
    assert_eq!(document.matches("<w:tblHeader/>").count(), 1);
    let first_row = &document[document.find("<w:tr>").unwrap()..document.find("</w:tr>").unwrap()];
    assert!(first_row.contains("<w:tblHeader/>"), "{first_row}");
    assert_eq!(document.matches("<w:cantSplit/>").count(), 4);
    // The cell spanning two rows starts a merge the next row continues;
    // the one spanning three columns is one cell of the last row.
    assert!(document.contains(r#"<w:vMerge w:val="restart"/>"#));
    assert_eq!(document.matches("<w:vMerge/>").count(), 1);
    assert!(document.contains(r#"<w:gridSpan w:val="3"/>"#));
    // A document ends with a paragraph after its last table.
    let end = document.rfind("</w:tbl>").unwrap();
    assert!(document[end..].contains("<w:p>"), "{document}");
    // The cells' text, in order.
    let cells: Vec<usize> = ["Run", "Period", "0.2", "1.1", "Mean"]
        .iter()
        .map(|c| document.find(&format!(">{c}")).expect(&document))
        .collect();
    assert!(cells.is_sorted(), "{document}");
}

/// A table's columns are those of layout in the body of the master its page
/// is on, not in the document's own (D-1943-1, #1943).
#[test]
fn a_grid_has_the_columns_of_its_own_pages_body() {
    let grid = |class: &str, name: &str| {
        format!(
            "#grid(class: \"{class}\", column-tracks: (2cm, 1fr, 1fr))[\n\
             | {name} | Length | Period |\n]\n\n"
        )
    };
    let world = world(
        "page.landscape { page-size: A4 landscape; margin-inner: 25mm; margin-outer: 25mm; }\n\
         grid.wide { break-before: page(landscape); }\n",
        &[
            grid("own", "First"),
            grid("wide", "Second"),
            grid("own", "Third"),
        ]
        .concat(),
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found: Vec<Vec<u32>> = tables(&document).into_iter().map(columns).collect();
    assert_eq!(found.len(), 3, "{document}");
    // 160 mm between the margins of a portrait page, 247 mm of a landscape
    // one.
    for (widths, body) in found.iter().zip([9071_u32, 14003, 9071]) {
        assert_eq!(widths[0], 1134, "{found:?}");
        assert!(widths[1].abs_diff(widths[2]) <= 1, "{found:?}");
        assert!(widths.iter().sum::<u32>().abs_diff(body) <= 2, "{found:?}");
    }
}

/// On a page in columns, a table is as wide as its column, a float set
/// across them as the page's body, and after them as the body again
/// (D-1943-1, #1943).
#[test]
fn a_grid_in_columns_is_as_wide_as_its_column() {
    let grid = "#grid(column-tracks: (1fr, 1fr))[\n | Length | Period |\n]\n\n";
    let mut world = world(
        "page.landscape { page-size: A4 landscape; margin-inner: 25mm; margin-outer: 25mm;\n\
         columns: 2; column-gap: 7mm; }\n\
         section.wide { break-before: page(landscape); }\n\
         section.set { columns: 2; column-gap: 10mm; }\n\
         figure.across { float-area: page; placement: top; }\n",
        &format!(
            "{grid}#section(class: \"wide\")[\n{grid}\n]\n\n#section(class: \"set\")[\n{grid}\n\
             #figure(class: \"across\")[\n{grid}\n]\n]\n\n{grid}"
        ),
    );
    world
        .set_manifest(&format!("{MANIFEST}\n[components]\nmulticol = {{}}\n"))
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found: Vec<u32> = (tables(&document).into_iter())
        .map(|table| columns(table).iter().sum())
        .collect();
    // Of 160 mm, a column of (247 - 7) / 2 and of (160 - 10) / 2 mm.
    let wanted = [9071_u32, 6803, 4252, 9071, 9071];
    assert_eq!(found.len(), wanted.len(), "{found:?}");
    for (width, wanted) in found.iter().zip(wanted) {
        assert!(width.abs_diff(wanted) <= 4, "{found:?}");
    }
}

/// In the one column of a page whose columns are too short for a set, a
/// table is as wide as the body; in a set, one that names another page
/// master stays in its column, as does one in a figure beside its text; and
/// one in a figure set across a page's columns stays in the cell it is in.
#[test]
fn a_grid_beside_columns_keeps_to_its_place() {
    let widths = |styles: &str, text: &str| {
        let mut world = world(styles, text);
        world
            .set_manifest(&format!("{MANIFEST}\n[components]\nmulticol = {{}}\n"))
            .unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        let (document, _, _) = compile(&world);
        assert_eq!(document.matches("w:orient").count(), 0, "{document}");
        (tables(&document).into_iter().map(columns)).collect::<Vec<_>>()
    };
    let grid = |class: &str| {
        format!("#grid(class: \"{class}\", column-tracks: (1fr, 1fr))[\n | Length | Period |\n]\n")
    };
    let sum = |widths: &[Vec<u32>]| widths[0].iter().sum::<u32>();
    let short = widths(
        "page { columns: 2; column-gap: 10mm; column-min-lines: 12; }\n",
        &grid("own"),
    );
    assert!(sum(&short).abs_diff(9071) <= 4, "{short:?}");
    let set = "section.set { columns: 2; column-gap: 10mm; }\n\
               page.landscape { page-size: A4 landscape; }\n\
               grid.wide { break-before: page(landscape); }\n\
               figure.beside { placement: wrap; float-area: page; width: 100%; }\n\
               figure.across { placement: top; float-area: page; }\n";
    let inside = |body: &str| widths(set, &format!("#section(class: \"set\")[\n{body}\n]\n"));
    // Of 160 mm less the padding: columns of (160 - 20 - 10) / 2 mm.
    let padded = widths(
        "section.set { columns: 2; column-gap: 10mm; padding: 0pt 10mm; }\n",
        &format!("#section(class: \"set\")[\n{}\n]\n", grid("own")),
    );
    assert!(padded[0][0].abs_diff(1843) <= 4, "{padded:?}");
    let named = inside(&grid("wide"));
    assert!(sum(&named).abs_diff(4252) <= 4, "{named:?}");
    let beside = inside(&format!(
        "#figure(class: \"beside\")[\n{}]\n\nText.",
        grid("own")
    ));
    assert!(sum(&beside) <= 4256, "{beside:?}");
    let cell = inside(&format!(
        "#grid(column-tracks: (1fr, 1fr))[\n#cell[Outer]\n#cell[#figure(class: \"across\")[\n{}]]\n]",
        grid("own")
    ));
    // The outer table's columns come first, then the inner one's.
    let cell = cell.concat();
    assert_eq!(cell.len(), 4, "{cell:?}");
    assert!(cell[2] + cell[3] <= cell[1], "{cell:?}");
}

/// A grid in another's cell starts no page there, whatever master it names:
/// it stays as wide as its cell.
#[test]
fn a_grid_in_a_cell_keeps_to_the_page_around_it() {
    let world = world(
        "page.landscape { page-size: A4 landscape; margin-inner: 25mm; margin-outer: 25mm; }\n\
         grid.wide { break-before: page(landscape); }\n",
        "#grid(column-tracks: (1fr, 1fr))[\n\
         #cell[Outer]\n\
         #cell[#grid(class: \"wide\", column-tracks: (1fr, 1fr))[\n | Length | Period |\n]]\n]\n",
    );
    let (document, _, _) = compile(&world);
    let widths = columns(&document);
    assert_eq!(widths.len(), 4, "{document}");
    assert!(widths[2] + widths[3] <= widths[1], "{widths:?}");
}

/// The tables of a document.
fn tables(document: &str) -> Vec<&str> {
    let ends = document.split("</w:tbl>");
    ends.filter_map(|t| t.split_once("<w:tbl>").map(|(_, t)| t))
        .collect()
}

/// Rules on header rows and rows reach Word's cells (D-2049-1).
#[test]
fn header_cells_and_rows_take_their_fills() {
    let world = world(
        "cell:header { background: #112233; }\ncell:nth-row(3) { background: #445566; }\n",
        "#grid(column-tracks: 2)[\n| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n| 5 | 6 |\n\
         | 7 | 8 |\n]\n",
    );
    let (document, _, _) = compile(&world);
    let rows: Vec<&str> = document.split("</w:tr>").take(5).collect();
    let fills = |fill: &str| -> Vec<usize> {
        let fill = format!("w:fill=\"{fill}\"");
        rows.iter().map(|row| row.matches(&fill).count()).collect()
    };
    assert_eq!(fills("112233"), [2, 0, 0, 0, 0], "{document}");
    assert_eq!(fills("445566"), [0, 0, 2, 0, 0], "{document}");
}

#[test]
fn tracks_narrower_than_the_grid_keep_their_width() {
    // The body is 160 mm wide, 9,071 twentieths of a point; the base
    // stylesheet draws the grid's rules across it (#1867).
    let grid = |hint: &str| {
        format!(
            "#grid({hint})[\n#cell[One cell with more text than fits in half of the body's \
             width, so that it breaks where its track ends.]\n]\n"
        )
    };
    let world = world(
        "grid.boxed cell { border: 0.5pt solid; }\n\
         grid.keyed > cell:nth-col(1) { background: #dddddd; }\n\
         grid.bare { border-top: none; border-bottom: none; }\n",
        &format!(
            "{}\n{}\n{}\n{}\n{}",
            grid("column-tracks: (50%,)"),
            grid("column-tracks: (1fr,)"),
            grid("column-tracks: (50%,), class: \"boxed\""),
            grid("column-tracks: (4cm,), class: \"bare\""),
            "#grid(column-tracks: (auto, auto))[\n| a | b |\n| c | d |\n]\n\n\
             #grid(column-tracks: (4cm, 4cm), class: \"keyed\")[\n| a | b |\n| c | d |\n]\n",
        ),
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let tables = tables(&document);
    assert_eq!(tables.len(), 6);
    // The rules go on over the room beside the track, which is the cell's
    // right margin, beside its padding of half of 11pt.
    assert!(columns(tables[0])[0].abs_diff(9071) <= 1, "{}", tables[0]);
    let margin = |by: u32| format!(r#"<w:right w:w="{by}" w:type="dxa"/>"#);
    let room = tables[0].contains(&margin(4535 + 110)) || tables[0].contains(&margin(4536 + 110));
    assert!(room, "{}", tables[0]);
    // How many cells have more room at their right than their padding. Their
    // margins above and below may move by the text's leading (D-1780-1).
    let wider = |table: &str| {
        let rights = table.split(r#"<w:right w:w=""#).skip(1);
        let own = |rest: &str| rest[..rest.find('"').unwrap()].parse::<u32>().unwrap();
        rights.filter(|rest| own(rest) > 110).count()
    };
    // A fraction fills the grid.
    assert_eq!(columns(tables[1]), [9071]);
    assert_eq!(wider(tables[1]), 0, "{}", tables[1]);
    // Borders of the cell's own, and no rules: the table ends at the track.
    assert!(columns(tables[2])[0].abs_diff(4535) <= 1, "{}", tables[2]);
    assert_eq!(wider(tables[2]), 0, "{}", tables[2]);
    assert_eq!(columns(tables[3]), [2268]);
    // A fill beside the last column does not end the rules at the tracks.
    assert!(columns(tables[5]).iter().sum::<u32>().abs_diff(9071) <= 2);
    // Automatic tracks: the room is the last column's cells' alone.
    assert!(columns(tables[4]).iter().sum::<u32>().abs_diff(9071) <= 2);
    assert_eq!(wider(tables[4]), 2, "{}", tables[4]);
}

/// The left and right margins each cell of a table sets for itself, in
/// twentieths of a point.
fn cell_sides(table: &str) -> Vec<Option<(u32, u32)>> {
    let side = |cell: &str, name: &str| {
        let at = cell.find(&format!("<w:{name} w:w=\""))?;
        let value = &cell[at + name.len() + 9..];
        value[..value.find('"')?].parse::<u32>().ok()
    };
    let cells = table.split("<w:tc>").skip(1);
    cells
        .map(|cell| {
            let margins = cell.split_once("<w:tcMar>")?.1.split_once("</w:tcMar>")?.0;
            Some((side(margins, "left")?, side(margins, "right")?))
        })
        .collect()
}

#[test]
fn a_line_that_just_fits_its_cell_takes_room_from_the_margins() {
    // Word sets text a little wider than Folio (#1894), and formulas more
    // (#1883). The columns stay where layout has them, and so does the text:
    // only the margins on the sides it is not flush with give way.
    let grid = |hint: &str, cell: &str| {
        format!("#grid(column-tracks: (auto, auto, 1fr){hint})[\n| {cell} | m | x |\n]\n\n")
    };
    let world = world(
        "grid.centred cell { align: center; }\n\
         grid.end cell { align: end; }\n\
         grid.tight cell { padding: 1pt; }\n",
        &[
            grid("", "$v$ ="),
            grid(", class: \"centred\"", "$v$ ="),
            grid(", class: \"end\"", "$v$ ="),
            grid(", class: \"tight\"", "$v$ ="),
            grid("", "speed"),
            "#grid(column-tracks: (4cm, 1fr))[\n| $v$ = | x |\n]\n\n".into(),
            "#grid(column-tracks: (auto, 1fr))[\n| $v = s \\/ t$ | x |\n| $v$ | x |\n]\n\n".into(),
            "#grid(column-tracks: (auto, 1fr))[\n#cell[\n$v$ =\n\n$v$\n]\n#cell[x]\n]\n\n".into(),
        ]
        .concat(),
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let tables = tables(&document);
    assert_eq!(tables.len(), 8);
    // Half of 11pt at each side.
    let full = 110;
    // The other cells say theirs only for the margins above and below, which
    // share the leading of their text (D-1780-1).
    let kept = Some((full, full));
    let sides: Vec<_> = tables.iter().map(|t| cell_sides(t)).collect();
    let (left, right) = sides[0][0].expect("the formula's cell gives way");
    assert_eq!(left, full);
    assert!((40..70).contains(&right), "{right}");
    // Text takes less, and the wide last column has room to spare.
    let (start, end) = sides[0][1].unwrap();
    assert!(start == full && (right + 1..70).contains(&end), "{end}");
    assert_eq!(sides[0][2], kept);
    // Centred text from both sides alike, text at the end from the start.
    let (left, right) = sides[1][0].unwrap();
    assert!(left == right && (70..95).contains(&left), "{left} {right}");
    let (left, right) = sides[2][0].unwrap();
    assert!((40..70).contains(&left) && right == full, "{left} {right}");
    // As far as the margin goes.
    assert_eq!(sides[3][0], Some((20, 0)));
    // A twentieth of the word's width, about 28pt, and 2pt.
    let (left, right) = sides[4][0].unwrap();
    assert!(left == full && (38..46).contains(&right), "{left} {right}");
    // Not a cell with room to spare.
    assert_eq!(sides[5], [kept; 2]);
    // Of a column, the cell that is as wide as it.
    // A formula alone in its cell stands where text does (D-1892-1).
    let (left, right) = sides[6][0].unwrap();
    assert!(left == full && right < full, "{left} {right}");
    assert_eq!(sides[6][2], kept);
    let (left, right) = sides[7][0].unwrap();
    assert!(left == full && (40..70).contains(&right), "{left} {right}");
    // The columns are those of the same grid without a formula's allowance.
    let widths = columns(tables[0]);
    assert!(widths.iter().sum::<u32>().abs_diff(9071) <= 2, "{widths:?}");
    assert_eq!(columns(tables[2]), widths);
}

#[test]
fn a_cell_whose_words_folio_sets_whole_does_not_hyphenate_in_word() {
    // Word's lines differ a little from Folio's and would end inside words
    // that Folio sets whole (#1894).
    let cell = |document: &str, styles: &str, text: &str| {
        let at = document.find(text).expect(text);
        let start = document[..at].rfind("<w:p>").unwrap();
        let id = document[start..at].split_once("<w:pStyle w:val=\"");
        let id = id.map_or("Normal", |(_, rest)| rest.split_once('"').unwrap().0);
        let (_, style) = styles.split_once(&format!("w:styleId=\"{id}\"")).unwrap();
        let style = style.split_once("</w:style>").unwrap().0;
        style.contains("<w:suppressAutoHyphens/>")
    };
    let world = world(
        "doc { hyphenate: true; }\n",
        "Text outside a table.\n\n\
         #grid(column-tracks: (auto, 2cm, 1fr))[\n\
         | Circuit | Electromagnetic interactions | A cell with room. |\n]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(cell(&document, &styles, "Circuit"));
    assert!(cell(&document, &styles, "A cell with room."));
    // Folio breaks a word of this one, and so may Word.
    assert!(!cell(&document, &styles, "Electromagnetic"));
    assert!(!cell(&document, &styles, "Text outside a table."));
}

#[test]
fn a_table_in_a_list_or_a_column_fills_it_and_keeps_its_track() {
    let text = "One cell with more text than fits in the track it stands in, so it breaks.";
    let mut world = world(
        "section.two { columns: 2; column-gap: 20pt; }\n",
        &format!(
            "- Item\n\n  #grid(column-tracks: (4cm,))[\n#cell[{text}]\n]\n\n\
             #section(class: \"two\")[\n#grid(column-tracks: (auto, auto))[\n| a | b |\n]\n]\n"
        ),
    );
    world
        .set_manifest(&format!("{MANIFEST}\n[components]\nmulticol = {{}}\n"))
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let tables = tables(&document);
    // The text is as wide as the track, 4 cm less its padding, whatever the
    // list's indent.
    let right = |table: &str| -> u32 {
        let (_, rest) = table.split_once("<w:tcMar>").expect(table);
        let (_, rest) = rest.split_once(r#"<w:right w:w=""#).unwrap();
        rest[..rest.find('"').unwrap()].parse().unwrap()
    };
    let track = columns(tables[0])[0] - right(tables[0]) + 110;
    assert!(track.abs_diff(2268) <= 2, "{}", tables[0]);
    // Two columns of the 9,071 between the margins, 20pt apart.
    let width = columns(tables[1]).iter().sum::<u32>();
    assert!(width.abs_diff((9071 - 400) / 2) <= 2, "{}", tables[1]);
}

#[test]
fn breakable_rows_may_split() {
    let world = world(
        "grid { row-breakable: true; }\n",
        "#grid(column-tracks: 2)[\n| a | b |\n]\n",
    );
    let (document, _, _) = compile(&world);
    assert!(document.contains("<w:tbl>"));
    assert!(!document.contains("<w:cantSplit/>"), "{document}");
    assert!(!document.contains("<w:tblHeader/>"), "{document}");
}

#[test]
fn table_styles_are_named_and_hold_the_cells_look() {
    let world = world(
        "grid.ruled cell { border-bottom: 0.5pt solid #808080; padding: 2pt 4pt; \
         background: #eeeeee; }\n\
         grid.ruled > cell:first { background: #ffcc00; }\n\
         grid.named { export-name: \"Results\"; }\n",
        "#grid(column-tracks: 2)[\n| a | b |\n]\n\n\
         #grid(class: \"ruled\", column-tracks: 2)[\n| c | d |\n| e | f |\n]\n\n\
         #grid(column-tracks: 2)[\n| g | h |\n]\n\n\
         #grid(class: \"named\", column-tracks: 2)[\n| i | j |\n]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The default table style: the base stylesheet's rules of 0.8pt above
    // and below and 0.4pt under the header rows, cells padded a quarter
    // and half of 11pt.
    let default = &styles[styles.find(r#"w:styleId="FolioTable""#).expect(&styles)..];
    let default = &default[..default.find("</w:style>").unwrap()];
    assert!(styles.contains(r#"<w:style w:type="table" w:default="1" w:styleId="FolioTable">"#));
    assert!(default.contains(r#"<w:top w:val="single" w:sz="6" w:space="0" w:color="000000"/>"#));
    assert!(default.contains(r#"<w:insideH w:val="nil"/>"#));
    assert!(default.contains(
        r#"<w:tblCellMar><w:top w:w="55" w:type="dxa"/><w:left w:w="110" w:type="dxa"/>"#
    ));
    assert!(default.contains(r#"<w:tblStylePr w:type="firstRow">"#));
    // Grids that look alike share a style named after their element; one
    // that looks otherwise is numbered; an export name names its own.
    assert!(styles.contains(r#"<w:style w:type="table" w:styleId="grid"><w:name w:val="grid"/>"#));
    assert!(styles.contains(r#"w:styleId="grid2"><w:name w:val="grid 2"/>"#));
    let used: Vec<&str> = document
        .split(r#"<w:tblStyle w:val=""#)
        .skip(1)
        .map(|rest| &rest[..rest.find('"').unwrap()])
        .collect();
    assert_eq!(used[..3], ["grid", "grid2", "grid"]);
    // Its name is the paragraphs' style's too where they take it, as
    // `Results Table`.
    assert!(used[3].starts_with("Results"), "{used:?}");
    assert!(
        styles.contains(&format!(
            r#"w:styleId="{}"><w:name w:val="Results"#,
            used[3]
        )),
        "{styles}"
    );
    // The ruled grid's style: the cells' rule between rows, their padding
    // as cell margins and their fill.
    let ruled = &styles[styles.find(r#"w:styleId="grid2""#).unwrap()..];
    let ruled = &ruled[..ruled.find("</w:style>").unwrap()];
    assert!(
        ruled.contains(r#"<w:insideH w:val="single" w:sz="4" w:space="0" w:color="808080"/>"#),
        "{ruled}"
    );
    assert!(
        ruled.contains(r#"<w:left w:w="80" w:type="dxa"/>"#),
        "{ruled}"
    );
    assert!(ruled.contains(r#"<w:shd w:val="clear" w:color="auto" w:fill="EEEEEE"/>"#));
    // The cell that looks otherwise says so itself.
    assert_eq!(
        document
            .matches(r#"<w:shd w:val="clear" w:color="auto" w:fill="FFCC00"/>"#)
            .count(),
        1,
        "{document}"
    );
}

#[test]
fn cells_keep_images_formulas_and_tables() {
    let mut world = world(
        "cell { padding: 0pt; }\n",
        "#grid(column-tracks: (3cm, 1fr))[\n\
         #cell[#image(\"wide.svg\", width: 100%, alt: \"A box.\")]\n\
         #cell[\n  $ s = u t $\n\n  #grid(column-tracks: 2)[\n  | x | y |\n  ]\n]\n\
         ]\n",
    );
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="1000"><rect width="4000" height="1000"/></svg>"#;
    world.set_file("wide.svg", svg.to_vec()).unwrap();
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The image as wide as its cell: 3 cm, a quarter as high, in EMU.
    assert!(
        document.contains(r#"<wp:extent cx="1080000" cy="270000"/>"#),
        "{document}"
    );
    // The display formula an equation (SPEC §8.3).
    assert!(document.contains("<m:oMathPara "), "{document}");
    // A table in a cell, followed by the paragraph a cell ends with.
    assert_eq!(document.matches("<w:tbl>").count(), 2);
    let inner = document.find("</w:tbl>").unwrap();
    assert!(
        document[inner..].starts_with("</w:tbl><w:p></w:p></w:tc>"),
        "{document}"
    );
}

#[test]
fn tables_side_by_side_are_kept_apart() {
    let world = world(
        "",
        "#grid(column-tracks: 2)[\n| a | b |\n]\n#grid(column-tracks: 2)[\n| c | d |\n]\n",
    );
    let (document, _, _) = compile(&world);
    // Word joins tables with nothing between them: an empty paragraph
    // keeps them two, 1pt high and with its space before as tall as the
    // 11pt Folio's layout has between them (#112).
    let between = &document[document.find("</w:tbl>").unwrap()..document.rfind("<w:tbl>").unwrap()];
    assert!(between.starts_with("</w:tbl><w:p><w:pPr>"), "{document}");
    assert!(
        between
            .contains(r#"<w:spacing w:before="200" w:after="0" w:line="20" w:lineRule="exact"/>"#),
        "{between}"
    );
    assert!(between.ends_with("</w:p>"), "{between}");
}

#[test]
fn a_cell_that_looks_otherwise_keeps_the_styles_other_sides() {
    let world = world(
        "grid > cell:first { border-left: 1pt solid #ff0000; }\n",
        "#grid(column-tracks: 2, header-rows: 1)[\n| a | b |\n| c | d |\n]\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // Its own left side, and nothing that would remove the grid's rule
    // above it or the header rule below it.
    assert_eq!(document.matches("<w:tcBorders>").count(), 1, "{document}");
    assert!(
        document.contains(
            r#"<w:tcBorders><w:left w:val="single" w:sz="8" w:space="0" w:color="FF0000"/></w:tcBorders>"#
        ),
        "{document}"
    );
    assert!(!document.contains(r#"w:val="nil""#), "{document}");
}

/// Which sides each cell of a table gives a border of its own, by the
/// first letters of their names.
fn own_borders(table: &str) -> Vec<String> {
    let cells = table.split("<w:tc>").skip(1);
    cells
        .map(|cell| {
            let borders = cell
                .split_once("<w:tcBorders>")
                .and_then(|(_, rest)| rest.split_once("</w:tcBorders>"))
                .map_or("", |(borders, _)| borders);
            let sides = ["top", "left", "bottom", "right"].into_iter();
            sides
                .filter(|side| borders.contains(&format!("<w:{side} ")))
                .map(|side| &side[..1])
                .collect()
        })
        .collect()
}

#[test]
fn the_grids_own_lines_win_over_its_cells() {
    // Most cells have no borders, so the last row's are its cells' own: they
    // give way to the grid's lines and the rule below its header, and stay
    // between rows and columns, and at an edge where the grid has no line
    // (#1926).
    let grid = |class: &str, hints: &str| {
        format!(
            "#grid(column-tracks: (1fr, 1fr, 1fr), class: \"{class}\"{hints})[\n\
             a\n\nb\n\n#cell[c]\n\nd\n\ne\n\nf\n\n#cell[g]\n\n#cell[h]\n\n#cell[i]\n]\n\n"
        )
    };
    let world = world(
        "grid cell { border: 0.5pt solid #808080; }\n\
         grid.boxed { border: 1pt solid; }\n\
         grid.open { border-top: none; border-bottom: none; }\n",
        &[
            grid("rules", ""),
            grid("boxed", ""),
            grid("open", ""),
            grid("rules", ", header-rows: 1"),
            // A cell that ends in the last row from the row above.
            "#grid(column-tracks: (1fr, 1fr))[\na\n\n#cell(rowspan: 2)[b]\n\nc\n]\n".to_owned(),
        ]
        .concat(),
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let tables: Vec<_> = tables(&document).into_iter().map(own_borders).collect();
    let row = |cells: [&str; 3]| cells.map(str::to_owned).to_vec();
    let none = row(["", "", ""]);
    let expected =
        |first: &str, last: [&str; 3]| [row(["", "", first]), none.clone(), row(last)].concat();
    assert_eq!(tables[0], expected("lbr", ["tlr", "tlr", "tlr"]));
    assert_eq!(tables[1], expected("lb", ["tr", "tlr", "tl"]));
    assert_eq!(tables[2], expected("tlbr", ["tlbr", "tlbr", "tlbr"]));
    assert_eq!(tables[3], expected("lr", ["tlr", "tlr", "tlr"]));
    assert_eq!(tables[4], ["", "lr", "", "lr"]);
}

#[test]
fn a_header_rule_runs_below_empty_places_and_hides_with_its_colour() {
    let grid = |class: &str, rows: &str| {
        format!(
            "#grid(class: \"{class}\", column-tracks: (1fr, 1fr), {rows})[\n\
             a\n\nb\n\nc\n\n#cell(row: 3, column: 1)[d]\n\n\
             #cell(row: 3, column: 2)[e]\n\nf\n\ng\n]\n\n"
        )
    };
    let world = world(
        "grid > cell { border-top: 1pt solid #c00000; }\n\
         grid.unseen { header-rule: 1pt solid #00000000; }\n",
        &[
            grid("seen", "header-rows: 2"),
            grid("unseen", "header-rows: 2"),
        ]
        .concat(),
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let tables: Vec<_> = tables(&document).into_iter().map(own_borders).collect();
    // The second header row ends in an empty place. The cells below it leave
    // their line to the rule, which is below that place too.
    assert_eq!(tables[0], ["", "", "b", "b", "", "", "", ""]);
    assert_eq!(tables[1], ["", "", "", "", "t", "t", "", ""]);
}

#[test]
fn a_nested_tables_rules_go_on_beside_its_cells() {
    // The lines below the cells of its only row are under the grid's own, so
    // nothing of the cells reaches too far (#1926); a line between two rows
    // would, and that table ends with its tracks.
    let world = world(
        "cell { padding: 2pt 4pt; border-bottom: 0.4pt solid #808080; }\n",
        "#grid(column-tracks: (1fr, 1fr))[\n#cell[a]\n#cell[\n\
         #grid(column-tracks: 2)[\n| x | y |\n]\n\n\
         #grid(column-tracks: 2, header-rows: 1)[\n| x | y |\n| z | w |\n]\n\n\
         #grid(column-tracks: 2)[\n| x | y |\n| z | w |\n]\n]\n]\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let widths: Vec<u32> = document
        .split("<w:tblGrid>")
        .skip(1)
        .map(|rest| {
            columns(&rest[..rest.find("</w:tblGrid>").unwrap()])
                .iter()
                .sum()
        })
        .collect();
    // Half of the body's 9,071 twentieths of a point, less the padding.
    let inside = 9071 / 2 - 160;
    assert_eq!(widths.len(), 4);
    assert!(widths[1].abs_diff(inside) <= 2, "{widths:?}");
    assert!(widths[2].abs_diff(inside) <= 2, "{widths:?}");
    assert!(widths[3] < 1000, "{widths:?}");
}

#[test]
fn a_section_that_ends_with_a_table_ends_after_it() {
    let world = world(
        "heading.part { break-before: odd-page; }\n",
        "#grid(column-tracks: 2)[\n| a | b |\n]\n\n#heading(class: \"part\")[Part two]\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The first section's properties in an empty paragraph after the
    // table, as Word keeps one there; the second's at the body's end.
    let table = document.find("</w:tbl>").expect(&document);
    assert!(
        document[table..].starts_with("</w:tbl><w:p><w:pPr><w:sectPr>"),
        "{document}"
    );
    assert_eq!(document.matches("<w:sectPr>").count(), 2, "{document}");
}
