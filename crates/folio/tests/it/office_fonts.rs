//! Fonts in DOCX and PPTX builds (SPEC §2.5, D-113-1, #113): by default
//! the file names its fonts and the export report lists them as needed;
//! with `[output] embed-fonts = true` it embeds the faces its text is set
//! in, TrueType ones, whole, obfuscated in DOCX (D-1885-1) and in
//! PowerPoint's form in PPTX (D-2006-1), the same bytes every time; a face
//! whose licence forbids embedding is refused with an error that names it and what to do, and
//! a face with CFF outlines, which Word and PowerPoint ignore, is not
//! embedded, with a warning (D-1069-1, #1069).

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, ReportItem, Target, World};
use folio_fonts::{Font, FontData};

/// The `embedfonts` corpus project: a handout for PDF and DOCX and slides
/// for PPTX, its text in Source Sans 3 (CFF), its headings in STIX Two
/// Text (TrueType).
fn corpus(embed: bool) -> World {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/embedfonts");
    let read = |path: &str| std::fs::read_to_string(dir.join(path)).unwrap();
    let mut manifest = read("folio.toml");
    if !embed {
        manifest = manifest.replace("embed-fonts = true", "embed-fonts = false");
    }
    let mut world = World::new(&manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    for path in ["main.fol", "styles/handout.fsty", "styles/slides.fsty"] {
        world.set_source(path, &read(path)).unwrap();
    }
    world
}

fn variant(target: Target) -> Name {
    Name::new(if target == Target::Pptx {
        "slides"
    } else {
        "handout"
    })
    .unwrap()
}

/// The file a build writes, and its diagnostics as `code: message`.
fn compile(world: &World, target: Target) -> (Vec<u8>, Vec<String>) {
    let compiled = folio::compile(world, target, Some(&variant(target))).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| format!("{}: {}", d.code.as_deref().unwrap_or("-"), d.message))
        // The handout's slides are blocks of its pages until handouts are
        // made (#1017), which it is warned of.
        .filter(|m| !m.contains("handouts are not made yet"))
        .collect();
    (
        compiled.output.map(|b| b.to_vec()).unwrap_or_default(),
        messages,
    )
}

fn entry(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut file = archive.by_name(name).ok()?;
    let mut out = Vec::new();
    file.read_to_end(&mut out).unwrap();
    Some(out)
}

fn text(bytes: &[u8], name: &str) -> String {
    String::from_utf8(entry(bytes, name).unwrap_or_default()).unwrap()
}

