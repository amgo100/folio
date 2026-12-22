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

use super::select::{Edits, Measure, Out, Select, Selection, is_block, is_empty, made, tidy};
use crate::db::{Build, Db, Project};
use crate::diag::Diagnostic;
use crate::eval::{Content, Element, Node, Value};
use crate::locate::{StyledChildren, derived};
use crate::model::collected::{ENTRY, HEADER, is_collected, is_full_number};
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
    /// The element in the entry's header that shows the number.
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
/// printed. `root` is the `doc` element it was selected from.
pub(super) fn collect(
    point: &Point<'_>,
    props: &Properties,
    root: &Element,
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
        points: HashMap::new(),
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
    let printed = place.element(&shown, &node);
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

/// The elements of content.
fn elements(content: &Content) -> impl Iterator<Item = &Element> {
    content.nodes().iter().filter_map(|node| match node {
        Node::Element(element) => Some(element),
        _ => None,
    })
}

/// The children of an element with their styled nodes, those in its parts
/// after its body's.
fn children<'a>(element: &'a Element, node: &'a StyledNode) -> Vec<(&'a Element, &'a StyledNode)> {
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
    /// The `#collected` that prints each name, and whether it does: one
    /// in content that is itself collected is an error, and prints nothing.
    points: HashMap<EcoString, Location>,
    /// What each `#collected` prints, by its location, in document order.
    items: HashMap<Location, Vec<Item<'a>>>,
    /// The elements that are not shown where they are written, and whether
    /// each is printed elsewhere.
    moved: HashSet<(Location, bool)>,
    /// The first element of each name that nothing prints, and how many
    /// more there are.
    unprinted: Vec<(EcoString, folio_syntax::Span, usize)>,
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
            // Nor is one whose entries a stylesheet hides.
            let entry = match element.field(BODY) {
                Some(Value::Content(body)) => elements(body).next(),
                _ => None,
            };
            if entry.is_none_or(|entry| self.stay.contains(&entry.location)) {
                return;
            }
            // Nor one whose entries' template places nothing they print, not
            // even in a node it hides (§5.3).
            let template = node.children.first().and_then(|n| n.template.as_ref());
            if template.is_some_and(|template| {
                let withheld = template.withheld.iter();
                let mut held = withheld.flat_map(|w| {
                    let replaced = w.replaced.iter().map(|(placement, _)| placement);
                    replaced.chain(&w.held).map(|(name, _)| name)
                });
                template.placed().is_some_and(|placed| {
                    !placed.iter().any(|name| name.as_str() == BODY)
                        && !held.any(|name| name.as_str() == BODY)
                })
            }) {
                return;
            }
            let problem = if inside {
                Some((
                    eco_format!("`#collected(\"{name}\")` stands in content that is collected"),
                    "print a collection outside what stylesheets collect",
                ))
            } else if self.points.contains_key(name) {
                Some((
                    eco_format!("the collection `{name}` is printed twice"),
                    "print each collection once, or show only one of the two in this variant",
                ))
            } else {
                None
            };
            match problem {
                Some((message, hint)) => self.diagnostics.push(
                    Diagnostic::error(element.span, message)
                        .with_code("collect")
                        .with_hint(hint),
                ),
                None => {
                    self.points.insert(name.clone(), element.location);
                }
            }
            return;
        }
        let inside = inside || self.name(node).is_some();
        for (child, node) in children(element, node) {
            self.points(child, node, inside);
        }
    }

    /// Gathers what an element holds, and the element itself where it is
    /// collected. `within` is the collection of the content around it.
    fn element(&mut self, element: &'a Element, node: &'a StyledNode, within: Option<&EcoString>) {
        // What an editor's ghost holds stays in it.
        if self.stay.contains(&element.location) {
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
            self.diagnostics.push(
                Diagnostic::error(
                    element.span,
                    eco_format!("content that holds {what} cannot be collected"),
                )
                .with_code("collect")
                .with_hint(
                    "leave this out of what `collect` moves, or show it where it is written",
                ),
            );
            return true;
        }
        element.fields.iter().any(|(_, value)| match value {
            Value::Content(content) => elements(content).any(|child| self.holds_steps(child)),
            _ => false,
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
        for (i, node) in nodes.iter().enumerate() {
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
            return match self.entries(element, node) {
                Some(entries) => Out::Changed(Box::new(entries)),
                None => Out::Removed,
            };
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

    /// A `#collected` with its entries: one for each numbered element that
    /// holds what it prints, where the first of it stands, and one for each
    /// run of content in no numbered element. `None` where it prints
    /// nothing.
    fn entries(&mut self, element: &Element, node: &StyledNode) -> Option<(Element, StyledNode)> {
        let items = self.items.get(&element.location)?;
        let Some(Value::Content(body)) = element.field(BODY) else {
            return None;
        };
        let entry = elements(body).next()?;
        let entry_node = node.children.first()?;
        // The entries, each with the location that tells it apart: that of
        // its numbered element, or of its first piece of content.
        let mut entries: Vec<(Location, &EcoVec<Link>, Vec<&Item<'_>>)> = Vec::new();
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
        let mut nodes = Vec::with_capacity(entries.len());
        let mut styled = Vec::with_capacity(entries.len());
        for (of, links, items) in entries {
            let (mut entry, mut entry_node) = copy(entry, entry_node, of);
            if links.is_empty() {
                entry.fields.remove(HEADER);
                entry_node
                    .children
                    .retain(|child| !matches!(&child.name, NodeName::Part(_)));
            } else if !self.counted
                && let Some(Value::Content(header)) = entry.field(HEADER)
                && let Some(number) = elements(header).find(|e| is_full_number(e))
            {
                self.numbered.push(Numbered {
                    location: number.location,
                    links: links.clone(),
                });
            }
            if !self.counted {
                let mut content = Vec::with_capacity(items.len());
                for item in items {
                    let (element, node) = self
                        .element(item.element, item.node)
                        .unwrap_or_else(|| (item.element.clone(), item.node.clone()));
                    content.push(Node::Element(element));
                    entry_node.children.push(node);
                }
                entry
                    .fields
                    .insert(BODY.into(), Value::Content(content.into_iter().collect()));
            }
            let (entry, entry_node) = self.hides.entry(entry, entry_node);
            nodes.push(Node::Element(entry));
            styled.push(entry_node);
        }
        let mut element = element.clone();
        element
            .fields
            .insert(BODY.into(), Value::Content(nodes.into_iter().collect()));
        let node = StyledNode {
            children: styled.into_iter().collect(),
            ..node.clone()
        };
        Some((element, node))
    }
}

/// A copy of an entry, with everything in it, for the numbered element or
/// the content at `of`: the same in every variant and format, so that the
/// entries of a numbering group's variants pair.
fn copy(element: &Element, node: &StyledNode, of: Location) -> (Element, StyledNode) {
    fn locate(location: Location, of: Location) -> Location {
        derived(derived(location, of.source.0), of.instance)
    }
    fn element_at(element: &Element, of: Location) -> Element {
        let mut element = element.clone();
        element.location = locate(element.location, of);
        let keys: Vec<EcoString> = element
            .fields
            .iter()
            .filter(|(_, value)| matches!(value, Value::Content(_)))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            element.fields.update(&key, false, |value| {
                if let Value::Content(content) = value {
                    for child in content.elements_mut() {
                        *child = element_at(child, of);
                    }
                }
            });
        }
        element
    }
    fn node_at(node: &StyledNode, of: Location) -> StyledNode {
        StyledNode {
            location: locate(node.location, of),
            children: node
                .children
                .iter()
                .map(|child| node_at(child, of))
                .collect(),
            ..node.clone()
        }
    }
    (element_at(element, of), node_at(node, of))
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
