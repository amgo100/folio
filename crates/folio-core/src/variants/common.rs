//! The common tree of a numbering group (SPEC §6.1): the union of what
//! the group's variants show, on which their shared counters are counted.
//!
//! Each variant of a group is selected on its own ([`super::select`]), and
//! the common tree merges the selected trees by location: an instance that
//! several variants show is one node, holding the union of what each shows
//! inside it, and an instance that only some show stands where they show
//! it, after the instance they show before it. Instances that different
//! variants show alone at one place go in document order: their order in
//! a variant's document before Select, which holds what its stylesheets
//! hide too (#448). The common tree is counted
//! once per group and target, like a variant's own tree but without
//! reporting anything ([`crate::resolve::count_common`]), and each variant
//! of the group takes the values of its shared counters from it, so that
//! exam and mark scheme give a question the same number whatever each
//! hides.
//!
//! SPEC §6.1 styles the common tree without target overlays, so that
//! format-specific rules cannot change shared numbering. A build to which
//! no target overlay applies ([`has_target_overlays`]) is styled the same
//! either way, so each variant's tree is the one its own build selects
//! where none applies to it, else its PDF build where none applies there,
//! and only else a build styled without them
//! ([`Build::without_target_overlays`]); [`common_build`] picks it. The
//! common tree reuses the Style and Select results of the builds it picks.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, Location, Name};
use folio_syntax::Span;

use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, Value};
use crate::locate::StyledChildren;
use crate::model::document;
use crate::pipeline::{counted_root, select};
use crate::resolve::{Chapter, Target, count_common};
use crate::style::cascade;
use crate::style::{NodeName, PropId, Properties, StyledNode};
use crate::variants::condition;

/// What the common tree of a numbering group counts: each counted target
/// (an element, or a line of an equation), the counter that counts it, its
/// values and what it is counted within, in document order.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct CommonNumbers {
    /// Each counted target, with its number.
    pub numbers: EcoVec<(Target, CommonNumber)>,
}

/// The number the common tree gives a counted target.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct CommonNumber {
    /// The counter.
    pub counter: EcoString,
    /// Its values.
    pub values: EcoVec<u64>,
    /// The element it is counted within by `counters-within`, which a
    /// variant may hide.
    pub chapter: Option<Chapter>,
}

/// The build that stands for a numbering group and a target: the build of
/// its first variant, so that every variant of the group asks for one
/// common tree. `None` when the build's variant is in no group.
pub fn group_build<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<Build<'db>> {
    let build = build.base(db);
    let project = build.project(db);
    let variant = build.variant(db).as_ref()?;
    let group = project.manifest(db).numbering_group(variant.as_str())?;
    let first = group.variants.first()?.v.clone();
    Some(Build::versioned(
        db,
        project,
        build.target(db),
        Some(first),
        build.version(db).clone(),
    ))
}

/// The common tree of a numbering group: the `doc` element and its styled
/// node, merged from what each variant shows, and the instances whose
/// versions restart counters differently.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct CommonTree {
    /// The `doc` element.
    pub root: Element,
    /// Its styled node.
    pub styled: StyledNode,
    /// The instances whose versions differ in `counter-reset` or
    /// `counters-within`, each with the property.
    differ: Vec<(Span, &'static str)>,
}

/// The common tree of the numbering group that `build` stands for
/// ([`group_build`]), or `None` when a variant of the group cannot be
/// styled.
#[salsa::tracked(returns(ref))]
pub fn common_tree(db: &dyn Db, build: Build<'_>) -> Option<CommonTree> {
    let project = build.project(db);
    let variant = build.variant(db).as_ref()?;
    let group = project.manifest(db).numbering_group(variant.as_str())?;
    let mut trees = Vec::new();
    let mut props = None;
    for name in &group.variants {
        let own = Build::versioned(
            db,
            project,
            build.target(db),
            Some(name.v.clone()),
            build.version(db).clone(),
        );
        let each = common_build(db, own);
        let root = counted_root(db, each)?;
        let selected = select(db, each).as_ref()?;
        props.get_or_insert(&selected.styled.properties);
        trees.push((root, selected.counted_node()));
    }
    let props = props?;
    // Each variant's document before Select, in document order: it holds
    // what the variant's stylesheets hide too, so it orders instances that
    // different variants show (#448).
    let mut orders = Vec::new();
    for name in &group.variants {
        let doc = document(db, project, Some(name.v.clone()), build.version(db).clone());
        if let Some(doc) = doc.as_ref() {
            orders.push(document_order(&doc.root));
        }
    }
    let mut merger = Merger {
        props,
        restarts: RESTARTS.map(|name| (name, props.builtin(name))),
        differ: Vec::new(),
        orders,
    };
    let (root, styled) = merger.merge(&trees);
    Some(CommonTree {
        root,
        styled,
        differ: merger.differ,
    })
}

