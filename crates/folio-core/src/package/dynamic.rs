//! Dynamic elements of packages (SPEC §3.2, §3.4, §10.5, D-1641-1):
//! elements that change in a live presentation, whose first state, answers
//! to events and drawing are functions of the package's entry file.
//!
//! The package gives what is its own: `init`, the state at the start, a
//! dictionary; `on`, the next state for an event; and `draw`, a drawing of
//! a state. The core does the rest: it keeps the state ([`Kept`]) with the
//! clock that runs in it, turns the runtime's events into those `on`
//! answers ([`Kept::deliver`]), and publishes the state's values. The
//! functions are pure, so what an element does can be tried out while a
//! document is built (`crate::eval::dynamic`): its fallback on a static
//! target, its layout and its leak check need no word from the package.
//!
//! A component's behaviour has no database, which a package's functions
//! are called with, so [`DynamicElement`] answers every question about a
//! state but changes none; the live target gives the runtime a behaviour
//! that calls the package (`folio::live`).

mod codec;

use std::time::Duration;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Body, ContentKind, Control, Declarations, ElementKind, ElementSchema, Event, FieldDecl,
    FieldType, GeneratorDecl, InsertCall, InsertPiece, Instance, Key, Name, PointerKind,
    PublishedValue, Role, RuntimeBehaviour, RuntimeDecl, RuntimeSignature, Scalar, SessionTime,
    StateBlob, StateDecl, StaticFallback, Target, Trigger, Value as Plain, ValueKind, View,
};

pub(crate) use self::codec::{decode, encode};
use super::{from_plain, prefixed};
use crate::db::Db;
use crate::diag::{self, Diagnostic};
use crate::eval::{Dict, Value};
use crate::project::{ComponentName, PackageManifest};

/// The field the core gives a dynamic element of a package and its drawing:
/// its [`Subject`], as text. It is the core's own, which no schema declares
/// and no markup writes.
pub(crate) const SUBJECT: &str = "kept-state";

/// The state an element is in, with its own, while its clock is held: by
/// the presenter, or by its package.
pub(crate) const PAUSED: &str = "paused";

/// The keys of a state's dictionary that the core reads.
const STATE: &str = "state";
const NEXT: &str = "next";
const RUNS: &str = "runs";

/// The fields of a dynamic element that the core reads, which its functions
/// do not receive.
const START: &str = "start";
const RETRIGGER: &str = "retrigger";
pub(crate) const BIND: &str = "bind";

/// What the core adds to the fields its functions receive: the project's
/// language.
pub(crate) const LANG: &str = "lang";

/// What the name of an element's drawing adds to its own.
const DRAWING: &str = "-drawing";

/// How often an element whose clock runs is drawn again.
const TICK: Duration = Duration::from_millis(50);

/// The most timed events that one tick of the clock delivers, so that a
/// state asking for one after no time at all cannot hold a frame up.
const MAX_TURNS: usize = 16;

/// The drawing element of the dynamic element `element`.
pub(crate) fn drawing_name(element: &Name) -> Option<Name> {
    Name::new(&format!("{element}{DRAWING}"))
}

/// The dynamic element whose drawing is `drawing`.
pub(crate) fn drawn_element(drawing: &str) -> Option<Name> {
    Name::new(drawing.strip_suffix(DRAWING)?)
}

/// The block that holds a content field of a dynamic element.
pub(crate) fn part_name(element: &Name, field: &Name) -> Option<Name> {
    Name::new(&format!("{element}-{field}"))
}

/// When a dynamic element's clock starts.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) enum Starts {
    /// When its slide is first shown: it has no `start` field.
    Shown,
    /// At a click on it.
    Click,
    /// At another start condition.
    Other,
}

/// What the core keeps of an instance of a dynamic element from its
/// evaluation: what its functions receive.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Subject {
    /// Its plain fields, as `it`.
    pub it: Dict,
    /// The state it starts in.
    pub first: Dict,
    pub starts: Starts,
    /// The words it shows in that state, for an element that shows a
    /// `text`.
    pub words: Option<EcoString>,
    /// The values it binds, by the names it binds them by, each with the
    /// values at the ends of its range; none until its slide is made.
    pub bound: Vec<(EcoString, Vec<Value>)>,
}