/// The fonts of a build's export report, with whether each is embedded.
fn reported(world: &World, target: Target) -> Vec<(String, bool)> {
    let key = BuildKey {
        variant: Some(variant(target)),
        version: None,
        target,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    reports[0]
        .items
        .iter()
        .filter_map(|item| match &item.item {
            ReportItem::Font { family, embedded } => Some((family.clone(), *embedded)),
            _ => None,
        })
        .collect()
}

/// A face read back from a file's bytes.
fn face(data: Vec<u8>) -> Font {
    Font::new(FontData::from(data), 0).expect("a font")
}

#[test]
fn files_name_their_fonts_without_embedding_them_by_default() {
    let world = corpus(false);
    let (docx, messages) = compile(&world, Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(entry(&docx, "word/fontTable.xml").is_none());
    assert!(!text(&docx, "word/settings.xml").contains("embedTrueTypeFonts"));
    let (pptx, _) = compile(&world, Target::Pptx);
    assert!(!text(&pptx, "ppt/presentation.xml").contains("embeddedFontLst"));
    for target in [Target::Docx, Target::Pptx] {
        let fonts = reported(&world, target);
        assert!(
            fonts.contains(&("Source Sans 3".to_owned(), false)),
            "{fonts:?}"
        );
        assert!(
            fonts.contains(&("STIX Two Text".to_owned(), false)),
            "{fonts:?}"
        );
    }
}

/// The key bytes of a `w:fontKey`, read from its last hex pair to its
/// first (ECMA-376 Part 1 §17.8.1).
fn deobfuscate(mut data: Vec<u8>, key: &str) -> Vec<u8> {
    let hex: String = key.chars().filter(char::is_ascii_hexdigit).collect();
    let bytes: Vec<u8> = (0..16)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .rev()
        .collect();
    for (i, byte) in data.iter_mut().take(32).enumerate() {
        *byte ^= bytes[i % 16];
    }
    data
}

/// The warnings of a build about the CFF faces it does not embed: those
/// of Source Sans 3, the four faces the corpus's text is set in.
fn assert_cff_warnings(messages: &[String]) {
    let mut cff: Vec<&String> = messages
        .iter()
        .filter(|m| m.starts_with("embed-fonts-cff: "))
        .collect();
    cff.sort();
    let mut names: Vec<String> = [
        "SourceSans3-Bold",
        "SourceSans3-BoldIt",
        "SourceSans3-It",
        "SourceSans3-Regular",
    ]
    .iter()
    .map(|p| {
        format!(
            "embed-fonts-cff: `{p}` (Source Sans 3) is not embedded: its outlines are CFF, and \
             Word and PowerPoint embed only TrueType outlines"
        )
    })
    .collect();
    names.sort();
    assert_eq!(cff, names.iter().collect::<Vec<_>>(), "{messages:?}");
    assert_eq!(messages.len(), 4, "{messages:?}");
}

/// #1069: Word and PowerPoint ignore embedded CFF faces, so a file embeds
/// none, warns once per face and lists the family as one recipients need.
#[test]
fn cff_faces_are_not_embedded() {
    let world = corpus(true);
    for target in [Target::Docx, Target::Pptx] {
        let (bytes, messages) = compile(&world, target);
        assert_cff_warnings(&messages);
        let faces = embedded_faces(&bytes, target);
        assert!(!faces.is_empty(), "{target:?}");
        for face in &faces {
            assert_eq!(face.info().family, "STIX Two Text", "{target:?}");
        }
        let fonts = reported(&world, target);
        assert!(
            fonts.contains(&("Source Sans 3".to_owned(), false)),
            "{target:?} {fonts:?}"
        );
        assert!(
            fonts.contains(&("STIX Two Text".to_owned(), true)),
            "{target:?} {fonts:?}"
        );
    }
    let (docx, _) = compile(&world, Target::Docx);
    let table = text(&docx, "word/fontTable.xml");
    assert!(!table.contains("Source Sans 3"), "{table}");
    let (pptx, _) = compile(&world, Target::Pptx);
    let presentation = text(&pptx, "ppt/presentation.xml");
    let list = &presentation[presentation.find("<p:embeddedFontLst>").unwrap()..];
    assert!(!list.contains("Source Sans 3"), "{list}");
    // The diagnostics point at the first text set in each face.
    let compiled = folio::compile(&world, Target::Docx, Some(&variant(Target::Docx))).unwrap();
    for diagnostic in &compiled.diagnostics {
        assert!(!diagnostic.span.is_detached(), "{diagnostic:?}");
    }
}

#[test]
fn docx_embeds_the_faces_its_text_uses() {
    let world = corpus(true);
    let (docx, messages) = compile(&world, Target::Docx);
    assert_cff_warnings(&messages);
    let table = text(&docx, "word/fontTable.xml");
    let settings = text(&docx, "word/settings.xml");
    assert!(
        settings.contains("<w:embedTrueTypeFonts/>") && !settings.contains("saveSubsetFonts"),
        "{settings}"
    );
    // STIX Two Text's bold, which the headings use, whole; Source Sans 3, a CFF family, is not embedded.
    let stix = &table[table.find("STIX").unwrap()..];
    assert!(
        stix.contains("<w:embedBold r:id=\"rId1\" w:fontKey=\"{"),
        "{stix}"
    );
    assert!(!stix.contains("subsetted"), "{stix}");
    assert!(!stix.contains("embedRegular"), "{stix}");

    let key = &stix[stix.find("w:fontKey=\"").unwrap() + 11..];
    let key = &key[..key.find('"').unwrap()];
    let rels = text(&docx, "word/_rels/fontTable.xml.rels");
    assert!(rels.contains("Target=\"fonts/font1.odttf\""), "{rels}");
    let obfuscated = entry(&docx, "word/fonts/font1.odttf").unwrap();
    let bold = face(deobfuscate(obfuscated, key));
    assert_eq!(bold.info().family, "STIX Two Text");
    assert_eq!(bold.info().variant.weight, 700);
    // Every letter, not only the headings'.
    assert!(bold.has_char('R') && bold.has_char('Z'));
    let content_types = text(&docx, "[Content_Types].xml");
    assert!(content_types.contains("obfuscatedFont"), "{content_types}");

    // The same inputs give the same file.
    assert_eq!(compile(&world, Target::Docx).0, docx);
    let fonts = reported(&world, Target::Docx);
    assert!(
        fonts.contains(&("Source Sans 3".to_owned(), false)),
        "{fonts:?}"
    );
    assert!(
        fonts.contains(&("STIX Two Text".to_owned(), true)),
        "{fonts:?}"
    );
}

#[test]
fn pptx_embeds_the_faces_its_text_uses() {
    let world = corpus(true);
    let (pptx, messages) = compile(&world, Target::Pptx);
    assert_cff_warnings(&messages);
    let presentation = text(&pptx, "ppt/presentation.xml");
    assert!(
        presentation.contains("embedTrueTypeFonts=\"1\"")
            && !presentation.contains("saveSubsetFonts"),
        "{presentation}"
    );
    let list = &presentation[presentation.find("<p:embeddedFontLst>").unwrap()..];
    assert!(
        list.starts_with("<p:embeddedFontLst><p:embeddedFont><p:font typeface=\"STIX Two Text\" "),
        "{list}"
    );
    // It follows `p:notesSz`, as the schema orders them.
    assert!(
        presentation.find("<p:notesSz").unwrap() < presentation.find("<p:embeddedFontLst").unwrap()
    );
    let rels = text(&pptx, "ppt/_rels/presentation.xml.rels");
    assert!(
        rels.contains("relationships/font\" Target=\"fonts/font1.fntdata\""),
        "{rels}"
    );
    // An Embedded OpenType font: its header, then the font.
    let eot = entry(&pptx, "ppt/fonts/font1.fntdata").unwrap();
    let size = u32::from_le_bytes(eot[..4].try_into().unwrap()) as usize;
    let data = u32::from_le_bytes(eot[4..8].try_into().unwrap()) as usize;
    assert_eq!(size, eot.len());
    assert_eq!(&eot[34..36], &[0x4C, 0x50]);
    // Its flags: not a subset.
    assert_eq!(&eot[12..16], &[0; 4]);
    let bold = face(eot[eot.len() - data..].to_vec());
    assert_eq!(bold.info().family, "STIX Two Text");
    // Every letter, not only the headings'.
    assert!(bold.has_char('R') && bold.has_char('Z'));
    assert_eq!(compile(&world, Target::Pptx).0, pptx);
}

/// A copy of STIX Two Text Regular named `XTIX Two Text`, with the OS/2
/// `fsType` given.
fn renamed_stix(fs_type: u16) -> Vec<u8> {
    let regular = folio_fonts::bundled()
        .iter()
        .flat_map(|file| file.faces().map(<[Font]>::to_vec).unwrap_or_default())
        .find(|f| f.info().postscript_name == "STIXTwoText-Regular")
        .unwrap();
    let mut font: Vec<u8> = regular.data().to_vec();
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let mut os2 = None;
    let mut name = None;
    for i in 0..tables {
        let record = 12 + 16 * i;
        let offset = u32::from_be_bytes(font[record + 8..record + 12].try_into().unwrap()) as usize;
        let len = u32::from_be_bytes(font[record + 12..record + 16].try_into().unwrap()) as usize;
        match &font[record..record + 4] {
            b"OS/2" => os2 = Some(offset),
            b"name" => name = Some(offset..offset + len),
            _ => {}
        }
    }
    let os2 = os2.unwrap();
    font[os2 + 8..os2 + 10].copy_from_slice(&fs_type.to_be_bytes());
    // The same length, so that no offset moves, in UTF-16 and in Mac Roman.
    let name = name.unwrap();
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    for (from, to) in [
        (utf16("STIX Two Text"), utf16("XTIX Two Text")),
        (b"STIX Two Text".to_vec(), b"XTIX Two Text".to_vec()),
    ] {
        let mut at = name.start;
        while let Some(i) = font[at..name.end]
            .windows(from.len())
            .position(|w| w == from)
        {
            let start = at + i;
            font[start..start + to.len()].copy_from_slice(&to);
            at = start + to.len();
        }
    }
    font
}

fn restricted_world(embed: bool) -> World {
    let manifest = format!(
        "[components]\nunits = {{}}\nexam = {{}}\ninputs = {{}}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
         [variants.handout]\ntargets = [\"docx\"]\n\n\
         [variants.slides]\ntargets = [\"pptx\"]\n\n\
         [output]\nembed-fonts = {embed}\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("main.fsty", "doc { font: \"XTIX Two Text\"; }\n")
        .unwrap();
    world
        .set_source("main.fol", "= Forces\n\nA force.\n")
        .unwrap();
    world.set_fonts([folio::FontFile::new(
        folio::FontOrigin::Project("fonts/XTIX-Regular.ttf".into()),
        renamed_stix(0x0002),
    )]);
    world
}

#[test]
fn restricted_fonts_are_refused() {
    let world = restricted_world(true);
    for target in [Target::Docx, Target::Pptx] {
        let compiled = folio::compile(&world, target, Some(&variant(target))).unwrap();
        let refused: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.code.as_deref() == Some("embed-fonts"))
            .collect();
        assert_eq!(refused.len(), 1, "{:?}", compiled.diagnostics);
        let message = &refused[0];
        assert_eq!(message.severity, folio::Severity::Error);
        assert_eq!(
            message.message,
            "the licence of `STIXTwoText-Regular` (XTIX Two Text) forbids embedding it, so the \
             Office file cannot embed it"
        );
        assert!(
            message
                .hints
                .iter()
                .any(|h| h.contains("turn off `embed-fonts`")),
            "{:?}",
            message.hints
        );
        // At the text set in it.
        let at = folio::diag::locate(&world, message.span).unwrap();
        assert_eq!(&"= Forces\n\nA force.\n"[at.bytes], "Forces");
    }
    // Without embedding, the file names the font and the report says
    // recipients need it.
    let world = restricted_world(false);
    let (docx, messages) = compile(&world, Target::Docx);
    assert!(
        messages.iter().all(|m| !m.starts_with("embed-fonts: ")),
        "{messages:?}"
    );
    assert!(entry(&docx, "word/fontTable.xml").is_none());
    assert!(reported(&world, Target::Docx).contains(&("XTIX Two Text".to_owned(), false)));
}

/// A face that allows previewing and printing only is embedded, as Office
/// embeds it, and an editable one too.
#[test]
fn preview_and_print_fonts_are_embedded() {
    for fs_type in [0x0004, 0x0008] {
        let mut world = restricted_world(true);
        world.set_fonts([folio::FontFile::new(
            folio::FontOrigin::Project("fonts/XTIX-Regular.ttf".into()),
            renamed_stix(fs_type),
        )]);
        // Its one face sets the heading too, which is not bold then.
        world
            .set_source(
                "main.fsty",
                "doc { font: \"XTIX Two Text\"; }\nheading { font-weight: 400; }\n",
            )
            .unwrap();
        let (docx, messages) = compile(&world, Target::Docx);
        assert!(messages.is_empty(), "{messages:?}");
        let table = text(&docx, "word/fontTable.xml");
        assert!(
            table.contains("<w:font w:name=\"XTIX Two Text\">"),
            "{table}"
        );
    }
}

/// The faces of headers and footers are embedded too. The writer sets footers in
/// Word's `Footer` style, in the document's font.
#[test]
fn docx_embeds_the_fonts_of_headers_and_footers() {
    let manifest = "[components]\nunits = {}\nexam = {}\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.handout]\ntargets = [\"docx\"]\n\n[output]\nembed-fonts = true\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "main.fsty",
            "doc { font: \"STIX Two Text\"; }\n\
             page footer { content: \"Page \" page-number(); }\n",
        )
        .unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    assert!(text(&compile(&world, Target::Docx).0, "word/footer1.xml").contains("Page "));
    let (docx, messages) = compile(&world, Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    let table = text(&docx, "word/fontTable.xml");
    let stix = &table[table.find("STIX Two Text").expect("STIX embedded")..];
    assert!(stix.contains("embedRegular"), "{table}");
    let key = &stix[stix.find("w:fontKey=\"").unwrap() + 11..];
    let key = &key[..key.find('"').unwrap()];
    let rels = text(&docx, "word/_rels/fontTable.xml.rels");
    let id = &stix[stix.find("r:id=\"").unwrap() + 6..];
    let id = &id[..id.find('"').unwrap()];
    let target = &rels[rels.find(&format!("Id=\"{id}\"")).unwrap()..];
    let target = &target[target.find("Target=\"").unwrap() + 8..];
    let target = &target[..target.find('"').unwrap()];
    let regular = face(deobfuscate(
        entry(&docx, &format!("word/{target}")).unwrap(),
        key,
    ));
    for c in "Page 0123456789".chars().filter(|c| *c != ' ') {
        assert!(regular.has_char(c), "{c}");
    }
    assert!(reported(&world, Target::Docx).contains(&("STIX Two Text".to_owned(), true)));
}

/// Every face a DOCX or PPTX file embeds, read back.
fn embedded_faces(bytes: &[u8], target: Target) -> Vec<Font> {
    let archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let names: Vec<String> = archive
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .collect();
    if target == Target::Pptx {
        return names
            .iter()
            .filter(|n| n.ends_with(".fntdata"))
            .map(|n| {
                let eot = entry(bytes, n).unwrap();
                let data = u32::from_le_bytes(eot[4..8].try_into().unwrap()) as usize;
                face(eot[eot.len() - data..].to_vec())
            })
            .collect();
    }
    let table = text(bytes, "word/fontTable.xml");
    let rels = text(bytes, "word/_rels/fontTable.xml.rels");
    let attr = |s: &str, name: &str| -> String {
        let at = &s[s.find(&format!("{name}=\"")).unwrap() + name.len() + 2..];
        at[..at.find('"').unwrap()].to_owned()
    };
    table
        .split("<w:embed")
        .skip(1)
        .map(|embed| {
            let id = attr(embed, "r:id");
            let key = attr(embed, "w:fontKey");
            let target = attr(
                &rels[rels.find(&format!("Id=\"{id}\"")).unwrap()..],
                "Target",
            );
            face(deobfuscate(
                entry(bytes, &format!("word/{target}")).unwrap(),
                &key,
            ))
        })
        .collect()
}

/// #1885: Word sets every open file in the first embedded face of a name
/// it meets, so files with different letters embed the same whole faces,
/// with the characters of quantities; decks embed them too, for the letters
/// typed later in PowerPoint (#2006).
#[test]
fn files_embed_the_same_whole_faces() {
    let faces = |body: &str, target| {
        let mut world = answers_world("");
        world.set_source("main.fol", body).unwrap();
        let mut faces: Vec<Vec<u8>> = embedded_faces(&compile(&world, target).0, target)
            .iter()
            .map(|f| f.data().to_vec())
            .collect();
        faces.sort();
        faces
    };
    let (paper, scheme) = (
        "#slide[\n  One.\n]\n",
        "#slide[\n  Mark B1 for #qty(4.9e-7, \"ohm m\") at #qty(35, \"degree\").\n]\n",
    );
    let word = faces(paper, Target::Docx);
    assert_eq!(word.len(), 1);
    assert_eq!(word, faces(scheme, Target::Docx));
    let regular = face(word[0].clone());
    for c in "MB1\u{202f}\u{2212}×Ω°±".chars() {
        assert!(regular.has_char(c), "{c:?}");
    }
    assert_eq!(word, faces(paper, Target::Pptx));
    assert_eq!(word, faces(scheme, Target::Pptx));
}

/// The messages of a build about its fonts (the slides of the papers
/// below are one slide each, with a warning).
fn font_messages(messages: Vec<String>) -> Vec<String> {
    messages
        .into_iter()
        .filter(|m| !m.contains("has no `#slide`"))
        .collect()
}

/// A paper whose text is set in STIX Two Text, with answers that `css`
/// shows or keeps as answer space, one of them set in a family nothing else
/// uses (STIX Two Math).
fn answers_world(css: &str) -> World {
    let manifest = "[components]\nunits = {}\nexam = {}\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.handout]\ntargets = [\"docx\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n\n\
                    [output]\nembed-fonts = true\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "main.fsty",
            &format!(
                "doc {{ font: \"STIX Two Text\"; }}\n\
                 figure.code {{ font: \"STIX Two Math\"; }}\n{css}"
            ),
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "= Forces\n\nA ball is dropped from rest.\n\n\
             #figure(class: \"answer\")[Zero Ω.]\n\n\
             #figure(class: \"answer code\")[Ten.]\n",
        )
        .unwrap();
    world
}

/// #1034: the faces of a Word or PowerPoint file and the families its
/// report lists cover only the text the file holds, not the content that `hidden` or `space` keeps the space of.
#[test]
fn hidden_and_answer_space_content_reaches_no_font() {
    for target in [Target::Docx, Target::Pptx] {
        for (css, shown) in [
            ("", true),
            ("figure.answer { display: space; }\n", false),
            ("figure.answer { display: hidden; }\n", false),
        ] {
            let world = answers_world(css);
            let (bytes, messages) = compile(&world, target);
            let messages = font_messages(messages);
            assert!(messages.is_empty(), "{target:?} {css}: {messages:?}");
            let faces = embedded_faces(&bytes, target);
            // The question's, always.
            assert!(
                faces.iter().any(|f| f.info().family == "STIX Two Text"),
                "{target:?} {css}"
            );
            assert_eq!(
                faces.iter().any(|f| f.info().family == "STIX Two Math"),
                shown,
                "{target:?} {css}"
            );
            let fonts = reported(&world, target);
            assert_eq!(
                fonts.iter().any(|(family, _)| family == "STIX Two Math"),
                shown,
                "{target:?} {css}: {fonts:?}"
            );
        }
    }
}

/// #1034: a face whose licence forbids embedding, set only in content
/// that the build keeps as answer space, is not refused, since the file
/// holds none of its text.
#[test]
fn restricted_fonts_of_answer_space_are_not_refused() {
    let mut world = restricted_world(true);
    world
        .set_source(
            "main.fsty",
            "doc { font: \"STIX Two Text\"; }\n\
             figure.answer { font: \"XTIX Two Text\"; display: space; }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "= Forces\n\nA force.\n\n#figure(class: \"answer\")[Ten newtons.]\n",
        )
        .unwrap();
    for target in [Target::Docx, Target::Pptx] {
        let (_, messages) = compile(&world, target);
        let messages = font_messages(messages);
        assert!(messages.is_empty(), "{target:?}: {messages:?}");
        assert!(
            !reported(&world, target)
                .iter()
                .any(|(family, _)| family == "XTIX Two Text"),
            "{target:?}"
        );
    }
    // Shown, it is refused.
    world
        .set_source(
            "main.fsty",
            "doc { font: \"STIX Two Text\"; }\n\
             figure.answer { font: \"XTIX Two Text\"; }\n",
        )
        .unwrap();
    for target in [Target::Docx, Target::Pptx] {
        let (_, messages) = compile(&world, target);
        assert!(
            messages.iter().any(|m| m.starts_with("embed-fonts: ")),
            "{target:?}: {messages:?}"
        );
    }
}

/// #1034: a deck embeds the faces of the slides it writes for the samples
/// of its live regions (SPEC §10.6), which their builds set.
#[test]
fn pptx_embeds_the_faces_of_live_samples() {
    let manifest = "[components]\nunits = {}\nexam = {}\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n\n\
                    [output]\nembed-fonts = true\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("main.fsty", "doc { font: \"STIX Two Text\"; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#slide[\n  #toggle(\"t\")\n\n  \
             #live(samples: ((t: true),), (t) => [#if t [*Zap*] else [Off].])\n]\n",
        )
        .unwrap();
    let (pptx, messages) = compile(&world, Target::Pptx);
    assert!(messages.is_empty(), "{messages:?}");
    let slides = text(&pptx, "ppt/slides/slide2.xml");
    assert!(slides.contains("Zap"), "{slides}");
    let faces = embedded_faces(&pptx, Target::Pptx);
    assert!(
        faces
            .iter()
            .any(|f| f.info().family == "STIX Two Text" && f.info().variant.weight == 700),
        "{:?}",
        faces
            .iter()
            .map(|f| &f.info().postscript_name)
            .collect::<Vec<_>>()
    );
}

/// #1034: a deck writes no footnotes, so a face whose licence forbids
/// embedding, set only in a footnote's text, is not refused there; a Word
/// document, which writes them, refuses it.
#[test]
fn restricted_fonts_of_footnotes_are_refused_only_where_written() {
    let mut world = restricted_world(true);
    world
        .set_source(
            "main.fsty",
            "doc { font: \"STIX Two Text\"; }\n\
             footnote paragraph { font: \"XTIX Two Text\"; }\n",
        )
        .unwrap();
    world
        .set_source("main.fol", "= Forces\n\nA force.#footnote[Newtons.]\n")
        .unwrap();
    let refused = |target| {
        compile(&world, target)
            .1
            .iter()
            .any(|m| m.starts_with("embed-fonts: "))
    };
    assert!(refused(Target::Docx));
    assert!(!refused(Target::Pptx));
    assert!(
        !reported(&world, Target::Pptx)
            .iter()
            .any(|(family, _)| family == "XTIX Two Text")
    );
}

/// #1038: a deck's faces and font list hold what its steps set: a
/// family a `:step` rule gives text on its step, and the bold face an
/// alert's `bold` emphasis sets text and a quantity in.
#[test]
fn pptx_embeds_the_fonts_its_steps_set() {
    let manifest = "[components]\nunits = {}\nexam = {}\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n\n\
                    [output]\nembed-fonts = true\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "main.fsty",
            "doc { font: \"STIX Two Text\"; }\n\
             emph:step(2) { font: \"STIX Two Math\"; font-style: normal; }\n\
             alert { emphasis-effect: bold; }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#slide[\n  A _Key_ word.\n\n  #alert(\"2\")[Quiet.]\n\n  \
             #alert(\"2\")[#qty(3, \"kg\")]\n]\n",
        )
        .unwrap();
    let (pptx, messages) = compile(&world, Target::Pptx);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = text(&pptx, "ppt/slides/slide2.xml");
    assert!(
        slide.contains("STIX Two Math") && slide.contains("b=\"1\""),
        "{slide}"
    );
    let faces = embedded_faces(&pptx, Target::Pptx);
    let names: Vec<_> = faces.iter().map(|f| &f.info().postscript_name).collect();
    assert!(
        faces
            .iter()
            .any(|f| f.info().family == "STIX Two Math" && f.has_char('K')),
        "{names:?}"
    );
    assert!(
        faces.iter().any(|f| f.info().family == "STIX Two Text"
            && f.info().variant.weight == 700
            && "Qkg".chars().all(|c| f.has_char(c))),
        "{names:?}"
    );
    assert!(
        reported(&world, Target::Pptx).contains(&("STIX Two Math".to_owned(), true)),
        "{:?}",
        reported(&world, Target::Pptx)
    );
}

/// #1075: a deck embeds the face of the master's footer, which no slide's
/// text is set in, with or without a slide number.
#[test]
fn pptx_embeds_the_face_of_the_footer() {
    let manifest = "[components]\nunits = {}\nexam = {}\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n\n\
                    [output]\nembed-fonts = true\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "main.fsty",
            "doc { font: \"STIX Two Text\"; }\n\
             slide-master \"Plain\" {\n  \
               body { font: \"STIX Two Text\"; }\n  \
               footer { content: field(doc.title) \" \\u{b7} Vex \" slide-number(); }\n\
             }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Quokka])\n\n#slide[\n  *A ball.*\n]\n",
        )
        .unwrap();
    let (pptx, messages) = compile(&world, Target::Pptx);
    assert!(messages.is_empty(), "{messages:?}");
    let master = text(&pptx, "ppt/slideMasters/slideMaster1.xml");
    assert!(master.contains("Quokka"), "{master}");
    let faces = embedded_faces(&pptx, Target::Pptx);
    let names: Vec<_> = faces.iter().map(|f| &f.info().postscript_name).collect();
    let regular = faces
        .iter()
        .find(|f| f.info().family == "STIX Two Text" && f.info().variant.weight == 400)
        .unwrap_or_else(|| panic!("{names:?}"));
    for c in "QkVx·‹#›".chars() {
        assert!(regular.has_char(c), "{c:?}");
    }

    // The master shows `‹#›` in its slide-number placeholder whenever
    // there is a footer.
    world
        .set_source(
            "main.fsty",
            "doc { font: \"STIX Two Text\"; }\n\
             slide-master \"Plain\" {\n  \
               body { font: \"STIX Two Text\"; }\n  \
               footer { content: field(doc.title); }\n\
             }\n",
        )
        .unwrap();
    let (pptx, messages) = compile(&world, Target::Pptx);
    assert!(messages.is_empty(), "{messages:?}");
    let master = text(&pptx, "ppt/slideMasters/slideMaster1.xml");
    assert!(master.contains("\u{2039}#\u{203a}"), "{master}");
    let faces = embedded_faces(&pptx, Target::Pptx);
    assert!(
        faces
            .iter()
            .any(|f| f.info().family == "STIX Two Text" && f.info().variant.weight == 400)
    );
}

