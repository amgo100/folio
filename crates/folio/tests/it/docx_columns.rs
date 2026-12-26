//! Column sets in DOCX (SPEC §13.2, §11.2, #120): each set a continuous
//! section with `w:cols`, which Word balances before the continuous
//! section after it; a block that spans the columns a section of one
//! column between two; a page that sets the body in columns a section
//! with them; a set at the end of the document followed by an empty
//! continuous section; and what Word cannot express in the export
//! report.

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, ReportItem, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n\
                 page {{ page-size: A5; margin-top: 20mm; margin-bottom: 20mm; \
                 margin-inner: 20mm; margin-outer: 20mm; }}\n{styles}"
            ),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The document part of the compiled file.
fn document(world: &World) -> String {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == folio::Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name("word/document.xml").unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    text
}

/// The `w:sectPr` elements of the document, in order.
fn sections(document: &str) -> Vec<&str> {
    document
        .match_indices("<w:sectPr>")
        .map(|(at, _)| {
            let end = document[at..].find("</w:sectPr>").unwrap() + at;
            &document[at..end]
        })
        .collect()
}

/// A section's start and its `w:cols`, if any.
fn kind(section: &str) -> (&str, Option<&str>) {
    let start = section
        .find("<w:type w:val=\"")
        .map(|at| {
            let rest = &section[at + 15..];
            &rest[..rest.find('"').unwrap()]
        })
        .unwrap_or("first");
    let cols = section.find("<w:cols ").map(|at| {
        let rest = &section[at..];
        &rest[..rest.find("/>").unwrap() + 2]
    });
    (start, cols)
}

/// A paragraph of `n` words.
fn words(n: usize) -> String {
    (0..n)
        .map(|i| format!("w{i}"))
        .collect::<Vec<_>>()
        .join(" ")
}

const ELEMENT: &str = "#element notes() {\n  kind: block\n  body: blocks\n}\n\n";

#[test]
fn a_set_is_a_continuous_section_with_its_columns() {
    let text = format!(
        "{ELEMENT}Before the set.\n\n#notes(class: \"two\")[\n{}\n\n{}\n]\n\nAfter the set.\n",
        words(80),
        words(80)
    );
    let world = world(
        ".two { columns: 2; column-gap: 6mm; column-rule: 0.4pt solid #777777; }",
        &text,
    );
    let document = document(&world);
    let kinds: Vec<_> = sections(&document).into_iter().map(kind).collect();
    assert_eq!(
        kinds,
        [
            ("first", None),
            (
                "continuous",
                Some("<w:cols w:num=\"2\" w:space=\"340\" w:sep=\"1\"/>")
            ),
            ("continuous", None),
        ],
        "{document}"
    );
    // The set's section ends with its last paragraph: no empty one.
    assert!(!document.contains("w:line=\"20\""), "{document}");
}

#[test]
fn a_set_at_the_end_is_followed_by_an_empty_continuous_section() {
    let text = format!(
        "{ELEMENT}Before the set.\n\n#notes(class: \"two\")[\n{}\n]\n",
        words(120)
    );
    let world = world(".two { columns: 3; }", &text);
    let document = document(&world);
    let kinds: Vec<_> = sections(&document).into_iter().map(kind).collect();
    // `normal` is the set's font size: 10pt.
    assert_eq!(
        kinds,
        [
            ("first", None),
            ("continuous", Some("<w:cols w:num=\"3\" w:space=\"200\"/>")),
            ("continuous", None),
        ],
        "{document}"
    );
    // The last section holds an empty paragraph, so that Word balances
    // the set before it.
    let body_section = document.rfind("<w:sectPr>").unwrap();
    let empty = document.rfind("w:line=\"20\"").expect("an empty paragraph");
    let set_end = document[..body_section].rfind("</w:sectPr>").unwrap();
    assert!(set_end < empty && empty < body_section, "{document}");
}

