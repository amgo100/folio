//! Easy-to-edit Word files (`office = "editable"`, SPEC §11.5, D-2031-1):
//! Word's ordinary means in cases the corpus does not show. The corpus's
//! documents are checked by `folio-testkit`'s `office_editable.rs`.

use folio::{BuildKey, Name, ReportItem, Target, World};

use super::support;

/// The document and styles parts of a document of `text`.
fn compile(styles: &str, text: &str) -> (String, String) {
    let world = world(styles, text);
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(&world, Target::Docx, Some(&variant)).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let part = |name: &str| support::read_part(&bytes, name);
    (part("word/document.xml"), part("word/styles.xml"))
}

/// A project with one variant, `notes`, written as an easy-to-edit file.
fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [output]\noffice = \"editable\"\n\n[components]\nmulticol = {}\nexam = {}\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    let styles = format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}");
    world.set_source("styles/main.fsty", &styles).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The style `id` in the styles part.
fn style<'a>(styles: &'a str, id: &str) -> &'a str {
    let at = (styles.find(&format!("w:styleId=\"{id}\""))).unwrap_or_else(|| panic!("no {id}"));
    let rest = &styles[at..];
    &rest[..rest.find("</w:style>").unwrap()]
}

/// The paragraph that holds `text`, from its start to that text.
fn paragraph<'a>(document: &'a str, text: &str) -> &'a str {
    let at = document.find(text).unwrap_or_else(|| panic!("no {text}"));
    let start = document[..at].rfind("<w:p>").unwrap();
    &document[start..at]
}

const ANSWER: &str = "figure.answer { display: space; rule-lines: 3; rule-spacing: 10mm; }\n";
const EXPLAIN: &str = "Explain.\n\n#figure(class: \"answer\")[Because.]\n";

/// Ruled answer space in a box is a table of one cell around its lines.
#[test]
fn boxed_answer_lines_keep_their_box() {
    let (document, styles) = compile(
        &format!("{ANSWER}figure.answer {{ border: 1pt solid #112233; padding: 6pt; }}\n"),
        EXPLAIN,
    );
    let table = &document[document.find("<w:tbl>").expect(&document)..];
    let table = &table[..table.find("</w:tbl>").unwrap()];
    assert_eq!(table.matches("w:val=\"AnswerLine\"").count(), 3, "{table}");
    assert!(styles.contains("112233"), "{styles}");
}

/// Answer lines that are not drawn are open space, not lines.
#[test]
fn answer_lines_without_a_stroke_are_open_space() {
    let (document, _) = compile(
        &format!("{ANSWER}figure.blank {{ rule-stroke: none; }}\n"),
        "One.\n\n#figure(class: \"answer\")[A.]\n\nTwo.\n\n#figure(class: \"answer blank\")[B.]\n",
    );
    let (ruled, blank) = document.split_at(document.find("Two.").unwrap());
    assert_eq!(ruled.matches("w:val=\"AnswerLine\"").count(), 3, "{ruled}");
    assert!(!blank.contains("AnswerLine"), "{blank}");
    assert!(blank.contains("w:val=\"AnswerSpace\""), "{blank}");
}

/// A numbered formula that starts a list item keeps its number, and a
/// labelled one is what its references link to.
#[test]
fn a_formula_that_starts_an_item_keeps_its_label() {
    let text = "+ $ v^2 = u^2 + 2 a s $ <no-time>\n+ Text.\n\nSee @no-time.\n";
    let (document, _) = compile("math { numbering: \"(1)\"; }\n", text);
    assert!(document.contains("w:name=\"no_time\""), "{document}");
    assert!(document.contains("SEQ"), "{document}");
}

/// A style of the same frame as the one it is based on is indented by the
/// frame too, and one without the frame stands where it did.
#[test]
fn framed_styles_stand_at_their_indents() {
    let styles = "figure { border: 1pt solid #112233; padding: 5pt; }\n\
                  figure.bare { border: none; padding: 0pt; }\n";
    let text = "#figure[One.]\n\n#figure[Two.]\n\n#figure(class: \"bare\")[Bare.]\n";
    let (document, styles) = compile(styles, text);
    let of = |text: &str| {
        let paragraph = paragraph(&document, text);
        let at = paragraph.find("w:pStyle w:val=\"").expect(paragraph) + 16;
        &paragraph[at..at + paragraph[at..].find('"').unwrap()]
    };
    let framed = style(&styles, of("One."));
    assert!(framed.contains("w:left=\"120\""), "{framed}");
    let bare = of("Bare.");
    assert_ne!(bare, of("One."));
    assert!(style(&styles, bare).contains("w:left=\"0\""), "{styles}");
}

