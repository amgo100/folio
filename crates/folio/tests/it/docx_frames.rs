//! Borders and fills of elements shown without a render template in DOCX
//! builds (SPEC §11.2, #1732): the innermost framed block around a
//! paragraph frames it in its style, as a template of block properties
//! only does, and what Word's paragraph frames do not go round is in the
//! export report.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};
use folio_ooxml::report::ReportItem;

const ELEMENTS: &str = "#element outer() { kind: block\n body: blocks }\n\
                        #element inner() { kind: block\n body: blocks }\n\n";

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [components]\nmulticol = {}\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n{styles}"),
        )
        .unwrap();
    world
        .set_source("main.fol", &format!("{ELEMENTS}{text}"))
        .unwrap();
    world
}

/// The document and styles parts of the compiled file.
fn compile(world: &World) -> (String, String) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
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

/// The borders and backgrounds the export report lists as left out, with
/// the element of each.
fn left_out(world: &World) -> Vec<String> {
    let key = folio::BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        target: Target::Docx,
        version: None,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let mut out: Vec<String> = (reports[0].items.iter())
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } if property == "border" || property == "background" => {
                Some(format!("{property} {element}"))
            }
            _ => None,
        })
        .collect();
    out.sort();
    out
}

/// The paragraph that holds `text`, and its style's definition.
fn paragraph<'a>(document: &'a str, styles: &'a str, text: &str) -> (&'a str, &'a str) {
    let at = (document.find(text)).unwrap_or_else(|| panic!("{text}: {document}"));
    let start = document[..at].rfind("<w:p>").unwrap();
    let end = at + document[at..].find("</w:p>").unwrap();
    let paragraph = &document[start..end];
    let id = (paragraph.split("<w:pStyle w:val=\"").nth(1))
        .map_or("Normal", |rest| &rest[..rest.find('"').unwrap()]);
    let at = styles
        .find(&format!("w:styleId=\"{id}\""))
        .unwrap_or_else(|| panic!("{id}: {styles}"));
    let end = at + styles[at..].find("</w:style>").unwrap();
    (paragraph, &styles[at..end])
}

