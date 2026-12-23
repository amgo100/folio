//! Footnotes in the DOCX writer (SPEC §11.2, #110): the footnotes part
//! with Word's separators, references in the text, the numbering in the
//! settings and each section, and the provenance of what notes hold.

use std::io::{Cursor, Read};
use std::sync::Arc;

use folio_ooxml::ZipOptions;
use folio_ooxml::docx::drawing::{Anchored, Distance, Floated, Position, Relative, Wrap, WrapText};
use folio_ooxml::docx::{
    BuiltinStyle, Docx, DocxTemplate, Footnote, Inline, NoteFormat, NoteMark, NoteNumbering,
    NoteSeparator, Paragraph, Restart, Run, Section, read_dotx,
};
use folio_ooxml::provenance::{Emitted, ProvenanceId};
use folio_ooxml::template::Limits;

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

/// A paragraph with a note's reference after its text, and the note.
fn document() -> Docx {
    let text = Paragraph {
        content: vec![
            Inline::Run(Run::new("A period.", ProvenanceId(0))),
            Inline::Note(NoteMark::new(Some(0), ProvenanceId(1))),
        ],
        ..Paragraph::default()
    };
    let mut note = Paragraph::new(BuiltinStyle::FootnoteText);
    note.content = vec![
        Inline::Note(NoteMark::new(None, ProvenanceId(1))),
        Inline::Run(Run::new(" Galileo noticed it.", ProvenanceId(2))),
    ];
    let numbering = NoteNumbering {
        restart: Restart::EachPage,
        format: NoteFormat::LowerRoman,
    };
    let mut section = Section::new(Default::default());
    section.footnotes = numbering;
    Docx {
        footnotes: vec![Footnote {
            blocks: vec![folio_ooxml::docx::Block::Paragraph(note)],
        }],
        footnote_numbering: numbering,
        sections: vec![section],
        styles: vec![folio_ooxml::docx::notes::reference_style()],
        ..Docx::of_paragraphs(vec![text])
    }
}