const WRAP: &str = "figure { placement: wrap; width: 4cm; }\n";

/// A page break before a block that a figure beside the text starts is the
/// text's: Word breaks no page in a text box.
#[test]
fn a_page_break_is_not_lost_in_a_text_box() {
    let (document, _) = compile(
        &format!("{WRAP}section.new {{ break-before: page; }}\n"),
        "= One\n\nText.\n\n#section(class: \"new\")[\n#figure[Beside.]\n\nAfter.\n]\n",
    );
    let boxed = &document[document.find("<w:txbxContent>").expect(&document)..];
    let boxed = &boxed[..boxed.find("</w:txbxContent>").unwrap()];
    assert!(!boxed.contains("pageBreakBefore"), "{boxed}");
    assert!(document.contains("<w:pageBreakBefore"), "{document}");
}

/// A figure beside the text that ends the document stays in its body, not
/// in the footer written after it.
#[test]
fn a_float_that_ends_the_document_stays_in_it() {
    let (document, _) = compile(
        &format!("{WRAP}page footer {{ content: page-number(); }}\n"),
        "Text.\n\n#figure[Beside.]\n",
    );
    assert!(document.contains("Beside."), "{document}");
}

/// Figures numbered beside their text by their template's grid.
const NUMBERED: &str = "figure { numbering: \"1\"; }\n\
                        render figure { body: stack(grid(counter(), slot(), columns: 1cm 1fr)); }\n\
                        figure > stack > grid { border-top: none; border-bottom: none; }\n\
                        figure > stack > grid > cell { padding: 0pt; }\n";

/// A template's grid that only sets a number beside the text is numbered
/// text, and a table where it has a look of its own.
#[test]
fn a_number_beside_the_text_is_a_list() {
    let text = "#figure[Explain.]\n\n#figure[Why?]\n";
    let (document, _) = compile(NUMBERED, text);
    assert!(!document.contains("<w:tbl>"), "{document}");
    let filled = format!("{NUMBERED}figure > stack > grid {{ background: #ddeeff; }}\n");
    let (document, _) = compile(&filled, text);
    assert!(document.contains("<w:tbl>"), "{document}");
}

/// What stands at the right edge of a numbered element ends there, not
/// short of it by the room of the number: Word counts a tab stop, and
/// Folio the place of a box, from the column's side.
#[test]
fn text_beside_a_number_ends_at_the_right_edge() {
    let sheet = format!(
        "page {{ page-size: A4; margin-inner: 25mm; margin-outer: 25mm; }}\n{NUMBERED}\
         figure {{ trailer: align-end(\"[2]\"); }}\nframed {{ border: 1pt solid; }}\n"
    );
    let text = "#element framed() { kind: block; body: blocks }\n\n#figure[Explain.]\n\n\
                #figure[\n  #framed[\n    - One.\n    - Two.\n  ]\n\n  Why?\n]\n";
    let (document, styles) = compile(&sheet, text);
    // The text is 160mm wide.
    let tab = "<w:tab w:val=\"right\" w:pos=\"9071\"/>";
    assert!(format!("{document}{styles}").contains(tab), "{styles}");
    // The box starts 1cm in, and ends where the text does.
    let table = &document[document.find("<w:tbl>").expect("a box is a table")..];
    let number = |open: &str| -> u32 {
        let from = table
            .find(open)
            .unwrap_or_else(|| panic!("no {open}: {table}"))
            + open.len();
        table[from..].split('"').next().unwrap().parse().unwrap()
    };
    let ends = number("<w:tblInd w:w=\"") + number("<w:gridCol w:w=\"");
    assert!(ends.abs_diff(9071) <= 2, "{ends}: {table}");
}

