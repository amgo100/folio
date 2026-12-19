//! The inputs' editor affordances (SPEC §3.2, §10.7, §12.4, §13.5): how an
//! editor's inspector shows a control's fields, so that its range, default
//! and caption are edited without its source. A control's name and caption
//! come first, then its range and step, its default and unit; a switch
//! sets a toggle's default and whether a control is disabled.
//!
//! The inputs offer no entries in the insert menu: a control stands only in
//! a `#slide` (SPEC §10.6), and the menu offers each element by its schema.

use ecow::EcoVec;
use folio_component::{AffordanceDecl, FieldAffordance, LocaleString, Widget};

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

/// The words of the inputs' forms, in English and Polish.
pub fn locale_strings() -> EcoVec<LocaleString> {
    WORDS
        .iter()
        .flat_map(|(_, key, en, pl)| {
            [
                LocaleString::new("en", name(key), *en),
                LocaleString::new("pl", name(key), *pl),
            ]
        })
        .collect()
}
