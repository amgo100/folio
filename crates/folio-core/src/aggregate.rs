//! Aggregates (SPEC §3.2, §3.5): the values of components' query functions
//! over their own element instances, such as an exam's total marks.
//!
//! An aggregate reads a view of its component's instances
//! ([`folio_component::InstanceTree`]) that holds only the fields it
//! declares it reads ([`folio_component::AggregateDecl::reads`]). The view
//! is made from what the build shows: the numbering group's common tree
//! when the build's variant is in a group (SPEC §6.1), so every variant of
//! the group gets the same value, and the variant's own tree after Select
//! otherwise.
//!
//! Two queries keep the work incremental. [`aggregate`] makes the view for
//! a build and runs again whenever the tree changes; [`run_aggregate`]
//! calls the component, keyed by the view, so the component runs again
//! only when the instances or the fields it reads change.

use std::collections::HashMap;

use ecow::EcoVec;
use folio_component::{Instance, InstanceTree, Location, Name, Value};

use crate::eval::{self, Element};

use crate::db::{Build, Db, Project, component_host};
use crate::lint::view;
use crate::model::document;
use crate::pipeline::selected_root;
use crate::variants::common::{common_tree, group_build};

/// The value of aggregate `name` of the component with namespace
/// `namespace` in a build, or `None` when the component or aggregate is
/// unknown, the document could not be styled, or the component gives no
/// value.
#[salsa::tracked(returns(ref))]
pub fn aggregate(db: &dyn Db, build: Build<'_>, namespace: Name, name: Name) -> Option<Value> {
    let build = build.base(db);
    let project = build.project(db);
    let host = component_host(db, project).as_ref()?;
    let component = host
        .components()
        .find(|c| c.manifest.namespace() == namespace)?;
    let decl = component.aggregate_decl(name.as_str())?;
    let common = group_build(db, build).and_then(|group| common_tree(db, group).as_ref());
    let root = match common {
        Some(tree) => &tree.root,
        None => selected_root(db, build)?,
    };
    let reads = |field: &str| decl.reads.iter().any(|f| f.as_str() == field);
    let tree = view(component, root, &reads, &mut HashMap::new());
    run_aggregate(db, project, namespace, name, tree).clone()
}

/// Runs a component's aggregate over a view: a query of its own, keyed by
/// the view, so an edit that leaves the component's instances and the
/// fields the aggregate reads as they were reuses its value.
#[salsa::tracked(returns(ref))]
pub fn run_aggregate(
    db: &dyn Db,
    project: Project,
    namespace: Name,
    name: Name,
    view: InstanceTree,
) -> Option<Value> {
    let host = component_host(db, project).as_ref()?;
    let component = host
        .components()
        .find(|c| c.manifest.namespace() == namespace)?;
    component.aggregate(name.as_str(), &view)
}

/// The computed fields among `reads` of an element of a component in use
/// (SPEC §3.2, D-477-1), with the values the component gives them: what
/// templates read with `field(..)` beside the fields the element was
/// written with. Only those asked for are computed.
/// Each is computed from the element's view before Select, holding only
/// the fields its declaration reads. In a variant of a numbering group, the
/// view merges the instance as every variant of the group has it, paired
/// by location: each part any variant has counts once, so the variants of
/// the group get the same value (D-794-1). A value of another type than
/// the declaration's is left unset.
pub fn computed_fields(
    db: &dyn Db,
    build: Build<'_>,
    element: &Element,
    reads: &[Name],
) -> Vec<(Name, eval::Value)> {
    let project = build.project(db);
    let Some(namespace) = &element.name.namespace else {
        return Vec::new();
    };
    let Some(host) = component_host(db, project).as_ref() else {
        return Vec::new();
    };
    let Some(component) = host
        .components()
        .find(|c| c.manifest.namespace() == *namespace)
    else {
        return Vec::new();
    };
    // The instance as each variant of the group has it, in the group's
    // order; the build's own where it is in none.
    let group: Vec<&Element> = group_variants(db, build)
        .map(|variants| {
            variants
                .into_iter()
                .filter_map(|variant| {
                    component_instances(db, project, Some(variant), build.version(db).clone())
                        .get(&element.location)
                })
                .collect()
        })
        .unwrap_or_default();
    let versions: Vec<&Element> = if group.is_empty() {
        vec![element]
    } else {
        group
    };
    component
        .declarations
        .computed_fields
        .iter()
        .filter(|decl| decl.element == element.name.name && reads.contains(&decl.name))
        .filter_map(|decl| {
            let reads = |field: &str| decl.reads.iter().any(|f| f.as_str() == field);
            let mut merged: Option<Instance> = None;
            for version in &versions {
                let view = view(component, version, &reads, &mut HashMap::new());
                let Some(instance) = view.roots.into_iter().next() else {
                    continue;
                };
                merged = Some(match merged {
                    Some(mut into) => {
                        merge_instance(&mut into, instance);
                        into
                    }
                    None => instance,
                });
            }
            let value = run_computed(
                db,
                project,
                namespace.clone(),
                decl.element.clone(),
                decl.name.clone(),
                merged?,
            );
            // A value of another type than the declaration's is left
            // unset, as a field that cannot hold it would be.
            let value = value.as_ref().filter(|v| decl.ty.accepts(v))?;
            Some((decl.name.clone(), script_value(value)?))
        })
        .collect()
}