/// Checks that a file embeds the face of `family` in this look, with each
/// character of `text` that the family's own face has.
fn assert_covers(faces: &[Font], family: &str, bold: bool, italic: bool, text: &str) {
    let italic_of = |f: &Font| f.info().variant.style != folio_fonts::FontStyle::Normal;
    let whole = folio_fonts::bundled()
        .iter()
        .flat_map(|file| file.faces().map(<[Font]>::to_vec).unwrap_or_default())
        .find(|f| {
            f.info().family == family
                && f.info().variant.weight == if bold { 700 } else { 400 }
                && italic_of(f) == italic
        })
        .unwrap();
    let embedded = faces.iter().find(|f| {
        f.info().family == family
            && (f.info().variant.weight >= 600) == bold
            && italic_of(f) == italic
    });
    let embedded = embedded.unwrap_or_else(|| panic!("{family} {bold} {italic}: not embedded"));
    let missing: String = text
        .chars()
        .filter(|c| whole.has_char(*c) && !embedded.has_char(*c))
        .collect();
    assert!(missing.is_empty(), "{family} {bold} {italic}: {missing:?}");
}

/// A deck of `source` in STIX Two Text, with `css` beside.
fn stix_deck(css: &str, source: &str) -> (Vec<u8>, Vec<String>) {
    let manifest = "[components]\nunits = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n\n\
                    [output]\nembed-fonts = true\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "main.fsty",
            &format!("doc {{ font: \"STIX Two Text\"; }}\n{css}"),
        )
        .unwrap();
    world.set_source("main.fol", source).unwrap();
    compile(&world, Target::Pptx)
}

