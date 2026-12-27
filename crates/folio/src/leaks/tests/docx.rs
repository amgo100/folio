//! The check of DOCX builds.

use std::collections::HashMap;

use ecow::EcoString;
use folio_component::{Location, Name, Target};
use folio_core::db::Build;
use folio_core::model::document;
use folio_core::span_map::span;
use folio_syntax::Span;

use crate::leaks::docx::{
    MAX_BOOKMARK_NAME, bookmark_key, bookmark_name, check_docx, docx_pieces, hidden_labels,
};
use crate::leaks::found::Found;
use crate::leaks::hidden::Hidden;
use crate::leaks::{LEAK, LEAK_TEXT};

use super::{ANSWER, MANIFEST, codes, figure, world};

/// Runs `test` on the exam build of [`world`] as a Word document, its
/// answer labelled `<speed>`: its hidden content, the location of the
/// hidden answer, the document made and its text pieces, the file
/// written from it and its provenance log, and the labels the exam
/// does not show.
fn docx_exam(
    test: impl FnOnce(
        &Hidden,
        Location,
        crate::docx::Made,
        &[crate::pptx::Piece],
        Vec<u8>,
        &folio_ooxml::provenance::ProvenanceLog,
        &HashMap<String, Span>,
    ),
) {
    let mut world = world();
    world
        .set_manifest(&MANIFEST.replace("[\"pdf\"]", "[\"docx\"]"))
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces])\n\n= Question one\n\n\
                 A ball is dropped from rest. Find its speed after two seconds.\n\n\
                 #figure(class: \"answer\")[{ANSWER}.] <speed>\n\n\
                 #figure(class: \"answer\")[Twenty.] <2nd>\n"
            ),
        )
        .unwrap();
    let db = world.db();
    let variant = Name::new("exam").unwrap();
    let build = Build::new(db, world.project(), Target::Docx, Some(variant));
    let hidden = Hidden::of(db, build).unwrap();
    let doc = document(db, build.project(db), build.variant(db).clone(), None)
        .as_ref()
        .unwrap();
    let answer = figure(&doc.root).unwrap();
    assert!(hidden.locations.contains(&answer));
    let made = crate::pipeline::docx_made(db, build).clone().unwrap();
    let collected = folio_core::text::collect_text(db, build).as_ref().unwrap();
    let pieces = docx_pieces(collected);
    let written = made
        .docx
        .write(&folio_ooxml::ZipOptions::default())
        .unwrap();
    let labels = hidden_labels(db, build, &hidden);
    assert!(labels.contains_key("speed"), "{labels:?}");
    test(
        &hidden,
        answer,
        made,
        &pieces,
        written.bytes,
        &written.provenance,
        &labels,
    );
}

/// The leaks the DOCX check finds in a document and the file `bytes`.
fn docx_leaks_in(
    hidden: &Hidden,
    made: &crate::docx::Made,
    pieces: &[crate::pptx::Piece],
    bytes: &[u8],
    log: &folio_ooxml::provenance::ProvenanceLog,
    labels: &HashMap<String, Span>,
) -> Vec<(EcoString, Option<EcoString>)> {
    let mut found = Found::of(Some("exam"), "Word document");
    let labels = || labels.clone();
    assert_eq!(
        check_docx(
            hidden,
            made,
            pieces,
            Some((bytes, log)),
            &[],
            &labels,
            &mut found
        ),
        Some(0)
    );
    found
        .diagnostics
        .iter()
        .map(|d| (d.message.clone(), d.code.clone()))
        .collect()
}

