//! Go-to-definition (SPEC §12.3): where what is written at a place in a
//! source is defined.
//!
//! - An element's call (`#callout`, `#house.callout`) or the element name
//!   of a selector (`callout { .. }`, `house.callout { .. }`): the name in
//!   the element's `#element` declaration, in a content file of the project
//!   or of a package (SPEC §3.4, §4.3). A built-in element, or one of a
//!   component written in Rust, is declared in no file: its definition is
//!   its schema page ([`Target::Schema`], whose text [`schema_text`]
//!   writes).
//! - A label's reference (`@fig:ball`), a label as a value
//!   (`#ref(<fig:ball>)`) or an id selector (`#{fig:ball}`): where the
//!   label is written for its element ([`crate::rename::occurrences`]).
//! - A token's use (`$accent` in a stylesheet, `tok.accent` in content):
//!   its definitions in the project's stylesheets (`$accent: ..;`), each
//!   one, since which one a build uses depends on its variant and target.
//!
//! Unqualified element names are resolved as the global scope resolves
//! them, as far as names go: the project's own elements, then the built-in
//! ones, then a component's (SPEC §3.6). Hidden files, which the loader
//! leaves out, are not read.

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_component::{Body, ContentKind, ElementKind, FieldType, QualifiedName};
use folio_core::package::{Package, package_of, packages};
use folio_syntax::{LinkedNode, Side, SyntaxKind, ast};

use crate::World;
use crate::rename::OccurrenceKind;

/// Where something is defined.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Target {
    /// A place in a source of the world, by project path and bytes.
    Source {
        /// The source's project path.
        path: EcoString,
        /// The bytes of the defined name.
        range: Range<usize>,
    },
    /// The schema page of an element that no file declares: its qualified
    /// name, `figure` or `exam.question`.
    Schema(EcoString),
}

/// Where what is written at a byte of a source is defined; empty where
/// nothing defined is written there.
pub fn definition(world: &World, path: &str, byte: usize) -> Vec<Target> {
    if is_hidden(path) {
        return Vec::new();
    }
    // A label first: references, label values and id selectors.
    if let Some((label, _)) = crate::rename::label_at(world, path, byte) {
        return crate::rename::occurrences(world, &label)
            .into_iter()
            .filter(|o| matches!(o.kind, OccurrenceKind::Label | OccurrenceKind::Id))
            .map(|o| Target::Source {
                path: o.path,
                range: o.range,
            })
            .collect();
    }
    let Some(source) = world.source(path) else {
        return Vec::new();
    };
    let root = LinkedNode::new(source.root());
    for side in [Side::After, Side::Before] {
        let Some(leaf) = root.leaf_at(byte, side) else {
            continue;
        };
        if let Some(token) = token_at(&leaf) {
            return token_definitions(world, &token);
        }
        if let Some((namespace, name)) = element_at(world, &leaf) {
            return element_definition(world, namespace.as_deref(), &name)
                .into_iter()
                .collect();
        }
    }
    Vec::new()
}

