//! Content collected at a named point (SPEC §6.2, D-1335-1):
//! `#collected("schemes")` prints the elements whose computed `collect` is
//! `"schemes"`, an entry for each question or part they are written in.
//!
//! What is collected is known only once the document is styled, so the
//! document model gives each `#collected` one entry, which is styled with
//! the document, and Select copies it for each entry the variant prints
//! ([`crate::variants::collect`]).

use ecow::EcoString;
use folio_component::{BODY, ElementKind, Location, QualifiedName};
use folio_syntax::Span;

use crate::db::Db;
use crate::diag::{self, Diagnostic};
use crate::eval::{Array, Content, Dict, Element, Node, Value};
use crate::locate::Origin;

use super::listed::{LIST_VALUE, is_listing};
use super::tree::is_builtin_named;

/// The name of the element that prints a collection.
pub(crate) const COLLECTED: &str = "collected";

/// The name of the element that holds an entry of a collection. Only the
/// document model makes it.
pub(crate) const ENTRY: &str = "collected-entry";

/// The part of an entry that holds the word and full number of the element
/// its content is written in.
pub(crate) const HEADER: &str = "header";

/// What the element in an entry's header shows: the word and the full
/// number, *Question 3(b)(ii)*.
pub(crate) const FULL: &str = "term-full-number";

/// What `full-number()` shows in the body of a `#collected`: the full number
/// alone, *3(b)(ii)*.
pub(crate) const FULL_NUMBER: &str = "full-number";

/// The name of the element that stands for what is collected in an entry,
/// which `slot()` makes and Select replaces.
pub(crate) const SLOT: &str = "collected-slot";

/// The field that the document model gives each cell of the entry of a
/// `#collected` written directly in a grid's body, which the cells take the
/// place of: the collection's name and the cell's index in the entry, as an
/// array. No schema declares it.
const ROW: &str = "collected-row";

/// The part of the first cell of such an entry that stands for the
/// `#collected` itself, without its body: what stylesheets give it says
/// whether the entries are printed. Select takes it out.
pub(crate) const POINT: &str = "collected-point";

/// Whether an element prints a collection.
pub(crate) fn is_collected(element: &Element) -> bool {
    is_builtin_named(element, COLLECTED)
}

/// Whether an element stands for what is collected in an entry.
pub(crate) fn is_slot(element: &Element) -> bool {
    is_builtin_named(element, SLOT)
}

/// Whether an element shows something of an entry's numbered element.
pub(crate) fn is_value(element: &Element) -> bool {
    is_builtin_named(element, LIST_VALUE)
}

