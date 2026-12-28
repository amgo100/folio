//! PDF/UA-2 as Folio's patch of krilla writes it (SPEC §8.3, §11.1, #162):
//! the namespaces, notes, associated files and structure destinations that
//! `third_party/krilla/FOLIO.md` lists, and that a PDF 1.7 has none of
//! them.
//!
//! With `FOLIO_PDF_OUT` set to a directory, the tests write their PDFs
//! there, for `verapdf -f ua2`.

use std::num::NonZeroU16;

use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::configure::{Accessibility, Configuration, ConfigurationBuilder, PdfVersion};
use krilla::destination::{NamedDestination, XyzDestination};
use krilla::embed::{AssociationKind, EmbeddedFile, MimeType};
use krilla::error::KrillaError;
use krilla::geom::{PathBuilder, Point, Rect};
use krilla::metadata::Metadata;
use krilla::outline::{Outline, OutlineNode};
use krilla::page::Page;
use krilla::tagging::{
    ContentTag, Identifier, ListNumbering, Node, NoteType, SpanTag, Tag, TagGroup, TagId, TagTree,
};
use krilla::{Document, SerializeSettings};

fn configuration(ua2: bool) -> Configuration {
    let builder = ConfigurationBuilder::new();
    if ua2 {
        builder.with_accessibility_validator(Accessibility::UA2)
    } else {
        builder.with_version(PdfVersion::Pdf17)
    }
    .finish()
    .unwrap()
}

/// Draws `count` squares, each as content for an element to hold.
fn squares(page: &mut Page<'_>, count: u8) -> Vec<Identifier> {
    let mut surface = page.surface();
    let ids = (0..count)
        .map(|i| {
            let id = surface.start_tagged(ContentTag::Span(SpanTag::empty()));
            let mut path = PathBuilder::new();
            let y = 10.0 + 12.0 * f32::from(i);
            path.push_rect(Rect::from_xywh(20.0, y, 8.0, 8.0).unwrap());
            surface.draw_path(&path.finish().unwrap());
            surface.end_tagged();
            id
        })
        .collect();
    surface.finish();
    ids
}

fn id(name: &str) -> TagId {
    TagId::from(name.bytes())
}

/// A document with one of everything the patch adds, whose heading's
/// destination names the element `target`.
fn document(ua2: bool, target: Option<&str>) -> Result<Vec<u8>, KrillaError> {
    let mut pdf = Document::new_with(SerializeSettings {
        configuration: configuration(ua2),
        enable_tagging: true,
        ascii_compatible: true,
        ..SerializeSettings::default()
    });
    let place = XyzDestination::new(0, Point::from_xy(20.0, 20.0)).with_element(target.map(id));
    let named = NamedDestination::new("top".into(), place.clone());

    let mut page = pdf.start_page();
    let ids = squares(&mut page, 10);
    let area = Rect::from_xywh(20.0, 34.0, 8.0, 8.0).unwrap();
    let link = page.add_tagged_annotation(Annotation::new_link(
        LinkAnnotation::new(area, Target::Destination(named.into())),
        Some("up".into()),
    ));
    let area = Rect::from_xywh(20.0, 46.0, 8.0, 8.0).unwrap();
    let unnamed = page.add_tagged_annotation(Annotation::new_link(
        LinkAnnotation::new(area, Target::Destination(place.clone().into())),
        Some("up".into()),
    ));
    page.finish();

    let leaf = |i: usize| Node::from(ids[i]);
    let math = |element: &str, children: Vec<Node>| {
        TagGroup::with_children(Tag::MathML(element.into()), children)
    };
    let xml = EmbeddedFile {
        path: "formula.xml".into(),
        mime_type: MimeType::new("application/mathml+xml"),
        description: Some("The formula in MathML".into()),
        association_kind: AssociationKind::Supplement,
        data: b"<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mi>x</mi></math>"
            .as_slice()
            .into(),
        modification_date: None,
        compress: Some(false),
        location: None,
    };
    let formula = |i: usize| {
        let leaf = Tag::MathML("mi".into())
            .with_attributes(Some(vec![("mathvariant".into(), "normal".into())]))
            .with_actual_text(Some("x".into()));
        TagGroup::with_children(
            Tag::Formula(Some("x".into())),
            vec![
                math(
                    "math",
                    vec![TagGroup::with_children(leaf, vec![Node::from(ids[i])]).into()],
                )
                .into(),
            ],
        )
        .with_files(vec![xml.clone()])
    };
    let one = NonZeroU16::new(1).unwrap();
    let mut tree = TagTree::new();
    tree.push(TagGroup::with_children(Tag::Title, vec![leaf(0)]));
    tree.push(TagGroup::with_children(
        Tag::Hn(one, Some("Heading".into())).with_id(Some(id("heading"))),
        vec![leaf(1)],
    ));
    tree.push(TagGroup::with_children(
        Tag::P,
        vec![
            TagGroup::with_children(Tag::Link, vec![Node::from(link), leaf(2)]).into(),
            TagGroup::with_children(Tag::Link, vec![Node::from(unnamed), leaf(3)]).into(),
            TagGroup::with_children(Tag::Reference.with_id(Some(id("reference"))), vec![leaf(4)])
                .with_refs(vec![id("note")])
                .into(),
            formula(5).into(),
            formula(6).into(),
        ],
    ));
    tree.push(
        TagGroup::with_children(
            Tag::Note
                .with_note_type(Some(NoteType::Footnote))
                .with_id(Some(id("note"))),
            vec![TagGroup::with_children(Tag::P, vec![leaf(7)]).into()],
        )
        .with_refs(vec![id("reference")]),
    );
    tree.push(TagGroup::with_children(
        Tag::L(ListNumbering::Description),
        vec![
            TagGroup::with_children(
                Tag::LI,
                vec![
                    TagGroup::with_children(Tag::Lbl, vec![leaf(8)]).into(),
                    TagGroup::with_children(Tag::LBody, vec![leaf(9)]).into(),
                ],
            )
            .into(),
        ],
    ));
    pdf.set_tag_tree(tree.with_lang(Some("en".into())));
    let mut outline = Outline::new();
    outline.push_child(OutlineNode::new("Heading".into(), place));
    pdf.set_outline(outline);
    pdf.set_metadata(Metadata::new().title("Test".into()).language("en".into()));
    pdf.finish()
}

