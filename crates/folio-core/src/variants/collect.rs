//! Content collected at a named point (SPEC §6.2, D-1335-1): the last
//! step of Select.
//!
//! An element the variant shows whose computed `collect` is a name moves
//! to the `#collected` of that name, which prints one entry for each
//! numbered element, such as a question or part, that holds some of it. An
//! element keeps its location and its style, so the leak check, references
//! and the editor find it as they would where it is written.
//!
//! Select then gives two trees: the one the variant shows, with the content
//! moved, and the one that is counted, with it where it is written, so that
//! a question, figure or equation has the same number in every variant of
//! a numbering group, whichever of them collects it. Both hold the entries
//! of the collections; those of the counted tree have no content.
//!
//! What no `#collected` prints is in neither tree: the variant does not
//! show it, and the leak check searches for it.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, ElementKind, Location, Name, QualifiedName, Value as Style};
use folio_syntax::Span;

use super::select::{
    Edits, Measure, MeasuredNode, Out, Select, Selection, Space, is_block, is_empty, made, tidy,
};
use crate::db::{Build, Db, Project};
use crate::diag::Diagnostic;
use crate::eval::{Content, Element, Node, Value};
use crate::locate::{StyledChildren, derived};
use crate::model::collected::{ENTRY, HEADER, POINT, SLOT, is_collected, is_slot, is_value, row};
use crate::model::listed::MAX_ELEMENTS;
use crate::resolve::{Pattern, ScopeDecl, WithinDecl, scope_decls, within_decls};
use crate::style::{Child, NodeName, PropId, Properties, StyledNode, builtin_id, styled_children};

/// What Select collects for.
#[derive(Copy, Clone)]
pub(crate) struct Point<'a> {
    pub db: &'a dyn Db,
    pub build: Build<'a>,
    /// Whether the document holds a `#collected`.
    pub printed: bool,
}

/// The numbered element an entry of a collection is of.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Numbered {
    /// The element in the entry that shows the number, or something else of
    /// the numbered element.
    pub location: Location,
    /// The element's number in full: the elements whose numbers it is made
    /// of, outermost first, such as a question, its part and that part's.
    pub links: EcoVec<Link>,
}

/// An element whose number is part of an entry's.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Link {
    /// The instance.
    pub location: Location,
    /// Its name.
    pub element: QualifiedName,
    /// The pattern it is numbered with.
    pub pattern: Pattern,
}

/// Moves the content of `selection` that is collected to where it is
/// printed. `root` is the `doc` element it was selected from, and `hidden`
/// the cells of the entries in grids that the variant does not show.
pub(super) fn collect(
    point: &Point<'_>,
    props: &Properties,
    root: &Element,
    hidden: HashSet<Location>,
    selection: &mut Selection,
) {
    let shown = selection.root.as_ref().unwrap_or(root).clone();
    let node = selection.styled.clone();
    let mut gather = Gather {
        db: point.db,
        project: point.build.project(point.db),
        props,
        collect: builtin_id!("collect"),
        numbering: builtin_id!("numbering"),
        scopes: scope_decls(point.db, point.build),
        within: within_decls(point.db, point.build),
        stay: selection
            .spaces
            .iter()
            .filter(|space| space.part.is_none())
            .map(|space| space.location)
            .chain(selection.replaced.iter().copied())
            .chain(selection.ghosts.iter().copied())
            .collect(),
        hidden,
        points: HashMap::new(),
        sizes: HashMap::new(),
        changing: HashSet::new(),
        items: HashMap::new(),
        moved: HashSet::new(),
        unprinted: Vec::new(),
        links: Vec::new(),
        enums: Vec::new(),
        step: None,
        diagnostics: Vec::new(),
    };
    gather.points(&shown, &node, false);
    gather.element(&shown, &node, None);
    gather.report_unprinted();
    gather.limit();
    // What a space measures is not shown, so none of it is printed, and it
    // would not stand there if it were.
    for space in &selection.spaces {
        match &space.measure {
            Some(Measure::Element(element, node)) => gather.measured(element, node),
            Some(Measure::Node(measured)) => gather.measured(&measured.element, &measured.node),
            Some(Measure::Part(content, node)) => {
                let mut kids = StyledChildren::new(node);
                for child in elements(content) {
                    if let Some(node) = kids.element(child) {
                        gather.measured_child(child, node);
                    }
                }
            }
            None => {}
        }
    }
    selection
        .spaceless
        .extend(std::mem::take(&mut gather.diagnostics));
    let mut place = Place {
        items: &gather.items,
        moved: &gather.moved,
        stay: &gather.stay,
        counted: false,
        numbered: EcoVec::new(),
        hides: Select::of_entries(point, props),
        spaces: &[],
        copied: Vec::new(),
        relocated: Vec::new(),
        copies: EcoVec::new(),
    };
    for space in selection.spaces.make_mut() {
        match &mut space.measure {
            Some(Measure::Element(element, node)) => {
                if let Some((new, new_node)) = place.element(element, node) {
                    (*element, *node) = (new, new_node);
                }
            }
            Some(Measure::Node(measured)) => {
                if let Some((element, node)) = place.element(&measured.element, &measured.node) {
                    (measured.element, measured.node) = (element, node);
                }
            }
            Some(Measure::Part(content, node)) => {
                let mut edits = Edits::default();
                let new = place.content(content, &mut StyledChildren::new(node), &mut edits);
                if let Some(new) = new {
                    *node = edits.apply(node);
                    *content = new;
                }
            }
            None => {}
        }
    }
    let written = selection.spaces.clone();
    place.spaces = &written;
    let printed = place.element(&shown, &node);
    selection.spaces.extend(std::mem::take(&mut place.copied));
    let relocated = std::mem::take(&mut place.relocated);
    for list in [&mut selection.replaced, &mut selection.ghosts] {
        let written: HashSet<_> = list.iter().copied().collect();
        let copies = relocated.iter().filter(|(old, _)| written.contains(old));
        list.extend(copies.map(|&(_, new)| new));
    }
    selection.copies = std::mem::take(&mut place.copies);
    let numbered = std::mem::take(&mut place.numbered);
    let hides = std::mem::replace(&mut place.hides, Select::of_entries(point, props));
    let Some((printed, styled)) = printed else {
        return;
    };
    if !gather.items.is_empty() {
        place.counted = true;
        let counted = place.element(&shown, &node);
        selection.counted = Some(Box::new(counted.unwrap_or((shown, node))));
    }
    hides.add_to(selection);
    selection.numbered = numbered;
    selection.root = Some(printed);
    selection.styled = styled;
}

