//! Anchored drawings in DOCX (SPEC §11.2): a picture or a text box of
//! paragraphs anchored at a paragraph, positioned and wrapped as its
//! frame says, numbered with the inline pictures, and logged for the leak
//! check under the paragraph that anchors it.

use std::io::{Cursor, Read};

use folio_ooxml::ZipOptions;
use folio_ooxml::content::{EMU_PER_PT, Picture};
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, PosAlign, Position, Relative, Wrap, WrapText,
};
use folio_ooxml::docx::{Block, Docx, Inline, PageSetup, Paragraph, Run, Section};
use folio_ooxml::media::Image;
use folio_ooxml::provenance::{Emitted, ProvenanceId};

/// A PNG of one white pixel.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8, 0xff, 0xff, 0x3f,
    0x00, 0x05, 0xfe, 0x02, 0xfe, 0xdc, 0xcc, 0x59, 0xe7, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

fn picture(alt: &str, provenance: u32) -> Picture {
    Picture {
        image: Image::Png(PNG.to_vec()),
        width: 72 * EMU_PER_PT,
        height: 36 * EMU_PER_PT,
        alt: alt.into(),
        provenance: ProvenanceId(provenance),
        clip: None,
        link: None,
    }
}

fn paragraph(content: Vec<Inline>) -> Paragraph {
    Paragraph {
        content,
        ..Paragraph::default()
    }
}

fn run(text: &str, provenance: u32) -> Inline {
    Inline::Run(Run::new(text, ProvenanceId(provenance)))
}

/// A document of a figure as a text box at the top of the margins, and a
/// picture wrapped on the outer side, each anchored at a paragraph.
fn docx() -> Docx {
    let figure = Anchored {
        content: Floated::TextBox(vec![
            Block::Paragraph(paragraph(vec![Inline::Picture(picture("A ramp", 2))])),
            Block::Paragraph(paragraph(vec![run("Figure 1: Forces on a ramp", 3)])),
        ]),
        width: 400 * EMU_PER_PT,
        height: 120 * EMU_PER_PT,
        horizontal: Position::Offset(Relative::Margin, 0),
        vertical: Position::Offset(Relative::Margin, 12 * EMU_PER_PT),
        wrap: Wrap::TopAndBottom,
        distance: Distance {
            top: 0,
            bottom: 6 * EMU_PER_PT,
            ..Distance::default()
        },
        name: "figure".into(),
        alt: String::new(),
        overlap: false,
        look: None,
        provenance: ProvenanceId(1),
    };
    let wrapped = Anchored {
        content: Floated::Picture(picture("A wave", 5)),
        width: 72 * EMU_PER_PT,
        height: 36 * EMU_PER_PT,
        horizontal: Position::Align(Relative::Margin, PosAlign::Outside),
        vertical: Position::Offset(Relative::Paragraph, 0),
        wrap: Wrap::Square(WrapText::Largest),
        distance: Distance {
            left: 6 * EMU_PER_PT,
            right: 6 * EMU_PER_PT,
            ..Distance::default()
        },
        name: "figure".into(),
        alt: "A wave".into(),
        overlap: false,
        look: None,
        provenance: ProvenanceId(4),
    };
    Docx::of_paragraphs(vec![
        paragraph(vec![
            Inline::Anchored(Box::new(figure)),
            run("The block slides down the ramp.", 0),
        ]),
        paragraph(vec![
            Inline::Anchored(Box::new(wrapped)),
            run("The wave moves on.", 6),
        ]),
    ])
}

fn document(bytes: &[u8]) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut file = archive.by_name("word/document.xml").unwrap();
    let mut xml = String::new();
    file.read_to_string(&mut xml).unwrap();
    xml
}

