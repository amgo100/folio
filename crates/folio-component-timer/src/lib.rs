//! The timer component of Folio (SPEC §13.4): `#countdown`, a dynamic
//! element (§10.5) that counts down on a live slide, and `#timer`, the
//! same with a drawing of the time left ([`ring`]), which a package may
//! draw another way (`face`).
//!
//! The countdown has a static half: its schema, its signature (the states
//! `waiting`, `running`, `paused`, `warning` and `expired`, the published
//! values `remaining` and `elapsed`, and `Control` when it is pausable)
//! and its static fallback, the time it starts from (`05:00`), which PDF,
//! DOCX and PPTX show. Its live half counts down on the session clock in
//! the live runtime: the core triggers it by its start condition (§10.3),
//! it pauses and resumes by the presenter's `Control` or a click, and it
//! counts by the ticks it asks for (see [`Countdown`]).
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

pub mod ring;

use std::time::Duration;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Control, Declarations,
    ElementKind, ElementSchema, Event, FallbackPiece, FieldDecl, FieldType, GeneratorDecl, Graphic,
    GraphicCx, InsertCall, InsertEntry, Instance, LocaleString, Moment, Name, PointerKind,
    PublishedValue, RuntimeBehaviour, RuntimeDecl, RuntimeSignature, SessionTime, StateBlob,
    StateDecl, StaticFallback, Target, Trigger, Value, ValueKind, View, published_value,
};

/// The component's name, which is also its namespace.
pub const NAME: &str = "timer";
/// The countdown element.
pub const COUNTDOWN: &str = "countdown";

/// The states of a countdown (SPEC §13.4), which are mutually exclusive.
pub const STATES: [&str; 5] = ["waiting", "running", "paused", "warning", "expired"];

/// How often a running countdown asks for a tick: it counts the time
/// between its ticks, so that it starts, pauses and resumes at the first
/// tick after the event, to within this long (or one frame of a host that
/// moves its clock less often).
pub const TICK: Duration = Duration::from_millis(10);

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
        declarations.runtime = EcoVec::from([
            RuntimeDecl::new(name(COUNTDOWN)),
            RuntimeDecl::new(name(ring::TIMER)),
        ]);
        declarations.generators = EcoVec::from([GeneratorDecl::new(name(ring::FACE)).to_scale()]);
        // The states of its signature, which stylesheets address as
        // pseudo-classes (`countdown:warning`, SPEC §3.2, §13.4). A timer's
        // parts are in its states with it (`timer-arc:warning`).
        declarations.states = [COUNTDOWN, ring::TIMER]
            .iter()
            .chain(ring::PARTS)
            .map(|element| StateDecl::new(name(element), STATES.iter().map(|state| name(state))))
            .collect();
        // A minute's countdown in the insert menu, which the inspector
        // then changes.
        declarations.insert_entries = EcoVec::from([
            InsertEntry::new(
                name(COUNTDOWN),
                name("insert-countdown"),
                InsertCall::new(name(COUNTDOWN))
                    .field(name("duration"), "1min")
                    .empty_body(),
            ),
            InsertEntry::new(
                name(ring::TIMER),
                name("insert-timer"),
                InsertCall::new(name(ring::TIMER))
                    .field(name("duration"), "5min")
                    .empty_body(),
            ),
        ]);
        declarations.locale_strings.extend([
            LocaleString::new("en", name("insert-countdown"), "Countdown"),
            LocaleString::new("pl", name("insert-countdown"), "Odliczanie"),
        ]);
        declarations.locale_strings.extend(ring::words());
        declarations
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        match element {
            COUNTDOWN => Some(&Countdown),
            ring::TIMER => Some(&ring::SlideTimer),
            _ => None,
        }
    }

    fn generate(
        &self,
        element: &str,
        instance: &Instance,
        cx: &mut dyn GraphicCx,
    ) -> Option<Graphic> {
        (element == ring::FACE).then(|| ring::draw(instance, cx.view()))
    }
}