/// Whether an element shows the full number of an entry, and if so, whether
/// after its word.
pub(crate) fn full_number(element: &Element) -> Option<bool> {
    match element.field("show") {
        Some(Value::Str(show)) if is_value(element) => match show.as_str() {
            FULL => Some(true),
            FULL_NUMBER => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// The collection that a cell of a grid is of the entry of, and its index
/// in the entry.
pub(crate) fn row(element: &Element) -> Option<(&EcoString, i64)> {
    match element.field(ROW)? {
        Value::Array(items) => match (items.first()?, items.get(1)?) {
            (Value::Str(name), Value::Int(index)) => Some((name, *index)),
            _ => None,
        },
        _ => None,
    }
}

/// How many times content prints what is collected, or `None` where it
/// holds another `#collected`.
fn slots(content: &Content) -> Option<usize> {
    let mut count: usize = 0;
    for node in content.nodes() {
        let Node::Element(element) = node else {
            continue;
        };
        if is_collected(element) {
            return None;
        }
        count += usize::from(is_slot(element));
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                // A list sets its body once for each instance.
                let times = if is_listing(element) { 2 } else { 1 };
                count += slots(content)? * times;
            }
        }
    }
    Some(count)
}

/// Where the first label in content stands.
fn labelled(content: &Content) -> Option<Span> {
    content.nodes().iter().find_map(|node| {
        let Node::Element(element) = node else {
            return None;
        };
        element.label.as_ref().map(|_| element.span).or_else(|| {
            element.fields.iter().find_map(|(_, value)| match value {
                Value::Content(content) => labelled(content),
                Value::Math(formula) => formula.labels().next().map(|label| label.span),
                _ => None,
            })
        })
    })
}

/// What is wrong with the body of a `#collected`, if anything, and where:
/// in all of it for `None`.
fn problem(body: &Content) -> Option<(Option<Span>, &'static str)> {
    if let Some(span) = labelled(body) {
        return Some((
            Some(span),
            "the body of a `collected` is set for every entry, so a label in it would name more \
             than one element",
        ));
    }
    let message = match slots(body) {
        None => Some("the body of a `collected` cannot hold another collection"),
        Some(0) => Some(
            "the body of `collected` has no `#slot()`, so what is collected would not be printed",
        ),
        Some(1) => None,
        Some(_) => Some(
            "the body of `collected` prints its `#slot()` more than once, and content is printed \
             once",
        ),
    }?;
    Some((None, message))
}

/// The entry of a `#collected` with a body written directly in a grid's
/// body, whose place its cells take; `None` for any other.
pub(super) fn rows(db: &dyn Db, element: &Element) -> Option<Vec<Node>> {
    let (Some(Value::Str(name)), Some(Value::Content(body))) =
        (element.field("name"), element.field(BODY))
    else {
        return None;
    };
    let [Node::Element(entry)] = body.nodes() else {
        return None;
    };
    let Some(Value::Content(body)) = entry.field(BODY).filter(|_| is_collected(element)) else {
        return None;
    };
    // The entry of one without a body stays in one cell.
    if entry.field(HEADER).is_some() {
        return None;
    }
    let mut point = element.clone();
    point.fields.remove(BODY);
    let mut point = Some(Content::node(Node::Element(point)));
    let mut index = 0;
    let cells = body.nodes().iter().filter_map(|node| match node {
        // Its entries would be cells of the grid, in the entry's rows.
        Node::Element(list) if is_listing(list) => {
            diag::report(
                db,
                Diagnostic::error(
                    list.span,
                    "a `list-of` cannot add rows to those of a `collected`",
                )
                .with_hint("write the list in a cell"),
            );
            None
        }
        Node::Element(cell) => {
            let mut cell = cell.clone();
            // What is collected may be several blocks, all in one cell.
            if is_slot(&cell) {
                let mut fields = Dict::new();
                let span = cell.span;
                fields.insert(
                    BODY.into(),
                    Value::Content(Content::node(Node::Element(cell))),
                );
                cell = made("cell", ElementKind::Block, fields, span);
            }
            let row: Array = [Value::Str(name.clone()), Value::Int(index)]
                .into_iter()
                .collect();
            cell.fields.insert(ROW.into(), Value::Array(row));
            if let Some(point) = point.take() {
                cell.fields.insert(POINT.into(), Value::Content(point));
            }
            index += 1;
            Some(Node::Element(cell))
        }
        other => Some(other.clone()),
    });
    Some(cells.collect())
}

/// A built-in element that the document model makes.
fn made(name: &str, kind: ElementKind, fields: Dict, span: Span) -> Element {
    Element {
        name: QualifiedName::new(name).expect("a built-in name"),
        kind,
        fields,
        label: None,
        span,
        location: Location::DETACHED,
        origin: Origin::ROOT,
    }
}

/// Gives a `#collected` its entry. One whose body cannot be used is
/// reported, and has the entry of one without.
pub(super) fn prepare(db: &dyn Db, element: &mut Element) {
    let span = element.span;
    let mut fields = Dict::new();
    let body = match element.field(BODY) {
        Some(Value::Content(body)) => match problem(body) {
            Some((at, message)) => {
                diag::report(db, Diagnostic::error(at.unwrap_or(span), message));
                None
            }
            None => Some(body),
        },
        _ => None,
    };
    match body {
        Some(body) => {
            fields.insert(BODY.into(), Value::Content(body.clone()));
        }
        _ => {
            let mut show = Dict::new();
            show.insert("show".into(), Value::Str(FULL.into()));
            let number = Content::node(Node::Element(made(
                LIST_VALUE,
                ElementKind::Inline,
                show,
                span,
            )));
            fields.insert(HEADER.into(), Value::Content(number));
            let slot = Content::node(Node::Element(made(
                SLOT,
                ElementKind::Block,
                Dict::new(),
                span,
            )));
            fields.insert(BODY.into(), Value::Content(slot));
        }
    }
    let entry = Content::node(Node::Element(made(ENTRY, ElementKind::Block, fields, span)));
    element.fields.insert(BODY.into(), Value::Content(entry));
}
