//! The exam component in Word (SPEC §13.1, §11.2): the acceptance exam
//! and its mark scheme as DOCX keep their numbering, totals and answer
//! space; the component maps its elements to Word itself, so no fallback
//! is reported; mark codes and notes for the marker are styled; the mark
//! scheme's table is a Word table; and the page furniture Word cannot
//! print is in the export report.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use folio::loader::Loader;
use folio::{BuildKey, Name, ReportItem, Target, World};

/// A corpus project, read as `folio build` reads it.
fn project(name: &str) -> World {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

/// A DOCX build's parts by name, and its diagnostics' codes and messages.
struct Built {
    parts: Vec<(String, String)>,
    diagnostics: Vec<(Option<String>, String)>,
}

impl Built {
    fn part(&self, name: &str) -> &str {
        &self
            .parts
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("no part {name}"))
            .1
    }

    fn document(&self) -> &str {
        self.part("word/document.xml")
    }

    /// The text of the document's runs, joined.
    fn text(&self) -> String {
        let document = self.document();
        let mut out = String::new();
        for (at, _) in document.match_indices("<w:t") {
            let rest = &document[at..];
            // `<w:t>` and `<w:t xml:space=..>`, not `<w:tab/>` or `<w:tbl>`.
            if !matches!(rest.as_bytes().get(4), Some(b'>' | b' ')) {
                continue;
            }
            let Some(open) = rest.find('>') else { continue };
            let end = rest.find("</w:t>").unwrap_or(open + 1);
            out.push_str(&rest[open + 1..end]);
        }
        out
    }
}

fn build(world: &World, variant: &str) -> Built {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let diagnostics = compiled
        .diagnostics
        .iter()
        .map(|d| (d.code.as_deref().map(str::to_owned), d.message.to_string()))
        .collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let parts = (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect();
    Built { parts, diagnostics }
}

/// The paragraphs of a document, each its XML.
fn paragraphs(document: &str) -> Vec<&str> {
    document
        .match_indices("<w:p>")
        .map(|(at, _)| {
            let end = document[at..]
                .find("</w:p>")
                .map_or(document.len(), |e| e + at);
            &document[at..end]
        })
        .collect()
}

/// The value of the first `<w:name w:val="..">` in `xml`.
fn value(xml: &str, name: &str) -> Option<String> {
    let key = format!("<w:{name} w:val=\"");
    let at = xml.find(&key)? + key.len();
    let end = xml[at..].find('"')? + at;
    Some(xml[at..end].to_owned())
}

/// The list level (`w:ilvl`) and list (`w:numId`) of a paragraph, if it
/// is an item of a list: its own numbering, or its style's, or that of a
/// style its style is based on (a numbered paragraph style).
fn item(paragraph: &str, styles: &str) -> Option<(u32, u32)> {
    let numbering = |xml: &str| -> Option<(u32, u32)> {
        let at = xml.find("<w:numPr>")?;
        let numbered = &xml[at..at + xml[at..].find("</w:numPr>")?];
        Some((
            value(numbered, "ilvl").map_or(Some(0), |v| v.parse().ok())?,
            value(numbered, "numId")?.parse().ok()?,
        ))
    };
    let ppr = paragraph.find("<w:pPr>").map_or("", |at| {
        &paragraph[at..at + paragraph[at..].find("</w:pPr>").unwrap_or(0)]
    });
    if let Some(found) = numbering(ppr) {
        return Some(found);
    }
    let mut id = value(ppr, "pStyle")?;
    for _ in 0..8 {
        let at = styles.find(&format!("w:styleId=\"{id}\""))?;
        let style = &styles[at..at + styles[at..].find("</w:style>")?];
        if let Some(found) = numbering(style) {
            return Some(found);
        }
        id = value(style, "basedOn")?;
    }
    None
}

/// The text of a paragraph's runs.
fn text_of(paragraph: &str) -> String {
    Built {
        parts: vec![("word/document.xml".into(), paragraph.into())],
        diagnostics: Vec::new(),
    }
    .text()
}

#[test]
fn the_exam_maps_its_elements_to_word_itself() {
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let built = build(&world, variant);
        let fallbacks: Vec<_> = built
            .diagnostics
            .iter()
            .filter(|(code, message)| {
                matches!(
                    code.as_deref(),
                    Some("mapping-fallback" | "mapping-placeholder")
                ) && message.contains("exam.")
            })
            .collect();
        assert_eq!(
            fallbacks,
            Vec::<&(Option<String>, String)>::new(),
            "{variant}"
        );
    }
}

#[test]
fn questions_and_parts_are_items_of_one_multi_level_list() {
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let built = build(&world, variant);
        let numbering = built.part("word/numbering.xml");
        // Word numbers them as Folio does: 1, (a), (i).
        let list = &numbering[numbering.find("<w:name w:val=\"Questions\"/>").unwrap()..];
        for (level, format, text) in [
            (0, "decimal", "%1"),
            (1, "lowerLetter", "(%2)"),
            (2, "lowerRoman", "(%3)"),
        ] {
            let at = list
                .find(&format!("<w:lvl w:ilvl=\"{level}\">"))
                .unwrap_or_else(|| panic!("no level {level}"));
            let lvl = &list[at..at + list[at..].find("</w:lvl>").unwrap()];
            assert!(
                lvl.contains(&format!("<w:numFmt w:val=\"{format}\"/>")),
                "{lvl}"
            );
            assert!(
                lvl.contains(&format!("<w:lvlText w:val=\"{text}\"/>")),
                "{lvl}"
            );
        }
        let document = built.document();
        let styles = built.part("word/styles.xml");
        let paragraphs = paragraphs(document);
        // A part is a numbered paragraph of its own, its text after its
        // label, and its marks at the right margin (D-609-1).
        let part = paragraphs
            .iter()
            .find(|p| text_of(p).starts_with("Calculate her speed at the end"))
            .expect("the first part");
        let (level, list) = item(part, styles).expect("a part is an item of a list");
        assert_eq!(level, 1, "{part}");
        assert!(text_of(part).ends_with("[2]"), "{part}");
        assert!(part.contains("<w:tab/>"), "{part}");
        assert!(part.contains("<w:pStyle w:val=\"Part"), "{part}");
        // A part of a part a level deeper, in the same list as the
        // questions.
        let inner = paragraphs
            .iter()
            .find(|p| text_of(p).starts_with("Explain why the law is written"))
            .expect("a part of a part");
        assert_eq!(item(inner, styles), Some((2, list)), "{inner}");
        let questions = paragraphs
            .iter()
            .filter(|p| item(p, styles).is_some_and(|(level, l)| level == 0 && l == list))
            .count();
        // Seven questions, each list instance starting where Folio's
        // count does.
        assert_eq!(questions, 7, "{variant}");
        // And their parts.
        let items = paragraphs
            .iter()
            .filter(|p| item(p, styles).is_some_and(|(level, _)| level >= 1))
            .count();
        assert!(items >= 20, "{variant}: {items} parts");
    }
}

