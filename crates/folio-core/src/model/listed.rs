//! Lists of instances with a body (SPEC §4.5, D-1328-1):
//! `#list-of(question)[| #counter() | #field("marks") | |]` sets its body
//! once for each instance of the element, with what `counter()`, `term()`
//! and `field(..)` show taken from that instance.
//!
//! The document model makes the entries, before it locates the tree: a
//! copy of the structured body for each instance of the document, in
//! document order. Written directly in a grid's body, the entries take the
//! list's place, so their cells are the grid's own; elsewhere they are the
//! list's body. Each block of an entry records its instance in the field
//! [`LIST_ENTRY`], by which Select leaves out the entries of instances the
//! variant does not show ([`unlisted`]), and each [`LIST_VALUE`] element
//! its instance, which Resolve reads its text from.
//!
//! An instance is named by its element and its number in document order
//! among the instances written outside the bodies of such lists, as the
//! locations of the tree are not known yet; [`instances`] finds it again.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, eco_format};
use folio_component::{BODY, Location, QualifiedName};
use folio_syntax::Span;

use super::tree::{is_builtin_named, is_model_made, origins};
use crate::db::Db;
use crate::diag::{self, Diagnostic};
use crate::eval::{Array, Content, Element, Node, Value};
use crate::locate::{Frame, Origin};

/// The name of the inline element that `counter()`, `term()` and
/// `field(..)` make in the body of a `list-of`.
pub(crate) const LIST_VALUE: &str = "list-value";

/// The arguments of `field(..)` that give the word for a number, by the
/// form that agrees with it (D-2257-1).
pub(crate) const WORD_FORMS: [&str; 3] = ["one", "few", "many"];

/// The field that the document model gives each block of an entry: its
/// instance, as an array of the element's name and the instance's number.
/// No schema declares it, so nothing that reads elements by their schema
/// sees it.
pub(crate) const LIST_ENTRY: &str = "list-entry";

/// The most that the entries of a document's outlines, lists and
/// collections hold together, in bytes as placed content counts them
/// ([`Content::placed_size`]): the stages after evaluation make them, so
/// that a long heading or body listed many times stops with an error, as
/// evaluation's limits stop a script (SPEC §4.4, D-1803-1).
const MAX_ENTRIES: u64 = 16 * 1024 * 1024;

/// What the entries of a document's outlines, lists and collections hold
/// so far, against [`MAX_ENTRIES`]. The document model makes the entries of
/// lists with a body, Select those of collections and Resolve those of
/// outlines and other lists, each counting on from the one before it.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Hash)]
pub(crate) struct EntrySize(u64);

impl EntrySize {
    /// Counts `bytes` more; `false`, once they are too many.
    pub(crate) fn add(&mut self, bytes: u64) -> bool {
        self.0 = self.0.saturating_add(bytes);
        self.0 <= MAX_ENTRIES
    }
}

/// The error at the entries that reach [`MAX_ENTRIES`].
pub(crate) fn too_long(span: Span) -> Diagnostic {
    Diagnostic::error(
        span,
        eco_format!(
            "the entries of the document's outlines, lists and collections hold more than {} MiB",
            MAX_ENTRIES / (1024 * 1024)
        ),
    )
    .with_code("entries-too-long")
    .with_hint("list fewer elements, or show less in each entry")
}

/// Whether an element is a `list-of` with a body.
pub(crate) fn is_listing(element: &Element) -> bool {
    is_builtin_named(element, "list-of") && matches!(element.field(BODY), Some(Value::Content(_)))
}

/// The instance a [`LIST_VALUE`] element shows: the element's qualified
/// name and the instance's number.
pub(crate) fn value_instance(element: &Element) -> Option<(EcoString, usize)> {
    instance_of(element.field("target")?, element.field("instance")?)
}

fn instance_of(target: &Value, number: &Value) -> Option<(EcoString, usize)> {
    match (target, number) {
        (Value::Str(target), Value::Int(n)) => Some((target.clone(), usize::try_from(*n).ok()?)),
        _ => None,
    }
}

/// The instance of the entry an element is a block of, if it is one.
fn entry_instance(element: &Element) -> Option<(EcoString, usize)> {
    match element.field(LIST_ENTRY)? {
        Value::Array(items) => instance_of(items.first()?, items.get(1)?),
        _ => None,
    }
}

/// Whether an element is a block of an entry of a list.
pub(crate) fn is_entry(element: &Element) -> bool {
    element.field(LIST_ENTRY).is_some()
}

/// The elements of an element's content fields, in the order of its
/// fields.
fn children(element: &Element) -> impl Iterator<Item = &Element> {
    element
        .fields
        .iter()
        .filter_map(|(_, value)| match value {
            Value::Content(content) => Some(content),
            _ => None,
        })
        .flat_map(|content| content.nodes())
        .filter_map(|node| match node {
            Node::Element(child) => Some(child),
            _ => None,
        })
}

