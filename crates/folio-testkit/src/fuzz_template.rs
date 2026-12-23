//! The body of the `template` fuzz target (SPEC §14.2, §14.3, #111): an
//! Office template of any bytes, read, and a small document written on it.
//!
//! The first byte of the input says which reader takes the rest: bit 0 set
//! for a Word template (`docx-template`, [`folio_ooxml::docx::read_dotx`]),
//! clear for a PowerPoint one (`pptx-template`,
//! [`folio_ooxml::template::read_template`]). A Word template the reader
//! accepts has a document written on it, so that its styles, theme and
//! headers go through the writer too. A panic, an abort or a run past
//! libFuzzer's time or memory limit is a failure.
//!
//! It is registered with the other targets in [`crate::fuzz`], whose tests
//! replay its seeds and `fuzz/regressions/template/`.

use std::sync::Arc;

use folio_ooxml::ZipOptions;
use folio_ooxml::docx::{
    BuiltinStyle, Docx, DocxTemplate, HeaderFooter, Inline, PageSetup, Paragraph, ParagraphStyle,
    Run, Section, read_dotx,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::template::{Limits, read_template};

/// The body of the `template` fuzz target.
pub fn template(data: &[u8]) {
    let Some((&flags, file)) = data.split_first() else {
        return;
    };
    if flags & 1 == 0 {
        let _ = read_template(file, Limits::default());
        return;
    }
    let Ok(dotx) = read_dotx(file, Limits::default()) else {
        return;
    };
    let docx = Docx {
        template: Some(DocxTemplate::new(Arc::new(dotx))),
        ..document()
    };
    let _ = docx.write(&ZipOptions::default());
}

/// A document of a heading, a paragraph in a style of its own and a
/// table-free body, in two sections, one with a footer of its own.
fn document() -> Docx {
    let text = |style: &str, text: &str| {
        let mut paragraph = Paragraph::new(BuiltinStyle::Normal);
        paragraph.style = style.to_owned();
        paragraph
            .content
            .push(Inline::Run(Run::new(text, ProvenanceId(0))));
        paragraph
    };
    let mut footed = Section::new(PageSetup::default());
    footed.footers = HeaderFooter {
        default: vec![text("Normal", "Page")],
        ..HeaderFooter::default()
    };
    Docx {
        styles: vec![
            BuiltinStyle::Heading(1).style(),
            ParagraphStyle::new("Question", "Question"),
            ParagraphStyle::character("KeyTerm", "Key Term"),
        ],
        sections: vec![
            footed,
            Section {
                from: 1,
                ..Section::new(PageSetup::default())
            },
        ],
        ..Docx::of_paragraphs(vec![
            text("Heading1", "Forces"),
            text("Question", "Find the force."),
        ])
    }
}

/// The seed inputs: the corpus's Word templates, a PowerPoint deck read as
/// a template, and each read by the other reader.
pub fn seeds() -> Vec<(String, Vec<u8>)> {
    let root = crate::root();
    let mut out = Vec::new();
    if let Ok(dotx) = std::fs::read(root.join("tests/corpus/wordtemplate/assets/school.dotx")) {
        out.push(("school-dotx.bin".to_owned(), [&[1u8][..], &dotx].concat()));
        out.push((
            "school-as-potx.bin".to_owned(),
            [&[0u8][..], &dotx].concat(),
        ));
    }
    let pictures = root.join("tests/corpus/wordtemplate/assets/pictures.dotx");
    if let Ok(dotx) = std::fs::read(pictures) {
        out.push(("pictures-dotx.bin".to_owned(), [&[1u8][..], &dotx].concat()));
    }
    if let Ok(written) = folio_ooxml::deck::Deck::default().write(&ZipOptions::default()) {
        let deck = written.bytes;
        out.push(("deck-potx.bin".to_owned(), [&[0u8][..], &deck].concat()));
        out.push(("deck-as-dotx.bin".to_owned(), [&[1u8][..], &deck].concat()));
    }
    out
}
