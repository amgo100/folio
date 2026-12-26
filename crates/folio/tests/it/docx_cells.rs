//! Text in Word table cells and the spaces around display formulas in DOCX
//! builds (SPEC §11.2, D-1780-1, #1780, #1785): Word sets what a line has
//! beyond its text on one side of it, Folio half on each, so the cells'
//! margins and the spaces around a formula make up for it.

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, ReportItem, Target, World};

/// Text of 10 pt whose lines are 23.7 pt high, 10.2 pt (204 twentieths)
/// more than Word's at single spacing, of which `HALF` goes to each side.
const TEXT: &str = "doc { font: \"Source Serif 4\"; font-size: 10pt; leading: 10pt; }\n\
                    paragraph { space-before: 0pt; space-after: 0pt; }\n";
const HALF: u32 = 100;

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n\n\
                    [components]\nmulticol = {}\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("styles/main.fsty", &format!("{TEXT}{styles}"))
        .unwrap();
    let elements = "#element card(title: str) { kind: block\n body: blocks }\n\
                    #element frame() { kind: block\n body: blocks }\n\n";
    world
        .set_source("main.fol", &format!("{elements}{text}"))
        .unwrap();
    world
}

/// The document and styles parts of the compiled file.
fn compile(styles: &str, text: &str) -> (String, String) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(&world(styles, text), Target::Docx, Some(&variant)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let mut text = String::new();
        (archive.by_name(name).unwrap())
            .read_to_string(&mut text)
            .unwrap();
        text
    };
    (read("word/document.xml"), read("word/styles.xml"))
}

/// The value of `attribute` in the first `tag` of `xml`.
fn value<'a>(xml: &'a str, tag: &str, attribute: &str) -> Option<&'a str> {
    let rest = xml.split(&format!("<w:{tag} ")).nth(1)?;
    let rest = rest[..rest.find("/>").unwrap()]
        .split(&format!("w:{attribute}=\""))
        .nth(1)?;
    Some(&rest[..rest.find('"').unwrap()])
}

/// What the paragraph that holds `text` says of its spacing, itself or
/// through its styles.
fn spacing(document: &str, styles: &str, text: &str, attribute: &str) -> String {
    let at = (document.find(text)).unwrap_or_else(|| panic!("{text}: {document}"));
    let start = document[..at].rfind("<w:p>").unwrap();
    let paragraph = &document[start..at + document[at..].find("</w:p>").unwrap()];
    if let Some(own) = value(paragraph, "spacing", attribute) {
        return own.to_owned();
    }
    let mut id = value(paragraph, "pStyle", "val").unwrap_or("Normal");
    loop {
        let at = (styles.find(&format!("w:styleId=\"{id}\""))).unwrap_or_else(|| panic!("{id}"));
        let style = &styles[at..at + styles[at..].find("</w:style>").unwrap()];
        if let Some(found) = value(style, "spacing", attribute) {
            return found.to_owned();
        }
        match value(style, "basedOn", "val") {
            Some(base) => id = base,
            None => {
                return value(styles, "spacing", attribute)
                    .unwrap_or("0")
                    .to_owned();
            }
        }
    }
}

/// The same as a number.
pub(super) fn twips(document: &str, styles: &str, text: &str, attribute: &str) -> u32 {
    (spacing(document, styles, text, attribute).parse()).unwrap()
}

/// The top and bottom margins that the cell of `text` says.
fn margins(document: &str, text: &str) -> Option<(u32, u32)> {
    let at = (document.find(text)).unwrap_or_else(|| panic!("{text}: {document}"));
    let start = document[..at].rfind("<w:tc>").unwrap();
    let cell = document[start..at].split("<w:tcMar>").nth(1)?;
    let side = |side| value(cell, side, "w").unwrap().parse().unwrap();
    Some((side("top"), side("bottom")))
}

/// Whether two lengths agree within a twentieth of a point of rounding.
#[track_caller]
fn near(a: u32, b: u32) {
    assert!(a.abs_diff(b) <= 3, "{a} against {b}");
}

#[test]
fn a_cell_with_room_above_its_text_keeps_its_lines() {
    let (document, styles) = compile(
        "cell { padding: 8pt; }\n",
        "#grid(column-tracks: (1fr, 1fr))[\n| Left | Right |\n]\n",
    );
    for text in ["Left", "Right"] {
        let (top, bottom) = margins(&document, text).unwrap();
        near(top, 160 - HALF);
        near(bottom, 160 + HALF);
        assert_eq!(spacing(&document, &styles, text, "lineRule"), "atLeast");
        assert_eq!(spacing(&document, &styles, text, "before"), "0");
    }
}

#[test]
fn a_cell_without_room_above_its_text_has_multiple_lines() {
    let (document, styles) = compile(
        "render card { header: field(title); body: slot(); }\ncard { padding: 8pt; }\n",
        "Before.\n\n#card(title: \"Head\")[First.\n\nLast.]\n\nAfter.\n",
    );
    let (top, bottom) = margins(&document, "Head").unwrap();
    near(top, 160 - HALF);
    near(bottom, HALF);
    assert_eq!(spacing(&document, &styles, "Head", "lineRule"), "atLeast");
    let (top, bottom) = margins(&document, "First.").unwrap();
    near(top, HALF);
    near(bottom, 160 - HALF);
    for text in ["First.", "Last."] {
        assert_eq!(spacing(&document, &styles, text, "lineRule"), "auto");
        assert!(twips(&document, &styles, text, "line") > 400);
    }
    for text in ["Before.", "After."] {
        assert_eq!(spacing(&document, &styles, text, "lineRule"), "atLeast");
    }
}