/// The instances of the elements `wanted` in a located document tree, by
/// the element's name, each in the order that numbers them.
pub(crate) fn instances<'a>(
    root: &'a Element,
    wanted: &HashSet<EcoString>,
) -> HashMap<EcoString, Vec<&'a Element>> {
    fn walk<'a>(
        element: &'a Element,
        wanted: &HashMap<QualifiedName, EcoString>,
        out: &mut HashMap<EcoString, Vec<&'a Element>>,
    ) {
        if is_entry(element) {
            return;
        }
        if let Some(name) = wanted.get(&element.name) {
            out.entry(name.clone()).or_default().push(element);
        }
        for child in children(element) {
            walk(child, wanted, out);
        }
    }
    let wanted = wanted
        .iter()
        .filter_map(|name| Some((QualifiedName::new(name)?, name.clone())))
        .collect();
    let mut out = HashMap::new();
    walk(root, &wanted, &mut out);
    out
}

/// The blocks of the entries whose instance is not `shown`, which Select
/// leaves out.
pub(crate) fn unlisted(root: &Element, shown: &HashSet<Location>) -> HashSet<Location> {
    fn entries(element: &Element, out: &mut Vec<(Location, (EcoString, usize))>) {
        if let Some(instance) = entry_instance(element) {
            out.push((element.location, instance));
            return;
        }
        for child in children(element) {
            entries(child, out);
        }
    }
    let mut found = Vec::new();
    entries(root, &mut found);
    let wanted = found.iter().map(|(_, (name, _))| name.clone()).collect();
    let instances = instances(root, &wanted);
    found
        .into_iter()
        .filter(|(_, (name, n))| {
            !instances
                .get(name)
                .and_then(|list| list.get(*n))
                .is_some_and(|instance| shown.contains(&instance.location))
        })
        .map(|(location, _)| location)
        .collect()
}

/// Makes the entries of the lists with a body in a document tree not yet
/// located, and gives what they hold. Where that is too much, it reports
/// the list that reaches the limit, and leaves every list empty.
pub(super) fn expand(db: &dyn Db, root: &mut Element) -> EntrySize {
    // The names listed, so that only their instances are counted.
    fn targets(element: &Element, out: &mut HashMap<QualifiedName, Vec<u64>>) {
        if is_listing(element) {
            if let Some(Value::Str(name)) = element.field("target")
                && let Some(name) = QualifiedName::new(name)
            {
                out.entry(name).or_default();
            }
            return;
        }
        children(element).for_each(|child| targets(child, out));
    }
    // What tells an instance from the others whatever its number, so that
    // its entry keeps its identity when an instance is added before it, and
    // pairs across variants.
    fn count(element: &Element, outer: Origin, out: &mut HashMap<QualifiedName, Vec<u64>>) {
        if is_listing(element) {
            return;
        }
        let (own, inner) = origins(element, outer);
        if let Some(keys) = out.get_mut(&element.name) {
            let frame = Frame::Call { span: element.span };
            keys.push(own.within(frame).key());
        }
        children(element).for_each(|child| count(child, inner, out));
    }
    let mut instances = HashMap::new();
    targets(root, &mut instances);
    count(root, Origin::ROOT, &mut instances);
    let mut expand = Expand {
        db,
        instances,
        size: EntrySize::default(),
        failed: false,
    };
    let mut new = expand.element(root);
    if expand.failed {
        // Again, now that no list has entries.
        expand.size = EntrySize::default();
        new = expand.element(root);
    }
    if let Some(new) = new {
        *root = new;
    }
    expand.size
}

struct Expand<'a> {
    db: &'a dyn Db,
    /// The key of each instance of the elements listed, in document order.
    instances: HashMap<QualifiedName, Vec<u64>>,
    /// What the entries made so far hold.
    size: EntrySize,
    /// Whether that was too much, so that no more are made.
    failed: bool,
}