/// A package with its parts changed: `edit` given each part's name and
/// text, which it may change, and `add`ed parts.
fn repackaged(
    bytes: &[u8],
    edit: impl Fn(&str, String) -> String,
    add: &[(&str, &str)],
) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        let data = match String::from_utf8(data) {
            Ok(text) if name.ends_with(".xml") => edit(&name, text).into_bytes(),
            Ok(text) => text.into_bytes(),
            Err(e) => e.into_bytes(),
        };
        out.start_file(name, options).unwrap();
        out.write_all(&data).unwrap();
    }
    for (name, text) in add {
        out.start_file(*name, options).unwrap();
        out.write_all(text.as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// The document's body with `xml` added at its end.
fn in_body(xml: String) -> impl Fn(&str, String) -> String {
    move |name, text| match name {
        "word/document.xml" => {
            let at = text
                .rfind("<w:sectPr")
                .unwrap_or_else(|| text.rfind("</w:body>").unwrap());
            format!("{}{xml}{}", &text[..at], &text[at..])
        }
        _ => text,
    }
}

#[test]
fn a_label_each_variant_gives_its_own_is_not_hidden() {
    let mut world = world();
    world
        .set_source(
            "main.fol",
            "#if variant == \"exam\" [= Short question <q1>] else [= Full answer <q1>]\n\n\
             #figure(class: \"answer\")[An answer.] <ans-1>\n",
        )
        .unwrap();
    let db = world.db();
    let variant = Name::new("exam").unwrap();
    let build = Build::new(db, world.project(), Target::Docx, Some(variant));
    let hidden = Hidden::of(db, build).unwrap();
    let labels = hidden_labels(db, build, &hidden);
    assert!(!labels.contains_key("q1"), "{labels:?}");
    assert!(labels.contains_key("ans_1"), "{labels:?}");
    // As the writer names it, compared without regard to case.
    let key = |label: &str| bookmark_key(&bookmark_name(label));
    assert_eq!(key("ans-1"), key("Ans_1"));
    assert_ne!(key("ans-1"), key("ans1"));
    // A label that does not start with a letter, and a long one, as
    // the writer names them (#1039).
    assert_eq!(key("2nd"), "_2nd");
    assert_eq!(bookmark_key("_2ND"), key("2nd"));
    // A name a file has that someone wrote otherwise, as Word keeps it.
    assert_eq!(bookmark_key("Ans-1"), key("ans-1"));
    let long = format!("q{}", "a".repeat(50));
    assert_eq!(bookmark_key(&format!("{long}-more")), key(&long));
    assert_eq!(
        key(&format!("9{}", "a".repeat(50))).len(),
        MAX_BOOKMARK_NAME
    );
    assert!(key(&format!("9{}", "a".repeat(50))).starts_with("_9"));
}

#[test]
fn a_document_that_hides_its_answer_does_not_leak() {
    docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
        assert!(!log.entries().is_empty());
        assert_eq!(
            docx_leaks_in(hidden, &made, pieces, &bytes, log, labels),
            vec![]
        );
    });
}

#[test]
fn a_hidden_answer_in_a_hidden_word_run_is_caught() {
    docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
        // A run Word does not show is still in the file.
        let run = format!("<w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>{ANSWER}</w:t></w:r></w:p>");
        let bytes = repackaged(&bytes, in_body(run), &[]);
        let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        assert!(found[0].0.contains("in its Word document"), "{found:?}");
    });
}

#[test]
fn a_hidden_answer_in_an_equation_is_caught() {
    docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
        // Office Math's runs are text a reader sees (SPEC §8.3).
        let words: String = ANSWER
            .split(' ')
            .map(|word| format!("<m:r><m:t>{word} </m:t></m:r>"))
            .collect();
        let math = format!(
            "<w:p><m:oMathPara xmlns:m=\"{}\"><m:oMath>{words}</m:oMath></m:oMathPara></w:p>",
            folio_ooxml::omml::NAMESPACE
        );
        let bytes = repackaged(&bytes, in_body(math), &[]);
        let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    });
}

#[test]
fn a_hidden_answer_in_a_comment_is_caught() {
    docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
        let comments = format!(
            "<w:comments xmlns:w=\"{}\"><w:comment w:id=\"0\" w:author=\"A\">\
             <w:p><w:r><w:t>{ANSWER}</w:t></w:r></w:p></w:comment></w:comments>",
            folio_ooxml::ns::WORDML
        );
        let bytes = repackaged(&bytes, |_, t| t, &[("word/comments.xml", &comments)]);
        let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    });
}

#[test]
fn a_hidden_answer_in_a_words_alt_text_is_caught() {
    docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
        let drawing = format!(
            "<w:p><w:r><w:drawing><wp:inline><wp:docPr id=\"99\" name=\"Picture\" \
             descr=\"{ANSWER}\"/></wp:inline></w:drawing></w:r></w:p>"
        );
        let bytes = repackaged(&bytes, in_body(drawing), &[]);
        let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    });
}

#[test]
fn hidden_text_in_fields_headers_and_properties_is_caught() {
    docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
        // A field's cached result.
        let field = format!(
            "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>\
             <w:r><w:instrText> REF speed </w:instrText></w:r>\
             <w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>\
             <w:r><w:t>{ANSWER}</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>"
        );
        let bytes_field = repackaged(&bytes, in_body(field), &[]);
        let found = docx_leaks_in(hidden, &made, pieces, &bytes_field, log, labels);
        // Its result, and the hidden answer's label it names.
        assert_eq!(codes(&found), [LEAK, LEAK_TEXT], "{found:?}");
        // A header, a footnote and a custom document property.
        let w = folio_ooxml::ns::WORDML;
        for (name, part) in [
            (
                "word/header9.xml",
                format!("<w:hdr xmlns:w=\"{w}\"><w:p><w:r><w:t>{ANSWER}</w:t></w:r></w:p></w:hdr>"),
            ),
            (
                "word/footnotes.xml",
                format!(
                    "<w:footnotes xmlns:w=\"{w}\"><w:footnote w:id=\"1\"><w:p><w:r>\
                     <w:t>{ANSWER}</w:t></w:r></w:p></w:footnote></w:footnotes>"
                ),
            ),
            (
                "docProps/custom.xml",
                format!(
                    "<Properties xmlns=\"p\" xmlns:vt=\"vt\"><property pid=\"2\" \
                     name=\"Answer\"><vt:lpwstr>{ANSWER}</vt:lpwstr></property></Properties>"
                ),
            ),
        ] {
            let bytes = repackaged(&bytes, |_, t| t, &[(name, &part)]);
            let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
            assert_eq!(codes(&found), [LEAK_TEXT], "{name}: {found:?}");
        }
    });
}

