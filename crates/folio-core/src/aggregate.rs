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

use ecow::eco_format;
use folio_component::{Instance, InstanceTree, Location, Name, Part, Value};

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
    let tree = view(component, &[], root, &reads, &mut HashMap::new());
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
    // A package's aggregates are functions of the package, which the
    // evaluator runs (#1562).
    if crate::package::is_package(db, project, component) {
        return crate::package::aggregate(db, project, &namespace, &name, &view);
    }
    component.aggregate(name.as_str(), &view)
}

/// The names of the fields a component computes for an element.
pub(crate) fn computed_names<'db>(
    db: &'db dyn Db,
    project: Project,
    element: &folio_component::QualifiedName,
) -> Vec<&'db str> {
    let Some(host) = component_host(db, project).as_ref() else {
        return Vec::new();
    };
    host.components()
        .filter(|c| Some(c.manifest.namespace()) == element.namespace)
        .flat_map(|c| &c.declarations.computed_fields)
        .filter(|decl| decl.element == element.name)
        .map(|decl| decl.name.as_str())
        .collect()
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
            let own = view(component, &[], element, &reads, &mut HashMap::new())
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
                        } else {
                            // A variant whose document fails leaves the
                            // field unset rather than a total without it.
                            let views = group_views(
                                db,
                                project,
                                Some(variant.clone()),
                                build.version(db).clone(),
                                namespace.clone(),
                                decl.element.clone(),
                                decl.name.clone(),
                            )
                            .as_ref();
                            let Some(views) = views else {
                                crate::diag::report(
                                    db,
                                    crate::diag::Diagnostic::warning(
                                        element.span,
                                        eco_format!(
                                            "`{}` is not computed: it counts the variant `{variant}` \
                                             too, whose document could not be built",
                                            decl.name
                                        ),
                                    ),
                                );
                                return None;
                            };
                            if let Some(other) = views
                                .get(&element.location)
                                .filter(|other| other.name == element.name)
                            {
                                per_variant.push(other.clone());
                            }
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
            let value = run_computed(
                db,
                project,
                namespace.clone(),
                decl.element.clone(),
                decl.name.clone(),
                merged,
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
/// out, as they are when another variant's instance is merged
/// ([`merge_at`]). `None` when the variant's document could not be built.
#[salsa::tracked(returns(ref))]
fn group_views(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
    namespace: Name,
    element: Name,
    field: Name,
) -> Option<HashMap<Location, Instance>> {
    let mut out = HashMap::new();
    let Some(host) = component_host(db, project).as_ref() else {
        return Some(out);
    };
    let Some(component) = host
        .components()
        .find(|c| c.manifest.namespace() == namespace)
    else {
        return Some(out);
    };
    let Some(decl) = component
        .declarations
        .computed_fields
        .iter()
        .find(|d| d.element == element && d.name == field)
    else {
        return Some(out);
    };
    let doc = document(db, project, variant, version).as_ref()?;
    let reads = |f: &str| decl.reads.iter().any(|r| r.as_str() == f);
    let tree = view(component, &[], &doc.root, &reads, &mut HashMap::new());
    for instance in tree.iter() {
        if instance.name.name == element && instance.location != Location::DETACHED {
            out.entry(instance.location)
                .or_insert_with(|| instance.clone());
        }
    }
    Some(out)
}

/// Merges another variant's view of an instance into `into`, by location
/// (D-794-1). An instance of `other` that `into` holds anywhere, also under
/// another parent a variant placed it in, is merged where `into` holds it;
/// one `into` lacks is added after the instance that comes before it in
/// the same part, without the instances under it that `into` holds
/// already. So every location counts once. `into`'s own fields stand: the
/// first variant of the group gives them.
fn merge_instance(into: &mut Instance, other: Instance) {
    let at = into.location;
    merge_at(into, at, other);
}

/// Merges `other` into the instance at `at` in `root`'s tree.
fn merge_at(root: &mut Instance, at: Location, other: Instance) {
    for part in other.parts {
        // The part, made empty where `into` lacks it.
        let Some(target) = find_mut(root, at) else {
            return;
        };
        if !target.parts.iter().any(|p| p.name == part.name) {
            target
                .parts
                .push(Part::new(part.name.clone(), []).with_empty(true));
        }
        let mut cursor = 0;
        let empty = part.empty;
        for child in part.children {
            // An instance without a location pairs with none.
            if child.location == Location::DETACHED {
                continue;
            }
            if holds(root, child.location) {
                let target = find_mut(root, at).expect("found above");
                let mine = target
                    .parts
                    .make_mut()
                    .iter_mut()
                    .find(|p| p.name == part.name);
                if let Some(i) =
                    mine.and_then(|p| p.children.iter().position(|c| c.location == child.location))
                {
                    cursor = i + 1;
                }
                let location = child.location;
                merge_at(root, location, child);
            } else {
                let child = strip(root, child);
                let target = find_mut(root, at).expect("found above");
                let mine = target
                    .parts
                    .make_mut()
                    .iter_mut()
                    .find(|p| p.name == part.name)
                    .expect("added above");
                mine.children.insert(cursor.min(mine.children.len()), child);
                cursor += 1;
            }
        }
        let target = find_mut(root, at).expect("found above");
        if let Some(mine) = target
            .parts
            .make_mut()
            .iter_mut()
            .find(|p| p.name == part.name)
        {
            mine.empty &= empty;
        }
    }
}

/// `instance` without the instances under it that `root` holds, which are
/// merged where `root` holds them instead.
fn strip(root: &mut Instance, mut instance: Instance) -> Instance {
    for part in instance.parts.make_mut() {
        let children = std::mem::take(&mut part.children);
        for child in children {
            if child.location == Location::DETACHED {
                continue;
            }
            if holds(root, child.location) {
                let location = child.location;
                merge_at(root, location, child);
            } else {
                let child = strip(root, child);
                part.children.push(child);
            }
        }
    }
    instance
}

/// Whether `root`'s tree holds an instance at `location`.
fn holds(root: &Instance, location: Location) -> bool {
    root.location == location
        || root
            .parts
            .iter()
            .any(|p| p.children.iter().any(|c| holds(c, location)))
}

/// The instance at `location` in `root`'s tree.
/// Only the instances on the path to it are copied out of shared storage.
fn find_mut(root: &mut Instance, location: Location) -> Option<&mut Instance> {
    if root.location == location {
        return Some(root);
    }
    let (part, child) = root.parts.iter().enumerate().find_map(|(i, p)| {
        p.children
            .iter()
            .position(|c| holds(c, location))
            .map(|j| (i, j))
    })?;
    find_mut(
        &mut root.parts.make_mut()[part].children.make_mut()[child],
        location,
    )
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
    // A package's computed fields are functions of the package, which the
    // evaluator runs (#1562).
    if crate::package::is_package(db, project, component) {
        return crate::package::compute(db, project, &namespace, &element, &field, &instance);
    }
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