#[test]
fn the_paper_and_each_question_keep_their_totals() {
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let text = build(&world, variant).text();
        assert!(
            text.contains("Total for this paper: 50 marks."),
            "{variant}"
        );
        for (n, marks) in [(1, 6), (2, 8), (3, 7), (4, 7), (5, 8), (6, 6), (7, 8)] {
            let total = format!("(Total for Question {n}: {marks} marks)");
            assert!(text.contains(&total), "{variant}: {total}");
        }
    }
}

#[test]
fn the_paper_keeps_its_answer_space_and_the_mark_scheme_its_answers() {
    let world = project("acceptance");
    let exam = build(&world, "exam");
    let ruled = paragraphs(exam.document())
        .into_iter()
        .filter(|p| p.contains("<w:between ") && p.contains("w:lineRule=\"exact\""))
        .count();
    // `#answer(lines: n)` gives n ruled lines: 3 + 3 + 2 + 2 for the
    // first question alone.
    assert!(ruled >= 10, "{ruled} ruled lines");
    assert!(!exam.text().contains("M1"));
    assert!(!exam.text().contains("Accept 9"));

    let markscheme = build(&world, "markscheme");
    let document = markscheme.document();
    assert!(!document.contains("<w:between "));
    let styles = markscheme.part("word/styles.xml");
    // Answers are framed in their style; mark codes are runs in a
    // character style of their own; notes for the marker a paragraph
    // style of theirs.
    let style = |id: &str| {
        let at = styles
            .find(&format!("w:styleId=\"{id}\""))
            .unwrap_or_else(|| panic!("no style {id}"));
        &styles[at..at + styles[at..].find("</w:style>").unwrap()]
    };
    assert!(style("Answer").contains("<w:name w:val=\"Answer\"/>"));
    assert!(styles.contains("<w:pBdr>"));
    let mark_code = styles
        .match_indices("<w:style ")
        .map(|(at, _)| &styles[at..at + styles[at..].find('>').unwrap()])
        .find(|tag| tag.contains("w:styleId=\"MarkCode\""))
        .expect("a style for mark codes");
    assert!(mark_code.contains("w:type=\"character\""), "{mark_code}");
    assert!(document.contains("<w:rStyle w:val=\"MarkCode\"/>"));
    assert!(style("MarkerNote").contains("<w:i/>"));
    assert!(markscheme.text().contains("M1"));
    // An answer's footnote is a Word footnote of the mark scheme's only.
    let notes = |built: &Built| {
        built
            .parts
            .iter()
            .any(|(n, xml)| n == "word/footnotes.xml" && xml.contains(">Accept <"))
    };
    assert!(notes(&markscheme));
    assert!(!notes(&exam));
}

#[test]
fn the_mark_scheme_table_is_a_word_table() {
    let world = project("paper");
    let built = build(&world, "table");
    let document = built.document();
    let tables: Vec<&str> = document
        .match_indices("<w:tbl>")
        .map(|(at, _)| &document[at..at + document[at..].find("</w:tbl>").unwrap()])
        .collect();
    // A row of the table for each question and part that holds answers,
    // its mark codes in a cell and its marks in the last.
    let codes = tables
        .iter()
        .filter(|t| t.contains(">M1<") && t.contains("<w:tc>"))
        .count();
    assert!(codes >= 2, "{} tables", tables.len());
    assert!(
        tables.iter().any(|t| t.matches("<w:gridCol ").count() == 4),
        "a table of four columns"
    );
}

#[test]
fn furniture_word_cannot_print_is_in_the_export_report() {
    let world = project("acceptance");
    let key = BuildKey {
        variant: Some(Name::new("exam").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    let left_out: Vec<&str> = reports[0]
        .items
        .iter()
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported { property, .. } => Some(property.as_str()),
            _ => None,
        })
        .collect();
    for function in ["turn-over", "continuation-note"] {
        assert!(left_out.contains(&function), "{left_out:?}");
    }
}

/// Whether a run's content puts a text of only whitespace directly before
/// a tab: Word's own Save As loses the text after the tab of such a run
/// (#1059).
fn space_before_tab(document: &str) -> Option<&str> {
    document
        .split("<w:r>")
        .skip(1)
        .map(|run| &run[..run.find("</w:r>").unwrap_or(run.len())])
        .find(|run| {
            run.match_indices("<w:tab/>").any(|(at, _)| {
                let before = &run[..at];
                let Some(close) = before.strip_suffix("</w:t>") else {
                    return false;
                };
                let open = close.rfind('>').map_or(0, |o| o + 1);
                close[open..].chars().all(char::is_whitespace)
            })
        })
}

