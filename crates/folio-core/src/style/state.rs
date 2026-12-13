//! State styling (SPEC §3.2, §3.5, §10.5): what the rules on component
//! states (`countdown:warning { color: $warn; }`) make of the elements they
//! match while those are in their states.
//!
//! State rules are compiled with the cascade
//! ([`Cascade::state_rules`](super::Cascade::state_rules),
//! [`Styled::state_rules`](super::Styled::state_rules)) but are not part of it: a static build shows
//! no element in a state. They set paint properties and `state-effect`
//! only (the compiler reports and leaves out anything else), so an element
//! in a state is laid out as it is without one and only repaints.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{
    Abs, Fragment, FragmentItem, GlyphRun, Location, Name, Paint, Point, Rect, Size, Value,
};

use super::computed::ComputedStyle;
use super::props::Properties;
use super::rules::{Decl, StateRule, cascade};
use super::selector::{Needs, NodeName, NodeView, Role};
use super::tree::{Child, StyledNode, cell_columns, plain_view, styled_with_steps, styles};
use crate::db::{Build, Db};
use crate::model::document;

/// What the state rules of a build make of the elements they match, in
/// document order.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct StateStyles {
    /// Each element a state rule matches, once.
    pub elements: EcoVec<ElementStates>,
}

impl StateStyles {
    /// The element at a location, if a state rule matches it.
    pub fn element(&self, location: Location) -> Option<&ElementStates> {
        self.elements.iter().find(|e| e.location == location)
    }
}

/// An element that state rules match, with its style in each combination
/// of states that its rules name.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ElementStates {
    /// The element.
    pub location: Location,
    /// Its style in each set of states that a rule matching it names, the
    /// sets in the order of their names.
    pub states: EcoVec<StateStyle>,
}

impl ElementStates {
    /// The element's styles in a set of states its rules name or a union
    /// of such sets, the states given in any order; `None` for any other
    /// set. [`Self::in_view`] takes any states.
    pub fn get(&self, states: &[&str]) -> Option<&StateStyle> {
        self.states.iter().find(|s| {
            states.iter().all(|n| s.is(n)) && s.states.iter().all(|n| states.contains(&n.as_str()))
        })
    }

    /// The element's styles while it is in these states, as its view
    /// reports them (SPEC §10.5): those of every rule whose states are
    /// among them, or `None` where no rule's are.
    pub fn in_view(&self, states: &[&str]) -> Option<&StateStyle> {
        let within = |s: &&StateStyle| s.states.iter().all(|n| states.contains(&n.as_str()));
        let mut union: Vec<&str> = self
            .states
            .iter()
            .filter(within)
            .flat_map(|s| s.states.iter().map(Name::as_str))
            .collect();
        union.sort_unstable();
        union.dedup();
        if union.is_empty() {
            return None;
        }
        self.get(&union)
    }
}

/// An element's style in a set of states.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StateStyle {
    /// The states, by name.
    pub states: EcoVec<Name>,
    /// The element, and the elements it holds, whose style in these
    /// states differs from the style stage's, with their style in them, in
    /// document order: every rule on states among these applies, by its
    /// priority, above the rules of the cascade.
    pub restyled: EcoVec<(Location, ComputedStyle)>,
}

impl StateStyle {
    /// Whether the set holds a state.
    pub fn is(&self, state: &str) -> bool {
        self.states.iter().any(|s| s.as_str() == state)
    }

    /// The style of an element in these states, if it differs from the
    /// style stage's.
    pub fn style(&self, location: Location) -> Option<&ComputedStyle> {
        self.restyled
            .iter()
            .find(|(l, _)| *l == location)
            .map(|(_, style)| style)
    }
}