/// The least height of the row of `text`.
fn height(document: &str, text: &str) -> u32 {
    let at = (document.find(text)).unwrap_or_else(|| panic!("{text}: {document}"));
    let row = &document[document[..at].rfind("<w:tr>").unwrap()..at];
    let height = value(row, "trHeight", "val").expect("a least height");
    height.parse().unwrap()
}

/// Word adds a row's margins and lines to its least height (#1806).
#[test]
fn the_body_of_a_taller_box_leaves_room_for_its_margins() {
    let body = |frame: &str| {
        let style = format!(
            "render card {{ header: field(title); body: slot(); }}\n\
             card {{ min-height: 120pt; align-content: center; {frame} }}\n\
             card header {{ space-after: 6pt; }}\n"
        );
        let (document, styles) = compile(&style, "#card(title: \"Head\")[Inside]\n");
        // The space below the header's text is the body's height too.
        assert_eq!(spacing(&document, &styles, "Head", "after"), "0");
        let (top, bottom) = margins(&document, "Inside").unwrap();
        (height(&document, "Inside"), top + bottom)
    };
    let (plain, none) = body("");
    let (padded, margins) = body("padding: 8pt;");
    assert_eq!(none, 0);
    near(margins, 160);
    // The box is 16 pt taller, 8 of them above the header.
    near(padded, plain);
    // Its line below is outside the row.
    near(body("border: 2pt solid #000000;").0, plain);
}

#[test]
fn a_rows_least_height_leaves_room_for_its_margins_and_lines() {
    let grid = |style: &str| {
        let (document, _) = compile(
            &format!("grid {{ row-tracks: 60pt 60pt; }}\n{style}\n"),
            "#grid(column-tracks: (1fr, 1fr), header-rows: 1)[\n| Left | Right |\n| Low | Last |\n]\n",
        );
        (height(&document, "Left"), height(&document, "Low"))
    };
    let bare = "grid { header-rule: none; } cell { padding: 0pt; border: none; }";
    assert_eq!(grid(bare), (1200, 1200));
    let padded = "grid { header-rule: none; } cell { padding: 8pt 4pt 10pt; border: none; }";
    assert_eq!(grid(padded), (840, 840));
    // A line above the first row and one below each.
    let lined = "grid { header-rule: none; border-top: none; border-bottom: none; } \
                 cell { padding: 0pt; border: 1pt solid #000000; }";
    assert_eq!(grid(lined), (1160, 1180));
    // The grid's own lines stand outside its rows in Folio's layout too.
    let framed = "grid { header-rule: none; border: 2pt solid #000000; } \
                  cell { padding: 0pt; border: none; }";
    assert_eq!(grid(framed), (1200, 1200));
    let ruled = "grid { header-rule: 1pt solid #000000; } cell { padding: 0pt; border: none; }";
    assert_eq!(grid(ruled), (1180, 1200));
}

/// A multiple would make a line with a fraction higher than Folio's, so that
/// a long text ran out of the shapes behind it.
#[test]
fn a_cell_whose_text_has_a_fraction_keeps_its_lines() {
    let card = "render card { header: field(title); body: slot(); }\n";
    let of = |styles: &str, formula: &str| {
        compile(
            &format!("{card}{styles}"),
            &format!("#card(title: \"Head\")[First.\n\nSo {formula} here.\n\nLast.]\n"),
        )
    };
    // The room its text needs comes off the foot of the header above it.
    let (document, styles) = of("card { padding: 8pt; }\n", "$a = b / c$");
    for text in ["First.", "here.", "Last."] {
        assert_eq!(spacing(&document, &styles, text, "lineRule"), "atLeast");
    }
    let (top, bottom) = margins(&document, "Head").unwrap();
    near(top, 160 - HALF);
    assert_eq!(bottom, 0);
    let (top, bottom) = margins(&document, "First.").unwrap();
    assert_eq!(top, 0);
    near(bottom, 160 + HALF);
    let (document, styles) = of("card { padding: 8pt; }\n", "$a =^\"def\" b$");
    assert_eq!(spacing(&document, &styles, "First.", "lineRule"), "atLeast");
    // A header with a fill of its own keeps its height.
    let filled = "card { padding: 8pt; }\ncard header { background: #eee; }\n";
    let (document, styles) = of(filled, "$a = b / c$");
    assert_eq!(spacing(&document, &styles, "First.", "lineRule"), "atLeast");
    let (_, bottom) = margins(&document, "First.").unwrap();
    assert_eq!(bottom, 160);
    // A formula no higher than the text leaves the lines a multiple.
    for formula in ["$a = b^2$", "$v = 3 x_1$"] {
        let (document, styles) = of("card { padding: 8pt; }\n", formula);
        assert_eq!(spacing(&document, &styles, "First.", "lineRule"), "auto");
    }
}

#[test]
fn a_cell_without_padding_or_leading_moves_nothing() {
    let grid = "#grid(column-tracks: (1fr, 1fr))[\n| Left | Right |\n]\n";
    let (document, styles) = compile("cell { padding: 0pt; }\n", grid);
    assert!(margins(&document, "Left").is_none_or(|m| m == (0, 0)));
    assert_eq!(spacing(&document, &styles, "Left", "lineRule"), "atLeast");
    let (document, _) = compile("doc { leading: 0pt; }\ncell { padding: 8pt; }\n", grid);
    assert!(margins(&document, "Left").is_none_or(|m| m == (160, 160)));
}

