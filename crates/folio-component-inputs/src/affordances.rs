//! The inputs' editor affordances (SPEC §3.2, §10.7, §12.4, §13.5): how an
//! editor's inspector shows a control's fields, so that its range, default
//! and caption are edited without its source. A control's name and caption
//! come first, then its range and step, its default and unit; a switch
//! sets a toggle's default and whether a control is disabled.
//!
//! The insert menu offers each control ready to use: a name, a caption and,
//! for a number, a range, which the inspector then changes. A control
//! stands only in a `#slide` (SPEC §10.6).

use ecow::EcoVec;
use folio_component::{
    AffordanceDecl, FieldAffordance, InsertCall, InsertEntry, LocaleString, Widget,
};

use crate::{BUTTON, CHOICE, SLIDER, STEPPER, TOGGLE, name};

/// The words of the inputs' forms, by field: key, English and Polish.
const WORDS: [(&str, &str, &str, &str); 9] = [
    ("name", "form-name", "Input name", "Nazwa wejścia"),
    ("label", "form-label", "Caption", "Podpis"),
    ("min", "form-min", "Minimum", "Minimum"),
    ("max", "form-max", "Maximum", "Maksimum"),
    ("step", "form-step", "Step", "Krok"),
    ("value", "form-value", "Default value", "Wartość domyślna"),
    ("unit", "form-unit", "Unit", "Jednostka"),
    ("options", "form-options", "Options", "Opcje"),
    ("disabled", "form-disabled", "Disabled", "Wyłączone"),
];

/// A field with its words.
fn field(field: &str, widget: Widget) -> FieldAffordance {
    let key = WORDS
        .iter()
        .find(|(f, ..)| *f == field)
        .map_or(field, |(_, key, ..)| *key);
    FieldAffordance::new(name(field), widget).labelled(name(key))
}

/// The affordances of the inputs' controls.
pub fn declarations() -> EcoVec<AffordanceDecl> {
    let common = |element: &str| {
        AffordanceDecl::new(name(element))
            .with_field(field("name", Widget::Text))
            .with_field(field("label", Widget::Text))
    };
    let number = |element: &str| {
        common(element)
            .with_field(field("min", Widget::Auto))
            .with_field(field("max", Widget::Auto))
            .with_field(field("step", Widget::Auto))
            .with_field(field("value", Widget::Auto))
            .with_field(field("unit", Widget::Text))
            .with_field(field("disabled", Widget::Toggle))
    };
    EcoVec::from([
        number(SLIDER),
        number(STEPPER),
        common(TOGGLE)
            .with_field(field("value", Widget::Toggle))
            .with_field(field("disabled", Widget::Toggle)),
        common(CHOICE)
            .with_field(field("options", Widget::Auto))
            .with_field(field("value", Widget::Text))
            .with_field(field("disabled", Widget::Toggle)),
        common(BUTTON).with_field(field("disabled", Widget::Toggle)),
    ])
}

/// The insert menu's words, by entry: key, English and Polish.
const ENTRIES: [(&str, &str, &str); 5] = [
    ("insert-slider", "Slider", "Suwak"),
    ("insert-stepper", "Stepper", "Licznik"),
    ("insert-toggle", "Toggle", "Przełącznik"),
    ("insert-choice", "Choice", "Wybór"),
    ("insert-button", "Button", "Przycisk"),
];

/// The inputs' entries in the insert menu: each control with a name, a
/// caption and, for a number, a range from 0 to 10.
pub fn insert_entries() -> EcoVec<InsertEntry> {
    let control = |element: &str, input: &str, caption: &str| {
        InsertCall::new(name(element))
            .field(name("name"), format!("\"{input}\""))
            .field(name("label"), format!("[{caption}]"))
            // The body is the static caption the core writes (SPEC §10.5).
            .empty_body()
    };
    let number = |element: &str, input: &str, caption: &str| {
        control(element, input, caption)
            .field(name("min"), "0")
            .field(name("max"), "10")
    };
    EcoVec::from([
        InsertEntry::new(
            name(SLIDER),
            name("insert-slider"),
            number(SLIDER, "value", "Value"),
        ),
        InsertEntry::new(
            name(STEPPER),
            name("insert-stepper"),
            number(STEPPER, "count", "Count"),
        ),
        InsertEntry::new(
            name(TOGGLE),
            name("insert-toggle"),
            control(TOGGLE, "on", "On"),
        ),
        InsertEntry::new(
            name(CHOICE),
            name("insert-choice"),
            control(CHOICE, "answer", "Answer").field(name("options"), "(\"A\", \"B\")"),
        ),
        InsertEntry::new(
            name(BUTTON),
            name("insert-button"),
            control(BUTTON, "done", "Done"),
        ),
    ])
}

/// The words of the inputs' forms and insert menu, in English and Polish.
pub fn locale_strings() -> EcoVec<LocaleString> {
    WORDS
        .iter()
        .map(|(_, key, en, pl)| (*key, *en, *pl))
        .chain(ENTRIES)
        .flat_map(|(key, en, pl)| {
            [
                LocaleString::new("en", name(key), en),
                LocaleString::new("pl", name(key), pl),
            ]
        })
        .collect()
}