#[test]
fn a_spanning_block_is_one_column_between_two_sections_of_the_set() {
    let text = format!(
        "{ELEMENT}#notes(class: \"two\")[\n{}\n\n#notes(class: \"wide\")[Across the set.]\n\n{}\n]\n\nAfter.\n",
        words(60),
        words(60)
    );
    let world = world(
        ".two { columns: 2; column-gap: 5mm; }\n.wide { column-span: all; }",
        &text,
    );
    let document = document(&world);
    let kinds: Vec<_> = sections(&document).into_iter().map(kind).collect();
    let cols = Some("<w:cols w:num=\"2\" w:space=\"283\"/>");
    assert_eq!(
        kinds,
        [
            ("first", cols),
            ("continuous", None),
            ("continuous", cols),
            ("continuous", None),
        ],
        "{document}"
    );
}

#[test]
fn a_page_in_columns_is_a_section_in_columns() {
    let text = format!(
        "{ELEMENT}{}\n\n#notes(class: \"gloss\")[\n{}\n]\n\nBack on the first master.\n",
        words(40),
        words(200)
    );
    let world = world(
        "page { columns: 2; column-gap: 4mm; }\n\
         .gloss { break-before: page(glossary); }\n\
         page.glossary { columns: 3; column-gap: 4mm; }",
        &text,
    );
    let document = document(&world);
    let kinds: Vec<_> = sections(&document).into_iter().map(kind).collect();
    assert_eq!(
        kinds,
        [
            ("first", Some("<w:cols w:num=\"2\" w:space=\"227\"/>")),
            // Each ends in columns before a page: an empty continuous
            // section balances them.
            ("continuous", None),
            ("nextPage", Some("<w:cols w:num=\"3\" w:space=\"227\"/>")),
            ("continuous", None),
            ("nextPage", Some("<w:cols w:num=\"2\" w:space=\"227\"/>")),
            // The document ends in columns: an empty continuous section
            // balances them.
            ("continuous", None),
        ],
        "{document}"
    );
}

/// The kinds of the sections of a set, whose last block is `last`, before
/// `next` under `styles`, and the document.
fn before(styles: &str, last: &str, next: &str) -> (Vec<(String, bool)>, String) {
    let text = format!(
        "{ELEMENT}Before.\n\n#notes(class: \"two\")[\n{}\n\n{last}\n]\n\n{next}\n\nAfter.\n",
        words(80)
    );
    let styles = format!(
        ".two {{ columns: 2; }}\n.wide {{ break-before: page(wide); }}\n\
         page.wide {{ page-size: A5 landscape; }}\n.odd {{ break-before: odd-page; }}\n{styles}"
    );
    let document = document(&world(&styles, &text));
    let kinds = (sections(&document).into_iter().map(kind))
        .map(|(start, cols)| (start.to_owned(), cols.is_some()))
        .collect();
    (kinds, document)
}

#[test]
fn a_set_before_another_masters_page_is_balanced() {
    // Word balances a set only before a continuous section: an empty one
    // stands between it and the section on the new page (D-1956-1).
    let kinds = |list: &[(&str, bool)]| -> Vec<(String, bool)> {
        list.iter().map(|(s, c)| ((*s).to_owned(), *c)).collect()
    };
    let wide = "#notes(class: \"wide\")[Wide.]";
    let balanced = kinds(&[
        ("first", false),
        ("continuous", true),
        ("continuous", false),
        ("nextPage", false),
        ("nextPage", false),
    ]);
    let table = "#grid(column-tracks: 2)[\n| a | b |\n| c | d |\n]";
    for last in ["The last.", table] {
        let (found, document) = before("", last, wide);
        assert_eq!(found, balanced, "{document}");
        // One empty paragraph, which ends the empty section, on the set's
        // own page.
        assert_eq!(document.matches("w:line=\"20\"").count(), 1, "{document}");
        let empty = document.find("w:line=\"20\"").unwrap();
        let paragraph = &document[empty..empty + document[empty..].find("</w:p>").unwrap()];
        assert!(
            paragraph.contains("<w:type w:val=\"continuous\"/>"),
            "{paragraph}"
        );
        assert!(!paragraph.contains("landscape"), "{paragraph}");
    }
    // A section on an odd page ends a set too.
    let (found, document) = before("", "The last.", "#notes(class: \"odd\")[Odd.]");
    assert_eq!(
        found,
        kinds(&[
            ("first", false),
            ("continuous", true),
            ("continuous", false),
            ("oddPage", false),
        ]),
        "{document}"
    );
    // Word fills a set in order before a new page, as `column-fill: auto`
    // asks.
    let (found, document) = before(".two { column-fill: auto; }", "The last.", wide);
    assert_eq!(
        found,
        kinds(&[
            ("first", false),
            ("continuous", true),
            ("nextPage", false),
            ("nextPage", false),
        ]),
        "{document}"
    );
}

