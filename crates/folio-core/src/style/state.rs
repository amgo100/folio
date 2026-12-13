//! State styling (SPEC §3.2, §3.5, §10.5): what the rules on component
//! states (`countdown:warning { color: $warn; }`) make of the elements they
//! match while those are in their states, and repainting a laid-out page
//! for a change of state.
//!
//! State rules are compiled with the cascade
//! ([`Cascade::state_rules`](super::Cascade::state_rules),
//! [`Styled::state_rules`](super::Styled::state_rules)) but are not part of
//! it: a static build shows no element in a state. They set paint
//! properties and `state-effect` only (the compiler reports and leaves out
//! anything else), so an element in a state is laid out as it is without
//! one and only repaints.

use std::collections::{HashMap, HashSet};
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

/// An element that state rules match: the rules, and its style in each set
/// of states a rule names.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ElementStates {
    /// The element.
    pub location: Location,
    /// The state rules that match it, lowest priority first.
    pub rules: EcoVec<StateRule>,
    /// The element, and the elements it holds, in document order: what a
    /// change of its states can repaint.
    pub holds: EcoVec<Location>,
    /// Its style in each set of states that a rule matching it names, the
    /// sets in the order of their names, each state in a set once and in
    /// the order of the names. [`state_style`] styles it in any states.
    pub states: EcoVec<StateStyle>,
}

impl ElementStates {
    /// The element's styles in a set of states a rule names, the states
    /// given in any order; `None` for any other set.
    pub fn get(&self, states: &[&str]) -> Option<&StateStyle> {
        self.states.iter().find(|s| {
            states.iter().all(|n| s.is(n)) && s.states.iter().all(|n| states.contains(&n.as_str()))
        })
    }

    /// The rules that apply while the element is in some states: those
    /// whose states are all among them, lowest priority first.
    fn active<'a>(&'a self, states: &'a [&str]) -> impl Iterator<Item = &'a StateRule> {
        self.rules
            .iter()
            .filter(move |rule| rule.states.iter().all(|s| states.contains(&s.as_str())))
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

/// The state rules each element of a build matches, with its style in
/// each set of states they name, or `None` when the document could not be
/// styled (SPEC §3.2, §3.5). The rules match the tree the cascade matches,
/// as `:step` rules do. An element in a set of states takes every rule
/// whose states are among them; each element is styled in its states on
/// its own, every other element in none.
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
    let mut nodes = HashMap::new();
    by_location(&base.root, &mut nodes);

    let mut elements = EcoVec::new();
    for location in order {
        let mut found: Vec<StateRule> = matched[&location]
            .iter()
            .map(|&r| rules[r].clone())
            .collect();
        found.sort_by_key(|rule| rule.rule.priority);
        let mut holds = EcoVec::new();
        if let Some(node) = nodes.get(&location) {
            elements_of(node, &mut holds);
        }
        let mut element = ElementStates {
            location,
            rules: found.into_iter().collect(),
            holds,
            states: EcoVec::new(),
        };
        let mut named: Vec<EcoVec<Name>> =
            element.rules.iter().map(|r| sorted(&r.states)).collect();
        named.sort();
        named.dedup();
        for set in named {
            let names: Vec<&str> = set.iter().map(Name::as_str).collect();
            if let Some(style) = state_style(db, build, &element, &names) {
                element.states.push(style);
            }
        }
        elements.push(element);
    }
    Some(Arc::new(StateStyles { elements }))
}

/// The style of an element that state rules match ([`state_styles`]) while
/// it is in some states, as its view reports them (SPEC §10.5): every rule
/// whose states are among them applies; `None` where none does, or the
/// document could not be styled. The element is styled on its own, the
/// others in no state. It reads the style stage's queries and runs none:
/// what it restyles is the element and what holds it, and nothing laid out.
pub fn state_style(
    db: &dyn Db,
    build: Build<'_>,
    element: &ElementStates,
    states: &[&str],
) -> Option<StateStyle> {
    let active: Vec<&StateRule> = element.active(states).collect();
    if active.is_empty() {
        return None;
    }
    let mut names: Vec<Name> = active
        .iter()
        .flat_map(|rule| rule.states.iter().cloned())
        .collect();
    names.sort();
    names.dedup();
    if let Some(named) = element
        .states
        .iter()
        .find(|s| s.states.as_slice() == names.as_slice())
    {
        return Some(named.clone());
    }
    let decls: EcoVec<Decl> = active
        .iter()
        .flat_map(|rule| rule.rule.declarations.iter().cloned())
        .collect();
    let base = styles(db, build).as_ref()?;
    let mut targets = HashSet::new();
    targets.insert(element.location);
    let mut affected = HashSet::new();
    holding(&base.root, &targets, &mut Vec::new(), &mut affected);
    let root = styled_with_steps(
        db,
        build,
        HashMap::from([(element.location, decls)]),
        &base.root,
        affected,
    )?;
    let mut nodes = HashMap::new();
    by_location(&base.root, &mut nodes);
    let mut after = HashMap::new();
    by_location(&root, &mut after);
    let mut restyled = EcoVec::new();
    if let Some(node) = nodes.get(&element.location) {
        changed(node, &after, &mut restyled);
    }
    Some(StateStyle {
        states: names.into_iter().collect(),
        restyled,
    })
}

/// Records each element of `node`, itself included, in document order.
fn elements_of(node: &StyledNode, out: &mut EcoVec<Location>) {
    if matches!(node.name, NodeName::Element(_)) && !out.contains(&node.location) {
        out.push(node.location);
    }
    for child in &node.children {
        elements_of(child, out);
    }
}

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
    /// The element's box on the fragment, in its coordinates, or `None`
    /// where the fragment shows none of it: the union of the boxes of the
    /// glyphs of the element and of what it holds, each from its baseline
    /// up a font size and down a quarter of one, moved by the glyph's
    /// vertical offset. It is the same in every state, so it covers what
    /// a change from any state to any other repaints.
    pub area: Option<Rect>,
}

