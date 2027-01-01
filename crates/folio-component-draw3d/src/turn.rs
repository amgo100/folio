//! Turning a drawing in a live presentation (SPEC §10.5, §13.11): by
//! dragging it, with the arrow keys once Tab has given it the focus, and to
//! the views it names (`views:`), on a step or a press of a button
//! (D-2269-1).

use std::time::Duration;

use ecow::{EcoString, eco_format};
use folio_component::{
    Event, Instance, Key, Name, PointerKind, PublishedValue, Role, RuntimeBehaviour,
    RuntimeSignature, SessionTime, StateBlob, StaticFallback, Target, Value, ValueKind, View,
};

use crate::scene::number;
use crate::space::Turn;
use crate::{AZIMUTH, ELEVATION, name};

/// How many degrees a drag of a point turns it.
const PER_POINT: f64 = 0.6;
/// How many degrees an arrow key turns it.
const PER_KEY: f64 = 5.0;
/// How long it takes to turn to a view, in microseconds.
const TURNING: u64 = 800_000;
/// How often it is drawn meanwhile.
const FRAME: Duration = Duration::from_micros(16_667);

/// The state while it is dragged.
pub(crate) const DRAGGING: &str = "dragging";
/// The state while it has the focus.
pub(crate) const FOCUSED: &str = "focused";

/// The behaviour of a drawing that can be turned.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Turning;

/// Whether a drawing can be turned: `rotate: true`.
pub(crate) fn turns(fields: &Instance) -> bool {
    matches!(fields.field("rotate"), Some(Value::Bool(true)))
}

/// The angle a field gives, in degrees: the default where it is not given,
/// and `None` where it holds something else, or an elevation past straight
/// above or below.
pub(crate) fn start(fields: &Instance, field: &str) -> Option<f64> {
    match fields.field(field) {
        None | Some(Value::None) => Some(if field == "azimuth" {
            AZIMUTH
        } else {
            ELEVATION
        }),
        Some(value) => angle(field, value),
    }
}

/// The angle a value gives `field`, in degrees.
fn angle(field: &str, value: &Value) -> Option<f64> {
    let angle = match value {
        Value::Angle(radians) => {
            // As written: an angle in degrees goes through radians.
            Some((radians.get().to_degrees() * 1e9).round() / 1e9).filter(|a| a.is_finite())
        }
        value => number(value),
    };
    angle.filter(|angle| field == "azimuth" || angle.abs() <= 90.0)
}

/// How it is turned at the start: from where a static target shows it.
pub(crate) fn start_turn(fields: &Instance) -> Turn {
    settled(Turn {
        azimuth: start(fields, "azimuth").unwrap_or(AZIMUTH),
        elevation: start(fields, "elevation").unwrap_or(ELEVATION),
    })
}

/// A view the drawing names, which it turns to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Named {
    turn: Turn,
    when: When,
}

/// What turns a drawing to a view.
#[derive(Debug, Clone, PartialEq)]
enum When {
    /// A step of its slide.
    Step(i64),
    /// A press of a button: the name that the core sends its count by, the
    /// keys from the field to the start condition.
    Press(Name),
}

