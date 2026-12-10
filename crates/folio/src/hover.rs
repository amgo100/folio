//! Hover documentation (SPEC §12.3): what is written at a place, from
//! element schemas, the property registry and the resolved document.
//!
//! - An element (its call, or a selector's element name): its schema page,
//!   as go-to-definition shows it ([`crate::definition::schema_text`]).
//! - A field of an element's call (`caption:`): its type, its default and
//!   the element it belongs to.
//! - A property in a stylesheet: its type, initial value, inheritance,
//!   whether it affects layout or only paint, and the component it comes
//!   from.
//! - A token (`$accent`, `tok.accent`): its definitions, with their values.
//! - A label (where it is written, a reference or an id selector): what it
//!   names in each variant, the element and its number, and how a
//!   reference to it reads.

use std::ops::Range;

use folio_component::{Effect, QualifiedName};
use folio_syntax::{LinkedNode, Side, SyntaxKind, ast};

use crate::World;

/// What hovering a place shows.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Hover {
    /// The bytes it is about: the name hovered.
    pub range: Range<usize>,
    /// What to show, in Markdown.
    pub text: String,
}

/// What hovering a byte of a source shows; `None` where nothing documented
/// is written there.
pub fn hover(world: &World, path: &str, byte: usize) -> Option<Hover> {
    if let Some((label, range)) = crate::rename::label_at(world, path, byte) {
        return Some(Hover {
            range,
            text: label_text(world, &label),
        });
    }
    let source = world.source(path)?;
    let root = LinkedNode::new(source.root());
    for side in [Side::After, Side::Before] {
        let Some(leaf) = root.leaf_at(byte, side) else {
            continue;
        };
        if let Some(found) = at_leaf(world, &leaf, path) {
            return Some(found);
        }
    }
    None
}

/// What hovering a leaf shows.
fn at_leaf(world: &World, leaf: &LinkedNode<'_>, path: &str) -> Option<Hover> {
    let range = leaf.range();
    if let Some(token) = crate::definition::token_at(leaf) {
        return Some(Hover {
            range,
            text: token_text(world, &token),
        });
    }
    if let Some((namespace, name)) = crate::definition::element_at(world, leaf) {
        let element = crate::definition::resolve_element(world, namespace.as_deref(), &name)?;
        let text = crate::definition::schema_text(world, &element.to_string())?;
        return Some(Hover { range, text });
    }
    if leaf.kind() != SyntaxKind::Ident {
        return None;
    }
    let parent = leaf.parent()?;
    match parent.kind() {
        // A field's name in an element's call.
        SyntaxKind::Named if parent.children().next()?.range() == range => {
            let call = parent
                .parent()
                .filter(|a| a.kind() == SyntaxKind::Args)?
                .parent()
                .filter(|c| c.kind() == SyntaxKind::FuncCall)?;
            let text = field_text(world, call, leaf.leaf_text())?;
            Some(Hover { range, text })
        }
        _ if path.ends_with(".fsty") => {
            // A property's name in a declaration of a stylesheet: the text
            // before its `:`, qualified or not.
            let declaration = std::iter::successors(Some(parent.clone()), |n| n.parent().cloned())
                .take(3)
                .find(|n| n.kind() == SyntaxKind::Declaration)?;
            let source = world.source(path)?;
            let (name, _) = source.text()[declaration.range()].split_once(':')?;
            let start = declaration.offset() + (name.len() - name.trim_start().len());
            let name = name.trim();
            let end = start + name.len();
            if !(start <= range.start && range.end <= end) {
                return None;
            }
            let text = property_text(world, name)?;
            Some(Hover {
                range: start..end,
                text,
            })
        }
        _ => None,
    }
}

/// A field of the element a call makes.
fn field_text(world: &World, call: &LinkedNode<'_>, field: &str) -> Option<String> {
    let (namespace, name) = match call.cast::<ast::FuncCall<'_>>()?.callee() {
        ast::Expr::Ident(ident) => (None, ident.get().clone()),
        ast::Expr::FieldAccess(access) => match access.target() {
            ast::Expr::Ident(ns) => (Some(ns.get().clone()), access.field().get().clone()),
            _ => return None,
        },
        _ => return None,
    };
    let element = crate::definition::resolve_element(world, namespace.as_deref(), &name)?;
    let schema = folio_core::model::schema(world.db(), world.project(), &element)?;
    if let Some(decl) = schema.fields.iter().find(|f| f.name.as_str() == field) {
        let default = match &decl.default {
            Some(value) => format!(", default `{}`", crate::explain::value_text(value)),
            None => ", required".to_owned(),
        };
        return Some(format!(
            "`{field}`: {}{default}\n\nA field of `{element}`.",
            crate::definition::type_text(&decl.ty)
        ));
    }
    folio_component::UNIVERSAL_FIELDS
        .contains(&field)
        .then(|| format!("`{field}`\n\nA field every element takes."))
}