/// Word gives every cell of a row the largest of their top margins.
#[test]
fn the_cells_of_a_row_share_the_smallest_top_margin() {
    let (document, styles) = compile(
        "cell { padding: 8pt; }\n",
        "#grid(column-tracks: (1fr, 1fr))[\n#cell[Text]\n#cell[$ a = b $]\n]\n",
    );
    let (text, _) = margins(&document, "Text").unwrap();
    let (formula, bottom) = margins(&document, "<m:oMathPara").unwrap();
    near(text, 160 - HALF);
    assert_eq!(text, formula);
    // The formula has nothing beyond it to share, but its padding gives way
    // to what Word leaves below it and Folio does not, at most 2.2 pt of
    // 10 pt text (#1941).
    assert!((116..150).contains(&bottom), "{bottom}");
    // Of the rest of its own margin, less what Word's line reaches further
    // above it (2.5 pt), half is its space before, which Word counts twice for
    // it, and half its space after (#1993), with the 8.4 pt its baseline is
    // lower to be the text's (D-2057-1).
    const DOWN: u32 = 168;
    let before = twips(&document, &styles, "<m:oMathPara", "before");
    let after = twips(&document, &styles, "<m:oMathPara", "after");
    assert!(before.abs_diff(after) <= 1, "{before}, {after}");
    let lowered = 160 + DOWN - text - before - after;
    assert!(before == 0 || lowered.abs_diff(50) < 6, "{lowered}");
    assert_eq!(twips(&document, &styles, "Text", "before"), 0);
}

/// Text beside a taller first line stands on its baseline (D-2057-1).
#[test]
fn a_rows_first_lines_share_a_baseline() {
    let styles = "cell { padding: 8pt; }\ncell.large { font-size: 20pt; leading: 10pt; }\n";
    let row = |first: &str| format!("#grid(column-tracks: 2)[\n{first}\n#cell[Beside]\n]\n");
    let top = |text: &str| {
        let (document, styles) = compile(styles, text);
        margins(&document, "Beside").map_or(160, |(top, _)| top)
            + twips(&document, &styles, "Beside", "before")
    };
    let plain = top(&row("#cell[Text]"));
    // Text twice as large reaches 10.36 pt further above its baseline.
    near(top(&row("#cell(class: \"large\")[Text]")), plain + 207);
    // A fraction of a display reaches further up than text does.
    assert!(top(&row("#cell[$ ((a/b)/(c/d))/e $]")) > plain + 60);
    // A formula as low as text moves nothing.
    assert_eq!(top(&row("#cell[$a = b$]")), plain);
    // Nor does one beside a cell that is placed at its foot.
    let foot = format!("{styles}cell.foot {{ align-content: end; }}\n");
    let (document, sheet) = compile(
        &foot,
        "#grid(column-tracks: 2)[\n#cell(class: \"large\")[Text]\n\
         #cell(class: \"foot\")[Beside]\n]\n",
    );
    assert_eq!(twips(&document, &sheet, "Beside", "before"), 0);
    // Nor does a column set, whose lines are its regions'.
    let columns = format!("{styles}cell.large {{ columns: 2; }}\n");
    let (document, sheet) = compile(
        &columns,
        &row(&format!("#cell(class: \"large\")[{}]", "Text ".repeat(60))),
    );
    assert_eq!(twips(&document, &sheet, "Beside", "before"), 0);
    // Hidden content holds the text beside it where it is when shown.
    let hidden = format!("{styles}cell.large {{ display: hidden; }}\n");
    let (document, sheet) = compile(&hidden, &row("#cell(class: \"large\")[Text]"));
    let beside = margins(&document, "Beside").map_or(160, |(top, _)| top)
        + twips(&document, &sheet, "Beside", "before");
    near(beside, plain + 207);
}

/// Word cuts off the foot of a formula in a cell where its line is lower than
/// single spacing, so the cell's margin makes up for all that the line has
/// above it, and without one the formula stands low (#2057).
#[test]
fn a_formula_in_a_cell_keeps_its_whole_line() {
    for formula in ["a/(q y)", "(a/b)/c", "sqrt(a/b)/g", "sqrt(y)", "y = a"] {
        for (padding, columns) in [(8, 1), (8, 2), (0, 1)] {
            let grid = format!(
                "#grid(column-tracks: {columns})[\n#cell[$ {formula} $]\n#cell[Beside]\n]\n"
            );
            let sheet = format!("cell {{ padding: {padding}pt; }}\n");
            let (document, styles) = compile(&sheet, &grid);
            let line = twips(&document, &styles, "<m:oMathPara", "line");
            assert_eq!(line, 240, "{formula}, {padding}");
            let top = margins(&document, "<m:oMathPara").map_or(20 * padding, |m| m.0);
            assert!(padding == 0 || top < 160, "{formula}: {top}");
        }
    }
}

/// Word sets a line with a fraction as high as that needs, with nothing left
/// above it, and text at the foot of its line, which layout does not: the
/// fraction goes down to the text's baseline (D-2057-1).
#[test]
fn a_fraction_in_a_line_goes_down_to_the_text_beside_it() {
    let (document, styles) = compile(
        "doc { font: \"STIX Two Text\"; math-font: \"STIX Two Math\"; }\ncell { padding: 8pt; }\n",
        "#grid(column-tracks: 2)[\n#cell[Take $s/t$]\n#cell[Beside]\n]\n",
    );
    let before = |text: &str| twips(&document, &styles, text, "before");
    assert!((20..80).contains(&before("Take")), "{}", before("Take"));
    assert_eq!(before("Beside"), 0);
}