/// #1897: a deck's faces hold the characters of quantities, which the
/// slides write as text, in the look each has.
#[test]
fn pptx_embeds_the_characters_of_quantities() {
    let (pptx, messages) = stix_deck(
        "",
        "#slide[\n  = Speed #qty(3.5, \"m s^-1\")\n\n  \
         A mass of #qty(-6.02e23, \"kg\") at #qty(20, \"degC\") and *#qty(\"4.7\", \"kohm\", pm: 0.2)*.\n\n  \
         + First\n]\n",
    );
    assert!(messages.is_empty(), "{messages:?}");
    let slide = text(&pptx, "ppt/slides/slide1.xml");
    for c in ['\u{202f}', '\u{2212}', '×', '°', '±', 'Ω'] {
        assert!(slide.contains(c), "{c:?}: {slide}");
    }
    let faces = embedded_faces(&pptx, Target::Pptx);
    assert_covers(
        &faces,
        "STIX Two Text",
        false,
        false,
        "A mass of \u{2212}6.02\u{202f}×\u{202f}10\u{202f}kg°C.",
    );
    assert_covers(
        &faces,
        "STIX Two Text",
        true,
        false,
        "Speed 3.5\u{202f}ms\u{2212}14.7±0.2Ω",
    );
}

/// #1890, #1897: a header row is in the weight its text has, not the bold of
/// PowerPoint's table style, so the bold face is embedded for a bold one
/// alone.
#[test]
fn pptx_embeds_the_weight_of_header_rows() {
    let deck = |header: &str| {
        let source = format!(
            "#slide[\n  #grid[\n    {header}\n    |---|---|\n    \
             | mass | #qty(-2, \"kg\") |\n  ]\n]\n"
        );
        let (pptx, messages) = stix_deck("", &source);
        assert!(messages.is_empty(), "{messages:?}");
        assert!(text(&pptx, "ppt/slides/slide1.xml").contains("firstRow=\"1\""));
        embedded_faces(&pptx, Target::Pptx)
    };
    let faces = deck("| *Quantity* | Value |");
    assert_covers(&faces, "STIX Two Text", true, false, "Quantity");
    let regular = "Value mass\u{2212}2\u{202f}kg";
    assert_covers(&faces, "STIX Two Text", false, false, regular);
    let faces = deck("| Quantity | Value |");
    assert_covers(&faces, "STIX Two Text", false, false, "Quantity Value");
    assert!(faces.iter().all(|f| f.info().variant.weight != 700));
}

