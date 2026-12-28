//! The integration tests of `folio-edit`, one executable (tests/README.md).

mod blocks;
mod buffer;
mod fragment;
mod graphic;
mod labels;
mod markup;
mod math;
mod operations;
mod roundtrip;
mod selection;
mod table;

use std::num::NonZeroU16;

use ecow::EcoVec;
use folio_component::{
    Body, ContentKind, ElementKind, ElementSchema, FieldDecl, FieldType, Name, Value,
};
use folio_edit::{Buffer, FileKind};
use folio_syntax::{FileId, LinkedNode, NodeId, SyntaxKind};

/// The schemas the tests edit against: exam-like elements.
pub fn schemas() -> Vec<ElementSchema> {
    let name = |n: &str| Name::new(n).unwrap();
    let mut question = ElementSchema::new(name("question"), ElementKind::Block);
    question.fields = EcoVec::from([
        FieldDecl::with_default(name("marks"), FieldType::Number, Value::None),
        FieldDecl::with_default(
            name("level"),
            FieldType::Choice(EcoVec::from(["core".into(), "extension".into()])),
            Value::None,
        ),
    ]);
    question.body = Body::Content(ContentKind::Blocks);
    let mut part = question.clone();
    part.name = name("part");
    let mut term = ElementSchema::new(name("term"), ElementKind::Inline);
    term.body = Body::Content(ContentKind::Inline);
    let mut image = ElementSchema::new(name("image"), ElementKind::Inline);
    image.fields = EcoVec::from([FieldDecl::required(name("path"), FieldType::Str)]);
    image.positional = EcoVec::from([name("path")]);
    let mut figure = ElementSchema::new(name("figure"), ElementKind::Float);
    figure.fields = EcoVec::from([FieldDecl::with_default(
        name("caption"),
        FieldType::Content,
        Value::None,
    )]);
    figure.positional = EcoVec::from([name("body"), name("caption")]);
    figure.body = Body::Content(ContentKind::Blocks);
    // As a project with the switch `audience` has it.
    let mut in_variant = ElementSchema::new(name("in-variant"), ElementKind::Inline);
    in_variant.fields = EcoVec::from([
        FieldDecl::required(name("variant"), FieldType::Str),
        FieldDecl::with_default(
            name("audience"),
            FieldType::Choice(EcoVec::from(["student".into(), "teacher".into()])),
            Value::None,
        ),
    ]);
    in_variant.positional = EcoVec::from([name("variant"), name("body")]);
    in_variant.body = Body::Content(ContentKind::Inline);
    let mut footnote = ElementSchema::new(name("footnote"), ElementKind::Note);
    footnote.body = Body::Content(ContentKind::Blocks);
    vec![question, part, term, image, figure, in_variant, footnote]
}

/// A content buffer opened with a text.
pub fn open(text: &str) -> Buffer {
    Buffer::open(
        FileId::from_raw(NonZeroU16::new(1).unwrap()),
        FileKind::Content,
        text,
    )
}

/// The id of the `n`th call in the buffer, in document order.
pub fn call(buffer: &Buffer, n: usize) -> NodeId {
    fn walk(node: &LinkedNode<'_>, out: &mut Vec<folio_syntax::Span>) {
        if node.kind() == SyntaxKind::FuncCall {
            out.push(node.get().span());
        }
        for child in node.children() {
            walk(&child, out);
        }
    }
    let mut spans = Vec::new();
    walk(&LinkedNode::new(buffer.source().root()), &mut spans);
    buffer.node_id(spans[n]).expect("every node has an id")
}
