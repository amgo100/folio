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
//! Unqualified element names are resolved by name, as the global scope
//! resolves them: the project's own elements, then the built-in ones, then
//! a component's through the lockfile's bindings (SPEC §3.6); a script's
//! own binding of the same name is not looked at. Declarations and token
//! definitions count only in files the project's builds read, and a
//! package's stylesheet's tokens, which are its own, not at all. Hidden
//! files, which the loader leaves out, are not read.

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
    // A query that panics answers nothing, as the long-lived world of an
    // editor keeps running.
    crate::stage(world, || definition_at(world, path, byte)).unwrap_or_default()
}

/// [`definition`], unguarded.
fn definition_at(world: &World, path: &str, byte: usize) -> Vec<Target> {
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
            return token_definitions(world, &token, path);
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
    let schema = folio_core::model::editing_schema(world.db(), world.project(), &name)?;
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
pub(crate) fn type_text(ty: &FieldType) -> String {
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
        FieldType::Start => "start condition".into(),
        FieldType::Published => "published value".into(),
        FieldType::Any => "any".into(),
        FieldType::Files => "files".into(),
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
pub(crate) fn token_at(leaf: &LinkedNode<'_>) -> Option<EcoString> {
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

/// The definitions of a token used in the source at `from`, at the top
/// level of stylesheets and in their `@variant` and `@target` blocks, by
/// path and position: in the project's stylesheets that its builds read,
/// or, for a use in a package's file, in that package's stylesheets alone,
/// since a package's tokens are its own (D-385-1).
pub(crate) fn token_definitions(world: &World, token: &str, from: &str) -> Vec<Target> {
    fn visit(node: &LinkedNode<'_>, token: &str, path: &str, found: &mut Vec<Target>) {
        if node.kind() == SyntaxKind::TokenDecl {
            if let Some(name) = node.children().find(|c| c.kind() == SyntaxKind::TokenName)
                && name.leaf_text().trim_start_matches('$') == token
            {
                found.push(Target::Source {
                    path: path.into(),
                    range: name.range(),
                });
            }
            return;
        }
        for child in node.children() {
            visit(&child, token, path, found);
        }
    }
    let packages = packages(world.db(), world.project());
    let home = folio_core::project::ProjectPath::new(from)
        .and_then(|from| package_of(packages, &from))
        .map(|p| p.root.clone());
    let read = files_read(world);
    let mut found = Vec::new();
    for path in world.source_paths() {
        let package = package_of(packages, path).map(|p| &p.root);
        let mine = match &home {
            Some(root) => package == Some(root),
            None => package.is_none() && read.contains(path.as_str()),
        };
        if !path.as_str().ends_with(".fsty") || !mine {
            continue;
        }
        if let Some(source) = world.source(path.as_str()) {
            visit(
                &LinkedNode::new(source.root()),
                token,
                path.as_str(),
                &mut found,
            );
        }
    }
    found
}

/// The sources the project's builds read, in every version, less hidden
/// ones; every source but hidden ones while no build can say what it
/// reads, such as when a query fails.
pub(crate) fn files_read(world: &World) -> std::collections::BTreeSet<EcoString> {
    let mut read = std::collections::BTreeSet::new();
    let mut known = false;
    for build in world.versioned_builds() {
        if let Ok((files, _)) = crate::sources_read(world, &build) {
            known = true;
            read.extend(
                files
                    .iter()
                    .map(|f| EcoString::from(f.path.as_str()))
                    .filter(|p| !is_hidden(p)),
            );
        }
    }
    if !known {
        read.extend(
            world
                .source_paths()
                .map(|p| EcoString::from(p.as_str()))
                .filter(|p| !is_hidden(p)),
        );
    }
    read
}

/// Where a source of the world is on disk, relative to the project
/// directory: its project path, except for a file of a package outside the
/// project, whose files the world holds under the package's name
/// (`@school/house/lib.fol`) and the disk under the directory
/// `[components]` names (`../house/lib.fol`).
pub fn disk_path(world: &World, path: &str) -> EcoString {
    let packages = packages(world.db(), world.project());
    let Some(project_path) = folio_core::project::ProjectPath::new(path) else {
        return path.into();
    };
    let Some(package) = package_of(packages, &project_path) else {
        return path.into();
    };
    let declared = world
        .manifest()
        .components
        .declared
        .iter()
        .find_map(|decl| match &decl.source {
            folio_core::project::ComponentSource::Path(dir)
                if decl.name.v == *package.registered.name() =>
            {
                Some(dir.v.as_str().to_owned())
            }
            _ => None,
        });
    match declared {
        Some(dir) => {
            let rest = &path[package.root.as_str().len()..];
            eco_format!("{}{rest}", dir.trim_end_matches('/'))
        }
        None => path.into(),
    }
}

/// The element a leaf names, as written: its namespace, if qualified, and
/// its name. In content, the callee of a call (`#callout`, either part of
/// `#house.callout`); in a stylesheet, the element name of a compound
/// selector (`callout`, either part of `house.callout` where `house` is a
/// component's namespace).
pub(crate) fn element_at(
    world: &World,
    leaf: &LinkedNode<'_>,
) -> Option<(Option<EcoString>, EcoString)> {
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
    let read = files_read(world);
    let declared = |ns: &str| declaration(world, packages, &read, ns, name);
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
            // component's, as the lockfile binds the name; an ambiguous
            // name goes nowhere.
            if let Some(found) = declared(folio_core::eval::PROJECT) {
                return Some(found);
            }
            let unqualified = QualifiedName::new(name)?;
            if folio_core::model::schema(db, project, &unqualified).is_some() {
                return Some(Target::Schema(name.into()));
            }
            let resolved = host.element(&unqualified).ok()?;
            let ns = resolved.component.manifest.namespace();
            declared(ns.as_str()).or_else(|| Some(Target::Schema(eco_format!("{ns}.{name}"))))
        }
    }
}

/// The name in the `#element` declaration of `name` in the files of a
/// namespace: the project's (`project`), in the files the builds read, or a
/// package's; a declaration with syntax errors declares nothing.
fn declaration(
    world: &World,
    packages: &[Package],
    read: &std::collections::BTreeSet<EcoString>,
    namespace: &str,
    name: &str,
) -> Option<Target> {
    for path in world.source_paths() {
        if !path.as_str().ends_with(".fol") || is_hidden(path.as_str()) {
            continue;
        }
        // A package's files are read by the package, which the builds'
        // own reads do not list.
        let in_namespace = match package_of(packages, path) {
            Some(package) => package.namespace().as_str() == namespace,
            None => namespace == folio_core::eval::PROJECT && read.contains(path.as_str()),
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
            if decl.name().get() != name || node.get().diagnosis().errors {
                continue;
            }
            let Some(ident) = node.children().find(|c| c.kind() == SyntaxKind::Ident) else {
                continue;
            };
            return Some(Target::Source {
                path: path.as_str().into(),
                range: ident.range(),
            });
        }
    }
    None
}

/// The element a name written as `ns.name` or `name` resolves to,
/// qualified as evaluation qualifies it: a project's or component's
/// element in its namespace, a built-in one unqualified. `None` where the
/// name is no element, or an ambiguous one.
pub(crate) fn resolve_element(
    world: &World,
    namespace: Option<&str>,
    name: &str,
) -> Option<QualifiedName> {
    let db = world.db();
    let project = world.project();
    let host = folio_core::db::component_host(db, project).as_ref()?;
    let qualified = |ns: &str| {
        Some(QualifiedName::qualified(
            folio_component::Name::new(ns)?,
            folio_component::Name::new(name)?,
        ))
    };
    match namespace {
        Some(ns) => {
            host.components()
                .find(|c| c.manifest.namespace().as_str() == ns)?
                .element(name)?;
            qualified(ns)
        }
        None => {
            let own = host.components().find(|c| {
                c.name().as_str() == folio_core::eval::PROJECT && c.element(name).is_some()
            });
            if own.is_some() {
                return qualified(folio_core::eval::PROJECT);
            }
            let unqualified = QualifiedName::new(name)?;
            if folio_core::model::schema(db, project, &unqualified).is_some() {
                return Some(unqualified);
            }
            let resolved = host.element(&unqualified).ok()?;
            qualified(resolved.component.manifest.namespace().as_str())
        }
    }
}