/// A node that is an element.
fn as_element(node: &Node) -> Option<&Element> {
    match node {
        Node::Element(element) => Some(element),
        _ => None,
    }
}

/// The elements of content.
pub(super) fn elements(content: &Content) -> impl Iterator<Item = &Element> {
    content.nodes().iter().filter_map(as_element)
}

/// The children of an element with their styled nodes, those in its parts
/// after its body's.
pub(super) fn children<'a>(
    element: &'a Element,
    node: &'a StyledNode,
) -> Vec<(&'a Element, &'a StyledNode)> {
    let mut out = Vec::new();
    for (child, node) in styled_children(element, node) {
        match child {
            Child::Element(child) => out.push((child, node)),
            Child::Part(_, content) => {
                let mut kids = StyledChildren::new(node);
                out.extend(
                    elements(content).filter_map(|child| Some((child, kids.element(child)?))),
                );
            }
        }
    }
    out
}

/// How many of the elements of a grid's body, the first of which is a cell
/// of the entry of a collection, are cells of that entry.
pub(super) fn run<'a>(elements: impl Iterator<Item = Option<&'a Element>>) -> usize {
    let mut last = None;
    let mut len = 0;
    for (i, element) in elements.enumerate() {
        let Some(element) = element else {
            continue;
        };
        match (row(element), last) {
            (Some(next), None) => last = Some(next),
            (Some((name, index)), Some((before, n))) if name == before && index > n => {
                last = Some((name, index));
            }
            _ => break,
        }
        len = i + 1;
    }
    len
}

/// How many elements an element is with those in it.
fn size(element: &Element) -> usize {
    let fields = element.fields.iter().map(|(_, value)| match value {
        Value::Content(content) => elements(content).map(size).sum(),
        _ => 0,
    });
    1 + fields.sum::<usize>()
}

/// What is collected, by entry: each with the location that tells it
/// apart, that of its numbered element or of its first piece of content,
/// the elements its number is made of, and the pieces.
type Grouped<'a, 'b> = Vec<(Location, &'b EcoVec<Link>, Vec<&'b Item<'a>>)>;

fn grouped<'a, 'b>(items: &'b [Item<'a>]) -> Grouped<'a, 'b> {
    let mut entries: Grouped<'_, '_> = Vec::new();
    let mut at: HashMap<Location, usize> = HashMap::new();
    for item in items {
        let owner = item.links.last().map(|link| link.location);
        let i = match owner {
            Some(owner) => at.get(&owner).copied(),
            None => entries
                .len()
                .checked_sub(1)
                .filter(|&i| entries[i].1.is_empty()),
        };
        match i {
            Some(i) => entries[i].2.push(item),
            None => {
                let of = owner.unwrap_or(item.element.location);
                at.insert(of, entries.len());
                entries.push((of, &item.links, vec![item]));
            }
        }
    }
    entries
}

