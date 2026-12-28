//! Variants (SPEC §6): what each shows ([`select`]), the common tree of a
//! numbering group on which its shared counters are counted ([`common`]),
//! and pairing instances across the variants of a group (§6.1).
//!
//! Each variant evaluates its own document, and the common tree pairs the
//! element instances of a group's variants by location: by span and the
//! loop iterations and calls that made them ([`crate::locate::Origin`]).
//! Iteration `i` of a loop is the same in every variant only if the loop
//! iterates over the same items in each, which the origin's fingerprint of
//! those items tells. [`check_pairing`] reports an instance that a shared
//! counter counts, paired with an instance of another variant of its group
//! that was made from other items: its numbering cannot be shared, so the
//! build says so instead of numbering wrongly. [`check_shuffles`] reports a
//! shuffle that reorders a different number of items in the variants of a
//! group, whose versions would then take different orders (§6.4).

pub(crate) mod collect;
pub mod common;
pub(crate) mod condition;
pub mod select;

use std::collections::{HashMap, HashSet};

use ecow::EcoVec;
use folio_component::{ElementKind, Location, Name, QualifiedName, Target};
use folio_syntax::{Span, ast};

use crate::db::{Build, Db, Project, Read};
use crate::diag::Diagnostic;
use crate::eval::{Element, evaluate};
use crate::locate::Origin;
use crate::model::{document, visit_origins};

/// Whether a scoped rule (SPEC §5.4) applies to a build: each of its
/// `@variant` scopes names the build's variant, or tests switches that have
/// those values in it (§6.1), and each `@target` scope names its target.
pub fn rule_applies(db: &dyn Db, build: Build<'_>, rule: ast::ScopedRule<'_>) -> bool {
    let variant = build.variant(db);
    rule.scopes().all(|scope| match scope.kind() {
        "variant" => {
            let values = condition::values(db, build.project(db), variant.clone());
            condition::scope_applies(values, variant.as_ref(), scope)
        }
        "target" => scope
            .names()
            .any(|n| Target::from_name(n.get()) == Some(build.target(db))),
        _ => false,
    })
}

/// Whether a shared counter counts an element: the counter named after
/// it, or `equation` for display maths (SPEC §4.5). A counter named
/// without a namespace counts the elements of that name in any, as an
/// unqualified name may name a component's element (`question` for
/// `exam.question`).
fn counts(counter: &QualifiedName, element: &Element) -> bool {
    let name = &element.name;
    if counter.namespace.is_some() && counter.namespace != name.namespace {
        return false;
    }
    counter.name == name.name
        || (counter.namespace.is_none()
            && name.namespace.is_none()
            && counter.name.as_str() == "equation"
            && name.name.as_str() == "math"
            && element.kind == ElementKind::Block)
}

/// The instances of a variant's document that the shared counters count,
/// by location: their span, their name and the fingerprint of the items
/// that made them.
fn counted(
    db: &dyn Db,
    project: Project,
    variant: &Name,
    version: Option<&Name>,
    shared: &[QualifiedName],
) -> HashMap<Location, (Span, QualifiedName, u64)> {
    let mut out = HashMap::new();
    if let Some(doc) = document(db, project, Some(variant.clone()), version.cloned()) {
        visit_origins(&doc.root, &mut |element, origin| {
            if shared.iter().any(|c| counts(c, element)) {
                out.insert(
                    element.location,
                    (element.span, element.name.clone(), origin.items()),
                );
            }
        });
    }
    out
}

/// The problems of pairing a variant's instances with those of the other
/// variants of its numbering group (SPEC §6.1): each instance that a
/// shared counter counts and that pairs with an instance of another
/// variant made from other items is a `variant-loop-differs` error.
///
/// It reads the other variants' documents, so a build reports these
/// diagnostics beside its own rather than through its queries: what those
/// documents report belongs to their own builds.
#[salsa::tracked(returns(ref))]
pub fn check_pairing(db: &dyn Db, project: Project, variant: Option<Name>) -> EcoVec<Diagnostic> {
    check_version_pairing(db, project, variant, None).clone()
}

