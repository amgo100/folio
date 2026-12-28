//! Word templates (SPEC §11.2, `docx-template`, D-111-1): reading a
//! `.dotx` within limits, and writing a document on it: its styles reused
//! by name, its theme with the document's mapped slots, its page setup and
//! headers where the document sets none, and the mapping report.

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use folio_ooxml::ZipOptions;
use folio_ooxml::docx::{
    BuiltinStyle, Docx, DocxTemplate, DotxError, HeaderFooter, PageSetup, Paragraph,
    ParagraphStyle, Run, RunFormat, Section, read_dotx,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::{ReportItem, ReportStyleKind, StyleOrigin};
use folio_ooxml::template::Limits;
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb};

/// The corpus's template, which `assets/generate.py` writes.
fn school() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/corpus/wordtemplate/assets/school.dotx"
    );
    std::fs::read(path).unwrap()
}

/// A package's entries with one replaced or added.
fn with_entry(file: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(file)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let entry_name = entry.name().unwrap().into_owned();
        if entry_name == name {
            continue;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        out.start_file(entry_name, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(&bytes).unwrap();
    }
    out.start_file(name, zip::write::SimpleFileOptions::default())
        .unwrap();
    out.write_all(data).unwrap();
    out.finish().unwrap().into_inner()
}

fn parts(bytes: &[u8]) -> Vec<(String, String)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect()
}

fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1
}

fn text(style: &str, text: &str, id: u32) -> Paragraph {
    let mut paragraph = Paragraph::new(BuiltinStyle::Normal);
    paragraph.style = style.to_owned();
    paragraph
        .content
        .push(folio_ooxml::docx::Inline::Run(Run::new(
            text,
            ProvenanceId(id),
        )));
    paragraph
}

#[test]
fn reads_what_a_template_lends() {
    let dotx = read_dotx(&school(), Limits::default()).unwrap();
    let styles = dotx.styles.as_ref().unwrap();
    let names: Vec<&str> = styles.styles.iter().map(|s| s.name.as_str()).collect();
    assert!(
        names.contains(&"heading 1") && names.contains(&"KEY TERM"),
        "{names:?}"
    );
    let heading = styles
        .named(
            folio_ooxml::docx::dotx::DotxStyleKind::Paragraph,
            "Heading 1",
        )
        .unwrap();
    assert_eq!(heading.id, "Kop1");
    assert_eq!(heading.run.size, Some(32));
    assert_eq!(heading.paragraph.keep_next, Some(true));
    assert_eq!(styles.run.size, Some(22));
    assert_eq!(styles.paragraph.space_after, Some(120));
    assert_eq!(
        dotx.theme_fonts,
        Some(("Georgia".to_owned(), "Arial".to_owned()))
    );
    assert!(dotx.numbering.is_some());
    let page = dotx.page.unwrap();
    assert_eq!(
        (page.width, page.height, page.top, page.header),
        (12_240, 15_840, 1_080, 567)
    );
    assert!(dotx.title_page);
    assert_eq!(dotx.headers.default.as_deref(), Some("word/header1.xml"));
    assert_eq!(dotx.headers.first.as_deref(), Some("word/header2.xml"));
    assert_eq!(dotx.footers.default.as_deref(), Some("word/footer1.xml"));
    assert!(dotx.parts.contains_key("word/media/crest.png"));
    assert!(!dotx.macros && dotx.unsupported.is_empty());
}

#[test]
fn limits_hold_and_other_files_are_refused() {
    let file = school();
    let tight = |limits: Limits| read_dotx(&file, limits);
    assert!(matches!(
        tight(Limits {
            file_bytes: 100,
            ..Limits::default()
        }),
        Err(DotxError::Limit(_))
    ));
    assert!(matches!(
        tight(Limits {
            entries: 4,
            ..Limits::default()
        }),
        Err(DotxError::Limit(_))
    ));
    assert!(matches!(
        tight(Limits {
            depth: 3,
            ..Limits::default()
        }),
        Err(DotxError::Limit(_))
    ));
    assert_eq!(
        read_dotx(b"not a zip", Limits::default()),
        Err(DotxError::NotZip)
    );
    // A PowerPoint file holds no Word document.
    let deck = folio_ooxml::deck::Deck::default()
        .write(&ZipOptions::default())
        .unwrap()
        .bytes;
    assert_eq!(
        read_dotx(&deck, Limits::default()),
        Err(DotxError::NotDocument)
    );
    // Strict Open XML's namespace is not what Word writes.
    let strict = with_entry(
        &file,
        "word/styles.xml",
        br#"<?xml version="1.0"?><w:styles xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"/>"#,
    );
    assert!(matches!(
        read_dotx(&strict, Limits::default()),
        Err(DotxError::Styles(_))
    ));
}

