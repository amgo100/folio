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
use crate::explain::ElementAt;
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
    /// Whether the call gives it by position (`#figure([..], [Caption])`),
    /// which edit operations that set or remove a field by name do not
    /// change, rather than by name.
    pub positional: bool,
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
    pub(crate) fn of(schema: &ElementSchema) -> Self {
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

/// The element of a build written innermost around bytes `range` of a
/// source (of the instances one place makes, the first in document order),
/// with the elements around it in the styled tree that are written in the
/// same source, from the outermost in. With an empty range, the element
/// [`crate::explain::element_at`] finds at that byte; with an element's own
/// range, that element, even where a child starts at the same byte. `None`
/// where the build styles no element written there. Fails when an edit to
/// the world cancels it, or a query panics in a long-lived world.
pub fn element_around(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
) -> Result<Option<(ElementAt, Vec<Around>)>, Failed> {
    let Some(styled) = crate::styles(world, target, variant)? else {
        return Ok(None);
    };
    let Some(source) = world.source(path) else {
        return Ok(None);
    };
    struct Best<'a> {
        node: &'a StyledNode,
        range: Range<usize>,
        chain: Vec<Around>,
    }
    fn walk<'a>(
        node: &'a StyledNode,
        source: &folio_syntax::Source,
        want: &Range<usize>,
        stack: &mut Vec<Around>,
        best: &mut Option<Best<'a>>,
    ) {
        let mut pushed = false;
        if let NodeName::Element(name) = &node.name
            && node.span.id() == Some(source.id())
            && let Some(found) = source.find(node.span)
        {
            let range = found.range();
            if range.start <= want.start && want.end <= range.end {
                // Of nodes written in the same place, the first in
                // document order; but where the place is a call, the
                // element it calls, inside another written at the same
                // bytes (a paragraph that is only an image's call).
                let inside = |b: &Best<'_>| {
                    b.range == range
                        && stack
                            .iter()
                            .any(|a| a.span == b.node.span && a.range == b.range)
                        && calls(&found, name)
                };
                if best
                    .as_ref()
                    .is_none_or(|b| range.len() < b.range.len() || inside(b))
                {
                    *best = Some(Best {
                        node,
                        range: range.clone(),
                        chain: stack.clone(),
                    });
                }
                stack.push(Around {
                    name: name.clone(),
                    span: node.span,
                    range,
                });
                pushed = true;
            }
        }
        for child in &node.children {
            walk(child, source, want, stack, best);
        }
        if pushed {
            stack.pop();
        }
    }
    let mut best = None;
    walk(&styled.root, &source, &range, &mut Vec::new(), &mut best);
    let Some(best) = best else {
        return Ok(None);
    };
    let NodeName::Element(name) = &best.node.name else {
        return Ok(None);
    };
    let label = crate::document(world, variant)?
        .as_ref()
        .and_then(|doc| crate::explain::label_of(&doc.root, best.node.location));
    Ok(Some((
        ElementAt {
            name: name.clone(),
            label,
            location: best.node.location,
            span: best.node.span,
            range: best.range,
        },
        best.chain,
    )))
}

/// Whether a node is a call of an element, by its name without a
/// namespace (`#exam.part[..]` calls `exam.part`).
fn calls(node: &LinkedNode<'_>, name: &QualifiedName) -> bool {
    node.kind() == SyntaxKind::FuncCall
        && node.children().next().is_some_and(|callee| {
            let text = callee.get().full_text();
            text.rsplit('.').next() == Some(name.name.as_str())
        })
}

/// An element around another in the styled tree, written in the same
/// source.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Around {
    /// Its name.
    pub name: QualifiedName,
    /// Its node in the source.
    pub span: Span,
    /// Its bytes in the source.
    pub range: Range<usize>,
}

