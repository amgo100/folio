//! DOCX builds on a Word template (SPEC §11.2, `docx-template`, D-111-1):
//! the document's root names a `.dotx` file, relative to the stylesheet,
//! whose styles the document reuses by name; a variant can name another
//! or none; a file Folio cannot use is an error at the declaration, and
//! the document keeps Folio's own styles.

use std::io::{Cursor, Read, Write};

use folio::{Name, Severity, Target, World};

/// The corpus's template, which `assets/generate.py` writes.
fn school() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/corpus/wordtemplate/assets/school.dotx"
    ))
    .unwrap()
}

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.sheet]\ntargets = [\"docx\", \"pdf\"]\n\n\
                        [variants.plain]\ntargets = [\"docx\"]\nstyles = [\"styles/plain.fsty\"]\n";

const TEXT: &str = "#doc(title: [Forces])\n\n= Newton's laws\n\nA resultant force.\n";

fn world(styles: &str, template: Option<Vec<u8>>) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("styles/main.fsty", styles).unwrap();
    world
        .set_source("styles/plain.fsty", "doc { docx-template: none; }\n")
        .unwrap();
    world.set_source("main.fol", TEXT).unwrap();
    if let Some(bytes) = template {
        world.set_file("templates/school.dotx", bytes).unwrap();
    }
    world
}

type Parts = Vec<(String, String)>;
type Diagnostics = Vec<(Severity, String, Option<String>)>;

fn compile(world: &World, variant: &str, target: Target) -> (Parts, Diagnostics) {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, target, Some(&variant)).unwrap();
    let diagnostics = compiled
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.severity,
                d.message.to_string(),
                d.code.as_ref().map(|c| c.to_string()),
            )
        })
        .collect();
    let mut parts = Vec::new();
    if let Some(bytes) = compiled.output
        && target == Target::Docx
    {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            parts.push((name, String::from_utf8_lossy(&data).into_owned()));
        }
    }
    (parts, diagnostics)
}

fn part<'a>(parts: &'a Parts, name: &str) -> &'a str {
    &parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1
}

const STYLES: &str = "doc { docx-template: \"../templates/school.dotx\"; }\n";

