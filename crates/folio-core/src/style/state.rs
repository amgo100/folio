//! State styling (SPEC §3.2, §3.5, §10.5): what the rules on component
//! states make of the elements they match while the elements whose states
//! they read are in them, and repainting a laid-out page for a change of
//! state. A rule may read the states of the element it matches
//! (`slider:dragging { color: $accent; }`) or of any other its selector
//! names (`score:won + .answer { color: $good; }`, D-1712-1).
//!
//! State rules are compiled with the cascade
//! ([`Cascade::state_rules`](super::Cascade::state_rules),
//! [`Styled::state_rules`](super::Styled::state_rules)) but are not part of
//! it: a static build shows no element in a state. They set paint
//! properties and `state-effect` only (the compiler reports and leaves out
//! anything else), so an element in a state is laid out as it is without
//! one and only repaints.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, Fragment, FragmentItem, GlyphRun, Location, Name, Paint, Point, Rect, Size, Value,
};

use super::builtin_id;
use super::computed::ComputedStyle;
use super::props::{PropId, Properties};
use super::rules::{StateRule, cascade};
use super::selector::{Asked, CellPlace, Needs, NodeName, NodeView, Role};
use super::tree::{
    Child, StyledNode, cell_places, plain_children, plain_previous, plain_view, styled_with_steps,
    styles,
};
use crate::db::{Build, Db};
use crate::diag::{Diagnostic, report};
use crate::layout::BlockBox;
use crate::model::document;

/// What a build's state rules match (SPEC §3.2, §3.5).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct StateStyles {
    /// The elements they match, in groups that hold no element of each
    /// other, in document order.
    pub groups: EcoVec<StateGroup>,
}

impl StateStyles {
    /// An element that a state rule matches, by its location.
    pub fn element(&self, location: Location) -> Option<&StateElement> {
        let mut elements = self.groups.iter().flat_map(|g| g.elements.iter());
        elements.find(|e| e.location == location)
    }
}

/// An element that state rules match, or whose part they match, with those
/// it holds: they are styled together, so that what one inherits from
/// another follows both (D-1712-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StateGroup {
    /// The outermost element.
    pub root: Location,
    /// The elements that rules match, in document order.
    pub elements: EcoVec<StateElement>,
    /// The outermost element and the elements it holds, in document order:
    /// what a change of state can repaint.
    pub holds: EcoVec<Location>,
}

/// An element that state rules match, with the rules.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StateElement {
    /// The element.
    pub location: Location,
    /// The state rules that match it, lowest priority first.
    pub rules: EcoVec<StateMatch>,
}

/// A state rule that matches an element, with when it applies to it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StateMatch {
    /// The rule.
    pub rule: StateRule,
    /// The ways its selector matches the element: it applies while one of
    /// them holds.
    pub when: EcoVec<Condition>,
}

/// One way a state rule applies: dynamic elements, each with the states it
/// must be in, all of them, in the order of their names. A part that a
/// dynamic element's fallback or its component made, such as a timer's
/// drawing, is in that element's states (SPEC §10.5).
pub type Condition = EcoVec<(Location, EcoVec<Name>)>;

/// The rules of a [`StateGroup`] that apply: each an element and one of its
/// rules, by index.
pub type ActiveRules = EcoVec<(u32, u32)>;

impl StateGroup {
    /// Whether one of its rules reads the states of an element.
    pub fn reads(&self, element: Location) -> bool {
        let rules = self.elements.iter().flat_map(|e| e.rules.iter());
        rules
            .flat_map(|rule| rule.when.iter())
            .any(|when| when.iter().any(|(read, _)| *read == element))
    }

    /// The rules that apply while elements are in some states: those of
    /// `states`, by location, any other in none.
    pub fn active(&self, states: &HashMap<Location, &[Name]>) -> ActiveRules {
        let is = |(element, names): &(Location, EcoVec<Name>)| {
            states
                .get(element)
                .is_some_and(|states| names.iter().all(|name| states.contains(name)))
        };
        let index = |i: usize| u32::try_from(i).unwrap_or(u32::MAX);
        let mut out = ActiveRules::new();
        for (e, element) in self.elements.iter().enumerate() {
            for (r, rule) in element.rules.iter().enumerate() {
                if rule.when.iter().any(|when| when.iter().all(is)) {
                    out.push((index(e), index(r)));
                }
            }
        }
        out
    }

    /// Those of some rules that apply to an element among `of`.
    pub fn only(&self, active: &ActiveRules, of: &[Location]) -> ActiveRules {
        active
            .iter()
            .copied()
            .filter(|(e, _)| {
                let element = self.elements.get(*e as usize);
                element.is_some_and(|e| of.contains(&e.location))
            })
            .collect()
    }
}

