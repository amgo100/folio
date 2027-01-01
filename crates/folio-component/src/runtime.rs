//! The runtime-behaviour extension point (SPEC §3.2, §10.5): elements of a
//! component that change in a live presentation, such as a score or a
//! slider, called dynamic elements.
//!
//! A runtime behaviour has a static half: its [`RuntimeSignature`], the
//! states and published values it declares, which the core checks `bind:`,
//! triggers and reserved boxes against, and its [`StaticFallback`], what it
//! shows in PDF, DOCX and PPTX, where nothing runs. Its live half, which
//! the live runtime (`folio-runtime`) drives, is a [`StateBlob`] that
//! [`RuntimeBehaviour::init`] makes and [`RuntimeBehaviour::on_event`]
//! changes on each [`Event`], the [`RuntimeBehaviour::tick_rate`] at which
//! it wants [`Event::Tick`]s from the session clock, and the [`View`] that
//! [`RuntimeBehaviour::view`] publishes. The live methods have defaults
//! that keep an element still at its signature's defaults, so they joined
//! interface version 1 without raising it (SPEC §3.5): a component written
//! before them keeps building.
//!
//! An input (SPEC §10.6) is a dynamic element whose value a live region
//! reads by its name: a component declares which of its elements are
//! inputs ([`RuntimeDecl::input`]) and which group them in a scope of
//! their own ([`Declarations::input_scopes`](crate::Declarations)).

use std::fmt::Debug;
use std::time::Duration;

use ecow::{EcoString, EcoVec};

use crate::geom::{Point, Size};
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
    /// A dynamic element that is not an input, such as a package's score.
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

    /// Whether this instance runs in a live presentation. `false` makes it
    /// an ordinary element, which takes no pointer and no keys and publishes
    /// nothing, such as a drawing that is not asked to turn. By default
    /// every instance runs.
    fn runs(&self, fields: &Instance) -> bool {
        let _ = fields;
        true
    }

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

    /// The element's state when it starts, in a live presentation: bytes
    /// that only the component reads, compared for equality so that the
    /// runtime knows when an event changed it (SPEC §10.5). The default is
    /// the empty blob, for an element that never changes.
    fn init(&self, fields: &Instance) -> StateBlob {
        let _ = fields;
        StateBlob::new()
    }

    /// Changes the element's state in answer to an event that the runtime
    /// delivers to it. Like every call it is pure: the new state depends
    /// only on the fields, the old state and the event, which carries the
    /// session time where time matters, so that replaying an event log
    /// reproduces a session. The default ignores every event.
    fn on_event(&self, fields: &Instance, state: &mut StateBlob, event: &Event) {
        let _ = (fields, state, event);
    }

    /// Brings a state that a recompile keeps within the element's new
    /// fields (SPEC §10.5, "Persistence"), such as a slider's value within
    /// a narrowed range, so that what the element publishes and what a
    /// later edit starts from are the same. The runtime calls it on every
    /// element a recompile keeps, before any event the recompile sends it;
    /// like every call it is pure, and calling it again changes nothing.
    /// The default keeps the state as it is.
    fn settle(&self, fields: &Instance, state: &mut StateBlob) {
        let _ = (fields, state);
    }

    /// How often the element wants [`Event::Tick`] in its current state;
    /// `None`, the default, for no ticks, such as a clock that has not
    /// started or a slider.
    fn tick_rate(&self, fields: &Instance, state: &StateBlob) -> Option<Duration> {
        let _ = (fields, state);
        None
    }

    /// The states the element is in and the values it publishes in its
    /// current state, which its template and the stylesheet show and
    /// `bind:` reads. The default is no state and the signature's
    /// defaults, which is what an element shows before anything happens.
    fn view(&self, fields: &Instance, state: &StateBlob) -> View {
        let _ = state;
        View::defaults(&self.signature(fields))
    }

    /// What a window of a live presentation shows in the element's box in
    /// place of what layout drew there, such as the player of an online
    /// video (SPEC §10.5, "Embeds"). `None`, the default, for an element
    /// that is only drawn.
    fn embed(&self, fields: &Instance) -> Option<Embed> {
        let _ = fields;
        None
    }
}

/// Something live that a window shows in a dynamic element's box, which
/// the window makes itself: Folio neither draws it nor knows its pixels
/// (SPEC §10.5, "Embeds").
///
/// It is `#[non_exhaustive]`: build one with [`Embed::new`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Embed {
    /// What it is, by which a window chooses what to make: `video`. A
    /// window that does not know the kind leaves the box as drawn.
    pub kind: Name,
    /// What the window makes it from, by name, as plain values.
    pub fields: EcoVec<(Name, Value)>,
}