/// #1897: a face that only a quantity is set in is embedded, in Word too.
#[test]
fn a_quantity_alone_in_its_face_embeds_it() {
    for target in [Target::Docx, Target::Pptx] {
        let mut world = answers_world("");
        world
            .set_source(
                "main.fol",
                "A mass of *#qty(-4, \"kg\")* falls, _#qty(5, \"ohm\")_.\n",
            )
            .unwrap();
        let (bytes, messages) = compile(&world, target);
        let messages = font_messages(messages);
        assert!(messages.is_empty(), "{target:?}: {messages:?}");
        let faces = embedded_faces(&bytes, target);
        for (bold, italic, text) in [
            (true, false, "\u{2212}4\u{202f}kg"),
            (false, true, "5\u{202f}Ω"),
        ] {
            assert_covers(&faces, "STIX Two Text", bold, italic, text);
        }
    }
}

/// #1897: a quantity in a family's medium weight takes the medium face the
/// text around it is set in, also where it comes first: the regular face,
/// which forbids embedding here, is not asked for. Nor is it for italics,
/// which the family has no face for.
#[test]
fn a_quantity_takes_the_face_of_the_text_around_it() {
    for target in [Target::Docx, Target::Pptx] {
        let mut world = restricted_world(true);
        let mut medium = renamed_stix(0);
        let tables = usize::from(u16::from_be_bytes([medium[4], medium[5]]));
        let os2 = (0..tables)
            .map(|i| 12 + 16 * i)
            .find(|at| &medium[*at..at + 4] == b"OS/2")
            .map(|at| u32::from_be_bytes(medium[at + 8..at + 12].try_into().unwrap()) as usize)
            .unwrap();
        medium[os2 + 4..os2 + 6].copy_from_slice(&500u16.to_be_bytes());
        world.set_fonts(
            [
                ("fonts/XTIX-Regular.ttf", renamed_stix(0x0002)),
                ("fonts/XTIX-Medium.ttf", medium),
            ]
            .map(|(path, data)| {
                folio::FontFile::new(folio::FontOrigin::Project(path.into()), data)
            }),
        );
        world
            .set_source(
                "main.fsty",
                "doc { font: \"XTIX Two Text\"; font-weight: 500; }\n",
            )
            .unwrap();
        world
            .set_source(
                "main.fol",
                "#qty(5, \"kg\")\n\nA mass, _#qty(7, \"N\") up_.\n",
            )
            .unwrap();
        let (bytes, messages) = compile(&world, target);
        let mut messages = font_messages(messages);
        // The family has no italic face, which is said once (#2055).
        messages.retain(|m| !m.starts_with("font-look: "));
        assert!(messages.is_empty(), "{target:?}: {messages:?}");
        let faces = embedded_faces(&bytes, target);
        assert_eq!(faces.len(), 1, "{target:?}");
        assert!(
            "5kgAs7Nup".chars().all(|c| faces[0].has_char(c)),
            "{target:?}"
        );
    }
}