#[test]
fn macros_and_embedded_objects_are_noted() {
    let file = with_entry(&school(), "word/vbaProject.bin", b"macros");
    assert!(read_dotx(&file, Limits::default()).unwrap().macros);
    let file = with_entry(
        &school(),
        "word/_rels/footer1.xml.rels",
        br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="embeddings/sheet.bin"/></Relationships>"#,
    );
    let dotx = read_dotx(&file, Limits::default()).unwrap();
    assert_eq!(dotx.unsupported, ["word/embeddings/sheet.bin"]);
}

const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// The relationships of a part, all of them external.
fn external(items: &[(&str, &str, &str)]) -> Vec<u8> {
    let items: String = items
        .iter()
        .map(|(id, kind, target)| {
            format!(
                r#"<Relationship Id="{id}" Type="{RELATIONSHIPS}/{kind}" Target="{target}" TargetMode="External"/>"#
            )
        })
        .collect();
    format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{items}</Relationships>"#
    )
    .into_bytes()
}

/// The part a template is refused for reaching outside the document.
fn reaching(file: &[u8]) -> Option<String> {
    match read_dotx(file, Limits::default()) {
        Ok(_) => None,
        Err(DotxError::Outside { part, .. }) => Some(part),
        Err(other) => panic!("{other}"),
    }
}

#[test]
fn a_template_that_reaches_outside_the_document_is_refused() {
    let school = school();
    let footer = "word/_rels/footer1.xml.rels";
    for (kind, target) in [
        ("image", "http://tracker.example/x.png"),
        ("oleObject", "file:///C:/sheet.xlsx"),
        ("hyperlink", "file:///C:/program.exe"),
    ] {
        let file = with_entry(&school, footer, &external(&[("rId1", kind, target)]));
        assert_eq!(
            reaching(&file).as_deref(),
            Some("word/footer1.xml"),
            "{kind}"
        );
    }
    // A field, in each kind of part that is copied as it is.
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let field = r#"<w:p><w:fldSimple w:instr="INCLUDETEXT x"/></w:p>"#;
    for (name, root) in [("word/header1.xml", "hdr"), ("word/styles.xml", "styles")] {
        let markup = format!(r#"<w:{root} xmlns:w="{w}">{field}</w:{root}>"#);
        let file = with_entry(&school, name, markup.as_bytes());
        assert_eq!(reaching(&file).as_deref(), Some(name));
    }
    for name in ["word/numbering.xml", "word/theme/theme1.xml"] {
        let rels = name.replace("numbering.xml", "_rels/numbering.xml.rels");
        let rels = rels.replace("theme1.xml", "_rels/theme1.xml.rels");
        let linked = external(&[("rId1", "image", "http://tracker.example/x.png")]);
        assert_eq!(
            reaching(&with_entry(&school, &rels, &linked)).as_deref(),
            Some(name)
        );
    }
    // Parts that are not copied may name what they like: a document's
    // settings name the template it was made from.
    let settings = external(&[("rId1", "attachedTemplate", "file:///C:/Normal.dotm")]);
    let file = with_entry(&school, "word/_rels/settings.xml.rels", &settings);
    assert_eq!(reaching(&file), None);
}

#[test]
fn links_in_a_template_s_footer_are_written() {
    let links = external(&[
        ("rId1", "hyperlink", "https://school.example/"),
        ("rId2", "hyperlink", "mailto:office@school.example"),
    ]);
    let file = with_entry(&school(), "word/_rels/footer1.xml.rels", &links);
    let docx = Docx {
        template: Some(DocxTemplate::new(Arc::new(
            read_dotx(&file, Limits::default()).unwrap(),
        ))),
        ..Docx::of_paragraphs(vec![text("Normal", "Text.", 1)])
    };
    let written = parts(&docx.write(&ZipOptions::default()).unwrap().bytes);
    let rels = part(&written, "word/_rels/templateFooter1.xml.rels");
    assert!(
        rels.contains("https://school.example/") && rels.contains("mailto:office@school.example"),
        "{rels}"
    );
}

/// The school's template with a picture for its bullets and one in its
/// theme, which `assets/generate.py` writes too.
fn pictures() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/corpus/wordtemplate/assets/pictures.dotx"
    );
    std::fs::read(path).unwrap()
}

/// The targets of a part's relationships, by id, each a part the package
/// holds.
fn targets(parts: &[(String, String)], rels: &str) -> Vec<(String, String)> {
    let dir = rels.split("/_rels/").next().unwrap();
    let value = |rel: &str, key: &str| {
        let rest = rel.split_once(&format!(" {key}=\"")).unwrap().1;
        rest.split('"').next().unwrap().to_owned()
    };
    part(parts, rels)
        .split("<Relationship ")
        .skip(1)
        .map(|rel| {
            let rel = format!(" {rel}");
            let mut path: Vec<&str> = dir.split('/').collect();
            let target = value(&rel, "Target");
            for segment in target.split('/') {
                match segment {
                    "" => path.clear(),
                    ".." => drop(path.pop()),
                    segment => path.push(segment),
                }
            }
            let name = path.join("/");
            part(parts, &name);
            (value(&rel, "Id"), name)
        })
        .collect()
}

