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

/// A Word document's text, wherever the package holds it (SPEC §6.4,
/// #114): runs Word hides and text boxes in the body, comments, footnotes,
/// headers and footers as pages; alternate descriptions, field
/// instructions, bookmarks and document properties as strings.
#[test]
fn a_word_documents_text_is_read_wherever_it_is() {
    let w = r#"xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:wps="wps""#;
    let document = format!(
        r#"<w:document {w}><w:body>
        <w:p><w:r><w:t xml:space="preserve">Shown </w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden run</w:t></w:r></w:p>
        <w:p><w:bookmarkStart w:id="0" w:name="the_answer_label"/><w:r><w:t>See </w:t></w:r>
        <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF the_answer_label \h </w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>cached result</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
        <w:r><w:t xml:space="preserve"> here</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p>
        <w:p><w:fldSimple w:instr=" DOCPROPERTY Secret "><w:r><w:t>simple result</w:t></w:r></w:fldSimple></w:p>
        <w:p><w:del w:id="1"><w:r><w:delText>deleted words</w:delText></w:r></w:del></w:p>
        <w:p><w:r><w:drawing><wp:anchor><wp:docPr id="1" name="Box" descr="Alt of a box" title="Box title"/>
        <a:graphic><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Text box words</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic>
        </wp:anchor></w:drawing></w:r></w:p>
        <w:sdt><w:sdtPr><w:alias w:val="Control alias"/><w:tag w:val="control-tag"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>In a control</w:t></w:r></w:p></w:sdtContent></w:sdt>
        </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments {w}><w:comment w:id="0" w:author="A"><w:p><w:r><w:t>A comment</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let footnotes = format!(
        r#"<w:footnotes {w}><w:footnote w:id="1"><w:p><w:r><w:t>A footnote</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let header = format!(r#"<w:hdr {w}><w:p><w:r><w:t>A header</w:t></w:r></w:p></w:hdr>"#);
    let footer = format!(r#"<w:ftr {w}><w:p><w:r><w:t>A footer</w:t></w:r></w:p></w:ftr>"#);
    let settings = format!(
        r#"<w:settings {w}><w:docVars><w:docVar w:name="Variable name" w:val="Variable value"/></w:docVars></w:settings>"#
    );
    let app = r#"<Properties xmlns="p"><Company>A school</Company></Properties>"#;
    let custom = r#"<Properties xmlns="p" xmlns:vt="vt"><property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="Property name"><vt:lpwstr>Property value</vt:lpwstr></property></Properties>"#;
    let rels = r#"<Relationships xmlns="r"><Relationship Id="rId1" Type="t" Target="styles.xml"/><Relationship Id="rId2" Type="h" Target="https://example.org/answer" TargetMode="External"/></Relationships>"#;
    let bytes = package(&[
        ("word/document.xml", &document),
        ("word/comments.xml", &comments),
        ("word/footnotes.xml", &footnotes),
        ("word/header1.xml", &header),
        ("word/footer1.xml", &footer),
        ("word/settings.xml", &settings),
        ("docProps/app.xml", app),
        ("docProps/custom.xml", custom),
        ("word/_rels/document.xml.rels", rels),
    ]);
    let extracted = extract_text(&bytes).unwrap();
    assert_eq!(extracted.unread, 0);
    let pages: Vec<&str> = extracted.pages.iter().map(String::as_str).collect();
    // The runs of a paragraph joined, a field's result among them, and
    // its instruction apart.
    assert!(
        pages[0].starts_with("Shown hidden run\nSee cached result here\n"),
        "{pages:?}"
    );
    for text in [
        "simple result",
        "deleted words",
        "Text box words",
        "In a control",
    ] {
        assert!(pages[0].contains(text), "{text}: {pages:?}");
    }
    assert_eq!(
        &pages[1..],
        ["A comment\n", "A footnote\n", "A header\n", "A footer\n"]
    );
    for text in [
        "the_answer_label",
        " REF the_answer_label \\h ",
        " DOCPROPERTY Secret ",
        "Alt of a box",
        "Box title",
        "Control alias",
        "control-tag",
        "Variable name",
        "Variable value",
        "A school\n",
        "Property name",
        "Property value\n",
    ] {
        assert!(
            extracted.strings.iter().any(|s| s == text),
            "{text:?}: {:?}",
            extracted.strings
        );
    }
    // A relationship's target is no text a reader meets in the document.
    assert!(!extracted.strings.iter().any(|s| s.contains("example.org")));
    let named = |name: &str| ("word/document.xml".to_owned(), name.to_owned());
    assert_eq!(extracted.bookmarks, [named("the_answer_label")]);
    assert_eq!(extracted.links, [named("the_answer_label")]);
}

/// A field's instruction split across runs is one string, and the
/// bookmark a link or field names is read (D-606-1).
#[test]
fn links_and_fields_name_their_bookmarks() {
    let document = r#"<w:document xmlns:w="w"><w:body><w:p>
        <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGEREF </w:instrText></w:r>
        <w:r><w:instrText xml:space="preserve">"answer" \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>
        <w:r><w:t>2</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
        <w:hyperlink w:anchor="target"><w:r><w:t>see</w:t></w:r></w:hyperlink>
        <w:fldSimple w:instr=" HYPERLINK \l &quot;third&quot; "><w:r><w:t>here</w:t></w:r></w:fldSimple>
        <w:fldSimple w:instr=" PAGE "><w:r><w:t>4</w:t></w:r></w:fldSimple>
        </w:p></w:body></w:document>"#;
    let bytes = package(&[("word/document.xml", document)]);
    let extracted = extract_text(&bytes).unwrap();
    assert_eq!(extracted.pages, ["2seehere4\n"]);
    let links: Vec<&str> = extracted.links.iter().map(|(_, l)| l.as_str()).collect();
    assert_eq!(links, ["answer", "target", "third"]);
    assert!(
        extracted
            .strings
            .iter()
            .any(|s| s == " PAGEREF \"answer\" \\h "),
        "{:?}",
        extracted.strings
    );
}

/// A field inside another's instruction names its bookmark, and so do the
/// other forms a link may take.
#[test]
fn nested_fields_and_other_links_name_their_bookmarks() {
    let document = r#"<w:document xmlns:w="w"><w:body><w:p>
        <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> IF </w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF inner \h </w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>x</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
        <w:r><w:instrText xml:space="preserve"> = "x" "y" "z" </w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>y</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
        <w:hyperlink w:docLocation="located"><w:r><w:t>see</w:t></w:r></w:hyperlink>
        <w:fldSimple w:instr="HYPERLINK \l&quot;joined&quot;"><w:r><w:t>here</w:t></w:r></w:fldSimple>
        </w:p></w:body></w:document>"#;
    let footer =
        r#"<w:ftr xmlns:w="w"><w:p><w:r><w:t>The school's footer</w:t></w:r></w:p></w:ftr>"#;
    let bytes = package(&[
        ("word/document.xml", document),
        ("word/templateFooter1.xml", footer),
    ]);
    let extracted = extract_text(&bytes).unwrap();
    let links: Vec<&str> = extracted.links.iter().map(|(_, l)| l.as_str()).collect();
    assert_eq!(links, ["inner", "located", "joined"]);
    assert!(
        extracted
            .strings
            .iter()
            .any(|s| s == " IF  = \"x\" \"y\" \"z\" "),
        "{:?}",
        extracted.strings
    );
    // A Word template's footer is a page, with the part it is read from.
    assert_eq!(extracted.pages[1], "The school's footer\n");
    assert_eq!(
        extracted.page_parts,
        ["word/document.xml", "word/templateFooter1.xml"]
    );
}