/// The style of a group while some of its rules apply.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StateStyle {
    /// The elements of the group whose style then differs from the style
    /// stage's, with their style then, in document order: every rule that
    /// applies does so by its priority, above the rules of the cascade.
    pub restyled: EcoVec<(Location, ComputedStyle)>,
    /// Those of them whose text colour the states change: each with the
    /// paint of its text before and in them.
    pub recolored: EcoVec<(Location, Paint, Paint)>,
    /// Those of them whose box the states paint anew, its background, its
    /// borders' colour or its corners: each with its box before and in
    /// them.
    pub reboxed: EcoVec<(Location, BlockBox, BlockBox)>,
}

impl StateStyle {
    /// The style of an element in these states, if it differs from the
    /// style stage's.
    pub fn style(&self, location: Location) -> Option<&ComputedStyle> {
        self.restyled
            .iter()
            .find(|(l, _)| *l == location)
            .map(|(_, style)| style)
    }
}

/// How many ways a state rule may match an element: a paragraph of 1,024
/// controls that one `:has(..)` names, or of 32 that two do.
const MAX_WAYS: usize = 1024;

/// The elements that a build's state rules match, with the rules each
/// matches and when they apply, or `None` when the document could not be
/// styled (SPEC §3.2, §3.5). The rules match the tree the cascade matches,
/// as `:step` rules do. What they make of the elements in some states is
/// [`state_style`]. A rule that matches an element in more than
/// [`MAX_WAYS`] ways is warned of, and follows that many.
#[salsa::tracked(returns(ref))]
pub fn state_styles(db: &dyn Db, build: Build<'_>) -> Option<Arc<StateStyles>> {
    let base = styles(db, build).as_ref()?;
    let cascade = cascade(db, build);
    let rules: Vec<&StateRule> = cascade
        .state_rules
        .iter()
        .chain(base.state_rules.iter())
        .collect();
    if rules.is_empty() {
        return Some(Arc::new(StateStyles::default()));
    }
    let doc = document(
        db,
        build.project(db),
        build.variant(db).clone(),
        build.version(db).clone(),
    )
    .as_ref()?;
    // With what graphic generators drew, as the cascade matched it, whose
    // elements are among a dynamic element's parts.
    let root = base.document.as_deref().unwrap_or(&doc.root);
    let owners = owners(db, build, root);
    let (matched, cut) = match_rules(db, build, &rules, &owners, root);
    for rule in cut {
        let warning = Diagnostic::warning(
            rules[rule].rule.selector_span,
            eco_format!(
                "this rule matches an element in more than {MAX_WAYS} ways, by the states of \
                 different elements, so it does not follow them all"
            ),
        )
        .with_hint("name the elements whose states it reads by a class or a label");
        report(db, warning);
    }

    // A dynamic element is styled with its parts, whichever of them a rule
    // matches.
    let mut inside = HashSet::new();
    for location in matched.keys() {
        inside.insert(*location);
        inside.extend(owners.get(location));
    }
    let mut groups: Vec<(Location, Vec<Location>)> = Vec::new();
    group(Child::Element(root), false, &inside, &mut groups);
    let wanted: HashSet<Location> = groups.iter().map(|(root, _)| *root).collect();
    let mut nodes = HashMap::new();
    find_nodes(&base.root, &wanted, &mut nodes);

    let groups = groups
        .into_iter()
        .map(|(root, held)| {
            let mut holds = EcoVec::new();
            if let Some(node) = nodes.get(&root) {
                elements_of(node, &mut HashSet::new(), &mut holds);
            }
            let elements = held
                .into_iter()
                .filter_map(|location| {
                    let mut found: Vec<StateMatch> = matched
                        .get(&location)?
                        .iter()
                        .map(|(rule, when)| StateMatch {
                            rule: rules[*rule].clone(),
                            when: when.clone(),
                        })
                        .collect();
                    found.sort_by_key(|m| m.rule.rule.priority);
                    Some(StateElement {
                        location,
                        rules: found.into_iter().collect(),
                    })
                })
                .collect();
            StateGroup {
                root,
                elements,
                holds,
            }
        })
        .collect();
    Some(Arc::new(StateStyles { groups }))
}

/// Records the elements among `inside` that `child` holds, itself included,
/// in document order, each in the group of the outermost one around it.
fn group(
    child: Child<'_>,
    grouped: bool,
    inside: &HashSet<Location>,
    out: &mut Vec<(Location, Vec<Location>)>,
) {
    let mut grouped = grouped;
    if let Child::Element(element) = child
        && inside.contains(&element.location)
    {
        if !grouped {
            out.push((element.location, Vec::new()));
            grouped = true;
        }
        if let Some((_, held)) = out.last_mut() {
            held.push(element.location);
        }
    }
    for child in child.nodes() {
        group(child, grouped, inside, out);
    }
}