/// How the sections of `text` under `styles` start, each with whether it
/// has columns.
fn starts(styles: &str, text: &str) -> Vec<(String, bool)> {
    let document = document(&world(styles, &format!("{ELEMENT}{text}")));
    (sections(&document).into_iter().map(kind))
        .map(|(start, cols)| (start.to_owned(), cols.is_some()))
        .collect()
}

#[test]
fn a_set_before_another_that_starts_on_an_odd_page_is_balanced() {
    // The second set has the same columns, and its first block asks for
    // the page.
    let text = format!(
        "#notes(class: \"two\")[\n{}\n]\n\n\
         #notes(class: \"two\")[\n#notes(class: \"odd\")[Odd.]\n\nMore.\n]\n\nAfter.\n",
        words(80)
    );
    let found = starts(
        ".two { columns: 2; }\n.odd { break-before: odd-page; }\n",
        &text,
    );
    let expected = [
        ("first", true),
        ("continuous", false),
        ("oddPage", true),
        ("continuous", false),
    ];
    assert_eq!(found, expected.map(|(s, c)| (s.to_owned(), c)));
}

#[test]
fn a_float_after_a_set_filled_in_order_does_not_balance_it() {
    // The figure alone is between the set and the new page, and Word gets
    // it as a drawing anchored elsewhere.
    let text = format!(
        "#notes(class: \"two\")[\n{}\n]\n\n#figure[][A sketch.]\n\n\
         #notes(class: \"wide\")[Wide.]\n",
        words(80)
    );
    let of = |fill: &str| {
        let styles = format!(
            ".two {{ columns: 2; column-fill: {fill}; }}\n\
             figure {{ placement: top; min-height: 10mm; }}\n\
             .wide {{ break-before: page(wide); }}\npage.wide {{ page-size: A5 landscape; }}\n"
        );
        starts(&styles, &text)
    };
    let kinds = |list: &[(&str, bool)]| -> Vec<(String, bool)> {
        list.iter().map(|(s, c)| ((*s).to_owned(), *c)).collect()
    };
    assert_eq!(of("auto"), kinds(&[("first", true), ("nextPage", false)]));
    assert_eq!(
        of("balance"),
        kinds(&[("first", true), ("continuous", false), ("nextPage", false)])
    );
}

#[test]
fn columns_of_a_page_above_a_spanning_block_on_an_odd_page_are_balanced() {
    // Whatever `column-fill` says, as in the PDF.
    let text = format!("{}\n\n#notes(class: \"across\")[Across.]\n", words(80));
    let found = starts(
        "page { columns: 2; column-fill: auto; }\n\
         .across { column-span: all; break-before: odd-page; }\n",
        &text,
    );
    let expected = [("first", true), ("continuous", false), ("oddPage", false)];
    assert_eq!(found, expected.map(|(s, c)| (s.to_owned(), c)));
}

#[test]
fn columns_alone_make_no_blank_page_to_report() {
    // Only a section on an odd or even page can leave one.
    let text = format!("{ELEMENT}{}\n\n#notes(class: \"wide\")[Wide.]\n", words(80));
    let of = |start: &str| {
        let styles = format!(
            "page {{ columns: 2; }}\npage.blank {{ content: \"Blank\"; }}\n\
             .wide {{ break-before: {start}; }}\npage.wide {{ page-size: A5 landscape; }}\n"
        );
        columns_of(&styles, &text).1.contains(&"content".to_owned())
    };
    assert!(!of("page(wide)"));
    assert!(of("odd-page"));
}

