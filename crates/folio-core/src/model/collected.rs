//! Content collected at a named point (SPEC §6.2, D-1335-1):
//! `#collected("schemes")` prints the elements whose computed `collect` is
//! `"schemes"`, an entry for each question or part they are written in.
//!
//! What is collected is known only once the document is styled, so the
//! document model gives each `#collected` one entry, which is styled with
//! the document, and Select copies it for each entry the variant prints
//! ([`crate::variants::collect`]).

use folio_component::{BODY, ElementKind, Location, QualifiedName};

use crate::eval::{Content, Dict, Element, Node, Value};
use crate::locate::Origin;

use super::listed::LIST_VALUE;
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

/// Whether an element prints a collection.
pub(crate) fn is_collected(element: &Element) -> bool {
    is_builtin_named(element, COLLECTED)
}

/// Whether an element shows the word and full number of an entry.
pub(crate) fn is_full_number(element: &Element) -> bool {
    is_builtin_named(element, LIST_VALUE)
        && matches!(element.field("show"), Some(Value::Str(show)) if show == FULL)
}

/// Gives a `#collected` its entry.
pub(super) fn prepare(element: &mut Element) {
    let span = element.span;
    let made = |name: &str, kind, fields: Dict| {
        Node::Element(Element {
            name: QualifiedName::new(name).expect("a built-in name"),
            kind,
            fields,
            label: None,
            span,
            location: Location::DETACHED,
            origin: Origin::ROOT,
        })
    };
    let mut fields = Dict::new();
    fields.insert("show".into(), Value::Str(FULL.into()));
    let number = Content::node(made(LIST_VALUE, ElementKind::Inline, fields));
    let mut fields = Dict::new();
    fields.insert(HEADER.into(), Value::Content(number));
    fields.insert(BODY.into(), Value::Content(Content::new()));
    let entry = Content::node(made(ENTRY, ElementKind::Block, fields));
    element.fields.insert(BODY.into(), Value::Content(entry));
}