/// A cell whose margin cannot make up for all that Word's line has above a
/// formula has it lower, and the text beside it with it (#2057).
#[test]
fn text_goes_down_to_a_formula_that_stands_low() {
    let above = |padding: &str| {
        let (document, styles) = compile(
            &format!(
                "doc {{ font: \"STIX Two Text\"; math-font: \"STIX Two Math\"; }}\n\
                 cell {{ padding: {padding}; }}\n"
            ),
            "One.\n\nTwo.\n\nThree.\n\n\
             #grid(column-tracks: 2)[\n#cell[$ (a/b)/(c/d) $]\n#cell[Beside]\n]\n",
        );
        let top = |text: &str| {
            margins(&document, text).map_or(0, |m| m.0) + twips(&document, &styles, text, "before")
        };
        i64::from(top("Beside")) - i64::from(top("<m:oMathPara"))
    };
    let (padded, bare) = (above("8pt"), above("0pt"));
    assert!(
        padded > 60 && (bare - padded).abs() <= 2,
        "{bare}, {padded}"
    );
    let level = padded;
    // Beside larger text the formula goes down, by as much more as its margin
    // could not take.
    let lowered = |padding: &str| {
        let (document, styles) = compile(
            &format!(
                "doc {{ font: \"STIX Two Text\"; math-font: \"STIX Two Math\"; }}\n\
                 cell {{ padding: {padding}; }}\ncell.large {{ font-size: 40pt; }}\n"
            ),
            "One.\n\nTwo.\n\nThree.\n\n#grid(column-tracks: 2)[\n\
             #cell[$ a/b $]\n#cell(class: \"large\")[Large]\n]\n",
        );
        let read = |text: &str, side| twips(&document, &styles, text, side);
        let formula = "<m:oMathPara";
        let margin = |text: &str| margins(&document, text).map_or(0, |m| i64::from(m.0));
        // What is left of its space goes half above it, where Word counts it
        // twice, and half below.
        let shift = i64::from(read(formula, "before") + read(formula, "after"));
        margin(formula) + shift - margin("Large") - i64::from(read("Large", "before"))
    };
    // Its margin gives 0.24em of 10 pt where it can.
    let (padded, bare) = (lowered("8pt"), lowered("0pt"));
    assert!(bare > 100, "{bare}, {padded}");
    assert!((bare - padded).abs() <= 3, "{bare}, {padded}");
    // Where the row's margin lowers it, it has no space to give up.
    assert!((above("0pt; } cell:nth-col(2) { padding: 30pt") - level).abs() <= 2);
    // Hidden content in a cell counts from inside the cell's padding.
    let hidden = |padding: &str| {
        let (document, styles) = compile(
            &format!(
                "doc {{ font: \"STIX Two Text\"; }}\ncell {{ padding: {padding}; }}\n\
                 section.gone {{ display: hidden; font-size: 40pt; }}\n"
            ),
            "One.\n\nTwo.\n\nThree.\n\n#grid(column-tracks: 2)[\n\
             #cell[#section(class: \"gone\")[Large]]\n#cell[Beside]\n]\n",
        );
        let margin = margins(&document, "Beside").map_or(0, |m| m.0);
        i64::from(margin + twips(&document, &styles, "Beside", "before"))
    };
    let (padded, bare) = (hidden("8pt"), hidden("0pt"));
    assert!(bare > 200, "{bare}");
    assert!((padded - bare - 160).abs() <= 3, "{bare}, {padded}");
    // Subscripts reach no further down in a line that is a multiple of single
    // spacing, which has its room below.
    let (document, styles) = compile(
        "cell { padding: 1pt 4pt 6pt; }\n",
        "#grid(column-tracks: 2)[\n#cell[$v_y = u_y$]\n#cell[$v_x = u_x$]\n]\n",
    );
    for formula in [">v</m:t>", ">x</m:t>"] {
        assert_eq!(spacing(&document, &styles, formula, "lineRule"), "auto");
        assert_eq!(twips(&document, &styles, formula, "before"), 0);
    }
}

/// Of 10 pt text, a formula stands 3 pt lower in Word's line than in
/// Folio's.
const ABOVE: u32 = 60;

#[test]
fn a_formula_between_text_has_folios_spaces() {
    let (document, styles) = compile(
        "math { space-before: 6pt; space-after: 6pt; }\n",
        "Above.\n\n$ a = b $\n\nBelow.\n",
    );
    let formula = |attribute| spacing(&document, &styles, "<m:oMathPara", attribute);
    assert_eq!(
        (formula("line"), formula("lineRule")),
        ("240".into(), "auto".into())
    );
    // What stands above it is below the text before it (#1981).
    assert_eq!(formula("before"), "0");
    near(
        twips(&document, &styles, "Above.", "after"),
        120 + HALF - ABOVE,
    );
    near(formula("after").parse().unwrap(), 120 - HALF);
    for text in ["Above.", "Below."] {
        assert_eq!(spacing(&document, &styles, text, "lineRule"), "atLeast");
        assert_eq!(twips(&document, &styles, text, "before"), 0);
    }
    assert_eq!(twips(&document, &styles, "Below.", "after"), 0);
}

#[test]
fn a_formula_in_a_frame_has_folios_spaces() {
    let frame = "frame { border: 0.5pt solid #112233; padding: 8pt; }\n";
    let text = "#frame[Above.\n\n$ a = b $\n\nBelow.]\n";
    let (document, styles) = compile(
        &format!("{frame}math {{ space-before: 9pt; space-after: 9pt; }}\n"),
        text,
    );
    near(
        twips(&document, &styles, "Above.", "after"),
        180 - HALF - ABOVE,
    );
    assert_eq!(twips(&document, &styles, "<m:oMathPara", "before"), 0);
    near(
        twips(&document, &styles, "<m:oMathPara", "after"),
        180 + HALF,
    );
    // Without room above it, no more goes below than was taken there.
    let (document, styles) = compile(
        &format!("{frame}math {{ space-before: 2pt; space-after: 2pt; }}\n"),
        text,
    );
    assert_eq!(twips(&document, &styles, "<m:oMathPara", "before"), 0);
    assert_eq!(twips(&document, &styles, "<m:oMathPara", "after"), 80);
}