impl Subject {
    /// As the text of the field [`SUBJECT`].
    pub(crate) fn encode(&self) -> Option<EcoString> {
        let mut dict = Dict::new();
        dict.insert("it".into(), Value::Dict(self.it.clone()));
        dict.insert("first".into(), Value::Dict(self.first.clone()));
        let starts = match self.starts {
            Starts::Shown => "shown",
            Starts::Click => "click",
            Starts::Other => "other",
        };
        dict.insert("starts".into(), Value::Str(starts.into()));
        if let Some(words) = &self.words {
            dict.insert("words".into(), Value::Str(words.clone()));
        }
        let mut bound = Dict::new();
        for (name, values) in &self.bound {
            bound.insert(name.clone(), Value::Array(values.iter().cloned().collect()));
        }
        dict.insert("bound".into(), Value::Dict(bound));
        encode(&Value::Dict(dict))
    }

    pub(crate) fn decode(text: &str) -> Option<Self> {
        let Value::Dict(dict) = decode(text)? else {
            return None;
        };
        let inner = |key: &str| match dict.get(key) {
            Some(Value::Dict(inner)) => Some(inner.clone()),
            _ => None,
        };
        Some(Self {
            it: inner("it")?,
            first: inner("first")?,
            starts: match dict.get("starts") {
                Some(Value::Str(s)) if s == "click" => Starts::Click,
                Some(Value::Str(s)) if s == "other" => Starts::Other,
                _ => Starts::Shown,
            },
            words: match dict.get("words") {
                Some(Value::Str(words)) => Some(words.clone()),
                _ => None,
            },
            bound: inner("bound")?
                .iter()
                .map(|(name, values)| {
                    let values = match values {
                        Value::Array(values) => values.as_slice().to_vec(),
                        _ => Vec::new(),
                    };
                    (name.clone(), values)
                })
                .collect(),
        })
    }

    /// Of an instance's fields, as its behaviour receives them.
    pub(crate) fn of(fields: &Instance) -> Option<Self> {
        match fields.field(SUBJECT) {
            Some(Plain::Str(text)) => Self::decode(text),
            _ => None,
        }
    }

    /// Whether `field` is one the core reads and the functions do not.
    pub(crate) fn is_own(field: &str) -> bool {
        matches!(field, START | RETRIGGER | BIND) || crate::eval::is_core_field(field)
    }
}

/// The state's name in a state's dictionary.
pub(crate) fn state_of(now: &Dict) -> Option<Name> {
    match now.get(STATE) {
        Some(Value::Str(state)) => Name::new(state),
        _ => None,
    }
}

/// How long after the clock started in a state its next timed event is due.
pub(crate) fn next_of(now: &Dict) -> Option<Duration> {
    match now.get(NEXT) {
        Some(Value::Duration(next)) => Duration::try_from_secs_f64(next.seconds()).ok(),
        _ => None,
    }
}

fn is_true(now: &Dict, key: &str) -> bool {
    matches!(now.get(key), Some(Value::Bool(true)))
}

/// Whether the clock runs in a state unless it is held.
pub(crate) fn is_timed(now: &Dict) -> bool {
    next_of(now).is_some() || is_true(now, RUNS)
}

fn duration(time: Duration) -> Value {
    Value::Duration(crate::eval::Duration(Scalar::new(time.as_secs_f64())))
}