#[test]
fn no_run_holds_a_space_only_text_before_a_tab() {
    // The shape Word's Save As corrupts, as Folio wrote it before.
    let corrupt = "<w:r><w:t xml:space=\"preserve\">\u{2003}</w:t><w:tab/><w:t>[2]</w:t></w:r>";
    assert!(space_before_tab(corrupt).is_some());
    assert_eq!(
        space_before_tab("<w:r><w:t>a</w:t><w:tab/><w:t>[2]</w:t></w:r>"),
        None
    );
    for (name, variants) in [
        ("acceptance", &["exam", "markscheme"][..]),
        ("gaps", &["exam", "markscheme"][..]),
        ("paper", &["exam"][..]),
    ] {
        let world = project(name);
        for variant in variants {
            let built = build(&world, variant);
            let document = built.document();
            assert_eq!(space_before_tab(document), None, "{name} {variant}");
            // The trailer still follows its tab, flush right (D-609-1).
            assert!(document.contains("<w:tab/>"), "{name} {variant}");
            for paragraph in paragraphs(document)
                .iter()
                .filter(|p| p.contains("<w:tab/>"))
            {
                assert!(!text_of(paragraph).contains('\u{2003}'), "{paragraph}");
            }
        }
    }
}

/// The start tag and body of a style of `styles.xml`.
fn style_of<'a>(styles: &'a str, id: &str) -> &'a str {
    let at = styles
        .find(&format!("w:styleId=\"{id}\""))
        .unwrap_or_else(|| panic!("no style {id}"));
    &styles[at..at + styles[at..].find("</w:style>").unwrap()]
}

#[test]
fn word_keeps_folio_s_lines_mark_codes_tables_and_lists() {
    // The M5 check in Word (#1063).
    let world = project("acceptance");
    let built = build(&world, "markscheme");
    let settings = built.part("word/settings.xml");
    let styles = built.part("word/styles.xml");
    // A justified line that ends in a line break is not spread.
    assert!(
        settings.contains("<w:compat><w:doNotExpandShiftReturn/><w:compatSetting "),
        "{settings}"
    );
    // A mark code is regular, as in the PDF (D-103-2 makes slides' bold).
    let mark_code = style_of(styles, "MarkCode");
    assert!(!mark_code.contains("<w:b/>"), "{mark_code}");
    // Word's Insert Table gives Folio's default table style.
    assert!(
        settings.contains("<w:defaultTableStyle w:val=\"FolioTable\"/>"),
        "{settings}"
    );
    let table = style_of(styles, "FolioTable");
    let tag = &styles[..styles.find(table).unwrap() + table.find('>').unwrap()];
    assert!(tag[tag.rfind("<w:style ").unwrap()..].contains("w:default=\"1\""));
    let at = |name: &str| settings.find(name).unwrap_or_else(|| panic!("no {name}"));
    assert!(at("<w:defaultTabStop ") < at("<w:defaultTableStyle "));
    assert!(at("<w:defaultTableStyle ") < at("<w:characterSpacingControl "));
    // Enter in a numbered part or question gives the next one; a heading
    // is followed by plain text.
    for id in ["Part", "Question2"] {
        let style = style_of(styles, id);
        assert!(
            style.contains(&format!("<w:next w:val=\"{id}\"/>")),
            "{style}"
        );
    }
    assert!(style_of(styles, "MarkerNote").contains("<w:next w:val=\"Normal\"/>"));
}

#[test]
fn enter_in_a_list_item_continues_the_list_but_not_after_a_heading() {
    let world = project("variants");
    let built = build(&world, "exam");
    let styles = built.part("word/styles.xml");
    let document = built.document();
    // Each style of an enumerated item is its own next style.
    let mut numbered = 0;
    for paragraph in paragraphs(document) {
        if item(paragraph, styles).is_none() {
            continue;
        }
        let Some(id) = value(paragraph, "pStyle") else {
            continue;
        };
        if id.starts_with("Heading") {
            continue;
        }
        numbered += 1;
        let style = style_of(styles, &id);
        assert!(
            style.contains(&format!("<w:next w:val=\"{id}\"/>")),
            "{style}"
        );
    }
    assert!(numbered > 0, "{document}");
    for (at, _) in styles.match_indices("w:styleId=\"Heading") {
        let style = &styles[at..at + styles[at..].find("</w:style>").unwrap()];
        assert!(style.contains("<w:next w:val=\"Normal\"/>"), "{style}");
    }
}

#[test]
fn a_baseline_grid_is_word_s_document_grid_without_its_snapping() {
    // Exact lines and padding carry the grid (SPEC §7.3): a grid type
    // would round the lines of auto spacing up to it, as Folio does not.
    let world = project("grid");
    let built = build(&world, "notes");
    let document = built.document();
    assert!(
        document.contains("<w:docGrid w:linePitch=\"280\"/>"),
        "{document}"
    );
    assert!(!document.contains("w:type=\"lines"), "{document}");
}

#[test]
fn word_hyphenates_what_folio_hyphenates() {
    // `hyphenate: true` on the document: Word's automatic hyphenation is
    // on, and only cells whose words Folio sets whole turn it off
    // (D-1894-1).
    let tables = build(&project("tables"), "results");
    let settings = tables.part("word/settings.xml");
    assert!(
        settings.contains("<w:defaultTabStop w:val=\"720\"/><w:autoHyphenation/>"),
        "{settings}"
    );
    let styles = tables.part("word/styles.xml");
    // Most paragraphs are such cells, so `Normal` is theirs, and the styles
    // of the text around them turn it on again.
    assert!(style_of(styles, "Normal").contains("<w:suppressAutoHyphens/>"));
    assert!(
        styles.contains("<w:suppressAutoHyphens w:val=\"0\"/>"),
        "{styles}"
    );
    // `auto` hyphenates where `justify` is on, as layout does, whatever
    // the alignment: the acceptance paper's text and title.
    let acceptance = build(&project("acceptance"), "exam");
    assert!(
        acceptance
            .part("word/settings.xml")
            .contains("<w:autoHyphenation/>")
    );
    let styles = acceptance.part("word/styles.xml");
    assert!(!style_of(styles, "Normal").contains("w:suppressAutoHyphens"));
    assert!(!style_of(styles, "Title").contains("w:suppressAutoHyphens"));
    // Text with `hyphenate: false` does not: the grid project's cells.
    let grid = build(&project("grid"), "notes");
    assert!(
        grid.part("word/settings.xml")
            .contains("<w:autoHyphenation/>")
    );
    assert!(
        grid.part("word/styles.xml")
            .contains("<w:suppressAutoHyphens/>")
    );
}