#[test]
fn footnotes_have_a_part_of_their_own() {
    let written = document().write(&ZipOptions::default()).unwrap();
    let parts = parts(&written.bytes);
    let footnotes = part(&parts, "word/footnotes.xml");
    assert!(
        footnotes.contains(r#"<w:footnote w:type="separator" w:id="-1">"#),
        "{footnotes}"
    );
    assert!(
        footnotes.contains(r#"<w:footnote w:type="continuationSeparator" w:id="0">"#),
        "{footnotes}"
    );
    assert!(
        footnotes.contains(
            r#"<w:footnote w:id="1"><w:p><w:pPr><w:pStyle w:val="FootnoteText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteRef/></w:r>"#
        ),
        "{footnotes}"
    );
    let body = part(&parts, "word/document.xml");
    assert!(
        body.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#
        ),
        "{body}"
    );
    // The numbering in the section and in the settings, in schema order.
    assert!(
        body.contains(
            r#"<w:sectPr><w:footnotePr><w:numFmt w:val="lowerRoman"/><w:numRestart w:val="eachPage"/></w:footnotePr><w:pgSz"#
        ),
        "{body}"
    );
    let settings = part(&parts, "word/settings.xml");
    assert!(
        settings.contains(
            r#"<w:footnotePr><w:numFmt w:val="lowerRoman"/><w:numRestart w:val="eachPage"/><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr><w:compat>"#
        ),
        "{settings}"
    );
    // Both styles: the note's paragraph style, which only a footnote
    // names, and the marks' character style.
    let styles = part(&parts, "word/styles.xml");
    assert!(styles.contains(r#"w:styleId="FootnoteText""#), "{styles}");
    assert!(
        styles.contains(r#"<w:style w:type="character" w:styleId="FootnoteReference">"#),
        "{styles}"
    );
    // What the note holds is logged under its part.
    assert!(written.provenance.entries().iter().any(|e| {
        e.part == "/word/footnotes.xml"
            && e.emitted == Emitted::Run(" Galileo noticed it.".into())
            && e.provenance == ProvenanceId(2)
    }));
}

#[test]
fn a_document_without_footnotes_has_no_footnotes_part() {
    let written = Docx::of_paragraphs(vec![Paragraph::default()])
        .write(&ZipOptions::default())
        .unwrap();
    let parts = parts(&written.bytes);
    assert!(parts.iter().all(|(n, _)| n != "word/footnotes.xml"));
    assert!(!part(&parts, "word/settings.xml").contains("footnotePr"));
}

#[test]
fn a_custom_mark_follows_its_reference() {
    let mut docx = document();
    let folio_ooxml::docx::Block::Paragraph(text) = &mut docx.body[0] else {
        unreachable!()
    };
    let Inline::Note(mark) = &mut text.content[1] else {
        unreachable!()
    };
    mark.custom = Some("†".into());
    let written = docx.write(&ZipOptions::default()).unwrap();
    let body = part(&parts(&written.bytes), "word/document.xml").to_owned();
    assert!(
        body.contains(
            r#"<w:footnoteReference w:customMarkFollows="1" w:id="1"/><w:t xml:space="preserve">†</w:t></w:r>"#
        ),
        "{body}"
    );
}

/// Word takes no footnote in a text box: a mark there is its text.
#[test]
fn a_mark_in_a_text_box_is_its_text() {
    let mut mark = NoteMark::new(Some(0), ProvenanceId(3));
    mark.text = "1".into();
    let boxed = Paragraph {
        content: vec![Inline::Note(mark)],
        ..Paragraph::default()
    };
    let text = Paragraph {
        content: vec![Inline::Anchored(Box::new(Anchored {
            content: Floated::TextBox(vec![folio_ooxml::docx::Block::Paragraph(boxed)]),
            width: 100_000,
            height: 100_000,
            horizontal: Position::Offset(Relative::Margin, 0),
            vertical: Position::Offset(Relative::Line, 0),
            wrap: Wrap::Square(WrapText::Both),
            distance: Distance::default(),
            name: "sidenote".into(),
            alt: String::new(),
            overlap: true,
            look: None,
            provenance: ProvenanceId(4),
        }))],
        ..Paragraph::default()
    };
    let written = Docx::of_paragraphs(vec![text])
        .write(&ZipOptions::default())
        .unwrap();
    let body = part(&parts(&written.bytes), "word/document.xml").to_owned();
    assert!(!body.contains("footnoteReference"), "{body}");
    assert!(body.contains(">1</w:t>"), "{body}");
}

/// On a Word template, the notes' styles are named as the body's are, and
/// written though no paragraph of the body names them.
#[test]
fn footnotes_on_a_template_keep_their_styles() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/corpus/wordtemplate/assets/school.dotx"
    );
    let dotx = Arc::new(read_dotx(&std::fs::read(path).unwrap(), Limits::default()).unwrap());
    let docx = Docx {
        template: Some(DocxTemplate::new(dotx)),
        ..document()
    };
    let written = docx.write(&ZipOptions::default()).unwrap();
    let parts = parts(&written.bytes);
    let styles = part(&parts, "word/styles.xml");
    assert!(styles.contains(r#"w:styleId="FootnoteText""#), "{styles}");
    assert!(
        styles.contains(r#"w:styleId="FootnoteReference""#),
        "{styles}"
    );
    let footnotes = part(&parts, "word/footnotes.xml");
    assert!(footnotes.contains(r#"<w:pStyle w:val="FootnoteText"/>"#));
}

#[test]
fn the_line_above_the_notes_says_where_it_stands() {
    let separators = |docx: Docx| {
        let written = docx.write(&ZipOptions::default()).unwrap();
        let parts = parts(&written.bytes);
        let footnotes = part(&parts, "word/footnotes.xml").to_owned();
        let end = footnotes.find(r#"<w:footnote w:id="1">"#).unwrap();
        footnotes[..end].to_owned()
    };
    // Whatever `Normal` is, and for the notes that go on from another page.
    let plain = separators(document());
    assert_eq!(
        plain.matches(r#"<w:jc w:val="left"/>"#).count(),
        2,
        "{plain}"
    );
    let level = r#"<w:ind w:left="0" w:right="0" w:firstLine="0"/>"#;
    assert_eq!(plain.matches(level).count(), 2, "{plain}");
    let right = separators(Docx {
        footnote_separator: NoteSeparator {
            right: true,
            inset: Some(3000),
            height: 100,
            continued: 80,
            ..NoteSeparator::default()
        },
        ..document()
    });
    // Each as high as asked, both lines 6pt below the text: 0.7pt down their
    // own lines, lowered by what their paragraphs lack.
    for (before, lowered) in [(80, 3), (60, 5)] {
        let spacing = format!(r#"<w:spacing w:before="{before}" w:after="0" w:line="20""#);
        let position = format!(r#"<w:position w:val="-{lowered}"/>"#);
        assert!(
            right.contains(&spacing) && right.contains(&position),
            "{right}"
        );
    }
    let inset = r#"<w:ind w:left="3000" w:right="0" w:firstLine="0"/><w:jc w:val="right"/>"#;
    assert_eq!(right.matches(inset).count(), 2, "{right}");
}