/// A piece of collected content.
struct Item<'a> {
    element: &'a Element,
    node: &'a StyledNode,
    /// The numbered elements around it that its entry's number shows,
    /// outermost first; none where it stands in no numbered element.
    links: EcoVec<Link>,
}

/// What a numbered element around the content gathered is.
struct Outer {
    link: Link,
    /// Whether it counts with the element around it, whichever that is, as
    /// an item of a `+` list does.
    item: bool,
}

/// Finds what is collected and where it is printed.
struct Gather<'a> {
    db: &'a dyn Db,
    project: Project,
    props: &'a Properties,
    collect: PropId,
    numbering: PropId,
    scopes: Vec<ScopeDecl>,
    within: Vec<WithinDecl>,
    /// The elements that are not shown, though something stands where they
    /// are written: a space, a placeholder or an editor's ghost. They stay
    /// there.
    stay: HashSet<Location>,
    /// The cells of the entries in grids that are not shown.
    hidden: HashSet<Location>,
    /// The `#collected` that prints each name, and whether it does: one
    /// in content that is itself collected is an error, and prints nothing.
    points: HashMap<EcoString, Location>,
    /// How many elements the entry of each of them holds, and its place.
    sizes: HashMap<Location, (usize, Span)>,
    /// Those of them whose entries hold steps or live elements.
    changing: HashSet<Location>,
    /// What each `#collected` prints, by its location, in document order.
    items: HashMap<Location, Vec<Item<'a>>>,
    /// The elements that are not shown where they are written, and whether
    /// each is printed elsewhere.
    moved: HashSet<(Location, bool)>,
    /// The first element of each name that nothing prints, and how many
    /// more there are.
    unprinted: Vec<(EcoString, Span, usize)>,
    /// The numbered elements around the one being gathered, outermost first.
    links: Vec<Outer>,
    /// The patterns of the `+` lists around it.
    enums: Vec<Option<Pattern>>,
    /// The slide step, live region or animation around it.
    step: Option<&'static str>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Gather<'a> {
    /// The collection an element goes to.
    fn name(&self, node: &StyledNode) -> Option<EcoString> {
        match node.style.value(self.props, self.collect)? {
            Style::Str(name) => Some(name.clone()),
            _ => None,
        }
    }

    fn pattern(&self, node: &StyledNode) -> Option<Pattern> {
        match node.style.value(self.props, self.numbering)? {
            Style::Str(text) => Some(Pattern::parse(text)),
            _ => None,
        }
    }

    /// Finds the `#collected` of each name. `inside` says that the element
    /// is in content that is collected.
    fn points(&mut self, element: &Element, node: &StyledNode, inside: bool) {
        // Nothing in what is not shown is a place to print at.
        if self.stay.contains(&element.location) {
            return;
        }
        if is_collected(element) {
            let Some(Value::Str(name)) = element.field("name") else {
                return;
            };
            if self.has_slot(element) {
                self.point(name, element, inside, &[(element, node)]);
            }
            return;
        }
        let inside = inside || self.name(node).is_some();
        let children = children(element, node);
        let mut rest = &children[..];
        while let [(child, node), ..] = rest {
            if let Some((name, _)) = row(child) {
                let run = run(rest.iter().map(|(child, _)| Some(*child)));
                if !self.hidden.contains(&child.location)
                    && rest[..run].iter().any(|(cell, _)| self.has_slot(cell))
                {
                    self.point(name, child, inside, &rest[..run]);
                }
                rest = &rest[run..];
            } else {
                self.points(child, node, inside);
                rest = &rest[1..];
            }
        }
    }

    /// Whether an element of an entry shows what is collected there: a
    /// collection whose entries a stylesheet hides prints nothing.
    fn has_slot(&self, element: &Element) -> bool {
        !self.stay.contains(&element.location)
            && (is_slot(element)
                || element.fields.iter().any(|(_, value)| match value {
                    Value::Content(content) => elements(content).any(|child| self.has_slot(child)),
                    _ => false,
                }))
    }

    /// Prints the collection `name` at an element: a `#collected`, or the
    /// first cell of one in a grid.
    fn point(
        &mut self,
        name: &EcoString,
        element: &Element,
        inside: bool,
        entry: &[(&Element, &StyledNode)],
    ) {
        let (message, hint) = if inside {
            (
                eco_format!("`#collected(\"{name}\")` stands in content that is collected"),
                "print a collection outside what stylesheets collect",
            )
        } else if self.points.contains_key(name) {
            (
                eco_format!("the collection `{name}` is printed twice"),
                "print each collection once, or show only one of the two in this variant",
            )
        } else {
            let size = entry.iter().map(|(element, _)| size(element)).sum();
            self.points.insert(name.clone(), element.location);
            self.sizes.insert(element.location, (size, element.span));
            let changing = entry.iter().find_map(|(element, _)| self.changing(element));
            if let Some((what, span)) = changing {
                self.changing.insert(element.location);
                self.diagnostics.push(
                    Diagnostic::error(
                        span,
                        eco_format!("the body of a `collected` cannot hold {what}"),
                    )
                    .with_code("collect")
                    .with_hint(
                        "it would be copied for each entry; write it outside the collection",
                    ),
                );
            }
            return;
        };
        self.diagnostics.push(
            Diagnostic::error(element.span, message)
                .with_code("collect")
                .with_hint(hint),
        );
    }

    /// Gathers what an element holds, and the element itself where it is
    /// collected. `within` is the collection of the content around it.
    fn element(&mut self, element: &'a Element, node: &'a StyledNode, within: Option<&EcoString>) {
        // What an editor's ghost holds stays in it, and what the body of a
        // `#collected` holds is printed with each entry.
        if self.stay.contains(&element.location) || is_collected(element) || row(element).is_some()
        {
            return;
        }
        let step = self.step;
        if let Some(what) = steps(element) {
            self.step = Some(what);
        }
        self.inner(element, node, within);
        self.step = step;
    }

    fn inner(&mut self, element: &'a Element, node: &'a StyledNode, within: Option<&EcoString>) {
        let own = self
            .name(node)
            .filter(|name| Some(name) != within && self.check(element, name));
        if let Some(name) = &own {
            let point = self.points.get(name).copied();
            let printed = point.is_some() && !self.holds_steps(element);
            self.moved.insert((element.location, printed));
            if let Some(point) = point.filter(|_| printed) {
                let links = self.full();
                self.items.entry(point).or_default().push(Item {
                    element,
                    node,
                    links,
                });
            } else {
                if point.is_none() {
                    match self.unprinted.iter_mut().find(|(n, ..)| n == name) {
                        Some((.., more)) => *more += 1,
                        None => self.unprinted.push((name.clone(), element.span, 0)),
                    }
                }
                // Nothing in it is shown.
                return;
            }
        }
        let within = own.as_ref().or(within);
        let list = is_builtin(element, "enum");
        if list {
            self.enums.push(self.pattern(node));
        }
        let outer = self.outer(element, node);
        let numbered = outer.is_some();
        self.links.extend(outer);
        for (child, node) in children(element, node) {
            self.element(child, node, within);
        }
        if numbered {
            self.links.pop();
        }
        if list {
            self.enums.pop();
        }
    }

    /// Notes what is collected of the content that a space measures.
    fn measured(&mut self, element: &Element, node: &StyledNode) {
        for (child, node) in children(element, node) {
            self.measured_child(child, node);
        }
    }

    fn measured_child(&mut self, element: &Element, node: &StyledNode) {
        if self.name(node).is_some() {
            // One that a node of a template hides only part of is printed
            // too, and counted where it is written.
            if !self.moved.contains(&(element.location, true)) {
                self.moved.insert((element.location, false));
            }
        } else {
            self.measured(element, node);
        }
    }

    /// Whether an element can be moved to `name`: a block that stands for
    /// itself. Reports one that cannot.
    fn check(&mut self, element: &Element, name: &EcoString) -> bool {
        let part = element.name.namespace.is_none()
            && matches!(
                element.name.name.as_str(),
                "doc"
                    | "slide"
                    | "speaker"
                    | "cell"
                    | "list-item"
                    | "enum-item"
                    | "terms-item"
                    | "collected"
                    | ENTRY
                    | SLOT
                    | "live-rendering"
            );
        if (is_block(element) || element.kind == ElementKind::Float) && !part {
            // One that is a step itself is reported by what it holds.
            let Some(what) = self.step.filter(|_| steps(element).is_none()) else {
                return true;
            };
            self.diagnostics.push(
                Diagnostic::error(
                    element.span,
                    eco_format!("a `{}` in {what} cannot be collected", element.name),
                )
                .with_code("collect")
                .with_hint("it would leave that behind; show it where it is written"),
            );
            return false;
        }
        self.diagnostics.push(
            Diagnostic::error(
                element.span,
                eco_format!(
                    "a `{}` cannot be collected in `{name}`, as it is not a block of its own",
                    element.name
                ),
            )
            .with_code("collect")
            .with_hint("collect the block that holds it"),
        );
        false
    }

    /// Whether an element holds what changes on a slide or in the live
    /// view, which cannot be collected yet. Reports it.
    fn holds_steps(&mut self, element: &Element) -> bool {
        let Some((what, span)) = self.changing(element) else {
            return false;
        };
        self.diagnostics.push(
            Diagnostic::error(
                span,
                eco_format!("content that holds {what} cannot be collected"),
            )
            .with_code("collect")
            .with_hint("leave this out of what `collect` moves, or show it where it is written"),
        );
        true
    }

    /// What an element holds that changes on a slide or in the live view,
    /// and where.
    fn changing(&self, element: &Element) -> Option<(&'static str, Span)> {
        let what = match element.name.namespace {
            None if matches!(element.name.name.as_str(), "slide" | "speaker") => {
                Some("a slide or its speaker notes")
            }
            None if is_builtin(element, "pause") => Some("a slide step"),
            Some(_) if crate::runtime::is_dynamic(self.db, self.project, element) => {
                Some("a live element")
            }
            _ => steps(element),
        };
        if let Some(what) = what {
            return Some((what, element.span));
        }
        element.fields.iter().find_map(|(_, value)| match value {
            Value::Content(content) => elements(content).find_map(|child| self.changing(child)),
            _ => None,
        })
    }

    /// What an element adds to the number of what it holds: it is counted,
    /// and shows a number.
    fn outer(&self, element: &Element, node: &StyledNode) -> Option<Outer> {
        let item = is_builtin(element, "enum-item");
        let pattern = self
            .pattern(node)
            .or_else(|| self.enums.last().filter(|_| item)?.clone())
            .filter(Pattern::counts)?;
        let counted = item
            || crate::model::schema(self.db, self.project, &element.name)
                .is_some_and(|schema| schema.counter.is_some());
        counted.then(|| Outer {
            link: Link {
                location: element.location,
                element: element.name.clone(),
                pattern,
            },
            item,
        })
    }

    /// The number, in full, of the nearest numbered element around: its
    /// own, and before it those of the elements its counter is scoped to.
    /// One counted `within` another shows that one's number itself.
    fn full(&self) -> EcoVec<Link> {
        let mut out = Vec::new();
        let mut next = self.links.len().checked_sub(1);
        while let Some(i) = next {
            let Outer { link, item } = &self.links[i];
            out.push(link.clone());
            let counter = link.element.to_string();
            if self.within.iter().any(|d| d.counter == counter) {
                break;
            }
            next = self.links[..i].iter().rposition(|outer| {
                *item
                    || self
                        .scopes
                        .iter()
                        .any(|d| d.counter == counter && d.scope == outer.link.element)
            });
        }
        out.into_iter().rev().collect()
    }

    /// Leaves out the collections whose entries hold too much, as a list
    /// with a body is, and those that cannot be copied.
    fn limit(&mut self) {
        let mut left = MAX_ELEMENTS;
        let mut points: Vec<_> = self.points.iter().collect();
        points.sort_by_key(|(name, _)| *name);
        for (name, point) in points {
            if self.changing.contains(point) {
                self.items.remove(point);
                continue;
            }
            let (Some(items), Some(&(size, span))) = (self.items.get(point), self.sizes.get(point))
            else {
                continue;
            };
            let total = size.saturating_mul(grouped(items).len());
            if total <= left {
                left -= total;
                continue;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    span,
                    eco_format!(
                        "the entries of the collection `{name}` hold more than {MAX_ELEMENTS} \
                         elements"
                    ),
                )
                .with_code("collect")
                .with_hint("show less in each entry"),
            );
            self.items.remove(point);
        }
    }

    /// Warns, once for each name, at content that nothing prints.
    fn report_unprinted(&mut self) {
        for (name, span, more) in std::mem::take(&mut self.unprinted) {
            let others = match more {
                0 => EcoString::new(),
                1 => "; so is 1 more element".into(),
                n => eco_format!("; so are {n} more elements"),
            };
            self.diagnostics.push(
                Diagnostic::warning(
                    span,
                    eco_format!(
                        "this is collected in `{name}`, which nothing prints, so it is left \
                         out{others}"
                    ),
                )
                .with_code("collect-unprinted")
                .with_hint(eco_format!(
                    "write `#collected(\"{name}\")` where it is to be printed"
                )),
            );
        }
    }
}