/// A part's number is in Folio's line for Word, which hangs it, so that
/// line may end inside a word that the PDF keeps whole: "resul-tant" in
/// question 1 (c) (#1894).
#[test]
fn a_part_whose_number_word_hangs_does_not_hyphenate() {
    let built = build(&project("acceptance"), "exam");
    let paragraphs = paragraphs(built.document());
    let part = (paragraphs.iter())
        .find(|p| text_of(p).contains("relates the resultant force"))
        .expect("the part's text");
    assert_eq!(value(part, "pStyle").as_deref(), Some("Part"), "{part}");
    let styles = built.part("word/styles.xml");
    assert!(!style_of(styles, "Part").contains("suppressAutoHyphens"));
    assert!(style_of(styles, "Question").contains("<w:suppressAutoHyphens/>"));
}

/// Each part's text keeps with its answer space in Word: the paragraph
/// before the first ruled line of every answer keeps with the next, so a
/// page break never falls between a part and its lines (#1072).
#[test]
fn each_part_s_text_keeps_with_its_answer_space() {
    let world = project("acceptance");
    let exam = build(&world, "exam");
    let all = paragraphs(exam.document());
    let ruled = |p: &str| p.contains("<w:between ") && p.contains("w:lineRule=\"exact\"");
    let mut answers = 0;
    for (at, paragraph) in all.iter().enumerate() {
        if !ruled(paragraph) || at == 0 || ruled(all[at - 1]) {
            continue;
        }
        answers += 1;
        let before = all[at - 1];
        assert!(before.contains("<w:keepNext/>"), "{before}");
    }
    // Every part of the paper with answer lines: many, across pages.
    assert!(answers >= 20, "{answers} answers");
    // Q1a keeps, though its footnote's paragraphs follow it in the
    // drafts.
    let part = all
        .iter()
        .find(|p| p.contains("Calculate her speed at the end of the acceleration."))
        .unwrap();
    assert!(part.contains("<w:keepNext/>"), "{part}");
}

#[test]
fn a_mark_scheme_part_keeps_with_its_answer() {
    // #1102: Word sets a part's text on the page of its framed answer, as
    // Folio's pages do; the answer does not keep with the next part.
    let world = project("acceptance");
    let styles = build(&world, "markscheme")
        .part("word/styles.xml")
        .to_owned();
    let style = |id: &str| {
        let at = styles
            .find(&format!("w:styleId=\"{id}\""))
            .unwrap_or_else(|| panic!("no style {id}"));
        styles[at..at + styles[at..].find("</w:style>").unwrap()].to_owned()
    };
    assert!(style("Part").contains("<w:keepNext/>"), "{}", style("Part"));
    assert!(style("Answer").contains("<w:keepNext w:val=\"0\"/>"));
    // The paper keeps its parts with their answer lines by #1072's keep,
    // not by the style.
    let exam = build(&world, "exam").part("word/styles.xml").to_owned();
    let at = exam.find("w:styleId=\"Part\"").unwrap();
    let part = &exam[at..at + exam[at..].find("</w:style>").unwrap()];
    assert!(!part.contains("<w:keepNext/>"), "{part}");
}

#[test]
fn a_mark_scheme_answer_s_frame_has_four_sides_in_its_cell() {
    // #1884: Word draws a frame's sides 1.5pt (30 twentieths) further out
    // than they say, and the question's cell cuts off what passes its edge.
    // The style's right indent has room for that beside the border.
    let world = project("acceptance");
    let built = build(&world, "markscheme");
    let answer = style_of(built.part("word/styles.xml"), "Answer");
    let number = |xml: &str, attr: &str| -> i32 {
        let key = format!("w:{attr}=\"");
        let at = xml.find(&key).unwrap_or_else(|| panic!("{attr}: {xml}")) + key.len();
        xml[at..at + xml[at..].find('"').unwrap()].parse().unwrap()
    };
    let indents = &answer[answer.find("<w:ind ").unwrap()..];
    for side in ["top", "left", "bottom", "right"] {
        let at = answer.find(&format!("<w:{side} w:val=\"single\""));
        let border = &answer[at.unwrap_or_else(|| panic!("no {side}: {answer}"))..];
        if matches!(side, "left" | "right") {
            // A width is in eighths of a point.
            let drawn = number(border, "space") * 20 + number(border, "sz") * 5 / 2 + 30;
            let indent = number(indents, side);
            assert!(drawn <= indent, "{side}: {drawn} past {indent}: {answer}");
        }
    }
    // An answer's own indent is from the left alone, so the style's right
    // one holds.
    let answers: Vec<&str> = (paragraphs(built.document()).into_iter())
        .filter(|p| value(p, "pStyle").is_some_and(|s| s.starts_with("Answer")))
        .collect();
    assert!(answers.len() > 20, "{}", answers.len());
    for answer in answers {
        assert!(!answer.contains("w:right="), "{answer}");
        assert!(!answer.contains("<w:pBdr>"), "{answer}");
    }
}