/// Repaints a laid-out fragment, such as a page of a build's
/// [`Pages`](crate::layout::Pages), for an element in some states (SPEC
/// §3.5, §10.5): each glyph of the element, or of what it holds, takes the
/// colour `style` gives it, where that differs from its own; `None` is the
/// element in no state, the fragment as laid out. It lays nothing out:
/// state rules set paint only, so every glyph keeps its place, and a change
/// of state reads the pages the build laid out before and runs no layout
/// query. Only the colour of text is repainted yet; the other paint
/// properties a state rule sets show in no output.
pub fn repaint(
    fragment: &Fragment,
    element: &ElementStates,
    style: Option<&StateStyle>,
    props: &Properties,
) -> Repainted {
    let color = props.builtin("color");
    let fills: HashMap<Location, Paint> = style
        .into_iter()
        .flat_map(|s| &s.restyled)
        .filter_map(|(location, style)| match style.value(props, color) {
            Some(Value::Color(c)) => Some((*location, Paint::Solid(*c))),
            _ => None,
        })
        .collect();
    let cx = PaintCx {
        holds: element.holds.iter().copied().collect(),
        fills,
    };
    let mut area = None;
    let fragment = repaint_in(
        fragment,
        Location::DETACHED,
        Point::default(),
        &cx,
        &mut area,
    );
    Repainted { fragment, area }
}

/// What [`repaint`] paints: the elements in the box, and their new paint.
struct PaintCx {
    holds: HashSet<Location>,
    fills: HashMap<Location, Paint>,
}