impl Embed {
    /// An embed of a kind, without fields.
    pub fn new(kind: Name) -> Self {
        Self {
            kind,
            fields: EcoVec::new(),
        }
    }

    /// The same, with a field.
    pub fn field(mut self, name: Name, value: Value) -> Self {
        self.fields.push((name, value));
        self
    }
}

/// The state of a dynamic element in a live presentation (SPEC §10.5):
/// bytes that its component writes and reads, which the runtime keeps,
/// compares and, in an event log, stores, but never interprets.
#[derive(Clone, Default, Eq, PartialEq, Hash)]
pub struct StateBlob(EcoVec<u8>);

impl StateBlob {
    /// The empty state.
    pub fn new() -> Self {
        Self::default()
    }

    /// A state of some bytes.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes.into())
    }

    /// Its bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// Replaces its bytes.
    pub fn set(&mut self, bytes: &[u8]) {
        self.0 = bytes.into();
    }
}

impl Debug for StateBlob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StateBlob(")?;
        for byte in self.0.iter() {
            write!(f, "{byte:02x}")?;
        }
        write!(f, ")")
    }
}

/// A time on the session clock of a live presentation (SPEC §10.5): how
/// long the session has run, in whole microseconds. [`Event::Tick`]
/// carries it, so that a behaviour never reads a clock itself.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SessionTime(u64);

impl SessionTime {
    /// The start of the session.
    pub const ZERO: Self = Self(0);

    /// The time a number of microseconds after the start.
    pub const fn from_micros(micros: u64) -> Self {
        Self(micros)
    }

    /// The time a number of milliseconds after the start.
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis.saturating_mul(1000))
    }

    /// The time a duration after the start, in whole microseconds, the
    /// last at `u64::MAX` microseconds.
    pub fn from_duration(duration: Duration) -> Self {
        Self(u64::try_from(duration.as_micros()).unwrap_or(u64::MAX))
    }

    /// Microseconds since the start.
    pub const fn as_micros(self) -> u64 {
        self.0
    }

    /// The time since the start.
    pub const fn elapsed(self) -> Duration {
        Duration::from_micros(self.0)
    }

    /// The time a duration later, the last at the latest time there is.
    pub fn after(self, duration: Duration) -> Self {
        Self(self.0.saturating_add(Self::from_duration(duration).0))
    }

    /// The time from `earlier` to this one; zero if `earlier` is later.
    pub fn since(self, earlier: Self) -> Duration {
        Duration::from_micros(self.0.saturating_sub(earlier.0))
    }
}

/// An event that the live runtime delivers to a dynamic element (SPEC
/// §10.5).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// A step of the element's slide was entered: the step's number,
    /// counted from 1 as `#pause` counts.
    StepEnter(u32),
    /// A step of the element's slide was left.
    StepLeave(u32),
    /// The element's slide was left. The element keeps its state and
    /// keeps running unless its component stops it.
    SlideLeave,
    /// Pointer input over the element, or to the element that captured the
    /// pointer, at a point in the element's reserved box, from its top
    /// left corner.
    Pointer {
        /// What the pointer did.
        kind: PointerKind,
        /// Where, in the element's box coordinates.
        pos: Point,
    },
    /// A key, delivered only to the focused element.
    Key(Key),
    /// The element gained the focus (`true`), by Tab or a click, or lost
    /// it (`false`), to another element, a click elsewhere or the slide
    /// being left; keys reach it only while it has the focus.
    Focus(bool),
    /// The size of the element's reserved box, which pointer positions
    /// are measured in: delivered first when the element is added, before
    /// any other event, and again whenever a recompile changes the box's
    /// size, so that a slider can map a position on its track to a value.
    Resize(Size),
    /// A tick of the session clock, at the element's tick rate.
    Tick(SessionTime),
    /// A value that the element binds with `bind:` changed: the name the
    /// element binds it by and its new value.
    Input {
        /// The bound name.
        name: Name,
        /// Its new value.
        value: Value,
    },
    /// The core sets a value that the element publishes, since one it is
    /// linked with changed ([`PublishedValue::linked`]): an input goes to
    /// the value nearest within its range, and one that does not take the
    /// event keeps its own.
    Set {
        /// The published value's name.
        name: Name,
        /// What to set it to.
        value: f64,
    },
    /// The core triggered the element (its start condition was met), with
    /// the cause.
    Triggered(Trigger),
    /// The presenter paused or resumed the slide; only to an element whose
    /// signature accepts `Control`.
    Control(Control),
    /// A window says what became of the element's [`Embed`], in a word of
    /// the embed's kind: `ended`, once a video has played to its end.
    Embed(EcoString),
}