/// The rows of alike template tables are one table, but not over a section
/// break.
#[test]
fn a_section_break_ends_a_table() {
    let rows = "figure > stack > grid { border: 1pt solid; }\n";
    let text = "#figure[One.]\n\n#figure[Two.]\n\n#figure(class: \"new\")[Three.]\n";
    let (document, _) = compile(&format!("{NUMBERED}{rows}"), text);
    assert_eq!(document.matches("<w:tbl>").count(), 1, "{document}");
    let odd = "figure.new { break-before: odd-page; }\n";
    let (document, _) = compile(&format!("{NUMBERED}{rows}{odd}"), text);
    assert_eq!(document.matches("<w:tbl>").count(), 2, "{document}");
    let first = document.find("<w:sectPr").unwrap();
    assert!(document.find("Two.").unwrap() < first, "{document}");
    assert!(first < document.find("Three.").unwrap(), "{document}");
}

const PARAGRAPH: &str = "Resolve the forces along the slope and across it, set their sum along the \
                         slope equal to the mass times the acceleration, and check the units.\n\n";

/// A rounded box is a text box, but one that takes most of a page is not:
/// Word breaks no text box across pages.
#[test]
fn a_long_rounded_box_breaks_across_pages() {
    let styles = "figure { background: #ddeeff; border-radius: 6pt; padding: 5pt; }\n";
    let boxed = |n: usize| {
        let text = format!("#figure[\n{}]\n", PARAGRAPH.repeat(n));
        compile(styles, &text).0.contains("<w:txbxContent>")
    };
    assert!(boxed(2));
    assert!(!boxed(40));
}

/// A box of one cell stays whole where it is short, and Word may break a
/// long one, whose title is a row of its own, kept with the text.
#[test]
fn a_long_box_starts_below_the_text() {
    let styles = "figure { border: 1pt solid #112233; padding: 5pt; }\n\
                  render figure { header: \"Reasoning\"; body: slot(); }\n\
                  figure header { keep-with-next: true; }\n";
    let written = |n: usize| {
        let text = format!("#figure[\n{}]\n", PARAGRAPH.repeat(n));
        compile(styles, &text)
    };
    let (short, _) = written(2);
    assert!(short.contains("<w:cantSplit/>"));
    let (long, styles) = written(40);
    assert!(long.contains("<w:tbl>"));
    // Word keeps a row with the next where its paragraphs are kept so, and
    // the text's row breaks between its lines.
    let rows: Vec<_> = long.split("<w:tr>").skip(1).collect();
    assert_eq!(rows.len(), 2, "{long}");
    assert!(rows[0].contains("Reasoning") && rows[0].contains("<w:cantSplit/>"));
    assert!(!rows[1].contains("<w:cantSplit/>"));
    let kept = |text: &str| {
        let written = paragraph(&long, text);
        let id = &written[written.find("w:pStyle w:val=\"").expect(written) + 16..];
        written.contains("<w:keepNext/>")
            || style(&styles, &id[..id.find('"').unwrap()]).contains("<w:keepNext/>")
    };
    assert!(kept("Reasoning"));
    assert!(!kept("Resolve"));
}

/// A box broken across the columns of one page counts all of its slices.
#[test]
fn a_rounded_box_across_columns_is_not_a_text_box() {
    let styles = "figure { background: #ddeeff; border-radius: 6pt; padding: 5pt; }\n\
                  section.two { columns: 2; column-fill: auto; }\n";
    let text = format!(
        "#section(class: \"two\")[\n{}#figure[\n{}]\n]\n",
        PARAGRAPH.repeat(8),
        PARAGRAPH.repeat(17)
    );
    let document = compile(styles, &text).0;
    assert!(document.contains("Resolve"));
    assert!(!document.contains("<w:txbxContent>"));
}

/// A contents list that starts a page starts one in Word.
#[test]
fn a_contents_list_starts_its_page() {
    let styles = "outline { break-before: page; }\n";
    let document = compile(styles, "First.\n\n#outline(heading)\n\n= One\n\nText.\n").0;
    assert!(document.contains("<w:pageBreakBefore/>"), "{document}");
}