/// A state that `init` or `on` gave, or why it is none: a dictionary of
/// plain values whose `state` is one of `states`, `next` a duration longer
/// than none and `runs` and `paused` booleans.
pub(crate) fn checked(value: Value, states: &[Name]) -> Result<Dict, EcoString> {
    let Value::Dict(dict) = value else {
        return Err(eco_format!(
            "a state is a dictionary, such as `(state: \"counting\")`, not {}",
            value.type_name()
        ));
    };
    let known = || {
        let names: Vec<String> = states.iter().map(|s| format!("`{s}`")).collect();
        names.join(", ")
    };
    match dict.get(STATE) {
        Some(Value::Str(state)) if states.iter().any(|s| s.as_str() == state) => {}
        Some(Value::Str(state)) => {
            return Err(eco_format!(
                "`{state}` is none of the states the package declares: {}",
                known()
            ));
        }
        _ => {
            return Err(eco_format!(
                "a state's dictionary names it in `state`, one of {}",
                known()
            ));
        }
    }
    match dict.get(NEXT) {
        None | Some(Value::None) => {}
        Some(Value::Duration(next)) if next.seconds() > 0.0 && next.seconds() < 1e9 => {}
        Some(_) => {
            return Err(
                "`next`, the time until the next `time` event, is a duration longer than none, \
                 such as `20s`"
                    .into(),
            );
        }
    }
    for key in [RUNS, PAUSED] {
        if !matches!(dict.get(key), None | Some(Value::None | Value::Bool(_))) {
            return Err(eco_format!("`{key}` is `true` or `false`"));
        }
    }
    for key in ["elapsed", "left"] {
        if dict.get(key).is_some() {
            return Err(eco_format!(
                "`{key}` is what the core gives with a state: how long its clock has run, and how \
                 long is left; keep the value under another name"
            ));
        }
    }
    for (key, value) in dict.iter() {
        if encode(value).is_none() {
            return Err(eco_format!(
                "`{key}` is {}, which a state cannot keep: it holds numbers, strings, booleans, \
                 durations, and arrays and dictionaries of them",
                value.type_name()
            ));
        }
    }
    Ok(dict)
}

/// An event as a package's `on` receives it, before the clock's values.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Happened {
    /// Its start condition was met.
    Start,
    /// The time its state asked for with `next` ran out.
    Time,
    /// It was clicked.
    Click,
    /// A value it binds changed.
    Input(EcoString, Value),
}

/// A package's `on`: the state after an event in a state.
pub(crate) type Answer<'a> = dyn FnMut(&Dict, Dict) -> Result<Dict, EcoString> + 'a;

/// Where a dynamic element of a package stands: its state and the clock
/// that runs in it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Kept {
    /// The state, as its package gave it.
    pub now: Dict,
    /// How long its clock has run in the state.
    pub spent: Duration,
    /// The last tick, since the clock last started or resumed.
    last: Option<SessionTime>,
    /// Whether its clock has started.
    pub started: bool,
    /// Whether the presenter holds its clock.
    held: bool,
    /// Whether time brought its clock to an end, so that what starts it
    /// starts it again.
    ended: bool,
    /// Why the last event was not answered.
    pub problem: Option<EcoString>,
    /// How long its clock had run at the last drawing of it, and why there
    /// has been none since; `None` while it can be drawn.
    undrawn: Option<(Duration, EcoString)>,
    /// How long its clock had run when it was last drawn.
    pictured: Duration,
    /// The words it last showed, for an element that shows a `text`; none
    /// before anything happens.
    pub words: Option<EcoString>,
}

impl Kept {
    /// Where an element stands before anything happens.
    pub(crate) fn first(subject: &Subject) -> Self {
        Self::at(subject.first.clone(), false)
    }

    /// At the start of a state.
    pub(crate) fn at(now: Dict, started: bool) -> Self {
        Self {
            now,
            spent: Duration::ZERO,
            last: None,
            started,
            held: false,
            ended: false,
            problem: None,
            undrawn: None,
            pictured: Duration::ZERO,
            words: None,
        }
    }