/// What a pointer did.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum PointerKind {
    /// A button was pressed: the element under the pointer captures it
    /// until it is released.
    Down,
    /// The pointer moved.
    Move,
    /// The button was released.
    Up,
    /// A press and release on the same element.
    Click,
}

/// A key, as a dynamic element receives it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Key {
    /// A key that types a character, space included.
    Char(char),
    /// Enter or Return.
    Enter,
    /// Escape.
    Escape,
    /// Backspace.
    Backspace,
    /// Delete.
    Delete,
    /// The left arrow.
    Left,
    /// The right arrow.
    Right,
    /// The up arrow.
    Up,
    /// The down arrow.
    Down,
    /// Home.
    Home,
    /// End.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
}

/// The cause of [`Event::Triggered`]: which start condition the core
/// found met (SPEC §10.3, §10.5).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Trigger {
    /// `on-step(n)`: step `n` was entered moving forward.
    Step(u32),
    /// `on-click`: the element was clicked.
    Click,
    /// `on(<label>)`: the labelled element's press count went up; the
    /// label.
    Label(EcoString),
    /// `manual`: the presenter's start key or button.
    Presenter,
}

/// A presenter command on the current slide (SPEC §10.5).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Control {
    /// The slide was paused.
    Pause,
    /// The slide was resumed.
    Resume,
}

/// What a dynamic element publishes in its current state (SPEC §10.5):
/// the states it is in, which stylesheets address as paint-only
/// pseudo-classes, and its published values.
///
/// It is `#[non_exhaustive]`: build one with [`View::new`] or
/// [`View::defaults`].
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct View {
    /// The states of its signature that it is in.
    pub states: EcoVec<Name>,
    /// Its published values, by name.
    pub values: EcoVec<(Name, Value)>,
    /// The state it shows, for an element whose drawing the core makes from
    /// its state, as a package's is (SPEC §10.5); `None` for any other.
    pub kept: Option<StateBlob>,
    /// The words it shows, for an element whose text a function gives, as a
    /// package's in a line does (SPEC §10.5): what the accessible mirror
    /// reads in place of its value. `None` for any other.
    pub words: Option<EcoString>,
    /// Why the last event could not be answered, for the presenter: a
    /// package's function failed, and the element shows what it did before.
    pub problem: Option<EcoString>,
    /// Whether it shows what its fields give and nothing has changed that,
    /// but for what sets its linked values: a live region that draws it at
    /// its inputs' values then shows it as it is.
    pub as_given: bool,
}

impl View {
    /// A view with no state and no values.
    pub fn new() -> Self {
        Self::default()
    }

    /// The view of an element before anything happens: no state, and each
    /// published value of the signature at its default.
    pub fn defaults(signature: &RuntimeSignature) -> Self {
        Self {
            states: EcoVec::new(),
            values: signature
                .values
                .iter()
                .map(|v| (v.name.clone(), v.default.clone()))
                .collect(),
            ..Self::default()
        }
    }

    /// The same, showing what its fields give or not ([`View::as_given`]).
    pub fn given(mut self, as_given: bool) -> Self {
        self.as_given = as_given;
        self
    }

    /// The same, in a state as well; a state it is in already is not
    /// added again.
    pub fn state(mut self, name: Name) -> Self {
        if !self.states.contains(&name) {
            self.states.push(name);
        }
        self
    }

    /// The same, publishing a value; one published before by the name is
    /// replaced.
    pub fn value(mut self, name: Name, value: Value) -> Self {
        match self.values.make_mut().iter_mut().find(|(n, _)| *n == name) {
            Some((_, v)) => *v = value,
            None => self.values.push((name, value)),
        }
        self
    }

    /// Whether it is in a state.
    pub fn is(&self, state: &str) -> bool {
        self.states.iter().any(|s| s.as_str() == state)
    }

