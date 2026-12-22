//! The sections of a Word document (SPEC §11.2): each section's
//! properties at the end of its last paragraph, header and footer parts
//! written once for each content, and sections that would hold nothing
//! left out.

use std::io::{Cursor, Read};

use folio_ooxml::ZipOptions;
use folio_ooxml::docx::{
    Docx, Field, HeaderFooter, Inline, Omitted, PageSetup, Paragraph, Run, RunFormat, Section,
    SectionStart,
};
use folio_ooxml::provenance::{Emitted, ProvenanceId};
use folio_ooxml::report::ReportItem;

fn text(text: &str, id: u32) -> Paragraph {
    Paragraph {
        content: vec![Inline::Run(Run::new(text, ProvenanceId(id)))],
        ..Paragraph::default()
    }
}

fn footer() -> Vec<Paragraph> {
    vec![Paragraph {
        content: vec![
            Inline::Run(Run::new("Page ", ProvenanceId(9))),
            Inline::Field(Field {
                instruction: "PAGE".into(),
                result: "1".into(),
                format: RunFormat::default(),
                provenance: ProvenanceId(9),
            }),
        ],
        ..Paragraph::new("Footer")
    }]
}

fn landscape() -> PageSetup {
    let page = PageSetup::default();
    PageSetup {
        width: page.height,
        height: page.width,
        ..page
    }
}

fn parts(docx: &Docx) -> (Vec<(String, String)>, folio_ooxml::Written) {
    let written = docx.write(&ZipOptions::default()).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(written.bytes.clone())).unwrap();
    let parts = (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect();
    (parts, written)
}

fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts.iter().find(|(n, _)| n == name).unwrap().1
}

fn document(sections: Vec<Section>) -> Docx {
    Docx {
        sections,
        ..Docx::of_paragraphs(vec![text("One", 1), text("Two", 2), text("Three", 3)])
    }
}

fn section(from: usize, page: PageSetup) -> Section {
    Section {
        from,
        footers: HeaderFooter {
            default: footer(),
            ..HeaderFooter::default()
        },
        ..Section::new(page)
    }
}