/// The style of a group of elements that state rules match
/// ([`state_styles`]), given by its outermost element, while some of the
/// group's rules apply ([`StateGroup::active`]): each applies to its
/// element by priority, above the rules of the cascade and below the
/// element's own declarations, and what an element holds inherits from it.
/// In the build of a step of a deck, the step's `:step` rules style the
/// elements first, those of the states above them. `None` where no rule
/// applies, or the document could not be styled.
///
/// A query of its own, keyed by the group and its rules that apply, so that
/// a change of state that comes back to rules applied before runs nothing.
#[salsa::tracked(returns(ref))]
pub fn state_style(
    db: &dyn Db,
    build: Build<'_>,
    group: Location,
    active: ActiveRules,
) -> Option<StateStyle> {
    let step = build.step(db);
    let build = build.base(db);
    let groups = &state_styles(db, build).as_ref()?.groups;
    let group = groups.iter().find(|g| g.root == group)?;
    let mut decls: HashMap<Location, EcoVec<super::tree::StepDecl>> = HashMap::new();
    for (element, rule) in &active {
        let element = group.elements.get(*element as usize)?;
        let rule = &element.rules.get(*rule as usize)?.rule.rule;
        let order = rule.priority.order;
        if !rule.declarations.is_empty() {
            decls
                .entry(element.location)
                .or_default()
                .extend(rule.declarations.iter().map(|d| (Some(order), d.clone())));
        }
    }
    if decls.is_empty() {
        return None;
    }
    let base = styles(db, build).as_ref()?;
    let targets: HashSet<Location> = decls.keys().copied().collect();
    let mut affected = HashSet::new();
    holding(&base.root, &targets, &mut Vec::new(), &mut affected);
    // The elements as the step's rules style them, and with the states'
    // over them.
    let stepped = step
        .map(|step| crate::pipeline::step_decls(db, build, step))
        .unwrap_or_default();
    let (was, decls) = if stepped.is_empty() {
        (None, decls)
    } else {
        let mut both = stepped.clone();
        for (location, decls) in decls {
            both.entry(location).or_default().extend(decls);
        }
        let was = styled_with_steps(db, build, stepped, &base.root, affected.clone())?;
        (Some(was), both)
    };
    let root = styled_with_steps(db, build, decls, &base.root, affected)?;
    let wanted = HashSet::from([group.root]);
    let mut before = HashMap::new();
    find_nodes(was.as_ref().unwrap_or(&base.root), &wanted, &mut before);
    let mut after = HashMap::new();
    find_nodes(&root, &wanted, &mut after);
    let (Some(was), Some(is)) = (before.get(&group.root), after.get(&group.root)) else {
        return None;
    };
    let mut restyled = EcoVec::new();
    changed(was, is, &mut restyled);
    // The text colours the states change, from what each was.
    let props = &base.properties;
    let color = props.builtin("color");
    let mut before_all = HashMap::new();
    by_location(was, &mut before_all);
    let paint = |style: &ComputedStyle| match style.value(props, color) {
        Some(Value::Color(c)) => Some(Paint::Solid(*c)),
        _ => None,
    };
    let recolored = restyled
        .iter()
        .filter_map(|(location, style)| {
            let old = paint(&before_all.get(location)?.style)?;
            let new = paint(style)?;
            (old != new).then_some((*location, old, new))
        })
        .collect();
    // The boxes they paint anew: what a block draws around its content.
    let reboxed = restyled
        .iter()
        .filter_map(|(location, style)| {
            let node = before_all.get(location)?;
            let of = |style| BlockBox::of(style, props, node.span, Abs::zero(), Abs::zero());
            let (old, new) = (of(&node.style), of(style));
            let same = old.background == new.background
                && old.border == new.border
                && old.radius == new.radius;
            (!same).then_some((*location, old, new))
        })
        .collect();
    Some(StateStyle {
        restyled,
        recolored,
        reboxed,
    })
}

/// Whether a style hides its element, with all it holds, by `visibility`
/// (`property`; SPEC §6.3, D-1712-1).
pub fn is_invisible(style: &ComputedStyle, props: &Properties, property: PropId) -> bool {
    matches!(style.value(props, property), Some(Value::Keyword(k)) if k.as_str() == "hidden")
}

/// The elements that `visibility: hidden` hides in a styled tree, with all
/// they hold, by location: by the style of each in `restyled`, where it has
/// one there, else by its own. An element in a hidden one is hidden
/// whatever its own `visibility`.
pub fn invisible(
    props: &Properties,
    root: &StyledNode,
    restyled: &HashMap<Location, &ComputedStyle>,
) -> HashSet<Location> {
    struct Cx<'a> {
        props: &'a Properties,
        property: PropId,
        restyled: &'a HashMap<Location, &'a ComputedStyle>,
        out: HashSet<Location>,
    }
    fn walk(node: &StyledNode, inside: bool, cx: &mut Cx<'_>) {
        let mut inside = inside;
        if matches!(node.name, NodeName::Element(_)) {
            let style = cx.restyled.get(&node.location).copied();
            let style = style.unwrap_or(&node.style);
            inside = inside || is_invisible(style, cx.props, cx.property);
            if inside {
                cx.out.insert(node.location);
            }
        }
        for child in &node.children {
            walk(child, inside, cx);
        }
    }
    let mut cx = Cx {
        props,
        property: builtin_id!("visibility"),
        restyled,
        out: HashSet::new(),
    };
    walk(root, false, &mut cx);
    cx.out
}