/// The views a drawing names, in the order written, or what is wrong with
/// the first that cannot be read.
///
/// An angle that one leaves out is that of `own`.
pub(crate) fn views(fields: &Instance, own: Turn) -> Result<Vec<Named>, EcoString> {
    let pairs = match fields.field("views") {
        None | Some(Value::None) => return Ok(Vec::new()),
        Some(Value::Dict(pairs)) => pairs,
        // `()` is an empty array.
        Some(Value::Array(items)) if items.is_empty() => return Ok(Vec::new()),
        Some(_) => {
            return Err(
                "`views` names views, such as `(side: (azimuth: 0deg, start: on-step(2)))`".into(),
            );
        }
    };
    if !turns(fields) {
        return Err("a drawing turns to its `views` only with `rotate: true`".into());
    }
    pairs
        .iter()
        .map(|(name, view)| {
            let Value::Dict(parts) = view else {
                return Err(eco_format!(
                    "the view `{name}` is a dictionary, such as `(azimuth: 0deg, start: \
                     on-step(2))`"
                ));
            };
            let mut turn = own;
            let mut when = None;
            for (key, value) in parts {
                match key.as_str() {
                    "azimuth" => {
                        turn.azimuth = angle("azimuth", value).ok_or_else(|| {
                            eco_format!("the view `{name}`: `azimuth` is an angle, such as `30deg`")
                        })?;
                    }
                    "elevation" => {
                        turn.elevation = angle("elevation", value).ok_or_else(|| {
                            eco_format!(
                                "the view `{name}`: `elevation` is an angle from `-90deg` to \
                                 `90deg`"
                            )
                        })?;
                    }
                    "start" => when = when_of(name, value),
                    _ => {
                        return Err(eco_format!(
                            "the view `{name}` has no `{key}`: it holds `azimuth`, `elevation` \
                             and `start`"
                        ));
                    }
                }
            }
            let when = when.ok_or_else(|| {
                eco_format!(
                    "the view `{name}` says what turns the drawing to it: `start: on-step(n)`, \
                     or `start: on(<label>)` with the label of a button"
                )
            })?;
            Ok(Named {
                turn: settled(turn),
                when,
            })
        })
        .collect()
}

/// What a start condition of the view `name` turns to it on.
fn when_of(name: &Name, start: &Value) -> Option<When> {
    let Value::Dict(parts) = start else {
        return None;
    };
    let part = |key: &str| Some(&parts.iter().find(|(k, _)| k.as_str() == key)?.1);
    match (part("trigger")?, part("step"), part("target")) {
        (Value::Str(kind), Some(Value::Int(step)), _) if kind == "on-step" => {
            Some(When::Step(*step))
        }
        (Value::Str(kind), _, Some(Value::Str(_))) if kind == "on" => {
            Name::new(&format!("views-{name}-start")).map(When::Press)
        }
        _ => None,
    }
}

/// The view that the steps up to `step` turn to, with the step that names it:
/// that of the latest, or the drawing's own before the first, with 0.
fn on_step(own: Turn, views: &[Named], step: u32) -> Option<(i64, Turn)> {
    let steps = || {
        views.iter().filter_map(|view| match view.when {
            When::Step(at) => Some((at, view.turn)),
            When::Press(_) => None,
        })
    };
    steps().next()?;
    let passed = steps().filter(|(at, _)| *at <= i64::from(step));
    Some(passed.max_by_key(|(at, _)| *at).unwrap_or((0, own)))
}

/// How a view of a drawing turns it.
pub(crate) fn turned(view: &View) -> Option<Turn> {
    Some(Turn {
        azimuth: number(view.get("azimuth")?)?,
        elevation: number(view.get("elevation")?)?,
    })
}

/// How a drawing stands in a live session.
#[derive(Debug, Clone, PartialEq)]
struct Live {
    turn: Turn,
    /// The angles that inputs linked with the drawing's fields have set
    /// (D-2272-1), which are its own in place of its fields'.
    set: [Option<f64>; 2],
    /// Whether it has been turned from its own angles, by hand or to a view.
    turned: bool,
    /// Where the pointer that drags it was.
    held: Option<(f64, f64)>,
    focused: bool,
    /// The turn to a view under way.
    going: Option<Going>,
    /// The step whose view it turned to last, 0 for its own before the
    /// first, while its slide is shown.
    step: Option<i64>,
    /// The most presses seen of the button of each view that was pressed,
    /// by a hash of the bound name, which an edit of the views keeps. A count
    /// that the button's hiding resets, and that its showing brings back, is
    /// no press.
    presses: Vec<(u64, i64)>,
}

/// A turn to a view under way.
#[derive(Debug, Copy, Clone, PartialEq)]
struct Going {
    from: Turn,
    to: Turn,
    /// When it began: at its first tick.
    since: Option<SessionTime>,
}