#[test]
fn a_question_s_stem_keeps_with_its_first_part() {
    // #1111: Word does not end a page on a question's stem and start the
    // next with its part (a), in the paper or the mark scheme.
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let built = build(&world, variant);
        let styles = built.part("word/styles.xml");
        let stem = paragraphs(built.document())
            .into_iter()
            .find(|p| text_of(p).starts_with("A ball is kicked"))
            .unwrap_or_else(|| panic!("no stem in {variant}"));
        let id = value(stem, "pStyle").unwrap();
        let style = style_of(styles, &id);
        assert!(
            style.contains("<w:keepNext/>") || stem.contains("<w:keepNext/>"),
            "{variant}: {style}"
        );
    }
}

#[test]
fn a_heading_keeps_with_the_equations_below_it() {
    // #1895: "Waves" stays on the page of its first equation, in the PDF by
    // its layout and in Word by its style.
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let built = build(&world, variant);
        let paragraphs = paragraphs(built.document());
        for heading in ["Uniformly accelerated motion", "Forces and work", "Waves"] {
            let at = (paragraphs.iter().position(|p| text_of(p) == heading))
                .unwrap_or_else(|| panic!("no {heading} in {variant}"));
            let id = value(paragraphs[at], "pStyle").unwrap();
            assert!(id.starts_with("Heading2"), "{variant}: {id}");
            assert!(paragraphs[at + 1].contains("<m:oMathPara "), "{variant}");
        }
        let style = style_of(built.part("word/styles.xml"), "Heading2");
        assert!(style.contains("<w:keepNext/>"), "{variant}: {style}");
    }
}

#[test]
fn every_block_of_a_stem_keeps_with_the_first_part() {
    // #1114: a display formula (Q7) or a figure (Q5) standing last before
    // a question's part (a) keeps with it too, in the paper and the mark
    // scheme.
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let built = build(&world, variant);
        let styles = built.part("word/styles.xml");
        let all = paragraphs(built.document());
        for first_part in [
            "Calculate the frequency of the first harmonic.",
            "Determine the frequency of the sound.",
        ] {
            let at = all
                .iter()
                .position(|p| text_of(p).contains(first_part))
                .unwrap_or_else(|| panic!("{variant}: no {first_part:?}"));
            // The stem's blocks back to the question's start keep with
            // what follows them; the last of them stands just before.
            let before = all[at - 1];
            let id = value(before, "pStyle").unwrap();
            assert!(
                before.contains("<w:keepNext/>") || style_of(styles, &id).contains("<w:keepNext/>"),
                "{variant}, before {first_part:?}: {before}"
            );
        }
    }
}

#[test]
fn a_table_in_a_stem_keeps_whole_with_the_first_part() {
    // #1116: Word keeps a table with the paragraph after it when every
    // paragraph in its rows keeps with the next and no row splits: Q6's
    // table of measurements stays with its part (a).
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let built = build(&world, variant);
        let document = built.document();
        // The table of measurements, nested in the question's own table.
        let cell = document
            .find("Slit separation")
            .unwrap_or_else(|| panic!("{variant}: no table of measurements"));
        let start = document[..cell].rfind("<w:tbl>").unwrap();
        let table = &document[start..cell + document[cell..].find("</w:tbl>").unwrap()];
        let rows: Vec<&str> = table.split("<w:tr>").skip(1).collect();
        assert_eq!(rows.len(), 4, "{variant}: {table}");
        for row in &rows {
            assert!(row.contains("<w:cantSplit/>"), "{variant}: {row}");
            for paragraph in row.split("<w:p>").skip(1) {
                assert!(
                    paragraph.contains("<w:keepNext/>"),
                    "{variant}: {paragraph}"
                );
            }
        }
    }
}

/// `trailer-position: margin` in Word (D-1343-1): a part's marks stand at
/// a tab stop past the text's end, with a negative right indent that
/// reaches it, and the report lists it as direct formatting. PowerPoint
/// keeps the marks in the slide's body, and its report says so.
#[test]
fn hung_marks_stand_in_words_margin() {
    let world = project("classtest");
    let variant = Name::new("test").unwrap();
    let built = build(&world, "test");
    let paragraphs = paragraphs(built.document());
    let marks: Vec<&&str> = paragraphs
        .iter()
        .filter(|p| p.contains("<w:tab/>") && text_of(p).ends_with("(2)"))
        .collect();
    assert_eq!(marks.len(), 1);
    let number = |after: &str| -> i32 {
        let rest = marks[0].split_once(after).unwrap().1;
        rest[..rest.find('"').unwrap()].parse().unwrap()
    };
    // A question is a table of its number and its text, 118 mm wide, the
    // text 110 mm, and the marks hang an em (10pt) and their own width
    // past it, as on Folio's page.
    let twips = |mm: f64| (mm / 25.4 * 1440.0).round() as i32;
    let width = twips(110.0);
    let over = -number("w:right=\"");
    let tab = number("<w:tab w:val=\"right\" w:pos=\"");
    assert!((300..700).contains(&over), "{over}");
    assert!((tab - width - over).abs() <= 1, "{tab} {width} {over}");
    // A cell cuts off what reaches past it, so the text's cell is as much
    // wider, its margin with it.
    let document = built.document();
    let start = document[..document.find(marks[0]).unwrap()]
        .rfind("<w:tbl>")
        .unwrap();
    let table = &document[start..];
    assert!(table[..200].contains(&format!("<w:tblW w:w=\"{}\"", twips(118.0) + over)));
    assert!(table.contains(&format!(
        "<w:tcW w:w=\"{}\" w:type=\"dxa\"/><w:tcMar>",
        width + over
    )));
    assert!(table.contains(&format!(
        "<w:right w:w=\"{over}\" w:type=\"dxa\"/></w:tcMar>"
    )));
    // A question's total stands over a rule, its box's border.
    let total = paragraphs
        .iter()
        .find(|p| text_of(p) == "(Total for Question 1 = 3 marks)")
        .unwrap();
    let style = total.split_once("<w:pStyle w:val=\"").unwrap().1;
    let style = style_of(
        built.part("word/styles.xml"),
        &style[..style.find('"').unwrap()],
    );
    assert!(style.contains("<w:bottom w:val=\"single\""), "{style}");
    let reported = |target: Target| -> Vec<(bool, String)> {
        let key = BuildKey {
            variant: Some(variant.clone()),
            version: None,
            target,
        };
        let reports = folio::export_report(&world, [key]).unwrap();
        reports[0]
            .items
            .iter()
            .filter_map(|item| match &item.item {
                ReportItem::Direct {
                    property, element, ..
                } if property == "trailer-position" => Some((true, element.clone())),
                ReportItem::Unsupported {
                    property, element, ..
                } if property == "trailer-position" => Some((false, element.clone())),
                _ => None,
            })
            .collect()
    };
    assert_eq!(reported(Target::Docx), [(true, "paragraph".to_owned())]);
    assert_eq!(reported(Target::Pptx), [(false, "exam.part".to_owned())]);
}