/// The style of each element that a build's state rules match, in each
/// set of states its rules name, or `None` when the document could not be
/// styled (SPEC §3.2, §3.5). The rules match the tree the cascade matches,
/// as `:step` rules do, and an element in a set of states takes every
/// rule whose states are among them. The elements in one set of states
/// are styled together, so an element inside another that is in the same
/// states is styled with both in them.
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
    let (matched, order) = match_rules(db, build, &rules, &doc.root);

    // The declarations of each set of states, by element.
    let mut sets: BTreeMap<EcoVec<Name>, HashMap<Location, EcoVec<Decl>>> = BTreeMap::new();
    let mut element_sets: HashMap<Location, Vec<EcoVec<Name>>> = HashMap::new();
    for location in &order {
        let found = &matched[location];
        let mut named: Vec<EcoVec<Name>> =
            found.iter().map(|&r| sorted(&rules[r].states)).collect();
        named.sort();
        named.dedup();
        // Every union of them too, so that the element in any states has
        // the style the rules among them give (`ElementStates::in_view`).
        let mut i = 0;
        while i < named.len() && named.len() < MAX_SETS {
            for j in 0..i {
                let union = sorted(&named[i].iter().chain(&named[j]).cloned().collect());
                if !named.contains(&union) && named.len() < MAX_SETS {
                    named.push(union);
                }
            }
            i += 1;
        }
        named.sort();
        for set in &named {
            let mut active: Vec<&StateRule> = found
                .iter()
                .map(|&r| rules[r])
                .filter(|rule| rule.states.iter().all(|s| set.contains(s)))
                .collect();
            active.sort_by_key(|rule| rule.rule.priority);
            let decls: EcoVec<Decl> = active
                .iter()
                .flat_map(|rule| rule.rule.declarations.iter().cloned())
                .collect();
            sets.entry(set.clone())
                .or_default()
                .insert(*location, decls);
        }
        element_sets.insert(*location, named);
    }

    let mut nodes = HashMap::new();
    by_location(&base.root, &mut nodes);
    let mut styled: HashMap<(Location, EcoVec<Name>), Restyled> = HashMap::new();
    for (set, decls) in sets {
        let targets: HashSet<Location> = decls.keys().copied().collect();
        let mut affected = HashSet::new();
        holding(&base.root, &targets, &mut Vec::new(), &mut affected);
        let Some(root) = styled_with_steps(db, build, decls, &base.root, affected) else {
            continue;
        };
        let mut after = HashMap::new();
        by_location(&root, &mut after);
        for &location in &targets {
            let Some(node) = nodes.get(&location) else {
                continue;
            };
            let mut restyled = EcoVec::new();
            changed(node, &after, &mut restyled);
            styled.insert((location, set.clone()), restyled);
        }
    }

    let elements = order
        .iter()
        .map(|&location| ElementStates {
            location,
            states: element_sets[&location]
                .iter()
                .map(|set| StateStyle {
                    states: set.clone(),
                    restyled: styled.remove(&(location, set.clone())).unwrap_or_default(),
                })
                .collect(),
        })
        .collect();
    Some(Arc::new(StateStyles { elements }))
}

/// The most sets of states styled for one element: the sets its rules
/// name and their unions, up to this many.
const MAX_SETS: usize = 64;

/// Elements with their style, in document order.
type Restyled = EcoVec<(Location, ComputedStyle)>;

/// A set of states in the order of their names, each once.
fn sorted(states: &EcoVec<Name>) -> EcoVec<Name> {
    let mut out: Vec<Name> = states.iter().cloned().collect();
    out.sort();
    out.dedup();
    out.into_iter().collect()
}

/// The rules that match each element of the document tree, by index into
/// `rules`, and the elements matched, in document order.
fn match_rules(
    db: &dyn Db,
    build: Build<'_>,
    rules: &[&StateRule],
    root: &crate::eval::Element,
) -> (HashMap<Location, Vec<usize>>, Vec<Location>) {
    let mut needs = Needs::default();
    for rule in rules {
        needs.add(&rule.rule.selector);
    }
    // The columns of grids' cells, as the cascade places them, where a
    // rule tests one (`:nth-col(n)`).
    let columns: HashMap<Location, u32> = if needs.any_column() {
        cell_columns(db, build).iter().copied().collect()
    } else {
        HashMap::new()
    };
    let mut cx = MatchCx {
        rules,
        needs: &needs,
        columns: &columns,
        chain: Vec::new(),
        out: HashMap::new(),
        order: Vec::new(),
    };
    let siblings = [Child::Element(root)];
    walk(&siblings, 0, &mut cx);
    (cx.out, cx.order)
}