    pub(crate) fn encode(&self) -> StateBlob {
        let time = |t: Duration| Value::Int(i64::try_from(t.as_micros()).unwrap_or(i64::MAX));
        let mut dict = Dict::new();
        dict.insert("now".into(), Value::Dict(self.now.clone()));
        dict.insert("spent".into(), time(self.spent));
        let last = self.last.map_or(Value::None, |t| time(t.elapsed()));
        dict.insert("last".into(), last);
        dict.insert("started".into(), Value::Bool(self.started));
        dict.insert("held".into(), Value::Bool(self.held));
        let problem = self.problem.clone().map_or(Value::None, Value::Str);
        dict.insert("problem".into(), problem);
        dict.insert("ended".into(), Value::Bool(self.ended));
        dict.insert("pictured".into(), time(self.pictured));
        if let Some(words) = &self.words {
            dict.insert("words".into(), Value::Str(words.clone()));
        }
        if let Some((spent, why)) = &self.undrawn {
            dict.insert("undrawn-at".into(), time(*spent));
            dict.insert("undrawn".into(), Value::Str(why.clone()));
        }
        // A state is checked to be plain before it is kept.
        StateBlob::from_bytes(encode(&Value::Dict(dict)).unwrap_or_default().as_bytes())
    }

    pub(crate) fn decode(blob: &StateBlob) -> Option<Self> {
        let Value::Dict(dict) = decode(std::str::from_utf8(blob.bytes()).ok()?)? else {
            return None;
        };
        let time = |key: &str| match dict.get(key) {
            Some(Value::Int(micros)) => u64::try_from(*micros).ok(),
            _ => None,
        };
        let text = |key: &str| match dict.get(key) {
            Some(Value::Str(text)) => Some(text.clone()),
            _ => None,
        };
        Some(Self {
            now: match dict.get("now") {
                Some(Value::Dict(now)) => now.clone(),
                _ => return None,
            },
            spent: Duration::from_micros(time("spent")?),
            last: time("last").map(SessionTime::from_micros),
            started: is_true(&dict, "started"),
            held: is_true(&dict, "held"),
            ended: is_true(&dict, "ended"),
            problem: text("problem"),
            undrawn: time("undrawn-at")
                .map(Duration::from_micros)
                .zip(text("undrawn")),
            pictured: Duration::from_micros(time("pictured")?),
            words: text("words"),
        })
    }

    /// Whether its clock would run if nothing held it. A timed event that
    /// failed is not sent again: its clock waits for another event.
    fn runs(&self) -> bool {
        let stuck = self.problem.is_some() && next_of(&self.now).is_some_and(|n| self.spent >= n);
        self.started && is_timed(&self.now) && !stuck
    }

    /// Whether its clock is held, by the presenter or by its package.
    pub(crate) fn paused(&self) -> bool {
        self.started && is_timed(&self.now) && (self.held || is_true(&self.now, PAUSED))
    }

    fn tick_rate(&self) -> Option<Duration> {
        (self.runs() && !self.paused()).then_some(TICK)
    }

    /// The states it is in: its own, and `paused`.
    pub(crate) fn states(&self) -> EcoVec<Name> {
        state_of(&self.now)
            .into_iter()
            .chain(self.paused().then(|| Name::new(PAUSED)).flatten())
            .collect()
    }

    /// The state as `draw` receives it: with how long the clock has run in
    /// it, how long is left until its next timed event and whether it is
    /// paused.
    pub(crate) fn drawn(&self) -> Dict {
        let mut now = self.now.clone();
        now.insert("elapsed".into(), duration(self.spent));
        let left = next_of(&self.now).map_or(Value::None, |next| {
            duration(next.saturating_sub(self.spent))
        });
        now.insert("left".into(), left);
        now.insert(PAUSED.into(), Value::Bool(self.paused()));
        now
    }

    /// Records whether it could be drawn as it stands, or why not.
    pub(crate) fn drew(&mut self, failed: Option<EcoString>) {
        match failed {
            None => {
                self.pictured = self.spent;
                self.undrawn = None;
            }
            Some(why) => {
                let at = self.undrawn.as_ref().map_or(self.pictured, |(at, _)| *at);
                self.undrawn = Some((at, why));
            }
        }
    }

    /// Where it stood when it could last be drawn.
    pub(crate) fn pictured(&self) -> Self {
        let mut kept = self.clone();
        if let Some((at, _)) = &self.undrawn {
            kept.spent = *at;
        }
        kept
    }