/// A long box whose title is a grid is one cell, for Word ends no row with a
/// table without an empty line below it.
#[test]
fn a_long_boxs_grid_title_stays_with_its_text() {
    let styles = "figure { border: 1pt solid #112233; padding: 5pt; }\n\
                  render figure {\n  header: grid(\"HeadA\", \"HeadB\", columns: 3cm 1fr);\n  \
                  body: slot();\n}\n";
    let text = format!("#figure[\n{}]\n", PARAGRAPH.repeat(40));
    let document = compile(styles, &text).0;
    let after = document.split("HeadB").nth(1).expect(&document);
    let after = &after[..after.find("Resolve").unwrap()];
    // The end of the title's row, not of the box's.
    assert_eq!(after.matches("</w:tr>").count(), 1, "{after}");
}

/// A list with an export name has a style of that name, not Word's own.
#[test]
fn a_lists_export_name_names_its_style() {
    let (document, styles) = compile(
        "list { export-name: \"Teacher note\"; }\n",
        "- Mind the units.\n\n+ Count.\n",
    );
    let named = |text: &str| {
        let own = paragraph(&document, text);
        let id = own.split("<w:pStyle w:val=\"").nth(1).expect(own);
        let id = id.split('"').next().unwrap();
        let name = style(&styles, id).split("<w:name w:val=\"").nth(1);
        name.unwrap().split('"').next().unwrap().to_owned()
    };
    assert_eq!(named("Mind the units."), "Teacher note");
    assert_eq!(named("Count."), "List Number");
}

/// One of Word's own names on a list is Word's own style, and `Normal` none
/// of its own.
#[test]
fn a_lists_export_name_may_be_one_of_words_styles() {
    let of = |name: &str| {
        compile(
            &format!("list {{ export-name: \"{name}\"; }}\n"),
            "Plain.\n\n- Mind the units.\n",
        )
    };
    let (document, styles) = of("Normal");
    let own = paragraph(&document, "Mind the units.");
    assert!(own.contains("w:val=\"ListBullet\""), "{own}");
    assert!(!style(&styles, "Normal").contains("<w:numPr>"), "{styles}");
    let (document, styles) = of("Heading 2");
    let own = paragraph(&document, "Mind the units.");
    assert!(own.contains("w:val=\"Heading2\""), "{own}");
    assert!(!styles.contains("Heading22"), "{styles}");
}

/// Text over the lines of its space stands without them, and the export
/// report says so.
#[test]
fn text_over_answer_lines_leaves_them_out_and_says_so() {
    let reported = |styles: &str| {
        let key = BuildKey {
            variant: Some(Name::new("notes").unwrap()),
            version: None,
            target: Target::Docx,
        };
        let reports = folio::export_report(&world(styles, EXPLAIN), [key]).unwrap();
        let found = reports[0].items.iter().filter_map(|item| match &item.item {
            ReportItem::Unsupported { property, .. } => Some(property.clone()),
            _ => None,
        });
        found.collect::<Vec<_>>()
    };
    let over = ANSWER.replace("space;", "overlay;");
    let (document, _) = compile(&over, EXPLAIN);
    assert!(document.contains("Because."), "{document}");
    assert!(reported(&over).iter().any(|p| p == "rule-lines"));
    assert!(!reported(ANSWER).iter().any(|p| p == "rule-lines"));
    let grid = "figure.answer { display: overlay; background-grid: 5mm; }\n";
    assert!(reported(grid).iter().any(|p| p == "background-grid"));
}

/// A layout grid is a table only where its cells stand side by side
/// (D-2201-1): one of a single column is ordinary text, a cell's own frame
/// that of its paragraphs.
#[test]
fn a_layout_grid_of_one_column_is_text() {
    let styles = "grid.card > cell { background: #ddeeff; padding: 6pt; }\n";
    let cells = "#cell[First.]\n#cell[Second.]\n]\n";
    let (document, _) = compile(styles, &format!("#grid[\n{cells}"));
    assert!(!document.contains("<w:tbl>"), "{document}");
    assert!(!paragraph(&document, "Second.").contains("w:ind"));
    let (document, sheet) = compile(styles, &format!("#grid(class: \"card\")[\n{cells}"));
    assert!(!document.contains("<w:tbl>"), "{document}");
    assert!(format!("{document}{sheet}").contains("DDEEFF"), "{sheet}");
    let (document, _) = compile(styles, &format!("#grid(column-tracks: 2)[\n{cells}"));
    assert_eq!(document.matches("<w:tbl>").count(), 1, "{document}");
    let (document, _) = compile(styles, "#grid[\n| First. |\n| Second. |\n]\n");
    assert_eq!(document.matches("<w:tbl>").count(), 1, "{document}");
}