/// The parts of a document's dynamic elements, each with the element whose
/// fallback made it (SPEC §10.5): the elements it holds of its own
/// component that have states and are not dynamic themselves.
fn owners(
    db: &dyn Db,
    build: Build<'_>,
    root: &crate::eval::Element,
) -> HashMap<Location, Location> {
    fn walk(
        host: &crate::component::ComponentHost,
        child: Child<'_>,
        around: Option<&crate::eval::Element>,
        out: &mut HashMap<Location, Location>,
    ) {
        let mut inner = around;
        if let Child::Element(element) = child
            && let Some(namespace) = &element.name.namespace
            && let Some(component) = host
                .components()
                .find(|c| &c.manifest.namespace() == namespace)
        {
            let name = element.name.name.as_str();
            if component.runtime_decl(name).is_some() {
                inner = Some(element);
            } else if let Some(owner) = around
                && owner.name.namespace == element.name.namespace
                && !component.states(name).is_empty()
            {
                out.insert(element.location, owner.location);
            }
        }
        for child in child.nodes() {
            walk(host, child, inner, out);
        }
    }
    let mut out = HashMap::new();
    if let Some(host) = crate::db::component_host(db, build.project(db)).as_ref() {
        walk(host, Child::Element(root), None, &mut out);
    }
    out
}

/// Finds the nodes of the elements `wanted` in a styled tree: the first of
/// each.
pub(crate) fn find_nodes<'a>(
    node: &'a StyledNode,
    wanted: &HashSet<Location>,
    out: &mut HashMap<Location, &'a StyledNode>,
) {
    if matches!(node.name, NodeName::Element(_)) && wanted.contains(&node.location) {
        out.entry(node.location).or_insert(node);
    }
    for child in &node.children {
        find_nodes(child, wanted, out);
    }
}

/// Records each element of `node`, itself included, once, in document
/// order.
fn elements_of(node: &StyledNode, seen: &mut HashSet<Location>, out: &mut EcoVec<Location>) {
    if matches!(node.name, NodeName::Element(_)) && seen.insert(node.location) {
        out.push(node.location);
    }
    for child in &node.children {
        elements_of(child, seen, out);
    }
}

/// The rules that match an element, by index, each with the ways it does.
type Matched = Vec<(usize, EcoVec<Condition>)>;

/// The rules that match each element of the document tree, by index into
/// `rules`, and those that match one in more than [`MAX_WAYS`] ways.
fn match_rules(
    db: &dyn Db,
    build: Build<'_>,
    rules: &[&StateRule],
    owners: &HashMap<Location, Location>,
    root: &crate::eval::Element,
) -> (HashMap<Location, Matched>, BTreeSet<usize>) {
    let mut needs = Needs::default();
    for rule in rules {
        needs.add(&rule.rule.selector);
    }
    // The places of grids' cells, as the cascade places them, where a
    // rule tests one (`:nth-col(n)`).
    let cells: HashMap<Location, CellPlace> = if needs.any_cell() {
        cell_places(db, build).iter().copied().collect()
    } else {
        HashMap::new()
    };
    let mut cx = MatchCx {
        rules: rules
            .iter()
            .map(|&rule| (rule, rule.states.iter().map(|(asked, _)| *asked).collect()))
            .collect(),
        needs: &needs,
        cells: &cells,
        owners,
        chain: Vec::new(),
        out: HashMap::new(),
        cut: BTreeSet::new(),
    };
    let siblings = [Child::Element(root)];
    walk(&siblings, 0, &mut cx);
    (cx.out, cx.cut)
}

