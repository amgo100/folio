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
        "paragraph, list, item { space-before: 0pt; space-after: 0pt; }\n\
         outer { border: 0.5pt solid #112233; padding: 5pt; background: #f3f5f8; }\n\
         heading { border-bottom: 1pt solid #445566; }\n",
        "= Title\n\nBefore.\n\n#outer[Framed.\n\n- Item.]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    for text in ["Framed.", "Item."] {
        let (_, style) = paragraph(&document, &styles, text);
        // Half the leading of its lines, 3 pt, is at the top instead of the
        // foot.
        for (side, space) in [("top", 8), ("left", 5), ("bottom", 2), ("right", 5)] {
            let border = format!(
                r#"<w:{side} w:val="single" w:sz="4" w:space="{space}" w:color="112233"/>"#
            );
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

/// The border side `side` of a style's definition, or none if it does not
/// say it.
fn border<'a>(style: &'a str, side: &str) -> Option<&'a str> {
    let rest = style.split(&format!("<w:{side} ")).nth(1)?;
    Some(&rest[..rest.find("/>").unwrap()])
}

/// The indent from the end that a style's definition says.
fn end_indent(style: &str) -> Option<i32> {
    let rest = style.split("<w:ind ").nth(1)?;
    let rest = rest[..rest.find("/>").unwrap()]
        .split("w:right=\"")
        .nth(1)?;
    Some(rest[..rest.find('"').unwrap()].parse().unwrap())
}

const BOX: &str = "outer { border: 0.5pt solid #112233; padding: 5pt; }\n";

#[test]
fn neighbouring_frames_that_look_the_same_stand_apart() {
    let world = world(
        BOX,
        "#outer[One.]\n\n#outer[Two.\n\n- Item.]\n\n#outer[Three.]\n\nBetween.\n\n#outer[Four.]\n",
    );
    let (document, styles) = compile(&world);
    let style = |text| paragraph(&document, &styles, text).1;
    // 5pt and the border's 0.5pt, and a twentieth of a point more for the
    // second of the run, whose style is on the unshifted one's.
    for (text, end) in [("One.", 110), ("Three.", 110), ("Four.", 110)] {
        assert_eq!(end_indent(style(text)), Some(end), "{text}");
    }
    for text in ["Two.", "Item."] {
        assert_eq!(end_indent(style(text)), Some(111), "{text}");
    }
    assert!(!style("Between.").contains("w:pBdr"));
}

