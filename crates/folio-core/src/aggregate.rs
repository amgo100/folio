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

use std::collections::{HashMap, HashSet};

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
    component
        .declarations
        .computed_fields
        .iter()
        .filter(|decl| decl.element == element.name.name && reads.contains(&decl.name))
        .filter_map(|decl| {
            let reads = |field: &str| decl.reads.iter().any(|f| f.as_str() == field);
            let own = view(component, element, &reads, &mut HashMap::new())
                .roots
                .into_iter()
                .next()?;
            // The instance as each variant of the group has it, in the
            // group's order, the build's own in its variant's place.
            let mut per_variant = Vec::new();
            match group_variants(db, build) {
                Some(variants) if element.location != Location::DETACHED => {
                    for variant in variants {
                        if Some(&variant) == build.variant(db).as_ref() {
                            per_variant.push(own.clone());
                        } else if let Some(other) = group_views(
                            db,
                            project,
                            Some(variant),
                            build.version(db).clone(),
                            namespace.clone(),
                            decl.element.clone(),
                            decl.name.clone(),
                        )
                        .get(&element.location)
                        .filter(|other| other.name == element.name)
                        {
                            per_variant.push(other.clone());
                        }
                    }
                }
                _ => per_variant.push(own),
            }
            let mut per_variant = per_variant.into_iter();
            let mut merged = per_variant.next()?;
            for other in per_variant {
                merge_instance(&mut merged, other);
            }
            let merged = Some(merged);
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

/// The views of the instances of a component's element in a variant's
/// document before Select, by location, holding the fields that computed
/// field `field` reads: where [`computed_fields`] finds an instance as
/// each variant of a group has it. Instances without a location are left
/// out.
#[salsa::tracked(returns(ref))]
fn group_views(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
    namespace: Name,
    element: Name,
    field: Name,
) -> HashMap<Location, Instance> {
    let mut out = HashMap::new();
    let Some(host) = component_host(db, project).as_ref() else {
        return out;
    };
    let Some(component) = host
        .components()
        .find(|c| c.manifest.namespace() == namespace)
    else {
        return out;
    };
    let Some(decl) = component
        .declarations
        .computed_fields
        .iter()
        .find(|d| d.element == element && d.name == field)
    else {
        return out;
    };
    let Some(doc) = document(db, project, variant, version).as_ref() else {
        return out;
    };
    let reads = |f: &str| decl.reads.iter().any(|r| r.as_str() == f);
    let tree = view(component, &doc.root, &reads, &mut HashMap::new());
    for instance in tree.iter() {
        if instance.name.name == element && instance.location != Location::DETACHED {
            out.entry(instance.location)
                .or_insert_with(|| instance.clone());
        }
    }
    out
}

/// Merges another variant's view of an instance into `into`, by location
/// (D-794-1): its parts' instances that `into` lacks are added after the
/// instance that comes before them in it, and those both have are merged
/// in turn. An instance that `into` holds elsewhere, which a variant
/// placed under another parent, is not added again. `into`'s own fields
/// stand: the first variant of the group gives them.
fn merge_instance(into: &mut Instance, other: Instance) {
    let mut seen = HashSet::new();
    locations(into, &mut seen);
    merge_parts(into, other, &mut seen);
}

/// The locations of an instance and those in its parts.
fn locations(instance: &Instance, out: &mut HashSet<Location>) {
    out.insert(instance.location);
    for part in &instance.parts {
        for child in &part.children {
            locations(child, out);
        }
    }
}

/// [`merge_instance`] with the locations `into`'s whole tree holds.
fn merge_parts(into: &mut Instance, other: Instance, seen: &mut HashSet<Location>) {
    for part in other.parts {
        match into
            .parts
            .make_mut()
            .iter_mut()
            .find(|p| p.name == part.name)
        {
            Some(mine) => {
                mine.empty &= part.empty;
                // Where the last instance both have stands in `mine`.
                let mut cursor = 0;
                for instance in part.children {
                    match mine
                        .children
                        .iter()
                        .position(|i| i.location == instance.location)
                    {
                        Some(at) => {
                            merge_parts(&mut mine.children.make_mut()[at], instance, seen);
                            cursor = at + 1;
                        }
                        None if seen.contains(&instance.location) => {}
                        None => {
                            locations(&instance, seen);
                            mine.children.insert(cursor, instance);
                            cursor += 1;
                        }
                    }
                }
            }
            None => {
                for child in &part.children {
                    locations(child, seen);
                }
                into.parts.push(part);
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
