//! The slide timer (SPEC §13.4, #1641): `#timer(6min)`, a panel with a
//! drawing of the time left.
//!
//! A timer is a countdown ([`crate::Countdown`]) with another look. Its
//! fallback is a panel holding its face, a drawing, and below the panel the
//! line `after` says what comes next in, all elements of their own in the
//! timer's states, that stylesheets address (`timer-after:expired`). The
//! face's generator ([`draw`]) draws a ring that empties round the
//! figures; a stylesheet may have a package draw it another way
//! (`timer-face { face: house.ring(); }`, D-1641-1). The live runtime draws
//! the face again for each view, at the time left.

use std::time::Duration;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Body, ContentKind, ElementKind, ElementSchema, Event, FallbackElement, FallbackPiece,
    FieldDecl, FieldType, Geometry, Graphic, GraphicItem, Instance, LocaleString, Moment, Name,
    Primitive, RuntimeBehaviour, RuntimeSignature, StateBlob, StaticFallback, Target, Value, View,
    published_value,
};

use crate::{Fields, duration, fields, init, name, running, signature};

/// The timer element.
pub const TIMER: &str = "timer";
/// The panel its fallback holds, with the face.
pub const PANEL: &str = "timer-panel";
/// The drawing in the panel.
pub const FACE: &str = "timer-face";
/// The whole ring behind the arc.
pub const TRACK: &str = "timer-track";
/// The arc of the time left.
pub const ARC: &str = "timer-arc";
/// The figures inside the ring.
pub const FIGURES: &str = "timer-figures";
/// The line below the panel that says what comes after.
pub const AFTER: &str = "timer-after";

/// The elements a timer is made of, each in the timer's states with it.
pub const PARTS: &[&str] = &[PANEL, FACE, TRACK, ARC, FIGURES, AFTER];

/// How often a running timer asks for a tick: 20 pictures a second, a step
/// of the arc's end that the eye cannot see.
pub const TICK: Duration = Duration::from_millis(50);

/// The radius of the ring's line, in the drawing's units, of which the
/// stylesheet's width of the face holds two radii.
const RADIUS: f64 = 52.0;

/// The states in which there is time left.
const COUNTING: [&str; 4] = ["waiting", "running", "paused", "warning"];

/// The schemas of the timer and its parts.
pub(crate) fn schemas() -> impl Iterator<Item = ElementSchema> {
    let mut timer = ElementSchema::new(name(TIMER), ElementKind::Block);
    timer.fields = fields(Value::Duration(60.0.into()));
    timer.fields.push(FieldDecl::with_default(
        name("after"),
        FieldType::Content,
        Value::None,
    ));
    timer.positional = EcoVec::from([name("duration")]);
    timer.body = Body::Content(ContentKind::Blocks);

    let block = |element: &str| {
        let mut schema = ElementSchema::new(name(element), ElementKind::Block);
        schema.body = Body::Content(ContentKind::Blocks);
        schema
    };
    let mut face = block(FACE);
    face.fields = EcoVec::from([
        FieldDecl::required(name("duration"), FieldType::Duration),
        FieldDecl::with_default(name("alt"), FieldType::Str, Value::None),
    ]);
    [timer, block(PANEL), face]
        .into_iter()
        .chain([TRACK, ARC, FIGURES, AFTER].map(block))
}

/// The component's words for its timers.
pub(crate) fn words() -> impl Iterator<Item = LocaleString> {
    [
        ("insert-timer", "Timer", "Minutnik"),
        ("timer-name", "Timer:", "Minutnik:"),
    ]
    .into_iter()
    .flat_map(|(key, en, pl)| {
        [
            LocaleString::new("en", name(key), en),
            LocaleString::new("pl", name(key), pl),
        ]
    })
}

/// A timer's behaviour (SPEC §13.4): a countdown's, warning from its
/// `warn-at` on where that is less than its duration.
#[derive(Debug, Default, Copy, Clone)]
pub struct SlideTimer;

/// The fields of a timer: a timer no longer than its warning gives none.
fn timer(fields: &Instance) -> Fields {
    let mut f = Fields::of(fields);
    f.warn_at = f.warn_at.filter(|w| *w < f.duration);
    f
}

impl RuntimeBehaviour for SlideTimer {
    fn signature(&self, fields: &Instance) -> RuntimeSignature {
        signature(fields)
    }

    fn fallback(&self, fields: &Instance, _: Target) -> StaticFallback {
        let whole = duration(fields);
        let face = FallbackElement::new(name(FACE))
            .field(name("duration"), Value::Duration(whole.into()))
            .text(
                name("alt"),
                [
                    FallbackPiece::Locale(name("timer-name")),
                    FallbackPiece::Text(eco_format!(" {}", amount(whole))),
                ],
            );
        let panel = FallbackElement::new(name(PANEL)).body([FallbackPiece::Element(face)]);
        // Left out where the timer has no `after`.
        let after = FallbackElement::new(name(AFTER)).body([FallbackPiece::Field(name("after"))]);
        StaticFallback::new([panel, after].map(FallbackPiece::Element))
    }