/// A frame that starts with a formula has an empty paragraph as tall as its
/// border and padding above. The room Word leaves above the formula comes
/// off the formula's own space, and the rest of it off that paragraph.
#[test]
fn a_formula_that_starts_a_frame_has_folios_space() {
    let spaces = |space: u32| {
        let rules = format!(
            "frame {{ border: 0.5pt solid #112233; padding: 8pt; }}\n\
             math {{ space-before: {space}pt; }}\n"
        );
        let (document, styles) = compile(&rules, "#frame[$ a = b $\n\nBelow.]\n");
        let strut = document.split("w:lineRule=\"exact\"").next().unwrap();
        let strut = strut.rsplit("w:line=\"").next().unwrap();
        let strut: u32 = strut[..strut.find('"').unwrap()].parse().unwrap();
        (strut, twips(&document, &styles, "<m:oMathPara", "before"))
    };
    let (strut, before) = spaces(9);
    assert_eq!(strut, 170);
    near(before, 180 - ABOVE);
    assert_eq!(spaces(1), (170 - (ABOVE - 20), 0));
}

/// The greater of the two spaces that meet is what Word sets, so the text's
/// is cut too.
#[test]
fn a_texts_own_space_beside_a_formula_is_cut_too() {
    let (document, styles) = compile(
        "paragraph { space-before: 7pt; space-after: 0pt; }\n\
         math { space-before: 0pt; space-after: 0pt; }\n",
        "Above.\n\n$ a = b $\n\nBelow.\n",
    );
    near(twips(&document, &styles, "Below.", "before"), 140 - HALF);
}

/// A drawing behind a cell's text stays where the box is when the margins
/// around the text move.
#[test]
fn a_backdrop_in_a_cell_stays_at_the_boxs_top() {
    let (document, styles) = compile(
        "card { padding: 8pt; }\n\
         render card { header: field(title); body: slot();\n\
           backdrop: shape(rect((0%, 0%), (100%, 100%))); }\n",
        "#card(title: \"Head\")[Body.]\n",
    );
    let (top, _) = margins(&document, "Head").unwrap();
    near(top, 160 - HALF);
    // As far above the paragraph as the cell's margin is high.
    assert_eq!(offsets(&document).1, -i64::from(top), "{document}");
    assert_eq!(spacing(&document, &styles, "Head", "lineRule"), "atLeast");
}

/// The offsets of the first group, in twentieths of a point, from its
/// paragraph's column and top.
fn offsets(document: &str) -> (i64, i64) {
    let offset = |position: &str| {
        let at = document.find(position).unwrap();
        let offset = document[at..].split("<wp:posOffset>").nth(1).unwrap();
        offset[..offset.find('<').unwrap()].parse::<i64>().unwrap() / 635
    };
    (
        offset("<wp:positionH relativeFrom=\"column\">"),
        offset("<wp:positionV relativeFrom=\"paragraph\">"),
    )
}

/// A box whose first text stands in a table's cell: its backdrop is anchored
/// there, and stands at the box's top left over the margins of both cells.
/// The box's own margin stays, since no text of its own stands below it.
#[test]
fn a_backdrop_anchored_in_a_nested_cell_stays_at_the_boxs_top() {
    let rules = "card { padding: 8pt; border-radius: 6pt; background: #ffffff; }\n\
                 cell { padding: 3pt; }\n\
                 render card { body: slot();\n\
                   backdrop: shape(rect((0%, 0%), (100%, 100%))); }\n";
    let table = "#grid(column-tracks: (1fr,))[\n| Inner |\n]";
    let text = format!("#card(title: \"\")[\n{table}\n\nLast.\n]\n");
    let (document, _) = compile(rules, &text);
    // Less padding than half the leading: all of it goes.
    assert_eq!(margins(&document, "Inner").unwrap(), (0, 120));
    assert_eq!(offsets(&document), (-(160 + 60), -160), "{document}");
}

/// Word anchors nothing for a box in another box's cell, and the outer
/// box's backdrop moves by its own cell's margin only.
#[test]
fn a_box_in_a_boxs_cell_does_not_move_the_outer_backdrop() {
    let rules = "card { padding: 8pt; }\n\
                 card card { padding: 3pt; }\n\
                 render card { header: field(title); body: slot();\n\
                   backdrop: shape(rect((0%, 0%), (100%, 100%))); }\n";
    let text = "#card(title: \"Outer\")[\n#card(title: \"Inner\")[Text.]\n]\n";
    let (document, _) = compile(rules, text);
    let groups = document.matches("<mc:Choice").count();
    assert_eq!(groups, 1, "{document}");
    let (top, _) = margins(&document, "Outer").unwrap();
    near(top, 160 - HALF);
    assert_eq!(margins(&document, "Inner").unwrap().0, 0);
    assert_eq!(offsets(&document).1, -i64::from(top));
}

/// A table whose cells' margins move says so in the export report, once:
/// its style's no longer reach them.
#[test]
fn moved_margins_are_reported_as_direct() {
    let reported = |padding: &str| {
        let world = world(
            &format!("cell {{ padding: {padding}; }}\n"),
            "#grid(column-tracks: (1fr, 1fr))[\n| Left | Right |\n]\n",
        );
        let key = BuildKey {
            variant: Some(Name::new("notes").unwrap()),
            version: None,
            target: Target::Docx,
        };
        let reports = folio::export_report(&world, [key]).unwrap();
        let padding = |item: &&ReportItem| {
            matches!(item, ReportItem::Direct { property, element, .. }
                if property == "padding" && element == "grid")
        };
        (reports[0].items.iter().map(|i| &i.item))
            .filter(padding)
            .count()
    };
    assert_eq!(reported("8pt"), 1);
    assert_eq!(reported("0pt"), 0);
}

