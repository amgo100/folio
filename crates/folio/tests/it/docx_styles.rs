//! The DOCX style mapping of paragraphs without an export name (SPEC
//! §11.2, D-988-1): they are the group of `Normal`, whose most common
//! signature `Normal` holds and whose other signatures are styles
//! `Normal 2`, … based on it; the paragraph formatting of the blocks
//! around a paragraph, an exported one's or not, reaches its signature;
//! and `break-before: page` is a page break before the block's first
//! paragraph (#991).

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The document's and the styles' XML, and the build's diagnostics.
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
        let mut data = String::new();
        file.read_to_string(&mut data).unwrap();
        data
    };
    let document = read("word/document.xml");
    let styles = read("word/styles.xml");
    (document, styles, messages)
}

/// The `w:style` element of a style id in `styles.xml`.
fn style<'a>(styles: &'a str, id: &str) -> &'a str {
    let start = styles
        .find(&format!(r#"w:styleId="{id}""#))
        .unwrap_or_else(|| panic!("no style {id}: {styles}"));
    let end = start + styles[start..].find("</w:style>").expect("a closed style");
    &styles[start..end]
}

/// The body's paragraphs, each its style id and its XML.
fn paragraphs(document: &str) -> Vec<(&str, &str)> {
    document
        .split("<w:p>")
        .skip(1)
        .map(|p| {
            let p = p.split("</w:p>").next().unwrap_or(p);
            let id = p
                .split_once(r#"<w:pStyle w:val=""#)
                .and_then(|(_, rest)| rest.split_once('"'))
                .map_or("Normal", |(id, _)| id);
            (id, p)
        })
        .collect()
}

/// The style id of the paragraph that holds `text`.
fn style_of<'a>(document: &'a str, text: &str) -> &'a str {
    paragraphs(document)
        .into_iter()
        .find(|(_, p)| p.contains(text))
        .unwrap_or_else(|| panic!("no paragraph {text}: {document}"))
        .0
}