impl Expand<'_> {
    /// An element with the lists in it made, or `None` if it holds none.
    fn element(&mut self, element: &Element) -> Option<Element> {
        if is_listing(element) {
            let mut element = element.clone();
            let body = self.entries(&element);
            element.fields.insert(BODY.into(), Value::Content(body));
            return Some(element);
        }
        let grid = is_builtin_named(element, "grid");
        let mut fields = None;
        for (key, value) in element.fields.iter() {
            let Value::Content(content) = value else {
                continue;
            };
            if let Some(new) = self.content(content, grid) {
                fields
                    .get_or_insert_with(|| element.fields.clone())
                    .insert(key.clone(), Value::Content(new));
            }
        }
        Some(Element {
            fields: fields?,
            ..element.clone()
        })
    }

    fn content(&mut self, content: &Content, grid: bool) -> Option<Content> {
        let nodes = content.nodes();
        let mut out: Option<Vec<Node>> = None;
        for (i, node) in nodes.iter().enumerate() {
            let new: Option<Vec<Node>> = match node {
                Node::Element(child) if grid && is_listing(child) => {
                    Some(self.entries(child).nodes().to_vec())
                }
                // The cells of its entry, which Select copies.
                Node::Element(child)
                    if grid && let Some(rows) = super::collected::rows(self.db, child) =>
                {
                    let rows: Content = rows.into_iter().collect();
                    let new = self.content(&rows, false).unwrap_or(rows);
                    Some(new.nodes().to_vec())
                }
                Node::Element(child) => self.element(child).map(|new| vec![Node::Element(new)]),
                _ => None,
            };
            match (new, &mut out) {
                (Some(new), out) => out.get_or_insert_with(|| nodes[..i].to_vec()).extend(new),
                (None, Some(out)) => out.push(node.clone()),
                (None, None) => {}
            }
        }
        Some(out?.into_iter().collect())
    }

    /// The entries of a list: its body for each instance.
    fn entries(&mut self, list: &Element) -> Content {
        let (Some(Value::Str(target)), Some(Value::Content(body))) =
            (list.field("target"), list.field(BODY))
        else {
            return Content::new();
        };
        if self.failed {
            return Content::new();
        }
        let nested = body.nodes().iter().find_map(|node| match node {
            Node::Element(child) => nested_listing(child),
            _ => None,
        });
        if let Some(span) = nested {
            diag::report(
                self.db,
                Diagnostic::error(span, "a `list-of` with a body cannot hold another")
                    .with_hint("write the lists one after the other"),
            );
            return Content::new();
        }
        let keys = QualifiedName::new(target)
            .and_then(|name| self.instances.get(&name))
            .cloned()
            .unwrap_or_default();
        let total = body.placed_size().saturating_mul(keys.len() as u64);
        if !self.size.add(total) {
            diag::report(self.db, too_long(list.span));
            self.failed = true;
            return Content::new();
        }
        // Scoped rules apply to the element they stand in, once.
        let mut out: Vec<Node> = body
            .nodes()
            .iter()
            .filter(|node| matches!(node, Node::Rule(_)))
            .cloned()
            .collect();
        for (n, key) in keys.iter().enumerate() {
            let number = Value::Int(i64::try_from(n).unwrap_or(i64::MAX));
            let origin = Origin::ROOT.within(Frame::Iteration {
                span: list.span,
                index: *key,
                item: *key,
            });
            let entry = Entry {
                target,
                number: &number,
                origin: list.origin.nested(origin),
            };
            for node in body.nodes() {
                if let Node::Element(block) = node {
                    let mut block = entry.copy(block, true);
                    let instance: Array = [Value::Str(target.clone()), number.clone()]
                        .into_iter()
                        .collect();
                    block
                        .fields
                        .insert(LIST_ENTRY.into(), Value::Array(instance));
                    out.push(Node::Element(block));
                }
            }
        }
        out.into_iter().collect()
    }
}

/// The span of the first list with a body that an element is or holds.
fn nested_listing(element: &Element) -> Option<Span> {
    if is_listing(element) {
        return Some(element.span);
    }
    children(element).find_map(nested_listing)
}

/// An entry being copied from a list's body.
struct Entry<'a> {
    target: &'a EcoString,
    number: &'a Value,
    origin: Origin,
}

impl Entry<'_> {
    /// A copy of an element of the body. `outer` says that no evaluated
    /// element of the entry is around it, so that it takes the entry's
    /// origin, which those inside it nest in as the tree is located.
    fn copy(&self, element: &Element, outer: bool) -> Element {
        let mut element = element.clone();
        // What the model makes passes the origin around it on.
        let made = is_model_made(&element);
        if outer && !made {
            element.origin = self.origin.nested(element.origin);
        }
        if is_builtin_named(&element, LIST_VALUE) {
            element
                .fields
                .insert("target".into(), Value::Str(self.target.clone()));
            element
                .fields
                .insert("instance".into(), self.number.clone());
        }
        let keys: Vec<EcoString> = element
            .fields
            .iter()
            .filter(|(_, value)| matches!(value, Value::Content(_)))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            element.fields.update(&key, false, |value| {
                if let Value::Content(content) = value
                    && content
                        .nodes()
                        .iter()
                        .any(|node| matches!(node, Node::Element(_)))
                {
                    for child in content.elements_mut() {
                        *child = self.copy(child, outer && made);
                    }
                }
            });
        }
        element
    }
}