#[test]
fn a_shifted_frame_follows_the_style_of_the_one_before_it() {
    let world = world(
        &format!("{BOX}outer {{ export-name: \"Note\"; }}\n"),
        "#outer[One.]\n\n#outer[Two.]\n\n#outer[Three.]\n",
    );
    let (document, styles) = compile(&world);
    let (_, second) = paragraph(&document, &styles, "Two.");
    assert!(second.contains(r#"<w:basedOn w:val="Note"/>"#), "{second}");
    assert!(second.contains(r#"<w:ind w:right="111"/>"#), "{second}");
    assert!(!second.contains("w:pBdr"), "{second}");
    for text in ["One.", "Three."] {
        let (_, style) = paragraph(&document, &styles, text);
        assert!(style.contains(r#"w:styleId="Note""#), "{style}");
    }
}

#[test]
fn a_frame_beside_another_look_or_text_is_not_shifted() {
    let world = world(
        &format!("{BOX}inner {{ border: 1pt solid #445566; padding: 5pt; }}\n"),
        "#outer[One.]\n\n#inner[Two.]\n\n#outer[Three.]\n\n#grid[#cell[Cell.]]\n\n#outer[Four.]\n",
    );
    let (document, styles) = compile(&world);
    for (text, end) in [
        ("One.", 110),
        ("Two.", 120),
        ("Three.", 110),
        ("Four.", 110),
    ] {
        let (_, style) = paragraph(&document, &styles, text);
        assert_eq!(end_indent(style), Some(end), "{text}");
    }
}

#[test]
fn filled_neighbours_without_a_border_stand_apart() {
    let world = world(
        "outer { background: #f3f5f8; }\n",
        "#outer[One.]\n\n#outer[Two.]\n",
    );
    let (document, styles) = compile(&world);
    let (_, first) = paragraph(&document, &styles, "One.");
    let (_, second) = paragraph(&document, &styles, "Two.");
    assert_ne!(end_indent(first).unwrap_or(0), 1, "{first}");
    assert_eq!(end_indent(second), Some(1), "{second}");
}

#[test]
fn a_shifted_narrow_frame_keeps_its_width() {
    let world = world(
        &format!("{BOX}outer {{ width: 50%; }}\n"),
        "#outer[One.]\n\n#outer[Two.]\n",
    );
    let (document, styles) = compile(&world);
    let end = |text| end_indent(paragraph(&document, &styles, text).0).unwrap();
    assert_eq!(end("Two."), end("One.") + 1);
}

#[test]
fn space_inside_a_frame_is_inside_it_in_word() {
    let world = world(
        &format!(
            "paragraph {{ space-before: 6pt; space-after: 4pt; }}\n{BOX}\
             outer {{ space-before: 12pt; space-after: 9pt; }}\n"
        ),
        "Before.\n\n#outer[First.\n\nMiddle.\n\nLast.]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    for text in ["First.", "Middle.", "Last."] {
        let (_, style) = paragraph(&document, &styles, text);
        // The same on all, or Word draws several frames: 11 pt and 9 pt,
        // with half the leading at the top instead of the foot.
        assert!(
            border(style, "top").unwrap().contains(r#"w:space="14""#),
            "{style}"
        );
        assert!(
            border(style, "bottom").unwrap().contains(r#"w:space="6""#),
            "{style}"
        );
    }
    // 12 pt and 9 pt, with half the leading of the text beside it.
    let (_, first) = paragraph(&document, &styles, "First.");
    assert!(first.contains(r#"w:before="305""#), "{first}");
    let (_, last) = paragraph(&document, &styles, "Last.");
    assert!(last.contains(r#"w:after="115""#), "{last}");
    assert_eq!(lost_padding(&world), Vec::<String>::new());
}

/// The padding the export report lists as left out.
fn lost_padding(world: &World) -> Vec<String> {
    lost(world, "padding")
}

/// The properties starting with `prefix` the export report lists as left
/// out.
fn lost(world: &World, prefix: &str) -> Vec<String> {
    let key = folio::BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        target: Target::Docx,
        version: None,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    (reports[0].items.iter())
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } if property.starts_with(prefix) => Some(format!("{property} {element}")),
            _ => None,
        })
        .collect()
}

#[test]
fn space_that_collapses_through_a_frame_stays_outside() {
    // No padding or border at the top or foot: the spaces go through the
    // box, as in Folio's layout.
    let world = world(
        "paragraph { space-before: 6pt; space-after: 6pt; }\n\
         outer { border-left: 1pt solid #112233; padding-start: 5pt; }\n",
        "Before.\n\n#outer[Note.]\n",
    );
    let (document, styles) = compile(&world);
    let (_, note) = paragraph(&document, &styles, "Note.");
    assert!(border(note, "top").unwrap().contains("nil"), "{note}");
    assert_eq!(lost_padding(&world), Vec::<String>::new());
}

#[test]
fn space_a_frame_cannot_hold_stays_outside_and_is_reported() {
    // Word sets a border 31pt from its text at most.
    let high = world(
        &format!("{BOX}paragraph {{ space-before: 40pt; space-after: 0pt; }}\n"),
        "#outer[Text.]\n",
    );
    let (document, styles) = compile(&high);
    let (_, style) = paragraph(&document, &styles, "Text.");
    assert!(
        border(style, "top").unwrap().contains(r#"w:space="31""#),
        "{style}"
    );
    assert!(style.contains(r#"w:before="280""#), "{style}");
    assert_eq!(lost_padding(&high), ["padding-top project.outer"]);

    // Nor does a side with neither a border nor a fill hold any.
    let open = world(
        "paragraph { space-before: 6pt; space-after: 6pt; }\n\
         outer { border-left: 1pt solid #112233; padding: 5pt; }\n",
        "#outer[Text.]\n",
    );
    let expected = ["padding-top project.outer", "padding-bottom project.outer"];
    assert_eq!(lost_padding(&open), expected);
}

#[test]
fn a_variant_says_only_the_sides_of_its_frame_that_differ() {
    let world = world(
        &format!(
            "paragraph {{ space-before: 4pt; space-after: 4pt; }}\n{BOX}\
             outer {{ export-name: \"Note\"; }}\ninner {{ space-before: 10pt; }}\n"
        ),
        "#outer[One.]\n\nText.\n\n#outer[Two.]\n\nText.\n\n#outer[#inner[Three.]]\n",
    );
    let (document, styles) = compile(&world);
    let (_, style) = paragraph(&document, &styles, "Three.");
    assert!(style.contains(r#"<w:basedOn w:val="Note"/>"#), "{style}");
    assert!(
        border(style, "top").unwrap().contains(r#"w:space="18""#),
        "{style}"
    );
    for side in ["left", "bottom", "right"] {
        assert_eq!(border(style, side), None, "{style}");
    }
}

/// The number an attribute of a paragraph gives, 0 where it says none.
fn number(paragraph: &str, name: &str) -> i32 {
    let Some((_, rest)) = paragraph.split_once(&format!("{name}=\"")) else {
        return 0;
    };
    rest[..rest.find('"').unwrap()].parse().unwrap()
}

/// How many tabs a paragraph's text starts with.
fn leading_tabs(paragraph: &str) -> usize {
    let text = paragraph.find("<w:t").map_or(paragraph.len(), |at| {
        match paragraph[at..].starts_with("<w:tab") {
            true => paragraph.find("<w:t>").unwrap_or(paragraph.len()),
            false => at,
        }
    });
    paragraph[..text].matches("<w:tab/>").count()
}

#[test]
fn deeper_paragraphs_start_at_their_frames_edge() {
    // Word starts a frame at its paragraph's first line, so the second
    // paragraph of an item, below its text, hangs from the frame's edge
    // with a tab to its place (D-1759-1).
    let text = "#outer[Text.\n\n- One\n\n  More of one.\n\n  - Deep\n\n    \
                More of deep.\n\n    $ x = 1 $\n]\n\n- Three\n\n  More of three.\n";
    let world = world(&format!("list {{ padding-start: 20pt; }}\n{BOX}"), text);
    assert_eq!(lost(&world, "border"), Vec::<String>::new());
    let (document, styles) = compile(&world);
    let edge = number(paragraph(&document, &styles, "Text.").1, "w:left");
    for (text, deep) in [("More of one.", 400), ("More of deep.", 800)] {
        let (p, _) = paragraph(&document, &styles, text);
        assert_eq!(number(p, "w:hanging"), deep, "{p}");
        assert_eq!(number(p, "w:left"), edge + deep, "{p}");
        assert_eq!(leading_tabs(p), 1, "{p}");
    }
    // A formula hangs too, but a tab would make it inline.
    let (p, _) = paragraph(&document, &styles, "<m:oMathPara");
    assert_eq!(number(p, "w:hanging"), 800, "{p}");
    assert_eq!(leading_tabs(p), 0, "{p}");
    // Without a frame there is nothing to join.
    let (p, _) = paragraph(&document, &styles, "More of three.");
    assert_eq!(
        (number(p, "w:left"), number(p, "w:hanging")),
        (400, 0),
        "{p}"
    );
    assert_eq!(leading_tabs(p), 0, "{p}");
}

#[test]
fn a_deeper_paragraph_in_a_fill_starts_at_its_edge() {
    let text = "#outer[Text.\n\n- One\n\n  More of one.\n]\n";
    let world = world(
        "list { padding-start: 20pt; }\nouter { background: #eeeeee; }\n",
        text,
    );
    assert_eq!(lost(&world, "background"), Vec::<String>::new());
    let (document, styles) = compile(&world);
    let (p, _) = paragraph(&document, &styles, "More of one.");
    assert_eq!(
        (number(p, "w:left"), number(p, "w:hanging")),
        (400, 400),
        "{p}"
    );
    assert_eq!(leading_tabs(p), 1, "{p}");
}

#[test]
fn neighbours_that_differ_in_their_fill_alone_stand_apart() {
    let world = world(
        &format!(
            "{BOX}outer {{ background: #eeeeff; }}\n\
                  inner {{ border: 0.5pt solid #112233; padding: 5pt; background: #ffeeee; }}\n"
        ),
        "#outer[One.]\n\n#inner[Two.]\n",
    );
    let (document, styles) = compile(&world);
    let end = |text| end_indent(paragraph(&document, &styles, text).1).unwrap();
    assert_eq!(end("Two."), end("One.") + 1);
}

#[test]
fn a_variant_with_borders_of_its_own_keeps_the_shift() {
    // `inner` always follows `outer`, so its main style is the shifted one.
    let world = world(
        &format!(
            "{BOX}doc {{ leading: 0pt; }}\nouter {{ export-name: \"First\"; }}\n\
                  inner {{ border: 0.5pt solid #112233; padding: 5pt; export-name: \"Second\"; }}\n\
                  .far > paragraph {{ space-before: 15pt; }}\n"
        ),
        "#outer[A.]\n\n#inner[B.]\n\nText.\n\n#outer[C.]\n\n#inner[D.]\n\nText.\n\n\
         #outer(class: \"far\")[E.]\n\n#inner(class: \"far\")[F.]\n",
    );
    let (document, styles) = compile(&world);
    for (first, second) in [("A.", "B."), ("C.", "D."), ("E.", "F.")] {
        let end = |text| end_indent(paragraph(&document, &styles, text).1).unwrap();
        assert_eq!(end(second), end(first) + 1, "{second}");
    }
}

#[test]
fn a_shifted_narrow_frame_of_an_override_stands_apart() {
    let world = world(
        &format!("$blue: #0000ff;\n{BOX}outer {{ width: 50%; }}\n"),
        "#outer(override: (border-color: tok.blue))[One.]\n\n\
         #outer(override: (border-color: tok.blue))[Two.]\n",
    );
    let (document, styles) = compile(&world);
    let end = |text| end_indent(paragraph(&document, &styles, text).0).unwrap();
    assert_eq!(end("Two."), end("One.") + 1);
}

#[test]
fn a_narrower_block_that_breaks_a_frame_up_is_reported() {
    let styles = format!("{BOX}inner {{ width: 50%; }}\n");
    let world = world(&styles, "#outer[Text.\n\n#inner[More.]]\n");
    assert_eq!(lost(&world, "border"), ["border project.outer"]);
}

#[test]
fn frames_that_hold_nearly_the_same_space_say_the_same() {
    // A list's space after is a little larger than a paragraph's.
    let world = world(
        &format!(
            "{BOX}paragraph {{ space-before: 5pt; space-after: 5pt; }}\n\
                  list {{ space-after: 5.5pt; }}\nouter {{ export-name: \"Note\"; }}\n"
        ),
        "#outer[One.]\n\nText.\n\n#outer[Two.]\n\nText.\n\n#outer[Three.\n\n- Item.\n]\n",
    );
    let (document, styles) = compile(&world);
    let (_, item) = paragraph(&document, &styles, "Item.");
    assert!(!item.contains("w:pBdr"), "{item}");
}

#[test]
fn a_framed_box_on_a_grid_counts_its_space_once() {
    let sheet = |rest: &str| {
        format!(
            "page {{ baseline-grid: 14pt; }}\nparagraph {{ leading: 14pt; space-before: 4pt; \
                 space-after: 4pt; }}\n{rest}"
        )
    };
    let before = |sheet: &str, text: &str| -> u32 {
        let world = world(sheet, "Before.\n\n#outer[One.\n\nTwo.\n\nThree.]\n");
        let (document, styles) = compile(&world);
        let (own, style) = paragraph(&document, &styles, text);
        let of = |xml: &str| {
            Some(
                xml.split("w:before=\"")
                    .nth(1)?
                    .split('"')
                    .next()?
                    .parse()
                    .unwrap(),
            )
        };
        of(own).or_else(|| of(style)).unwrap_or(0)
    };
    // Between two of its paragraphs nothing of the frame stands, so they are
    // a grid line apart: 14pt with the 4pt space there.
    for text in ["Two.", "Three."] {
        assert_eq!(before(&sheet(BOX), text), 280, "{text}");
    }
    // A side that holds no space leaves it to the paragraph alone.
    let open = sheet("outer { border-left: 1pt solid #112233; padding: 5pt; }\n");
    assert_eq!(before(&open, "One."), 280);
}

#[test]
fn a_frame_that_starts_with_a_run_in_holds_its_space_once() {
    let world = world(
        &format!(
            "{BOX}paragraph {{ space-before: 6pt; space-after: 6pt; }}\n\
                  heading {{ display: run-in; space-before: 0pt; space-after: 0pt; }}\n"
        ),
        "#outer[\n= Head\n\nText.\n]\n",
    );
    let (document, styles) = compile(&world);
    let (own, style) = paragraph(&document, &styles, "Text.");
    let said = if own.contains("w:before") { own } else { style };
    assert!(!said.contains(r#"w:before="120""#), "{own} {style}");
}

/// The value of an attribute of the `w:spacing` a style's definition says.
fn spacing<'a>(style: &'a str, attribute: &str) -> Option<&'a str> {
    let rest = style.split("<w:spacing ").nth(1)?;
    let rest = rest[..rest.find("/>").unwrap()]
        .split(&format!("w:{attribute}=\""))
        .nth(1)?;
    Some(&rest[..rest.find('"').unwrap()])
}

/// The top and bottom `w:space` of a style's borders.
fn inner(style: &str) -> (&str, &str) {
    let space = |side| {
        let border = border(style, side).unwrap_or_else(|| panic!("{side}: {style}"));
        let rest = border.split("w:space=\"").nth(1).unwrap();
        &rest[..rest.find('"').unwrap()]
    };
    (space("top"), space("bottom"))
}

#[test]
fn framed_lines_are_a_multiple_of_the_fonts_single_spacing() {
    // At 20 pt, lines of Source Serif 4 are 37.4 pt high, which Word sets as
    // 27.4 pt at single spacing, and lines of STIX Two Text 30 pt, which it
    // sets as 25 pt.
    let world = world(
        &format!(
            "doc {{ font-size: 20pt; leading: 10pt; }}\n{BOX}\
             inner {{ border: 0.5pt solid #112233; padding: 5pt; font: \"STIX Two Text\"; }}\n"
        ),
        "Before.\n\n#outer[Serif.]\n\nBetween.\n\n#inner[Stix.]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    for text in ["Before.", "Between.", "After."] {
        let (_, style) = paragraph(&document, &styles, text);
        assert_ne!(spacing(style, "lineRule"), Some("auto"), "{text}: {style}");
    }
    for (text, line) in [("Serif.", "327"), ("Stix.", "288")] {
        let (_, style) = paragraph(&document, &styles, text);
        assert_eq!(spacing(style, "lineRule"), Some("auto"), "{style}");
        assert_eq!(spacing(style, "line"), Some(line), "{style}");
    }
}

#[test]
fn half_the_leading_stands_above_a_frames_text_and_outside_a_run_of_frames() {
    // The leading of 10 pt is all beyond single spacing, 5 pt on each side
    // of a line, of which a line in Word has none above in a frame and none
    // below outside one.
    let world = world(
        &format!(
            "doc {{ leading: 10pt; }}\nparagraph {{ space-before: 0pt; space-after: 0pt; }}\n\
             {BOX}outer {{ space-before: 8pt; space-after: 8pt; }}\n\
             .tight {{ padding: 2pt; }}\n.bar {{ border: none; border-left: 2pt solid #112233; }}\n"
        ),
        "Before.\n\n#outer[One.]\n\n#outer[Two.]\n\nAfter.\n\n\
         #outer(class: \"tight\")[Tight.]\n\nText.\n\n#outer(class: \"bar\")[Bar.]\n",
    );
    let (document, styles) = compile(&world);
    let style = |text| paragraph(&document, &styles, text).1;
    assert_eq!(inner(style("One.")), ("10", "0"));
    assert_eq!(inner(style("Two.")), ("10", "0"));
    // No more than the padding at the foot has.
    assert_eq!(inner(style("Tight.")), ("4", "0"));
    // The space between the two stays 8 pt.
    assert_eq!(spacing(style("One."), "before"), Some("260"));
    assert_eq!(spacing(style("One."), "after"), Some("160"));
    assert_eq!(spacing(style("Two."), "before"), Some("160"));
    assert_eq!(spacing(style("Two."), "after"), Some("60"));
    // A rule beside the text has no space above or below to move.
    assert!(border(style("Bar."), "bottom").unwrap().contains("nil"));
    assert_eq!(spacing(style("Bar."), "lineRule"), Some("auto"));
}

#[test]
fn lines_no_higher_than_single_spacing_and_formulas_keep_theirs() {
    let text = "Before.\n\n#outer[One.\n\n$ a = b $]\n\nAfter.\n";
    let (document, styles) = compile(&world(&format!("doc {{ leading: 0pt; }}\n{BOX}"), text));
    let (_, style) = paragraph(&document, &styles, "One.");
    assert_ne!(spacing(style, "lineRule"), Some("auto"), "{style}");
    let plain = inner(style);
    assert_eq!(plain.1, "5");
    // A display formula's paragraph has no line of text with leading.
    let (document, styles) = compile(&world(BOX, text));
    let (_, style) = paragraph(&document, &styles, "One.");
    assert_eq!(spacing(style, "lineRule"), Some("auto"), "{style}");
    let (_, formula) = paragraph(&document, &styles, "<m:oMathPara");
    assert_ne!(spacing(formula, "lineRule"), Some("auto"), "{formula}");
    // One frame around both: the same borders, half the leading of the text
    // above it, and the whole padding below the formula, which has none.
    assert_eq!(inner(style), inner(formula));
    let above = |space: (&str, &str)| space.0.parse::<u32>().unwrap();
    assert_eq!(above(inner(style)), above(plain) + 3);
    assert_eq!(inner(style).1, plain.1);
    // And the other way round.
    let text = "Before.\n\n#outer[$ a = b $\n\nOne.]\n\nAfter.\n";
    let (document, styles) = compile(&world(BOX, text));
    let (_, style) = paragraph(&document, &styles, "One.");
    let (document, styles) = compile(&world(&format!("doc {{ leading: 0pt; }}\n{BOX}"), text));
    let (_, flat) = paragraph(&document, &styles, "One.");
    assert_eq!(inner(style).0, inner(flat).0);
    let below = |space: (&str, &str)| space.1.parse::<u32>().unwrap();
    assert_eq!(below(inner(style)) + 3, below(inner(flat)));
}

#[test]
fn framed_lines_on_a_baseline_grid_stay_exact() {
    let world = world(
        &format!("page {{ baseline-grid: 14pt; }}\n{BOX}"),
        "Before.\n\n#outer[One.]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    // The same above as below: no line has leading to share out.
    assert!(!styles.contains(r#"w:lineRule="auto""#), "{styles}");
    assert!(!document.contains(r#"w:lineRule="auto""#), "{document}");
    assert_eq!(inner(paragraph(&document, &styles, "One.").1), ("10", "10"));
}

#[test]
fn an_override_that_frames_a_block_makes_no_style_for_its_lines() {
    let world = world(
        "paragraph { space-before: 0pt; space-after: 0pt; }\n",
        "#outer(override: (border: (0.5pt, \"solid\", rgb(\"#112233\")), padding: 5pt))[One.]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    let (one, _) = paragraph(&document, &styles, "One.");
    assert!(one.contains(r#"w:lineRule="auto""#), "{one}");
    assert!(one.contains("<w:pBdr>"), "{one}");
    assert!(!styles.contains(r#"w:lineRule="auto""#), "{styles}");
}

#[test]
fn a_rounded_box_between_text_and_a_frame_keeps_their_spaces() {
    let text = "Before.\n\n#inner[Round.]\n\n#outer[One.]\n";
    let rules = format!(
        "paragraph {{ space-before: 0pt; space-after: 0pt; }}\n{BOX}outer {{ space-before: 8pt; }}\n"
    );
    let round = "inner { border: 1pt solid #445566; border-radius: 6pt; padding: 6pt; }\n";
    let (document, styles) = compile(&world(&format!("{rules}{round}"), text));
    let (_, style) = paragraph(&document, &styles, "One.");
    assert_eq!(spacing(style, "before"), Some("160"), "{document}");
}

#[test]
fn dashed_and_dotted_borders_are_words_own() {
    let world = world(
        "outer { border: 1pt dashed #c0392b; padding: 4pt; }\n\
         inner { border-bottom: 2pt dotted; }\n\
         strong { border: 1pt dashed; }\n\
         outer.lines { rule-lines: 2; rule-stroke: 0.4pt dashed; border: none; }\n",
        "#outer[Boxed.]\n\n#inner[Ruled.]\n\n#outer(class: \"lines\")[Lines.]\n\nA *pill*.\n",
    );
    let (document, styles) = compile(&world);
    let (_, boxed) = paragraph(&document, &styles, "Boxed.");
    for side in ["top", "left", "bottom", "right"] {
        let border = border(boxed, side).unwrap();
        assert!(border.contains("w:val=\"dashed\" w:sz=\"8\""), "{border}");
    }
    let (_, ruled) = paragraph(&document, &styles, "Ruled.");
    let bottom = border(ruled, "bottom").unwrap();
    assert!(bottom.contains("w:val=\"dotted\" w:sz=\"16\""), "{bottom}");
    // Ruled lines, and the line between two of them.
    assert!(
        document.contains("<w:between w:val=\"dashed\""),
        "{document}"
    );
    // A run's border is solid, and only it is reported.
    assert_eq!(left_out(&world), ["border strong"]);
    for property in ["border-style", "rule-stroke"] {
        assert!(lost(&world, property).is_empty(), "{property}");
    }
}

#[test]
fn a_first_line_further_in_is_its_styles() {
    // D-1773-1: in the style where a rule sets it, on the paragraph where
    // content does; `Normal` itself, which pictures and rules take, has
    // none.
    let text = "= Title\n\nFirst.\n\nSecond.\n\n#outer[Boxed.\n\nMore boxed.]\n\n\
                #inner[Named.]\n\n#inner[Named too.]\n\n#inner(override: (indent: 0pt))[Flush.]\n";
    let world = world(
        &format!(
            "doc {{ indent: 12pt; }}\nheading, heading + paragraph {{ indent: 0pt; }}\n\
             inner {{ export-name: \"Note\"; }}\n{BOX}"
        ),
        text,
    );
    let (document, styles) = compile(&world);
    let normal = styles.find("w:styleId=\"Normal\"").unwrap();
    let normal = &styles[normal..normal + styles[normal..].find("</w:style>").unwrap()];
    assert_eq!(number(normal, "w:firstLine"), 0, "{normal}");
    for (text, want) in [
        ("First.", 0),
        ("Second.", 240),
        ("Boxed.", 240),
        ("More boxed.", 240),
        ("Named.", 240),
        ("Named too.", 240),
    ] {
        let (p, style) = paragraph(&document, &styles, text);
        assert!(!p.contains("w:firstLine"), "{p}");
        assert_eq!(number(style, "w:firstLine"), want, "{style}");
    }
    let (p, style) = paragraph(&document, &styles, "Flush.");
    assert!(style.contains("w:firstLine=\"240\""), "{style}");
    assert!(p.contains("w:firstLine=\"0\""), "{p}");
}

#[test]
fn a_deeper_paragraphs_first_line_keeps_its_indent_in_a_frame() {
    // Word stops the first tab at the indent of the lines below, and the
    // second at the first line's own place.
    let text = "#outer[Text.\n\n- One\n\n  More of one.\n]\n";
    let world = world(
        &format!("list {{ padding-start: 20pt; }}\nparagraph {{ indent: 12pt; }}\n{BOX}"),
        text,
    );
    assert_eq!(lost(&world, "border"), Vec::<String>::new());
    let (document, styles) = compile(&world);
    let (p, _) = paragraph(&document, &styles, "More of one.");
    let left = number(p, "w:left");
    assert_eq!(number(p, "w:hanging"), 400, "{p}");
    assert_eq!(leading_tabs(p), 2, "{p}");
    let stop = format!("<w:tab w:val=\"left\" w:pos=\"{}\"/>", left + 240);
    assert!(p.contains(&stop), "{p}");
}

#[test]
fn a_narrow_frames_deeper_first_line_moves_with_it() {
    let text = "#outer[Text.\n\n- One\n\n  More of one.\n]\n";
    let world = world(
        &format!(
            "list {{ padding-start: 20pt; }}\nparagraph {{ indent: 12pt; }}\n{BOX}\
             outer {{ width: 200pt; align: end; }}\n"
        ),
        text,
    );
    let (document, styles) = compile(&world);
    let (p, _) = paragraph(&document, &styles, "More of one.");
    let left = number(p, "w:left");
    assert!(left > 1000, "{p}");
    let stop = format!("<w:tab w:val=\"left\" w:pos=\"{}\"/>", left + 240);
    assert!(p.contains(&stop), "{p}");
}

#[test]
fn a_wide_picture_leaves_room_for_the_first_lines_indent() {
    let width = |indent: &str| {
        let mut world = world(
            &format!("doc {{ indent: {indent}; }}\n"),
            "#image(\"wide.svg\", alt: \"Wide\")\n",
        );
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="1000"><rect width="4000" height="1000"/></svg>"#;
        world.set_file("wide.svg", svg.to_vec()).unwrap();
        number(&compile(&world).0, " cx")
    };
    assert_eq!(width("0pt") - width("12pt"), 12 * 12_700);
}

#[test]
fn only_the_first_line_over_ruled_ones_is_moved() {
    let words = "alpha beta gamma delta epsilon zeta eta theta ".repeat(8);
    let answer = "outer { display: overlay; rule-lines: 8; rule-spacing: 8mm; }\n";
    for (indent, first) in [
        ("12pt", "w:firstLine=\"240\""),
        ("-12pt", "w:hanging=\"240\""),
    ] {
        let world = world(
            &format!("{answer}outer {{ indent: {indent}; }}\n"),
            &format!("#outer[Start {words}]\n"),
        );
        let (document, _) = compile(&world);
        let lines: Vec<&str> = (document.split("<w:p>"))
            .filter(|p| p.contains("alpha") || p.contains("eta"))
            .collect();
        assert!(lines.len() > 2, "{document}");
        assert!(lines[0].contains(first), "{}", lines[0]);
        for line in &lines[1..] {
            assert!(line.contains("w:firstLine=\"0\""), "{line}");
        }
    }
}

/// The `w:ind` in `xml`, as its left and right indents.
fn sides(xml: &str) -> Option<(i32, i32)> {
    let (_, rest) = xml.split_once("<w:ind ")?;
    let (tag, _) = rest.split_once("/>")?;
    let value = |name: &str| {
        tag.split_once(&format!("{name}=\""))
            .map_or(0, |(_, v)| v.split('"').next().unwrap().parse().unwrap())
    };
    Some((value("w:left"), value("w:right")))
}

/// The padding of a block without a border or a fill, outside lists, is the
/// indents of its paragraphs' styles (D-1752-1).
#[test]
fn padding_outside_a_frame_is_the_styles_indents() {
    let world = world(
        "outer { padding-start: 30pt; padding-end: 20pt; }\ninner { padding-start: 10pt; }\n",
        "Before.\n\n#outer[\nSet in.\n\n#inner[Further in.]\n\n$ F = m a $\n\n\
         #grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]\n]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    for (text, wanted) in [
        (">Before.<", None),
        (">Set in.<", Some((600, 400))),
        (">Further in.<", Some((800, 400))),
        ("<m:t xml:space=\"preserve\">F</m:t>", Some((600, 400))),
        (">After.<", None),
    ] {
        let (paragraph, style) = paragraph(&document, &styles, text);
        assert_eq!(sides(paragraph), None, "{text}: {paragraph}");
        assert_eq!(sides(style), wanted, "{text}: {style}");
    }
    assert!(
        document.contains(r#"<w:tblInd w:w="600" w:type="dxa"/>"#),
        "{document}"
    );
}

/// A framed block in a padded one stands in with it, its own border and
/// padding beyond (D-1752-1).
#[test]
fn a_frame_in_padding_stands_in_with_it() {
    let text = "#outer[#inner[Framed.]]\n\nBetween.\n\n#inner[At the margin.]\n";
    let world = world(
        "outer { padding-start: 30pt; padding-end: 20pt; }\n\
         inner { border: 0.5pt solid #112233; padding: 5pt; }\n",
        text,
    );
    let (document, styles) = compile(&world);
    let of = |text: &str| sides(paragraph(&document, &styles, text).1).unwrap();
    let (margin, framed) = (of(">At the margin.<"), of(">Framed.<"));
    assert_eq!(framed, (margin.0 + 600, margin.1 + 400), "{styles}");
}

/// Where every paragraph is in a padded block, `Normal` still holds what they
/// share, and their style only the indents (D-1752-1).
#[test]
fn normal_holds_what_padded_paragraphs_share() {
    let world = world(
        "outer { padding-start: 30pt; }\nparagraph { space-before: 7pt; }\n",
        "#outer[\nOne.\n\nTwo.\n\nThree.\n]\n",
    );
    let (document, styles) = compile(&world);
    let (_, style) = paragraph(&document, &styles, ">Two.<");
    assert_eq!(sides(style), Some((600, 0)), "{style}");
    assert!(!style.contains("<w:spacing "), "{style}");
    let normal = &styles[styles.find("w:styleId=\"Normal\"").unwrap()..];
    let normal = &normal[..normal.find("</w:style>").unwrap()];
    assert!(normal.contains("w:before=\"140\""), "{normal}");
}