impl Going {
    /// How it is turned at a time, and whether it has arrived.
    fn at(self, now: SessionTime) -> (Turn, bool) {
        let begun = self.since.unwrap_or(now);
        let past = now.as_micros().saturating_sub(begun.as_micros());
        if past >= TURNING {
            return (self.to, true);
        }
        let t = past as f64 / TURNING as f64;
        let t = t * t * (3.0 - 2.0 * t);
        // The shorter way round.
        let mut round = self.to.azimuth - self.from.azimuth;
        if round > 180.0 {
            round -= 360.0;
        } else if round < -180.0 {
            round += 360.0;
        }
        let turn = Turn {
            azimuth: self.from.azimuth + round * t,
            elevation: self.from.elevation + (self.to.elevation - self.from.elevation) * t,
        };
        (settled(turn), false)
    }
}

/// Reads the parts of a state.
struct Parts<'a>(std::slice::ChunksExact<'a, u8>);

impl Parts<'_> {
    fn bytes(&mut self) -> Option<[u8; 8]> {
        self.0.next()?.try_into().ok()
    }

    fn number(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.bytes()?)).filter(|value| value.is_finite())
    }

    fn turn(&mut self) -> Option<Turn> {
        Some(settled(Turn {
            azimuth: self.number()?,
            elevation: self.number()?,
        }))
    }
}

impl Live {
    fn start(fields: &Instance) -> Self {
        Self {
            turn: start_turn(fields),
            set: [None; 2],
            turned: false,
            held: None,
            focused: false,
            going: None,
            step: None,
            presses: Vec::new(),
        }
    }

    fn encode(&self) -> StateBlob {
        let since = self.going.and_then(|going| going.since);
        let flags = [
            self.held.is_some(),
            self.focused,
            self.going.is_some(),
            since.is_some(),
            self.step.is_some(),
            self.turned,
            self.set[0].is_some(),
            self.set[1].is_some(),
        ];
        let mut bytes =
            vec![(flags.iter().enumerate()).fold(0, |bits, (i, flag)| bits | u8::from(*flag) << i)];
        let mut push = |value: f64| bytes.extend(value.to_le_bytes());
        push(self.turn.azimuth);
        push(self.turn.elevation);
        if let Some((x, y)) = self.held {
            push(x);
            push(y);
        }
        let turns = [self.going.map(|g| g.from), self.going.map(|g| g.to)];
        for turn in turns.into_iter().flatten() {
            push(turn.azimuth);
            push(turn.elevation);
        }
        if let Some(since) = since {
            bytes.extend(since.as_micros().to_le_bytes());
        }
        if let Some(step) = self.step {
            bytes.extend(step.to_le_bytes());
        }
        for angle in self.set.into_iter().flatten() {
            bytes.extend(angle.to_le_bytes());
        }
        for (button, count) in &self.presses {
            bytes.extend(button.to_le_bytes());
            bytes.extend(count.to_le_bytes());
        }
        StateBlob::from_bytes(&bytes)
    }

    fn decode(fields: &Instance, state: &StateBlob) -> Self {
        let read = || {
            let (flags, rest) = state.bytes().split_first()?;
            let flag = |i: u8| flags >> i & 1 != 0;
            let mut parts = Parts(rest.chunks_exact(8));
            let turn = parts.turn()?;
            let held = match flag(0) {
                true => Some((parts.number()?, parts.number()?)),
                false => None,
            };
            let mut going = match flag(2) {
                true => Some(Going {
                    from: parts.turn()?,
                    to: parts.turn()?,
                    since: None,
                }),
                false => None,
            };
            if let (Some(going), true) = (&mut going, flag(3)) {
                let since = u64::from_le_bytes(parts.bytes()?);
                going.since = Some(SessionTime::from_micros(since));
            }
            let step = match flag(4) {
                true => Some(i64::from_le_bytes(parts.bytes()?)),
                false => None,
            };
            let mut set = [None; 2];
            for (angle, bit) in set.iter_mut().zip([6, 7]) {
                if flag(bit) {
                    *angle = Some(parts.number()?);
                }
            }
            let mut presses = Vec::new();
            while let (Some(button), Some(count)) = (parts.bytes(), parts.bytes()) {
                presses.push((u64::from_le_bytes(button), i64::from_le_bytes(count)));
            }
            Some(Self {
                turn,
                set,
                turned: flag(5),
                held,
                focused: flag(1),
                going,
                step,
                presses,
            })
        };
        read().unwrap_or_else(|| Self::start(fields))
    }

