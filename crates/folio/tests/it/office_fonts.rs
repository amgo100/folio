//! Fonts in DOCX and PPTX builds (SPEC §2.5, D-113-1, #113): by default
//! the file names its fonts and the export report lists them as needed;
//! with `[output] embed-fonts = true` it embeds the faces its text is set
//! in, TrueType ones as subsets, obfuscated in DOCX and in PowerPoint's
//! form in PPTX, the same bytes every time; a face whose licence forbids
//! embedding is refused with an error that names it and what to do.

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

#[test]
fn docx_embeds_the_faces_its_text_uses() {
    let world = corpus(true);
    let (docx, messages) = compile(&world, Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    let table = text(&docx, "word/fontTable.xml");
    let settings = text(&docx, "word/settings.xml");
    assert!(
        settings.contains("<w:embedTrueTypeFonts/><w:saveSubsetFonts/>"),
        "{settings}"
    );
    // Source Sans 3's four faces, whole, and STIX Two Text's bold, which
    // the headings use, as a subset.
    let sans = &table[table.find("Source Sans 3").unwrap()..table.find("STIX").unwrap()];
    for slot in [
        "embedRegular",
        "embedBold",
        "embedItalic",
        "embedBoldItalic",
    ] {
        assert!(sans.contains(slot), "{sans}");
    }
    assert!(!sans.contains("w:subsetted"), "{sans}");
    let stix = &table[table.find("STIX").unwrap()..];
    assert!(
        stix.contains("<w:embedBold r:id=\"rId5\" w:fontKey=\"{"),
        "{stix}"
    );
    assert!(stix.contains("w:subsetted=\"1\""), "{stix}");
    assert!(!stix.contains("embedRegular"), "{stix}");

    let key = &stix[stix.find("w:fontKey=\"").unwrap() + 11..];
    let key = &key[..key.find('"').unwrap()];
    let rels = text(&docx, "word/_rels/fontTable.xml.rels");
    assert!(rels.contains("Target=\"fonts/font5.odttf\""), "{rels}");
    let obfuscated = entry(&docx, "word/fonts/font5.odttf").unwrap();
    let bold = face(deobfuscate(obfuscated, key));
    assert_eq!(bold.info().family, "STIX Two Text");
    assert_eq!(bold.info().variant.weight, 700);
    // The headings' letters, and no others.
    assert!(bold.has_char('R') && bold.has_char('w'));
    assert!(!bold.has_char('Z'));
    let content_types = text(&docx, "[Content_Types].xml");
    assert!(content_types.contains("obfuscatedFont"), "{content_types}");

    // The same inputs give the same file.
    assert_eq!(compile(&world, Target::Docx).0, docx);
    let fonts = reported(&world, Target::Docx);
    assert!(
        fonts.contains(&("Source Sans 3".to_owned(), true)),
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
    assert!(messages.is_empty(), "{messages:?}");
    let presentation = text(&pptx, "ppt/presentation.xml");
    assert!(
        presentation.contains("embedTrueTypeFonts=\"1\""),
        "{presentation}"
    );
    let list = &presentation[presentation.find("<p:embeddedFontLst>").unwrap()..];
    assert!(
        list.starts_with(
            "<p:embeddedFontLst><p:embeddedFont><p:font typeface=\"Source Sans 3\" \
             pitchFamily=\"2\" charset=\"0\"/><p:regular r:id="
        ),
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
    let eot = entry(&pptx, "ppt/fonts/font5.fntdata").unwrap();
    let size = u32::from_le_bytes(eot[..4].try_into().unwrap()) as usize;
    let data = u32::from_le_bytes(eot[4..8].try_into().unwrap()) as usize;
    assert_eq!(size, eot.len());
    assert_eq!(&eot[34..36], &[0x4C, 0x50]);
    let bold = face(eot[eot.len() - data..].to_vec());
    assert_eq!(bold.info().family, "STIX Two Text");
    assert!(bold.has_char('R'));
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
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
         [variants.handout]\ntargets = [\"docx\"]\n\n\
         [variants.slides]\ntargets = [\"pptx\"]\n\n\
         [output]\nembed-fonts = {embed}\n"
    );
    let mut world = World::new(&manifest).unwrap();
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
        messages.iter().all(|m| !m.starts_with("embed-fonts")),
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
        let (docx, messages) = compile(&world, Target::Docx);
        assert!(messages.is_empty(), "{messages:?}");
        let table = text(&docx, "word/fontTable.xml");
        assert!(
            table.contains("<w:font w:name=\"XTIX Two Text\">"),
            "{table}"
        );
    }
}

/// The letters of headers and footers are in the subset too, with the
/// digits Word computes page numbers in. The writer sets footers in
/// Word's `Footer` style, in the document's font.
#[test]
fn docx_embeds_the_fonts_of_headers_and_footers() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.handout]\ntargets = [\"docx\"]\n\n[output]\nembed-fonts = true\n";
    let mut world = World::new(manifest).unwrap();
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