/// Makes the trees with the collected content in its place.
struct Place<'a, 'p> {
    items: &'a HashMap<Location, Vec<Item<'a>>>,
    moved: &'a HashSet<(Location, bool)>,
    /// What stands where it is written ([`Gather::stay`]).
    stay: &'a HashSet<Location>,
    /// Whether the tree made is the one that is counted.
    counted: bool,
    numbered: EcoVec<Numbered>,
    /// Takes out what the nodes of the entries' template hide.
    hides: Select<'p>,
    /// The spaces of the document, and those of the entries, which are
    /// copies of spaces in the bodies of `#collected`s.
    spaces: &'a [Space],
    copied: Vec<Space>,
    /// The elements of those bodies with their copies.
    relocated: Vec<(Location, Location)>,
    /// Those of them that are printed, which what a space measures is not.
    copies: EcoVec<(Location, Location)>,
}

impl Place<'_, '_> {
    /// An element with what it holds in its place, or `None` where that is
    /// where it was. Whoever holds the element says whether it stays.
    fn element(&mut self, element: &Element, node: &StyledNode) -> Option<(Element, StyledNode)> {
        let mut fields = None;
        let mut edits = Edits::default();
        let mut body = StyledChildren::new(node);
        let mut parts = StyledChildren::new(node);
        for (key, value) in element.fields.iter() {
            let Value::Content(content) = value else {
                continue;
            };
            let new = if key == BODY {
                self.content(content, &mut body, &mut edits)
            } else {
                let Some(part) = Name::new(key).and_then(|name| parts.part(&name)) else {
                    continue;
                };
                let mut inner = Edits::default();
                let new = self.content(content, &mut StyledChildren::new(part), &mut inner);
                if new.is_some() {
                    edits.parts.insert(key.clone(), Some(inner.apply(part)));
                }
                new
            };
            if let Some(new) = new {
                fields
                    .get_or_insert_with(|| element.fields.clone())
                    .insert(key.clone(), Value::Content(new));
            }
        }
        let element = Element {
            fields: fields?,
            ..element.clone()
        };
        Some((element, edits.apply(node)))
    }

