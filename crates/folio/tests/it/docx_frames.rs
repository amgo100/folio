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
    world.set_office_mode(folio::OfficeMode::MatchPdf);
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
    // with a tab to its place (D-1759-1): 20pt in, and the marker's gutter
    // of 15pt.
    let text = "#outer[Text.\n\n- One\n\n  More of one.\n\n  - Deep\n\n    \
                More of deep.\n]\n\n- Three\n\n  More of three.\n";
    let rules = format!("list {{ padding-start: 20pt; }}\n{BOX}");
    let world = world(&rules, text);
    assert_eq!(lost(&world, "border"), Vec::<String>::new());
    let (document, styles) = compile(&world);
    let edge = number(paragraph(&document, &styles, "Text.").1, "w:left");
    for (text, deep) in [("More of one.", 700), ("More of deep.", 1400)] {
        let (p, _) = paragraph(&document, &styles, text);
        assert_eq!(number(p, "w:hanging"), deep, "{p}");
        assert_eq!(number(p, "w:left"), edge + deep, "{p}");
        assert_eq!(leading_tabs(p), 1, "{p}");
    }
    // Without a frame there is nothing to join.
    let (p, _) = paragraph(&document, &styles, "More of three.");
    assert_eq!(
        (number(p, "w:left"), number(p, "w:hanging")),
        (700, 0),
        "{p}"
    );
    assert_eq!(leading_tabs(p), 0, "{p}");
}