#[test]
fn a_text_box_is_anchored_with_its_paragraphs() {
    let written = docx().write(&ZipOptions::default()).unwrap();
    let xml = document(&written.bytes);
    // Word's shapes, as Word writes them.
    assert!(xml.contains(
        r#"xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape""#
    ));
    let choice = xml.find(r#"<mc:Choice Requires="wps">"#).expect(&xml);
    let anchor = xml.find("<wp:anchor ").unwrap();
    assert!(choice < anchor);
    assert!(xml.contains(
        r#"<wp:anchor distT="0" distB="76200" distL="0" distR="0" simplePos="0" relativeHeight="251658241" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="0">"#
    ), "{xml}");
    assert!(xml.contains(
        r#"<wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="margin"><wp:posOffset>152400</wp:posOffset></wp:positionV><wp:extent cx="5080000" cy="1524000"/>"#
    ), "{xml}");
    assert!(xml.contains("<wp:wrapTopAndBottom/>"));
    // The text box holds its paragraphs, the picture among them inline,
    // and grows to fit them.
    let content = &xml[xml.find("<w:txbxContent>").unwrap()..xml.find("</w:txbxContent>").unwrap()];
    assert!(content.contains("<wp:inline"), "{content}");
    assert!(content.contains("Figure 1: Forces on a ramp"));
    assert!(xml.contains(r#"lIns="0" tIns="0" rIns="0" bIns="0""#));
    assert!(xml.contains("<a:spAutoFit/>"));
    // The anchoring paragraph's own text follows the drawing.
    assert!(xml.find("</mc:AlternateContent>").unwrap() < xml.find("The block slides").unwrap());
}

#[test]
fn a_picture_is_anchored_beside_the_text() {
    let written = docx().write(&ZipOptions::default()).unwrap();
    let xml = document(&written.bytes);
    let second = &xml[xml.find("The block slides").unwrap()..];
    assert!(second.contains(
        r#"<wp:positionH relativeFrom="margin"><wp:align>outside</wp:align></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#
    ), "{second}");
    assert!(second.contains(r#"<wp:wrapSquare wrapText="largest"/>"#));
    assert!(second.contains(r#"distL="76200" distR="76200""#));
    assert!(second.contains(r#"name="figure" descr="A wave""#));
    // Not a shape: a picture needs no alternative content.
    assert!(!second.contains("mc:AlternateContent"), "{second}");
}

#[test]
fn drawings_are_numbered_in_order_and_logged() {
    let written = docx().write(&ZipOptions::default()).unwrap();
    let xml = document(&written.bytes);
    // The text box, the picture in it, then the wrapped picture.
    let ids: Vec<&str> = xml
        .match_indices("<wp:docPr id=\"")
        .map(|(at, m)| {
            let rest = &xml[at + m.len()..];
            &rest[..rest.find('"').unwrap()]
        })
        .collect();
    assert_eq!(ids, ["1", "2", "3"]);
    // What the text box holds is logged under the paragraph that anchors
    // it.
    let entries: Vec<(u32, &Emitted, u32)> = written
        .provenance
        .entries()
        .iter()
        .map(|e| (e.paragraph, &e.emitted, e.provenance.0))
        .collect();
    assert!(entries.contains(&(
        0,
        &Emitted::Picture {
            alt: "A ramp".into()
        },
        2
    )));
    assert!(entries.contains(&(0, &Emitted::Run("Figure 1: Forces on a ramp".into()), 3)));
    assert!(entries.contains(&(
        1,
        &Emitted::Picture {
            alt: "A wave".into()
        },
        5
    )));
}

#[test]
fn the_same_document_gives_the_same_bytes() {
    let a = docx().write(&ZipOptions::default()).unwrap().bytes;
    let b = docx().write(&ZipOptions::default()).unwrap().bytes;
    assert_eq!(a, b);
}

#[test]
fn styles_only_text_boxes_name_are_written() {
    let caption = Paragraph {
        content: vec![run("Figure 1", 1)],
        ..Paragraph::new(folio_ooxml::docx::BuiltinStyle::Heading(2))
    };
    let boxed = Anchored {
        content: Floated::TextBox(vec![Block::Paragraph(caption)]),
        width: 100 * EMU_PER_PT,
        height: 20 * EMU_PER_PT,
        horizontal: Position::Offset(Relative::Margin, 0),
        vertical: Position::Align(Relative::Margin, PosAlign::Top),
        wrap: Wrap::TopAndBottom,
        distance: Distance::default(),
        name: "figure".into(),
        alt: String::new(),
        overlap: false,
        look: None,
        provenance: ProvenanceId(0),
    };
    let docx = Docx::of_paragraphs(vec![paragraph(vec![Inline::Anchored(Box::new(boxed))])]);
    let bytes = docx.write(&ZipOptions::default()).unwrap().bytes;
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
    let mut styles = String::new();
    archive
        .by_name("word/styles.xml")
        .unwrap()
        .read_to_string(&mut styles)
        .unwrap();
    assert!(styles.contains(r#"w:styleId="Heading2""#), "{styles}");
    assert!(document(&bytes).contains("<wp:align>top</wp:align>"));
}

/// Pictures and anchored drawings in a header are written, each image
/// related to the header's own part, stored once with the body's, and
/// numbered before the body's drawings (#1221).
#[test]
fn headers_hold_drawings_of_their_own() {
    let body = docx();
    let anchored = body
        .body
        .iter()
        .find_map(|block| match block {
            Block::Paragraph(p) => p.content.iter().find_map(|i| match i {
                Inline::Anchored(a) => Some(a.clone()),
                _ => None,
            }),
            Block::Table(_) => None,
        })
        .expect("an anchored drawing");
    let mut section = Section::new(PageSetup::default());
    section.headers.default = vec![paragraph(vec![
        Inline::Picture(picture("A logo", 20)),
        Inline::Anchored(anchored),
    ])];
    let docx = Docx {
        sections: vec![section],
        ..body
    };
    let written = docx.write(&ZipOptions::default()).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(written.bytes)).unwrap();
    let mut read = |name: &str| {
        let mut text = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    };
    let header = read("word/header1.xml");
    let rels = read("word/_rels/header1.xml.rels");
    let document = read("word/document.xml");
    // The logo and the figure's picture name relationships of the header's
    // own part, both to the one stored image.
    let embeds: Vec<&str> = header
        .split("r:embed=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert_eq!(embeds.len(), 2, "{header}");
    for id in embeds {
        assert!(rels.contains(&format!("Id=\"{id}\"")), "{id}: {rels}");
    }
    assert!(rels.contains("image1.png") && !rels.contains("image2.png"));
    assert!(header.contains("Figure 1: Forces on a ramp"), "{header}");
    // Every drawing of the document has a number of its own.
    let mut ids: Vec<String> = [&header, &document]
        .iter()
        .flat_map(|xml| xml.split("<wp:docPr id=\"").skip(1))
        .map(|rest| rest.split('"').next().unwrap().to_owned())
        .collect();
    let all = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), all, "{ids:?}");
    // They are logged for the leak check under the header's part.
    assert!(written.provenance.entries().iter().any(|e| {
        e.part == "/word/header1.xml"
            && e.emitted
                == Emitted::Picture {
                    alt: "A logo".into(),
                }
            && e.provenance == ProvenanceId(20)
    }));
}