/// Kept space has no text in lines, so the space between it and the text
/// of its cell makes up for the text's share.
#[test]
fn text_beside_another_thing_in_a_cell_keeps_its_distance() {
    let grid = |cell: &str| format!("#grid(column-tracks: (1fr,))[\n#cell[{cell}]\n]\n");
    let rules = "cell { padding: 8pt; }\nsection.room { min-height: 30pt; }\n";
    let (document, styles) = compile(rules, &grid("Text\n\n#section(class: \"room\")[]"));
    let (top, bottom) = margins(&document, "Text").unwrap();
    near(top, 160 - HALF);
    assert_eq!(bottom, 160);
    let after = twips(&document, &styles, "Text", "after");
    let before = twips(&document, &styles, "w:lineRule=\"exact\"", "before");
    near(after.max(before), HALF);
}

/// The lines of a formula that are numbered one by one stand the leading
/// apart, and the spaces around the formula only at its ends.
#[test]
fn a_formulas_numbered_lines_stand_the_leading_apart() {
    let (document, styles) = compile(
        "math { space-before: 6pt; space-after: 6pt; numbering: \"(1)\"; }\n",
        "Above.\n\n$ a = b <one> \\\n c = d <two> $\n\nBelow.\n",
    );
    let formulas: Vec<&str> = (document.split("<w:p>"))
        .filter(|p| p.contains("<m:oMathPara"))
        .collect();
    assert_eq!(formulas.len(), 2, "{document}");
    let of = |paragraph: &str, attribute| {
        let one = format!("<w:p>{paragraph}");
        twips(&one, &styles, "<m:oMathPara", attribute)
    };
    near(
        twips(&document, &styles, "Above.", "after"),
        120 + HALF - ABOVE,
    );
    near(of(formulas[0], "after"), 200 - ABOVE);
    near(of(formulas[1], "after"), 120 - HALF);
}

/// A formula gives an export name's style its formatting where all its text
/// is changed by overrides, but not its lines.
#[test]
fn an_override_beside_a_formula_stays_direct() {
    let (document, styles) = compile(
        "frame { export-name: \"Note\"; }\n",
        "#frame[#styled(color: rgb(\"#c00000\"))[\n\nRed.\n\n]\n\n$ a = b $]\n",
    );
    let at = (styles.find("w:styleId=\"Note\"")).unwrap_or_else(|| panic!("{styles}"));
    let style = &styles[at..at + styles[at..].find("</w:style>").unwrap()];
    assert!(!style.contains("C00000"), "{style}");
    assert!(!style.contains("w:line=\"240\""), "{style}");
    assert!(document.contains("C00000"), "{document}");
}

/// The space above a line that starts with a run-in element is cut below a
/// formula as another line's is.
#[test]
fn a_run_in_below_a_formula_has_folios_space() {
    let (document, styles) = compile(
        "paragraph { space-before: 7pt; }\nmath { space-before: 0pt; space-after: 0pt; }\n\
         heading { display: run-in; space-before: 7pt; space-after: 0pt; \
         font-size: 10pt; }\n",
        "Above.\n\n$ a = b $\n\n= Lead\n\nBelow.\n",
    );
    near(twips(&document, &styles, "Lead", "before"), 140 - HALF);
}

/// The side `side` of the frame of the paragraph that holds `text`: its
/// distance from the text, or `None` where it has none.
fn side(document: &str, styles: &str, text: &str, side: &str) -> Option<u32> {
    let at = (document.find(text)).unwrap_or_else(|| panic!("{text}: {document}"));
    let start = document[..at].rfind("<w:p>").unwrap();
    let mut id = value(&document[start..at], "pStyle", "val").unwrap_or("Normal");
    loop {
        let at = (styles.find(&format!("w:styleId=\"{id}\""))).unwrap_or_else(|| panic!("{id}"));
        let style = &styles[at..at + styles[at..].find("</w:style>").unwrap()];
        if let Some(said) = value(style, side, "val") {
            return (said != "nil").then(|| value(style, side, "space").unwrap().parse().unwrap());
        }
        id = value(style, "basedOn", "val")?;
    }
}

const FORMULA: &str = "<m:t xml:space=\"preserve\">v</m:t>";