#[test]
fn a_document_reuses_its_templates_styles() {
    let world = world(STYLES, Some(school()));
    let (parts, diagnostics) = compile(&world, "sheet", Target::Docx);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let body = part(&parts, "word/document.xml");
    assert!(body.contains(r#"<w:pStyle w:val="Titel"/>"#), "{body}");
    assert!(body.contains(r#"<w:pStyle w:val="Kop1"/>"#), "{body}");
    let styles = part(&parts, "word/styles.xml");
    assert!(styles.contains(r#"w:styleId="SchoolQuestion""#), "{styles}");
    // The template's page and headers, as the stylesheet sets neither.
    assert!(
        body.contains(r#"<w:pgSz w:w="12240" w:h="15840"/>"#),
        "{body}"
    );
    assert!(parts.iter().any(|(n, _)| n == "word/templateHeader1.xml"));
    // A PDF build does not read the template.
    let (_, diagnostics) = compile(&world, "sheet", Target::Pdf);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_variant_can_write_on_folios_own_styles() {
    let world = world(STYLES, Some(school()));
    let (parts, diagnostics) = compile(&world, "plain", Target::Docx);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let styles = part(&parts, "word/styles.xml");
    assert!(!styles.contains("SchoolQuestion"), "{styles}");
    assert!(part(&parts, "word/document.xml").contains(r#"<w:pStyle w:val="Heading1"/>"#));
}

#[test]
fn a_declared_page_is_the_documents_own() {
    let styles = format!("{STYLES}page {{ page-size: A5; }}\n");
    let world = world(&styles, Some(school()));
    let (parts, _) = compile(&world, "sheet", Target::Docx);
    let body = part(&parts, "word/document.xml");
    assert!(
        body.contains(r#"<w:pgSz w:w="8391" w:h="11906"/>"#),
        "{body}"
    );
    // No margin is declared: the template's.
    assert!(body.contains(r#"w:top="1080""#), "{body}");
}

fn errors(diagnostics: &Diagnostics, code: &str) -> Vec<String> {
    diagnostics
        .iter()
        .filter(|(s, _, c)| *s == Severity::Error && c.as_deref() == Some(code))
        .map(|(_, m, _)| m.clone())
        .collect()
}

#[test]
fn a_missing_or_broken_template_is_an_error_at_the_declaration() {
    let (parts, diagnostics) = compile(&world(STYLES, None), "sheet", Target::Docx);
    assert_eq!(
        errors(&diagnostics, "docx-template"),
        ["the template `templates/school.dotx` does not exist"],
        "{diagnostics:?}"
    );
    // The document keeps Folio's own styles.
    if !parts.is_empty() {
        assert!(!part(&parts, "word/styles.xml").contains("SchoolQuestion"));
    }
    let (_, diagnostics) = compile(
        &world(STYLES, Some(b"not a zip".to_vec())),
        "sheet",
        Target::Docx,
    );
    assert_eq!(
        errors(&diagnostics, "docx-template"),
        [
            "cannot use the template `templates/school.dotx`: the template is not a Word file (no zip archive)"
        ],
        "{diagnostics:?}"
    );
}

#[test]
fn wrong_values_are_errors_in_the_stylesheet() {
    let world = world("doc { docx-template: 12; }\n", Some(school()));
    let (_, diagnostics) = compile(&world, "sheet", Target::Docx);
    assert!(
        diagnostics
            .iter()
            .any(|(s, m, _)| *s == Severity::Error
                && m.starts_with("wrong value for `docx-template`")),
        "{diagnostics:?}"
    );
    let world = world_outside();
    let (_, diagnostics) = compile(&world, "sheet", Target::Docx);
    assert!(
        diagnostics
            .iter()
            .any(|(_, m, _)| m
                == "`docx-template`: `../../school.dotx` is not a file of the project"),
        "{diagnostics:?}"
    );
}

fn world_outside() -> World {
    world(
        "doc { docx-template: \"../../school.dotx\"; }\n",
        Some(school()),
    )
}

/// The template with a part added, or in place of its own of that name.
fn school_with(part: &str, bytes: &[u8]) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(school())).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        if name == part {
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        out.start_file(name, options).unwrap();
        out.write_all(&data).unwrap();
    }
    out.start_file(part, options).unwrap();
    out.write_all(bytes).unwrap();
    out.finish().unwrap().into_inner()
}

#[test]
fn a_template_that_reaches_outside_the_document_is_an_error() {
    let header = r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:fldSimple w:instr="INCLUDEPICTURE &quot;http://tracker.example/x.png&quot;"/></w:p></w:hdr>"#;
    let file = school_with("word/header1.xml", header.as_bytes());
    let (parts, diagnostics) = compile(&world(STYLES, Some(file)), "sheet", Target::Docx);
    assert_eq!(
        errors(&diagnostics, "docx-template"),
        [
            "cannot use the template `templates/school.dotx`: the template's part \
             `word/header1.xml` reaches outside the document: a field that reads another file \
             or address (`INCLUDEPICTURE`)"
        ]
    );
    // The document is written with Folio's own styles.
    assert!(!parts.iter().any(|(_, xml)| xml.contains("tracker.example")));
}

#[test]
fn macros_are_left_out_with_a_warning() {
    let file = school_with("word/vbaProject.bin", b"macros");
    let (parts, diagnostics) = compile(&world(STYLES, Some(file)), "sheet", Target::Docx);
    assert_eq!(
        diagnostics
            .iter()
            .map(|(s, m, c)| (*s, m.as_str(), c.as_deref()))
            .collect::<Vec<_>>(),
        [(
            Severity::Warning,
            "the template `templates/school.dotx` holds macros, which are left out",
            Some("docx-template")
        )]
    );
    assert!(!parts.iter().any(|(n, _)| n.contains("vbaProject")));
}

#[test]
fn a_token_can_name_the_template() {
    let styles = "$school: \"../templates/school.dotx\";\ndoc { docx-template: $school; }\n";
    let (parts, diagnostics) = compile(&world(styles, Some(school())), "sheet", Target::Docx);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(part(&parts, "word/styles.xml").contains("SchoolQuestion"));
}

/// A document on the template with numbered items, a table and justified
/// text whose headings do not hyphenate (#1078).
fn world_of_lists() -> World {
    let mut world = world(
        "doc { docx-template: \"../templates/school.dotx\"; justify: true; }\n\
         heading { hyphenate: false; }\n",
        Some(school()),
    );
    world
        .set_source(
            "main.fol",
            "= Newton's laws\n\nA resultant force accelerates a body.\n\n\
             + First law\n+ Second law\n+ Third law\n\n\
             #grid[\n| Law | Statement |\n|---|---|\n| First | Inertia |\n]\n",
        )
        .unwrap();
    world
}

#[test]
fn on_a_template_list_styles_continue_and_new_tables_take_the_default_style() {
    let world = world_of_lists();
    let (parts, diagnostics) = compile(&world, "sheet", Target::Docx);
    assert!(
        diagnostics.iter().all(|(s, ..)| *s != Severity::Error),
        "{diagnostics:?}"
    );
    let body = part(&parts, "word/document.xml");
    let styles = part(&parts, "word/styles.xml");
    let settings = part(&parts, "word/settings.xml");
    // The enumerated items' style is its own next style.
    let item = body
        .split("<w:p>")
        .find(|p| p.contains("<w:numPr>") && p.contains("First law"))
        .unwrap_or_else(|| panic!("{body}"));
    let at = item.find(r#"<w:pStyle w:val=""#).unwrap() + r#"<w:pStyle w:val=""#.len();
    let id = &item[at..at + item[at..].find('"').unwrap()];
    let style = &styles[styles.find(&format!(r#"w:styleId="{id}""#)).unwrap()..];
    let style = &style[..style.find("</w:style>").unwrap()];
    assert!(
        style.contains(&format!(r#"<w:next w:val="{id}"/>"#)),
        "{style}"
    );
    // Word's Insert Table gives the document's default table style,
    // although the template has a default table style of its own
    // (`TableNormal`).
    assert!(body.contains("<w:tblStyle "), "{body}");
    assert!(
        settings.contains(r#"<w:defaultTableStyle w:val="FolioTable"/>"#),
        "{settings}"
    );
    assert!(styles.contains(r#"w:styleId="FolioTable""#), "{styles}");
    assert!(settings.contains("<w:autoHyphenation/>"), "{settings}");
}

#[test]
fn a_reused_style_that_hyphenates_otherwise_is_reported() {
    let world = world_of_lists();
    let key = folio::BuildKey {
        target: Target::Docx,
        variant: Some(Name::new("sheet").unwrap()),
        version: None,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    let heading = reports[0]
        .items
        .iter()
        .find_map(|item| match &item.item {
            folio::ReportItem::Style {
                name, differences, ..
            } if name == "heading 1" => Some(differences.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{:?}", reports[0].items));
    // Word hyphenates the template's `heading 1`, which says nothing of
    // it; Folio's headings do not hyphenate.
    assert!(heading.iter().any(|d| d == "hyphenate"), "{heading:?}");
}

/// A page backdrop (SPEC §7.1) is left out, and reported, where the template
/// gives the pages their headers or their size, which stay as they are; it
/// is drawn on a page and with a header of the document's own.
#[test]
fn a_backdrop_gives_way_to_the_templates_page_and_headers() {
    const BACKDROP: &str = "page { backdrop: shape(rect((0%, 0%), (100%, 5mm))); }\n";
    const MARGINS: &str = "page { page-size: A5; margin-top: 20mm; margin-bottom: 20mm; \
                           margin-inner: 20mm; margin-outer: 20mm; }\n";
    const HEADER: &str = "page header { content: \"Mechanics\"; }\n";
    let backed = |styles: &str| {
        let world = world(&format!("{STYLES}{BACKDROP}{styles}"), Some(school()));
        let (parts, _) = compile(&world, "sheet", Target::Docx);
        let key = folio::BuildKey {
            variant: Name::new("sheet"),
            version: None,
            target: Target::Docx,
        };
        let report = &folio::export_report(&world, [key]).unwrap()[0];
        let omitted = report.items.iter().any(|item| {
            matches!(&item.item, folio::ReportItem::Unsupported { property, .. }
                if property == "backdrop")
        });
        let drawn = parts.iter().any(|(_, xml)| xml.contains("Folio: backdrop"));
        let theirs = parts.iter().any(|(n, _)| n == "word/templateHeader1.xml");
        (drawn, omitted, theirs)
    };
    assert_eq!(backed(""), (false, true, true));
    assert_eq!(backed(MARGINS), (false, true, true));
    assert_eq!(backed(HEADER), (false, true, false));
    assert_eq!(backed(&format!("{MARGINS}{HEADER}")), (true, false, false));
}

/// A backdrop stands where the template's style, not the stylesheet's
/// spaces, has Word set its paragraph (#1730).
#[test]
fn a_backdrop_stands_by_the_templates_spaces() {
    let offset = |before: &str| {
        let styles =
            format!("{STYLES}heading {{ background-grid: 5mm; space-before: {before}; }}\n");
        let (parts, _) = compile(&world(&styles, Some(school())), "sheet", Target::Docx);
        let body = part(&parts, "word/document.xml");
        let from = "<wp:positionV relativeFrom=\"paragraph\"><wp:posOffset>";
        let (_, at) = body.split_once(from).expect(body);
        at.split_once('<').unwrap().0.parse::<i64>().unwrap()
    };
    assert_eq!(offset("9pt"), offset("40pt"));
}

#[test]
fn a_shifted_frame_counts_from_the_templates_indent() {
    // The template's `question` has its own border and no indent from the
    // end, so of two neighbours the second stands a twip in from there, not
    // from where the document's own border would set it (#1740).
    let mut world = world(
        &format!(
            "{STYLES}note {{ export-name: \"question\"; border: 1pt solid #112233; \
             padding: 5pt; }}\n"
        ),
        Some(school()),
    );
    world
        .set_source(
            "main.fol",
            "#element note() { kind: block }\n\n#note[One.]\n\n#note[Two.]\n\n#note[Three.]\n",
        )
        .unwrap();
    let (parts, _) = compile(&world, "sheet", Target::Docx);
    let styles = part(&parts, "word/styles.xml");
    let at = styles
        .find(r#"<w:basedOn w:val="SchoolQuestion"/>"#)
        .unwrap();
    let style = &styles[at..at + styles[at..].find("</w:style>").unwrap()];
    assert!(style.contains(r#"<w:ind w:right="1"/>"#), "{style}");
    assert!(!style.contains("w:pBdr"), "{style}");
}

#[test]
fn padding_counts_from_the_templates_indent() {
    // The template's `question` as a base of a style that stands in: 30pt
    // further in than the template's own paragraphs (D-1752-1).
    let text = "#element note() { kind: block }\n\n#note[One.]\n\n#note(class: \"in\")[Two.]\n";
    let styles = "note { export-name: \"question\"; }\n.in { padding-start: 30pt; }\n";
    let mut world = world(&format!("{STYLES}{styles}"), Some(school()));
    world.set_source("main.fol", text).unwrap();
    let (parts, _) = compile(&world, "sheet", Target::Docx);
    let sheet = part(&parts, "word/styles.xml");
    let left = |style: &str| -> i32 {
        let ind = style.split_once("<w:ind ").map(|(_, i)| i);
        let value = ind.and_then(|i| i.split("/>").next()?.split_once("w:left=\""));
        value.map_or(0, |(_, v)| v.split('"').next().unwrap().parse().unwrap())
    };
    let from = |at: usize| &sheet[at..at + sheet[at..].find("</w:style>").unwrap()];
    let own = from(sheet.find(r#"w:styleId="SchoolQuestion""#).unwrap());
    let inner = from(
        sheet
            .find(r#"<w:basedOn w:val="SchoolQuestion"/>"#)
            .unwrap(),
    );
    assert_eq!(left(inner), left(own) + 600, "{own}\n{inner}");
}

/// A style less far in than its base stays at the template's edge, not in
/// the margin before it (D-1752-1).
#[test]
fn less_padding_than_the_base_does_not_pass_the_templates_edge() {
    let text = "#element note() { kind: block }\n\n#note[One.]\n\n#note[Two.]\n\n\
                #note(class: \"out\")[Three.]\n";
    let styles = "note { export-name: \"question\"; padding-start: 30pt; }\n\
                  .out { padding-start: 5pt; }\n";
    let mut world = world(&format!("{STYLES}{styles}"), Some(school()));
    world.set_source("main.fol", text).unwrap();
    let (parts, _) = compile(&world, "sheet", Target::Docx);
    for name in ["word/styles.xml", "word/document.xml"] {
        assert!(!part(&parts, name).contains("w:left=\"-"), "{name}");
    }
}

#[test]
fn a_frame_in_a_style_of_the_templates_stays_words() {
    // The template's style would stand for the one that sets the text in
    // from shapes behind it (D-1767-1).
    let text = "#element method() { kind: block\n body: blocks }\n\
                #method[One.\n\n$ a = b $\n\nTwo.]\n";
    for (name, drawn) in [("Question", false), ("Method", true)] {
        let styles = format!(
            "{STYLES}method {{ border: 1pt solid #112233; padding: 6pt; export-name: \"{name}\"; }}\n"
        );
        let mut world = world(&styles, Some(school()));
        world.set_source("main.fol", text).unwrap();
        let (parts, diagnostics) = compile(&world, "sheet", Target::Docx);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let body = part(&parts, "word/document.xml");
        assert_eq!(body.contains("method backdrop"), drawn, "{name}: {body}");
    }
}

/// A template without styles leaves the document Folio's own, whose lines
/// say where a margin note stands (#1819).
#[test]
fn a_note_stands_alike_on_a_template_without_styles() {
    let mut archive = zip::ZipArchive::new(Cursor::new(school())).unwrap();
    let rels = "word/_rels/document.xml.rels";
    let mut links = String::new();
    (archive.by_name(rels).unwrap().read_to_string(&mut links)).unwrap();
    let at = links.find("/styles\"").unwrap();
    let from = links[..at].rfind("<Relationship ").unwrap();
    let to = at + links[at..].find("/>").unwrap() + 2;
    links.replace_range(from..to, "");
    let plain = school_with(rels, links.as_bytes());
    let offset = |sheet: &str| {
        let styles = format!(
            "{sheet}page {{ margin-outer: 60mm; margin-column: outer, width 40mm, gap 5mm; }}\n\
             paragraph {{ leading: 12pt; }}\n"
        );
        let mut world = world(&styles, Some(plain.clone()));
        world
            .set_source("main.fol", "Words.\n\nThe line#sidenote[A note.] of it.\n")
            .unwrap();
        let (parts, _) = compile(&world, "sheet", Target::Docx);
        let document = part(&parts, "word/document.xml");
        let at = document.find("<wp:positionV").unwrap();
        let at = at + document[at..].find("<wp:posOffset>").unwrap() + 14;
        document[at..at + document[at..].find('<').unwrap()].to_owned()
    };
    assert_eq!(offset(STYLES), offset(""));
}

#[test]
fn the_line_above_footnotes_is_a_third_of_the_templates_text() {
    let mut world = world(STYLES, Some(school()));
    let text = "A period.#footnote[Galileo noticed it.]\n";
    world.set_source("main.fol", text).unwrap();
    let (parts, _) = compile(&world, "exam", Target::Docx);
    let notes = part(&parts, "word/footnotes.xml");
    // Letter paper with margins of 54pt: 504pt of text, less a third.
    assert!(notes.contains(r#"w:right="6720""#), "{notes}");
}

/// A widened header keeps to the text on a page whose margins the template
/// gives, which may not hold it, and the export report says so (D-2051-2).
#[test]
fn a_widened_header_keeps_to_the_template_s_margins() {
    let widened = "page { margin-column: outer, width 10mm, gap 5mm; }\n\
                   page header { content: \"Physics\"; extend: outer; }\n";
    let look = |styles: &str| {
        let world = world(styles, Some(school()));
        let (parts, _) = compile(&world, "sheet", Target::Docx);
        let reaches = parts
            .iter()
            .any(|(name, xml)| name.starts_with("word/header") && xml.contains("w:right=\"-"));
        let key = folio::BuildKey {
            variant: Some(Name::new("sheet").unwrap()),
            version: None,
            target: Target::Docx,
        };
        let reports = folio::export_report(&world, [key]).unwrap();
        let said = reports[0].items.iter().any(|item| {
            matches!(&item.item, folio::ReportItem::Unsupported { property, .. }
                if property == "extend")
        });
        (reaches, said)
    };
    assert_eq!(look(&format!("{STYLES}{widened}")), (false, true));
    // Not on a page the document sets, whatever the template's `header`
    // style says.
    let own = "page { page-size: A4; margin-top: 20mm; margin-bottom: 20mm; \
               margin-inner: 20mm; margin-outer: 40mm; }\n";
    assert_eq!(look(&format!("{STYLES}{own}{widened}")), (true, false));
}

/// The items of a widened header stand at its own tab stops, not at those
/// of the template's header style, which Word's own style has.
#[test]
fn a_widened_header_clears_the_template_s_tab_stops() {
    let mut archive = zip::ZipArchive::new(Cursor::new(school())).unwrap();
    let mut styles = String::new();
    (archive.by_name("word/styles.xml").unwrap())
        .read_to_string(&mut styles)
        .unwrap();
    let at = styles.find("<w:name w:val=\"header\"").unwrap();
    let end = at + styles[at..].find("</w:style>").unwrap();
    let own = styles[at..end].find("<w:pPr>").map(|i| at + i + 7);
    let tabs = "<w:tabs><w:tab w:val=\"center\" w:pos=\"4513\"/>\
                <w:tab w:val=\"right\" w:pos=\"9026\"/></w:tabs>";
    match own {
        Some(own) => styles.insert_str(own, tabs),
        None => styles.insert_str(end, &format!("<w:pPr>{tabs}</w:pPr>")),
    }
    let template = school_with("word/styles.xml", styles.as_bytes());
    let sheet = format!(
        "{STYLES}page {{ page-size: A4; margin-top: 20mm; margin-bottom: 20mm; \
         margin-inner: 20mm; margin-outer: 60mm; margin-column: outer, width 40mm, gap 5mm; }}\n\
         page header {{ extend: outer; }}\n\
         page header start {{ content: \"Physics\"; }}\n\
         page header end {{ content: \"Quiz\"; }}\n"
    );
    let (parts, _) = compile(&world(&sheet, Some(template)), "sheet", Target::Docx);
    let header = (parts.iter())
        .find(|(name, xml)| name.starts_with("word/header") && xml.contains(">Physics<"))
        .unwrap();
    for stop in [4_513, 9_026] {
        let clear = format!("<w:tab w:val=\"clear\" w:pos=\"{stop}\"/>");
        assert!(header.1.contains(&clear), "{}", header.1);
    }
}

/// *Turn over* counts the pages as the field `PAGE` does: a template that
/// lends a header takes away the start at 0 of a document whose first page
/// is not counted, so it is left out there (#1027).
#[test]
fn turn_over_is_not_counted_wrongly_under_a_template_s_header() {
    let turns = |styles: &str| {
        let mut world = world(&format!("{STYLES}{styles}"), Some(school()));
        let manifest = format!("[components]\nexam = {{}}\n\n{MANIFEST}");
        world.set_manifest(&manifest).unwrap();
        world.set_office_mode(folio::OfficeMode::Editable);
        let (parts, _) = compile(&world, "sheet", Target::Docx);
        (parts.iter()).any(|(name, xml)| name.contains("footer") && xml.contains("Turn over"))
    };
    let footer = "page footer { content: turn-over(); }\n";
    assert!(turns(footer));
    let cover = format!("{footer}page:first {{ page-numbering: none; }}\n");
    assert!(!turns(&cover));
    // Not where the document has a header of its own.
    assert!(turns(&format!(
        "{cover}page header {{ content: \"Physics\"; }}\n"
    )));
}