/// What [`walk`] reads and writes as it goes through the tree.
struct MatchCx<'a, 'r> {
    /// The rules, each with the compounds that name states.
    rules: Vec<(&'r StateRule, Vec<Asked>)>,
    needs: &'a Needs,
    /// The place of each grid cell, by location (`:nth-col(n)`).
    cells: &'a HashMap<Location, CellPlace>,
    /// The dynamic element of each part ([`owners`]).
    owners: &'a HashMap<Location, Location>,
    /// The context views of the ancestors, outermost first, each with where
    /// the nodes it sees are.
    chain: Vec<(NodeView, Vec<Place>)>,
    out: HashMap<Location, Matched>,
    cut: BTreeSet<usize>,
}

/// Where a node that selectors see is, and the children `:has(..)` tests.
struct Place {
    location: Location,
    children: Vec<Location>,
}

/// Where the nodes of a [`plain_view`] are: the child `i` of `siblings`,
/// then its previous siblings, as many as the view has.
fn places(siblings: &[Child<'_>], i: usize, view: &NodeView) -> Vec<Place> {
    let location = |child: Child<'_>| match child {
        Child::Element(element) => element.location,
        Child::Part(..) => Location::DETACHED,
    };
    let place = |j: usize, view: &NodeView| Place {
        location: location(siblings[j]),
        children: if view.children.is_empty() {
            Vec::new()
        } else {
            plain_children(siblings[j]).map(location).collect()
        },
    };
    let previous = plain_previous(siblings, i, view.prev.len());
    std::iter::once(place(i, view))
        .chain(previous.zip(&view.prev).map(|(j, view)| place(j, view)))
        .collect()
}

/// Matches the rules against child `i` of `siblings` and what it holds.
fn walk(siblings: &[Child<'_>], i: usize, cx: &mut MatchCx<'_, '_>) {
    let child = siblings[i];
    let view = |role, cx: &MatchCx<'_, '_>| plain_view(siblings, i, role, cx.needs, cx.cells);
    if let Child::Element(element) = child {
        let subject = view(Role::Subject, cx);
        let views: Vec<&NodeView> = std::iter::once(&subject)
            .chain(cx.chain.iter().rev().map(|(view, _)| view))
            .collect();
        let mut own = None;
        let mut found = Matched::new();
        for (r, (rule, asked)) in cx.rules.iter().enumerate() {
            if !rule.rule.selector.matches(&views) {
                continue;
            }
            let own = own.get_or_insert_with(|| places(siblings, i, &subject));
            let (ways, more) = rule.rule.selector.ways(&views, asked, MAX_WAYS);
            if more {
                cx.cut.insert(r);
            }
            let mut seen = HashSet::new();
            let mut when = EcoVec::new();
            for way in ways {
                let mut condition: Vec<(Location, BTreeSet<&Name>)> = Vec::new();
                for spot in way {
                    let places = match spot.level {
                        0 => &*own,
                        level => &cx.chain[cx.chain.len() - level].1,
                    };
                    let place = &places[spot.offset];
                    let at = match spot.child {
                        Some(child) => place.children[child],
                        None => place.location,
                    };
                    let at = cx.owners.get(&at).copied().unwrap_or(at);
                    let (_, names) = &rule.states[spot.asked];
                    match condition.iter_mut().find(|(read, _)| *read == at) {
                        Some((_, read)) => read.extend(names),
                        None => condition.push((at, names.iter().collect())),
                    }
                }
                let condition: Condition = condition
                    .into_iter()
                    .map(|(at, names)| (at, names.into_iter().cloned().collect()))
                    .collect();
                if seen.insert(condition.clone()) {
                    when.push(condition);
                }
            }
            found.push((r, when));
        }
        if !found.is_empty() {
            cx.out.entry(element.location).or_default().extend(found);
        }
    }
    let children = child.nodes();
    if children.is_empty() {
        return;
    }
    let context = view(Role::Context, cx);
    let around = places(siblings, i, &context);
    cx.chain.push((context, around));
    for j in 0..children.len() {
        walk(&children, j, cx);
    }
    cx.chain.pop();
}

/// Every element node of a styled tree, by location; the first where
/// several share one.
fn by_location<'a>(node: &'a StyledNode, out: &mut HashMap<Location, &'a StyledNode>) {
    if matches!(node.name, NodeName::Element(_)) {
        out.entry(node.location).or_insert(node);
    }
    for child in &node.children {
        by_location(child, out);
    }
}

/// Records each element of `was`, itself included, whose style in the
/// restyled tree (`is`, the same node restyled) differs, in document
/// order; nodes pair by location.
fn changed(was: &StyledNode, is: &StyledNode, out: &mut EcoVec<(Location, ComputedStyle)>) {
    let mut after = HashMap::new();
    by_location(is, &mut after);
    walk_changed(was, &after, &mut HashSet::new(), out);
}

fn walk_changed(
    node: &StyledNode,
    after: &HashMap<Location, &StyledNode>,
    seen: &mut HashSet<Location>,
    out: &mut EcoVec<(Location, ComputedStyle)>,
) {
    if matches!(node.name, NodeName::Element(_))
        && let Some(is) = after.get(&node.location)
        && is.style != node.style
        && seen.insert(node.location)
    {
        out.push((node.location, is.style.clone()));
    }
    for child in &node.children {
        walk_changed(child, after, seen, out);
    }
}

/// Finds the elements of a styled tree that `targets` holds, and those
/// that hold them: what a set of states styles again.
pub(super) fn holding(
    node: &StyledNode,
    targets: &HashSet<Location>,
    path: &mut Vec<Location>,
    out: &mut HashSet<Location>,
) {
    let element = matches!(node.name, NodeName::Element(_));
    if element && targets.contains(&node.location) {
        out.extend(path.iter().copied());
        mark_all(node, out);
        return;
    }
    if element {
        path.push(node.location);
    }
    for child in &node.children {
        holding(child, targets, path, out);
    }
    if element {
        path.pop();
    }
}

/// Records every element `node` holds, and itself.
fn mark_all(node: &StyledNode, out: &mut HashSet<Location>) {
    if matches!(node.name, NodeName::Element(_)) {
        out.insert(node.location);
    }
    for child in &node.children {
        mark_all(child, out);
    }
}

/// A page, or another laid-out fragment, repainted for an element's
/// states ([`repaint`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Repainted {
    /// The fragment with what the states change painted anew.
    pub fragment: Fragment,
    /// The element's box on the fragment, in its coordinates, or `None`
    /// where the fragment shows none of it: the union of the boxes of the
    /// element and of what it holds (blocks, objects, images) and of their
    /// glyphs, each from its baseline up a font size and down a quarter of
    /// one, widened by a quarter of one and the glyphs' offsets. It does
    /// not depend on the states, so it covers what a change from any state
    /// to any other repaints.
    pub area: Option<Rect>,
}