/// Repaints `fragment`, at `offset` in the outermost one's coordinates,
/// inside the box of the instance `around`.
fn repaint_in(
    fragment: &Fragment,
    around: Location,
    offset: Point,
    cx: &PaintCx,
    area: &mut Option<Rect>,
) -> Fragment {
    let own = fragment.location();
    let around = if own == Location::DETACHED {
        around
    } else {
        own
    };
    let mut items = EcoVec::with_capacity(fragment.items.len());
    let mut changed = false;
    for (pos, item) in &fragment.items {
        match item {
            FragmentItem::Group(inner) => {
                let at = Point {
                    x: offset.x + pos.x,
                    y: offset.y + pos.y,
                };
                let painted = repaint_in(inner, around, at, cx, area);
                changed |= painted != *inner;
                items.push((*pos, FragmentItem::Group(painted)));
            }
            FragmentItem::Text(run) => {
                let pieces = repaint_run(run, around, cx);
                let split = pieces.len() > 1 || pieces[0].1.fill != run.fill;
                for (dx, piece, held) in pieces {
                    let at = Point {
                        x: pos.x + dx,
                        y: pos.y,
                    };
                    if held {
                        grow(area, run_box(&piece, offset, at));
                    }
                    if split {
                        items.push((at, FragmentItem::Text(piece)));
                    }
                }
                if split {
                    changed = true;
                } else {
                    items.push((*pos, item.clone()));
                }
            }
            _ => items.push((*pos, item.clone())),
        }
    }
    let mut out = fragment.clone();
    if changed {
        out.items = items;
    }
    out
}

/// The box of a run at `at` in a fragment at `offset`: from its baseline
/// up a font size and down a quarter of one, moved by its glyphs' vertical
/// offsets.
fn run_box(run: &GlyphRun, offset: Point, at: Point) -> Rect {
    let up = run
        .glyphs
        .iter()
        .map(|g| g.y_offset.at(run.size))
        .fold(Abs::zero(), Abs::max);
    let down = run
        .glyphs
        .iter()
        .map(|g| Abs::zero() - g.y_offset.at(run.size))
        .fold(Abs::zero(), Abs::max);
    let top = Point {
        x: offset.x + at.x,
        y: offset.y + at.y - run.size - up,
    };
    Rect::new(
        top,
        Size {
            width: run.width(),
            height: run.size * 1.25 + up + down,
        },
    )
}

/// Splits a glyph run where its glyphs' paint changes, or where they enter
/// or leave the element's box: each piece with its offset from the run's
/// origin and whether the element holds it. A run that keeps its paint
/// stays one piece.
fn repaint_run(run: &GlyphRun, around: Location, cx: &PaintCx) -> Vec<(Abs, GlyphRun, bool)> {
    let key = |i: usize| {
        let location = match run.instance(i) {
            Location::DETACHED => around,
            location => location,
        };
        let fill = cx.fills.get(&location).filter(|f| **f != run.fill);
        (cx.holds.contains(&location), fill)
    };
    let keys: Vec<_> = (0..run.glyphs.len()).map(key).collect();
    if keys.iter().all(|(_, fill)| fill.is_none()) {
        // Unchanged; held where any glyph is.
        let held = keys.iter().any(|(held, _)| *held);
        return vec![(Abs::zero(), run.clone(), held)];
    }
    let mut bounds = Vec::new();
    let mut start = 0;
    while start < keys.len() {
        let mut end = start + 1;
        while end < keys.len() && keys[end] == keys[start] {
            end += 1;
        }
        bounds.push((start, end));
        start = end;
    }
    let texts = piece_texts(run, &bounds);
    let mut out = Vec::new();
    let mut dx = Abs::zero();
    for (&(start, end), text) in bounds.iter().zip(texts) {
        let (held, fill) = keys[start];
        let piece = sub_run(run, start, end, text, fill.cloned());
        let width = piece.width();
        out.push((dx, piece, held));
        dx += width;
    }
    out
}

/// The bytes of a run's text that each piece of its glyphs shows: the
/// pieces' texts are cut where each starts, so that together they hold
/// all of the run's text, the bytes no glyph shows included.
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
    let mut cuts: Vec<u32> = starts.clone();
    cuts.sort_unstable();
    cuts.dedup();
    let len = u32::try_from(run.text.len()).unwrap_or(u32::MAX);
    starts
        .iter()
        .map(|&from| {
            let i = cuts.partition_point(|&c| c <= from);
            let to = cuts.get(i).copied().unwrap_or(len);
            // The first piece in the text's order starts it.
            let from = if i == 1 { 0 } else { from };
            from..to
        })
        .collect()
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
    let glyphs = run.glyphs[start..end]
        .iter()
        .map(|g| {
            let mut g = g.clone();
            g.range = g.range.start.saturating_sub(from)..g.range.end.saturating_sub(from);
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