/// The schema page of an element, in Markdown: its kind and component, its
/// fields with their types and defaults, what its body holds, its counter
/// and its reference word. `None` where the project has no such element.
pub fn schema_text(world: &World, name: &str) -> Option<String> {
    let name = QualifiedName::new(name)?;
    let schema = folio_core::model::schema(world.db(), world.project(), &name)?;
    let mut out = format!("# `{name}`\n\n");
    let kind = match schema.kind {
        ElementKind::Block => "A block element",
        ElementKind::Inline => "An inline element",
        ElementKind::Float => "A float",
        ElementKind::Note => "A note",
        ElementKind::Slide => "A slide",
    };
    out.push_str(kind);
    match &name.namespace {
        None => out.push_str(", built into Folio.\n"),
        Some(ns) => out.push_str(&format!(" of the component `{ns}`.\n")),
    }
    out.push_str("\n## Fields\n\n");
    if schema.fields.is_empty() {
        out.push_str("None.\n");
    }
    for field in &schema.fields {
        let mut line = format!("- `{}`: {}", field.name, type_text(&field.ty));
        match &field.default {
            Some(default) => {
                line.push_str(&format!(" = `{}`", crate::explain::value_text(default)))
            }
            None => line.push_str(", required"),
        }
        if schema.positional.contains(&field.name) {
            line.push_str(", may be given by position");
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("\n## Body\n\n");
    out.push_str(&match &schema.body {
        Body::None => "None: the element takes no body.".to_owned(),
        Body::Content(kind) => format!("{}.", content_text(*kind)),
        Body::Slots(slots) => {
            let slots: Vec<String> = slots
                .iter()
                .map(|s| format!("`{}` ({})", s.name, content_text(s.content).to_lowercase()))
                .collect();
            format!("Slots: {}.", slots.join(", "))
        }
    });
    out.push('\n');
    if let Some(counter) = &schema.counter {
        out.push_str("\n## Numbering\n\nNumbered by its own counter");
        if let Some(within) = &counter.within {
            out.push_str(&format!(", within each `{}`", within.element));
        }
        out.push_str(".\n");
    }
    if let Some(key) = &schema.ref_key {
        out.push_str(&format!(
            "\nReferences to it use the word of the locale string `{key}`.\n"
        ));
    }
    Some(out)
}

/// A field type as a declaration writes it.
fn type_text(ty: &FieldType) -> String {
    match ty {
        FieldType::Content => "content".into(),
        FieldType::Str => "str".into(),
        FieldType::Int => "int".into(),
        FieldType::Number => "number".into(),
        FieldType::Bool => "bool".into(),
        FieldType::Choice(options) => {
            let options: Vec<String> = options.iter().map(|o| format!("{o:?}")).collect();
            format!("choice({})", options.join(", "))
        }
        FieldType::Ref => "ref".into(),
        FieldType::Array(item) => format!("array of {}", type_text(item)),
        FieldType::Dict(item) => format!("dictionary of {}", type_text(item)),
        FieldType::Length => "length".into(),
        FieldType::Color => "color".into(),
        FieldType::Element => "element".into(),
        FieldType::Function => "function".into(),
        FieldType::Duration => "duration".into(),
        FieldType::Any => "any".into(),
    }
}

/// What content of a kind holds.
fn content_text(kind: ContentKind) -> &'static str {
    match kind {
        ContentKind::Inline => "Inline content",
        ContentKind::Blocks => "Blocks",
    }
}

/// Whether a project path is hidden, as the loader leaves such files out.
fn is_hidden(path: &str) -> bool {
    path.split('/').any(|part| part.starts_with('.'))
}

/// The token a leaf names: `accent` for `$accent` in a stylesheet, or for
/// `accent` (or `tok`) in `tok.accent` in content.
fn token_at(leaf: &LinkedNode<'_>) -> Option<EcoString> {
    if leaf.kind() == SyntaxKind::TokenName {
        return Some(leaf.leaf_text().trim_start_matches('$').into());
    }
    let access = leaf
        .parent()
        .filter(|p| p.kind() == SyntaxKind::FieldAccess)?
        .cast::<ast::FieldAccess<'_>>()?;
    match access.target() {
        ast::Expr::Ident(target) if target.get() == "tok" => Some(access.field().get().clone()),
        _ => None,
    }
}

/// The definitions of a token in the world's stylesheets, by path and
/// position.
fn token_definitions(world: &World, token: &str) -> Vec<Target> {
    let mut found = Vec::new();
    for path in world.source_paths() {
        let path = path.as_str();
        if is_hidden(path) || !path.ends_with(".fsty") {
            continue;
        }
        let Some(source) = world.source(path) else {
            continue;
        };
        for node in LinkedNode::new(source.root()).children() {
            if node.kind() != SyntaxKind::TokenDecl {
                continue;
            }
            let Some(name) = node.children().find(|c| c.kind() == SyntaxKind::TokenName) else {
                continue;
            };
            if name.leaf_text().trim_start_matches('$') == token {
                found.push(Target::Source {
                    path: path.into(),
                    range: name.range(),
                });
            }
        }
    }
    found
}

/// The element a leaf names, as written: its namespace, if qualified, and
/// its name. In content, the callee of a call (`#callout`, either part of
/// `#house.callout`); in a stylesheet, the element name of a compound
/// selector (`callout`, either part of `house.callout` where `house` is a
/// component's namespace).
fn element_at(world: &World, leaf: &LinkedNode<'_>) -> Option<(Option<EcoString>, EcoString)> {
    if leaf.kind() != SyntaxKind::Ident {
        return None;
    }
    let parent = leaf.parent()?;
    match parent.kind() {
        // `#callout(..)`: the callee is the call's first child.
        SyntaxKind::FuncCall if parent.children().next()?.range() == leaf.range() => {
            Some((None, leaf.leaf_text().clone()))
        }
        // `#house.callout(..)`.
        SyntaxKind::FieldAccess => {
            let call = parent
                .parent()
                .filter(|c| c.kind() == SyntaxKind::FuncCall)?;
            if call.children().next()?.range() != parent.range() {
                return None;
            }
            let access = parent.cast::<ast::FieldAccess<'_>>()?;
            let ast::Expr::Ident(namespace) = access.target() else {
                return None;
            };
            Some((Some(namespace.get().clone()), access.field().get().clone()))
        }
        // `callout { .. }`, or `house` in `house.callout { .. }`.
        SyntaxKind::CompoundSelector => {
            if parent.children().next()?.range() != leaf.range() {
                return None;
            }
            let class = leaf
                .next_sibling()
                .filter(|s| s.kind() == SyntaxKind::ClassSelector)
                .and_then(|s| s.children().find(|c| c.kind() == SyntaxKind::Ident));
            let text = leaf.leaf_text().clone();
            match class {
                Some(class) if is_namespace(world, &text) => {
                    Some((Some(text), class.leaf_text().clone()))
                }
                _ => Some((None, text)),
            }
        }
        // `callout` in `house.callout { .. }`.
        SyntaxKind::ClassSelector => {
            let compound = parent.parent()?;
            let first = compound.children().next()?;
            let ns = first.leaf_text().clone();
            (first.kind() == SyntaxKind::Ident
                && first.range().end == parent.range().start
                && is_namespace(world, &ns))
            .then(|| (Some(ns), leaf.leaf_text().clone()))
        }
        _ => None,
    }
}

/// Whether a name is the namespace of a component in use.
fn is_namespace(world: &World, name: &str) -> bool {
    folio_core::db::component_host(world.db(), world.project())
        .as_ref()
        .is_some_and(|host| {
            host.components()
                .any(|c| c.manifest.namespace().as_str() == name)
        })
}

/// Where an element is defined: its `#element` declaration in the project
/// or a package, or its schema page.
fn element_definition(world: &World, namespace: Option<&str>, name: &str) -> Option<Target> {
    let db = world.db();
    let project = world.project();
    let packages = packages(db, project);
    let host = folio_core::db::component_host(db, project).as_ref()?;
    let declared = |ns: &str| declaration(world, packages, ns, name);
    match namespace {
        Some(ns) => {
            let component = host
                .components()
                .find(|c| c.manifest.namespace().as_str() == ns)?;
            component.element(name)?;
            declared(ns).or_else(|| Some(Target::Schema(eco_format!("{ns}.{name}"))))
        }
        None => {
            // The project's own elements, then the built-in ones, then a
            // component's.
            if let Some(found) = declared(folio_core::eval::PROJECT) {
                return Some(found);
            }
            if folio_core::model::schema(db, project, &QualifiedName::new(name)?).is_some() {
                return Some(Target::Schema(name.into()));
            }
            let component = host.components().find(|c| c.element(name).is_some())?;
            let ns = component.manifest.namespace();
            declared(ns.as_str()).or_else(|| Some(Target::Schema(eco_format!("{ns}.{name}"))))
        }
    }
}

/// The name in the `#element` declaration of `name` in the files of a
/// namespace: the project's (`project`) or a package's.
fn declaration(world: &World, packages: &[Package], namespace: &str, name: &str) -> Option<Target> {
    for path in world.source_paths() {
        if is_hidden(path.as_str()) || !path.as_str().ends_with(".fol") {
            continue;
        }
        let in_namespace = match package_of(packages, path) {
            Some(package) => package.namespace().as_str() == namespace,
            None => namespace == folio_core::eval::PROJECT,
        };
        if !in_namespace {
            continue;
        }
        let Some(source) = world.source(path.as_str()) else {
            continue;
        };
        let root = LinkedNode::new(source.root());
        for node in root.children() {
            let Some(decl) = node.cast::<ast::ElementDecl<'_>>() else {
                continue;
            };
            if decl.name().get() != name {
                continue;
            }
            let ident = node.children().find(|c| c.kind() == SyntaxKind::Ident)?;
            return Some(Target::Source {
                path: path.as_str().into(),
                range: ident.range(),
            });
        }
    }
    None
}