    /// Whether a click starts it, as its start condition, rather than
    /// reaching the package as a click.
    fn waits(&self, subject: &Subject) -> bool {
        subject.starts == Starts::Click && (!self.started || self.ended)
    }

    /// Whether every event does to it what it does to `other`, which its
    /// clock may have run in longer.
    pub(crate) fn alike(&self, other: &Self, subject: &Subject) -> bool {
        self.started == other.started
            && self.waits(subject) == other.waits(subject)
            && self.now == other.now
    }

    /// What a click on it is to its package.
    pub(crate) fn clicked(&self, subject: &Subject) -> Happened {
        if self.waits(subject) {
            Happened::Start
        } else {
            Happened::Click
        }
    }

    /// Asks the package for its state after an event, `spent` into its
    /// state; the state it had stays where the package fails.
    fn answer(&mut self, happened: Happened, on: &mut Answer<'_>) -> bool {
        let mut event = Dict::new();
        let kind = match &happened {
            Happened::Start => "start",
            Happened::Time => "time",
            Happened::Click => "click",
            Happened::Input(..) => "input",
        };
        event.insert("kind".into(), Value::Str(kind.into()));
        if let Happened::Input(name, value) = &happened {
            event.insert("name".into(), Value::Str(name.clone()));
            event.insert("value".into(), value.clone());
        }
        event.insert("elapsed".into(), duration(self.spent));
        if let Some(next) = next_of(&self.now) {
            event.insert("left".into(), duration(next.saturating_sub(self.spent)));
        }
        let new = match on(&self.now, event) {
            Ok(new) => new,
            Err(problem) => {
                self.problem = Some(problem);
                return false;
            }
        };
        self.problem = None;
        // A click that changes nothing the clock counts, such as a score,
        // leaves the clock where it is.
        let same = [STATE, NEXT, RUNS]
            .iter()
            .all(|key| self.now.get(key) == new.get(key));
        if !same || matches!(happened, Happened::Start | Happened::Time) {
            self.spent = Duration::ZERO;
            self.last = None;
            // The new state was drawn at its start before it was taken.
            self.pictured = Duration::ZERO;
            self.undrawn = None;
        } else if is_true(&self.now, PAUSED) != is_true(&new, PAUSED) {
            // It counts on from here, not from its last tick.
            self.last = None;
        }
        let ends = matches!(happened, Happened::Time)
            || self.ended && !matches!(happened, Happened::Start);
        self.ended = ends && !is_timed(&new);
        self.now = new;
        true
    }

    /// An event of the exploration of a build, which no clock paces: a
    /// timed one comes when its state asked for it.
    pub(crate) fn happen(&mut self, happened: Happened, on: &mut Answer<'_>) -> bool {
        match happened {
            Happened::Time => self.spent = next_of(&self.now).unwrap_or(self.spent),
            Happened::Start => self.started = true,
            _ => {}
        }
        self.answer(happened, on)
    }

    /// Answers an event of the live runtime.
    pub(crate) fn deliver(&mut self, subject: &Subject, event: &Event, on: &mut Answer<'_>) {
        let waits = self.waits(subject);
        match event {
            Event::StepEnter(_) if subject.starts == Starts::Shown => self.started = true,
            // The click that starts it comes as a trigger too.
            Event::Pointer {
                kind: PointerKind::Click,
                ..
            } if !waits => {
                self.answer(Happened::Click, on);
            }
            Event::Key(Key::Enter | Key::Char(' ')) => {
                if waits {
                    self.start(on);
                } else {
                    self.answer(Happened::Click, on);
                }
            }
            Event::Triggered(Trigger::Click) => {
                if waits {
                    self.start(on);
                }
            }
            // Coming back to its step leaves it as its package paused it.
            Event::Triggered(Trigger::Step(_)) if self.started && is_true(&self.now, PAUSED) => {}
            Event::Triggered(_) => self.start(on),
            Event::Input { name, value } => {
                self.answer(Happened::Input(name.as_str().into(), from_plain(value)), on);
            }
            Event::Control(Control::Pause) => {
                if self.runs() && !self.paused() {
                    self.held = true;
                    self.last = None;
                }
            }
            Event::Control(Control::Resume) => {
                self.held = false;
                if is_true(&self.now, PAUSED) {
                    self.now.insert(PAUSED.into(), Value::Bool(false));
                }
                self.last = None;
            }
            Event::Tick(time) => self.tick(*time, on),
            _ => {}
        }
    }

