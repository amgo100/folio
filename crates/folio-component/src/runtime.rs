//! The runtime-behaviour extension point (SPEC §3.2, §10.5): elements of a
//! component that change in a live presentation, such as a countdown or a
//! slider, called dynamic elements.
//!
//! This version of the interface holds the static half of a runtime
//! behaviour: its [`RuntimeSignature`], the states and published values
//! it declares, which the core checks `bind:`, triggers and reserved boxes
//! against, and its [`StaticFallback`], what it shows in PDF, DOCX and
//! PPTX, where nothing runs. The live half (state, events, ticks and
//! views) comes with the live runtime, as methods with defaults, so that a
//! component written against this version keeps building.
//!
//! An input (SPEC §10.6) is a dynamic element whose value a live region
//! reads by its name: a component declares which of its elements are
//! inputs ([`RuntimeDecl::input`]) and which group them in a scope of
//! their own ([`Declarations::input_scopes`](crate::Declarations)).

use std::fmt::Debug;

use ecow::{EcoString, EcoVec};

use crate::instance::Instance;
use crate::names::{Name, Target};
use crate::value::Value;

/// One of a component's elements with runtime behaviour (SPEC §3.2).
///
/// It is `#[non_exhaustive]`: build one with [`RuntimeDecl::new`] or
/// [`RuntimeDecl::input`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct RuntimeDecl {
    /// The element, one of the component's: its instances are dynamic
    /// elements whose behaviour [`crate::Component::runtime`] gives.
    pub element: Name,
    /// Whether its instances are inputs (SPEC §10.6): named by their
    /// `name` field, read by live regions in their scope, and allowed only
    /// on an explicit `#slide`.
    pub input: bool,
}

impl RuntimeDecl {
    /// A dynamic element that is not an input, such as a countdown.
    pub fn new(element: Name) -> Self {
        Self {
            element,
            input: false,
        }
    }

    /// A dynamic element that is an input, such as a slider. Its schema
    /// must have a `name` field.
    pub fn input(element: Name) -> Self {
        Self {
            element,
            input: true,
        }
    }
}

/// The behaviour of a dynamic element (SPEC §10.5).
///
/// Its calls must be pure and deterministic, as every call of a component
/// is (SPEC §3.5): the core may call them any number of times and caches
/// the results. `fields` is the view of one instance: its fields with
/// plain values, content and functions left out.
pub trait RuntimeBehaviour: Send + Sync + Debug {
    /// The element's static declaration: its states, its published values
    /// with their types, units, ranges and defaults, and whether it accepts
    /// the presenter's `Control` (pause and resume).
    fn signature(&self, fields: &Instance) -> RuntimeSignature;

    /// What the element shows on a static target (PDF, DOCX, PPTX): its
    /// published values at their defaults, as text. A stylesheet's
    /// `fallback` property takes precedence over it (SPEC §10.5).
    fn fallback(&self, fields: &Instance, target: Target) -> StaticFallback;

    /// The text the element shows when its published values are `values`
    /// (each a value of its signature, by name, with the defaults for any
    /// left out), in any of its states: states change paint only (SPEC
    /// §3.5). The core sets it in the element's computed font to size the
    /// box that `reserve: auto` takes, at the extremes of each value, and
    /// to check every rendering against a reserved box (§10.5). `None`, the
    /// default, for an element whose text does not depend on its values,
    /// such as a button: its box is its static fallback's.
    fn text(&self, fields: &Instance, values: &[(Name, Value)]) -> Option<EcoVec<FallbackPiece>> {
        let _ = (fields, values);
        None
    }
}

/// The value `name` among the published values given to
/// [`RuntimeBehaviour::text`].
pub fn published_value<'a>(values: &'a [(Name, Value)], name: &str) -> Option<&'a Value> {
    values
        .iter()
        .find(|(n, _)| n.as_str() == name)
        .map(|(_, v)| v)
}

/// The states and published values a dynamic element declares (SPEC
/// §10.5).
///
/// It is `#[non_exhaustive]`: build one with [`RuntimeSignature::new`].
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct RuntimeSignature {
    /// Its states, such as `running` and `expired`, which stylesheets
    /// address as paint-only pseudo-classes (`countdown:expired`).
    pub states: EcoVec<Name>,
    /// The values it publishes, which `bind:` and `on(<label>)` read.
    pub values: EcoVec<PublishedValue>,
    /// Whether it accepts `Control(Pause)` and `Control(Resume)` from the
    /// presenter.
    pub control: bool,
}

impl RuntimeSignature {
    /// A signature with no states and no values, which accepts no
    /// `Control`.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same, with a state.
    pub fn state(mut self, name: Name) -> Self {
        self.states.push(name);
        self
    }