/// The schemas of the component's elements.
pub fn schemas() -> EcoVec<ElementSchema> {
    let mut countdown = ElementSchema::new(name(COUNTDOWN), ElementKind::Inline);
    countdown.fields = fields(Value::None);
    countdown.positional = EcoVec::from([name("duration")]);
    // The static fallback, which the core writes when it evaluates an
    // instance (SPEC §10.5).
    countdown.body = Body::Content(ContentKind::Inline);
    std::iter::once(countdown).chain(ring::schemas()).collect()
}

/// The fields of an element that counts down, which warns with `warn_at`
/// left unless it says otherwise.
fn fields(warn_at: Value) -> EcoVec<FieldDecl> {
    EcoVec::from([
        FieldDecl::required(name("duration"), FieldType::Duration),
        // A start condition (SPEC §10.3): `on-step(n)`, `on-click`,
        // `on(<label>)` or `manual`; `none` starts it on a click.
        FieldDecl::with_default(name("start"), FieldType::Any, Value::None),
        FieldDecl::with_default(name("warn-at"), FieldType::Duration, warn_at),
        FieldDecl::with_default(name("pausable"), FieldType::Bool, Value::Bool(true)),
        FieldDecl::with_default(
            name("retrigger"),
            FieldType::Choice(EcoVec::from(["restart".into(), "ignore".into()])),
            Value::Str("restart".into()),
        ),
    ])
}

/// A countdown's behaviour (SPEC §13.4).
///
/// It waits until the core triggers it, by its start condition (§10.3),
/// then runs from its full duration down to 0, when it expires. A trigger
/// restarts it from its full duration, unless it is running or paused and
/// its `retrigger` is `ignore`. When it is pausable, `Control(Pause)` and
/// `Control(Resume)` pause and resume it, and so does a click unless its
/// start is `on-click` (a click then triggers it, through the core);
/// neither ever retriggers it. It is `warning` while it runs with no more
/// than `warn-at` left.
///
/// Events carry no time but ticks do, so a running countdown asks for a
/// tick every [`TICK`] and counts the time between its ticks: the first
/// tick after it starts or resumes counts one [`TICK`], and it pauses at
/// its last tick.
#[derive(Debug, Default, Copy, Clone)]
pub struct Countdown;

/// Where a countdown stands, as its state blob holds it.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Phase {
    /// Not started.
    Waiting,
    /// Running, having run `elapsed` by its last tick, at `last`, or not
    /// yet ticked since it started or resumed.
    Running {
        elapsed: Duration,
        last: Option<SessionTime>,
    },
    /// Paused after running `elapsed`.
    Paused { elapsed: Duration },
    /// Run down to 0.
    Expired,
}

impl Phase {
    fn read(state: &StateBlob) -> Self {
        let bytes = state.bytes();
        let word = |at: usize| {
            bytes
                .get(at..at + 8)
                .and_then(|b| b.try_into().ok())
                .map(u64::from_le_bytes)
                .unwrap_or(0)
        };
        let elapsed = Duration::from_micros(word(1));
        match bytes.first() {
            Some(1) => Self::Running {
                elapsed,
                last: (bytes.get(9) == Some(&1)).then(|| SessionTime::from_micros(word(10))),
            },
            Some(2) => Self::Paused { elapsed },
            Some(3) => Self::Expired,
            _ => Self::Waiting,
        }
    }

    fn write(self, state: &mut StateBlob) {
        let micros = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        let mut bytes = Vec::with_capacity(18);
        match self {
            Self::Waiting => bytes.push(0),
            Self::Running { elapsed, last } => {
                bytes.push(1);
                bytes.extend(micros(elapsed).to_le_bytes());
                match last {
                    Some(at) => {
                        bytes.push(1);
                        bytes.extend(at.as_micros().to_le_bytes());
                    }
                    None => bytes.push(0),
                }
            }
            Self::Paused { elapsed } => {
                bytes.push(2);
                bytes.extend(micros(elapsed).to_le_bytes());
            }
            Self::Expired => bytes.push(3),
        }
        state.set(&bytes);
    }