    /// The value it publishes by a name.
    pub fn get(&self, name: &str) -> Option<&Value> {
        published_value(&self.values, name)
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
    /// address as paint-only pseudo-classes (`slider:dragging`).
    pub states: EcoVec<Name>,
    /// The values it publishes, which `bind:` and `on(<label>)` read.
    pub values: EcoVec<PublishedValue>,
    /// Whether it accepts `Control(Pause)` and `Control(Resume)` from the
    /// presenter.
    pub control: bool,
    /// Its role in the accessible mirror (SPEC §10.6); `None` for the role
    /// its first published value's kind gives ([`Role::of`]).
    pub role: Option<Role>,
    /// Whether only Tab gives it the focus, and a press on it does not, so
    /// that the keys go on moving the deck after a click on it (a video).
    pub focus_by_tab: bool,
    /// Whether a drag is all it takes of the pointer, so that a click on it
    /// is a click on the animation it stands in too (a 3D drawing).
    pub passes_clicks: bool,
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

    /// The same, with its role in the accessible mirror.
    pub fn role(mut self, role: Role) -> Self {
        self.role = Some(role);
        self
    }

    /// The same, taking the focus only by Tab or also by a press.
    pub fn focus_by_tab(mut self, only: bool) -> Self {
        self.focus_by_tab = only;
        self
    }

    /// The same, passing a click on to the animation it stands in or not.
    pub fn passes_clicks(mut self, passes: bool) -> Self {
        self.passes_clicks = passes;
        self
    }

    /// Its role in the accessible mirror: the one it declares, or the one
    /// its first published value's kind gives.
    pub fn accessible_role(&self) -> Role {
        self.role.unwrap_or_else(|| {
            self.values
                .first()
                .map_or(Role::Status, |v| Role::of(&v.kind))
        })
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

/// The role of a dynamic element in the accessible mirror (SPEC §10.6),
/// as assistive technology names it: what the element is, which tells a
/// screen reader how to announce it and which keys operate it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Role {
    /// A value along a range, moved by dragging and arrow keys: a slider.
    Slider,
    /// A number stepped up and down: a stepper.
    SpinButton,
    /// Something on or off: a toggle.
    Switch,
    /// One of a list of options: a choice.
    RadioGroup,
    /// Something pressed: a button.
    Button,
    /// A time that counts, ARIA's `timer`.
    Timer,
    /// A value that changes, which assistive technology reads when asked.
    Status,
}

impl Role {
    /// The role a published value's kind suggests, for a signature that
    /// declares none: a slider for a number, a switch for a boolean, a
    /// radio group for a choice, a button for a press count and a timer for
    /// a duration.
    pub fn of(kind: &ValueKind) -> Self {
        match kind {
            ValueKind::Number => Self::Slider,
            ValueKind::Duration => Self::Timer,
            ValueKind::Bool => Self::Switch,
            ValueKind::Choice(_) => Self::RadioGroup,
            ValueKind::Presses => Self::Button,
        }
    }

    /// Its name in WAI-ARIA: `slider`, `spinbutton`, `switch`,
    /// `radiogroup`, `button`, `timer` or `status`.
    pub fn aria(self) -> &'static str {
        match self {
            Self::Slider => "slider",
            Self::SpinButton => "spinbutton",
            Self::Switch => "switch",
            Self::RadioGroup => "radiogroup",
            Self::Button => "button",
            Self::Timer => "timer",
            Self::Status => "status",
        }
    }
}

/// A value a dynamic element publishes (SPEC §10.5): its name, type, unit,
/// range and default.
///
/// It is `#[non_exhaustive]`: build one with [`PublishedValue::new`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PublishedValue {
    /// Its name, as `bind:` reads it: `<quiz:score>.points`.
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
    /// Whether it is linked with the input that sets the field of its name
    /// ([`PublishedValue::linked`]).
    pub linked: bool,
    /// How much further round means the same, such as 360 for an angle in
    /// degrees; `None` for a value that does not come round.
    pub period: Option<f64>,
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
            linked: false,
            period: None,
        }
    }

    /// The same, linked with the input that sets the field of its name, a
    /// number or an angle in degrees: where a live region gives the field a
    /// value in proportion to an input, or to another published value, the
    /// core keeps the two together by [`Event::Set`], whichever changes.
    pub fn linked(mut self) -> Self {
        self.linked = true;
        self
    }

    /// The same, for a value that comes round after `period`.
    pub fn period(mut self, period: f64) -> Self {
        self.period = Some(period);
        self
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
    /// A picture as wide as its line, set as an `image` element inside the
    /// element, which stylesheets address as such (`video image`): the file
    /// that a field of the instance names, or, where it names none, the box
    /// that stands for a missing image (`image::placeholder`), with the
    /// words `alt` in it.
    Picture {
        /// The field with the picture's path, which is resolved against the
        /// file the element is written in.
        file: Name,
        /// The words of the picture: its `alt` text, and what the box
        /// without a file shows.
        alt: EcoString,
        /// The address that the picture opens when clicked; `None` for
        /// none.
        link: Option<EcoString>,
        /// Whether the picture stands for a camera's live one, in whose
        /// place PowerPoint shows its own (SPEC §13.10).
        camera: bool,
    },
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