/// Word shades a display formula past the text beside it by its frame's
/// sides, and leaves more room around it than Folio (#1941).
#[test]
fn a_fill_in_a_cell_is_as_wide_and_as_high_with_a_formula() {
    let compile = |text: &str| {
        compile(
            "frame { background: #dde8f5; padding: 9pt; }\n",
            &format!("#grid(column-tracks: (1fr,))[\n#cell[#frame[{text}]]\n]\n"),
        )
    };
    let (document, styles) = compile("Plain.");
    let sides = |document: &str, styles: &str, text: &str| {
        ["top", "left", "bottom", "right"].map(|s| side(document, styles, text, s))
    };
    let [top, left, bottom, right] = sides(&document, &styles, "Plain.");
    assert!(left.is_some() && left == right);

    // The formula's piece has no sides, and meets the text's, whose sides
    // stand where Word draws them 1.4 pt past the cell's text, as far as it
    // shades the formula.
    let (left, right) = (left.map(|at| at + 2), right.map(|at| at + 2));
    let (document, styles) = compile("First.\n\n$ v = u + a t $");
    let first = sides(&document, &styles, "First.");
    assert_eq!(first, [top, left, None, right]);
    let [above, start, foot, end] = sides(&document, &styles, FORMULA);
    assert_eq!((above, start, end), (None, None, None));
    // Its foot lies nearer than the padding by what Word leaves below it.
    assert!(foot.unwrap() < 9, "{foot:?}");
    assert_eq!(twips(&document, &styles, "First.", "after"), 0);

    // In the middle, the space around it is in its own piece.
    let (document, styles) = compile("First.\n\n$ v = u + a t $\n\nLast.");
    assert_eq!(
        sides(&document, &styles, "First."),
        [top, left, None, right]
    );
    let [_, start, _, end] = sides(&document, &styles, FORMULA);
    assert_eq!((start, end), (None, None));
    let last = sides(&document, &styles, "Last.");
    assert_eq!((last[0], last[1], last[3]), (None, left, right));
    assert!(last[2] <= bottom, "{last:?}");
    for text in ["First.", FORMULA, "Last."] {
        assert_eq!(twips(&document, &styles, text, "before"), 0, "{text}");
        assert_eq!(twips(&document, &styles, text, "after"), 0, "{text}");
    }

    // Word leaves its room above one that starts the box too.
    let (document, styles) = compile("$ v = u + a t $");
    let [above, start, foot, end] = sides(&document, &styles, FORMULA);
    assert!(
        above.unwrap() < 9 && foot.unwrap() < 9,
        "{above:?} {foot:?}"
    );
    assert_eq!((start, end), (None, None));
}

/// Word sets the text of an exact line four fifths down it: cells of one row
/// with lines of two heights have the margins that level them (#2052).
#[test]
fn exact_lines_of_two_sizes_are_level_in_a_row() {
    let (document, styles) = compile(
        "doc { line-height: 2; }\n.big { font-size: 30pt; }\ncell { padding: 8pt; }\n",
        "#grid(column-tracks: (1fr, 1fr))[\n\
         #cell[Small]#cell[#section(class: \"big\")[Large]]\n]\n",
    );
    let down = |text: &str| {
        assert_eq!(spacing(&document, &styles, text, "lineRule"), "exact");
        let line = twips(&document, &styles, text, "line");
        let before = twips(&document, &styles, text, "before");
        margins(&document, text).unwrap().0 + before + line * 4 / 5
    };
    assert!(down("Small").abs_diff(down("Large")) <= 6, "{document}");
}

/// Text on exact lines stands lower in Word, so that a fill in a cell has
/// more below it, after a formula too (#2052).
#[test]
fn a_fill_in_a_cell_keeps_the_room_below_exact_lines() {
    let foot = |style: &str, text: &str| {
        let style = format!("{style}frame {{ background: #dde8f5; padding: 9pt; }}\n");
        let text = format!("#grid(column-tracks: (1fr,))[\n#cell[#frame[{text}]]\n]\n");
        let (document, styles) = compile(&style, &text);
        side(&document, &styles, "Last.", "bottom").unwrap()
    };
    let formula = "First.\n\n$ v = u + a t $\n\nLast.";
    // What Word leaves too much around the formula comes off it, as off
    // lines as high by their leading.
    let taken = |style: &str| foot(style, "Last.") - foot(style, formula);
    let exact = taken("doc { line-height: 2; }\n");
    assert!(exact.abs_diff(taken("doc { leading: 6.29pt; }\n")) <= 1);
}

/// Text on exact lines stands lower in Word than Folio sets it, and text
/// that holds a formula, whose lines are a multiple, higher: the space
/// between the two in a frame makes up for both (#2052).
#[test]
fn exact_lines_beside_growing_ones_in_a_frame() {
    let apart = |text: &str, first: &str, second: &str| {
        let style = "doc { line-height: 2; }\n\
                     frame { border: 1pt solid #000000; padding: 9pt; }\n\
                     paragraph { space-before: 12pt; space-after: 12pt; }\n";
        let (document, styles) = compile(style, &format!("#frame[{text}]\n"));
        twips(&document, &styles, first, "after").max(twips(&document, &styles, second, "before"))
    };
    let below = apart("Plain.\n\nWhere $x$ is.", "Plain.", "Where ");
    let above = apart("Where $x$ is.\n\nPlain.", "Where ", "Plain.");
    assert_eq!(apart("Plain.\n\nToo.", "Plain.", "Too."), 240);
    assert!(below > 260 && above < 220, "{below}, {above}");
    assert!((below + above).abs_diff(480) <= 2, "{below}, {above}");
}

/// Word sets the limits of a sum further out than Folio, and lines that
/// align closer together, which the foot of their fill makes up for (#1941);
/// the first of lines that do not align it sets higher still (#1973).
#[test]
fn a_fills_foot_makes_up_for_the_height_of_its_formula() {
    let foot = |formula: &str| {
        let (document, styles) = compile(
            "frame { background: #dde8f5; padding: 25pt; }\n",
            &format!("#grid(column-tracks: (1fr,))[\n#cell[#frame[First.\n\n{formula}]]\n]\n"),
        );
        side(&document, &styles, FORMULA, "bottom").unwrap()
    };
    let (sum, line) = (foot("$ v = sum_(k = 1)^n k $"), foot("$ v &= u + a t $"));
    let lines = foot("$ v &= u + a t \\\n s &= u t $");
    assert!(
        sum < line && line < 25 && lines > line,
        "{sum} {line} {lines}"
    );
    let apart = foot("$ v = u + a t \\\n s = u t $");
    assert!(apart > lines, "{apart} {lines}");
}