/// #1855: the parts a template's numbering and theme name are copied with
/// them, each once, under the ids the markup names them by.
#[test]
fn a_template_s_numbering_and_theme_keep_their_pictures() {
    let dotx = Arc::new(read_dotx(&pictures(), Limits::default()).unwrap());
    assert!(dotx.unsupported.is_empty());
    let mut template = DocxTemplate::new(dotx.clone());
    // The parts are written anew where the document maps a colour.
    template.colors = vec![(ColorSlot::Accent1, Rgb(0x1f, 0x5f, 0xa8))];
    let docx = Docx {
        template: Some(template),
        ..Docx::of_paragraphs(vec![text("Normal", "Text.", 1)])
    };
    let bytes = docx.write(&ZipOptions::default()).unwrap().bytes;
    assert_eq!(bytes, docx.write(&ZipOptions::default()).unwrap().bytes);
    let written = parts(&bytes);

    let theme = targets(&written, "word/theme/_rels/theme1.xml.rels");
    let numbering = targets(&written, "word/_rels/numbering.xml.rels");
    let header = targets(&written, "word/_rels/templateHeader2.xml.rels");
    let media = |n: u32| format!("word/media/template{n}.png");
    assert_eq!(theme, [("rId1".to_owned(), media(1))]);
    assert_eq!(
        numbering,
        [("rId1".to_owned(), media(2)), ("rId2".to_owned(), media(3))]
    );
    // The crest, which a bullet and the first page's header show, once.
    assert_eq!(header, [("rId1".to_owned(), media(3))]);
    for (name, from) in [(1, "paper"), (2, "tick"), (3, "crest")] {
        let from = &dotx.parts[&format!("word/media/{from}.png")];
        assert_eq!(
            part(&written, &media(name)),
            String::from_utf8_lossy(&from.bytes)
        );
    }
    assert!(part(&written, "word/theme/theme1.xml").contains(r#"r:embed="rId1""#));
    let markup = part(&written, "word/numbering.xml");
    assert!(markup.contains(r#"<v:imagedata r:id="rId1""#), "{markup}");
    // The drawn bullet's id is no other drawing's.
    assert!(markup.contains(r#"id="999000""#), "{markup}");
    let first = part(&written, "word/templateHeader2.xml");
    assert!(!first.contains(r#"id="999000""#), "{first}");
}

#[test]
fn a_template_whose_theme_or_numbering_names_another_part_is_noted() {
    let object = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{RELATIONSHIPS}/oleObject" Target="/word/embeddings/sheet.bin"/></Relationships>"#
    );
    for rels in [
        "word/_rels/numbering.xml.rels",
        "word/theme/_rels/theme1.xml.rels",
    ] {
        let file = with_entry(&school(), rels, object.as_bytes());
        let dotx = read_dotx(&file, Limits::default()).unwrap();
        assert_eq!(dotx.unsupported, ["word/embeddings/sheet.bin"], "{rels}");
    }
    // A picture is checked as a header's is: one that links out is refused.
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="http://tracker.example/x.png"/></svg>"#;
    for name in ["word/media/tick.png", "word/media/paper.png"] {
        let file = with_entry(&pictures(), name, svg);
        assert_eq!(reaching(&file).as_deref(), Some(name));
    }
}

/// A document of a title, a heading, a question and a paragraph of
/// Folio's own style, in one section with a footer, and a second section
/// with no furniture.
fn document() -> Docx {
    let mut question = ParagraphStyle::new("Question", "Question");
    question.paragraph.space_before = Some(120);
    let mut running = ParagraphStyle::new("Header", "Running Head");
    running.run.size = Some(16);
    let mut term = ParagraphStyle::character("KeyTerm", "Key Term");
    term.run.bold = Some(true);
    let mut heading = BuiltinStyle::Heading(1).style();
    heading.run.size = Some(28);
    let mut first = text("Normal", "A ", 3);
    first.content.push(folio_ooxml::docx::Inline::Run(Run {
        format: RunFormat {
            style: Some("KeyTerm".into()),
            ..RunFormat::default()
        },
        ..Run::new("resultant force", ProvenanceId(4))
    }));
    let page = PageSetup::default();
    let mut with_footer = Section::new(page);
    with_footer.footers = HeaderFooter {
        default: vec![text("Header", "Forces", 9)],
        ..HeaderFooter::default()
    };
    let bare = Section {
        from: 4,
        ..Section::new(page)
    };
    Docx {
        styles: vec![heading, question, running, term],
        sections: vec![with_footer, bare],
        ..Docx::of_paragraphs(vec![
            text("Title", "Forces", 1),
            text("Heading1", "Newton's laws", 2),
            first,
            text("Question", "Find the acceleration.", 5),
            text("Normal", "The second section.", 6),
        ])
    }
}

#[test]
fn a_document_on_a_template_reuses_its_styles_by_name() {
    let dotx = Arc::new(read_dotx(&school(), Limits::default()).unwrap());
    let mut template = DocxTemplate::new(dotx);
    template.colors = vec![(ColorSlot::Accent1, Rgb(0x1f, 0x5f, 0xa8))];
    template.fonts = vec![(FontSlot::Major, "Source Sans 3".to_owned())];
    let docx = Docx {
        template: Some(template),
        ..document()
    };
    let written = docx.write(&ZipOptions::default()).unwrap();
    let parts = parts(&written.bytes);
    let body = part(&parts, "word/document.xml");
    // The template's styles, under its ids, matched by name in any case.
    assert!(body.contains(r#"<w:pStyle w:val="Titel"/>"#), "{body}");
    assert!(body.contains(r#"<w:pStyle w:val="Kop1"/>"#), "{body}");
    assert!(
        body.contains(r#"<w:pStyle w:val="SchoolQuestion"/>"#),
        "{body}"
    );
    assert!(body.contains(r#"<w:rStyle w:val="SchoolTerm"/>"#), "{body}");
    let styles = part(&parts, "word/styles.xml");
    // The template's part, in the document's language, with Folio's own
    // style after its own, under an id and name of its own: the template
    // has a style `Header`.
    assert!(styles.contains(r#"w:val="en-GB""#), "{styles}");
    assert!(!styles.contains(r#"w:val="en-US""#), "{styles}");
    assert_eq!(styles.matches(r#"w:styleId="Kop1""#).count(), 1);
    assert!(!styles.contains(r#"w:styleId="Heading1""#), "{styles}");
    assert!(
        styles.contains(
            r#"<w:style w:type="paragraph" w:styleId="Header2"><w:name w:val="Running Head"/><w:basedOn w:val="Normal"/>"#
        ),
        "{styles}"
    );
    // The footer's paragraphs name it.
    let footer = part(&parts, "word/footer1.xml");
    assert!(
        footer.contains(r#"<w:pStyle w:val="Header2"/>"#),
        "{footer}"
    );
    // The theme: the template's, with the slots the document maps.
    let theme = part(&parts, "word/theme/theme1.xml");
    assert!(theme.contains(r#"name="Example School""#), "{theme}");
    assert!(
        theme.contains(r#"<a:accent1><a:srgbClr val="1F5FA8"/></a:accent1>"#),
        "{theme}"
    );
    assert!(
        theme.contains(r#"<a:accent2><a:srgbClr val="C00000"/></a:accent2>"#),
        "{theme}"
    );
    assert!(
        theme.contains(r#"<a:latin typeface="Source Sans 3"/>"#),
        "{theme}"
    );
    assert!(theme.contains(r#"<a:latin typeface="Arial"/>"#), "{theme}");
    // Its numbering, which its styles name.
    assert!(part(&parts, "word/numbering.xml").contains("w:abstractNum"));

    // The mapping report.
    let report: Vec<_> = written.report.styles().collect();
    let find = |name: &str| {
        report
            .iter()
            .find_map(|item| match item {
                ReportItem::Style {
                    name: n,
                    kind,
                    origin,
                    id,
                    differences,
                    ..
                } if n == name => Some((*kind, *origin, id.clone(), differences.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{name} not reported: {report:?}"))
    };
    let (kind, origin, id, differences) = find("heading 1");
    assert_eq!(
        (kind, origin, id.as_str()),
        (ReportStyleKind::Paragraph, StyleOrigin::Template, "Kop1")
    );
    // Folio's heading is 14pt in the major font, the template's 16pt,
    // bold and coloured, with space around it.
    for property in ["font-size", "font-weight", "color", "space-before"] {
        assert!(differences.iter().any(|d| d == property), "{differences:?}");
    }
    let (_, origin, id, differences) = find("Running Head");
    assert_eq!((origin, id.as_str()), (StyleOrigin::Folio, "Header2"));
    assert_eq!(differences, ["font-size"]);
    let (kind, origin, id, _) = find("Key Term");
    assert_eq!(
        (kind, origin, id.as_str()),
        (
            ReportStyleKind::Character,
            StyleOrigin::Template,
            "SchoolTerm"
        )
    );
}

#[test]
fn the_larger_parts_of_a_formula_go_by_the_templates_size() {
    use folio_ooxml::omml::{Enlarge, Math};
    let half = |style: &str| {
        let mut paragraph = text(style, "A half ", 1);
        let formula = folio_math::tex::parse(r"\frac12", folio_syntax::Span::detached(), 64);
        paragraph.content.push(folio_ooxml::docx::Inline::Math(
            Math {
                formula: formula.unwrap(),
                number: folio_math::NumberFormat::POINT,
                vector: folio_math::layout::VectorStyle::BoldUpright,
                bold: false,
                line: None,
                display: false,
                enlarge: Some(Enlarge::Word(28)),
                upright_text: false,
                paragraph: false,
                provenance: ProvenanceId(2),
            }
            .into(),
        ));
        paragraph
    };
    let sizes = |style: &str, template: Option<&Arc<folio_ooxml::docx::Dotx>>| {
        let docx = Docx {
            template: template.map(|dotx| DocxTemplate::new(dotx.clone())),
            ..document()
        };
        let docx = Docx {
            body: Docx::of_paragraphs(vec![half(style)]).body,
            sections: Vec::new(),
            ..docx
        };
        let parts = parts(&docx.write(&ZipOptions::default()).unwrap().bytes);
        let body = part(&parts, "word/document.xml");
        body.split("<w:sz w:val=\"")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let school = Arc::new(read_dotx(&school(), Limits::default()).unwrap());
    // 1.4 times 14pt, and 1.4 times the template's 16pt.
    assert_eq!(sizes("Heading1", None), ["39", "39"]);
    assert_eq!(sizes("Heading1", Some(&school)), ["45", "45"]);
    // The document's own style on the template keeps its own size, 8pt.
    assert_eq!(sizes("Header", Some(&school)), ["22", "22"]);
    // A template without `Normal`: its defaults, 15pt.
    let bare = with_styles(&format!(
        r#"<?xml version="1.0"?><w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="30"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#
    ));
    assert_eq!(sizes("Normal", Some(&bare)), ["42", "42"]);
}

#[test]
fn a_document_takes_the_templates_page_and_furniture_where_it_has_none() {
    let dotx = Arc::new(read_dotx(&school(), Limits::default()).unwrap());
    let docx = Docx {
        template: Some(DocxTemplate::new(dotx.clone())),
        ..document()
    };
    let written = parts(&docx.write(&ZipOptions::default()).unwrap().bytes);
    let parts = written;
    let body = part(&parts, "word/document.xml");
    let sections: Vec<&str> = body
        .split("<w:sectPr>")
        .skip(1)
        .map(|s| s.split("</w:sectPr>").next().unwrap())
        .collect();
    assert_eq!(sections.len(), 2, "{body}");
    let rels = part(&parts, "word/_rels/document.xml.rels");
    let find = |section: &str, element: &str, kind: &str| -> Option<String> {
        let needle = format!("<w:{element} w:type=\"{kind}\" r:id=\"");
        let id = section.split(&needle).nth(1)?.split('"').next()?.to_owned();
        let needle = format!("Id=\"{id}\"");
        let rest = rels.split(&needle).nth(1)?;
        Some(
            rest.split("Target=\"")
                .nth(1)?
                .split('"')
                .next()?
                .to_owned(),
        )
    };
    let target =
        |section: &str, element: &str, kind: &str| find(section, element, kind).unwrap_or_default();
    // The first section has a footer of its own, and takes the template's
    // every-page header; the second has neither, and takes the template's
    // headers and footers, its first page's too.
    assert_eq!(
        target(sections[0], "headerReference", "default"),
        "templateHeader1.xml"
    );
    assert_eq!(
        target(sections[0], "footerReference", "default"),
        "footer1.xml"
    );
    assert!(!sections[0].contains("titlePg"), "{}", sections[0]);
    assert_eq!(
        target(sections[1], "headerReference", "default"),
        "templateHeader1.xml"
    );
    assert_eq!(
        target(sections[1], "headerReference", "first"),
        "templateHeader2.xml"
    );
    assert_eq!(
        target(sections[1], "footerReference", "default"),
        "templateFooter1.xml"
    );
    assert!(sections[1].ends_with("<w:titlePg/>"), "{}", sections[1]);
    // The first-page header's picture, with its relationship id and a
    // drawing id of its own.
    let first = part(&parts, "word/templateHeader2.xml");
    assert!(
        first.contains(r#"r:embed="rId1""#) && first.contains(r#"id="1001000""#),
        "{first}"
    );
    let first_rels = part(&parts, "word/_rels/templateHeader2.xml.rels");
    assert!(
        first_rels.contains(r#"Target="media/template1.png""#),
        "{first_rels}"
    );
    assert!(parts.iter().any(|(n, _)| n == "word/media/template1.png"));
    // The template's Letter page and margins.
    assert!(sections[0].contains(r#"<w:pgSz w:w="12240" w:h="15840"/>"#));
    assert!(sections[0].contains(r#"w:top="1080""#));

    // A document that declares its page keeps it.
    let mut template = DocxTemplate::new(dotx);
    template.page_size = true;
    template.margins = true;
    let docx = Docx {
        template: Some(template),
        ..document()
    };
    let kept = self::parts(&docx.write(&ZipOptions::default()).unwrap().bytes);
    let body = part(&kept, "word/document.xml");
    assert!(
        body.contains(r#"<w:pgSz w:w="11906" w:h="16838"/>"#),
        "{body}"
    );
    assert!(body.contains(r#"w:top="1440""#), "{body}");
}

#[test]
fn without_a_template_every_style_is_folios() {
    let written = document().write(&ZipOptions::default()).unwrap();
    let report: Vec<_> = written.report.styles().collect();
    assert!(!report.is_empty());
    assert!(report.iter().all(|item| matches!(
        item,
        ReportItem::Style {
            origin: StyleOrigin::Folio,
            ..
        }
    )));
    // The title, which the document names without defining, too.
    assert!(report.iter().any(|item| matches!(
        item,
        ReportItem::Style { name, id, .. } if name == "Title" && id == "Title"
    )));
}

/// The corpus template with its styles part replaced.
fn with_styles(styles: &str) -> Arc<folio_ooxml::docx::Dotx> {
    let file = with_entry(&school(), "word/styles.xml", styles.as_bytes());
    Arc::new(read_dotx(&file, Limits::default()).unwrap())
}

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

#[test]
fn a_localised_normal_and_an_undeclared_default_font_are_named_as_the_template_has_them() {
    // `Normal` under the id `Standaard`, a default character style that
    // is not marked default, and defaults with an empty `rPr`.
    let styles = format!(
        r#"<?xml version="1.0"?><w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr/></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Standaard"><w:name w:val="Normal"/></w:style><w:style w:type="character" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/></w:style></w:styles>"#
    );
    let docx = Docx {
        template: Some(DocxTemplate::new(with_styles(&styles))),
        ..document()
    };
    let parts = parts(&docx.write(&ZipOptions::default()).unwrap().bytes);
    let xml = part(&parts, "word/styles.xml");
    assert!(
        xml.contains(r#"<w:rPr><w:lang w:val="en-GB"/></w:rPr>"#),
        "{xml}"
    );
    assert!(!xml.contains(r#"<w:next w:val="Normal"/>"#), "{xml}");
    assert!(xml.contains(r#"<w:next w:val="Standaard"/>"#), "{xml}");
    assert!(xml.contains(r#"<w:basedOn w:val="Standaard"/>"#), "{xml}");
    assert_eq!(
        xml.matches(r#"w:styleId="DefaultParagraphFont""#).count(),
        1,
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w:basedOn w:val="DefaultParagraphFont"/>"#),
        "{xml}"
    );
}

#[test]
fn a_part_that_is_header_and_footer_is_related_as_each() {
    let file = school();
    let mut archive = zip::ZipArchive::new(Cursor::new(&file[..])).unwrap();
    let mut document = String::new();
    archive
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut document)
        .unwrap();
    let document = document.replace(
        r#"<w:footerReference w:type="default" r:id="rId12"/>"#,
        r#"<w:footerReference w:type="default" r:id="rId10"/>"#,
    );
    let file = with_entry(&file, "word/document.xml", document.as_bytes());
    let dotx = Arc::new(read_dotx(&file, Limits::default()).unwrap());
    let docx = Docx {
        template: Some(DocxTemplate::new(dotx)),
        ..Docx::of_paragraphs(vec![text("Normal", "Text", 1)])
    };
    let parts = parts(&docx.write(&ZipOptions::default()).unwrap().bytes);
    let rels = part(&parts, "word/_rels/document.xml.rels");
    assert!(rels.contains(r#"Target="templateHeader1.xml""#), "{rels}");
    assert!(rels.contains(r#"Target="templateFooter1.xml""#), "{rels}");
    let types = part(&parts, "[Content_Types].xml");
    assert!(types.contains("/word/templateFooter1.xml"), "{types}");
}

/// A document of a heading and text in the character style linked to it.
fn with_linked(template: Vec<u8>) -> Vec<(String, String)> {
    let dotx = read_dotx(&template, Limits::default()).unwrap();
    let mut heading = BuiltinStyle::Heading(1).style();
    heading.link = Some("Heading1Char".into());
    let mut linked = ParagraphStyle::character("Heading1Char", "Heading 1 Char");
    linked.link = Some("Heading1".into());
    linked.run.size = Some(99);
    linked.based_on = Some("Emphatic".into());
    let emphatic = ParagraphStyle::character("Emphatic", "Emphatic");
    let mut after = Run::new(". ", ProvenanceId(2));
    after.format.style = Some("Heading1Char".into());
    let mut line = Paragraph::new(BuiltinStyle::Normal);
    line.content.push(folio_ooxml::docx::Inline::Run(after));
    let docx = Docx {
        body: vec![
            folio_ooxml::docx::Block::Paragraph(text("Heading1", "Inertia", 1)),
            folio_ooxml::docx::Block::Paragraph(line),
        ],
        styles: vec![heading, emphatic, linked],
        template: Some(DocxTemplate::new(Arc::new(dotx))),
        ..Docx::default()
    };
    parts(&docx.write(&ZipOptions::default()).unwrap().bytes)
}

/// D-1738-1: a linked character style goes with its paragraph style, by
/// the template's link or by one written into the template's style.
#[test]
fn a_linked_style_follows_the_template_s_paragraph_style() {
    let style = |styles: &str, id: &str| -> String {
        let (_, rest) = styles
            .split_once(&format!("w:styleId=\"{id}\""))
            .unwrap_or_else(|| panic!("no style {id}: {styles}"));
        rest.split("</w:style>").next().unwrap().to_owned()
    };
    let entry = "word/styles.xml";
    let sheet = part(&parts(&school()), entry).to_owned();
    let (before, rest) = sheet.split_once("w:styleId=\"Kop1\"").unwrap();
    let (own, rest) = rest.split_once("</w:style>").unwrap();
    // Without its link, if it has one.
    let own = match own.split_once("<w:link ") {
        Some((a, b)) => format!("{a}{}", b.split_once("/>").unwrap().1),
        None => own.to_owned(),
    };
    let bare = format!("{before}w:styleId=\"Kop1\"{own}</w:style>{rest}");

    let written = with_linked(with_entry(&school(), entry, bare.as_bytes()));
    let styles = part(&written, entry);
    let heading = style(styles, "Kop1");
    assert_eq!(heading.matches("link ").count(), 1, "{heading}");
    let at = |tag: &str| heading.find(tag);
    let link = at("<w:link w:val=\"Heading1Char\"/>").unwrap_or_else(|| panic!("{heading}"));
    assert!(at("<w:name ").unwrap() < link, "{heading}");
    for later in ["<w:uiPriority", "<w:qFormat", "<w:pPr", "<w:rPr"] {
        assert!(at(later).is_none_or(|at| link < at), "{later}: {heading}");
    }
    assert!(
        style(styles, "Heading1Char").contains("<w:link w:val=\"Kop1\"/>"),
        "{styles}"
    );
    // In the look of the template's style, not the document's.
    assert!(
        style(styles, "Heading1Char").contains("<w:sz w:val=\"32\"/>"),
        "{styles}"
    );
    // And in all of it: based on none of the document's styles.
    assert!(
        style(styles, "Heading1Char").contains("<w:basedOn w:val=\"DefaultParagraphFont\"/>")
            && !style(styles, "Heading1Char").contains("Emphatic"),
        "{styles}"
    );
    let document = part(&written, "word/document.xml");
    assert!(
        document.contains("<w:rStyle w:val=\"Heading1Char\"/>"),
        "{document}"
    );

    // As the template writes it: an automatic colour is one, and not the
    // base style's, and what Folio does not model comes too.
    let more = "<w:smallCaps/><w:color w:val=\"auto\" w:themeColor=\"accent1\"/><w:u w:val=\"single\"/></w:rPr>";
    let auto = own.replacen("</w:rPr>", more, 1);
    assert_ne!(auto, own);
    let auto = format!("{before}w:styleId=\"Kop1\"{auto}</w:style>{rest}");
    let written = with_linked(with_entry(&school(), entry, auto.as_bytes()));
    let linked = style(part(&written, entry), "Heading1Char");
    assert!(
        linked.contains("<w:smallCaps/><w:color w:val=\"auto\" w:themeColor=\"accent1\"/>"),
        "{linked}"
    );
    assert!(
        linked.contains("<w:u w:val=\"single\"/></w:rPr>"),
        "{linked}"
    );

    // With a link to a style it lacks: the one written stands for it.
    let link = "<w:link w:val=\"Kop1Teken\"/>";
    let own = match own.contains("<w:qFormat/>") {
        true => own.replacen("<w:qFormat/>", &format!("{link}<w:qFormat/>"), 1),
        false => own.replacen("<w:pPr>", &format!("{link}<w:pPr>"), 1),
    };
    let dangling = format!("{before}w:styleId=\"Kop1\"{own}</w:style>{rest}");
    let written = with_linked(with_entry(&school(), entry, dangling.as_bytes()));
    let heading = style(part(&written, entry), "Kop1");
    assert_eq!(heading.matches("<w:link ").count(), 1, "{heading}");
    assert!(
        heading.contains("<w:link w:val=\"Heading1Char\"/>"),
        "{heading}"
    );

    // With a link: the template's own character style, whatever its name.
    let linked = format!(
        "{before}w:styleId=\"Kop1\"{own}</w:style><w:style w:type=\"character\" \
         w:styleId=\"Kop1Teken\"><w:name w:val=\"Kop 1 Teken\"/><w:link w:val=\"Kop1\"/></w:style>{rest}"
    );
    let written = with_linked(with_entry(&school(), entry, linked.as_bytes()));
    let document = part(&written, "word/document.xml");
    assert!(
        document.contains("<w:rStyle w:val=\"Kop1Teken\"/>"),
        "{document}"
    );
    assert!(
        !part(&written, entry).contains("Heading1Char"),
        "{written:?}"
    );
}

/// A character style added for a paragraph style of the template's follows
/// the template's chain: it says what that style says itself, on the one
/// linked to that style's base (#1784).
#[test]
fn a_linked_style_follows_the_template_s_chain() {
    let paragraph = |id: &str, name: &str, base: &str, more: &str| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="{base}"/>{more}</w:style>"#
        )
    };
    let sheet = |middle: &str, top: &str| {
        format!(
            r#"<?xml version="1.0"?><w:styles xmlns:w="{W}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:i/></w:rPr></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/></w:style>{}{middle}{top}</w:styles>"#,
            paragraph(
                "Kop1",
                "heading 1",
                "Kop2",
                r#"<w:rPr><w:b w:val="0"/></w:rPr>"#
            ),
        )
    };
    let written = |styles: &str| -> String {
        let file = with_entry(&school(), "word/styles.xml", styles.as_bytes());
        part(&with_linked(file), "word/styles.xml").to_owned()
    };
    let style = |styles: &str, id: &str| -> String {
        let (_, rest) = styles
            .split_once(&format!("w:styleId=\"{id}\">"))
            .unwrap_or_else(|| panic!("no style {id}: {styles}"));
        rest.split("</w:style>").next().unwrap().to_owned()
    };
    let middle = paragraph("Kop2", "heading 2", "Top", "");
    let look = "<w:rPr><w:b/><w:u w:val=\"single\"/></w:rPr>";

    // One for each style of the chain, below the default one.
    let styles = written(&sheet(&middle, &paragraph("Top", "Top", "Normal", look)));
    assert_eq!(
        style(&styles, "Heading1Char"),
        r#"<w:name w:val="Heading 1 Char"/><w:basedOn w:val="Heading2Char"/><w:link w:val="Kop1"/><w:rPr><w:b w:val="0"/></w:rPr>"#
    );
    assert_eq!(
        style(&styles, "Heading2Char"),
        r#"<w:name w:val="Heading 2 Char"/><w:basedOn w:val="TopChar"/><w:link w:val="Kop2"/>"#
    );
    assert_eq!(
        style(&styles, "TopChar"),
        format!(
            r#"<w:name w:val="Top Char"/><w:basedOn w:val="DefaultParagraphFont"/><w:link w:val="Top"/>{look}"#
        )
    );
    for (id, link) in [("Kop2", "Heading2Char"), ("Top", "TopChar")] {
        let link = format!(r#"<w:link w:val="{link}"/>"#);
        assert!(style(&styles, id).contains(&link), "{styles}");
    }
    assert!(!style(&styles, "Normal").contains("w:link"), "{styles}");

    // The template's own where it links one, and none past it.
    let top = paragraph("Top", "Top", "Normal", r#"<w:link w:val="TopTeken"/>"#);
    let own = r#"<w:style w:type="character" w:styleId="TopTeken"><w:name w:val="Top Teken"/><w:link w:val="Top"/></w:style>"#;
    let styles = written(&sheet(&middle, &format!("{top}{own}")));
    assert!(
        style(&styles, "Heading2Char").contains(r#"<w:basedOn w:val="TopTeken"/>"#),
        "{styles}"
    );
    assert!(!styles.contains("TopChar"), "{styles}");

    // What that one lacks of its paragraph style's look comes with it.
    let top = paragraph(
        "Top",
        "Top",
        "Normal",
        &format!(r#"<w:link w:val="TopTeken"/>{look}"#),
    );
    let bold = own.replace("</w:style>", "<w:rPr><w:b/></w:rPr></w:style>");
    let styles = written(&sheet(&middle, &format!("{top}{bold}")));
    assert!(
        style(&styles, "Heading2Char").ends_with(r#"<w:rPr><w:u w:val="single"/></w:rPr>"#),
        "{styles}"
    );

    // A long chain is followed so far, with the look of the rest.
    let long: String = (0..200)
        .map(|n| match n {
            199 => paragraph("L199", "L199", "Normal", look),
            _ => paragraph(
                &format!("L{n}"),
                &format!("L{n}"),
                &format!("L{}", n + 1),
                "",
            ),
        })
        .collect();
    let styles = written(&sheet(&paragraph("Kop2", "heading 2", "L0", ""), &long));
    assert_eq!(styles.matches("Char\"><w:name").count(), 64, "{styles}");
    let last = style(&styles, "L61Char");
    assert!(
        last.contains(r#"<w:basedOn w:val="DefaultParagraphFont"/>"#) && last.ends_with(look),
        "{last}"
    );

    // Styles based on each other end somewhere.
    let round = paragraph("Kop2", "heading 2", "Kop1", "");
    let styles = written(&sheet(&round, ""));
    assert!(
        style(&styles, "Heading2Char").contains(r#"<w:basedOn w:val="DefaultParagraphFont"/>"#),
        "{styles}"
    );
}