    /// Content with what it holds in its place, or `None` where that is
    /// where it was.
    fn content(
        &mut self,
        content: &Content,
        kids: &mut StyledChildren<'_>,
        edits: &mut Edits,
    ) -> Option<Content> {
        let nodes = content.nodes();
        let mut out: Option<Vec<Node>> = None;
        let mut removed = false;
        let mut end = 0;
        for (i, node) in nodes.iter().enumerate() {
            // A cell of an entry, printed with the first of its entry.
            if i < end && matches!(node, Node::Element(_)) {
                continue;
            }
            if let Node::Element(first) = node
                && row(first).is_some()
            {
                end = i + run(nodes[i..].iter().map(as_element));
                let cells: Vec<_> = nodes[i..end]
                    .iter()
                    .filter_map(as_element)
                    .filter_map(|cell| Some((cell, kids.element(cell)?)))
                    .collect();
                edits
                    .removed
                    .extend(cells.iter().map(|(cell, _)| cell.location));
                let (new, styled): (Vec<_>, Vec<_>) =
                    self.entries(first.location, &cells).into_iter().unzip();
                edits.inserted.insert(first.location, styled);
                removed = true;
                out.get_or_insert_with(|| nodes[..i].to_vec())
                    .extend(new.into_iter().map(Node::Element));
                continue;
            }
            let made = match node {
                Node::Element(child) => match kids.element(child) {
                    Some(styled) => self.child(child, styled),
                    None => Out::Same,
                },
                _ => Out::Same,
            };
            match made {
                Out::Same => {
                    if let Some(out) = &mut out {
                        out.push(node.clone());
                    }
                }
                Out::Removed => {
                    if let Node::Element(child) = node {
                        edits.removed.insert(child.location);
                    }
                    removed = true;
                    out.get_or_insert_with(|| nodes[..i].to_vec());
                }
                Out::Changed(changed) => {
                    let (element, styled) = *changed;
                    edits.replaced.insert(element.location, styled);
                    out.get_or_insert_with(|| nodes[..i].to_vec())
                        .push(Node::Element(element));
                }
            }
        }
        let out = out?;
        Some(if removed {
            tidy(out)
        } else {
            out.into_iter().collect()
        })
    }