    fn start(&mut self, on: &mut Answer<'_>) {
        let before = self.clone();
        self.started = true;
        self.held = false;
        if !self.answer(Happened::Start, on) {
            *self = Self {
                problem: self.problem.take(),
                ..before
            };
        }
    }

    fn tick(&mut self, time: SessionTime, on: &mut Answer<'_>) {
        if self.tick_rate().is_none() {
            return;
        }
        self.spent += self.last.map_or(TICK, |last| time.since(last));
        self.last = Some(time);
        for _ in 0..MAX_TURNS {
            let Some(next) = next_of(&self.now).filter(|next| self.spent >= *next) else {
                return;
            };
            let over = self.spent - next;
            self.spent = next;
            if !self.answer(Happened::Time, on) {
                return;
            }
            if self.tick_rate().is_none() {
                return;
            }
            self.spent = over;
            self.last = Some(time);
        }
        // Past the most events of a tick, the time left over is let go.
        if let Some(next) = next_of(&self.now) {
            self.spent = self.spent.min(next);
        }
    }

    /// Whether it still fits an element after an edit of its document: its
    /// state is one the package declares, with a value of the same kind for
    /// each key the element's first state has.
    fn fits(&self, subject: &Subject, states: &[Name]) -> bool {
        let kind = |value: &Value| match value {
            Value::Int(_) | Value::Float(_) => "number",
            other => other.type_name(),
        };
        state_of(&self.now).is_some_and(|state| states.contains(&state))
            && subject
                .first
                .iter()
                .all(|(key, first)| match self.now.get(key) {
                    // The core reads these, and a state may leave them out.
                    None => matches!(key.as_str(), NEXT | RUNS | PAUSED),
                    Some(now) => {
                        matches!(first, Value::None)
                            || matches!(now, Value::None)
                            || kind(first) == kind(now)
                    }
                })
    }

    pub(crate) fn view(&self, subject: &Subject) -> View {
        let mut view = View::new();
        view.states = self.states();
        for value in published(subject) {
            let now = match value.name.as_str() {
                "elapsed" => Some(Plain::Duration(Scalar::new(self.spent.as_secs_f64()))),
                "left" => Some(Plain::Duration(Scalar::new(
                    next_of(&self.now).map_or(0.0, |n| n.saturating_sub(self.spent).as_secs_f64()),
                ))),
                name => self.now.get(name).and_then(plain),
            };
            view.values.push((value.name, now.unwrap_or(value.default)));
        }
        view.kept = Some(self.encode());
        view.words = self.words.clone().or_else(|| subject.words.clone());
        view.problem = self
            .problem
            .clone()
            .or_else(|| self.undrawn.as_ref().map(|(_, why)| why.clone()));
        view
    }
}

/// A value of a state that other elements can bind: a number, a boolean or
/// a duration.
fn plain(value: &Value) -> Option<Plain> {
    Some(match value {
        Value::Int(n) => Plain::Int(*n),
        Value::Float(n) => Plain::Number(*n),
        Value::Bool(b) => Plain::Bool(*b),
        Value::Duration(d) => Plain::Duration(d.0),
        _ => return None,
    })
}

