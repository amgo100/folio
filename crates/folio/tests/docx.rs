//! DOCX builds (SPEC §11.2): a build of the `docx` target writes a Word
//! document of its paragraphs in styles, with `docDefaults` and a theme
//! from the document's text, one section from its page master, pictures
//! of images, drawings and display formulas, and inline formulas as
//! their reading or a quantity's text until OMML.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The compiled file's parts, by name, and the build's diagnostics.
fn compile(world: &World) -> (Vec<(String, String)>, Vec<String>) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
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
    (parts, messages)
}

fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1
}

#[test]
fn paragraphs_take_styles_and_runs_only_what_differs() {
    let world = world(
        "heading { font: \"Source Sans 3\"; font-size: 14pt; }\n\
         list { export-name: \"Key Point\"; color: #1f5fa8; }\n",
        "#doc(title: [Forces])\n\n= Newton's laws\n\nA force *changes* motion.\n\n\
         - Forces come in pairs.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let styles = part(&parts, "word/styles.xml");
    // The title and the heading in Word's built-in styles.
    assert!(
        document.contains(r#"<w:pStyle w:val="Title"/>"#),
        "{document}"
    );
    assert!(
        document.contains(r#"<w:pStyle w:val="Heading1"/>"#),
        "{document}"
    );
    assert!(
        styles.contains(r#"<w:name w:val="heading 1"/>"#),
        "{styles}"
    );
    assert!(styles.contains(r#"<w:outlineLvl w:val="0"/>"#), "{styles}");
    // An export name is a style of that name, with its colour.
    assert!(styles.contains(r#"w:styleId="KeyPoint""#), "{styles}");
    assert!(
        styles.contains(r#"<w:name w:val="Key Point"/>"#),
        "{styles}"
    );
    assert!(styles.contains(r#"<w:color w:val="1F5FA8"/>"#), "{styles}");
    assert!(
        document.contains(r#"<w:pStyle w:val="KeyPoint"/>"#),
        "{document}"
    );
    // The body font is the theme's, and the defaults name it.
    let theme = part(&parts, "word/theme/theme1.xml");
    assert!(
        theme.contains(r#"<a:minorFont><a:latin typeface="Source Serif 4"/>"#),
        "{theme}"
    );
    assert!(
        theme.contains(r#"<a:majorFont><a:latin typeface="Source Sans 3"/>"#),
        "{theme}"
    );
    assert!(
        styles.contains(r#"<w:rFonts w:asciiTheme="minorHAnsi""#),
        "{styles}"
    );
    assert!(styles.contains(r#"<w:sz w:val="22"/>"#), "{styles}");
    // Strong text is the run's own; the rest of the paragraph is plain.
    assert!(
        document.contains(
            r#"<w:r><w:rPr><w:b/><w:bCs/></w:rPr><w:t xml:space="preserve">changes</w:t></w:r>"#
        ),
        "{document}"
    );
    assert!(document.contains(r#"<w:r><w:t xml:space="preserve">A force </w:t></w:r>"#));
    // The core properties hold the title.
    assert!(part(&parts, "docProps/core.xml").contains("<dc:title>Forces</dc:title>"));
}

#[test]
fn one_section_from_the_page_master() {
    let world = world(
        "page { page-size: A5; margin-top: 20mm; margin-bottom: 20mm; margin-inner: 15mm; \
         margin-outer: 15mm; }\n",
        "Text.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    // A5 is 148 by 210 mm: 8,391 by 11,906 twentieths of a point.
    assert!(
        document.contains(r#"<w:pgSz w:w="8391" w:h="11906"/>"#),
        "{document}"
    );
    assert!(
        document.contains(r#"<w:pgMar w:top="1134" w:right="850" w:bottom="1134" w:left="850""#),
        "{document}"
    );
}

#[test]
fn formulas_until_omml() {
    let world = world(
        "",
        "Its speed is #qty(12, \"m s^-1\"), and $v = u + a t$ holds.\n\n$ s = u t $\n",
    );
    let (parts, messages) = compile(&world);
    // An inline formula is its reading, with one warning.
    assert_eq!(
        messages,
        ["Word gets inline formulas as their reading until it gets editable equations"]
    );
    let document = part(&parts, "word/document.xml");
    // A quantity alone is its text, its power raised, with narrow
    // no-break spaces where the pinned font has them.
    assert!(
        document.contains(">12\u{202f}m\u{202f}s</w:t>"),
        "{document}"
    );
    assert!(
        document.contains(
            r#"<w:vertAlign w:val="superscript"/></w:rPr><w:t xml:space="preserve">−1</w:t>"#
        ),
        "{document}"
    );
    assert!(
        document.contains(r#"<w:i/><w:iCs/></w:rPr><w:t xml:space="preserve">v = u + a t</w:t>"#),
        "{document}"
    );
    // A display formula is a picture of its box, its reading its
    // description, centred.
    assert!(document.contains(r#"descr="s = u t""#), "{document}");
    assert!(document.contains(r#"<w:jc w:val="center"/>"#), "{document}");
    assert!(parts.iter().any(|(name, _)| name.ends_with(".svg")));
}

#[test]
fn later_parts_fall_back_with_a_warning() {
    let world = world(
        "",
        "A note.#footnote[Its text.]\n\n#grid(column-tracks: (auto, auto))[\n| a | b |\n| c | d |\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("Word gets footnotes as paragraphs")),
        "{messages:?}"
    );
    let document = part(&parts, "word/document.xml");
    // The footnote after its paragraph, in Word's footnote style.
    let note = document
        .find(r#"<w:pStyle w:val="FootnoteText"/>"#)
        .expect(document);
    assert!(document.find("A note.").unwrap() < note);
    assert!(document[note..].contains("Its text."));
    // The cells, in order.
    let cells: Vec<usize> = ["a", "b", "c", "d"]
        .iter()
        .map(|c| document.find(&format!(">{c}</w:t>")).expect(document))
        .collect();
    assert!(cells.is_sorted(), "{document}");
}

#[test]
fn answer_space_keeps_its_ruled_lines() {
    let world = world(
        "figure.answer { display: answer-space; rule-lines: 3; rule-spacing: 10mm; }\n",
        "Explain.\n\n#figure(class: \"answer\")[Because.]\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    assert!(!document.contains("Because."), "{document}");
    // 10 mm is 567 twentieths of a point.
    assert_eq!(
        document
            .matches(r#"<w:spacing w:line="567" w:lineRule="exact"/>"#)
            .count(),
        3,
        "{document}"
    );
    assert_eq!(document.matches("<w:pBdr><w:bottom").count(), 3);
}

#[test]
fn the_same_document_gives_the_same_bytes() {
    let text = "= Title\n\nText with #qty(3, \"kg\").\n";
    let variant = Name::new("notes").unwrap();
    let a = folio::compile(&world("", text), Target::Docx, Some(&variant))
        .unwrap()
        .output
        .unwrap();
    let b = folio::compile(&world("", text), Target::Docx, Some(&variant))
        .unwrap()
        .output
        .unwrap();
    assert_eq!(a, b);
}

#[test]
fn images_take_the_width_layout_gives_them() {
    let mut world = world(
        "page { page-size: A4; margin-inner: 25mm; margin-outer: 25mm; }\n",
        "#image(\"wide.svg\", width: 50%, alt: \"A box.\")\n",
    );
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="1000"><rect width="4000" height="1000"/></svg>"#;
    world.set_file("wide.svg", svg.to_vec()).unwrap();
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    // Half of the 160 mm between the margins, a quarter as high: 80 by
    // 20 mm, in EMU.
    assert!(
        document.contains(r#"<wp:extent cx="2880000" cy="720000"/>"#),
        "{document}"
    );
    assert!(document.contains(r#"descr="A box.""#));
}

/// The `w:style` element of a style id in `styles.xml`.
fn style<'a>(styles: &'a str, id: &str) -> &'a str {
    let start = styles
        .find(&format!(r#"w:styleId="{id}""#))
        .unwrap_or_else(|| panic!("no style {id}: {styles}"));
    let end = start + styles[start..].find("</w:style>").expect("a closed style");
    &styles[start..end]
}

/// The style ids the body's paragraphs name, in order.
fn paragraph_styles(document: &str) -> Vec<&str> {
    document
        .split("<w:p>")
        .skip(1)
        .map(|p| {
            p.split_once(r#"<w:pStyle w:val=""#)
                .filter(|(before, _)| !before.contains("</w:p>"))
                .and_then(|(_, rest)| rest.split_once('"'))
                .map_or("Normal", |(id, _)| id)
        })
        .collect()
}

#[test]
fn a_style_per_signature_based_on_the_main_one() {
    let world = world(
        "figure { export-name: \"Example\"; font-size: 13pt; }\n\
         figure.warn { color: #c00000; }\n",
        "#figure[One.]\n\n#figure(class: \"warn\")[Two.]\n\n#figure[Three.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let styles = part(&parts, "word/styles.xml");
    // The most common signature is the main style, the other a style
    // based on it.
    assert_eq!(
        paragraph_styles(document),
        ["Example", "Example2", "Example"],
        "{document}"
    );
    let main = style(styles, "Example");
    assert!(main.contains(r#"<w:name w:val="Example"/>"#), "{main}");
    assert!(main.contains(r#"<w:basedOn w:val="Normal"/>"#), "{main}");
    assert!(main.contains(r#"<w:sz w:val="26"/>"#), "{main}");
    assert!(main.contains(r#"<w:jc w:val="center"/>"#), "{main}");
    // The variant records only what differs: its colour.
    let variant = style(styles, "Example2");
    assert!(
        variant.contains(r#"<w:name w:val="Example 2"/>"#),
        "{variant}"
    );
    assert!(
        variant.contains(r#"<w:basedOn w:val="Example"/>"#),
        "{variant}"
    );
    assert!(
        variant.contains(r#"<w:color w:val="C00000"/>"#),
        "{variant}"
    );
    for said in ["w:sz", "w:jc", "w:spacing", "w:rFonts"] {
        assert!(!variant.contains(said), "{said} in {variant}");
    }
    // So the text carries no formatting of its own, and restyling the
    // main style in Word restyles every instance.
    assert!(!document.contains("<w:rPr>"), "{document}");
}

#[test]
fn a_main_style_is_based_on_its_nearest_exported_ancestor() {
    let world = world(
        "figure { export-name: \"Example\"; color: #1f5fa8; font-size: 12pt; }\n\
         list { export-name: \"Example List\"; font-size: 10pt; }\n",
        "#figure[\nIntro.\n\n- A point.\n- Another.\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let styles = part(&parts, "word/styles.xml");
    // The list's space before is its first item's and its space after its
    // last's (#994), so the last item is a variant of the first's style.
    assert_eq!(
        paragraph_styles(document),
        ["Example", "ExampleList", "ExampleList2"],
        "{document}"
    );
    let last = style(styles, "ExampleList2");
    assert!(
        last.contains(r#"<w:basedOn w:val="ExampleList"/>"#),
        "{last}"
    );
    let list = style(styles, "ExampleList");
    assert!(list.contains(r#"<w:basedOn w:val="Example"/>"#), "{list}");
    assert!(list.contains(r#"<w:sz w:val="20"/>"#), "{list}");
    // The colour and the alignment come from the style it is based on.
    assert!(!list.contains("w:color"), "{list}");
    assert!(!list.contains("w:jc"), "{list}");
    assert!(style(styles, "Example").contains(r#"<w:jc w:val="center"/>"#));
}

#[test]
fn inline_elements_with_export_names_are_character_styles() {
    let world = world(
        "strong { export-name: \"Key Term\"; color: #c00000; }\n",
        "A *force* changes *motion*.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let styles = part(&parts, "word/styles.xml");
    let key = style(styles, "KeyTerm");
    assert!(
        styles.contains(r#"<w:style w:type="character" w:styleId="KeyTerm">"#),
        "{styles}"
    );
    assert!(key.contains(r#"<w:name w:val="Key Term"/>"#), "{key}");
    assert!(
        key.contains(r#"<w:basedOn w:val="DefaultParagraphFont"/>"#),
        "{key}"
    );
    assert!(key.contains("<w:b/>"), "{key}");
    assert!(key.contains(r#"<w:color w:val="C00000"/>"#), "{key}");
    // The runs name the style and say nothing else.
    assert_eq!(
        document
            .matches(r#"<w:rPr><w:rStyle w:val="KeyTerm"/></w:rPr>"#)
            .count(),
        2,
        "{document}"
    );
    assert!(!document.contains("<w:b/>"), "{document}");
}

#[test]
fn content_overrides_stay_direct_formatting() {
    let world = world(
        "figure { export-name: \"Example\"; }\n",
        "#figure[One.]\n\n#figure(override: (space-before: 30pt, color: tok.warn))[Two.]\n\n\
         #figure[Three #styled(font-weight: 700)[bold] text.]\n",
    );
    let mut world = world;
    world
        .set_source(
            "styles/main.fsty",
            "$warn: #c00000;\ndoc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
             figure { export-name: \"Example\"; }\n",
        )
        .unwrap();
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let styles = part(&parts, "word/styles.xml");
    // An override makes no style of its own.
    assert_eq!(
        paragraph_styles(document),
        ["Example", "Example", "Example"],
        "{document}"
    );
    assert!(!styles.contains("Example2"), "{styles}");
    // It is the paragraph's and the run's direct formatting: 30pt is 600
    // twentieths of a point.
    assert!(
        document.contains(r#"<w:spacing w:before="600"/>"#),
        "{document}"
    );
    assert!(
        document.contains(
            r#"<w:rPr><w:color w:val="C00000"/></w:rPr><w:t xml:space="preserve">Two.</w:t>"#
        ),
        "{document}"
    );
    assert!(
        document.contains(r#"<w:rPr><w:b/><w:bCs/></w:rPr><w:t xml:space="preserve">bold</w:t>"#),
        "{document}"
    );
}

#[test]
fn an_export_name_of_a_built_in_style_is_that_style() {
    let world = world(
        "heading[level=1] { export-name: \"Heading 1\"; }\n",
        "= Motion\n\nText.\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    let styles = part(&parts, "word/styles.xml");
    assert_eq!(paragraph_styles(document), ["Heading1", "Normal"]);
    let heading = style(styles, "Heading1");
    assert!(
        heading.contains(r#"<w:name w:val="heading 1"/>"#),
        "{heading}"
    );
    assert!(
        heading.contains(r#"<w:outlineLvl w:val="0"/>"#),
        "{heading}"
    );
    assert!(!styles.contains("Heading12"), "{styles}");
}

#[test]
fn strict_documents_format_their_text_through_styles() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n\n\
                    [formatting]\nmode = \"strict\"\noverrides-sheet = \"styles/overrides.fsty\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
             figure { export-name: \"Example\"; }\n\
             strong { export-name: \"Key Term\"; }\n",
        )
        .unwrap();
    // The overrides sheet's id rules are stylesheet rules, so they make
    // styles too.
    world
        .set_source("styles/overrides.fsty", "#{fig:warn} { color: #c00000; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#figure[A *force* acts.]\n\n#figure[Another.]\n\n#figure(id: <fig:warn>)[Careful.]\n",
        )
        .unwrap();
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    assert_eq!(
        paragraph_styles(document),
        ["Example", "Example", "Example2"],
        "{document}"
    );
    // No run says more than its character style.
    for run in document.split("<w:rPr>").skip(1) {
        let props = &run[..run.find("</w:rPr>").expect("closed")];
        assert_eq!(props, r#"<w:rStyle w:val="KeyTerm"/>"#, "{document}");
    }
    assert!(
        style(part(&parts, "word/styles.xml"), "Example2").contains(r#"<w:color w:val="C00000"/>"#)
    );
}

#[test]
fn a_heading_of_its_own_export_name_stays_in_the_outline() {
    let world = world(
        "heading { export-name: \"Section Heading\"; }\n",
        "= Motion\n\n== Speed\n\nText.\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    let styles = part(&parts, "word/styles.xml");
    // One export name, two levels: a style for each signature, each a
    // level of the outline.
    assert_eq!(
        paragraph_styles(document),
        ["SectionHeading", "SectionHeading2", "Normal"],
        "{document}"
    );
    assert!(
        style(styles, "SectionHeading").contains(r#"<w:outlineLvl w:val="0"/>"#),
        "{styles}"
    );
    assert!(
        style(styles, "SectionHeading2").contains(r#"<w:outlineLvl w:val="1"/>"#),
        "{styles}"
    );
}