    /// What stands in the place of an element.
    fn child(&mut self, element: &Element, node: &StyledNode) -> Out {
        if is_collected(element) && !self.stay.contains(&element.location) {
            let entry = match element.field(BODY) {
                Some(Value::Content(body)) => elements(body).zip(&node.children).collect(),
                _ => Vec::new(),
            };
            let (new, styled): (Vec<_>, Vec<_>) =
                self.entries(element.location, &entry).into_iter().unzip();
            if new.is_empty() {
                return Out::Removed;
            }
            let mut element = element.clone();
            let body = new.into_iter().map(Node::Element).collect();
            element.fields.insert(BODY.into(), Value::Content(body));
            let node = StyledNode {
                children: styled.into_iter().collect(),
                ..node.clone()
            };
            return Out::Changed(Box::new((element, node)));
        }
        if self.moved.contains(&(element.location, false))
            || (!self.counted && self.moved.contains(&(element.location, true)))
        {
            return Out::Removed;
        }
        match self.element(element, node) {
            None => Out::Same,
            // What the document model made to hold content goes when nothing
            // is left in it, as elsewhere in Select.
            Some((new, _)) if made(&new) && is_empty(&new.fields) => Out::Removed,
            Some(new) => Out::Changed(Box::new(new)),
        }
    }