#[test]
fn a_bookmark_named_for_a_hidden_label_is_caught() {
    docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
        let bookmark = "<w:p><w:bookmarkStart w:id=\"7\" w:name=\"speed\"/>\
                        <w:bookmarkEnd w:id=\"7\"/></w:p>"
            .to_owned();
        let with_bookmark = repackaged(&bytes, in_body(bookmark), &[]);
        let found = docx_leaks_in(hidden, &made, pieces, &with_bookmark, log, labels);
        assert_eq!(codes(&found), [LEAK], "{found:?}");
        assert!(found[0].0.contains("the name of a bookmark"), "{found:?}");
        // A label that does not start with a letter, as the writer
        // names its bookmark (#1039), in any case.
        for name in ["_2nd", "_2ND"] {
            let bookmark = format!(
                "<w:p><w:bookmarkStart w:id=\"8\" w:name=\"{name}\"/>\
                 <w:bookmarkEnd w:id=\"8\"/></w:p>"
            );
            let with_bookmark = repackaged(&bytes, in_body(bookmark), &[]);
            let found = docx_leaks_in(hidden, &made, pieces, &with_bookmark, log, labels);
            assert_eq!(codes(&found), [LEAK], "{name}: {found:?}");
        }
        // A link to it, and a field that names it, split across runs.
        for link in [
            "<w:p><w:hyperlink w:anchor=\"speed\"><w:r><w:t>see</w:t></w:r></w:hyperlink></w:p>",
            "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>\
             <w:r><w:instrText xml:space=\"preserve\"> PAGEREF </w:instrText></w:r>\
             <w:r><w:instrText>speed \\h</w:instrText></w:r>\
             <w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>2</w:t></w:r>\
             <w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>",
        ] {
            let linked = repackaged(&bytes, in_body(link.to_owned()), &[]);
            let found = docx_leaks_in(hidden, &made, pieces, &linked, log, labels);
            assert_eq!(codes(&found), [LEAK], "{link}: {found:?}");
            assert!(
                found[0].0.contains("the destination of a link"),
                "{found:?}"
            );
        }
    });
}

#[test]
fn a_run_of_the_hidden_answer_is_caught_by_provenance() {
    docx_exam(|hidden, answer, mut made, pieces, _, _, labels| {
        // A run that names the hidden answer, whatever its text.
        made.provenance.push((span(answer.source), answer));
        let id = folio_ooxml::provenance::ProvenanceId(made.provenance.len() as u32 - 1);
        let mut paragraph = folio_ooxml::docx::Paragraph::default();
        paragraph
            .content
            .push(folio_ooxml::docx::Inline::Run(folio_ooxml::docx::Run::new(
                "Nothing like it",
                id,
            )));
        made.docx
            .body
            .push(folio_ooxml::docx::Block::Paragraph(paragraph));
        let written = made
            .docx
            .write(&folio_ooxml::ZipOptions::default())
            .unwrap();
        let found = docx_leaks_in(
            hidden,
            &made,
            pieces,
            &written.bytes,
            &written.provenance,
            labels,
        );
        assert_eq!(codes(&found), [LEAK], "{found:?}");
        assert!(found[0].0.contains("of the document"), "{found:?}");
        // A box of the hidden answer drawn as a picture.
        made.docx.body.pop();
        made.exported.push(
            folio_component::Fragment::new(folio_component::Size::zero()).with_location(answer),
        );
        let written = made
            .docx
            .write(&folio_ooxml::ZipOptions::default())
            .unwrap();
        let found = docx_leaks_in(
            hidden,
            &made,
            pieces,
            &written.bytes,
            &written.provenance,
            labels,
        );
        assert_eq!(codes(&found), [LEAK], "{found:?}");
        assert!(
            found[0].0.contains("in a picture in the document"),
            "{found:?}"
        );
    });
}

#[test]
fn a_document_that_cannot_be_read_is_not_searched() {
    docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
        let broken = repackaged(
            &bytes,
            |name, text| match name {
                "word/document.xml" => text.replace("</w:body>", ""),
                _ => text,
            },
            &[],
        );
        let mut found = Found::of(Some("exam"), "Word document");
        let labels = || labels.clone();
        assert_eq!(
            check_docx(
                hidden,
                &made,
                pieces,
                Some((&broken, log)),
                &[],
                &labels,
                &mut found
            ),
            Some(1)
        );
        assert_eq!(
            check_docx(
                hidden,
                &made,
                pieces,
                Some((b"no zip", log)),
                &[],
                &labels,
                &mut found
            ),
            None
        );
    });
}