/// The values an element publishes: the numbers, booleans and durations of
/// its first state, then `elapsed`, how long its clock has run in its
/// state, and `left`, how long until its next timed event.
fn published(subject: &Subject) -> Vec<PublishedValue> {
    let mut out: Vec<PublishedValue> = Vec::new();
    let mut add = |name: &str, value: Plain| {
        let kind = match value {
            Plain::Bool(_) => ValueKind::Bool,
            Plain::Duration(_) => ValueKind::Duration,
            _ => ValueKind::Number,
        };
        if let Some(name) = Name::new(name)
            && !out.iter().any(|v| v.name == name)
        {
            out.push(PublishedValue::new(name, kind, value));
        }
    };
    for (name, value) in subject.first.iter() {
        if !matches!(name.as_str(), NEXT | RUNS | PAUSED)
            && let Some(value) = plain(value)
        {
            add(name, value);
        }
    }
    add("elapsed", Plain::Duration(Scalar::new(0.0)));
    let left = next_of(&subject.first).map_or(0.0, |next| next.as_secs_f64());
    add("left", Plain::Duration(Scalar::new(left)));
    out
}

/// The behaviour of a dynamic element of a package, but for what its
/// functions do (see the module docs).
#[derive(Debug, Clone)]
pub(crate) struct DynamicElement {
    pub element: Name,
    /// The states the package declares.
    pub states: EcoVec<Name>,
}

impl DynamicElement {
    fn kept(&self, fields: &Instance, state: &StateBlob) -> Option<(Subject, Kept)> {
        let subject = Subject::of(fields)?;
        let kept = Kept::decode(state).unwrap_or_else(|| Kept::first(&subject));
        Some((subject, kept))
    }
}

impl RuntimeBehaviour for DynamicElement {
    fn signature(&self, fields: &Instance) -> RuntimeSignature {
        let mut signature = RuntimeSignature::new().control(true).role(Role::Status);
        signature.states = self.states.clone();
        signature.states.extend(Name::new(PAUSED));
        if let Some(subject) = Subject::of(fields) {
            signature.values = published(&subject).into_iter().collect();
            // One that a click changes is something to press; what only
            // time changes is announced when asked.
            if subject.starts == Starts::Click {
                signature.role = Some(Role::Button);
            }
        }
        signature
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        // Its drawing and its content are its body, which evaluation makes.
        StaticFallback::default()
    }

    fn init(&self, fields: &Instance) -> StateBlob {
        Subject::of(fields).map_or_else(StateBlob::new, |s| Kept::first(&s).encode())
    }

    fn settle(&self, fields: &Instance, state: &mut StateBlob) {
        if let Some((subject, kept)) = self.kept(fields, state)
            && (Kept::decode(state).is_none() || !kept.fits(&subject, &self.states))
        {
            // It starts over, in the state it now starts in.
            *state = Kept::at(subject.first.clone(), subject.starts == Starts::Shown).encode();
        }
    }

    fn tick_rate(&self, fields: &Instance, state: &StateBlob) -> Option<Duration> {
        self.kept(fields, state)?.1.tick_rate()
    }

    fn view(&self, fields: &Instance, state: &StateBlob) -> View {
        match self.kept(fields, state) {
            Some((subject, kept)) => kept.view(&subject),
            None => View::new(),
        }
    }
}

