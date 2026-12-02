//! The text of an Office package as the leak check reads it (SPEC §6.4).

use std::io::{Cursor, Write};

use folio_ooxml::extract::extract_text;

fn package(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn runs_are_joined_and_paragraphs_kept_apart() {
    let slide = r#"<p:sld xmlns:a="a" xmlns:p="p"><p:cSld><p:spTree>
        <p:sp><p:nvSpPr><p:cNvPr id="2" name="Picture" descr="A hidden answer"/></p:nvSpPr>
        <p:txBody><a:p><a:r><a:t>Ener</a:t></a:r><a:r><a:t>gy is &amp; conserved</a:t></a:r></a:p>
        <a:p><a:r><a:t>Second</a:t></a:r><a:br/><a:r><a:t>line</a:t></a:r><a:br><a:rPr/></a:br><a:r><a:t>third</a:t></a:r></a:p></p:txBody></p:sp>
        </p:spTree></p:cSld></p:sld>"#;
    let notes =
        r#"<p:notes xmlns:a="a" xmlns:p="p"><a:p><a:r><a:t>Say this.</a:t></a:r></a:p></p:notes>"#;
    let core = r#"<cp:coreProperties xmlns:cp="c" xmlns:dc="d"><dc:title>The title</dc:title><dc:subject>Waves</dc:subject></cp:coreProperties>"#;
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="0" y="10">Label in a drawing</text></svg>"#;
    let bytes = package(&[
        ("ppt/slides/slide1.xml", slide),
        ("ppt/notesSlides/notesSlide1.xml", notes),
        ("docProps/core.xml", core),
        ("ppt/media/image1.svg", svg),
        ("ppt/slides/_rels/slide1.xml.rels", "<Relationships/>"),
    ]);
    let extracted = extract_text(&bytes).unwrap();
    assert_eq!(
        extracted.pages,
        ["Energy is & conserved\nSecond line third\n", "Say this.\n"]
    );
    assert_eq!(
        extracted.strings,
        [
            "A hidden answer",
            "The title\nWaves\n",
            "Label in a drawing\n"
        ]
    );
}

#[test]
fn a_package_that_cannot_be_read_has_no_text() {
    assert_eq!(extract_text(b"not a zip"), None);
    // A part that cannot be read is left out, and counted; the rest is
    // read.
    let bytes = package(&[
        ("ppt/slides/slide1.xml", "<p:sld><a:p>"),
        (
            "ppt/slides/slide2.xml",
            "<p:sld><a:p><a:t>Read</a:t></a:p></p:sld>",
        ),
    ]);
    let extracted = extract_text(&bytes).unwrap();
    assert_eq!(extracted.pages, ["Read\n"]);
    assert_eq!(extracted.unread, 1);
}

#[test]
fn references_join_the_text_around_them() {
    let core = r#"<cp:coreProperties xmlns:cp="c" xmlns:dc="d"><dc:subject>the driver&apos;s speed, caf&#233; &nbsp;</dc:subject><dc:title>Next</dc:title></cp:coreProperties>"#;
    let bytes = package(&[("docProps/core.xml", core)]);
    let extracted = extract_text(&bytes).unwrap();
    assert_eq!(
        extracted.strings,
        ["the driver's speed, caf\u{e9} &nbsp;\nNext\n"]
    );
    assert_eq!(extracted.unread, 0);
}

#[test]
fn a_word_split_across_svg_spans_stays_whole() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><text>nine<tspan>teen</tspan> point six</text><text>Next</text></svg>"#;
    let bytes = package(&[("ppt/media/image1.svg", svg)]);
    let extracted = extract_text(&bytes).unwrap();
    assert_eq!(extracted.strings, ["nineteen point six\nNext\n"]);
}