/// Repaints a laid-out fragment, such as a page of a build's
/// [`Pages`](crate::layout::Pages), for an element in some states (SPEC
/// §3.5, §10.5): each glyph of the element, or of what it holds, in the
/// colour the element had takes the colour `style` gives it, and a glyph
/// in another colour (of a part, or of a step, that sets its own) keeps
/// it; `None` is the
/// element in no state, the fragment as laid out. It lays nothing out:
/// state rules set paint only, so every glyph keeps its place, and a change
/// of state reads the pages the build laid out before and runs no layout
/// query. The colour of text, and of the SVG drawings that paint in it, a
/// block's background, its borders' colours and its corners are painted
/// anew. A drawing's lines and fills are the live renderer's
/// ([`crate::runtime::paint`]); the other paint properties a state rule
/// sets show in no output.
pub fn repaint(fragment: &Fragment, group: &StateGroup, style: Option<&StateStyle>) -> Repainted {
    let fills: HashMap<Location, (Paint, Paint)> = style
        .into_iter()
        .flat_map(|s| &s.recolored)
        .map(|(location, was, is)| (*location, (was.clone(), is.clone())))
        .collect();
    let cx = PaintCx {
        holds: group.holds.iter().copied().collect(),
        fills,
        boxes: style
            .into_iter()
            .flat_map(|s| &s.reboxed)
            .map(|(location, was, is)| (*location, (was, is)))
            .collect(),
    };
    let mut area = None;
    let painted = repaint_in(
        fragment,
        Location::DETACHED,
        Point::default(),
        &cx,
        &mut Vec::new(),
        &mut area,
    );
    Repainted {
        fragment: painted.unwrap_or_else(|| fragment.clone()),
        area,
    }
}

/// What [`repaint`] paints: the elements in the box, and their new paint.
struct PaintCx<'a> {
    holds: HashSet<Location>,
    /// The paint of each element's text before the states and in them.
    fills: HashMap<Location, (Paint, Paint)>,
    /// The box of each block before the states and in them.
    boxes: HashMap<Location, (&'a BlockBox, &'a BlockBox)>,
}

/// Repaints `fragment`, at `offset` in the outermost one's coordinates,
/// inside the box of the instance `around`; `None` where nothing in it
/// changes. Grows `area` by the boxes of what the element holds. `boxed`
/// holds the blocks around it whose boxes are painted anew: a group in a
/// block's own that names the block too, as a drawing's or a template's
/// header's does, is not its box.
fn repaint_in(
    fragment: &Fragment,
    around: Location,
    offset: Point,
    cx: &PaintCx<'_>,
    boxed: &mut Vec<Location>,
    area: &mut Option<Rect>,
) -> Option<Fragment> {
    let own = fragment.location();
    let around = if own == Location::DETACHED {
        around
    } else {
        own
    };
    let at = |pos: &Point| Point {
        x: offset.x + pos.x,
        y: offset.y + pos.y,
    };
    let mut items: Option<EcoVec<(Point, FragmentItem)>> = None;
    for (i, (pos, item)) in fragment.items.iter().enumerate() {
        let replaced: Option<Vec<(Point, FragmentItem)>> = match item {
            FragmentItem::Group(inner) => {
                if cx.holds.contains(&inner.location()) {
                    grow(area, Rect::new(at(pos), inner.size));
                }
                let location = inner.location();
                let own_box = cx
                    .boxes
                    .get(&location)
                    .filter(|_| !boxed.contains(&location))
                    .filter(|(was, is)| crate::layout::redecorated(inner, was, is).is_some());
                if own_box.is_some() {
                    boxed.push(location);
                }
                let mut painted = repaint_in(inner, around, at(pos), cx, boxed, area);
                if let Some((was, is)) = own_box {
                    boxed.pop();
                    let base = painted.as_ref().unwrap_or(inner);
                    painted = crate::layout::redecorated(base, was, is).or(painted);
                }
                painted.map(|painted| vec![(*pos, FragmentItem::Group(painted))])
            }
            FragmentItem::Text(run) => {
                for (dx, width) in held_spans(run, around, cx) {
                    grow(area, run_box(run, at(pos), dx, width));
                }
                repaint_run(run, around, cx).map(|pieces| {
                    pieces
                        .into_iter()
                        .map(|(dx, piece)| {
                            let p = Point {
                                x: pos.x + dx,
                                y: pos.y,
                            };
                            (p, FragmentItem::Text(piece))
                        })
                        .collect()
                })
            }
            FragmentItem::Object(object) => {
                if cx.holds.contains(&object.location) {
                    grow(area, Rect::new(at(pos), object.size));
                }
                None
            }
            FragmentItem::Image(image) => {
                if cx.holds.contains(&image.location) {
                    grow(area, Rect::new(at(pos), image.size));
                }
                // An SVG drawing painting `currentColor` takes its
                // element's new colour, as the text stage gave it the
                // colour before (SPEC §7.2, #1642).
                match cx.fills.get(&image.location) {
                    Some((_, Paint::Solid(color))) => crate::image::recolour(&image.image, *color)
                        .map(|recoloured| {
                            let mut image = image.clone();
                            image.image = recoloured;
                            vec![(*pos, FragmentItem::Image(image))]
                        }),
                    _ => None,
                }
            }
            _ => None,
        };
        match replaced {
            Some(new) => {
                let out =
                    items.get_or_insert_with(|| fragment.items[..i].iter().cloned().collect());
                out.extend(new);
            }
            None => {
                if let Some(out) = &mut items {
                    out.push((*pos, item.clone()));
                }
            }
        }
    }
    items.map(|items| {
        let mut out = fragment.clone();
        out.items = items;
        out
    })
}

