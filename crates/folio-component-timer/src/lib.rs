//! The timer component of Folio (SPEC §13.4): `#countdown`, a dynamic
//! element (§10.5) that counts down on a live slide.
//!
//! This version gives the countdown its static half: its schema, its
//! signature (the states `waiting`, `running`, `paused`, `warning` and
//! `expired`, the published values `remaining` and `elapsed`, and
//! `Control` when it is pausable) and its static fallback, the time it
//! starts from (`05:00`), which PDF, DOCX and PPTX show. Counting comes
//! with the live runtime.
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, FallbackPiece, FieldDecl, FieldType, Instance, Name, PublishedValue,
    RuntimeBehaviour, RuntimeDecl, RuntimeSignature, StaticFallback, Target, Value, ValueKind,
    published_value,
};

/// The component's name, which is also its namespace.
pub const NAME: &str = "timer";
/// The countdown element.
pub const COUNTDOWN: &str = "countdown";

/// The states of a countdown (SPEC §13.4), which are mutually exclusive.
pub const STATES: [&str; 5] = ["waiting", "running", "paused", "warning", "expired"];

/// The default stylesheet.
const SHEET: &str = include_str!("timer.fsty");

/// The timer component.
#[derive(Debug, Default, Copy, Clone)]
pub struct Timer;

impl Timer {
    /// The timer component.
    pub fn new() -> Self {
        Self
    }
}

impl Component for Timer {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`timer` is a component name"),
            version,
            // Static targets show the fallback lowered into each instance
            // (SPEC §10.5), so each is the component's own mapping.
            [Target::Pdf, Target::Pptx, Target::Docx],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.elements = schemas();
        declarations.stylesheet = Some(EcoString::from(SHEET));
        declarations.runtime = EcoVec::from([RuntimeDecl::new(name(COUNTDOWN))]);
        declarations
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        (element == COUNTDOWN).then_some(&Countdown as &dyn RuntimeBehaviour)
    }
}

/// The schemas of the component's elements.
pub fn schemas() -> EcoVec<ElementSchema> {
    let mut countdown = ElementSchema::new(name(COUNTDOWN), ElementKind::Inline);
    countdown.fields = EcoVec::from([
        FieldDecl::required(name("duration"), FieldType::Duration),
        // A start condition (SPEC §10.3): `on-step(n)`, `on-click`,
        // `on(<label>)` or `manual`; `none` starts it on a click.
        FieldDecl::with_default(name("start"), FieldType::Any, Value::None),
        FieldDecl::with_default(name("warn-at"), FieldType::Duration, Value::None),
        FieldDecl::with_default(name("pausable"), FieldType::Bool, Value::Bool(true)),
        FieldDecl::with_default(
            name("retrigger"),
            FieldType::Choice(EcoVec::from(["restart".into(), "ignore".into()])),
            Value::Str("restart".into()),
        ),
    ]);
    countdown.positional = EcoVec::from([name("duration")]);
    // The static fallback, which the core writes when it evaluates an
    // instance (SPEC §10.5).
    countdown.body = Body::Content(ContentKind::Inline);
    EcoVec::from([countdown])
}

/// A countdown's behaviour (SPEC §13.4).
#[derive(Debug, Default, Copy, Clone)]
pub struct Countdown;

impl RuntimeBehaviour for Countdown {
    fn signature(&self, fields: &Instance) -> RuntimeSignature {
        let duration = duration(fields);
        let mut signature = RuntimeSignature::new();
        for state in STATES {
            signature = signature.state(name(state));
        }
        signature
            .value(
                PublishedValue::new(
                    name("remaining"),
                    ValueKind::Duration,
                    Value::Duration(duration.into()),
                )
                .range(0.0, duration),
            )
            .value(
                PublishedValue::new(
                    name("elapsed"),
                    ValueKind::Duration,
                    Value::Duration(0.0.into()),
                )
                .range(0.0, duration),
            )
            .control(!matches!(
                fields.field("pausable"),
                Some(Value::Bool(false))
            ))
    }

    fn fallback(&self, fields: &Instance, _: Target) -> StaticFallback {
        StaticFallback::new([FallbackPiece::Text(clock(duration(fields)))])
    }

    /// The time left: the clock shows `remaining` (SPEC §13.4).
    fn text(&self, fields: &Instance, values: &[(Name, Value)]) -> Option<EcoVec<FallbackPiece>> {
        let remaining = match published_value(values, "remaining") {
            Some(Value::Duration(seconds)) => seconds.get(),
            _ => duration(fields),
        };
        Some(EcoVec::from([FallbackPiece::Text(clock(remaining))]))
    }
}

/// A countdown's duration in seconds, 0 where it has none.
fn duration(fields: &Instance) -> f64 {
    match fields.field("duration") {
        Some(Value::Duration(seconds)) => seconds.get().max(0.0),
        _ => 0.0,
    }
}

/// A time as a countdown shows it: minutes and seconds (`05:00`), and the
/// hours before them from an hour (`1:30:00`). A part of a second counts
/// as a whole one, as a countdown shows the second it is in.
pub fn clock(seconds: f64) -> EcoString {
    let whole = if seconds.is_finite() {
        seconds.max(0.0).ceil() as u64
    } else {
        0
    };
    let (h, m, s) = (whole / 3600, whole / 60 % 60, whole % 60);
    if h > 0 {
        eco_format!("{h}:{m:02}:{s:02}")
    } else {
        eco_format!("{m:02}:{s:02}")
    }
}

fn name(text: &str) -> Name {
    Name::new(text).expect("the timer component's names are identifiers")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks() {
        assert_eq!(clock(300.0), "05:00");
        assert_eq!(clock(59.2), "01:00");
        assert_eq!(clock(0.0), "00:00");
        assert_eq!(clock(5400.0), "1:30:00");
        assert_eq!(clock(-3.0), "00:00");
    }
}
