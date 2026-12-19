//! The element inspector and the insert menu of an editor's panels (SPEC
//! §12.4): what element is written at a place, with its schema and the
//! fields its call writes, the elements around it, and the elements a
//! project can insert.
//!
//! [`inspect`] answers for the element of a build written innermost around
//! a byte of a source, as [`crate::explain::element_at`] finds it: its
//! name, label, node id ([`World::node_id`], which edit operations name),
//! the bytes of its call, its schema's fields with the source text of the
//! value each is written with, its classes and its body, and the elements
//! written around it from the outermost in, a breadcrumb. [`insertable`]
//! lists the elements a call can make, as completion after `#` offers
//! them, each with its schema.

use std::ops::Range;

use ecow::EcoString;
use folio_component::{Body, ElementKind, ElementSchema, QualifiedName, Target};
use folio_core::style::{NodeName, StyledNode};
use folio_syntax::ast::AstNode;
use folio_syntax::{LinkedNode, NodeId, Span, SyntaxKind, ast};

use crate::definition::type_text;
use crate::{Failed, Name, World};

/// A field of an element, as its schema declares it and its call writes
/// it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Field {
    /// Its name.
    pub name: EcoString,
    /// Its type, as a declaration writes it: `int`, `choice("a", "b")`; for
    /// a universal field (`class`, `id`, …) that the schema does not
    /// declare, `universal`.
    pub ty: String,
    /// Its default value as source text; `None` for a required field.
    pub default: Option<String>,
    /// Whether a call must give it.
    pub required: bool,
    /// Whether a call may give it by position.
    pub positional: bool,
    /// The value the call writes, if it writes one.
    pub written: Option<Written>,
}

/// A value a call writes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Written {
    /// Its source text.
    pub text: String,
    /// Its bytes in the source.
    pub range: Range<usize>,
}

/// An element written in a source, as the inspector shows it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Inspected {
    /// Its name, qualified for a component's: `exam.question`.
    pub name: QualifiedName,
    /// Its node's id, which edit operations name; `None` where the node is
    /// not a call that an operation can change.
    pub node: Option<NodeId>,
    /// The bytes of the element in its source.
    pub range: Range<usize>,
    /// What kind of element it is.
    pub kind: Option<ElementKind>,
}

/// What the inspector shows for a place in a source.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Inspection {
    /// The element written innermost around the place.
    pub element: Inspected,
    /// Its label, if it has one.
    pub label: Option<EcoString>,
    /// Whether it is written as a call (`#name(..)[..]`), whose fields,
    /// classes and hints edit operations can set; an element written as
    /// markup (a heading, a list item) is not.
    pub call: bool,
    /// Its fields: the schema's in declaration order, then the universal
    /// fields the call writes.
    pub fields: Vec<Field>,
    /// The classes its `class` field writes.
    pub classes: Vec<EcoString>,
    /// Its body: `none`, `inline`, `blocks`, or the names of its slots.
    pub body: BodyShape,
    /// The elements written around it, from the outermost in.
    pub ancestors: Vec<Inspected>,
}

/// What an element's body holds.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum BodyShape {
    /// No body.
    None,
    /// Inline content.
    Inline,
    /// Blocks.
    Blocks,
    /// Named slots.
    Slots(Vec<EcoString>),
}

impl BodyShape {
    fn of(schema: &ElementSchema) -> Self {
        use folio_component::ContentKind;
        match &schema.body {
            Body::None => Self::None,
            Body::Content(ContentKind::Inline) => Self::Inline,
            Body::Content(ContentKind::Blocks) => Self::Blocks,
            Body::Slots(slots) => {
                Self::Slots(slots.iter().map(|s| s.name.as_str().into()).collect())
            }
        }
    }
}

/// The name of an element kind, as hosts read it: `block`, `inline`,
/// `float`, `note` or `slide`.
pub fn kind_name(kind: ElementKind) -> &'static str {
    match kind {
        ElementKind::Block => "block",
        ElementKind::Inline => "inline",
        ElementKind::Float => "float",
        ElementKind::Note => "note",
        ElementKind::Slide => "slide",
    }
}