#[test]
fn a_set_that_goes_on_from_an_odd_page_is_not_ended_before_it() {
    let (found, document) = before("", "#notes(class: \"odd\")[Odd.]", "Next.");
    let found: Vec<_> = found.iter().map(|(s, c)| (s.as_str(), *c)).collect();
    assert_eq!(
        found,
        [
            ("first", false),
            ("continuous", true),
            ("oddPage", true),
            ("continuous", false),
        ],
        "{document}"
    );
}

#[test]
fn what_word_cannot_express_is_in_the_export_report() {
    let text = format!(
        "{ELEMENT}#notes(class: \"two\")[\n{}\n\n#notes(class: \"inner\")[{}]\n]\n\nAfter.\n",
        words(60),
        words(30)
    );
    let world = world(
        ".two { columns: 2; column-fill: auto; footnote-columns: per-column; }\n\
         .inner { columns: 3; }",
        &text,
    );
    let key = BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    let mut omitted: Vec<(String, String)> = reports[0]
        .items
        .iter()
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } => Some((property.clone(), element.clone())),
            _ => None,
        })
        .collect();
    omitted.sort();
    let expected = [
        ("column-fill", "project.notes"),
        ("columns", "project.notes"),
        ("footnote-columns", "project.notes"),
    ]
    .map(|(p, e)| (p.to_owned(), e.to_owned()));
    for item in &expected {
        assert!(omitted.contains(item), "{omitted:?}");
    }
    // The inner set keeps the outer set's columns: one section of them.
    let document = document(&world);
    let kinds: Vec<_> = sections(&document).into_iter().map(kind).collect();
    assert_eq!(kinds.len(), 2, "{document}");
}

#[test]
fn a_float_takes_no_column_span_in_word_either() {
    // A figure with `column-span: all` stays in the set's section, as it
    // stays in its column on the page, and the build warns of it (D-1127-1
    // = C).
    let text = format!(
        "{ELEMENT}#notes(class: \"two\")[\n{}\n\n#figure(class: \"span\")[][A sketch.]\n\n{}\n]\n\nAfter.\n",
        words(60),
        words(60)
    );
    let world = world(
        ".two { columns: 2; }\nfigure.span { column-span: all; min-height: 10mm; }",
        &text,
    );
    let document = document(&world);
    let kinds: Vec<_> = sections(&document).into_iter().map(kind).collect();
    assert_eq!(kinds.len(), 2, "{document}");
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(&world, Target::Docx, Some(&variant)).unwrap();
    assert!(
        compiled.diagnostics.iter().any(|d| d
            .message
            .starts_with("`column-span` does nothing on a float")),
        "{:?}",
        compiled.diagnostics
    );
}

/// Marks hung past the end of a line (`trailer-position: margin`, SPEC
/// §5.1) reach past the end of their column, not of the page; none hang in
/// a float's text box, which would cut them off, nor in right-to-left text,
/// which hangs none in Folio's layout.
#[test]
fn marks_hang_past_their_column_and_not_in_a_float() {
    let sheet = "notes { trailer: align-end(\"(2)\"); trailer-position: margin; }\n\
                 .two { columns: 2; column-gap: 6mm; }\n\
                 figure { placement: top; }\n";
    let indent = |text: &str, after: &str| -> Option<i32> {
        let document = document(&world(sheet, &format!("{ELEMENT}{text}")));
        let at = document.find(after).unwrap();
        let start = document[..at].rfind("<w:p>").unwrap();
        let paragraph = &document[start..at];
        let (_, rest) = paragraph.split_once("w:right=\"")?;
        Some(rest[..rest.find('"').unwrap()].parse().unwrap())
    };
    let page = indent("#notes[Alone.]\n", "Alone.").unwrap();
    assert!((-700..-300).contains(&page), "{page}");
    let column = indent(
        "#notes(class: \"two\")[#notes[First.]\n\n#notes[Second.]]\n",
        "First.",
    );
    assert_eq!(column, Some(page));
    let float = indent("Text.\n\n#figure[#notes[Boxed.]]\n", "Boxed.");
    assert!(float.is_none_or(|right| right >= 0), "{float:?}");
    // Nor in a paragraph whose frame (of a render template), width or end Word's right indent
    // would move (#1343).
    for style in [
        "border: 1pt solid; padding: 2mm;",
        "background: #eeeeee;",
        "width: 60%;",
        "align: end;",
        "align: center;",
    ] {
        let world = world(
            &format!("{sheet}render notes {{ body: slot(); }}\n.plain {{ {style} }}\n"),
            &format!("{ELEMENT}#notes(class: \"plain\")[Set in.]\n"),
        );
        let written = document(&world);
        assert!(!written.contains("w:right=\"-"), "{style}: {written}");
        let key = BuildKey {
            variant: Some(Name::new("notes").unwrap()),
            version: None,
            target: Target::Docx,
        };
        let reports = folio::export_report(&world, [key]).unwrap();
        assert!(
            reports[0].items.iter().any(|item| matches!(
                &item.item,
                ReportItem::Unsupported { property, .. } if property == "trailer-position"
            )),
            "{style}"
        );
    }
}