/// Every paragraph of a document's text, with whether Word keeps it with
/// the next.
fn keeps(document: &str, styles: &str) -> Vec<(String, bool)> {
    (document.split("<w:p>").skip(1))
        .map(|p| {
            let p = &p[..p.find("</w:p>").unwrap_or(p.len())];
            let id = p.split("w:pStyle w:val=\"").nth(1).unwrap_or("Normal\"");
            let id = id[..id.find('"').unwrap()].to_owned();
            let own = p.contains("<w:keepNext/>");
            let off = p.contains("<w:keepNext w:val=\"0\"/>");
            let kept = own || !off && style(styles, &id).contains("<w:keepNext/>");
            (id, kept)
        })
        .collect()
}

/// Whether each paragraph of the style `id` is kept with the next.
fn kept(text: &str, id: &str) -> Vec<bool> {
    kept_in("", text, id)
}

/// The same with a stylesheet.
fn kept_in(styles: &str, text: &str, id: &str) -> Vec<bool> {
    let (document, styles) = compile(styles, text);
    (keeps(&document, &styles).into_iter())
        .filter_map(|(style, kept)| (style == id).then_some(kept))
        .collect()
}

/// A question's total stands with what is above it: the last two of its
/// answer lines, or its last text.
#[test]
fn a_total_stays_with_the_lines_above_it() {
    let lines = "#question[\nStem.\n\n#part(marks: 2)[\nFind.\n\n#answer(lines: 4)[A.]\n]\n]\n";
    assert_eq!(kept(lines, "AnswerLine"), [true; 4]);
    let text = "#question(marks: 2)[\nStem.\n\nMore.\n]\n";
    assert_eq!(kept(text, "QuestionText"), [true]);
    assert_eq!(kept(text, "QuestionTotal"), [false]);
}

/// The answer lines of a part stay on one page, as Word draws the rule
/// below a line on the next page where that starts after it; a space too
/// long for that keeps two lines at its start and at its end.
#[test]
fn answer_space_stays_on_one_page() {
    let part = |lines: usize| {
        let answer = format!("#part(marks: 2)[\nFind.\n\n#answer(lines: {lines})[A.]\n]\n");
        let kept = kept(
            &format!("#question[\nStem.\n\n{answer}\n{answer}]\n"),
            "AnswerLine",
        );
        assert_eq!(kept.len(), 2 * lines);
        kept[..lines].to_vec()
    };
    assert_eq!(part(1), [false]);
    assert_eq!(part(3), [true, true, false]);
    let long = part(30);
    let ends: Vec<usize> = (0..30).filter(|n| long[*n]).collect();
    assert_eq!(ends, [0, 28]);
    let text = "#question[\nStem.\n\n#part(marks: 2)[\nFind.\n\n#answer(lines: 5)[A.]\n]\n]\n";
    let breaks = kept_in("answer { rule-breakable: true; }\n", text, "AnswerLine");
    // The last line stands with the total.
    assert_eq!(breaks, [true, false, false, true, true]);
}

/// A table in a question's text, and the caption of a figure there, are kept
/// with the question's first part (`keep-with-next`): all rows of a short
/// table, and the last row of a long one.
#[test]
fn what_a_question_holds_stays_with_its_first_part() {
    let part = "#part(marks: 2)[\nFind.\n]\n";
    let table = |rows: usize| {
        let rows = "| Force | 5 N |\n".repeat(rows);
        kept(
            &format!(
                "#question[\nStem.\n\n#grid(column-tracks: (auto, auto), header-rows: 1)[\n| Quantity | Value |\n{rows}]\n\n{part}]\n"
            ),
            "TableText",
        )
    };
    assert_eq!(table(2), [true; 4]);
    let long = table(60);
    assert!(long[118..].iter().all(|kept| *kept));
    assert!(!long[..118].contains(&true));
    let figure = "#figure(caption: [A force.])[A drawing.]\n";
    let caption = |after: &str| {
        kept(
            &format!("#question[\nStem.\n\n{figure}\n{after}]\n"),
            "Caption",
        )
    };
    assert_eq!(caption(part), [true]);
    // Without a part it is the text's end.
    assert_eq!(kept(figure, "Caption"), [false]);
}