/// What the inspector shows for the element of a build written innermost
/// around a byte of a source (of the instances one place makes, the first
/// in document order). `None` where the build styles no element written
/// there, or the document could not be styled. Fails when an edit to the
/// world cancels it, or a query panics in a long-lived world.
pub fn inspect(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    byte: usize,
) -> Result<Option<Inspection>, Failed> {
    let Some(at) = crate::explain::element_at(world, target, variant, path, byte)? else {
        return Ok(None);
    };
    let Some(source) = world.source(path) else {
        return Ok(None);
    };
    let Some(styled) = crate::styles(world, target, variant)? else {
        return Ok(None);
    };
    // Every element written around the byte in this source, once per
    // place: the first instance in document order.
    let mut around: Vec<(QualifiedName, Span, Range<usize>)> = Vec::new();
    fn walk(
        node: &StyledNode,
        source: &folio_syntax::Source,
        byte: usize,
        around: &mut Vec<(QualifiedName, Span, Range<usize>)>,
    ) {
        if let NodeName::Element(name) = &node.name
            && node.span.id() == Some(source.id())
            && let Some(found) = source.find(node.span)
        {
            let range = found.range();
            if range.start <= byte
                && byte <= range.end
                && !around.iter().any(|(_, s, _)| *s == node.span)
            {
                around.push((name.clone(), node.span, range));
            }
        }
        for child in &node.children {
            walk(child, source, byte, around);
        }
    }
    walk(&styled.root, &source, byte, &mut around);
    // Outermost first; of equal ranges (an element made by markup inside
    // another's), the one met first.
    around.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then(a.2.start.cmp(&b.2.start)));
    let inspected = |name: &QualifiedName, span: Span, range: Range<usize>| Inspected {
        kind: schema_of(world, name).map(|s| s.kind),
        node: source
            .find(span)
            .filter(|n| n.kind() == SyntaxKind::FuncCall)
            .and_then(|_| world.node_id(span)),
        name: name.clone(),
        range,
    };
    let ancestors = around
        .iter()
        .filter(|(_, span, _)| *span != at.span)
        .map(|(name, span, range)| inspected(name, *span, range.clone()))
        .collect();
    let element = inspected(&at.name, at.span, at.range.clone());
    let linked = source.find(at.span);
    let call = linked.as_ref().filter(|n| n.kind() == SyntaxKind::FuncCall);
    let written = call
        .map(|c| written_args(c, source.text()))
        .unwrap_or_default();
    let schema = schema_of(world, &at.name);
    let mut fields = Vec::new();
    let mut positional_written = written.positional.iter();
    if let Some(schema) = schema {
        for decl in &schema.fields {
            let name: EcoString = decl.name.as_str().into();
            let positional = schema.positional.contains(&decl.name);
            let by_name = written
                .named
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, w)| w.clone());
            let by_position = if positional && by_name.is_none() {
                positional_written.next().cloned()
            } else {
                None
            };
            fields.push(Field {
                ty: type_text(&decl.ty),
                default: decl.default.as_ref().map(crate::explain::value_text),
                required: decl.default.is_none(),
                positional,
                written: by_name.or(by_position),
                name,
            });
        }
    }
    for (name, value) in &written.named {
        if fields.iter().any(|f| f.name == *name) {
            continue;
        }
        if folio_component::UNIVERSAL_FIELDS.contains(&name.as_str()) {
            fields.push(Field {
                name: name.clone(),
                ty: "universal".into(),
                default: None,
                required: false,
                positional: false,
                written: Some(value.clone()),
            });
        }
    }
    let classes = written
        .named
        .iter()
        .find(|(n, _)| n == "class")
        .map(|(_, w)| classes_of(&w.text))
        .unwrap_or_default();
    let label = at.label.clone();
    Ok(Some(Inspection {
        element,
        label,
        call: call.is_some(),
        fields,
        classes,
        body: schema.map(BodyShape::of).unwrap_or(BodyShape::None),
        ancestors,
    }))
}

/// The classes a `class` field's source text names: the words of a string
/// literal, or of each string of an array.
fn classes_of(text: &str) -> Vec<EcoString> {
    let mut classes = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else { break };
        classes.extend(after[..end].split_whitespace().map(EcoString::from));
        rest = &after[end + 1..];
    }
    classes
}

/// The arguments a call writes.
#[derive(Debug, Default)]
struct Args {
    named: Vec<(EcoString, Written)>,
    positional: Vec<Written>,
}

fn written_args(call: &LinkedNode<'_>, text: &str) -> Args {
    let slice = |range: &Range<usize>| text.get(range.clone()).unwrap_or_default().to_owned();
    let mut out = Args::default();
    let Some(args) = call.children().find(|c| c.kind() == SyntaxKind::Args) else {
        return out;
    };
    for child in args.children() {
        match child.kind() {
            SyntaxKind::Named => {
                let Some(named) = child.cast::<ast::Named<'_>>() else {
                    continue;
                };
                let Some(value) = child.find(named.expr().span()) else {
                    continue;
                };
                out.named.push((
                    named.name().as_str().into(),
                    Written {
                        text: slice(&value.range()),
                        range: value.range(),
                    },
                ));
            }
            // A content block is the body, not a field.
            SyntaxKind::ContentBlock | SyntaxKind::Spread => {}
            kind if !kind.is_trivia() && child.cast::<ast::Expr<'_>>().is_some() => {
                out.positional.push(Written {
                    text: slice(&child.range()),
                    range: child.range(),
                });
            }
            _ => {}
        }
    }
    out
}

fn schema_of<'a>(world: &'a World, name: &QualifiedName) -> Option<&'a ElementSchema> {
    folio_core::model::schema(world.db(), world.project(), name)
}

/// An element the insert menu offers.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Insertable {
    /// The name a call writes: unqualified where it resolves to the
    /// element, else qualified.
    pub name: EcoString,
    /// Where it comes from: `built in`, `this project` or ``component
    /// `exam` ``.
    pub detail: EcoString,
    /// What kind of element it is.
    pub kind: ElementKind,
    /// The fields a call must give, with their types.
    pub required: Vec<(EcoString, String)>,
    /// What its body holds.
    pub body: BodyShape,
}

/// The elements a call can make in the project, in the order completion
/// after `#` offers them: the project's own, the built-in ones, then each
/// component's.
pub fn insertable(world: &World) -> Vec<Insertable> {
    crate::complete::elements(world, "", true)
        .into_iter()
        .filter_map(|item| {
            let name = QualifiedName::new(&item.label)?;
            let schema = schema_of(world, &name)?;
            Some(Insertable {
                name: item.label,
                detail: item.detail,
                kind: schema.kind,
                required: schema
                    .fields
                    .iter()
                    .filter(|f| f.default.is_none())
                    .map(|f| (f.name.as_str().into(), type_text(&f.ty)))
                    .collect(),
                body: BodyShape::of(schema),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::classes_of;

    #[test]
    fn classes_from_strings() {
        assert_eq!(classes_of(r#""a b""#), ["a", "b"]);
        assert_eq!(classes_of(r#"("a", "c d")"#), ["a", "c", "d"]);
        assert!(classes_of("x").is_empty());
    }
}