    /// Its own angles: those its fields give, or that linked inputs set.
    fn own(&self, fields: &Instance) -> Turn {
        let start = start_turn(fields);
        settled(Turn {
            azimuth: self.set[0].unwrap_or(start.azimuth),
            elevation: self.set[1].unwrap_or(start.elevation),
        })
    }

    /// A linked input sets one of its own angles, to which it goes at once.
    /// A turn to a view goes on, in the other angle.
    fn set(&mut self, name: &str, value: f64) {
        let angle = |turn: &mut Turn| {
            match name {
                "azimuth" => turn.azimuth = value,
                _ => turn.elevation = value,
            }
            *turn = settled(*turn);
        };
        match name {
            "azimuth" => self.set[0] = Some(value),
            "elevation" => self.set[1] = Some(value),
            _ => return,
        }
        angle(&mut self.turn);
        if let Some(going) = &mut self.going {
            angle(&mut going.from);
            angle(&mut going.to);
        }
    }

    /// Begins to turn to a view, unless it is there.
    fn go(&mut self, to: Turn) {
        self.turned = true;
        self.going = (self.turn != to).then_some(Going {
            from: self.turn,
            to,
            since: None,
        });
    }

    /// A step of its slide is shown: it turns to the view that holds there,
    /// with the step that names it, where that is another step than the last
    /// one's, and stands there at once as the slide comes in.
    fn step(&mut self, view: Option<(i64, Turn)>) {
        let last = self.step;
        self.step = view.map(|(at, _)| at);
        match (view, last) {
            (Some((_, view)), None) => {
                self.turned = true;
                self.turn = view;
                self.going = None;
            }
            (Some((at, view)), Some(last)) if last != at => self.go(view),
            _ => {}
        }
    }

    /// A bound value came: the count of presses of a view's button.
    fn pressed(&mut self, views: &[Named], name: &Name, count: i64) {
        let of_it = |view: &&Named| matches!(&view.when, When::Press(of) if of == name);
        let Some(view) = views.iter().find(of_it) else {
            return;
        };
        let button = hash(name.as_str());
        let seen = match self.presses.iter().position(|(b, _)| *b == button) {
            Some(i) => i,
            None => {
                self.presses.push((button, 0));
                self.presses.len() - 1
            }
        };
        if count > self.presses[seen].1 {
            self.presses[seen].1 = count;
            self.go(view.turn);
        }
    }

    /// Turns what is seen `right` and `down` by some degrees.
    fn by(&mut self, right: f64, down: f64) {
        self.turned = true;
        self.turn = settled(Turn {
            azimuth: self.turn.azimuth - right,
            elevation: self.turn.elevation + down,
        });
    }
}

/// The FNV-1a hash of a text, the same on every machine.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// An azimuth from 0 to 360 degrees, and an elevation from straight below to
/// straight above.
fn settled(turn: Turn) -> Turn {
    let azimuth = libm::fmod(turn.azimuth, 360.0);
    let azimuth = if azimuth < 0.0 {
        azimuth + 360.0
    } else {
        azimuth
    };
    Turn {
        azimuth: if azimuth >= 360.0 { 0.0 } else { azimuth },
        elevation: turn.elevation.clamp(-90.0, 90.0),
    }
}