/// The columns of each section of `text` under `styles`, in order, and what
/// Word is said not to express of it.
fn columns_of(styles: &str, text: &str) -> (Vec<Option<u32>>, Vec<String>) {
    let world = world(styles, text);
    let key = BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    let omitted = (reports[0].items.iter())
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported { property, .. } => Some(property.clone()),
            _ => None,
        })
        .collect();
    let document = document(&world);
    let columns = (sections(&document).into_iter())
        .map(|section| {
            let (_, cols) = kind(section);
            let rest = cols?.split("w:num=\"").nth(1)?;
            rest.split('"').next()?.parse().ok()
        })
        .collect();
    (columns, omitted)
}

#[test]
fn a_short_set_is_one_column_in_word() {
    // A set that `column-min-lines` makes one column in PDF is ordinary
    // text in Word, byte for byte that of a block without columns; a longer
    // one keeps its columns (SPEC §13.2, D-1344-3).
    let text = |n: usize| {
        format!(
            "{ELEMENT}Before.\n\n#notes(class: \"two\")[\n{}\n\n#notes(class: \"across\")[Across.]\n\n\
             #notes(class: \"box\")[Boxed.]\n\n{}\n]\n\nAfter.\n",
            words(n),
            words(n)
        )
    };
    let rest = ".across { column-span: all; }\n.box { width: 40%; border: 1pt solid #000000; }\n\
                .two { column-gap: 4mm; column-min-lines: 6; }\n";
    let two = format!("{rest}.two {{ columns: 2; column-fill: auto; }}\n");
    let bytes = |styles: &str, n: usize| {
        let variant = Name::new("notes").unwrap();
        let compiled =
            folio::compile(&world(styles, &text(n)), Target::Docx, Some(&variant)).unwrap();
        compiled.output.expect("a file").to_vec()
    };
    assert!(bytes(&two, 20) == bytes(rest, 20));
    // Nor does the report name what its columns would have been.
    let (columns, omitted) = columns_of(&two, &text(20));
    assert_eq!(columns, [None]);
    assert!(!omitted.contains(&"column-fill".to_owned()), "{omitted:?}");
    let (columns, omitted) = columns_of(&two, &text(300));
    assert_eq!(columns, [None, Some(2), None, Some(2), None], "{omitted:?}");
    assert!(omitted.contains(&"column-fill".to_owned()), "{omitted:?}");
}

#[test]
fn a_one_line_set_follows_its_columns_when_only_they_change() {
    // Its text stands where it stood: only the number of columns differs.
    let text = format!("{ELEMENT}Before.\n\n#notes(class: \"two\")[One line.]\n\nAfter.\n");
    let mut world = world(".two { columns: 2; }", &text);
    let count = |world: &World| document(world).matches("<w:cols ").count();
    assert_eq!(count(&world), 1);
    let sheet = world.source("styles/main.fsty").unwrap().text().to_owned();
    let short = format!("{sheet}\n.two {{ column-min-lines: 3; }}\n");
    world.set_source("styles/main.fsty", &short).unwrap();
    assert_eq!(count(&world), 0);
}