#[test]
fn a_mark_scheme_answer_that_ends_its_part_holds_no_space_at_its_foot() {
    // #1891: on Folio's pages a part is set in a cell of its own, which
    // drops the space below the last paragraph; in Word it is not, and
    // every answer takes the one frame of the main style. The padding is
    // 4.4pt, of which half the leading of a line is above the text.
    let world = project("acceptance");
    let built = build(&world, "markscheme");
    let styles = built.part("word/styles.xml");
    let answer = style_of(styles, "Answer");
    let (_, bottom) = answer.split_once("<w:bottom ").unwrap();
    assert!(bottom.contains("w:space=\"2\""), "{answer}");
    for id in ["Answer2", "Answer3", "MarkerNote"] {
        let style = style_of(styles, id);
        assert!(!style.contains("<w:pBdr>"), "{style}");
    }
}

#[test]
fn a_mark_scheme_answer_that_ends_in_a_list_has_the_same_frame() {
    // #1891: the list's space goes as a paragraph's does, so that
    // restyling the main style's borders reaches every answer.
    let mut world = project("acceptance");
    let source = "#question[Stem.\n\n\
                  #part(marks: 1)[One. #answer(lines: 2)[Plain.]]\n\n\
                  #part(marks: 1)[Two. #answer(lines: 2)[Listed:\n\n- first\n- last]]\n\n\
                  #part(marks: 1)[Three. #answer(lines: 2)[Text.\n\n#markscheme-note[Note.]]]\n]\n";
    world.set_source("main.fol", source).unwrap();
    let built = build(&world, "markscheme");
    let styles = built.part("word/styles.xml");
    let framed = styles.split("<w:style ").filter(|s| s.contains("<w:pBdr>"));
    let framed: Vec<&str> = framed.collect();
    assert_eq!(framed.len(), 1, "{framed:?}");
    assert!(framed[0].contains("w:styleId=\"Answer\""), "{framed:?}");
}

#[test]
fn a_question_s_total_ends_its_table_and_keeps_with_its_last_lines() {
    // #1923: Word keeps no paragraph below a table with the end of a row
    // that breaks, so the total is the last line of the question's cell and
    // the paragraph before it keeps with it (D-1923-1).
    let world = project("acceptance");
    for variant in ["exam", "markscheme"] {
        let built = build(&world, variant);
        let document = built.document();
        let all = paragraphs(document);
        let mut totals = 0;
        for (at, total) in all.iter().enumerate() {
            if !text_of(total).starts_with("(Total for Question") {
                continue;
            }
            totals += 1;
            assert!(all[at - 1].contains("<w:keepNext/>"), "{}", all[at - 1]);
            assert!(!total.contains("<w:keepNext/>"), "{total}");
            // The space below it stands below the table: in the cell, Word
            // would want room for it at the foot of a page.
            assert!(total.contains("w:after=\"0\""), "{total}");
            let end = document.find(total).unwrap() + total.len();
            let rest = document[end..].trim_start_matches("</w:p>");
            assert!(rest.starts_with("</w:tc></w:tr></w:tbl><w:p>"), "{variant}");
            let below = all[at + 1];
            assert_eq!(text_of(below), "");
            // The last one's is part of the space above the heading after it.
            let none = below.contains("w:before=\"0\"");
            assert_eq!(none, totals == 7, "{below}");
            assert!(!below.contains("<w:keepNext/>"), "{below}");
        }
        assert_eq!(totals, 7, "{variant}");
    }
}

#[test]
fn a_total_keeps_with_a_table_that_ends_its_question() {
    // #1923: the last row of the table keeps with the total, whole.
    let mut world = project("acceptance");
    let source = "#question(marks: 2)[Stem.\n\n\
                  #grid(column-tracks: (auto, auto))[\n| a | b |\n| c | d |\n]\n]\n";
    world.set_source("main.fol", source).unwrap();
    let built = build(&world, "exam");
    let all = paragraphs(built.document());
    let at = |text: &str| all.iter().position(|p| text_of(p) == text).unwrap();
    let kept = |text: &str| all[at(text)].contains("<w:keepNext/>");
    assert!(kept("c") && kept("d"), "{all:?}");
    assert!(!kept("a") && !kept("b"), "{all:?}");
    let total = all[at("(Total for Question 1: 2 marks)")];
    let document = built.document();
    let end = document.find(total).unwrap() + total.len();
    let rest = document[end..].trim_start_matches("</w:p>");
    assert!(rest.starts_with("</w:tc></w:tr></w:tbl>"));
}

#[test]
fn a_total_over_a_rule_of_its_own_stays_below_the_table() {
    // #1923: a box with lines of its own is as wide as the page's text,
    // which the question's cell is not.
    let built = build(&project("classtest"), "test");
    let document = built.document();
    let total = document.find("(Total for Question 1 = 3 marks)").unwrap();
    let before = &document[..total];
    assert!(before.rfind("</w:tbl>") > before.rfind("<w:tbl>"));
}