    /// The entries of the collection printed at `point`, each a copy of
    /// `entry`: one for each numbered element that holds what is collected,
    /// where the first of it stands, and one for each run of content in no
    /// numbered element.
    fn entries(
        &mut self,
        point: Location,
        entry: &[(&Element, &StyledNode)],
    ) -> Vec<(Element, StyledNode)> {
        let Some(items) = self.items.get(&point) else {
            return Vec::new();
        };
        let entries = grouped(items);
        let hides = entry.iter().any(|(_, node)| withholds(node));
        let mut out = Vec::with_capacity(entries.len() * entry.len());
        for (of, links, items) in entries {
            // The counted tree holds what is collected where it is written.
            let content = if self.counted { Vec::new() } else { items }
                .into_iter()
                .map(|item| {
                    self.element(item.element, item.node)
                        .unwrap_or_else(|| (item.element.clone(), item.node.clone()))
                })
                .collect();
            let start = out.len();
            let mut copy = Copy {
                of,
                content,
                values: Vec::new(),
                relocated: Vec::new(),
            };
            let done: HashSet<_> = copy.content.iter().map(|(e, _)| e.location).collect();
            for (element, node) in entry {
                let (mut element, mut node) = (copy.element(element), copy.node(node));
                if links.is_empty() && is_builtin(&element, ENTRY) {
                    element.fields.remove(HEADER);
                    node.children
                        .retain(|child| !matches!(&child.name, NodeName::Part(_)));
                }
                if element.fields.remove(POINT).is_some() {
                    node.children.retain(
                        |child| !matches!(&child.name, NodeName::Part(name) if name.as_str() == POINT),
                    );
                }
                if hides && let Out::Changed(changed) = self.hides.entry(&element, &node, &done) {
                    (element, node) = *changed;
                }
                out.push((element, node));
            }
            if !self.counted {
                let printed = copy.relocated.iter().copied();
                if hides {
                    let mut shown = HashSet::new();
                    for (_, node) in &out[start..] {
                        locations(node, &mut shown);
                    }
                    self.copies
                        .extend(printed.filter(|(_, new)| shown.contains(new)));
                } else {
                    self.copies.extend(printed);
                }
                let start = self.copied.len();
                copy.spaces(self.spaces, &mut self.copied);
                for space in &mut self.copied[start..] {
                    match &mut space.measure {
                        Some(Measure::Element(element, node)) if withholds(node) => {
                            let out = self.hides.entry(element, node, &done);
                            if let Out::Changed(changed) = out {
                                (*element, *node) = *changed;
                            }
                        }
                        Some(Measure::Part(content, node)) if withholds(node) => {
                            let new = self.hides.entry_part(content, node, &done);
                            if let Some(new) = new {
                                (*content, *node) = new;
                            }
                        }
                        _ => {}
                    }
                }
                self.relocated.append(&mut copy.relocated);
            }
            if !self.counted && !links.is_empty() {
                let numbered = |location| Numbered {
                    location,
                    links: links.clone(),
                };
                self.numbered.extend(copy.values.into_iter().map(numbered));
            }
        }
        out
    }
}