#[test]
fn a_short_set_and_a_set_around_it_or_in_it_are_as_in_the_pdf() {
    let nested = |outer: usize, inner: usize| {
        format!(
            "{ELEMENT}Before.\n\n#notes(class: \"outer\")[\n{}\n\n#notes(class: \"inner\")[{}\n\n\
             #notes(class: \"across\")[Across.]\n\nEnd.]\n\n{}\n]\n\nAfter.\n",
            words(outer),
            words(inner),
            words(outer)
        )
    };
    // A short set in a long one: the long one's columns, which a block that
    // spans the short one does not leave, and nothing to report.
    let styles = ".outer { columns: 2; }\n.inner { columns: 3; column-min-lines: 20; }\n\
                  .across { column-span: all; }\n";
    let (columns, omitted) = columns_of(styles, &nested(200, 20));
    assert_eq!(columns, [None, Some(2), None]);
    assert!(!omitted.contains(&"columns".to_owned()), "{omitted:?}");
    // A set in a short one, which keeps its columns as Word sees no other.
    let styles = ".outer { columns: 2; column-min-lines: 100; }\n.inner { columns: 3; }\n";
    let (columns, omitted) = columns_of(styles, &nested(30, 200));
    assert_eq!(columns, [None, Some(3), None]);
    assert!(!omitted.contains(&"columns".to_owned()), "{omitted:?}");
}

#[test]
fn a_short_section_that_is_the_whole_document_takes_no_page_columns() {
    // Its own columns stand in place of the page's in layout.
    let styles = "page { columns: 2; column-gap: 4mm; }\n\
                  section { columns: 2; column-gap: 4mm; column-min-lines: 6; }\n";
    let of = |n| columns_of(styles, &format!("= Notes\n\n{}\n", words(n))).0;
    assert_eq!(of(20), [None]);
    assert_eq!(of(300)[0], Some(2));
}

#[test]
fn a_page_whose_columns_are_short_is_a_section_of_one_column() {
    // Each run of blocks between other masters' pages is a set of its own.
    let text = |start: usize, gloss: usize, end: usize| {
        format!(
            "{ELEMENT}{}\n\nMore.\n\n#notes(class: \"gloss\")[\n{}\n]\n\n{}\n\nThe end.\n",
            words(start),
            words(gloss),
            words(end)
        )
    };
    let styles = "page { columns: 2; column-gap: 4mm; column-min-lines: 6; }\n\
                  .gloss { break-before: page(glossary); }\n\
                  page.glossary { columns: 3; column-gap: 4mm; column-min-lines: 6; }\n";
    let of = |a, b, c| columns_of(styles, &text(a, b, c)).0;
    assert_eq!(
        of(200, 300, 200),
        [Some(2), None, Some(3), None, Some(2), None]
    );
    assert_eq!(of(20, 300, 200), [None, Some(3), None, Some(2), None]);
    assert_eq!(of(200, 20, 200), [Some(2), None, None, Some(2), None]);
    assert_eq!(of(200, 300, 20), [Some(2), None, Some(3), None, None]);
    assert_eq!(of(20, 20, 20), [None, None, None]);
    // A block inside a section that starts another master's page stays in
    // the set around the section.
    let styles = "page { columns: 2; column-min-lines: 12; }\n\
                  page.glossary { columns: 2; column-min-lines: 12; }\n\
                  .gloss { break-before: page(glossary); }\n";
    let text = format!(
        "{ELEMENT}= A\n\nOne.\n\n= B\n\nTwo.\n\n#notes(class: \"gloss\")[Three.]\n\nFour.\n"
    );
    let (columns, _) = columns_of(styles, &text);
    assert!(columns.iter().all(Option::is_none), "{columns:?}");
    // And one inside a short set stays in that.
    let styles = ".two { columns: 2; column-min-lines: 6; }\n\
                  page.glossary { columns: 3; }\n.gloss { break-before: page(glossary); }\n";
    let text = format!(
        "{ELEMENT}#notes(class: \"two\")[\nOne.\n\n#notes(class: \"gloss\")[Gloss.]\n\nTwo.\n]\n"
    );
    let (columns, _) = columns_of(styles, &text);
    assert!(columns.iter().all(Option::is_none), "{columns:?}");
}