/// Declares the dynamic elements of a package's manifest beside what else
/// it declares: their behaviour and states, and the elements the core makes
/// in them, the drawing and a block for each content field. `None` where
/// one is wrong, which is reported.
pub(super) fn declare(
    db: &dyn Db,
    package: &ComponentName,
    manifest: &PackageManifest,
    declarations: &mut Declarations,
) -> Option<Vec<DynamicElement>> {
    let mut out = Vec::new();
    let mut ok = true;
    for decl in &manifest.dynamic {
        let element = &decl.element.v;
        let mut wrong = |span, message: EcoString, hint: &str| {
            diag::report(
                db,
                prefixed(package, Diagnostic::error(span, message).with_hint(hint)),
            );
            ok = false;
        };
        let Some(schema) = declarations.elements.iter().find(|e| e.name == *element) else {
            wrong(
                decl.element.span,
                eco_format!("`[dynamic.{element}]` names no element of the package"),
                "declare it in the package's entry file with `#element`",
            );
            continue;
        };
        if let Some(text) = &decl.text {
            if let Some(other) = decl.draw.as_ref().or(decl.alt.as_ref()) {
                wrong(
                    other.span,
                    eco_format!("`{element}` shows a `text`, so it has no drawing"),
                    "keep `text` for an element in a line, or `draw` and `alt` for one that \
                     draws",
                );
                continue;
            }
            let content = schema.fields.iter().any(|f| f.ty == FieldType::Content);
            if schema.kind != ElementKind::Inline || content {
                wrong(
                    text.span,
                    eco_format!(
                        "`{element}`, a dynamic element that shows a `text`, is inline and has \
                         no fields of content"
                    ),
                    "its text is what it shows in its line; give it `kind: inline`, or use \
                     `draw` for a block",
                );
                continue;
            }
        } else if schema.kind != ElementKind::Block || matches!(schema.body, Body::Slots(_)) {
            wrong(
                decl.element.span,
                eco_format!("`{element}`, a dynamic element, is a block without slots"),
                "its content is what the package draws; give it `kind: block`, and a field of \
                 type `content` for each thing it shows beside its drawing, or `text` in \
                 `[dynamic]` for one that shows words in a line",
            );
            continue;
        }
        if schema.fields.iter().any(|f| f.name.as_str() == LANG) {
            wrong(
                decl.element.span,
                eco_format!("`{element}`, a dynamic element, has a field `lang`"),
                "its functions receive the project's language as `it.lang`; give the field \
                 another name, such as `language`",
            );
            continue;
        }
        if decl.states.is_empty() {
            wrong(
                decl.element.span,
                eco_format!("`{element}` has no states"),
                "a dynamic element is always in one of its `states`",
            );
            continue;
        }
        if let Some(state) = decl.states.iter().find(|s| s.v.as_str() == PAUSED) {
            wrong(
                state.span,
                "`paused` is a state every dynamic element has".into(),
                "an element is in it, with its own state, while its clock is held",
            );
            continue;
        }
        let mut parts = vec![element.clone()];
        let mut made = Vec::new();
        if decl.draw.is_some()
            && let Some(name) = drawing_name(element)
        {
            let mut drawing = ElementSchema::new(name.clone(), ElementKind::Block);
            drawing.fields = Name::new("alt")
                .map(|alt| FieldDecl::with_default(alt, FieldType::Str, Plain::None))
                .into_iter()
                .collect();
            drawing.body = Body::Content(ContentKind::Blocks);
            declarations
                .generators
                .push(GeneratorDecl::new(name.clone()).to_scale());
            parts.push(name);
            made.push(drawing);
        }
        for field in schema.fields.iter().filter(|f| f.ty == FieldType::Content) {
            if let Some(name) = part_name(element, &field.name) {
                let mut part = ElementSchema::new(name.clone(), ElementKind::Block);
                part.body = Body::Content(ContentKind::Blocks);
                parts.push(name);
                made.push(part);
            }
        }
        for schema in declarations.elements.make_mut() {
            if schema.name == *element {
                schema.body = Body::Content(match decl.text {
                    Some(_) => ContentKind::Inline,
                    None => ContentKind::Blocks,
                });
            }
        }
        declarations.elements.extend(made);
        // An entry of the insert menu writes no body for it, as the page
        // does not: the core makes its body.
        for entry in declarations.insert_entries.make_mut() {
            empty_bodies(&mut entry.call, element);
        }
        let states: EcoVec<Name> = decl.states.iter().map(|s| s.v.clone()).collect();
        for part in parts {
            declarations.states.push(StateDecl::new(
                part,
                states.iter().cloned().chain(Name::new(PAUSED)),
            ));
        }
        declarations.runtime.push(RuntimeDecl::new(element.clone()));
        out.push(DynamicElement {
            element: element.clone(),
            states,
        });
    }
    ok.then_some(out)
}

/// Gives the calls of `element` that an insert-menu entry writes without a
/// body an empty one, which the menu writes as no content.
fn empty_bodies(call: &mut InsertCall, element: &Name) {
    if call.element == *element {
        call.body.get_or_insert_with(EcoVec::new);
    }
    for piece in call.body.iter_mut().flat_map(|body| body.make_mut()) {
        if let InsertPiece::Call(inner) = piece {
            empty_bodies(inner, element);
        }
    }
}