/// A property of the project's first build, by its name as a stylesheet
/// writes it.
fn property_text(world: &World, name: &str) -> Option<String> {
    let props = crate::complete::registry(world)?;
    let host = folio_core::db::component_host(world.db(), world.project()).as_ref();
    let id = QualifiedName::new(name)
        .and_then(|n| props.find(&n))
        .or_else(|| {
            // An unqualified name of a component's property, as bound.
            let resolved = host?.property(&QualifiedName::new(name)?).ok()?;
            let ns = resolved.component.manifest.namespace();
            props
                .iter()
                .find(|(_, p)| {
                    p.name.name.as_str() == name && p.name.namespace.as_ref() == Some(&ns)
                })
                .map(|(id, _)| id)
        })?;
    let prop = props.get(id);
    let from = match &prop.name.namespace {
        None => "Built into Folio.".to_owned(),
        Some(ns) => format!("From the component `{ns}`."),
    };
    let effect = match prop.effect {
        Effect::Paint => "repaints only",
        _ => "affects layout",
    };
    Some(format!(
        "`{}`: {}\n\nInitially `{}`; {}; {}.\n\n{from}",
        prop.name,
        crate::complete::property_type_text(&prop.ty),
        crate::explain::value_text(&prop.initial),
        if prop.inherited {
            "inherited"
        } else {
            "not inherited"
        },
        effect,
    ))
}

/// A token's definitions, with their values and places.
fn token_text(world: &World, token: &str) -> String {
    let mut out = format!("`${token}`\n");
    let found = crate::definition::token_definitions(world, token);
    if found.is_empty() {
        out.push_str("\nNo stylesheet of the project defines it.\n");
    }
    for target in found {
        let crate::definition::Target::Source { path, range } = target else {
            continue;
        };
        let Some(source) = world.source(&path) else {
            continue;
        };
        let text = source.text();
        // The definition's value: what follows its `:` up to its `;`.
        let rest = &text[range.end..];
        let value = rest
            .split_once(':')
            .map(|(_, v)| v.split(';').next().unwrap_or("").trim())
            .unwrap_or("");
        let line = text[..range.start].matches('\n').count() + 1;
        out.push_str(&format!("\n- `{value}` in {path}:{line}"));
    }
    out
}

/// What a label names in each variant: the element, its number and how a
/// reference to it reads.
fn label_text(world: &World, label: &str) -> String {
    let mut out = format!("`<{label}>`\n");
    let mut seen = Vec::new();
    let mut any = false;
    for (variant, target) in world.builds() {
        if seen.contains(&variant) {
            continue;
        }
        seen.push(variant.clone());
        let Ok(Some(resolution)) = crate::resolve(world, target, variant.as_ref()) else {
            continue;
        };
        let Some(labelled) = resolution.labels.iter().find(|l| l.label == label) else {
            continue;
        };
        any = true;
        let number = resolution
            .numbers
            .iter()
            .find(|n| n.target == labelled.target)
            .and_then(|n| {
                // As formatted, or else the counter's values.
                n.number.clone().or_else(|| {
                    let values: Vec<String> = n.values.iter().map(u64::to_string).collect();
                    (!values.is_empty()).then(|| values.join(".").into())
                })
            });
        let reads = resolution
            .references
            .iter()
            .find(|r| r.label == label && r.page.is_none())
            .map(|r| r.text.clone());
        let mut line = format!("\n- `{}`", labelled.element);
        if let Some(number) = number {
            line.push_str(&format!(", number {number}"));
        }
        if let Some(reads) = reads {
            line.push_str(&format!(", referred to as *{reads}*"));
        }
        if let Some(variant) = &variant {
            line.push_str(&format!(" (in `{variant}`)"));
        }
        out.push_str(&line);
    }
    if !any {
        out.push_str("\nNo element any variant shows has this label.\n");
    }
    out
}