#[test]
fn nothing_below_a_question_s_table_fills_a_page_of_its_own() {
    // #1923: where the document ends the page after a question, the space
    // below its table would stand on an empty page when the table fills
    // its own: the paragraph there takes none, and starts the next page.
    let mut world = project("acceptance");
    let source = "#question(marks: 1)[One.]\n\n#question(marks: 1)[Two.]\n\n\
                  = After\n\n#question(marks: 1)[Three.]\n";
    world.set_source("main.fol", source).unwrap();
    let sheet = "question { break-before: page; } heading { break-before: page; }";
    world.set_source("styles/paper.fsty", sheet).unwrap();
    let built = build(&world, "exam");
    let document = built.document();
    let breaks = document.matches("<w:pageBreakBefore/>").count();
    let mut below = Vec::new();
    for part in document.split("</w:tbl>").skip(1) {
        below.push(part.split("</w:p>").next().unwrap());
    }
    assert_eq!(below.len(), 3, "{document}");
    for paragraph in &below {
        assert!(paragraph.contains("w:before=\"0\""), "{paragraph}");
        assert!(paragraph.contains("w:line=\"20\""), "{paragraph}");
    }
    assert!(below[0].contains("<w:pageBreakBefore/>"), "{}", below[0]);
    assert!(below[1].contains("<w:pageBreakBefore/>"), "{}", below[1]);
    assert!(below[2].contains("<w:pageBreakBefore w:val=\"0\"/>"));
    // One for each new page: before Two, After and Three.
    assert_eq!(breaks, 3, "{document}");
    // The heading below the second table no longer breaks the page itself.
    let all = paragraphs(document);
    let heading = all.iter().find(|p| text_of(p) == "After").unwrap();
    assert!(
        heading.contains("<w:pageBreakBefore w:val=\"0\"/>"),
        "{heading}"
    );
}

/// The exam's document for a source and a stylesheet of its own.
fn styled_exam(source: &str, sheet: &str) -> Built {
    let mut world = project("acceptance");
    world.set_source("main.fol", source).unwrap();
    world.set_source("styles/paper.fsty", sheet).unwrap();
    build(&world, "exam")
}

#[test]
fn a_total_stays_below_a_grid_whose_last_column_is_not_the_text_s() {
    // #1923: in a narrow last column, or a table that ends before the
    // text does, the total would not stand at the right margin.
    for grid in [
        "grid(strong(counter()), slot(), strong(field(marks)), columns: 8mm 1fr 10mm)",
        "grid(strong(counter()), slot(), columns: 8mm 60mm)",
    ] {
        let sheet = format!(
            "render question {{ body: stack({grid}) box(\"Total \" field(total)) if field(total); }}"
        );
        let built = styled_exam("#question(marks: 2)[One.]\n", &sheet);
        let document = built.document();
        let table = document.find("</w:tbl>").unwrap();
        assert!(document.find("Total ").unwrap() > table, "{document}");
    }
}

#[test]
fn a_total_stays_below_a_grid_that_ends_elsewhere_than_its_last_cell_s_text() {
    // #1923: the total goes into the last cell only where it stands there
    // as below the grid.
    let total = |grid: &str, sheet: &str| {
        let sheet = format!(
            "render question {{ body: stack({grid}) box(\"Total \" field(total)) if field(total); }} {sheet}"
        );
        let built = styled_exam("#question(marks: 2)[One.]\n", &sheet);
        let document = built.document().to_owned();
        document.find("Total ").unwrap() < document.find("</w:tbl>").unwrap()
    };
    let grid = "grid(strong(counter()), slot(), columns: 8mm 1fr)";
    let breaks = "question > stack > grid { row-breakable: true; }";
    assert!(total(grid, breaks));
    for sheet in [
        // On the page's background, not on the cell's.
        "question > stack > grid > cell { background: #ddeeff; }",
        // At the text's end, not inside the cell's padding.
        "question > stack > grid > cell { padding: 6pt; }",
        // Below the row, not in the middle of it.
        "question > stack > grid > cell { align-content: center; }",
        // Layout's box of it stands at its place on the page.
        "question > box { width: 60%; }",
    ] {
        assert!(!total(grid, &format!("{breaks} {sheet}")), "{sheet}");
    }
    // A first column longer than the last one.
    let long = "word ".repeat(40);
    let grid = format!("grid(box(\"{long}\"), slot(), columns: 30mm 1fr)");
    assert!(!total(&grid, breaks));
}

#[test]
fn the_space_below_a_total_in_a_table_s_cell_joins_the_next_one() {
    // #1923: as in the body, the greater of the two.
    let source = "#grid[#cell[#question(marks: 2)[One.]\n\nAfter.]]\n";
    let built = styled_exam(
        source,
        "question { space-after: 30pt; } paragraph { space-before: 20pt; }",
    );
    let document = built.document();
    let (_, below) = document.split_once("</w:tbl>").unwrap();
    let below = below.split("</w:p>").next().unwrap();
    assert!(below.contains("w:before=\"180\""), "{below}");
}

#[test]
fn a_total_keeps_its_spacing_keep_and_place_in_the_table() {
    // #1923: the space below the total and that above what follows are
    // one, the greater of the two, as between two paragraphs.
    let source = "#question(marks: 2)[One.]\n\nAfter.\n";
    let below = |built: &Built| -> String {
        let (_, below) = built.document().split_once("</w:tbl>").unwrap();
        below.split("</w:p>").next().unwrap().to_owned()
    };
    let built = styled_exam(source, "paragraph { space-before: 20pt; }");
    assert!(
        below(&built).contains("w:before=\"0\""),
        "{}",
        below(&built)
    );
    let built = styled_exam(
        source,
        "question { space-after: 30pt; } paragraph { space-before: 0pt; }",
    );
    assert!(
        below(&built).contains("w:before=\"580\""),
        "{}",
        below(&built)
    );
    // A question kept with what follows it.
    let built = styled_exam(source, "question { keep-with-next: true; }");
    assert!(below(&built).contains("<w:keepNext/>"), "{}", below(&built));
    // The table stands inside the question's padding, and the total with it.
    let built = styled_exam(source, "question { background: #ddeeff; padding: 10pt; }");
    let all = paragraphs(built.document());
    let total = all
        .iter()
        .find(|p| text_of(p).starts_with("(Total"))
        .unwrap();
    assert!(
        total.contains("<w:ind w:left=\"0\" w:right=\"0\""),
        "{total}"
    );
}