/// What ends in something else than a paragraph of text is kept by that: a
/// formula, tables below each other, a box and a term without a description.
#[test]
fn the_end_of_what_is_kept_is_what_word_keeps() {
    let part = "#part(marks: 2)[\nFind.\n]\n";
    let question = |text: &str| format!("#question[\nStem.\n\n{text}\n{part}]\n");
    let formula = question("- An item:\n\n  $ F = m a $\n");
    assert_eq!(kept(&formula, "Equation"), [true]);
    let grid = "#grid(column-tracks: (auto, auto))[\n| Force | 5 N |\n]\n\n";
    let (document, styles) = compile("", &question(&grid.repeat(2)));
    let all = keeps(&document, &styles);
    let end = all.iter().position(|(id, _)| id == "Part").unwrap();
    assert!(all[..end].iter().all(|(_, kept)| *kept), "{all:?}");
    let boxed = "#figure[\n- One.\n- Two.\n]\n";
    let border = "figure { border: 1pt solid #112233; padding: 5pt; }\n";
    assert_eq!(kept_in(border, &question(boxed), "ListBullet"), [true; 2]);
    let (document, styles) = compile("", &question("/ Force: a push\n/ Mass:\n"));
    let all = keeps(&document, &styles);
    let end = all.iter().position(|(id, _)| id == "Part").unwrap();
    assert!(all[end - 1].1, "{all:?}");
}

/// A box that Word may break is not kept with a total below it, which would
/// move all of it to the next page.
#[test]
fn a_long_box_above_a_total_still_breaks() {
    let styles = "figure { border: 1pt solid #112233; padding: 5pt; }\n";
    let bullets = |n: usize| {
        let text = format!(
            "#question(marks: 2)[\nStem.\n\n#figure[\n{}]\n]\n",
            "- One.\n".repeat(n)
        );
        kept_in(styles, &text, "ListBullet")
    };
    assert!(!bullets(35).contains(&true));
    assert_eq!(bullets(2), [true; 2]);
}

/// Notes and floats, which Word sets beside the text, do not come between
/// what is kept and what follows it, and a block that writes nothing keeps
/// nothing.
#[test]
fn what_stands_beside_the_text_is_not_its_end() {
    let grid = |cell: &str| format!("#grid(column-tracks: (auto, auto))[\n| Force | {cell} |\n]\n");
    let question = |text: &str| format!("#question(marks: 2)[\nStem.\n\n{text}]\n");
    let noted = question(&grid("5 N#footnote[A note.]"));
    assert_eq!(kept(&noted, "TableText"), [true; 2]);
    assert_eq!(
        kept(&question("More.#footnote[A note.]\n"), "QuestionText"),
        [true]
    );

    let wrap = "figure { placement: wrap; width: 4cm; }\n";
    let text = "#question[\nStem.\n\n#part(marks: 2)[\nFind.\n\n#answer(lines: 3)[A.]\n\n\
                #figure(caption: [Cap.])[Drawing.]\n]\n]\n";
    assert_eq!(kept_in(wrap, text, "AnswerLine"), [true; 3]);
    let holds_grid = text.replace("Drawing.", &format!("\n{}", grid("5 N")));
    assert_eq!(kept_in(wrap, &holds_grid, "AnswerLine"), [true; 3]);

    let border = "figure { border: 1pt solid #112233; padding: 5pt; }\n";
    let nested = question(&format!("#figure[\n{}]\n", grid("5 N")));
    assert_eq!(kept_in(border, &nested, "TableText"), [true; 2]);

    let nothing = "Above.\n\n#grid[]\n\nBelow.\n";
    let (document, styles) = compile("grid { keep-with-next: true; }\n", nothing);
    assert!(keeps(&document, &styles).iter().all(|(_, kept)| !kept));
}