impl RuntimeBehaviour for Turning {
    fn signature(&self, fields: &Instance) -> RuntimeSignature {
        let turn = Live::start(fields).turn;
        let angle = |field: &str, at: f64, (least, most): (f64, f64)| {
            PublishedValue::new(name(field), ValueKind::Number, Value::Number(at.into()))
                .unit("deg")
                .range(least, most)
                .linked()
        };
        RuntimeSignature::new()
            .state(name(DRAGGING))
            .state(name(FOCUSED))
            .value(angle("azimuth", turn.azimuth, (0.0, 360.0)).period(360.0))
            .value(angle("elevation", turn.elevation, (-90.0, 90.0)))
            .role(Role::Slider)
            // The arrows go on moving the deck after a drag.
            .focus_by_tab(true)
            .passes_clicks(true)
    }

    fn runs(&self, fields: &Instance) -> bool {
        turns(fields)
    }

    /// Nothing beside its drawing, which every target shows.
    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn init(&self, fields: &Instance) -> StateBlob {
        Live::start(fields).encode()
    }

    fn on_event(&self, fields: &Instance, state: &mut StateBlob, event: &Event) {
        let mut live = Live::decode(fields, state);
        match event {
            Event::Pointer { kind, pos } => {
                let at = (pos.x.to_pt(), pos.y.to_pt());
                match (kind, live.held) {
                    (PointerKind::Down, _) => {
                        live.going = None;
                        live.held = Some(at);
                    }
                    (PointerKind::Move, Some(from)) => {
                        live.going = None;
                        live.by((at.0 - from.0) * PER_POINT, (at.1 - from.1) * PER_POINT);
                        live.held = Some(at);
                    }
                    (PointerKind::Up, _) => live.held = None,
                    _ => {}
                }
            }
            Event::Key(key) => {
                let by = match key {
                    Key::Left => Some((-PER_KEY, 0.0)),
                    Key::Right => Some((PER_KEY, 0.0)),
                    Key::Up => Some((0.0, -PER_KEY)),
                    Key::Down => Some((0.0, PER_KEY)),
                    _ => None,
                };
                if let Some((right, down)) = by {
                    live.going = None;
                    live.by(right, down);
                } else if *key == Key::Home {
                    live.going = None;
                    live.turned = false;
                    live.turn = live.own(fields);
                }
            }
            Event::Focus(focused) => live.focused = *focused,
            Event::StepEnter(step) => {
                let own = live.own(fields);
                live.step(on_step(own, &views(fields, own).unwrap_or_default(), *step));
            }
            Event::SlideLeave => {
                live.held = None;
                live.step = None;
                if let Some(going) = live.going.take() {
                    live.turn = going.to;
                }
            }
            Event::Input {
                name,
                value: Value::Int(count),
            } => {
                let views = views(fields, live.own(fields)).unwrap_or_default();
                live.pressed(&views, name, *count);
            }
            Event::Set { name, value } if value.is_finite() => live.set(name.as_str(), *value),
            Event::Tick(now) => {
                if let Some(going) = &mut live.going {
                    going.since.get_or_insert(*now);
                    let (turn, arrived) = going.at(*now);
                    live.turn = turn;
                    if arrived {
                        live.going = None;
                    }
                }
            }
            _ => {}
        }
        *state = live.encode();
    }

    /// Ticks while it turns to a view.
    fn tick_rate(&self, fields: &Instance, state: &StateBlob) -> Option<Duration> {
        Live::decode(fields, state).going.map(|_| FRAME)
    }

    /// One that was not turned takes the angles its fields give now. What
    /// inputs set may be linked no more: the core sets it again where it is.
    fn settle(&self, fields: &Instance, state: &mut StateBlob) {
        let mut live = Live::decode(fields, state);
        live.set = [None; 2];
        if !live.turned {
            live.turn = start_turn(fields);
        }
        *state = live.encode();
    }

    fn view(&self, fields: &Instance, state: &StateBlob) -> View {
        let live = Live::decode(fields, state);
        let mut view = View::new()
            .given(!live.turned || live.turn == live.own(fields))
            .value(name("azimuth"), Value::Number(live.turn.azimuth.into()))
            .value(name("elevation"), Value::Number(live.turn.elevation.into()));
        if live.held.is_some() {
            view = view.state(name(DRAGGING));
        }
        if live.focused {
            view = view.state(name(FOCUSED));
        }
        view
    }
}