/// The element a run's glyph comes from, inside the box of `around`.
fn glyph_location(run: &GlyphRun, i: usize, around: Location) -> Location {
    match run.instance(i) {
        Location::DETACHED => around,
        location => location,
    }
}

/// The stretches of a run whose glyphs the element holds: each with its
/// offset from the run's origin and its width.
fn held_spans(run: &GlyphRun, around: Location, cx: &PaintCx<'_>) -> Vec<(Abs, Abs)> {
    let mut out: Vec<(Abs, Abs)> = Vec::new();
    let mut x = Abs::zero();
    let mut open = false;
    for (i, glyph) in run.glyphs.iter().enumerate() {
        let advance = glyph.x_advance.at(run.size);
        if cx.holds.contains(&glyph_location(run, i, around)) {
            match out.last_mut() {
                Some((_, width)) if open => *width += advance,
                _ => out.push((x, advance)),
            }
            open = true;
        } else {
            open = false;
        }
        x += advance;
    }
    out
}

/// The box of a stretch of a run in a fragment at `offset`, the run at
/// `at`: from its baseline up a font size and down a quarter of one,
/// widened by its glyphs' offsets.
fn run_box(run: &GlyphRun, at: Point, dx: Abs, width: Abs) -> Rect {
    let most = |f: &dyn Fn(&folio_component::Glyph) -> Abs| {
        run.glyphs.iter().map(f).fold(Abs::zero(), Abs::max)
    };
    let up = most(&|g| g.y_offset.at(run.size));
    let down = most(&|g| Abs::zero() - g.y_offset.at(run.size));
    let side = most(&|g| {
        g.x_offset
            .at(run.size)
            .max(Abs::zero() - g.x_offset.at(run.size))
    }) + run.size * 0.25;
    Rect::new(
        Point {
            x: at.x + dx - side,
            y: at.y - run.size - up,
        },
        Size {
            width: width + side * 2.0,
            height: run.size * 1.25 + up + down,
        },
    )
}

/// Splits a glyph run where its glyphs' new paint changes: each piece with
/// its offset from the run's origin. `None` where no glyph's paint
/// changes.
fn repaint_run(run: &GlyphRun, around: Location, cx: &PaintCx<'_>) -> Option<Vec<(Abs, GlyphRun)>> {
    let fills: Vec<Option<&Paint>> = (0..run.glyphs.len())
        .map(|i| {
            // Only text in the element's own colour: a part, or a step,
            // that gives it another keeps it.
            cx.fills
                .get(&glyph_location(run, i, around))
                .filter(|(was, _)| *was == run.fill)
                .map(|(_, is)| is)
        })
        .collect();
    if fills.iter().all(Option::is_none) {
        return None;
    }
    let mut bounds = Vec::new();
    let mut start = 0;
    while start < fills.len() {
        let mut end = start + 1;
        while end < fills.len() && fills[end] == fills[start] {
            end += 1;
        }
        bounds.push((start, end));
        start = end;
    }
    let texts = piece_texts(run, &bounds);
    let mut out = Vec::new();
    let mut dx = Abs::zero();
    for (&(start, end), text) in bounds.iter().zip(texts) {
        let piece = sub_run(run, start, end, text, fills[start].cloned());
        let width = piece.width();
        out.push((dx, piece));
        dx += width;
    }
    Some(out)
}