    fn init(&self, _: &Instance) -> StateBlob {
        init()
    }

    fn on_event(&self, fields: &Instance, state: &mut StateBlob, event: &Event) {
        timer(fields).on_event(state, event, TICK);
    }

    fn tick_rate(&self, _: &Instance, state: &StateBlob) -> Option<Duration> {
        running(state).then_some(TICK)
    }

    fn view(&self, fields: &Instance, state: &StateBlob) -> View {
        timer(fields).view(state)
    }

    fn schedule(&self, fields: &Instance) -> EcoVec<Moment> {
        timer(fields).schedule()
    }

    /// The time left, as the figures show it, for the accessible mirror.
    fn text(&self, fields: &Instance, values: &[(Name, Value)]) -> Option<EcoVec<FallbackPiece>> {
        let left = match published_value(values, "remaining") {
            Some(Value::Duration(seconds)) => seconds.get(),
            _ => duration(fields),
        };
        Some(EcoVec::from([FallbackPiece::Text(figures(left))]))
    }
}

/// The face's drawing for a view of its timer, or as the timer starts: the
/// track, the arc of the time left, clockwise from the top, and the figures
/// inside it. Every view gives the same items; the core shows those of the
/// view's states.
pub(crate) fn draw(instance: &Instance, view: Option<&View>) -> Graphic {
    let whole = duration(instance);
    let left = match view.and_then(|view| published_value(&view.values, "remaining")) {
        Some(Value::Duration(seconds)) => seconds.get().clamp(0.0, whole),
        _ => whole,
    };
    let share = if whole > 0.0 { left / whole } else { 1.0 };
    let mut graphic = Graphic::new();
    graphic.push(
        GraphicItem::new(Primitive::Shape {
            geometry: Geometry::Circle((0.0, 0.0), RADIUS),
        })
        .wrapped(name(TRACK)),
    );
    graphic.push(
        GraphicItem::new(Primitive::Path {
            points: arc(share),
            closed: false,
            smooth: true,
        })
        .wrapped(name(ARC))
        .in_states(COUNTING.map(name)),
    );
    graphic.push(
        GraphicItem::new(Primitive::Label {
            at: (0.0, 0.0),
            text: figures(left),
        })
        .wrapped(name(FIGURES)),
    );
    graphic
}

/// The points of the arc over a share of the ring, clockwise from the top:
/// one every ten degrees or less, for a smooth curve through them. The arc
/// ends at a tenth of a degree, less than the eye sees.
fn arc(share: f64) -> EcoVec<(f64, f64)> {
    let sweep = ((share * 3600.0).round() / 10.0).clamp(0.1, 360.0);
    let pieces = (sweep / 10.0).ceil().max(1.0);
    (0..=pieces as u32)
        .map(|i| {
            let angle = (sweep * f64::from(i) / pieces).to_radians();
            (RADIUS * libm::sin(angle), RADIUS * libm::cos(angle))
        })
        .collect()
}

/// A time as a timer's figures show it: minutes and seconds (`6:00`), and
/// the hours before them from an hour (`1:30:00`), a part of a second as a
/// whole one.
pub fn figures(seconds: f64) -> EcoString {
    let clock = crate::clock(seconds);
    match clock.strip_prefix('0') {
        Some(short) if clock.len() == 5 => short.into(),
        _ => clock,
    }
}

/// A length of time in words: `6 min`, `45 s`, `1 min 30 s`, `1 h 30 min`.
fn amount(seconds: f64) -> EcoString {
    let whole = seconds.max(0.0).ceil() as u64;
    let parts: Vec<String> = [
        (whole / 3600, "h"),
        (whole / 60 % 60, "min"),
        (whole % 60, "s"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, unit)| format!("{n}\u{a0}{unit}"))
    .collect();
    if parts.is_empty() {
        "0\u{a0}s".into()
    } else {
        parts.join(" ").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(figures(360.0), "6:00");
        assert_eq!(figures(600.0), "10:00");
        assert_eq!(figures(59.2), "1:00");
        assert_eq!(figures(0.0), "0:00");
        assert_eq!(figures(5400.0), "1:30:00");
        assert_eq!(amount(360.0), "6\u{a0}min");
        assert_eq!(amount(90.0), "1\u{a0}min 30\u{a0}s");
        assert_eq!(amount(5400.0), "1\u{a0}h 30\u{a0}min");
    }

    #[test]
    fn the_arc_runs_clockwise_from_the_top() {
        let full = arc(1.0);
        assert_eq!(full.len(), 37);
        let near = |(x, y): (f64, f64), (a, b): (f64, f64)| {
            assert!((x - a).abs() < 1e-9 && (y - b).abs() < 1e-9, "{x} {y}");
        };
        near(full[0], (0.0, RADIUS));
        near(full[9], (RADIUS, 0.0));
        near(full[36], (0.0, RADIUS));
        near(*arc(0.25).last().unwrap(), (RADIUS, 0.0));
        assert_eq!(arc(0.0).len(), 2);
    }
}
