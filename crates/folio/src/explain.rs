//! The computed-style inspector (SPEC §5.1, §12.3): which rules style an
//! element, and why each of its computed properties has its value.
//!
//! [`element_at`] finds the element written at a place in a source, in a
//! build's styled tree; [`explain`] answers, for every property of the
//! build, the element's computed value, where it comes from (a
//! declaration, the parent, the initial value or the manifest's language)
//! and the declarations that apply to it, each with its origin, its rule's
//! selector and specificity, and whether it is a local override (SPEC
//! §5.4). Its values are those of [`crate::styles`].

use ecow::EcoString;
use folio_component::{QualifiedName, Target};
use folio_core::style::{NodeName, StyledNode};
use folio_syntax::Span;

pub use folio_core::style::{Declaration, Explained, Explanation, PropertySource};

use crate::locate::Location;
use crate::{Failed, Name, World};

/// An element instance of a build, found at a place in a source.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ElementAt {
    /// The element's name.
    pub name: QualifiedName,
    /// Its label, if it has one.
    pub label: Option<EcoString>,
    /// Its location in the build.
    pub location: Location,
    /// The element in its source.
    pub span: Span,
    /// The bytes of the element in the source's text.
    pub range: std::ops::Range<usize>,
}

/// The innermost element of a build whose source holds a byte of a source:
/// of the instances one place makes (a loop, a function called twice), the
/// first in document order. `None` where the build styles no element
/// written there, or the document could not be styled.
pub fn element_at(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    byte: usize,
) -> Result<Option<ElementAt>, Failed> {
    let Some(styled) = crate::styles(world, target, variant)? else {
        return Ok(None);
    };
    let Some(source) = world.source(path) else {
        return Ok(None);
    };
    // The deepest node that holds the byte; of nodes as deep, the first.
    let mut best: Option<(usize, &StyledNode, std::ops::Range<usize>)> = None;
    fn walk<'a>(
        node: &'a StyledNode,
        depth: usize,
        source: &folio_syntax::Source,
        byte: usize,
        best: &mut Option<(usize, &'a StyledNode, std::ops::Range<usize>)>,
    ) {
        if let NodeName::Element(_) = node.name
            && node.span.id() == Some(source.id())
            && let Some(found) = source.find(node.span)
        {
            let range = found.range();
            if range.start <= byte
                && byte <= range.end
                && best.as_ref().is_none_or(|(d, _, _)| depth > *d)
            {
                *best = Some((depth, node, range));
            }
        }
        for child in &node.children {
            walk(child, depth + 1, source, byte, best);
        }
    }
    walk(&styled.root, 0, &source, byte, &mut best);
    let Some((_, node, range)) = best else {
        return Ok(None);
    };
    let NodeName::Element(name) = &node.name else {
        return Ok(None);
    };
    let label = crate::document(world, variant)?
        .as_ref()
        .and_then(|doc| label_of(&doc.root, node.location));
    Ok(Some(ElementAt {
        name: name.clone(),
        label,
        location: node.location,
        span: node.span,
        range,
    }))
}

/// Explains the computed style of the element at `location` in a build:
/// for every property, its value, where it comes from and the declarations
/// that apply (SPEC §5.1). `None` when the document could not be styled or
/// the build has no such element. Fails when an edit to the world cancels
/// it, or a query panics in a long-lived world ([`Failed`]).
pub fn explain(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    location: Location,
) -> Result<Option<Explanation>, Failed> {
    crate::stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        folio_core::style::explain(db, build, location)
    })
}

/// The label of the element at `location` in a document tree.
fn label_of(element: &folio_core::eval::Element, location: Location) -> Option<EcoString> {
    use folio_core::eval::{Node, Value};
    if element.location == location {
        return element.label.clone();
    }
    for (_, value) in element.fields.iter() {
        let Value::Content(content) = value else {
            continue;
        };
        for node in content.nodes() {
            let found = match node {
                Node::Element(child) => label_of(child, location),
                Node::Slot(slot) => slot.body.nodes().iter().find_map(|node| match node {
                    Node::Element(child) => label_of(child, location),
                    _ => None,
                }),
                _ => None,
            };
            if found.is_some() {
                return found;
            }
        }
    }
    None
}

/// A computed value as a stylesheet writes it: lengths in points, ratios
/// as percentages, colours in hex, keywords bare, strings quoted.
pub fn value_text(value: &folio_component::Value) -> String {
    use folio_component::Value as V;
    let number = |x: f64| {
        let text = format!("{:.3}", (x * 1000.0).round() / 1000.0);
        let text = text.trim_end_matches('0').trim_end_matches('.');
        if text == "-0" {
            "0".to_owned()
        } else {
            text.to_owned()
        }
    };
    let list = |items: &[V], sep: &str| items.iter().map(value_text).collect::<Vec<_>>().join(sep);
    match value {
        V::None => "none".into(),
        V::Auto => "auto".into(),
        V::Bool(b) => b.to_string(),
        V::Int(i) => i.to_string(),
        V::Number(n) => number(n.get()),
        V::Str(s) => format!("{s:?}"),
        V::Keyword(k) => k.to_string(),
        V::Length(abs) => format!("{}pt", number(abs.to_pt())),
        V::Em(em) => format!("{}em", number(em.get())),
        V::Ratio(r) => format!("{}%", number(r.get() * 100.0)),
        V::Color(c) if c.a == 255 => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
        V::Color(c) => format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a),
        V::Duration(s) => format!("{}s", number(s.get())),
        V::Angle(a) => format!("{}deg", number(a.get().to_degrees())),
        V::Fraction(f) => format!("{}fr", number(f.get())),
        V::Call(name, args) => format!("{name}({})", list(args, ", ")),
        V::Array(items) => list(items, ", "),
        V::Dict(entries) => format!(
            "({})",
            entries
                .iter()
                .map(|(k, v)| format!("{k}: {}", value_text(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