/// The bytes of a run's text that each piece of its glyphs shows: in the
/// order of the text, each piece from the first byte its glyphs show to
/// the next piece's, the first from the text's start and the last to its
/// end, so that together they hold all of it once. A piece that starts
/// where an earlier one does shows none.
fn piece_texts(run: &GlyphRun, bounds: &[(usize, usize)]) -> Vec<std::ops::Range<u32>> {
    let starts: Vec<u32> = bounds
        .iter()
        .map(|&(start, end)| {
            run.glyphs[start..end]
                .iter()
                .map(|g| g.range.start)
                .min()
                .unwrap_or(0)
        })
        .collect();
    let mut order: Vec<usize> = (0..bounds.len()).collect();
    order.sort_by_key(|&i| (starts[i], i));
    let len = u32::try_from(run.text.len()).unwrap_or(u32::MAX);
    let mut out = vec![0..0; bounds.len()];
    for (k, &i) in order.iter().enumerate() {
        if k > 0 && starts[order[k - 1]] == starts[i] {
            out[i] = starts[i]..starts[i];
            continue;
        }
        let from = if k == 0 { 0 } else { starts[i] };
        let to = order[k + 1..]
            .iter()
            .map(|&j| starts[j])
            .find(|&s| s > starts[i])
            .unwrap_or(len);
        out[i] = from..to;
    }
    out
}

/// The glyphs `start..end` of a run as a run of their own, showing the
/// bytes `text` of its text, in `fill` where given.
fn sub_run(
    run: &GlyphRun,
    start: usize,
    end: usize,
    text: std::ops::Range<u32>,
    fill: Option<Paint>,
) -> GlyphRun {
    let from = text.start;
    let len = text.end.saturating_sub(text.start);
    // Each glyph's bytes within the piece's text: a mark whose cluster's
    // text another piece shows shows none.
    let glyphs = run.glyphs[start..end]
        .iter()
        .map(|g| {
            let mut g = g.clone();
            let start = g.range.start.saturating_sub(from).min(len);
            let end = g.range.end.saturating_sub(from).min(len).max(start);
            g.range = start..end;
            g
        })
        .collect();
    // The instance of each glyph, from the piece's first.
    let mut instances = EcoVec::new();
    let first = run.instance(start);
    if first != Location::DETACHED {
        instances.push((0, first));
    }
    for &(index, location) in &run.instances {
        let index = index as usize;
        if index > start && index < end {
            instances.push(((index - start) as u32, location));
        }
    }
    let mut piece = run.clone();
    piece.glyphs = glyphs;
    piece.text = run
        .text
        .get(text.start as usize..text.end as usize)
        .map(EcoString::from)
        .unwrap_or_default();
    piece.instances = instances;
    if let Some(fill) = fill {
        piece.fill = fill;
    }
    piece
}

/// Grows an area to hold a rectangle.
fn grow(area: &mut Option<Rect>, rect: Rect) {
    *area = Some(area.map_or(rect, |old| old.union(rect)));
}

#[cfg(test)]
mod tests {
    use folio_component::{Color, Em, FontId, Glyph, SourceRef};

    use super::*;

    fn glyph(range: std::ops::Range<u32>) -> Glyph {
        Glyph {
            id: 1,
            x_advance: Em::new(0.5),
            x_offset: Em::new(0.0),
            y_offset: Em::new(0.0),
            range,
            source: (SourceRef::DETACHED, 0..0),
        }
    }

    fn run(text: &str, glyphs: Vec<Glyph>) -> GlyphRun {
        GlyphRun {
            font: FontId(0),
            size: Abs::pt(10.0),
            fill: Paint::Solid(Color::BLACK),
            text: text.into(),
            glyphs: glyphs.into_iter().collect(),
            instances: EcoVec::new(),
        }
    }

    /// Split pieces hold all of the run's text once: bytes no glyph shows
    /// go to the piece before them, and a piece that starts where another
    /// does, a mark of a cluster, shows none.
    #[test]
    fn pieces_keep_the_text_once() {
        // `a`, a soft hyphen no glyph shows, `b`.
        let r = run("a\u{ad}b", vec![glyph(0..1), glyph(3..4)]);
        let texts = piece_texts(&r, &[(0, 1), (1, 2)]);
        assert_eq!(texts, [0..3, 3..4]);
        // A base and its mark in one cluster, in two pieces.
        let r = run("e\u{301}x", vec![glyph(0..3), glyph(0..3), glyph(3..4)]);
        let texts = piece_texts(&r, &[(0, 1), (1, 2), (2, 3)]);
        assert_eq!(texts, [0..3, 0..0, 3..4]);
        let mark = sub_run(&r, 1, 2, texts[1].clone(), None);
        assert_eq!(
            (mark.text.as_str(), mark.glyphs[0].range.clone()),
            ("", 0..0)
        );
        // Right to left: the pieces in visual order, the text in logical.
        let r = run("ab", vec![glyph(1..2), glyph(0..1)]);
        let texts = piece_texts(&r, &[(0, 1), (1, 2)]);
        assert_eq!(texts, [1..2, 0..1]);
        let piece = sub_run(&r, 0, 1, 1..2, None);
        assert_eq!(piece.text, "b");
        assert_eq!(piece.glyphs[0].range, 0..1);
    }
}