/// Writes a PDF where `FOLIO_PDF_OUT` says, and gives its text.
fn written(name: &str, pdf: &[u8]) -> String {
    if let Some(dir) = std::env::var_os("FOLIO_PDF_OUT") {
        std::fs::write(std::path::Path::new(&dir).join(name), pdf).unwrap();
    }
    String::from_utf8_lossy(pdf).into_owned()
}

#[test]
fn a_ua2_document_has_what_the_standard_asks_for() {
    let pdf = document(true, Some("heading")).unwrap();
    let text = written("krilla-ua2.pdf", &pdf);
    let count = |what: &str| text.matches(what).count();
    assert!(text.starts_with("%PDF-2.0"));
    assert_eq!(count("<pdfuaid:part>2<"), 1);
    assert_eq!(count("<pdfuaid:rev>2024<"), 1);
    assert_eq!(count("(http://iso.org/pdf2/ssn)"), 1);
    assert_eq!(count("(http://www.w3.org/1998/Math/MathML)"), 1);
    assert_eq!(count("/S/FENote"), 1);
    assert_eq!(count("/NoteType/Footnote"), 1);
    assert_eq!(count("/ListNumbering/Description"), 1);
    assert_eq!(count("/mathvariant(normal)"), 2);
    // The note and its reference name each other.
    assert_eq!(count("/Ref["), 2);
    // Two formulas with the same file, which the document does not list.
    assert_eq!(count("/AF["), 2);
    assert_eq!(count("/Type/Filespec"), 1);
    assert_eq!(count("/EmbeddedFiles"), 0);
    // The named destination, and the go-to actions of the link without a
    // name and the outline.
    assert_eq!(count("/SD["), 1);
    assert_eq!(count("/S/GoTo"), 2);
}

#[test]
fn a_ua2_destination_names_an_element_of_the_tree() {
    assert!(matches!(
        document(true, None),
        Err(KrillaError::Validation(errors)) if errors.len() == 1
    ));
    assert!(matches!(
        document(true, Some("nothing")),
        Err(KrillaError::UnknownTagId(_, None))
    ));
}

#[test]
fn a_pdf_17_has_none_of_it() {
    let pdf = document(false, Some("heading")).unwrap();
    let text = written("krilla-17.pdf", &pdf);
    for new in [
        "/Namespaces",
        "/NS ",
        "/FENote",
        "/NoteType",
        "/Ref[",
        "/AF[",
        "/Filespec",
        "/SD",
        "/GoTo",
    ] {
        assert!(!text.contains(new), "{new} in a PDF 1.7");
    }
    assert!(text.contains("/ListNumbering/None"));
}