/// The variants of the numbering group a build's variant is in, in the
/// group's order, or `None` when it is in none.
fn group_variants(db: &dyn Db, build: Build<'_>) -> Option<Vec<Name>> {
    let variant = build.variant(db).as_ref()?;
    let group = build
        .project(db)
        .manifest(db)
        .numbering_group(variant.as_str())?;
    Some(group.variants.iter().map(|v| v.v.clone()).collect())
}

/// The elements of components in a variant's document before Select, by
/// location: where [`computed_fields`] finds an instance as each variant
/// of a group has it.
#[salsa::tracked(returns(ref))]
fn component_instances(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
) -> HashMap<Location, Element> {
    fn walk(element: &Element, out: &mut HashMap<Location, Element>) {
        if element.name.namespace.is_some() {
            out.entry(element.location)
                .or_insert_with(|| element.clone());
        }
        for (_, value) in element.fields.iter() {
            walk_value(value, out);
        }
    }
    fn walk_value(value: &eval::Value, out: &mut HashMap<Location, Element>) {
        match value {
            eval::Value::Content(content) => {
                for node in content.nodes() {
                    match node {
                        eval::Node::Element(child) => walk(child, out),
                        eval::Node::Slot(slot) => {
                            walk_value(&eval::Value::Content(slot.body.clone()), out)
                        }
                        _ => {}
                    }
                }
            }
            eval::Value::Array(items) => items.iter().for_each(|item| walk_value(item, out)),
            eval::Value::Dict(dict) => dict.iter().for_each(|(_, item)| walk_value(item, out)),
            _ => {}
        }
    }
    let mut out = HashMap::new();
    if let Some(doc) = document(db, project, variant, version).as_ref() {
        walk(&doc.root, &mut out);
    }
    out
}

/// Merges another variant's view of an instance into `into`, by location
/// (D-794-1): its parts' instances that `into` lacks are added after the
/// instance that comes before them in it, and those both have are merged
/// in turn. `into`'s own fields stand: the first variant of the group
/// gives them.
fn merge_instance(into: &mut Instance, other: Instance) {
    for part in other.parts {
        match into
            .parts
            .make_mut()
            .iter_mut()
            .find(|p| p.name == part.name)
        {
            Some(mine) => {
                mine.empty &= part.empty;
                merge_children(&mut mine.children, part.children);
            }
            None => into.parts.push(part),
        }
    }
}

/// Merges instances in document order by location ([`merge_instance`]).
fn merge_children(into: &mut EcoVec<Instance>, other: EcoVec<Instance>) {
    // Where the last instance both have stands in `into`.
    let mut cursor = 0;
    for instance in other {
        match into.iter().position(|i| i.location == instance.location) {
            Some(at) => {
                merge_instance(&mut into.make_mut()[at], instance);
                cursor = at + 1;
            }
            None => {
                into.insert(cursor, instance);
                cursor += 1;
            }
        }
    }
}

/// Runs a component's computation of a field for one instance: a query
/// of its own, keyed by the instance's view, so an edit that leaves the
/// instance and the fields it reads as they were reuses the value.
#[salsa::tracked(returns(ref))]
pub fn run_computed(
    db: &dyn Db,
    project: Project,
    namespace: Name,
    element: Name,
    field: Name,
    instance: Instance,
) -> Option<Value> {
    let host = component_host(db, project).as_ref()?;
    let component = host
        .components()
        .find(|c| c.manifest.namespace() == namespace)?;
    component.compute(element.as_str(), field.as_str(), &instance)
}

/// A plain value as scripts and templates hold it; `None` for one they
/// have no form for.
fn script_value(value: &Value) -> Option<eval::Value> {
    Some(match value {
        Value::None => eval::Value::None,
        Value::Auto => eval::Value::Auto,
        Value::Bool(b) => eval::Value::Bool(*b),
        Value::Int(i) => eval::Value::Int(*i),
        Value::Number(n) => eval::Value::Float(*n),
        Value::Str(s) => eval::Value::Str(s.clone()),
        _ => return None,
    })
}