/// Counts the common tree of the numbering group that `build` stands for
/// ([`group_build`]): the values of every counter, of which its variants
/// keep those they share; `None` when a variant of the group cannot be
/// styled, so that each variant counts its own content. Warns at an
/// instance whose `counter-reset` or `counters-within` the variants that show it style
/// differently: the common tree counts it with one of their styles.
#[salsa::tracked(returns(ref))]
pub fn common_numbers(db: &dyn Db, build: Build<'_>) -> Option<CommonNumbers> {
    let project = build.project(db);
    let variant = build.variant(db).as_ref()?;
    let group = project.manifest(db).numbering_group(variant.as_str())?;
    let tree = common_tree(db, build).as_ref()?;
    for &(span, property) in &tree.differ {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                eco_format!(
                    "the variants of numbering group `{}` restart counters differently here, so \
                     their shared numbers follow one variant's `{property}`",
                    group.name.v
                ),
            )
            .with_hint(
                "restart shared counters alike in every variant of the group, outside \
                 `@variant` blocks",
            ),
        );
    }
    let numbers = count_common(db, build, &tree.root, &tree.styled);
    Some(CommonNumbers {
        numbers: numbers
            .into_iter()
            .map(|n| {
                let number = CommonNumber {
                    counter: n.counter,
                    values: n.values,
                    chapter: n.chapter,
                };
                (n.target, number)
            })
            .collect(),
    })
}

/// The build whose Select a numbering group's common tree takes a
/// variant's tree from, for the variant's build `own` (SPEC §6.1): styled
/// without target overlays, as one of the variant's builds where none
/// applies to it (`own`, else its PDF build), so that their Style and
/// Select results are reused, and otherwise the build styled without them
/// ([`Build::without_target_overlays`]). Every format of a variant gets
/// the same tree, but for a live build, which keeps what `visibility:
/// hidden` hides.
pub fn common_build<'db>(db: &'db dyn Db, own: Build<'db>) -> Build<'db> {
    let own = own.base(db);
    // A deck counts as the other formats do, with every dynamic element in
    // its static state, whichever PowerPoint plays (D-1712-2).
    let own = own.with_played(db, None);
    if !has_target_overlays(db, own) {
        return own;
    }
    // A live build counts what it hides until a state shows it, which every
    // other target leaves out (D-1712-1).
    if own.target(db) == folio_component::Target::Live {
        return own.without_target_overlays(db);
    }
    let pdf = Build::versioned(
        db,
        own.project(db),
        folio_component::Target::Pdf,
        own.variant(db).clone(),
        own.version(db).clone(),
    );
    match has_target_overlays(db, pdf) {
        false => pdf,
        true => pdf.without_target_overlays(db),
    }
}

/// Whether a target overlay applies to `build`: an `@target` block of its
/// stylesheets or of a component's default stylesheet, or a scoped rule,
/// override or hint in its content scoped to its target. A build without
/// one is styled as it would be without its target's overlays, so a
/// numbering group's common tree reuses its results (SPEC §6.1).
#[salsa::tracked]
pub fn has_target_overlays(db: &dyn Db, build: Build<'_>) -> bool {
    let build = build.base(db);
    if build.untargeted(db) {
        return false;
    }
    if cascade(db, build).target_overlays {
        return true;
    }
    let project = build.project(db);
    let doc = document(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    );
    let Some(doc) = doc.as_ref() else {
        return false;
    };
    let scope = Scope {
        switches: condition::values(db, project, build.variant(db).clone()),
        variant: build.variant(db).as_ref(),
        target: build.target(db),
    };
    scope.element(&doc.root)
}

/// The variant and target whose content-scoped overlays apply.
struct Scope<'a> {
    /// The value of each switch in the variant.
    switches: &'a condition::Values,
    variant: Option<&'a Name>,
    target: folio_component::Target,
}

impl Scope<'_> {
    /// Whether an element, or what it holds, has a field scoped to the
    /// target (`override@pdf`, `hint@docx`) or a scoped rule for it.
    fn element(&self, element: &Element) -> bool {
        element.fields.iter().any(|(key, value)| {
            let scoped = key.split_once('@').is_some_and(|(_, scope)| {
                Some(self.target) == folio_component::Target::from_name(scope)
            });
            scoped || self.value(value)
        })
    }

    fn value(&self, value: &Value) -> bool {
        match value {
            Value::Content(content) => self.content(content),
            Value::Array(items) => items.iter().any(|v| self.value(v)),
            _ => false,
        }
    }

    fn content(&self, content: &Content) -> bool {
        content.nodes().iter().any(|node| match node {
            Node::Element(element) => self.element(element),
            Node::Slot(slot) => self.content(&slot.body),
            Node::Rule(rule) => self.rule(rule),
            _ => false,
        })
    }

    /// Whether a scoped rule applies to the build and names its target.
    fn rule(&self, node: &folio_syntax::SyntaxNode) -> bool {
        let Some(rule) = node.cast::<folio_syntax::ast::ScopedRule<'_>>() else {
            return false;
        };
        let mut targeted = false;
        let applies = rule.scopes().all(|scope| {
            let mut names = scope.names().map(|n| n.get().clone());
            match scope.kind() {
                "variant" => condition::scope_applies(self.switches, self.variant, scope),
                "target" => {
                    targeted = true;
                    names.any(|n| folio_component::Target::from_name(&n) == Some(self.target))
                }
                _ => false,
            }
        });
        applies && targeted
    }
}