#[test]
fn plain_paragraphs_take_their_formatting_from_normal() {
    let world = world(
        "",
        "First paragraph.\n\nSecond paragraph.\n\nThird paragraph.\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // `Normal` is a style of its own, the first, with the base
    // stylesheet's space around paragraphs: 0.5em of 10pt is 100
    // twentieths of a point.
    let normal = style(&styles, "Normal");
    assert!(
        styles.contains(r#"w:default="1" w:styleId="Normal""#),
        "{styles}"
    );
    assert!(
        normal.contains(r#"<w:spacing w:before="100" w:after="100"/>"#),
        "{normal}"
    );
    assert!(!normal.contains("w:basedOn"), "{normal}");
    assert_eq!(styles.matches(r#"w:styleId="Normal""#).count(), 1);
    assert!(
        styles.find(r#"w:styleId="Normal""#) < styles.find(r#"w:styleId="DefaultParagraphFont""#)
    );
    // The paragraphs say nothing of their own.
    assert!(!document.contains("<w:pPr>"), "{document}");
    assert!(!document.contains("<w:rPr>"), "{document}");
}

#[test]
fn other_signatures_of_plain_text_are_styles_based_on_normal() {
    let world = world("", "One.\n\nTwo.\n\n#figure[Centred.]\n\nThree.\n");
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(style_of(&document, "One."), "Normal");
    assert_eq!(style_of(&document, "Centred."), "Normal2");
    let variant = style(&styles, "Normal2");
    assert!(
        variant.contains(r#"<w:name w:val="Normal 2"/>"#),
        "{variant}"
    );
    assert!(
        variant.contains(r#"<w:basedOn w:val="Normal"/>"#),
        "{variant}"
    );
    // The figure's centring and its 1em of space, which the paragraph in
    // it would lose in `Normal`.
    assert!(variant.contains(r#"<w:jc w:val="center"/>"#), "{variant}");
    assert!(
        variant.contains(r#"<w:spacing w:before="200" w:after="200"/>"#),
        "{variant}"
    );
    // Only what differs from `Normal`.
    assert!(!variant.contains("<w:rPr>"), "{variant}");
    assert!(!document.contains("<w:jc"), "{document}");
}

#[test]
fn an_inner_block_without_an_export_name_makes_a_variant() {
    let world = world(
        "figure.box { export-name: \"Box\"; align: start; justify: false; }\n\
         figure.box figure { space-before: 18pt; }\n",
        "#figure(class: \"box\")[\nIntro.\n\n#figure[Inner.]\n\nOutro.\n]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(style_of(&document, "Intro."), "Box");
    // The box's space after is its last paragraph's alone (#994).
    assert_eq!(style_of(&document, "Outro."), "Box3");
    let last = style(&styles, "Box3");
    assert!(last.contains(r#"<w:basedOn w:val="Box"/>"#), "{last}");
    assert!(last.contains(r#"w:after="200""#), "{last}");
    // The inner figure's centring and space are a variant of its exported
    // block's style.
    assert_eq!(style_of(&document, "Inner."), "Box2");
    let variant = style(&styles, "Box2");
    assert!(variant.contains(r#"<w:basedOn w:val="Box"/>"#), "{variant}");
    assert!(variant.contains(r#"<w:jc w:val="center"/>"#), "{variant}");
    assert!(variant.contains(r#"w:before="360""#), "{variant}");
    // The exported style is based on `Normal`, recording what differs.
    let main = style(&styles, "Box");
    assert!(main.contains(r#"<w:basedOn w:val="Normal"/>"#), "{main}");
    assert!(main.contains(r#"<w:jc w:val="left"/>"#), "{main}");
    assert!(!document.contains("<w:jc"), "{document}");
    assert!(!document.contains("<w:spacing"), "{document}");
}

#[test]
fn the_export_name_normal_is_normal() {
    let world = world(
        "figure { export-name: \"normal\"; }\n",
        "Text.\n\n#figure[In a figure.]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(style_of(&document, "Text."), "Normal");
    assert_eq!(style_of(&document, "In a figure."), "Normal2");
    assert!(!styles.contains(r#"w:val="normal""#), "{styles}");
}

#[test]
fn ruled_lines_take_no_space_from_normal() {
    let world = world(
        "figure.answer { display: space; rule-lines: 2; rule-spacing: 10mm; }\n",
        "Explain.\n\n#figure(class: \"answer\")[Because.]\n\nMore.\n",
    );
    let (document, styles, _) = compile(&world);
    let lines: Vec<(&str, &str)> = paragraphs(&document)
        .into_iter()
        .filter(|(_, p)| p.contains("w:pBdr"))
        .collect();
    assert_eq!(lines.len(), 2, "{document}");
    for (id, p) in &lines {
        assert!(id.starts_with("Normal") && *id != "Normal", "{p}");
        assert!(
            p.contains(r#"<w:spacing w:line="557" w:lineRule="exact"/>"#),
            "{p}"
        );
    }
    // Plain text is still `Normal`: the lines do not count towards it.
    assert_eq!(style_of(&document, "Explain."), "Normal");
    assert_eq!(style_of(&document, "More."), "Normal");
    // Only the space the answer's block puts before and after it (1em of
    // 10pt), on its first line and its last (#994, #997).
    let first = style(&styles, lines[0].0);
    assert!(
        first.contains(r#"<w:spacing w:before="200" w:after="0"/>"#),
        "{first}"
    );
    let last = style(&styles, lines[1].0);
    assert!(
        last.contains(r#"<w:spacing w:before="0" w:after="200"/>"#),
        "{last}"
    );
}

/// Whether the paragraph that holds `text` starts a page, by its style or
/// its own formatting.
fn breaks(document: &str, styles: &str, text: &str) -> bool {
    let (id, p) = paragraphs(document)
        .into_iter()
        .find(|(_, p)| p.contains(text))
        .unwrap_or_else(|| panic!("no paragraph {text}: {document}"));
    let said = |xml: &str| {
        if xml.contains(r#"<w:pageBreakBefore w:val="0"/>"#) {
            Some(false)
        } else if xml.contains("<w:pageBreakBefore/>") {
            Some(true)
        } else {
            None
        }
    };
    if let Some(own) = said(p) {
        return own;
    }
    // Up the style's `basedOn` chain.
    let mut at = Some(id.to_owned());
    while let Some(id) = at {
        let s = style(styles, &id);
        if let Some(by_style) = said(s) {
            return by_style;
        }
        at = s
            .split_once(r#"<w:basedOn w:val=""#)
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(id, _)| id.to_owned());
    }
    false
}

#[test]
fn a_page_break_goes_before_the_first_paragraph_of_its_block() {
    let world = world(
        "figure.part { break-before: page; }\n",
        "Before.\n\n#figure(class: \"part\")[\nFirst.\n\nSecond.\n]\n\nAfter.\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(breaks(&document, &styles, "First."), "{document}\n{styles}");
    for text in ["Before.", "Second.", "After."] {
        assert!(!breaks(&document, &styles, text), "{text}: {styles}");
    }
    // In a style, not as direct formatting.
    assert!(!document.contains("pageBreakBefore"), "{document}");
}

#[test]
fn an_exported_block_s_page_break_is_a_variant_of_its_style() {
    let world = world(
        "figure.part { export-name: \"Part\"; break-before: page; space-before: 0pt; \
         space-after: 0pt; }\n",
        "Intro.\n\n#figure(class: \"part\")[One.\n\nTwo.\n\nThree.]\n\n\
         #figure(class: \"part\")[Four.\n\nFive.]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The first paragraph of each part starts a page; the rest, the most
    // common, are the main style.
    assert_eq!(style_of(&document, "Two."), "Part");
    assert_eq!(style_of(&document, "One."), "Part2");
    assert_eq!(style_of(&document, "Four."), "Part2");
    let variant = style(&styles, "Part2");
    assert!(
        variant.contains(r#"<w:basedOn w:val="Part"/>"#),
        "{variant}"
    );
    assert!(variant.contains("<w:pageBreakBefore/>"), "{variant}");
    assert!(!style(&styles, "Part").contains("pageBreakBefore"));
    assert!(!document.contains("pageBreakBefore"), "{document}");
}

#[test]
fn no_page_break_where_a_section_starts_the_page() {
    let world = world(
        "page.landscape { page-size: A5 landscape; }\n\
         figure.wide { break-before: page(landscape); }\n\
         figure.odd { break-before: odd-page; }\n\
         figure.part { break-before: page; }\n",
        "#figure(class: \"part\")[At the start.]\n\n\
         Text.\n\n\
         #figure(class: \"wide\")[#figure(class: \"part\")[In a wide page.]]\n\n\
         #figure(class: \"part\")[After the wide page.]\n\n\
         #figure(class: \"odd\")[#figure(class: \"part\")[On an odd page.]]\n\n\
         #figure(class: \"part\")[On a page of its own.]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    for text in [
        // The document's first page.
        "At the start.",
        // A section of a named master.
        "In a wide page.",
        // The section of the master before, after a named master's block.
        "After the wide page.",
        // A section on an odd page.
        "On an odd page.",
    ] {
        assert!(!breaks(&document, &styles, text), "{text}: {document}");
    }
    assert!(breaks(&document, &styles, "On a page of its own."));
    // The sections are #980's: two masters' and the odd page's.
    assert_eq!(document.matches("<w:sectPr>").count(), 4, "{document}");
}

#[test]
fn a_content_override_s_page_break_is_direct() {
    let world = world(
        "",
        "One.\n\n#figure(override: (break-before: \"page\"))[Two.]\n\nThree.\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(style_of(&document, "Two."), "Normal2");
    let (_, two) = paragraphs(&document)
        .into_iter()
        .find(|(_, p)| p.contains("Two."))
        .unwrap();
    assert!(two.contains("<w:pageBreakBefore/>"), "{two}");
    assert!(!styles.contains("pageBreakBefore"), "{styles}");
}

#[test]
fn a_grid_s_page_break_goes_before_its_table() {
    let world = world(
        "grid { break-before: page; }\n",
        "Before.\n\n#grid(column-tracks: (auto, auto))[\n| a | b |\n| c | d |\n]\n",
    );
    let (document, styles, _) = compile(&world);
    // An empty paragraph as low as Word sets one, outside the table, where
    // Word honours the break (#997).
    let (before, _) = document.split_once("<w:tbl>").expect("a table");
    let last = before.rsplit("<w:p>").next().unwrap_or_default();
    assert!(last.contains("<w:pageBreakBefore/>"), "{document}");
    assert!(last.contains(r#"w:line="20""#), "{last}");
    assert!(!last.contains("<w:t"), "{last}");
    for cell in [">a<", ">b<"] {
        assert!(!breaks(&document, &styles, cell), "{document}");
    }
}

#[test]
fn normal_does_not_start_a_page_where_most_plain_paragraphs_do() {
    let world = world(
        "figure.part { break-before: page; }\n",
        "Intro.\n\n#figure(class: \"part\")[One.]\n\n#figure(class: \"part\")[Two.]\n\n\
         #figure(class: \"part\")[Three.]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(
        !style(&styles, "Normal").contains("pageBreakBefore"),
        "{styles}"
    );
    for text in ["One.", "Two.", "Three."] {
        assert!(breaks(&document, &styles, text), "{text}: {styles}");
    }
    assert!(!breaks(&document, &styles, "Intro."));
}

/// The first paragraph that holds `xml`, with its style id.
fn paragraph_with<'a>(document: &'a str, xml: &str) -> (&'a str, &'a str) {
    paragraphs(document)
        .into_iter()
        .find(|(_, p)| p.contains(xml))
        .unwrap_or_else(|| panic!("no paragraph with {xml}: {document}"))
}

/// The space before and after (in twentieths of a point) that a
/// paragraph's style gives it, up its `basedOn` chain.
fn spaces(styles: &str, id: &str) -> (u32, u32) {
    let find = |name: &str| {
        let mut at = Some(id.to_owned());
        while let Some(id) = at {
            let s = style(styles, &id);
            if let Some(found) = s
                .split_once(&format!(r#" w:{name}=""#))
                .and_then(|(_, rest)| rest.split_once('"'))
                .and_then(|(n, _)| n.parse().ok())
            {
                return found;
            }
            at = s
                .split_once(r#"<w:basedOn w:val=""#)
                .and_then(|(_, rest)| rest.split_once('"'))
                .map(|(id, _)| id.to_owned());
        }
        0
    };
    (find("before"), find("after"))
}

#[test]
fn a_block_s_spaces_stand_around_it() {
    let world = world(
        "figure.ex { export-name: \"Example\"; space-before: 8pt; space-after: 8pt; }\n\
         paragraph { space-before: 0pt; space-after: 3pt; }\n",
        "#figure(class: \"ex\")[One.\n\nTwo.\n\nThree.]\n\n\
         #figure(class: \"ex\")[Four.\n\nFive.\n\nSix.]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The block's 8pt before its first paragraph and after its last; the
    // paragraphs inside keep their own 3pt after (#994).
    let expected = [
        ("One.", (160, 60)),
        ("Two.", (0, 60)),
        ("Three.", (0, 160)),
        ("Four.", (160, 60)),
        ("Five.", (0, 60)),
        ("Six.", (0, 160)),
    ];
    for (text, spaced) in expected {
        let (id, _) = paragraph_with(&document, text);
        assert!(id.starts_with("Example"), "{text}: {id}");
        assert_eq!(spaces(&styles, id), spaced, "{text}: {styles}");
    }
    // Styles, not direct formatting.
    assert!(!document.contains("<w:spacing"), "{document}");
}

#[test]
fn a_framed_block_s_spaces_keep_one_frame() {
    let world = world(
        "note > box { border: 0.5pt solid #000000; background: #f2f2f2; }\n\
         note { space-before: 8pt; space-after: 8pt; }\n\
         paragraph { space-before: 0pt; space-after: 3pt; }\n\
         render note { body: box(slot()); }\n",
        "#element note() {\n  kind: block\n  body: blocks\n}\n\n\
         Before.\n\n#note[One.\n\nTwo.\n\nThree.]\n\nAfter.\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The first and last paragraphs are variants for their spaces, and
    // every paragraph of the note has the same frame, which Word groups
    // them into.
    let frame = |id: &str| {
        let mut at = Some(id.to_owned());
        while let Some(id) = at {
            let s = style(&styles, &id);
            if let Some((_, rest)) = s.split_once("<w:pBdr>") {
                return rest.split_once("</w:pBdr>").unwrap().0.to_owned();
            }
            at = s
                .split_once(r#"<w:basedOn w:val=""#)
                .and_then(|(_, rest)| rest.split_once('"'))
                .map(|(id, _)| id.to_owned());
        }
        String::new()
    };
    let ids: Vec<&str> = ["One.", "Two.", "Three."]
        .iter()
        .map(|t| paragraph_with(&document, t).0)
        .collect();
    assert!(!frame(ids[0]).is_empty(), "{styles}");
    assert!(ids.iter().all(|id| frame(id) == frame(ids[0])), "{styles}");
    // With half the leading beside them, 65 twips, as Folio has it (D-1763-1).
    assert_eq!(spaces(&styles, ids[0]).0, 160 + 65, "{styles}");
    assert_eq!(spaces(&styles, ids[1]), (0, 60), "{styles}");
    assert_eq!(spaces(&styles, ids[2]).1, 160 - 65, "{styles}");
    assert!(!document.contains("<w:pBdr>"), "{document}");
}

#[test]
fn a_table_s_spaces_go_on_the_paragraphs_beside_it() {
    let world = world(
        "grid { space-before: 12pt; space-after: 9pt; }\n\
         paragraph { space-before: 0pt; space-after: 3pt; }\n",
        "Before.\n\n#grid(column-tracks: (auto, auto))[\n| a | b |\n]\n\nAfter.\n",
    );
    let (document, styles, _) = compile(&world);
    // Word has no space around a table: the paragraph before it ends with
    // the greater of its space after and the table's before, and the one
    // after it starts with the table's space after (#994).
    let (before, _) = paragraph_with(&document, "Before.");
    assert_eq!(spaces(&styles, before), (0, 240), "{styles}");
    let (after, _) = paragraph_with(&document, "After.");
    assert_eq!(spaces(&styles, after), (180, 60), "{styles}");
    // Not in the cells.
    let (cell, _) = paragraph_with(&document, ">a<");
    assert_eq!(spaces(&styles, cell).0, 0, "{styles}");
}

#[test]
fn a_page_break_goes_before_a_display_formula_or_ruled_lines() {
    let world = world(
        "figure.part { break-before: page; }\n\
         figure.answer { display: space; rule-lines: 2; break-before: page; }\n",
        "Before.\n\n#figure(class: \"part\")[\n$ x = 1 $\n\nAfter the formula.\n]\n\n\
         #figure(class: \"answer\")[Hidden.]\n",
    );
    let (document, styles, _) = compile(&world);
    // The formula's paragraph is the block's first, in the block's style:
    // it takes the break, the text after it does not (#997).
    let (id, formula) = paragraph_with(&document, "<m:oMathPara ");
    assert!(breaks(&document, &styles, "<m:oMathPara "), "{formula}");
    assert_ne!(id, "Normal", "{formula}");
    assert!(!breaks(&document, &styles, "After the formula."));
    // The first ruled line takes the answer's break, the second not.
    let lines: Vec<(&str, &str)> = paragraphs(&document)
        .into_iter()
        .filter(|(_, p)| p.contains("w:pBdr"))
        .collect();
    assert_eq!(lines.len(), 2, "{document}");
    let starts = |(id, p): &(&str, &str)| {
        p.contains("<w:pageBreakBefore/>") || style(&styles, id).contains("<w:pageBreakBefore/>")
    };
    assert!(starts(&lines[0]), "{styles}");
    assert!(!starts(&lines[1]), "{styles}");
}

#[test]
fn consecutive_blocks_of_one_master_share_a_page() {
    let world = world(
        "page.wide { page-size: A5 landscape; }\n\
         figure.wide { break-before: page(wide); }\n",
        "Text.\n\n#figure(class: \"wide\")[One.]\n\n#figure(class: \"wide\")[Two.]\n\nAfter.\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // As Folio sets them (SPEC §7.1, D-77-2): the second block is on the
    // first's page, in its section.
    for text in ["One.", "Two.", "After."] {
        assert!(!breaks(&document, &styles, text), "{text}: {document}");
    }
    assert_eq!(document.matches("<w:sectPr>").count(), 3, "{document}");
}

#[test]
fn a_nested_table_s_spaces_stay_in_its_cell() {
    let world = world(
        "grid.inner { space-before: 12pt; space-after: 9pt; }\n\
         paragraph { space-before: 0pt; space-after: 3pt; }\n",
        "#grid(column-tracks: (auto, auto))[\n  #cell[\n    Above.\n\n    \
         #grid(class: \"inner\", column-tracks: (auto,))[| x |]\n  ]\n  \
         #cell[Next cell.]\n]\n",
    );
    let (document, styles, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The inner table's space before goes on the paragraph above it in
    // its cell; its space after reaches past the cell's edge to nothing.
    let (above, _) = paragraph_with(&document, "Above.");
    assert_eq!(spaces(&styles, above).1, 240, "{styles}");
    let (next, _) = paragraph_with(&document, "Next cell.");
    assert_eq!(spaces(&styles, next).0, 0, "{styles}");
}

/// A scoped rule limited by a switch is direct formatting, listed in the
/// export report, as one that names the variant is (SPEC §5.4, §6.1).
#[test]
fn a_scoped_rule_for_a_switch_is_direct_formatting() {
    let build = |scope: &str| {
        let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n\n\
                        [switches]\naudience = [\"student\", \"teacher\"]\n\n\
                        [variants.notes]\ntargets = [\"docx\"]\naudience = \"teacher\"\n";
        let mut world = World::new(manifest).unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        let text = format!(
            "One plain paragraph.\n\nAnother.\n\n\
             #section[#rule {scope} paragraph {{ align: end; indent: 9pt; }}\n\nMoved.]\n"
        );
        world.set_source("main.fol", &text).unwrap();
        let (document, styles, messages) = compile(&world);
        assert!(messages.is_empty(), "{messages:?}");
        let key = folio::BuildKey {
            variant: Name::new("notes"),
            version: None,
            target: Target::Docx,
        };
        let reports = folio::export_report(&world, [key]).unwrap();
        let overrides = format!("{reports:?}").matches("ContentOverride").count();
        (document, styles, overrides)
    };
    let named = build("@variant notes");
    assert!(named.2 > 0, "the report lists the rule's formatting");
    assert_eq!(build("@variant[audience=teacher]"), named);
    assert_eq!(build("@target docx @variant[audience=teacher]"), named);
    let other = build("@variant[audience=student]");
    assert_eq!(other.2, 0);
    assert_ne!(other.0, named.0);
}