/// Whether the template of an element, or of one in it, hides a node.
fn withholds(node: &StyledNode) -> bool {
    let mut own = [&node.template, &node.trailer].into_iter().flatten();
    own.any(|expansion| expansion.withheld.is_some()) || node.children.iter().any(withholds)
}

/// The locations of the elements of a styled tree.
fn locations(node: &StyledNode, out: &mut HashSet<Location>) {
    out.insert(node.location);
    for child in &node.children {
        locations(child, out);
    }
}

/// Copies an entry, with everything in it, for the numbered element or the
/// content at `of`: the same in every variant and format, so that the
/// entries of a numbering group's variants pair.
struct Copy {
    of: Location,
    /// What is collected in the entry, which takes the place of its slot.
    content: Vec<(Element, StyledNode)>,
    /// The elements copied that show something of the numbered element.
    values: Vec<Location>,
    /// Each element copied, with its copy.
    relocated: Vec<(Location, Location)>,
}

impl Copy {
    fn locate(&self, location: Location) -> Location {
        derived(derived(location, self.of.source.0), self.of.instance)
    }

    fn element(&mut self, element: &Element) -> Element {
        let mut out = element.clone();
        out.location = self.locate(element.location);
        self.relocated.push((element.location, out.location));
        if is_value(element) {
            self.values.push(out.location);
        }
        for (key, value) in element.fields.iter() {
            let Value::Content(content) = value else {
                continue;
            };
            let content = self.nodes(content);
            out.fields.insert(key.clone(), Value::Content(content));
        }
        out
    }

    fn nodes(&mut self, content: &Content) -> Content {
        let mut nodes = Vec::with_capacity(content.nodes().len());
        for node in content.nodes() {
            match node {
                Node::Element(child) if is_slot(child) => {
                    let content = self.content.iter();
                    nodes.extend(content.map(|(e, _)| Node::Element(e.clone())));
                }
                Node::Element(child) => nodes.push(Node::Element(self.element(child))),
                other => nodes.push(other.clone()),
            }
        }
        nodes.into_iter().collect()
    }

    /// Gives the copies the spaces that the elements copied are, with what
    /// those measure copied too.
    fn spaces(&mut self, spaces: &[Space], out: &mut Vec<Space>) {
        if spaces.is_empty() {
            return;
        }
        // What is measured stands in no slot.
        self.content = Vec::new();
        let mut done = HashSet::new();
        let mut next = 0;
        while let Some(&(old, new)) = self.relocated.get(next) {
            next += 1;
            if !done.insert(old) {
                continue;
            }
            for space in spaces.iter().filter(|space| space.location == old) {
                let measure = match &space.measure {
                    Some(Measure::Element(element, node)) => {
                        Some(Measure::Element(self.element(element), self.node(node)))
                    }
                    Some(Measure::Part(content, node)) => {
                        Some(Measure::Part(self.nodes(content), self.node(node)))
                    }
                    Some(Measure::Node(measured)) => Some(Measure::Node(Box::new(MeasuredNode {
                        element: self.element(&measured.element),
                        node: self.node(&measured.node),
                        ..(**measured).clone()
                    }))),
                    None => None,
                };
                out.push(Space {
                    location: new,
                    measure,
                    ..space.clone()
                });
            }
        }
    }

    fn node(&self, node: &StyledNode) -> StyledNode {
        let mut children = Vec::with_capacity(node.children.len());
        for child in &node.children {
            if matches!(&child.name, NodeName::Element(name)
                if name.namespace.is_none() && name.name.as_str() == SLOT)
            {
                children.extend(self.content.iter().map(|(_, node)| node.clone()));
            } else {
                children.push(self.node(child));
            }
        }
        StyledNode {
            location: self.locate(node.location),
            children: children.into_iter().collect(),
            ..node.clone()
        }
    }
}

/// What an element makes of all it holds that changes on a slide or in the
/// live view.
fn steps(element: &Element) -> Option<&'static str> {
    let named = |names: &[&str]| {
        element.name.namespace.is_none() && names.contains(&element.name.name.as_str())
    };
    if named(&["only", "uncover", "alert"]) || element.field("steps").is_some() {
        Some("a slide step")
    } else if named(&["live", "live-rendering"]) {
        Some("a live region")
    } else if named(&["animate"]) {
        Some("an animation")
    } else {
        None
    }
}

/// Whether an element is the built-in element of a name.
fn is_builtin(element: &Element, name: &str) -> bool {
    crate::model::is_builtin_named(element, name)
}