#[test]
fn each_section_ends_at_its_last_paragraph() {
    let docx = document(vec![
        section(0, PageSetup::default()),
        Section {
            start: SectionStart::OddPage,
            ..section(1, landscape())
        },
        section(2, PageSetup::default()),
    ]);
    let (parts, written) = parts(&docx);
    let document = part(&parts, "word/document.xml");
    // One's paragraph ends the first section, Two's the landscape one, and
    // the body's last `w:sectPr` is the third's.
    let one = document.find(">One<").unwrap();
    let two = document.find(">Two<").unwrap();
    let three = document.find(">Three<").unwrap();
    let starts: Vec<usize> = document
        .match_indices("<w:sectPr>")
        .map(|(at, _)| at)
        .collect();
    assert_eq!(starts.len(), 3, "{document}");
    assert!(starts[0] < one && one < starts[1] && starts[1] < two && three < starts[2]);
    assert!(document[starts[1]..two].contains(r#"<w:type w:val="oddPage"/>"#));
    assert!(document[starts[1]..two].contains(r#"w:orient="landscape""#));
    // The first section says nothing of how it starts.
    assert!(!document[starts[0]..one].contains("<w:type "));
    // The three sections share one footer part.
    let footers: Vec<&String> = parts
        .iter()
        .map(|(n, _)| n)
        .filter(|n| n.starts_with("word/footer"))
        .collect();
    assert_eq!(footers, ["word/footer1.xml"]);
    assert_eq!(
        document
            .matches(r#"<w:footerReference w:type="default" r:id=""#)
            .count(),
        3,
        "{document}"
    );
    // Its runs are in the provenance log, under its part.
    assert!(
        written.provenance.entries().iter().any(|e| {
            e.part == "/word/footer1.xml" && e.emitted == Emitted::Run("Page ".into())
        })
    );
}

#[test]
fn sections_that_would_hold_nothing_are_left_out() {
    // A section that starts where the next does, and one past the body's
    // end, hold no block.
    let docx = document(vec![
        section(0, PageSetup::default()),
        section(1, landscape()),
        section(1, PageSetup::default()),
        section(3, landscape()),
    ]);
    let (parts, _) = parts(&docx);
    let document = part(&parts, "word/document.xml");
    assert_eq!(document.matches("<w:sectPr>").count(), 2, "{document}");
    assert!(!document.contains("landscape"), "{document}");
}

#[test]
fn a_first_section_that_holds_nothing_gives_way_to_the_next() {
    let docx = document(vec![
        section(0, PageSetup::default()),
        Section {
            start: SectionStart::OddPage,
            ..section(0, landscape())
        },
    ]);
    let (parts, _) = parts(&docx);
    let document = part(&parts, "word/document.xml");
    assert_eq!(document.matches("<w:sectPr>").count(), 1, "{document}");
    assert!(document.contains("landscape"), "{document}");
    assert!(!document.contains("<w:type "), "{document}");
}

#[test]
fn a_document_without_sections_has_one_of_its_page() {
    let docx = Docx {
        page: landscape(),
        ..document(Vec::new())
    };
    let (parts, _) = parts(&docx);
    let document = part(&parts, "word/document.xml");
    assert_eq!(document.matches("<w:sectPr>").count(), 1, "{document}");
    assert!(document.contains(r#"w:orient="landscape""#), "{document}");
    assert!(!document.contains("Reference"), "{document}");
}

#[test]
fn what_is_left_out_is_in_the_report() {
    let docx = Docx {
        omitted: vec![Omitted {
            property: "margin-top".into(),
            element: "page:first".into(),
            at: None,
        }],
        ..document(Vec::new())
    };
    let (_, written) = parts(&docx);
    assert!(written.report.items().iter().any(|item| matches!(
        item,
        ReportItem::Unsupported { property, element, .. }
            if property == "margin-top" && element == "page:first"
    )));
}

#[test]
fn settings_mirror_margins_and_give_even_headers() {
    let docx = Docx {
        mirrored: true,
        even_and_odd: true,
        ..document(vec![Section {
            headers: HeaderFooter {
                default: vec![text("Odd", 7)],
                even: vec![text("Even", 8)],
                ..HeaderFooter::default()
            },
            ..Section::new(PageSetup::default())
        }])
    };
    let (parts, _) = parts(&docx);
    let settings = part(&parts, "word/settings.xml");
    assert!(settings.contains("<w:mirrorMargins/>"), "{settings}");
    assert!(settings.contains("<w:evenAndOddHeaders/>"), "{settings}");
    let document = part(&parts, "word/document.xml");
    assert!(
        document.contains(r#"<w:headerReference w:type="even""#),
        "{document}"
    );
    // The footers show nothing, as parts of their own.
    assert!(
        document.contains(r#"<w:footerReference w:type="even""#),
        "{document}"
    );
}

#[test]
fn a_first_section_taken_over_keeps_its_first_page() {
    let docx = document(vec![
        Section {
            title_page: true,
            headers: HeaderFooter {
                default: vec![text("Running", 7)],
                ..HeaderFooter::default()
            },
            ..section(0, PageSetup::default())
        },
        Section {
            headers: HeaderFooter {
                default: vec![text("Running", 7)],
                ..HeaderFooter::default()
            },
            ..section(0, landscape())
        },
    ]);
    let (parts, _) = parts(&docx);
    let document = part(&parts, "word/document.xml");
    assert!(document.contains("<w:titlePg/>"), "{document}");
    assert!(
        document.contains(r#"<w:headerReference w:type="first""#),
        "{document}"
    );
}

#[test]
fn a_section_with_a_baseline_grid_records_its_pitch_last() {
    // SPEC §7.3: the pitch of the master's grid as the section's document
    // grid, without Word's snapping, after its title page, as CT_SectPr
    // orders them.
    let docx = document(vec![Section {
        title_page: true,
        grid: Some(280),
        ..section(0, PageSetup::default())
    }]);
    let (written, _) = parts(&docx);
    let xml = part(&written, "word/document.xml");
    assert!(
        xml.contains(r#"<w:titlePg/><w:docGrid w:linePitch="280"/></w:sectPr>"#),
        "{xml}"
    );
    // A section without one says nothing of a grid.
    let plain = document(vec![section(0, PageSetup::default())]);
    let (written, _) = parts(&plain);
    assert!(!part(&written, "word/document.xml").contains("docGrid"));
}

#[test]
fn ruled_lines_are_drawn_between_paragraphs_with_the_same_rule() {
    use folio_ooxml::docx::tables::LineStyle;
    use folio_ooxml::docx::{Border, ParagraphFormat};
    use folio_ooxml::theme::Rgb;
    let rule = Border {
        width: 4,
        color: Rgb(0, 0, 0),
        style: LineStyle::Single,
    };
    let line = Paragraph {
        format: ParagraphFormat {
            line_exact: Some(454),
            border_bottom: Some(folio_ooxml::docx::Rule::new(rule)),
            ..ParagraphFormat::default()
        },
        ..Paragraph::default()
    };
    let docx = Docx::of_paragraphs(vec![line.clone(), line]);
    let (parts, _) = parts(&docx);
    let document = part(&parts, "word/document.xml");
    // Word draws the borders of consecutive paragraphs that have the same
    // ones once around them all; `w:between` draws the rule of each.
    assert_eq!(
        document
            .matches(r#"<w:between w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#)
            .count(),
        2,
        "{document}"
    );
}