/// What [`walk`] reads and writes as it goes through the tree.
struct MatchCx<'a, 'r> {
    rules: &'a [&'r StateRule],
    needs: &'a Needs,
    /// The column of each grid cell, by location (`:nth-col(n)`).
    columns: &'a HashMap<Location, u32>,
    /// The context views of the ancestors, outermost first.
    chain: Vec<NodeView>,
    out: HashMap<Location, Vec<usize>>,
    order: Vec<Location>,
}

/// Matches the rules against child `i` of `siblings` and what it holds.
fn walk(siblings: &[Child<'_>], i: usize, cx: &mut MatchCx<'_, '_>) {
    let child = siblings[i];
    let view = |role, cx: &MatchCx<'_, '_>| {
        let mut view = plain_view(siblings, i, role, cx.needs);
        if let Child::Element(element) = child
            && let Some(column) = cx.columns.get(&element.location)
        {
            view.pos.column = *column;
        }
        view
    };
    if let Child::Element(element) = child {
        let subject = view(Role::Subject, cx);
        let views: Vec<&NodeView> = std::iter::once(&subject)
            .chain(cx.chain.iter().rev())
            .collect();
        let found: Vec<usize> = (0..cx.rules.len())
            .filter(|&r| cx.rules[r].rule.selector.matches(&views))
            .collect();
        if !found.is_empty() {
            let entry = cx.out.entry(element.location).or_default();
            if entry.is_empty() {
                cx.order.push(element.location);
            }
            entry.extend(found);
        }
    }
    let children = child.nodes();
    if children.is_empty() {
        return;
    }
    let context = view(Role::Context, cx);
    cx.chain.push(context);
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

/// Records each element of `node`, itself included, whose style in the
/// restyled tree (`after`) differs from its own, in document order.
fn changed(
    node: &StyledNode,
    after: &HashMap<Location, &StyledNode>,
    out: &mut EcoVec<(Location, ComputedStyle)>,
) {
    if matches!(node.name, NodeName::Element(_))
        && let Some(is) = after.get(&node.location)
        && is.style != node.style
        && !out.iter().any(|(l, _)| *l == node.location)
    {
        out.push((node.location, is.style.clone()));
    }
    for child in &node.children {
        changed(child, after, out);
    }
}

/// Finds the elements of a styled tree that `targets` holds, and those
/// that hold them: what a set of states styles again.
fn holding(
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
    /// The area it changed, in the fragment's coordinates, or `None`
    /// where nothing changed: the union of the boxes of the glyph runs
    /// painted anew, each from its baseline up a font size and down a
    /// quarter of one.
    pub area: Option<Rect>,
}

/// Repaints a laid-out fragment, such as a page of a build's
/// [`Pages`](crate::layout::Pages), for the styles an element takes in a
/// set of states (SPEC §3.5, §10.5): each glyph of an element that
/// `style` restyles takes the colour of its style there. It lays nothing
/// out: state rules set paint only, so every glyph keeps its place, and a
/// change of state reads the pages the build laid out before and runs no
/// layout query. The fragment as laid out shows the element in no state.
pub fn repaint(fragment: &Fragment, style: &StateStyle, props: &Properties) -> Repainted {
    let color = props.builtin("color");
    let fills: HashMap<Location, Paint> = style
        .restyled
        .iter()
        .filter_map(|(location, style)| match style.value(props, color) {
            Some(Value::Color(c)) => Some((*location, Paint::Solid(*c))),
            _ => None,
        })
        .collect();
    let mut area = None;
    let fragment = repaint_in(
        fragment,
        Location::DETACHED,
        Point::default(),
        &fills,
        &mut area,
    );
    Repainted { fragment, area }
}

/// Repaints `fragment`, at `offset` in the outermost one's coordinates,
/// inside the box of the instance `around`.
fn repaint_in(
    fragment: &Fragment,
    around: Location,
    offset: Point,
    fills: &HashMap<Location, Paint>,
    area: &mut Option<Rect>,
) -> Fragment {
    let own = fragment.location();
    let around = if own == Location::DETACHED {
        around
    } else {
        own
    };
    let mut out = fragment.clone();
    let mut items = EcoVec::with_capacity(fragment.items.len());
    let mut changed = false;
    for (pos, item) in &fragment.items {
        match item {
            FragmentItem::Group(inner) => {
                let at = Point {
                    x: offset.x + pos.x,
                    y: offset.y + pos.y,
                };
                let painted = repaint_in(inner, around, at, fills, area);
                changed |= painted != *inner;
                items.push((*pos, FragmentItem::Group(painted)));
            }
            FragmentItem::Text(run) => {
                let pieces = repaint_run(run, around, fills);
                if pieces.iter().all(|(_, _, painted)| !painted) {
                    items.push((*pos, item.clone()));
                    continue;
                }
                changed = true;
                for (dx, piece, painted) in pieces {
                    let at = Point {
                        x: pos.x + dx,
                        y: pos.y,
                    };
                    if painted {
                        let top = Point {
                            x: offset.x + at.x,
                            y: offset.y + at.y - piece.size,
                        };
                        let size = Size {
                            width: piece.width(),
                            height: piece.size * 1.25,
                        };
                        grow(area, Rect::new(top, size));
                    }
                    items.push((at, FragmentItem::Text(piece)));
                }
            }
            _ => items.push((*pos, item.clone())),
        }
    }
    if changed {
        out.items = items;
    }
    out
}

/// Splits a glyph run where the paint of its glyphs changes: each piece
/// with its offset from the run's origin and whether it was painted anew.
fn repaint_run(
    run: &GlyphRun,
    around: Location,
    fills: &HashMap<Location, Paint>,
) -> Vec<(Abs, GlyphRun, bool)> {
    let paint = |i: usize| {
        let location = match run.instance(i) {
            Location::DETACHED => around,
            location => location,
        };
        fills.get(&location)
    };
    if run
        .glyphs
        .iter()
        .enumerate()
        .all(|(i, _)| paint(i).is_none())
    {
        return vec![(Abs::zero(), run.clone(), false)];
    }
    let mut out = Vec::new();
    let mut start = 0;
    let mut dx = Abs::zero();
    while start < run.glyphs.len() {
        let fill = paint(start);
        let mut end = start + 1;
        while end < run.glyphs.len() && paint(end) == fill {
            end += 1;
        }
        let piece = sub_run(run, start, end, fill.cloned());
        let width = piece.width();
        out.push((dx, piece, fill.is_some()));
        dx += width;
        start = end;
    }
    out
}

/// The glyphs `start..end` of a run as a run of their own, with the text
/// they show, in `fill` where given.
fn sub_run(run: &GlyphRun, start: usize, end: usize, fill: Option<Paint>) -> GlyphRun {
    let glyphs = &run.glyphs[start..end];
    let from = glyphs.iter().map(|g| g.range.start).min().unwrap_or(0);
    let to = glyphs.iter().map(|g| g.range.end).max().unwrap_or(from);
    let text: EcoString = run
        .text
        .get(from as usize..to as usize)
        .unwrap_or_default()
        .into();
    let glyphs = glyphs
        .iter()
        .map(|g| {
            let mut g = g.clone();
            g.range = g.range.start - from..g.range.end - from;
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
    piece.text = text;
    piece.instances = instances;
    if let Some(fill) = fill {
        piece.fill = fill;
    }
    piece
}

/// Grows an area to hold a rectangle.
fn grow(area: &mut Option<Rect>, rect: Rect) {
    *area = Some(match area.take() {
        None => rect,
        Some(old) => {
            let x0 = old.origin.x.min(rect.origin.x);
            let y0 = old.origin.y.min(rect.origin.y);
            let x1 = (old.origin.x + old.size.width).max(rect.origin.x + rect.size.width);
            let y1 = (old.origin.y + old.size.height).max(rect.origin.y + rect.size.height);
            Rect::new(
                Point { x: x0, y: y0 },
                Size {
                    width: x1 - x0,
                    height: y1 - y0,
                },
            )
        }
    });
}
