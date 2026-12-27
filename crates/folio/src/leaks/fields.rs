//! The fields of an element that show content or text.

use folio_component::{ElementKind, Name};
use folio_core::eval::{Content, Element, Value};
use folio_core::lint::{ContentFinder, holds_style_values};

/// Whether an element's text stands apart from the text around it, as a
/// block's does: an inline element, such as emphasis, may be part of a
/// word.
pub(super) fn apart(element: &Element) -> bool {
    element.kind != ElementKind::Inline
}

/// The content an element holds: its content fields, and the content in
/// its arrays and dictionaries, in order.
pub(super) fn contents(element: &Element) -> Vec<&Content> {
    fn walk<'a>(value: &'a Value, found: &mut ContentFinder, out: &mut Vec<&'a Content>) {
        match value {
            Value::Content(content) => out.push(content),
            // A list or dictionary without content is not walked, as its
            // shared parts could take exponential time (#491).
            _ if !found.holds(value) => {}
            Value::Array(items) => items.iter().for_each(|item| walk(item, found, out)),
            Value::Dict(dict) => dict.iter().for_each(|(_, item)| walk(item, found, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut found = ContentFinder::default();
    for (key, field) in element.fields.iter() {
        // Style values hold no content a document shows (D-735-1).
        if !holds_style_values(element, key) {
            walk(field, &mut found, &mut out);
        }
    }
    out
}

/// The fields a built-in element shows other than as content whose text
/// the search looks for: a code block's text, a formula's tree and LaTeX
/// source, an image's description, a link's address. Select leaves them
/// out with the rest of [`replaced_field_names`]
/// ([`folio_core::variants::select`]).
pub(super) fn shown_field_names(element: &Element) -> &'static [&'static str] {
    if element.name.namespace.is_some() {
        return &[];
    }
    match element.name.name.as_str() {
        "raw" => &["text"],
        "math" => &["tree", "tex"],
        "image" | "icon" => &["alt"],
        "link" => &["dest"],
        _ => &[],
    }
}

/// The fields a built-in element shows other than as content that Select
/// leaves out with its content ([`shown_field_names`], an image's file, and
/// the value of a number or a date a script shows, whose text its body
/// holds for the search, in the document's language), by which an element
/// kept as a space or a placeholder is emptied.
pub(super) fn replaced_field_names(element: &Element) -> &'static [&'static str] {
    if element.name.namespace.is_some() {
        return &[];
    }
    match element.name.name.as_str() {
        "image" | "icon" => &["path", "alt"],
        "script-number" | "script-date" => &["value"],
        _ => shown_field_names(element),
    }
}

/// Writes the text of the fields an element shows other than as content:
/// those of a built-in element ([`shown_field_names`]), a formula as its
/// reading, and every string field of a component's element, which its
/// template may show, but those in `withheld`.
pub(super) fn shown_fields(element: &Element, withheld: &[Name], text: &mut String) {
    if element.name.namespace.is_some() {
        for (key, value) in element.fields.iter() {
            let hidden = withheld.iter().any(|name| name.as_str() == key.as_str());
            if matches!(value, Value::Str(_)) && !hidden {
                shown_field(Some(value), text);
            }
        }
        return;
    }
    for &field in shown_field_names(element) {
        shown_field(element.field(field), text);
    }
}

/// Writes the text of one such field.
pub(super) fn shown_field(value: Option<&Value>, text: &mut String) {
    match value {
        Some(Value::Str(s)) => {
            text.push(' ');
            text.push_str(s);
            text.push(' ');
        }
        Some(Value::Math(formula)) => {
            text.push(' ');
            text.push_str(&formula.reading(&Default::default()));
            text.push(' ');
        }
        _ => {}
    }
}