/// One instance as each variant that shows it has it: its element and
/// styled node.
type Versions<'a> = Vec<(&'a Element, &'a StyledNode)>;

/// The properties that restart counters where they apply (SPEC §4.5).
const RESTARTS: [&str; 2] = ["counter-reset", "counters-within"];

/// Merges the selected trees of a group's variants.
struct Merger<'a> {
    props: &'a Properties,
    /// The properties that restart counters.
    restarts: [(&'static str, PropId); 2],
    /// The instances whose versions differ in one, with its name.
    differ: Vec<(Span, &'static str)>,
    /// The position of each instance in each variant's document before
    /// Select, in document order.
    orders: Vec<HashMap<Location, usize>>,
}

impl Merger<'_> {
    /// Whether an instance comes before another in the document: in the
    /// first variant's document before Select that holds both, which
    /// orders the instances of loops and calls as they were made. `false`
    /// when no document holds both, as when each variant makes one by
    /// script.
    fn precedes(&self, a: Location, b: Location) -> bool {
        self.orders
            .iter()
            .find_map(|order| Some(*order.get(&a)? < *order.get(&b)?))
            .unwrap_or(false)
    }

    /// Merges the versions of one instance into one element and styled
    /// node: the fullest version's, the one with the most fields that
    /// are not content (a placeholder has fewer), holding in each field of
    /// content the union of the elements each version holds there. Only
    /// elements are kept: text is not counted.
    fn merge(&mut self, versions: &[(&Element, &StyledNode)]) -> (Element, StyledNode) {
        let plain = |element: &Element| {
            element
                .fields
                .iter()
                .filter(|(_, v)| !matches!(v, Value::Content(_)))
                .count()
        };
        let mut base = 0;
        for (i, (element, _)) in versions.iter().enumerate() {
            if plain(element) > plain(versions[base].0) {
                base = i;
            }
        }
        let (first, first_node) = versions[base];
        for (name, id) in self.restarts {
            let value = |node: &StyledNode| node.style.value(self.props, id).cloned();
            if versions
                .iter()
                .any(|(_, node)| value(node) != value(first_node))
            {
                self.differ.push((first.span, name));
            }
        }
        // The fields of content, in the order the versions give them: one
        // that the versions before leave out, as a node of a template that
        // hides it does (D-880-1), before those that follow it in the
        // document.
        let mut fields: Vec<(&EcoString, Option<Location>)> = Vec::new();
        for (element, _) in versions {
            for (key, value) in element.fields.iter() {
                let Value::Content(content) = value else {
                    continue;
                };
                let first = content.nodes().iter().find_map(|node| match node {
                    Node::Element(element) => Some(element.location),
                    _ => None,
                });
                if let Some((_, place)) = fields.iter_mut().find(|(k, _)| *k == key) {
                    *place = place.or(first);
                    continue;
                }
                let at = fields.iter().position(|&(_, other)| {
                    first
                        .zip(other)
                        .is_some_and(|(first, other)| self.precedes(first, other))
                });
                fields.insert(at.unwrap_or(fields.len()), (key, first));
            }
        }
        let keys: Vec<&EcoString> = fields.into_iter().map(|(key, _)| key).collect();
        let mut element = first.clone();
        // In that order: each is replaced below where it stands.
        for key in &keys {
            element.fields.remove(key);
        }
        for &key in &keys {
            let empty = || Value::Content(Content::new());
            let value = first.field(key).cloned().unwrap_or_else(empty);
            element.fields.insert(key.clone(), value);
        }
        let mut body_nodes = Vec::new();
        let mut part_nodes = Vec::new();
        for key in keys {
            if key == BODY {
                let lists: Vec<Versions<'_>> = versions
                    .iter()
                    .filter_map(|(element, node)| {
                        let Some(Value::Content(content)) = element.field(BODY) else {
                            return None;
                        };
                        Some(paired(content, &mut StyledChildren::new(node)))
                    })
                    .collect();
                let (content, nodes) = self.merge_lists(&lists);
                element.fields.insert(key.clone(), Value::Content(content));
                body_nodes = nodes;
            } else {
                let Some(name) = Name::new(key) else {
                    continue;
                };
                let mut part_node: Option<&StyledNode> = None;
                let lists: Vec<Versions<'_>> = versions
                    .iter()
                    .filter_map(|(element, node)| {
                        let Some(Value::Content(content)) = element.field(key) else {
                            return None;
                        };
                        let part = StyledChildren::new(node).part(&name)?;
                        part_node.get_or_insert(part);
                        Some(paired(content, &mut StyledChildren::new(part)))
                    })
                    .collect();
                let Some(part_node) = part_node else {
                    continue;
                };
                let (content, nodes) = self.merge_lists(&lists);
                element.fields.insert(key.clone(), Value::Content(content));
                part_nodes.push(StyledNode {
                    children: nodes.into_iter().collect(),
                    ..part_node.clone()
                });
            }
        }
        // Parts that are not content, such as the style of a formula's
        // vectors, stay as the base version has them.
        let others: Vec<StyledNode> = first_node
            .children
            .iter()
            .filter(|child| match &child.name {
                NodeName::Part(name) => first.field(name.as_str()).is_none(),
                _ => false,
            })
            .cloned()
            .collect();
        let children = body_nodes
            .into_iter()
            .chain(part_nodes)
            .chain(others)
            .collect();
        let node = StyledNode {
            children,
            ..first_node.clone()
        };
        (element, node)
    }

    /// Merges lists of instances by location: the first list's order, with
    /// each instance of a later list that the merged list lacks put after
    /// the instance that list has before it, and after the instances only
    /// earlier lists have there that come before it in a variant's document
    /// before Select. Each instance is merged from
    /// the versions of every list that has it. Linear in the lengths of
    /// the lists.
    fn merge_lists(&mut self, lists: &[Versions<'_>]) -> (Content, Vec<StyledNode>) {
        let mut order: Vec<Location> = Vec::new();
        let mut versions: HashMap<Location, Versions<'_>> = HashMap::new();
        for list in lists {
            let at: HashMap<Location, usize> =
                order.iter().enumerate().map(|(i, l)| (*l, i)).collect();
            let here: HashSet<Location> = list.iter().map(|(e, _)| e.location).collect();
            let mut merged = Vec::with_capacity(order.len() + list.len());
            // The first instance of `order` not yet in `merged`.
            let mut next = 0;
            for &(element, node) in list {
                let location = element.location;
                match at.get(&location) {
                    Some(&i) if i >= next => {
                        merged.extend_from_slice(&order[next..=i]);
                        next = i + 1;
                    }
                    Some(_) => {}
                    None if !versions.contains_key(&location) => {
                        // Instances that only the lists before show, at
                        // the same place, stand before it if they come
                        // before it in the document (#448): ties go by
                        // document order, not by which variant shows them.
                        // The waiting run: the instances from `next` on that
                        // this list does not have. Up to the last of them
                        // that comes before this one, they all go first, in
                        // their order, so that one whose place no document
                        // tells does not hold back those after it.
                        let run = order[next..]
                            .iter()
                            .take_while(|waiting| !here.contains(waiting))
                            .count();
                        if let Some(last) = order[next..next + run]
                            .iter()
                            .rposition(|&waiting| self.precedes(waiting, location))
                        {
                            merged.extend_from_slice(&order[next..=next + last]);
                            next += last + 1;
                        }
                        merged.push(location);
                    }
                    None => {}
                }
                versions.entry(location).or_default().push((element, node));
            }
            merged.extend_from_slice(&order[next..]);
            order = merged;
        }
        let mut content = Vec::with_capacity(order.len());
        let mut nodes = Vec::with_capacity(order.len());
        for location in order {
            let (element, node) = self.merge(&versions[&location]);
            content.push(Node::Element(element));
            nodes.push(node);
        }
        (content.into_iter().collect(), nodes)
    }
}

/// The elements of content with their styled nodes; an element without a
/// node is left out, as no stage after Select reads it.
fn paired<'a>(content: &'a Content, kids: &mut StyledChildren<'a>) -> Versions<'a> {
    content
        .nodes()
        .iter()
        .filter_map(|node| match node {
            Node::Element(element) => Some((element, kids.element(element)?)),
            _ => None,
        })
        .collect()
}

/// The position of every element instance of a tree in document order: an
/// instance before the instances in its fields, in their order.
fn document_order(root: &Element) -> HashMap<Location, usize> {
    fn walk(element: &Element, out: &mut HashMap<Location, usize>) {
        let next = out.len();
        out.entry(element.location).or_insert(next);
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for node in content.nodes() {
                    if let Node::Element(child) = node {
                        walk(child, out);
                    }
                }
            }
        }
    }
    let mut out = HashMap::new();
    walk(root, &mut out);
    out
}