    /// The same, with a published value.
    pub fn value(mut self, value: PublishedValue) -> Self {
        self.values.push(value);
        self
    }

    /// The same, accepting `Control` or not.
    pub fn control(mut self, control: bool) -> Self {
        self.control = control;
        self
    }

    /// The published value with a name.
    pub fn get(&self, name: &str) -> Option<&PublishedValue> {
        self.values.iter().find(|v| v.name.as_str() == name)
    }

    /// The press count it publishes, which `on(<label>)` watches (SPEC
    /// §10.5); `None` if it publishes none.
    pub fn presses(&self) -> Option<&PublishedValue> {
        self.values
            .iter()
            .find(|v| matches!(v.kind, ValueKind::Presses))
    }
}

/// A value a dynamic element publishes (SPEC §10.5): its name, type, unit,
/// range and default.
///
/// It is `#[non_exhaustive]`: build one with [`PublishedValue::new`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PublishedValue {
    /// Its name, as `bind:` reads it: `<timer:task>.remaining`.
    pub name: Name,
    /// Its type.
    pub kind: ValueKind,
    /// Its unit, as `unit(..)` writes it (`deg`, `m s^-1`); `None` for
    /// none.
    pub unit: Option<EcoString>,
    /// The least and greatest values it takes, for a number or a duration
    /// (in seconds); `None` for an unbounded one or another type.
    pub range: Option<(f64, f64)>,
    /// The value it has before anything happens, which static targets
    /// show.
    pub default: Value,
}

impl PublishedValue {
    /// A published value of a type with its default, without unit or
    /// range.
    pub fn new(name: Name, kind: ValueKind, default: Value) -> Self {
        Self {
            name,
            kind,
            unit: None,
            range: None,
            default,
        }
    }

    /// The same, with a unit.
    pub fn unit(mut self, unit: impl Into<EcoString>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    /// The same, with a range.
    pub fn range(mut self, min: f64, max: f64) -> Self {
        self.range = Some((min, max));
        self
    }
}

/// The type of a published value.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum ValueKind {
    /// A number, with an optional unit.
    Number,
    /// A duration, in seconds.
    Duration,
    /// A boolean.
    Bool,
    /// One of a list of options.
    Choice(EcoVec<EcoString>),
    /// A press count, which counts from 0 and which `on(<label>)` watches.
    Presses,
}

impl ValueKind {
    /// A short description of the type, for diagnostics.
    pub fn describe(&self) -> &'static str {
        match self {
            Self::Number => "a number",
            Self::Duration => "a duration",
            Self::Bool => "a boolean",
            Self::Choice(_) => "a choice",
            Self::Presses => "a press count",
        }
    }
}

/// What a dynamic element shows on a static target (SPEC §10.5): a run of
/// pieces, which the core sets as text in the element's style.
///
/// It is `#[non_exhaustive]`: build one with [`StaticFallback::new`].
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct StaticFallback {
    /// The pieces, in order.
    pub pieces: EcoVec<FallbackPiece>,
    /// The field whose content labels the element in a caption (SPEC
    /// §10.6: *Launch angle: 45°*), such as an input's `label`; `None`
    /// for none.
    pub label: Option<Name>,
    /// Whether the element shows its caption, the label, a colon and the
    /// pieces, rather than the pieces alone, unless a stylesheet says
    /// otherwise.
    pub caption: bool,
}

impl StaticFallback {
    /// A fallback of pieces, without a label.
    pub fn new(pieces: impl IntoIterator<Item = FallbackPiece>) -> Self {
        Self {
            pieces: pieces.into_iter().collect(),
            label: None,
            caption: false,
        }
    }

    /// The same, labelled by the content of a field, and shown as a
    /// caption or not.
    pub fn labelled(mut self, field: Name, caption: bool) -> Self {
        self.label = Some(field);
        self.caption = caption;
        self
    }
}

/// A piece of a static fallback.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum FallbackPiece {
    /// Text, as it stands.
    Text(EcoString),
    /// The content of one of the instance's fields, such as a button's
    /// `label`.
    Field(Name),
    /// A number with its unit, as `qty(..)` sets it in the language of the
    /// element's text: `45°`, `12 m s⁻¹`.
    Quantity {
        /// The number.
        value: f64,
        /// Its unit, as `unit(..)` writes it; `None` for a bare number.
        unit: Option<EcoString>,
    },
    /// A word that the core sets in the element's language: the state of
    /// a toggle.
    Word(FallbackWord),
}

/// A word of a static fallback, which the core sets in the language of the
/// element's text.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum FallbackWord {
    /// That a toggle is on: *on*, *wł.*
    On,
    /// That a toggle is off: *off*, *wył.*
    Off,
}