#[test]
fn an_element_without_a_template_is_framed_and_filled() {
    let world = world(
        "outer { border: 0.5pt solid #112233; padding: 5pt; background: #f3f5f8; }\n\
         heading { border-bottom: 1pt solid #445566; }\n",
        "= Title\n\nBefore.\n\n#outer[Framed.\n\n- Item.]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    for text in ["Framed.", "Item."] {
        let (_, style) = paragraph(&document, &styles, text);
        for side in ["top", "left", "bottom", "right"] {
            let border =
                format!(r#"<w:{side} w:val="single" w:sz="4" w:space="5" w:color="112233"/>"#);
            assert!(style.contains(&border), "{style}");
        }
        assert!(style.contains(r#"w:fill="F3F5F8""#), "{style}");
    }
    for text in ["Before.", "After."] {
        let (_, style) = paragraph(&document, &styles, text);
        assert!(!style.contains("112233"), "{style}");
    }
    let (_, heading) = paragraph(&document, &styles, "Title");
    assert!(
        heading.contains(r#"<w:bottom w:val="single" w:sz="8" w:space="0" w:color="445566"/>"#),
        "{heading}"
    );
    assert_eq!(left_out(&world), Vec::<String>::new());
}

#[test]
fn a_frame_around_another_or_a_table_is_reported() {
    let styles = "outer { border: 1pt solid #112233; background: #f3f5f8; }\n\
                  inner { border-left: 1pt solid #445566; }\n";
    let nested = world(styles, "#outer[Out.\n\n#inner[In.]\n\n#inner[Again.]]\n");
    let (document, definitions) = compile(&nested);
    let (_, style) = paragraph(&document, &definitions, "In.");
    assert!(style.contains("445566"), "{style}");
    assert!(!style.contains("112233"), "{style}");
    let expected = ["background project.outer", "border project.outer"];
    assert_eq!(left_out(&nested), expected);

    let table = world(
        styles,
        "#outer[Out.\n\n#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]\n]\n",
    );
    let (document, _) = compile(&table);
    assert!(document.contains("<w:tbl>"), "{document}");
    assert_eq!(left_out(&table), expected);

    let lines = world(
        &format!("{styles}inner {{ rule-lines: 2; border: none; }}\n"),
        "#outer[Out.\n\n#inner[]]\n",
    );
    compile(&lines);
    assert_eq!(left_out(&lines), expected);
}

/// A float out of the flow is not in the frame around its anchor, in Word
/// as in Folio's layout.
#[test]
fn a_float_takes_no_frame_of_its_anchors() {
    let world = world(
        "outer { border: 1pt solid #112233; }\nfigure { placement: top; }\n",
        "Before.\n\n#outer[Out.\n\n#figure[Floated.]\n\nOn.]\n",
    );
    let (document, styles) = compile(&world);
    let (_, style) = paragraph(&document, &styles, "Floated.");
    assert!(!style.contains("112233"), "{style}");
    let (_, style) = paragraph(&document, &styles, "Out.");
    assert!(style.contains("112233"), "{style}");
    assert_eq!(left_out(&world), Vec::<String>::new());
}

/// A framed block as wide as its `width` in a column, and a figure in the
/// flow, whose frame would show the column's width otherwise.
#[test]
fn a_sized_frame_is_as_wide_in_a_column_and_a_figure() {
    let world = world(
        "page { page-size: A5; margin-inner: 20mm; margin-outer: 20mm; }\n\
         .two { columns: 2; column-gap: 8mm; }\n\
         inner { width: 50%; border: 0.5pt solid #112233; }\n\
         figure { width: 50%; align: center; border: 0.5pt solid #112233; placement: here; }\n",
        "#figure[Figure.]\n\n\
         #section(class: \"two\")[#inner[First.]\n\n#inner(class: \"next\")[Second.]]\n",
    );
    let (document, styles) = compile(&world);
    // A5 less its margins is 108 mm, 6,123 twentieths of a point; a column
    // 50 mm, 2,835. Each paragraph is inset by its border's half point.
    let ends = |text: &str| {
        let (paragraph, _) = paragraph(&document, &styles, text);
        let of = |side: &str| {
            let rest = (paragraph.split(&format!("w:{side}=\"")).nth(1))
                .unwrap_or_else(|| panic!("{side}: {paragraph}"));
            rest[..rest.find('"').unwrap()].parse::<i32>().unwrap()
        };
        (of("left"), of("right"))
    };
    let near = |(a, b): (i32, i32), (c, d): (i32, i32)| (a - c).abs() <= 2 && (b - d).abs() <= 2;
    for text in ["First.", "Second."] {
        assert!(near(ends(text), (10, 1427)), "{text}: {:?}", ends(text));
    }
    assert!(ends("Figure.").1 > 1000, "{:?}", ends("Figure."));
}

/// Word's columns are a section's, across the margins: neither the width of
/// the block that opens a set nor the place of one in a padded set, whose
/// columns layout sets otherwise, is an indent of its paragraphs.
#[test]
fn a_column_sets_own_width_and_padding_are_no_indents() {
    let own = world(
        ".two { columns: 2; width: 50%; align: center; }\n",
        "#outer(class: \"two\")[First.\n\nSecond.]\n",
    );
    let (document, _) = compile(&own);
    assert!(!document.contains("<w:ind "), "{document}");
    let padded = world(
        ".two { columns: 2; padding-start: 30mm; }\ninner { width: 50%; }\n",
        "#outer(class: \"two\")[#inner[First.]\n\n#inner[Second.]]\n",
    );
    let (document, _) = compile(&padded);
    assert!(document.contains("<w:cols "), "{document}");
    assert!(!document.contains("<w:ind "), "{document}");
}

/// A block's padding that no frame of its own draws is an indent of its
/// paragraphs, from the start and from the end (#1752); a paragraph outside
/// the block has none.
#[test]
fn a_block_padding_outside_a_frame_is_an_indent() {
    let world = world(
        "outer { padding-left: 10mm; padding-right: 5mm; }\n",
        "Before.\n\n#outer[Indented.]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    let (indented, _) = paragraph(&document, &styles, "Indented.");
    let of = |side: &str| {
        let rest = (indented.split(&format!("w:{side}=\"")).nth(1))
            .unwrap_or_else(|| panic!("{side}: {indented}"));
        rest[..rest.find('"').unwrap()].parse::<i32>().unwrap()
    };
    // 10 mm and 5 mm, in twentieths of a point.
    assert!((of("left") - 567).abs() <= 2, "{indented}");
    assert!((of("right") - 283).abs() <= 2, "{indented}");
    for text in ["Before.", "After."] {
        let (plain, _) = paragraph(&document, &styles, text);
        assert!(!plain.contains("<w:ind "), "{plain}");
    }
}

/// A margin note is outside the document's own box, as in Folio's layout.
#[test]
fn a_margin_note_takes_no_frame_of_the_document() {
    let world = world(
        "page { margin-outer: 60mm; margin-column: outer, width 40mm, gap 5mm; }\n\
         doc { background: #ffeedd; border: 1pt solid #112233; }\n",
        "Text.#sidenote[Noted.]\n",
    );
    let (document, styles) = compile(&world);
    let (_, note) = paragraph(&document, &styles, "Noted.");
    assert!(!note.contains("112233"), "{note}");
    let (_, text) = paragraph(&document, &styles, "Text.");
    assert!(text.contains("112233"), "{text}");
}