/// [`check_pairing`] for one shuffled version: each version's
/// variants pair with each other, as each version and its mark scheme form
/// their own numbering group (SPEC §6.4).
#[salsa::tracked(returns(ref))]
pub fn check_version_pairing(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
) -> EcoVec<Diagnostic> {
    let mut out = EcoVec::new();
    let Some(variant) = variant else {
        return out;
    };
    let manifest = project.manifest(db);
    let Some(group) = manifest.numbering_group(variant.as_str()) else {
        return out;
    };
    let shared: Vec<QualifiedName> = group.shared_counters.iter().map(|c| c.v.clone()).collect();
    if shared.is_empty() {
        return out;
    }
    // Every variant's instances, in the order the group names the
    // variants, so that each variant's build reports the same error.
    let all: Vec<(&Name, _)> = group
        .variants
        .iter()
        .map(|v| (&v.v, counted(db, project, &v.v, version.as_ref(), &shared)))
        .collect();
    let Some((_, own)) = all.iter().find(|(v, _)| **v == variant) else {
        return out;
    };
    let mut differ: Vec<(Span, &QualifiedName, Vec<&Name>)> = Vec::new();
    for (location, (span, name, items)) in own {
        let having: Vec<(&Name, u64)> = all
            .iter()
            .filter_map(|(v, counted)| counted.get(location).map(|(.., i)| (*v, *i)))
            .collect();
        if having.iter().any(|(_, i)| i != items) {
            differ.push((*span, name, having.into_iter().map(|(v, _)| v).collect()));
        }
    }
    // In the order of their spans, so that the diagnostics come in a fixed
    // order.
    differ.sort_by_key(|(span, ..)| span.into_raw().get());
    let mut reported = HashSet::new();
    for (span, name, variants) in differ {
        if !reported.insert(span) {
            continue;
        }
        let names: Vec<String> = variants.iter().map(|v| format!("`{v}`")).collect();
        let listed = listed(&names);
        out.push(
            Diagnostic::error(
                span,
                format!(
                    "this `{name}` is made by the same loop iteration in {listed} from \
                     different items, so numbering group `{}` cannot share its number",
                    group.name.v
                ),
            )
            .with_code("variant-loop-differs")
            .with_hint(
                "loop over the same items in every variant and leave items out inside the \
                 loop with `if`, or hide them with `display` or `#in-variant`",
            ),
        );
    }
    out
}

/// An item a shuffle reorders ([`ShuffleRecord`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ShuffleItem {
    /// What tells the item apart from the others of its shuffle in every
    /// variant: the location of its first element, for a block item or an
    /// array's item of content, or else the fingerprint of the array's item
    /// that a loop over it would record.
    pub key: u64,
    /// The span of the item's first element, if it holds one.
    pub span: Option<Span>,
}

/// One call of `shuffle` with a seed, as evaluation recorded it: where it
/// is, the origin key of the loop iterations and calls it was made in, and
/// the items it reordered, in their source order.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ShuffleRecord {
    /// The call.
    pub span: Span,
    /// The key of the origin it was evaluated at, with whether it is open.
    pub origin: u64,
    /// The items, in source order.
    pub items: Vec<ShuffleItem>,
}

/// The shuffles an evaluation made: a salsa accumulator, stored with the
/// memo of the file or call that made each, and collected for a variant
/// from [`evaluate`] by [`check_shuffles`], outside queries.
#[salsa::accumulator]
#[derive(Debug)]
pub struct Shuffled(pub ShuffleRecord);

/// The key of an origin, with whether it is open, as one number: equal for
/// the same loop iterations and calls in every variant.
pub(crate) fn origin_key(origin: Origin) -> u64 {
    origin.key() | (u64::from(origin.is_open()) << 63)
}