#[test]
fn a_page_named_inside_another_masters_short_page_has_one_column() {
    let styles = "page.appendix { columns: 2; column-min-lines: 12; }\n\
                  page.glossary { columns: 3; }\n\
                  page.plain { background: #ffffff; }\n\
                  .app { break-before: page(appendix); }\n\
                  .plain { break-before: page(plain); }\n\
                  .gloss { break-before: page(glossary); }\n";
    let gloss = "#notes(class: \"gloss\")[Gloss.]";
    let deeper = format!("#notes(class: \"plain\")[\nPlain.\n\n{gloss}\n]");
    for inner in [gloss, &deeper] {
        let text =
            format!("{ELEMENT}Before.\n\n#notes(class: \"app\")[\nOne.\n\n{inner}\n\nTwo.\n]\n");
        let (columns, _) = columns_of(styles, &text);
        assert!(columns.iter().all(Option::is_none), "{columns:?}");
    }
}

#[test]
fn a_short_set_with_a_formula_and_a_note_is_one_column() {
    // Layout sets the note outside the set, and the formula in its line.
    let styles = "page { margin-outer: 60mm; margin-column: outer width 40mm gap 5mm; }\n\
                  .two { columns: 2; column-min-lines: 6; }\n";
    let of = |styles: &str| {
        let element = "#element line() {\n  kind: block\n  body: inline\n}\n\n";
        let text = format!(
            "{element}#line(class: \"two\")[A line of $x^2$ \
             with a note.#sidenote[Beside it.]]\n\nAfter.\n"
        );
        columns_of(styles, &text).0
    };
    assert_eq!(of(styles), [None]);
}

#[test]
fn a_framed_short_set_with_a_formula_is_framed_as_without_columns() {
    let of = |rules: &str| {
        let styles = format!(
            ".two {{ border: 1pt solid #000000; background: #eeeeff; padding: 6pt; {rules} }}\n"
        );
        let text = format!(
            "{ELEMENT}Before.\n\n#notes(class: \"two\")[\nOne.\n\n$ a = b / c $\n\nTwo.\n]\n\nAfter.\n"
        );
        let document = document(&world(&styles, &text));
        (
            document.contains("<wpg:wgp>"),
            document.contains("<w:pBdr>"),
        )
    };
    // Shapes behind the text, not Word's paragraph frames (#1767).
    assert_eq!(of(""), (true, false));
    assert_eq!(of("columns: 2; column-min-lines: 12;"), (true, false));
}

#[test]
fn a_framed_short_set_across_a_long_set_is_framed_as_other_spanning_blocks() {
    let filler = "Some words to fill the line and the next. ".repeat(40);
    let of = |rules: &str| {
        let styles = format!(
            ".long {{ columns: 2; }}\n\
             .two {{ column-span: all; border: 1pt solid; padding: 6pt; {rules} }}\n"
        );
        let text = format!(
            "{ELEMENT}#notes(class: \"long\")[\n{filler}\n\n\
             #notes(class: \"two\")[\nOne.\n\n$ a = b / c $\n]\n\n{filler}\n]\n"
        );
        let document = document(&world(&styles, &text));
        (
            document.contains("<wpg:wgp>"),
            document.contains("<w:pBdr>"),
        )
    };
    assert_eq!(of("columns: 2; column-min-lines: 12;"), of(""));
}

#[test]
fn a_box_around_a_pages_one_column_is_as_wide_as_the_page() {
    let of = |page: &str| {
        let styles = format!(
            "page {{ {page} }}\nsection {{ background: #eeeeff; border: 1pt solid #000000; \
             padding: 6pt; border-radius: 4pt; }}\n"
        );
        let document = document(&world(&styles, "= Notes\n\nOne.\n\nTwo.\n"));
        let at = document.find("<w:tblW ").expect("a table for the box");
        document[at..at + document[at..].find("/>").unwrap()].to_owned()
    };
    assert_eq!(of("columns: 2; column-min-lines: 12;"), of(""));
}