    /// Whether it is running or paused, which `retrigger: ignore` keeps.
    fn active(self) -> bool {
        matches!(self, Self::Running { .. } | Self::Paused { .. })
    }
}

/// The fields of a countdown that its live half reads.
struct Fields {
    duration: Duration,
    warn_at: Option<Duration>,
    pausable: bool,
    on_click: bool,
    ignore: bool,
}

impl Fields {
    fn of(fields: &Instance) -> Self {
        let seconds = |value: Option<&Value>| match value {
            Some(Value::Duration(s)) if s.get().is_finite() => Some(Duration::from_micros(
                (s.get().max(0.0) * 1e6).round() as u64,
            )),
            _ => None,
        };
        let trigger = match fields.field("start") {
            Some(Value::Dict(entries)) => entries
                .iter()
                .find(|(k, _)| k.as_str() == "trigger")
                .and_then(|(_, v)| match v {
                    Value::Str(s) => Some(s.as_str()),
                    Value::Keyword(k) => Some(k.as_str()),
                    _ => None,
                }),
            _ => None,
        };
        Self {
            duration: seconds(fields.field("duration")).unwrap_or_default(),
            warn_at: seconds(fields.field("warn-at")),
            pausable: !matches!(fields.field("pausable"), Some(Value::Bool(false))),
            // No start condition starts it on a click.
            on_click: matches!(trigger, None | Some("on-click")),
            ignore: matches!(
                fields.field("retrigger"),
                Some(Value::Str(s)) if s.as_str() == "ignore"
            ) || matches!(
                fields.field("retrigger"),
                Some(Value::Keyword(k)) if k.as_str() == "ignore"
            ),
        }
    }

    /// The time it has run in a phase, at most its duration.
    fn elapsed(&self, phase: Phase) -> Duration {
        match phase {
            Phase::Waiting => Duration::ZERO,
            Phase::Running { elapsed, .. } | Phase::Paused { elapsed } => {
                elapsed.min(self.duration)
            }
            Phase::Expired => self.duration,
        }
    }
}

impl RuntimeBehaviour for Countdown {
    fn signature(&self, fields: &Instance) -> RuntimeSignature {
        signature(fields)
    }

    fn fallback(&self, fields: &Instance, _: Target) -> StaticFallback {
        StaticFallback::new([FallbackPiece::Text(clock(duration(fields)))])
    }

    fn init(&self, _: &Instance) -> StateBlob {
        init()
    }

    fn on_event(&self, fields: &Instance, state: &mut StateBlob, event: &Event) {
        Fields::of(fields).on_event(state, event, TICK);
    }

    fn tick_rate(&self, _: &Instance, state: &StateBlob) -> Option<Duration> {
        running(state).then_some(TICK)
    }

    fn view(&self, fields: &Instance, state: &StateBlob) -> View {
        Fields::of(fields).view(state)
    }