/// A border of the element's own stays one frame, which restyling its style
/// reaches whole (D-1740-1).
#[test]
fn a_border_in_a_cell_stays_one_frame_around_a_formula() {
    let (document, styles) = compile(
        "frame { background: #dde8f5; border: 1pt solid #112233; padding: 9pt; }\n",
        "#grid(column-tracks: (1fr,))[\n#cell[#frame[First.\n\n$ v = u + a t $]]\n]\n",
    );
    for name in ["top", "left", "bottom", "right"] {
        let of = |text| side(&document, &styles, text, name);
        assert!(of("First.").is_some(), "{name}");
        assert_eq!(of("First."), of(FORMULA), "{name}");
    }
}

/// Layout drops the spaces at the top and foot of a grid's cell inside a
/// card too, whose header and body are cells of Word's alone (#1941).
#[test]
fn a_card_at_a_cells_edge_holds_no_space_there() {
    let (document, styles) = compile(
        "paragraph { space-before: 6pt; space-after: 5pt; }\n\
         render card { header: field(title); body: slot(); }\ncard { padding: 8pt; }\n",
        "#grid(column-tracks: (1fr,))[\n\
         #cell[#card(title: \"A\")[Alone.]]\n\
         #cell[Above.\n\n#card(title: \"B\")[At the foot.]]\n\
         #cell[#card(title: \"C\")[At the top.]\n\nBelow.]\n\
         #cell[Over.\n\n#card(title: \"D\")[Between.]\n\nUnder.]\n\
         #cell[#card(title: \"E\")[Outer.\n\n#card(title: \"F\")[Inner.]]]\n]\n\n\
         #card(title: \"G\")[Outside.]\n",
    );
    let after = |text| twips(&document, &styles, text, "after");
    let kept = after("Outside.");
    assert!(kept >= 100, "{kept}");
    assert_eq!(after("At the top."), kept);
    assert_eq!(after("Between."), kept);
    for text in ["Alone.", "At the foot.", "Inner."] {
        assert_eq!(after(text), 0, "{text}");
    }
}

/// Text below a grid keeps its space where the grid's last cell holds only a
/// grid of empty cells, with no paragraph of its own (#1941).
#[test]
fn text_below_an_empty_grid_in_a_cell_keeps_its_space() {
    let of = |cell: &str| {
        let (document, styles) = compile(
            "paragraph { space-before: 12pt; }\n",
            &format!("#grid(column-tracks: (1fr,))[\n#cell[Over.]\n#cell[{cell}]\n]\n\nBelow.\n"),
        );
        twips(&document, &styles, "Below.", "before")
    };
    let plain = of("Text.");
    assert!(plain > 0);
    assert_eq!(
        of("#grid(column-tracks: (1fr, 1fr))[\n#cell[]\n#cell[]\n]"),
        plain
    );
}

/// The pieces of a fill meet whatever stands between or beside them.
#[test]
fn a_fills_pieces_stay_whole_and_apart_from_the_next() {
    let styles = "frame { background: #dde8f5; padding: 9pt; }\n\
                  card { background: #dde8f5; padding: 9pt 20pt; }\n";
    let cell = |more: &str, text: &str| {
        let text = format!("#grid(column-tracks: (1fr,))[\n#cell[{text}]\n]\n");
        (format!("{styles}{more}"), text)
    };
    let left_out = |styles: &str, text: &str| {
        let key = BuildKey {
            variant: Some(Name::new("notes").unwrap()),
            target: Target::Docx,
            version: None,
        };
        let world = world(styles, text);
        let reports = folio::export_report(&world, [key]).unwrap();
        (reports[0].items.iter())
            .filter(|item| {
                matches!(&item.item, ReportItem::Unsupported { property, .. }
                    if property == "border" || property == "background")
            })
            .count()
    };

    // Two boxes of a formula alone, which differ only by their sides.
    let (style, text) = cell("", "#frame[$ v = u $]\n\n#card(title: \"\")[$ v = w $]");
    let (document, parts) = compile(&style, &text);
    let ends: Vec<_> = ["u", "w"]
        .map(|name| {
            let at = document.find(&format!("preserve\">{name}<")).unwrap();
            let start = document[..at].rfind("<w:p>").unwrap();
            let id = value(&document[start..at], "pStyle", "val").unwrap();
            let at = parts.find(&format!("w:styleId=\"{id}\"")).unwrap();
            let style = &parts[at..at + parts[at..].find("</w:style>").unwrap()];
            value(style, "ind", "right").map(str::to_owned)
        })
        .into();
    assert_ne!(ends[0], ends[1], "{ends:?}");

    // More space than Word sets one side off text by takes both.
    let (style, text) = cell(
        "paragraph { space-after: 50pt; }\n",
        "#frame[First.\n\n$ v = u $]",
    );
    let (document, parts) = compile(&style, &text);
    assert_eq!(side(&document, &parts, FORMULA, "top"), Some(31));
    assert!(side(&document, &parts, "First.", "bottom").unwrap() > 0);
    assert_eq!(twips(&document, &parts, "First.", "after"), 0);
    assert_eq!(left_out(&style, &text), 0);

    // A formula in padding is shaded past it, which the report says.
    let (style, text) = cell(
        "card { background: none; padding: 0pt 0pt 0pt 20pt; }\n",
        "#frame[First.\n\n#card(title: \"\")[$ v = u $]]",
    );
    assert_eq!(left_out(&style, &text), 1);

    // A run-in heading below a formula leaves no space of its own.
    let (style, text) = cell(
        "heading { display: run-in; space-before: 20pt; }\n",
        "\n#frame[\nFirst.\n\n$ v = u $\n\n= Lead\n\nLast.\n]\n",
    );
    let (document, parts) = compile(&style, &text);
    for text in ["Lead", "Last."] {
        assert_eq!(twips(&document, &parts, text, "before"), 0, "{text}");
    }
}
