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

#[test]
fn a_frame_a_deeper_paragraph_breaks_up_is_reported() {
    // Word starts a frame at its paragraph's own indent, so the second
    // paragraph of an item, below its text, has one of its own.
    let list = "#outer[Text.\n\n- One\n\n  More of one.\n\n- Two\n]\n";
    assert_eq!(lost(&world(BOX, list), "border"), ["border project.outer"]);
    let whole = "#outer[Text.\n\n- One\n- Two\n]\n";
    assert_eq!(lost(&world(BOX, whole), "border"), Vec::<String>::new());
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
    // A display formula's paragraph has no line of text with leading.
    let (document, styles) = compile(&world(BOX, text));
    let (_, style) = paragraph(&document, &styles, "One.");
    assert_eq!(spacing(style, "lineRule"), Some("auto"), "{style}");
    let (_, formula) = paragraph(&document, &styles, "<m:oMathPara");
    assert_ne!(spacing(formula, "lineRule"), Some("auto"), "{formula}");
    // Shapes draw the frame of the block that holds it.
    assert!(
        border(formula, "left").is_none_or(|b| b.contains("nil")),
        "{formula}"
    );
    // Half the leading of the text above it, and the whole border and padding
    // below the formula, which has none.
    let after = |text: &str, leading: &str, of: &str| {
        let rules = format!("doc {{ leading: {leading}; }}\n{FILLED}");
        let (document, styles) = compile(&world(&rules, text));
        let (own, style) = paragraph(&document, &styles, of);
        said(own, style, "after")
    };
    let text = "#outer[One.\n\n$ a = b $]\n";
    assert_eq!(after(text, "4pt", "<m:oMathPara"), 200 + 140);
    // And the other way round.
    let text = "#outer[$ a = b $\n\nOne.]\n";
    assert_eq!(after(text, "0pt", "One."), 200 + 140);
    assert!(after(text, "8pt", "One.") < 200 + 140);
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

/// What the anchored groups of `paragraph` are offset by, across and down,
/// in twentieths of a point.
fn offsets(paragraph: &str) -> Option<(i64, i64)> {
    let mut at = paragraph.split("<wp:posOffset>").skip(1).map(|rest| {
        let emu: i64 = rest[..rest.find('<').unwrap()].parse().unwrap();
        emu / 635
    });
    Some((at.next()?, at.next()?))
}

/// The `w:ind` or `w:spacing` attribute of a paragraph's own, else of its
/// style's.
fn said(own: &str, style: &str, attribute: &str) -> i64 {
    let value = |xml: &str| {
        let rest = xml.split(&format!(" w:{attribute}=\"")).nth(1)?;
        rest[..rest.find('"').unwrap()].parse().ok()
    };
    value(own).or_else(|| value(style)).unwrap_or(0)
}

/// The elements the export report says stand on Folio's pages.
fn from_pages(world: &World) -> Vec<String> {
    let key = folio::BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        target: Target::Docx,
        version: None,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    (reports[0].items.iter())
        .filter_map(|item| match &item.item {
            ReportItem::FromPages { element, .. } => Some(element.clone()),
            _ => None,
        })
        .collect()
}

const FILLED: &str = "paragraph, math { space-before: 0pt; space-after: 0pt; }\n\
                      outer { border: 1pt solid #112233; background: #f3f5f8; padding: 6pt; \
                      space-before: 10pt; space-after: 10pt; }\n";

#[test]
fn shapes_frame_a_block_that_holds_a_display_formula() {
    let world = world(
        FILLED,
        "Before.\n\n#outer[Plain.]\n\n#outer[One.\n\n$ a = b $\n\nTwo.]\n\nAfter.\n",
    );
    let (document, styles) = compile(&world);
    // Without a formula, Word's own frame.
    let (plain, style) = paragraph(&document, &styles, "Plain.");
    assert!(
        border(style, "left").is_some_and(|b| b.contains("112233")),
        "{style}"
    );
    assert_eq!(offsets(plain), None);
    // With one, no side but a line in the fill's colour that holds its text
    // off the top, set in by the border and padding, on a group of shapes.
    let (one, style) = paragraph(&document, &styles, "One.");
    assert!(
        !style.contains("112233") && !style.contains("F3F5F8\"/><w:spacing"),
        "{style}"
    );
    let top = border(style, "top").unwrap();
    assert!(
        top.contains("F3F5F8") && top.contains(r#"w:sz="2""#),
        "{style}"
    );
    assert_eq!(
        (said(one, style, "left"), said(one, style, "right")),
        (140, 140)
    );
    assert_eq!(offsets(one).unwrap().1, 0, "{one}");
    for text in ["<m:oMathPara", "Two."] {
        let (own, style) = paragraph(&document, &styles, text);
        assert!(
            !style.contains("w:val=\"single\"") && !own.contains("wp:anchor"),
            "{style}"
        );
        assert_eq!(said(own, style, "left"), 140);
    }
    // Below the last, the space outside, the padding and the border, less
    // half the leading of its line, 3pt that is above it instead, and of the
    // line after the block, which Word sets above that one's text (D-1763-1).
    let (two, style) = paragraph(&document, &styles, "Two.");
    assert_eq!(said(two, style, "after"), 200 + 140 - 60 - 65, "{style}");
    assert_eq!(left_out(&world), Vec::<String>::new());
    assert_eq!(from_pages(&world), ["outer"]);
}

#[test]
fn an_empty_paragraph_holds_the_padding_above_a_formula() {
    let text = "Before.\n\n#outer[$ a = b $\n\nOne.]\n\nAfter.\n";
    let (document, styles) = compile(&world(FILLED, text));
    // Word sets a formula on a line of its own only alone in its paragraph.
    let (formula, _) = paragraph(&document, &styles, "<m:oMathPara");
    assert!(!formula.contains("wp:anchor"), "{formula}");
    let (strut, _) = paragraph(&document, &styles, "wp:anchor");
    assert!(
        strut.contains(r#"w:line="140" w:lineRule="exact""#),
        "{strut}"
    );
    assert!(
        strut.contains("<w:keepNext/>") && !strut.contains("<w:t"),
        "{strut}"
    );
    // Below the space before it.
    assert_eq!(offsets(strut).unwrap().1, 200);
}

#[test]
fn shapes_and_text_stand_where_layout_sets_the_block() {
    let styles = format!("{FILLED}inner {{ padding: 4pt 30pt; }}\nouter.half {{ width: 50%; }}\n");
    let text = "#inner[#outer[One.\n\n$ a = b $\n\nTwo.]]\n\n\
                #outer[Three.\n\n$ c = d $\n\n#inner[Four.]\n\nFive.]\n\n\
                #outer(class: \"half\")[Six.\n\n$ e = f $]\n";
    let (document, sheet) = compile(&world(&styles, text));
    let left = |text: &str| {
        let (own, style) = paragraph(&document, &sheet, text);
        said(own, style, "left")
    };
    assert_eq!((left("One."), left("Two.")), (600 + 140, 600 + 140));
    assert_eq!((left("Three."), left("Six.")), (140, 140));
    let (one, _) = paragraph(&document, &sheet, "One.");
    let (three, _) = paragraph(&document, &sheet, "Three.");
    assert_eq!(offsets(one).unwrap().0 - offsets(three).unwrap().0, 600);
    // The padding of a block inside is in its paragraph's spaces.
    let (own, style) = paragraph(&document, &sheet, "Four.");
    assert_eq!(
        (said(own, style, "before"), said(own, style, "after")),
        (80, 80)
    );
    let (own, style) = paragraph(&document, &sheet, "Six.");
    assert!(said(own, style, "right") > 2000, "{own}");
}

/// How far below the top of the shapes the first paragraph's text starts,
/// `text`'s, in twentieths of a point, and the space after `last`.
fn insets(rules: &str, source: &str, text: &str, last: &str) -> (i64, i64) {
    let source = format!("Before.\n\n{source}\n\nAfter.\n");
    let (document, sheet) = compile(&world(&format!("{FILLED}{rules}"), &source));
    let own = document.split("Before.").nth(1).unwrap();
    assert!(own.contains(text), "{own}");
    // Its own style, not that of a paragraph in a text box in it.
    let id = own.split("<w:pStyle w:val=\"").nth(1).unwrap();
    let id = format!("w:styleId=\"{}\"", &id[..id.find('"').unwrap()]);
    let style = sheet.split("<w:style ").find(|s| s.contains(&id)).unwrap();
    let before = said("", style, "before");
    let (end, end_style) = paragraph(&document, &sheet, last);
    let after = said(end, end_style, "after");
    // Not a float's text box, which can be anchored there too.
    let group = own
        .split("<wp:anchor ")
        .find(|a| a.contains("outer backdrop"));
    (before - offsets(group.expect(own)).unwrap().1, after)
}

#[test]
fn padding_inside_a_framed_block_does_not_move_its_shapes() {
    let plain = insets("", "#outer[One.\n\n$ a = b $\n\nTwo.]", "One.", "Two.");
    let rules = "inner { padding: 4pt; }\n";
    let source = "#outer[#inner[One.]\n\n$ a = b $\n\nTwo.]";
    let inner = insets(rules, source, "One.", "Two.");
    assert_eq!(inner, (plain.0 + 80, plain.1));
}

#[test]
fn a_formula_alone_on_a_page_of_its_frame_keeps_its_own_line() {
    let rules = format!("{FILLED}math {{ break-before: page; }}\n");
    let text = "#outer[One.\n\n$ a = b $]\n\nAfter.\n";
    let (document, sheet) = compile(&world(&rules, text));
    let (formula, _) = paragraph(&document, &sheet, "<m:oMathPara");
    assert!(!formula.contains("wp:anchor"), "{formula}");
    let (after, _) = paragraph(&document, &sheet, "After.");
    assert!(after.contains("outer backdrop"), "{after}");
    assert!(
        after.contains("<wp:positionV relativeFrom=\"margin\"><wp:posOffset>0<"),
        "{after}"
    );
}

#[test]
fn a_float_at_the_edge_of_a_framed_block_takes_no_padding() {
    let plain = insets("", "#outer[One.\n\n$ a = b $\n\nTwo.]", "One.", "Two.");
    let rules = "figure { placement: top; }\n";
    let figure = "#figure(caption: [Seen.])[Drawn.]";
    let last = format!("#outer[One.\n\n$ a = b $\n\nTwo.\n\n{figure}]");
    assert_eq!(insets(rules, &last, "One.", "Two."), plain);
    let first = format!("#outer[{figure}\n\nOne.\n\n$ a = b $\n\nTwo.]");
    assert_eq!(insets(rules, &first, "One.", "Two."), plain);
}

#[test]
fn a_framed_block_that_starts_with_a_run_in_heading_keeps_its_padding() {
    let rules = "heading { display: run-in; space-before: 0pt; space-after: 0pt; }\n";
    let source = "Before.\n\n#outer[\n= Head\n\nText.\n\n$ a = b $\n\nTwo.]\n";
    let (document, sheet) = compile(&world(&format!("{FILLED}{rules}"), source));
    let (own, style) = paragraph(&document, &sheet, "Text.");
    let whole = format!("{own}{style}");
    assert!(
        whole.contains("<w:top w:val=\"single\" w:sz=\"2\""),
        "{whole}"
    );
    let (head, _) = paragraph(&document, &sheet, "Head");
    let before = said(own, style, "before");
    let plain = insets("", "#outer[One.\n\n$ a = b $\n\nTwo.]", "One.", "Two.");
    assert_eq!(before - offsets(head).unwrap().1, plain.0, "{head}");
}

#[test]
fn a_frame_with_a_table_or_a_template_at_its_edge_stays_words() {
    for (rules, body) in [
        ("outer { width: 50%; }\n", "#grid[\n| a | b |\n]\n\nTwo."),
        (
            "render inner { header: strong(\"T\"); body: slot(); }\n",
            "#inner[Two.]",
        ),
    ] {
        let source = format!("#outer[One.\n\n$ a = b $\n\n{body}]\n");
        let (document, sheet) = compile(&world(&format!("{FILLED}{rules}"), &source));
        let (own, style) = paragraph(&document, &sheet, "One.");
        assert!(
            border(style, "left").is_some_and(|b| b.contains("single")),
            "{style}"
        );
        assert_eq!(offsets(own), None, "{own}");
    }
}

#[test]
fn a_formula_in_a_frame_word_keeps_is_reported() {
    // Word anchors no drawing in a table's cell, and a table at the end takes
    // no padding.
    for text in [
        "#grid()[| #outer[One. $ a = b $] | x |]\n",
        "#outer[One.\n\n$ a = b $\n\n#grid()[| a | b |]]\n",
    ] {
        let world = world(FILLED, text);
        let (document, _) = compile(&world);
        assert!(!document.contains("wp:anchor"), "{text}");
        assert!(
            left_out(&world).contains(&"border project.outer".to_owned()),
            "{text}"
        );
        assert_eq!(from_pages(&world), Vec::<String>::new());
    }
}