/// #1897: text set by fallback asks for no face of the family its run
/// names, so one that forbids embedding is not refused for it.
#[test]
fn text_set_by_fallback_needs_no_face_of_the_first_family() {
    let mut world = restricted_world(true);
    world
        .set_source(
            "main.fsty",
            "doc { font: \"STIX Two Text\"; }\n\
             emph { font: \"XTIX Two Text\", \"STIX Two Math\"; font-style: normal; }\n",
        )
        .unwrap();
    // A sign STIX Two Text lacks.
    world
        .set_source("main.fol", "A sign _\u{2a0c}_.\n")
        .unwrap();
    let (_, messages) = compile(&world, Target::Pptx);
    let messages = font_messages(messages);
    assert!(messages.is_empty(), "{messages:?}");
}

/// PowerPoint draws an item's number itself, in the look of the item's
/// first run, so the face of that look is embedded even where the run's
/// own characters are set by fallback.
#[test]
fn pptx_embeds_the_face_of_a_number_before_fallback_text() {
    // A sign STIX Two Text lacks.
    let (pptx, messages) = stix_deck(
        "strong { font: \"STIX Two Text\", \"STIX Two Math\"; }\n",
        "#slide[\n  Text.\n\n  + *\u{2a0c}*\n]\n",
    );
    assert!(messages.is_empty(), "{messages:?}");
    assert!(text(&pptx, "ppt/slides/slide1.xml").contains("buAutoNum"));
    let faces = embedded_faces(&pptx, Target::Pptx);
    assert_covers(&faces, "STIX Two Text", true, false, "1.");
}