    fn schedule(&self, fields: &Instance) -> EcoVec<Moment> {
        Fields::of(fields).schedule()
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

/// The signature of an element that counts down.
fn signature(fields: &Instance) -> RuntimeSignature {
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

/// The state of an element that counts down before anything happens.
fn init() -> StateBlob {
    let mut state = StateBlob::new();
    Phase::Waiting.write(&mut state);
    state
}

/// Whether an element that counts down is running, and so asks for ticks.
fn running(state: &StateBlob) -> bool {
    matches!(Phase::read(state), Phase::Running { .. })
}

impl Fields {
    /// Handles an event of an element that asks for a tick every `tick`
    /// while it runs.
    fn on_event(&self, state: &mut StateBlob, event: &Event, tick: Duration) {
        let phase = Phase::read(state);
        let next = match (event, phase) {
            // `on-step(n)` never restarts it while it runs or is paused,
            // whatever `retrigger` says (SPEC §10.5): a click pause is the
            // countdown's own, which the core does not see.
            (Event::Triggered(Trigger::Step(_)), phase) if phase.active() => phase,
            (Event::Triggered(_), phase) if self.ignore && phase.active() => phase,
            (Event::Triggered(_), _) => Phase::Running {
                elapsed: Duration::ZERO,
                last: None,
            },
            (Event::Tick(now), Phase::Running { elapsed, last }) => {
                let elapsed = match last {
                    Some(last) => elapsed.saturating_add(now.since(last)),
                    None => elapsed.saturating_add(tick),
                };
                if elapsed >= self.duration {
                    Phase::Expired
                } else {
                    Phase::Running {
                        elapsed,
                        last: Some(*now),
                    }
                }
            }
            (Event::Control(Control::Pause), Phase::Running { elapsed, .. }) if self.pausable => {
                Phase::Paused { elapsed }
            }
            (Event::Control(Control::Resume), Phase::Paused { elapsed }) if self.pausable => {
                Phase::Running {
                    elapsed,
                    last: None,
                }
            }
            (
                Event::Pointer {
                    kind: PointerKind::Click,
                    ..
                },
                phase,
            ) if self.pausable && !self.on_click => match phase {
                Phase::Running { elapsed, .. } => Phase::Paused { elapsed },
                Phase::Paused { elapsed } => Phase::Running {
                    elapsed,
                    last: None,
                },
                phase => phase,
            },
            (_, phase) => phase,
        };
        if next != phase {
            next.write(state);
        }
    }

    /// The states it passes through: running, warning with `warn-at` left
    /// and expired by its clock, and waiting and paused by events alone. A
    /// pause is shown at the start, since it may come at any time.
    fn schedule(&self) -> EcoVec<Moment> {
        let at = |elapsed: Duration, phase: Phase| {
            let mut state = StateBlob::new();
            phase.write(&mut state);
            Moment::new(elapsed, self.view(&state))
        };
        let running = |elapsed| {
            at(
                elapsed,
                Phase::Running {
                    elapsed,
                    last: None,
                },
            )
        };
        let warning = self
            .warn_at
            .map(|left| self.duration.saturating_sub(left))
            .filter(|elapsed| *elapsed < self.duration);
        let unscheduled = |phase: Phase| Moment::unscheduled(at(Duration::ZERO, phase).view);
        // It is running from the start unless its warning starts with it,
        // and expires at once where it has no time.
        (!self.duration.is_zero() && warning != Some(Duration::ZERO))
            .then(|| running(Duration::ZERO))
            .into_iter()
            .chain(warning.map(running))
            .chain([
                at(self.duration, Phase::Expired),
                unscheduled(Phase::Waiting),
                unscheduled(Phase::Paused {
                    elapsed: Duration::ZERO,
                }),
            ])
            .collect()
    }

    /// What it shows and publishes in a state.
    fn view(&self, state: &StateBlob) -> View {
        let phase = Phase::read(state);
        let elapsed = self.elapsed(phase);
        let remaining = self.duration - elapsed;
        let state = match phase {
            Phase::Waiting => "waiting",
            Phase::Running { .. } if self.warn_at.is_some_and(|w| remaining <= w) => "warning",
            Phase::Running { .. } => "running",
            Phase::Paused { .. } => "paused",
            Phase::Expired => "expired",
        };
        // The published values at the signature's defaults before it
        // starts, as the field gives them.
        let (remaining, elapsed) = match phase {
            Phase::Waiting => (
                Value::Duration(self.duration.as_secs_f64().into()),
                Value::Duration(0.0.into()),
            ),
            _ => (
                Value::Duration(remaining.as_secs_f64().into()),
                Value::Duration(elapsed.as_secs_f64().into()),
            ),
        };
        View::new()
            .state(name(state))
            .value(name("remaining"), remaining)
            .value(name("elapsed"), elapsed)
    }
}

/// A countdown's duration in seconds, in whole microseconds as its live
/// half counts, 0 where it has none.
fn duration(fields: &Instance) -> f64 {
    Fields::of(fields).duration.as_secs_f64()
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