/// The key of a shuffled block item from its first element: its span and
/// the key of its origin, not the items its loops iterated over.
pub(crate) fn shuffled_element_key(element: &Element) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    element.span.hash(&mut hasher);
    origin_key(element.origin).hash(&mut hasher);
    hasher.finish()
}

/// A variant's shuffles: the item lists of each call, by the call's span
/// and the key of its origin.
type ShufflesOf<'db> = HashMap<(u64, u64), Vec<&'db [ShuffleItem]>>;

/// The shuffles of each variant of `variant`'s numbering group, in the
/// group's order, by call and origin, each with the item lists its calls
/// reordered, sorted and without repeats (an evaluation that is retried
/// for a variant records its shuffles again).
fn shuffles<'db>(
    db: &'db dyn Db,
    project: Project,
    variants: &[Name],
    version: Option<&Name>,
) -> Vec<ShufflesOf<'db>> {
    variants
        .iter()
        .map(|v| {
            let mut out = ShufflesOf::new();
            for Shuffled(record) in
                evaluate::accumulated::<Shuffled>(db, project, Some(v.clone()), version.cloned())
            {
                out.entry((record.span.into_raw().get(), record.origin))
                    .or_default()
                    .push(&record.items);
            }
            for lists in out.values_mut() {
                // By length, then by the spans of their items, so that the
                // diagnostics come in an order no hash decides; a stable
                // sort keeps the order of evaluation among the rest.
                let spans = |l: &[ShuffleItem]| -> Vec<Option<u64>> {
                    l.iter()
                        .map(|i| i.span.map(|s| s.into_raw().get()))
                        .collect()
                };
                lists.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| spans(a).cmp(&spans(b))));
                lists.dedup();
            }
            out
        })
        .collect()
}

