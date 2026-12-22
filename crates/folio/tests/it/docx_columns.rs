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
            ("nextPage", Some("<w:cols w:num=\"3\" w:space=\"227\"/>")),
            ("nextPage", Some("<w:cols w:num=\"2\" w:space=\"227\"/>")),
            // The document ends in columns: an empty continuous section
            // balances them.
            ("continuous", None),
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