/// What the inspector shows for the element of a build written innermost
/// around bytes `range` of a source, as [`element_around`] finds it. `None`
/// where the build styles no element written there, or the document could
/// not be styled. Fails when an edit to the world cancels it, or a query
/// panics in a long-lived world.
pub fn inspect(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
) -> Result<Option<Inspection>, Failed> {
    let Some((at, around)) = element_around(world, target, variant, path, range)? else {
        return Ok(None);
    };
    let Some(source) = world.source(path) else {
        return Ok(None);
    };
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
        .map(|a| inspected(&a.name, a.span, a.range.clone()))
        .collect();
    let element = inspected(&at.name, at.span, at.range.clone());
    let linked = source.find(at.span);
    let call = linked.as_ref().filter(|n| n.kind() == SyntaxKind::FuncCall);
    let written = call
        .map(|c| written_args(c, source.text()))
        .unwrap_or_default();
    let schema = schema_of(world, &at.name);
    let mut fields = Vec::new();
    // Written positional arguments, by the names evaluation binds them to.
    if let Some(schema) = schema {
        let named: Vec<&str> = written.unscoped.iter().map(EcoString::as_str).collect();
        let named = folio_edit::given_by_name(schema, named);
        let by_position: Vec<(EcoString, Written)> = schema
            .bind_positional(&named, &written.content)
            .into_iter()
            .zip(written.positional.iter())
            .filter_map(|(name, w)| Some((name?, w)))
            .filter(|(name, _)| *name != folio_component::BODY)
            .map(|(name, w)| (EcoString::from(name), w.clone()))
            .collect();
        for decl in &schema.fields {
            let name: EcoString = decl.name.as_str().into();
            let positional = schema.positional.contains(&decl.name);
            let find = |list: &[(EcoString, Written)]| {
                list.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, w)| w.clone())
            };
            fields.push(Field {
                ty: type_text(&decl.ty),
                default: decl.default.as_ref().map(crate::explain::value_text),
                required: decl.default.is_none(),
                positional,
                written: find(&written.named).or_else(|| find(&by_position)),
                name,
            });
        }
    }
    if crate::switches::takes_switches(&at.name) {
        condition_fields(&mut fields, &written);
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

/// Of the fields an `#in-variant` or `#except-variant` can have, keeps what
/// goes with what its call writes: variants or switches, since a call takes
/// not both, and the only switch written as a required field, since a call
/// needs one.
fn condition_fields(fields: &mut Vec<Field>, written: &Args) {
    let is_variant = |f: &Field| matches!(f.name.as_str(), "variant" | "variants");
    let given = |f: &Field| f.written.is_some();
    // The dictionary of switches only where a call writes it.
    fields.retain(|f| f.name != "switches" || given(f));
    let switches = fields.iter().filter(|f| !is_variant(f) && given(f)).count();
    if switches > 0 {
        // Nor another value for a switch the dictionary may give.
        let dictionary = fields.iter().any(|f| f.name == "switches");
        fields.retain(|f| given(f) || !(is_variant(f) || dictionary));
        for field in fields.iter_mut().filter(|f| f.written.is_some()) {
            field.required = switches == 1;
        }
    } else if !written.positional.is_empty() || fields.iter().any(given) {
        fields.retain(|f| is_variant(f) || given(f));
    }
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
    /// Whether each positional argument may be content (`may_be_content`).
    content: Vec<bool>,
    /// The fields named without a scope, which a positional argument
    /// passes over (`caption@pptx` gives no `caption`).
    unscoped: Vec<EcoString>,
}

fn written_args(call: &LinkedNode<'_>, text: &str) -> Args {
    let slice = |range: &Range<usize>| text.get(range.clone()).unwrap_or_default().to_owned();
    let mut out = Args::default();
    let Some(args) = call.children().find(|c| c.kind() == SyntaxKind::Args) else {
        return out;
    };
    // Every positional argument in source order, content blocks after the
    // parentheses included, as evaluation binds them (`bind_positional`).
    for child in args.children() {
        match child.kind() {
            SyntaxKind::Named => {
                let Some(named) = child.cast::<ast::Named<'_>>() else {
                    continue;
                };
                let Some(value) = child.find(named.expr().span()) else {
                    continue;
                };
                if named.scope().is_none() {
                    out.unscoped.push(named.name().as_str().into());
                }
                out.named.push((
                    named.name().as_str().into(),
                    Written {
                        text: slice(&value.range()),
                        range: value.range(),
                        positional: false,
                    },
                ));
            }
            SyntaxKind::Spread => {}
            kind if !kind.is_trivia() && child.cast::<ast::Expr<'_>>().is_some() => {
                out.content.push(folio_edit::may_be_content(child.get()));
                out.positional.push(Written {
                    text: slice(&child.range()),
                    range: child.range(),
                    positional: true,
                });
            }
            _ => {}
        }
    }
    out
}

fn schema_of<'a>(world: &'a World, name: &QualifiedName) -> Option<&'a ElementSchema> {
    folio_core::model::editing_schema(world.db(), world.project(), name)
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
    let db = world.db();
    let host = folio_core::db::component_host(db, world.project()).as_ref();
    // Each item's schema as completion resolved it: the project's own, a
    // built-in one, or its component's.
    let schema = |label: &str, detail: &str| -> Option<&ElementSchema> {
        fn in_component<'a>(
            component: &'a folio_component::Registered,
            name: &str,
        ) -> Option<&'a ElementSchema> {
            component.element(name)
        }
        if detail == "this project" {
            let project = host?
                .components()
                .find(|c| c.name().as_str() == folio_core::eval::PROJECT)?;
            return in_component(project, label);
        }
        if detail == "built in" {
            return folio_core::model::builtins()
                .iter()
                .find(|b| b.schema.name.as_str() == label)
                .map(|b| &b.schema);
        }
        let component = host?
            .components()
            .find(|c| detail == format!("component `{}`", c.name()))?;
        let name = label.rsplit_once('.').map_or(label, |(_, name)| name);
        in_component(component, name)
    };
    crate::complete::elements(world, "", true)
        .into_iter()
        .filter_map(|item| {
            let schema = schema(&item.label, &item.detail)?;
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