#[test]
fn a_deeper_formula_hangs_in_words_frame_alone() {
    let rules = format!("list {{ padding-start: 20pt; }}\n{BOX}");
    let text = "Text.\n\n- One\n\n  More of one.\n\n  $ x = 1 $\n";
    // A table in it keeps the frame Word's. A formula hangs there too, but
    // a tab would make it inline.
    let table = format!("#outer[{text}\n#grid()[| a | b |]\n\nEnd.]\n");
    let (document, styles) = compile(&world(&rules, &table));
    let (p, _) = paragraph(&document, &styles, "<m:oMathPara");
    assert_eq!(number(p, "w:hanging"), 700, "{p}");
    assert_eq!(leading_tabs(p), 0, "{p}");
    // Shapes behind the text join no paragraphs, so none hangs.
    let (document, styles) = compile(&world(&rules, &format!("#outer[{text}]\n")));
    let edge = number(paragraph(&document, &styles, "Text.").1, "w:left");
    for text in ["More of one.", "<m:oMathPara"] {
        let (p, _) = paragraph(&document, &styles, text);
        assert_eq!(
            (number(p, "w:left"), number(p, "w:hanging")),
            (edge + 700, 0),
            "{p}"
        );
        assert_eq!(leading_tabs(p), 0, "{p}");
    }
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
        (700, 700),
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
fn lines_no_higher_than_single_spacing_and_formulas_have_none_to_share() {
    let text = "Before.\n\n#outer[One.\n\n$ a = b $]\n\nAfter.\n";
    let (document, styles) = compile(&world(&format!("doc {{ leading: 0pt; }}\n{BOX}"), text));
    let (_, style) = paragraph(&document, &styles, "One.");
    assert_ne!(spacing(style, "lineRule"), Some("auto"), "{style}");
    // A display formula's paragraph has no line of text with leading.
    let (document, styles) = compile(&world(BOX, text));
    let (_, style) = paragraph(&document, &styles, "One.");
    assert_eq!(spacing(style, "lineRule"), Some("auto"), "{style}");
    let (_, formula) = paragraph(&document, &styles, "<m:oMathPara");
    assert_eq!(spacing(formula, "lineRule"), Some("auto"), "{formula}");
    assert_eq!(spacing(formula, "line"), Some("240"), "{formula}");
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

/// A multiple would make a line with a fraction higher than Folio's
/// (D-1780-1): it adds the leading to it. The leading of 10 pt is all beyond
/// single spacing, 5 pt on each side of a line.
#[test]
fn a_framed_paragraph_with_a_fraction_keeps_its_lines() {
    let rules = format!(
        "doc {{ leading: 10pt; }}\nparagraph {{ space-before: 8pt; space-after: 8pt; }}\n{BOX}"
    );
    let text = "#outer[One $a / b$.\n\nTwo $a / b$.\n\nThree.\n\nFour.]\n";
    let (document, styles) = compile(&world(&rules, text));
    let style = |text| paragraph(&document, &styles, text).1;
    for text in ["One ", "Two "] {
        assert_ne!(spacing(style(text), "lineRule"), Some("auto"), "{text}");
    }
    for text in ["Three.", "Four."] {
        assert_eq!(spacing(style(text), "lineRule"), Some("auto"), "{text}");
    }
    let space = |before: &str, after: &str| {
        let (own, style) = paragraph(&document, &styles, before);
        let above = said(own, style, "after");
        let (own, style) = paragraph(&document, &styles, after);
        above.max(said(own, style, "before"))
    };
    // The frame is as high as Folio's.
    assert_eq!(space("One ", "Two "), 160);
    assert_eq!(space("Two ", "Three."), 160);
    assert_eq!(space("Three.", "Four."), 160);

    // The borders stand as far off as text's, so that a style says them once.
    for text in ["One ", "Two "] {
        assert_eq!(inner(style(text)), inner(style("Three.")), "{text}");
    }

    // A script is no higher than the text.
    let (document, styles) = compile(&world(&rules, "#outer[One $a^2$.]\n"));
    let (_, style) = paragraph(&document, &styles, "One ");
    assert_eq!(spacing(style, "lineRule"), Some("auto"), "{style}");
    // Word leaves the leading of a first line of text alone out of the
    // frame, and that of a last one belongs above the border.
    for text in ["One \\ two $a / b$.", "One $a / b$ \\ two."] {
        let (document, styles) = compile(&world(&rules, &format!("#outer[{text}]\n")));
        let (_, style) = paragraph(&document, &styles, "One");
        assert_eq!(spacing(style, "lineRule"), Some("auto"), "{style}");
    }
}

#[test]
fn ruled_lines_stand_as_far_below_a_fraction_as_below_text() {
    let rules = format!(
        "doc {{ leading: 10pt; }}\nparagraph {{ space-before: 8pt; space-after: 8pt; }}\n\
         {BOX}outer {{ rule-lines: 2; }}\n"
    );
    // What stands above and below the text's lines, from the edge of the box
    // to its ruled lines, in twentieths of a point.
    let spaces = |text: &str| {
        let (document, styles) = compile(&world(&rules, &format!("#outer[{text}]\n")));
        let (own, style) = paragraph(&document, &styles, "One");
        let held = border(style, "top").and_then(|b| b.split("w:space=\"").nth(1));
        let held: i64 = held.unwrap().split('"').next().unwrap().parse().unwrap();
        let first = held * 20 + said(own, style, "after");
        if !text.contains("Two") {
            return first;
        }
        let (own, style) = paragraph(&document, &styles, "Two");
        let between = said(own, style, "before").max(first - held * 20);
        held * 20 + between + said(own, style, "after")
    };
    // Whichever side of the text Word leaves the leading on.
    let text = spaces("One \\ two.");
    assert_eq!(text, 400);
    assert_eq!(spaces("One $a / b$ \\ two."), text);
    assert_eq!(spaces("One $a / b$."), text);
    // Less what a multiple of single spacing adds to a fraction's line.
    assert!(spaces("One \\ two $a / b$.") < text);
    let two = spaces("One.\n\nTwo.");
    assert_eq!(two, text + 160);
    assert_eq!(spaces("One.\n\nTwo $a / b$."), two);
    assert_eq!(spaces("One $a / b$.\n\nTwo."), two);
    assert_eq!(spaces("One.\n\nTwo \\ and $a / b$."), two);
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
    // The padding and the border, less the 3pt that Word leaves above the
    // formula itself (D-1780-1).
    assert!(
        strut.contains(r#"w:line="80" w:lineRule="exact""#),
        "{strut}"
    );
    assert!(
        strut.contains("<w:keepNext/>") && !strut.contains("<w:t"),
        "{strut}"
    );
    // Below the space before it and half the leading of the line above,
    // which stands above text but not above a frame (D-1763-1).
    assert_eq!(offsets(strut).unwrap().1, 200 + 65);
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
    // An empty paragraph holds the frame's, as Word would drop both at the top
    // of a page; the inner one's and half the leading stand below it.
    let rules = format!("{FILLED}inner {{ padding: 4pt; }}\n");
    let source = "#outer[#inner[One.]\n\n$ a = b $\n\nTwo.]\n";
    let (document, sheet) = compile(&world(&rules, source));
    let (strut, _) = paragraph(&document, &sheet, "wp:anchor");
    assert!(
        strut.contains(r#"w:line="140" w:lineRule="exact""#),
        "{strut}"
    );
    let (one, style) = paragraph(&document, &sheet, "One.");
    assert_eq!(said(one, style, "before"), 80 + 65, "{style}");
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
fn a_formula_alone_on_a_page_of_a_rounded_block_has_its_box_around_it() {
    // Thicker than a border of Word's, so drawn as shapes on both pages.
    let rules = "outer { border: 14pt solid #112233; border-radius: 16pt; padding: 12pt; }\n\
                 math { break-before: page; }\n";
    let text = "#outer[One.\n\n$ a = b $]\n\nAfter.\n";
    let (document, sheet) = compile(&world(rules, text));
    let (formula, _) = paragraph(&document, &sheet, "<m:oMathPara");
    assert!(!formula.contains("wp:anchor"), "{formula}");
    let (after, _) = paragraph(&document, &sheet, "After.");
    assert!(after.contains("outer backdrop"), "{after}");
    assert!(!after.contains("relativeFrom=\"column\""), "{after}");
    assert!(!after.contains("<wp:posOffset>-"), "{after}");
}

#[test]
fn a_formula_alone_in_a_column_of_its_frame_keeps_its_own_line() {
    let rules = format!("{FILLED}list {{ columns: 2; }}\nmath {{ break-before: column; }}\n");
    let text = "- #outer[One.\n\n$ a = b $]\n\n  After.\n";
    let (document, sheet) = compile(&world(&rules, text));
    let (formula, _) = paragraph(&document, &sheet, "<m:oMathPara");
    assert!(!formula.contains("wp:anchor"), "{formula}");
    let (after, _) = paragraph(&document, &sheet, "After.");
    assert!(after.contains("outer backdrop"), "{after}");
}

#[test]
fn a_formula_that_starts_a_frame_without_a_top_keeps_its_own_line() {
    let rules = "outer { border-left: 3pt solid #336699; padding: 0pt 0pt 0pt 8pt; }\n";
    let text = "Before.\n\n#outer[$ a = b $\n\nTwo.]\n";
    let (document, sheet) = compile(&world(rules, text));
    let (formula, _) = paragraph(&document, &sheet, "<m:oMathPara");
    assert!(!formula.contains("wp:anchor"), "{formula}");
    assert!(document.contains("outer backdrop"), "{document}");
}

#[test]
fn wide_padding_in_shapes_is_all_there() {
    let rules = "outer { background: #f3f5f8; padding: 45pt; }\n";
    let text = "#outer[One.\n\n$ a = b $\n\nTwo.]\n";
    let (document, sheet) = compile(&world(rules, text));
    for text in ["One.", "<m:oMathPara", "Two."] {
        let (own, style) = paragraph(&document, &sheet, text);
        let sides = (said(own, style, "left"), said(own, style, "right"));
        assert!(
            (895..=910).contains(&sides.0) && sides.0 == sides.1,
            "{sides:?}"
        );
    }
    let (strut, _) = paragraph(&document, &sheet, "wp:anchor");
    assert!(
        strut.contains(r#"w:line="900" w:lineRule="exact""#),
        "{strut}"
    );
    let (two, style) = paragraph(&document, &sheet, "Two.");
    assert!(said(two, style, "after") > 840, "{style}");
}

#[test]
fn ruled_lines_in_shapes_stay_inside_them() {
    let rules = format!("{FILLED}inner {{ rule-lines: 2; rule-spacing: 20pt; }}\n");
    let text = "#outer[One.\n\n$ a = b $\n\n#inner[Write.]\n\nTwo.]\n\n#inner[Write.]\n";
    let (document, sheet) = compile(&world(&rules, text));
    let ruled = ruled(&document);
    assert_eq!(ruled.len(), 4, "{ruled:?}");
    // Every other one ends a twentieth of a point earlier, or Word would
    // join them (D-1893-1).
    let mut sides: Vec<_> = ruled.iter().map(|p| set_in(&sheet, p)).collect();
    sides[..2].sort_unstable();
    sides[2..].sort_unstable();
    // Word draws each rule 1.5pt past its paragraph's ends (D-1924-1).
    assert_eq!(sides, [(170, 170), (170, 171), (30, 30), (30, 31)]);
}

/// How far in a paragraph starts and ends, by its style in `sheet` and what
/// it says itself.
fn set_in(sheet: &str, own: &str) -> (i64, i64) {
    let id = own.split("<w:pStyle w:val=\"").nth(1);
    let style = id.map_or("", |id| {
        let id = format!("w:styleId=\"{}\"", &id[..id.find('"').unwrap()]);
        let mut styles = sheet.split("<w:style ");
        styles.find(|s| s.contains(&id)).unwrap()
    });
    (said(own, style, "left"), said(own, style, "right"))
}

/// The paragraphs of ruled lines, in order.
fn ruled(document: &str) -> Vec<&str> {
    (document.split("<w:p>"))
        .filter_map(|p| p.split("</w:p>").next())
        .filter(|p| p.contains("<w:pBdr><w:bottom") && p.contains(r#"w:lineRule="exact""#))
        .collect()
}

/// An answer space of two ruled lines 20pt apart in a frame, 7pt inside it.
const LINES: &str = "outer { display: space; rule-lines: 2; rule-spacing: 20pt; }\n";

#[test]
fn shapes_frame_ruled_lines() {
    let world = world(
        &format!("{FILLED}{LINES}"),
        "Before.\n\n#outer[Yes.]\n\nAfter.\n",
    );
    let (document, sheet) = compile(&world);
    let lines = ruled(&document);
    assert_eq!(lines.len(), 2, "{document}");
    // The first is taller by the border and padding above it, which Word
    // keeps at the top of a page; the rule's own half point is off both.
    let height = |p: &str| said(p, "", "line");
    assert_eq!((height(lines[0]), height(lines[1])), (400 - 10 + 140, 390));
    let mut both = [set_in(&sheet, lines[0]), set_in(&sheet, lines[1])];
    both.sort_unstable();
    // Word draws each rule 1.5pt past its paragraph's ends (D-1924-1).
    assert_eq!(both, [(170, 170), (170, 171)]);
    // The shapes hang on the first.
    assert!(lines[0].contains("outer backdrop"), "{document}");
    assert!(!lines[1].contains("wp:anchor"), "{document}");
    // Below the last, the space outside, the border and the padding.
    let id = lines[1].split("<w:pStyle w:val=\"").nth(1).unwrap();
    let id = format!("w:styleId=\"{}\"", &id[..id.find('"').unwrap()]);
    let style = sheet.split("<w:style ").find(|s| s.contains(&id)).unwrap();
    let after = said(lines[1], style, "after");
    assert!((200 + 140 - 65..=200 + 140).contains(&after), "{style}");
    assert_eq!(left_out(&world), Vec::<String>::new());
    assert_eq!(from_pages(&world), ["outer"]);
}

/// The space after the text above ruled lines in a frame, by `rules`, whose
/// paragraph has 7pt after it.
fn space_above_lines(rules: &str) -> i64 {
    let rules = format!("{FILLED}{rules}paragraph {{ space-after: 7pt; }}\n");
    let (document, sheet) = compile(&world(&rules, "#outer[One.]\n\nAfter.\n"));
    let (one, style) = paragraph(&document, &sheet, "One.");
    // A style leaves out what it has from `Normal`.
    let normal = sheet
        .split("<w:style ")
        .find(|s| s.contains(r#"w:styleId="Normal""#));
    match style.contains(" w:after=") {
        true => said(one, style, "after"),
        false => said(one, normal.unwrap(), "after"),
    }
}

#[test]
fn shapes_frame_ruled_lines_below_text() {
    let rules = "outer { rule-lines: 2; rule-spacing: 20pt; }\n";
    let world = world(&format!("{FILLED}{rules}"), "#outer[One.]\n\nAfter.\n");
    let (document, sheet) = compile(&world);
    let (one, style) = paragraph(&document, &sheet, "One.");
    assert!(one.contains("outer backdrop"), "{one}");
    assert_eq!(said(one, style, "left"), 140);
    // Half the leading of its line, 3pt, is above it instead: with the space
    // of a paragraph, 7pt, so that the lines stand where layout has them.
    let apart = space_above_lines(rules);
    assert_eq!(apart, 140 - 60);
    // A frame of one side has nothing more above the text.
    let bar = "outer { border: none; border-left: 2pt solid #112233; background: none; \
               padding: 0pt 0pt 0pt 8pt; rule-lines: 2; rule-spacing: 20pt; }\n";
    assert_eq!(space_above_lines(bar), 140);
    let lines = ruled(&document);
    assert_eq!(lines.len(), 2, "{document}");
    for line in lines {
        assert_eq!(
            (set_in(&sheet, line).0, said(line, "", "line")),
            (140 + 30, 390)
        );
    }
    assert_eq!(left_out(&world), Vec::<String>::new());
}

#[test]
fn shapes_frame_the_ruled_lines_of_a_part() {
    let rules = "render outer { body: slot() box(\"Answer\"); }\n\
                 outer box { border: 1pt solid #112233; padding: 6pt; \
                 display: space; rule-lines: 2; rule-spacing: 20pt; }\n";
    let world = world(rules, "#outer[One.]\n\nAfter.\n");
    let (document, _) = compile(&world);
    let lines = ruled(&document);
    assert_eq!(lines.len(), 2, "{document}");
    assert!(lines[0].contains("wp:anchor"), "{document}");
    // As tall as the part, not the element: two lines, the border and the
    // padding.
    assert_eq!(heights(&document), [(40 + 14) * 12_700], "{document}");
    assert_eq!(left_out(&world), Vec::<String>::new());
}

/// How tall the shapes in the document are, in EMU.
fn heights(document: &str) -> Vec<i64> {
    let native = document.split("<mc:Choice ").skip(1);
    native.map(|c| attribute(c, "<wp:extent ", "cy")).collect()
}

/// An attribute of the first element that starts with `tag`.
fn attribute(xml: &str, tag: &str, name: &str) -> i64 {
    let rest = xml.split(tag).nth(1).unwrap();
    let rest = rest.split(&format!("{name}=\"")).nth(1).unwrap();
    rest[..rest.find('"').unwrap()].parse().unwrap()
}

#[test]
fn two_ruled_parts_have_each_a_frame_over_the_page() {
    let rules = "page { page-size: A5; }\n\
                 render outer { body: box(\"Working\") box(\"Answer\"); }\n\
                 outer box { border: 1pt solid #112233; padding: 6pt; space-after: 10pt; \
                 display: space; rule-lines: 30; rule-spacing: 20pt; rule-breakable: true; }\n";
    let world = world(rules, "#outer[One.]\n");
    let (document, _) = compile(&world);
    let lines = ruled(&document);
    assert_eq!(lines.len(), 60, "{document}");
    let on: Vec<usize> = (0..60)
        .filter(|&i| lines[i].contains("wp:anchor"))
        .collect();
    assert!(on.contains(&0) && on.contains(&30), "{on:?}");
    assert!(on.iter().filter(|&&i| i < 30).count() >= 2, "{on:?}");
    assert!(on.iter().filter(|&&i| i > 30).count() >= 1, "{on:?}");
    assert_eq!(left_out(&world), Vec::<String>::new());
}

#[test]
fn ruled_lines_around_a_float_do_not_join() {
    let rules = "inner, outer { display: space; rule-lines: 1; rule-spacing: 20pt; }\n\
                 outer { placement: top; }\n";
    let text = "One.\n\n#inner[A.]\n\n#outer[B.]\n\n#inner[C.]\n";
    let (document, _) = compile(&world(rules, text));
    // The float's own line stands in a text box of its own.
    let own: Vec<&str> = (ruled(&document).into_iter())
        .filter(|p| !p.contains("wps:txbx"))
        .collect();
    let ends: Vec<i64> = own.iter().map(|p| said(p, "", "right")).collect();
    assert!(ends.contains(&30) && ends.contains(&31), "{ends:?}");
}

#[test]
fn a_footnotes_ruled_line_leaves_the_bodys_apart() {
    let rules = "inner { display: space; rule-lines: 1; rule-spacing: 20pt; }\n";
    let text = "#inner[A.]\n\nOne#footnote[Note. #inner[B.]].\n\n#inner[C.]\n";
    let (document, _) = compile(&world(rules, text));
    let ends: Vec<i64> = (ruled(&document).iter())
        .map(|p| said(p, "", "right"))
        .collect();
    assert_eq!(ends, [30, 31], "{document}");
}

#[test]
fn a_table_with_ruled_lines_below_it_keeps_its_own_frame() {
    let rules = "render outer { header: \"Task\"; body: slot(); }\n\
                 outer { rule-lines: 2; rule-spacing: 20pt; }\n";
    let (document, _) = compile(&world(&format!("{FILLED}{rules}"), "#outer[One.]\n"));
    assert!(!document.contains("outer backdrop"), "{document}");
}

#[test]
fn a_float_beside_ruled_lines_takes_no_room_in_their_frame() {
    let rules = format!(
        "{FILLED}outer {{ rule-lines: 2; rule-spacing: 20pt; }}\ninner {{ placement: top; }}\n"
    );
    let (document, _) = compile(&world(&rules, "Before.\n\n#outer[#inner[Float.]]\n"));
    let lines = ruled(&document);
    assert_eq!(said(lines[0], "", "line"), 390 + 140, "{document}");
}

#[test]
fn blank_lines_in_a_frame_break_with_it() {
    let rules = format!(
        "page {{ page-size: A5; }}\n{FILLED}{LINES}\
         outer {{ rule-lines: 40; rule-breakable: true; rule-stroke: none; padding: 20pt; }}\n"
    );
    let ruled = rules.replace("rule-stroke: none;", "");
    // Where the shapes hang does not depend on the rules.
    let hung = |rules: &str| {
        let (document, _) = compile(&world(rules, "Before.\n\n#outer[Yes.]\n\nAfter.\n"));
        (document.split("</w:p>").enumerate())
            .filter(|(_, p)| p.contains("outer backdrop"))
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
    };
    assert!(hung(&rules).len() >= 2);
    assert_eq!(hung(&rules), hung(&ruled));
}

#[test]
fn neighbouring_ruled_lines_never_look_the_same_to_word() {
    // Word joins paragraphs with the same rule and indents, and draws the
    // rule between two above the lower one: past the space between two
    // blocks, or on the next page.
    let text = "#outer[A.]\n\n#outer[B.]\n\n#outer(class: \"bare\")[C.]\n\n\
                #outer(class: \"bare\")[D.]\n";
    let rules = format!("{FILLED}{LINES}outer.bare {{ border: none; padding: 0pt; }}\n");
    let (document, _) = compile(&world(&rules, text));
    let lines = ruled(&document);
    assert_eq!(lines.len(), 8, "{document}");
    for pair in lines.windows(2) {
        assert_ne!(
            said(pair[0], "", "right"),
            said(pair[1], "", "right"),
            "{pair:?}"
        );
    }
}

#[test]
fn a_frame_of_ruled_lines_goes_on_over_the_page_with_them() {
    let rules = format!(
        "page {{ page-size: A5; }}\n{FILLED}{LINES}\
         outer {{ rule-lines: 40; rule-breakable: true; }}\n"
    );
    let world = world(&rules, "Before.\n\n#outer[Yes.]\n\nAfter.\n");
    let (document, _) = compile(&world);
    let lines = ruled(&document);
    assert_eq!(lines.len(), 40, "{document}");
    // A slice on each page, each on a line of its own page.
    let on: Vec<usize> = (0..40)
        .filter(|&i| lines[i].contains("wp:anchor"))
        .collect();
    assert!(on.len() >= 2 && on[0] == 0, "{on:?}");
    for &i in &on[1..] {
        assert!(!lines[i].contains("<wp:posOffset>-"), "{}", lines[i]);
    }
    assert_eq!(left_out(&world), Vec::<String>::new());
}

#[test]
fn a_frame_that_breaks_the_page_stands_at_its_top() {
    // Word drops the space before a paragraph at the top of a page, also
    // where the paragraph breaks the page itself.
    let rules = format!("{FILLED}{LINES}outer {{ break-before: page; }}\n");
    let (document, sheet) = compile(&world(&rules, "Before.\n\n#outer[Yes.]\n"));
    assert!(
        document.contains("w:pageBreakBefore") || sheet.contains("w:pageBreakBefore"),
        "{document}"
    );
    assert_eq!(offsets(ruled(&document)[0]).unwrap().1, 0, "{document}");
}

#[test]
fn a_frame_of_ruled_lines_in_front_of_a_backdrop_is_reported() {
    let rules = "render inner { backdrop: path((0%, 0%), (100%, 100%)); \
                 body: slot(); }\n";
    let world = world(
        &format!("{FILLED}{LINES}{rules}"),
        "#inner[One.\n\n#outer[Yes.]\n\nTwo.]\n",
    );
    let (document, _) = compile(&world);
    assert!(document.contains("inner backdrop"), "{document}");
    assert!(!document.contains("outer backdrop"), "{document}");
    assert_eq!(
        left_out(&world),
        ["background project.outer", "border project.outer"]
    );
}

#[test]
fn a_frame_of_ruled_lines_in_a_cell_is_reported() {
    let world = world(
        &format!("{FILLED}{LINES}"),
        "#grid[\n| a | #outer[Yes.] |\n]\n",
    );
    let (document, _) = compile(&world);
    assert!(!document.contains("outer backdrop"), "{document}");
    assert!(
        left_out(&world).iter().any(|p| p.contains("border")),
        "{:?}",
        left_out(&world)
    );
}

#[test]
fn ruled_lines_in_a_narrow_frame_stay_inside_it() {
    let rules = "outer { border: 1pt solid #112233; padding: 6pt; }\n\
                 list { padding-start: 20pt; }\nouter.half { width: 50%; }\n\
                 inner { rule-lines: 1; rule-spacing: 20pt; }\n";
    let body = "[One.\n\n  $ a = b $\n\n  #inner[Write.]\n\n  Two.]";
    let text = format!("- Item\n\n  #outer(class: \"half\"){body}\n");
    let (document, sheet) = compile(&world(rules, &text));
    let (one, style) = paragraph(&document, &sheet, "One.");
    let ruled = (document.split("<w:p>")).find(|p| p.contains("<w:pBdr><w:bottom"));
    let ruled = ruled.unwrap();
    for side in ["left", "right"] {
        // Word draws the rule 1.5pt past them (D-1924-1).
        let text = said(one, style, side);
        assert_eq!(said(ruled, "", side), text + 30, "{ruled}");
    }
}

#[test]
fn a_formula_that_starts_a_frame_without_a_top_has_its_space_above_it() {
    let rules = "paragraph { space-before: 0pt; space-after: 0pt; }\n\
                 math { space-before: 10pt; space-after: 0pt; }\n\
                 outer { border-left: 3pt solid #336699; padding: 0pt 0pt 0pt 8pt; }\n";
    let (document, sheet) = compile(&world(rules, "Before.\n\n#outer[$ a = b $\n\nTwo.]\n"));
    let (formula, style) = paragraph(&document, &sheet, "<m:oMathPara");
    assert_eq!(said(formula, style, "before"), 0, "{style}");
    let (strut, style) = paragraph(&document, &sheet, "wp:anchor");
    assert!(said(strut, style, "before") >= 200, "{strut}{style}");
}

#[test]
fn no_white_line_is_drawn_over_a_tint_behind_the_frame() {
    let rules = "outer { border: 1pt solid #112233; padding: 6pt; template: tint; }\n\
                 render outer as tint { backdrop: shape(rect((2pt, 2pt), (50%, 50%))); \
                 body: slot(); }\nouter backdrop shape { fill: #ffeecc; }\n";
    let (document, sheet) = compile(&world(rules, "#outer[One.\n\n$ a = b $\n\nTwo.]\n"));
    assert!(document.contains("outer backdrop"), "{document}");
    let (_, style) = paragraph(&document, &sheet, "One.");
    assert!(!style.contains("FFFFFF"), "{style}");
}

#[test]
fn a_framed_column_set_keeps_words_frame() {
    let rules = format!("{FILLED}outer {{ columns: 2; }}\n");
    let world = world(&rules, "#outer[One.\n\n$ a = b $\n\nTwo.]\n");
    assert!(!compile(&world).0.contains("outer backdrop"));
}

#[test]
fn the_line_that_holds_text_off_shapes_counts_on_a_baseline_grid() {
    let rules = "page { baseline-grid: 12pt; }\n\
                 paragraph { space-before: 0pt; space-after: 0pt; leading: 12pt; }\n\
                 outer { border: 1pt solid #112233; padding: 6pt; }\n";
    let (document, sheet) = compile(&world(
        rules,
        "Before.\n\n#outer[One.\n\n$ a = b $\n\nTwo.]\n",
    ));
    let (one, style) = paragraph(&document, &sheet, "One.");
    let top = border(style, "top").unwrap();
    let space: i64 = top
        .split("w:space=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    // The held line is a quarter of a point.
    let above = said(one, style, "before") + space * 20 + 5;
    assert_eq!(above % 240, 0, "{one}{style}");
}

#[test]
fn a_frame_around_another_backdrop_stays_words() {
    let rules = format!(
        "{FILLED}inner {{ padding: 8pt; template: disc; }}\n\
         render inner as disc {{ backdrop: path((0%, 0%), (100%, 100%)); body: slot(); }}\n"
    );
    let text = "#outer[One.\n\n$ a = b $\n\n#inner[Text.]\n\nTwo.]\n";
    let world = world(&rules, text);
    let (document, _) = compile(&world);
    assert!(!document.contains("outer backdrop"), "{document}");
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

#[test]
fn an_equation_number_keeps_off_the_border_beside_it() {
    let number = |rules: &str| {
        let rules = format!("{FILLED}math {{ numbering: \"(1)\"; }}\n{rules}");
        let (document, _) = compile(&world(&rules, "#outer[One.\n\n$ a = b $]\n"));
        let row = document.split("<m:t xml:space=\"preserve\">)</m:t>").nth(1);
        let row = row.unwrap().split("</m:eqArr>").next().unwrap().to_owned();
        row.chars()
            .filter(|c| matches!(c, '\u{2003}' | '\u{a0}'))
            .collect::<String>()
    };
    // 7pt of padding and border, in the text's 10pt.
    assert_eq!(number(""), "\u{a0}\u{a0}\u{a0}");
    assert_eq!(number("outer { padding: 13pt; }\n"), "\u{2003}\u{a0}\u{a0}");
    // Word's own frame takes no more than it did.
    assert_eq!(number("outer { border: none; background: none; }\n"), "");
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
    assert_eq!(number(p, "w:hanging"), 700, "{p}");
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

#[test]
fn a_frame_in_a_table_s_cell_is_drawn_inside_it() {
    // #1884: the sides 2pt closer to the text in a cell than outside one,
    // and the text where it was.
    let world = world(
        "paragraph { space-before: 0pt; space-after: 0pt; }\n\
         outer { border: 0.5pt solid #112233; padding: 5pt; }\n\
         inner { border: 0.5pt solid #112233; padding: 1pt; }\n",
        "#outer[Outside.]\n\n#grid(column-tracks: (1fr,))[\n\
         #cell[#outer[Inside.]]\n#cell[#inner[Tight.]]\n]\n",
    );
    let (document, styles) = compile(&world);
    let sides = |text: &str, space: u32, indent: u32| {
        let (_, style) = paragraph(&document, &styles, text);
        for side in ["left", "right"] {
            let border = format!(
                r#"<w:{side} w:val="single" w:sz="4" w:space="{space}" w:color="112233"/>"#
            );
            assert!(style.contains(&border), "{text} {border}: {style}");
        }
        let indents = format!(r#"<w:ind w:left="{indent}" w:right="{indent}"/>"#);
        assert!(style.contains(&indents), "{text} {indents}: {style}");
    };
    sides("Outside.", 5, 110);
    sides("Inside.", 3, 110);
    // Padding of less than 2pt has the rest from the indents.
    sides("Tight.", 0, 50);
}

/// The distances of the frame of `text`'s style from the text above and
/// below it, in points.
fn distances(document: &str, styles: &str, text: &str) -> (u32, u32) {
    let (_, style) = paragraph(document, styles, text);
    let of = |side: &str| {
        let (_, rest) = style.split_once(&format!("<w:{side} w:val=")).unwrap();
        let (_, rest) = rest.split_once("w:space=\"").unwrap();
        rest.split('"').next().unwrap().parse().unwrap()
    };
    (of("top"), of("bottom"))
}

/// Layout drops the spaces at the top and foot of a grid's cell inside a
/// box too, so its frame holds none there (#1891), and holds the others.
#[test]
fn a_frame_at_a_cells_edge_holds_no_space_there() {
    let world = world(
        "paragraph { space-before: 6pt; space-after: 5pt; }\n\
         outer { border: 0.5pt solid #112233; padding: 4pt; }\n",
        "#outer[Outside.]\n\n#grid(column-tracks: (1fr,))[\n\
         #cell[#outer[Alone.]]\n\
         #cell[#outer[First.\n\nSecond.]]\n\
         #cell[Above.\n\n#outer[At the foot.]]\n\
         #cell[#outer[At the top.]\n\nBelow.]\n\
         #cell[Over.\n\n#outer[Between.]\n\nUnder.]\n]\n",
    );
    let (document, styles) = compile(&world);
    let (top, bottom) = distances(&document, &styles, "Outside.");
    for (text, above, below) in [
        ("Alone.", 6, 5),
        ("First.", 6, 5),
        ("Second.", 6, 5),
        ("At the foot.", 0, 5),
        ("At the top.", 6, 0),
        ("Between.", 0, 0),
    ] {
        let found = distances(&document, &styles, text);
        assert_eq!(found, (top - above, bottom - below), "{text}");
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