/// The start indent and the hang of a paragraph, in twentieths of a point.
fn indents(paragraph: &str) -> (i32, i32) {
    let ind = paragraph.split("<w:ind ").nth(1).unwrap_or("");
    let ind = ind.split("/>").next().unwrap_or("");
    let read = |name: &str| {
        let after = ind.split(&format!("w:{name}=\"")).nth(1);
        after.map_or(0, |v| v.split('"').next().unwrap().parse().unwrap())
    };
    (read("left"), read("hanging"))
}

#[test]
fn a_part_s_text_and_answer_lines_start_past_its_number_s_column() {
    // 9mm, the number's column on the page (D-1924-1).
    const COLUMN: i32 = 510;
    let exam = build(&project("acceptance"), "exam");
    let paragraphs = paragraphs(exam.document());
    let at = |text: &str| {
        (paragraphs.iter())
            .position(|p| text_of(p).starts_with(text))
            .unwrap_or_else(|| panic!("no paragraph {text:?}"))
    };
    for (text, level, lines) in [
        ("Calculate her speed at the end", 1, 3),
        ("The combined mass of the cyclist", 1, 0),
        ("Explain why the law is written", 2, 2),
        ("Calculate the resultant force on the cyclist", 2, 2),
    ] {
        let part = at(text);
        assert_eq!(
            indents(paragraphs[part]),
            (level * COLUMN, COLUMN),
            "{text}"
        );
        for line in &paragraphs[part + 1..][..lines] {
            assert!(line.contains("<w:between "), "{line}");
            // Word draws the rule 1.5pt past each end of the paragraph.
            assert_eq!(indents(line), (level * COLUMN + 30, 0), "{line}");
            assert!(line.contains("w:right=\"3"), "{line}");
        }
    }
}

#[test]
fn a_part_s_answer_box_and_table_start_under_its_text() {
    let (document, _) = one_part(
        "answer { space-height: 60pt; border: 1pt solid #000000; }\n",
        "Part.\n    #grid[\n      | a | b |\n    ]\n    #answer[Hidden]\n  ",
    );
    assert!(
        document.contains("<w:tblInd w:w=\"510\" w:type=\"dxa\"/>"),
        "{document}"
    );
    let framed: Vec<&str> = paragraphs(&document)
        .into_iter()
        .filter(|p| p.contains("<w:left w:val=\"single\""))
        .collect();
    assert_eq!(framed.len(), 1, "{document}");
    // As far from the edge of the part's text as from the end of the line,
    // which leaves room for the border in the question's cell (#1884).
    let end = framed[0].split("w:right=\"").nth(1).unwrap();
    let end: i32 = end.split('"').next().unwrap().parse().unwrap();
    assert_eq!(indents(framed[0]).0, 510 + end, "{}", framed[0]);
}

/// The Word document and styles of a question with one part, `body`, on the
/// sheet `styles`.
fn one_part(styles: &str, body: &str) -> (String, String) {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\
                    [components]\nexam = {}\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let source = format!("#question[Stem.\n\n  #part[{body}]\n]\n");
    world.set_source("main.fol", &source).unwrap();
    world.set_source("main.fsty", styles).unwrap();
    let output = folio::compile(&world, Target::Docx, None).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(output.output.unwrap().to_vec())).unwrap();
    let mut part = |name: &str| {
        let mut text = String::new();
        zip.by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    };
    (part("word/document.xml"), part("word/styles.xml"))
}

#[test]
fn a_part_in_a_frame_of_its_own_has_one_number_s_column() {
    // The frame's border and padding, then the number's column, counted
    // once in the indent and not at all in the border's room (D-1924-1).
    let (document, styles) = one_part(
        "part { border: 1pt solid #000000; padding: 5pt; }\n",
        "First.\n\n    Second.\n",
    );
    let framed: Vec<&str> = (paragraphs(&document).into_iter())
        .filter(|p| text_of(p).contains("First.") || text_of(p).contains("Second."))
        .collect();
    assert_eq!(framed.len(), 2, "{document}");
    for paragraph in framed {
        assert_eq!(indents(paragraph), (120 + 510, 510), "{paragraph}");
    }
    let borders: Vec<&str> = (styles.split("<w:left w:val=\"single\"").skip(1))
        .map(|b| b.split("/>").next().unwrap())
        .collect();
    assert!(!borders.is_empty(), "{styles}");
    // The padding less the 1.5pt Word draws the border past the text (#1884).
    for border in borders {
        assert!(border.contains("w:space=\"3\""), "{border}");
    }
}

#[test]
fn lines_around_a_part_s_overlaid_text_start_together() {
    let (document, _) = one_part(
        "part { marker-position: inside; display: overlay; rule-lines: 9; }\n\
         list { padding: 60pt 0pt 0pt 0pt; }\n",
        "First.\n\n    - One\n",
    );
    let starts: Vec<i32> = (paragraphs(&document).into_iter())
        .filter(|p| p.contains("w:lineRule=\"exact\"") && text_of(p).is_empty())
        .map(|p| indents(p).0)
        .collect();
    assert!(starts.len() >= 3, "{document}");
    assert!(starts.iter().all(|s| *s == starts[0]), "{starts:?}");
}