/// The shuffles that reorder a different number of items in the variants
/// of `variant`'s numbering group (SPEC §6.4), in `version`: the order a
/// seed gives depends on the number of items alone, so each such shuffle
/// puts the group's variants of one version in different orders. Each is a
/// `variant-shuffle-differs` warning at the shuffle, naming the variants
/// and the items only some of them shuffle, as content written with
/// `#if variant == ..` inside a shuffle makes them.
///
/// It reads the accumulated shuffles of every variant's evaluation, so it
/// runs outside queries, beside the build, as the pairing check does.
pub fn check_shuffles(
    db: &dyn Db,
    project: Project,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> EcoVec<Diagnostic> {
    let mut out = EcoVec::new();
    let Some(variant) = variant else {
        return out;
    };
    let manifest = project.manifest(db);
    let Some(group) = manifest.numbering_group(variant.as_str()) else {
        return out;
    };
    let variants: Vec<Name> = group.variants.iter().map(|v| v.v.clone()).collect();
    if variants.len() < 2 || !variants.contains(variant) {
        return out;
    }
    // A variant that shuffles nothing has nothing to compare, and need not
    // evaluate the others.
    if !shuffles_any(db, project, variant, version) {
        return out;
    }
    let all = shuffles(db, project, &variants, version);
    let own = &all[variants.iter().position(|v| v == variant).unwrap_or(0)];
    let mut keys: Vec<&(u64, u64)> = own.keys().collect();
    keys.sort();
    let mut reported = HashSet::new();
    for key in keys {
        // The variants that make this shuffle, with its item lists.
        let having: Vec<(&Name, &Vec<&[ShuffleItem]>)> = variants
            .iter()
            .zip(&all)
            .filter_map(|(v, shuffles)| shuffles.get(key).map(|lists| (v, lists)))
            .collect();
        // The numbers of items each variant's calls shuffle. Calls of a
        // closure are memoised apart from their sites, so a variant may
        // record one list where another records two of the same length:
        // only the numbers themselves are compared.
        let lengths = |lists: &Vec<&[ShuffleItem]>| {
            let mut lengths: Vec<usize> = lists.iter().map(|l| l.len()).collect();
            lengths.dedup();
            lengths
        };
        let first = lengths(having[0].1);
        if having.iter().all(|(_, lists)| lengths(lists) == first) {
            continue;
        }
        let Some(span) = std::num::NonZeroU64::new(key.0).map(Span::from_raw) else {
            continue;
        };
        if !reported.insert(key.0) {
            continue;
        }
        let names: Vec<String> = having.iter().map(|(v, _)| format!("`{v}`")).collect();
        let counts: Vec<String> = having
            .iter()
            .map(|(v, lists)| {
                let lengths = lengths(lists);
                let numbers: Vec<String> = lengths.iter().map(usize::to_string).collect();
                let plural = lengths.last().is_some_and(|&n| n != 1);
                format!(
                    "{} item{} in `{v}`",
                    numbers.join(" or "),
                    if plural { "s" } else { "" }
                )
            })
            .collect();
        let mut diagnostic = Diagnostic::warning(
            span,
            format!(
                "this shuffle reorders {}, so the variants {} of numbering group `{}` \
                 take different orders",
                listed(&counts),
                listed(&names),
                group.name.v
            ),
        )
        .with_code("variant-shuffle-differs");
        // The items only some variants shuffle, in any of their lists, in
        // the order of the group's variants and their lists.
        let shuffles_item = |lists: &Vec<&[ShuffleItem]>, key: u64| {
            lists.iter().any(|l| l.iter().any(|other| other.key == key))
        };
        let mut named = HashSet::new();
        for (v, lists) in &having {
            for (i, item) in lists.iter().flat_map(|l| l.iter().enumerate()) {
                if !named.insert(item.key) {
                    continue;
                }
                let with: Vec<String> = having
                    .iter()
                    .filter(|(_, l)| shuffles_item(l, item.key))
                    .map(|(w, _)| format!("`{w}`"))
                    .collect();
                if with.len() == having.len() {
                    continue;
                }
                let only = if with.len() == 1 {
                    format!("{} only", with[0])
                } else {
                    listed(&with)
                };
                diagnostic = match item.span {
                    Some(item_span) => diagnostic
                        .with_related(item_span, format!("this item is shuffled in {only}")),
                    None => diagnostic.with_related(
                        span,
                        format!("item {} of the list in `{v}` is shuffled in {only}", i + 1),
                    ),
                };
            }
        }
        out.push(diagnostic.with_hint(
            "the order a seed gives depends on how many items are shuffled: shuffle the same \
             items in every variant, and write content for some variants with `#in-variant`, \
             which moves with the item before it",
        ));
    }
    out
}

/// The files that evaluating the other variants of `variant`'s numbering
/// group read for [`check_shuffles`], so that a watcher checks the build
/// again when one of them changes.
pub fn shuffle_reads<'db>(
    db: &'db dyn Db,
    project: Project,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Vec<&'db Read> {
    let Some(variant) = variant else {
        return Vec::new();
    };
    let manifest = project.manifest(db);
    let Some(group) = manifest.numbering_group(variant.as_str()) else {
        return Vec::new();
    };
    if !shuffles_any(db, project, variant, version) {
        return Vec::new();
    }
    group
        .variants
        .iter()
        .filter(|v| v.v != *variant)
        .flat_map(|v| {
            evaluate::accumulated::<Read>(db, project, Some(v.v.clone()), version.cloned())
        })
        .collect()
}

/// Whether `variant`'s evaluation in `version` made any shuffle with a
/// seed.
fn shuffles_any(db: &dyn Db, project: Project, variant: &Name, version: Option<&Name>) -> bool {
    !evaluate::accumulated::<Shuffled>(db, project, Some(variant.clone()), version.cloned())
        .is_empty()
}

/// `a`, `a and b`, `a, b and c`.
fn listed(names: &[String]) -> String {
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}
