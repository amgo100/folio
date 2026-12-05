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
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("Word gets a table's cells as paragraphs")),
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
