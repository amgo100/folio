//! Hover documentation (SPEC §12.3): what is written at a place, from
//! element schemas, the property registry and the resolved document.
//!
//! - An element (its call, or a selector's element name): its schema page,
//!   as go-to-definition shows it ([`crate::definition::schema_text`]).
//! - A field of an element's call (`caption:`): its type, its default and
//!   the element it belongs to.
//! - A switch, where a script, a scope or a call names it: its values and
//!   the variants that have each.
//! - A property in a stylesheet: its type, initial value, inheritance,
//!   whether it affects layout or only paint, and the component it comes
//!   from.
//! - `align-areas` in a slide layout: its values and what it does.
//! - A token (`$accent`, `tok.accent`): its definitions, with their values.
//! - A label (where it is written, a reference or an id selector): what it
//!   names in each variant, the element and its number, and how a
//!   reference to it reads.

use std::ops::Range;

use folio_component::{Effect, QualifiedName};
use folio_core::pipeline::slides::{ALIGN_AREAS, ALIGN_AREAS_VALUES};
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
    // A query that panics shows nothing, as the long-lived world of an
    // editor keeps running.
    crate::stage(world, || hover_at(world, path, byte))
        .ok()
        .flatten()
}

/// [`hover`], unguarded.
fn hover_at(world: &World, path: &str, byte: usize) -> Option<Hover> {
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
            text: token_text(world, &token, path),
        });
    }
    if let Some(switch) = crate::switches::named_at(world, leaf) {
        return Some(Hover {
            range,
            text: crate::switches::describe(world, &switch),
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
            let in_layout =
                std::iter::successors(declaration.parent().cloned(), |n| n.parent().cloned())
                    .take(2)
                    .any(|n| n.kind() == SyntaxKind::SlideLayout);
            let text = match name == ALIGN_AREAS && in_layout {
                true => align_areas_text(),
                false => property_text(world, name)?,
            };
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
    let schema = folio_core::model::editing_schema(world.db(), world.project(), &element)?;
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
        .then(|| format!("`{field}`\n\nA field every element takes, `{element}` among them."))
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

/// The declaration `align-areas` of a slide layout (SPEC §11.3, D-2059-1).
fn align_areas_text() -> String {
    let values = ALIGN_AREAS_VALUES.map(|value| format!("`{value}`"));
    format!(
        "`{ALIGN_AREAS}`: {}, initially `auto`\n\nIn a slide layout: where the areas that share a \
         top stand. The tallest content stands at the start, centre or end of its area, and the \
         others start where it starts. `title`, and an area with a rule of its own, stand by \
         themselves.",
        values.join(", ")
    )
}

/// A token's definitions, as a use in the source at `from` sees them,
/// with their values and places.
fn token_text(world: &World, token: &str, from: &str) -> String {
    let mut out = format!("`${token}`\n");
    let found = crate::definition::token_definitions(world, token, from);
    if found.is_empty() {
        out.push_str("\nNo stylesheet defines it.\n");
    }
    for target in found {
        let crate::definition::Target::Source { path, range } = target else {
            continue;
        };
        let Some(source) = world.source(&path) else {
            continue;
        };
        // The definition's value: its node's text after the name and `:`,
        // without the `;` that ends it.
        let root = LinkedNode::new(source.root());
        let value = root
            .leaf_at(range.start, Side::After)
            .and_then(|name| name.parent().cloned())
            .filter(|decl| decl.kind() == SyntaxKind::TokenDecl)
            .map(|decl| {
                let text = &source.text()[range.end..decl.range().end];
                let text = text.trim_start().strip_prefix(':').unwrap_or(text);
                text.trim().trim_end_matches(';').trim().to_owned()
            })
            .unwrap_or_default();
        let line = source.text()[..range.start].matches('\n').count() + 1;
        out.push_str(&format!("\n- {} in {path}:{line}", code(&value)));
    }
    out
}

/// Text as Markdown code, fenced by more backticks than it holds in a row.
fn code(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let text = text.replace('\n', " ");
    if longest > 0 {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

/// What a label names in each variant: the element, its number and how a
/// reference to it reads.
fn label_text(world: &World, label: &str) -> String {
    let mut out = format!("`<{label}>`\n");
    let mut seen = Vec::new();
    let mut unresolved = Vec::new();
    let mut any = false;
    for (variant, target) in world.builds() {
        if seen.contains(&variant) {
            continue;
        }
        seen.push(variant.clone());
        let Ok(Some(resolution)) = crate::resolve(world, target, variant.as_ref()) else {
            unresolved.push(variant.clone());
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
            .and_then(|n| n.number.clone());
        // How a plain reference to it reads, one with no supplement.
        let reads = resolution
            .references
            .iter()
            .filter(|r| r.label == label && r.page.is_none())
            .find(|r| plain_reference(world, r.span))
            .map(|r| r.text.clone());
        let mut line = format!("\n- `{}`", labelled.element);
        if let Some(number) = number {
            line.push_str(&format!(", number {number}"));
        }
        if let Some(reads) = reads {
            line.push_str(&format!(", a reference reads {}", code(&reads)));
        }
        if let Some(variant) = &variant {
            line.push_str(&format!(" (in `{variant}`)"));
        }
        out.push_str(&line);
    }
    for variant in &unresolved {
        match variant {
            Some(v) => out.push_str(&format!(
                "\n- not resolved in `{v}`: the document has errors"
            )),
            None => out.push_str("\n- not resolved: the document has errors"),
        }
    }
    if !any && unresolved.is_empty() {
        out.push_str("\nNo element any variant shows has this label.\n");
    }
    out
}

/// Whether the reference made at a span is a plain one, `@label` with no
/// supplement.
fn plain_reference(world: &World, span: folio_syntax::Span) -> bool {
    let Some(location) = crate::diag::locate(&world.snapshot(), span.into()) else {
        return false;
    };
    let Some(source) = world.source(&location.path) else {
        return false;
    };
    let root = LinkedNode::new(source.root());
    root.leaf_at(location.bytes.start, Side::After)
        .and_then(|leaf| {
            std::iter::successors(Some(leaf), |n| n.parent().cloned())
                .find(|n| n.kind() == SyntaxKind::Ref)
        })
        .and_then(|node| {
            node.cast::<ast::Ref<'_>>()
                .map(|r| r.supplement().is_none())
        })
        .unwrap_or(false)
}
