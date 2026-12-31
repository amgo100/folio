//! Turning a drawing in a live presentation (SPEC §10.5, §13.11): by
//! dragging it, or with the arrow keys once Tab has given it the focus.

use folio_component::{
    Event, Instance, Key, PointerKind, PublishedValue, Role, RuntimeBehaviour, RuntimeSignature,
    StateBlob, StaticFallback, Target, Value, ValueKind, View,
};

use crate::scene::number;
use crate::space::Turn;
use crate::{AZIMUTH, ELEVATION, name};

/// How many degrees a drag of a point turns it.
const PER_POINT: f64 = 0.6;
/// How many degrees an arrow key turns it.
const PER_KEY: f64 = 5.0;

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
    let angle = match fields.field(field) {
        None | Some(Value::None) => Some(if field == "azimuth" {
            AZIMUTH
        } else {
            ELEVATION
        }),
        Some(Value::Angle(radians)) => {
            // As written: an angle in degrees goes through radians.
            Some((radians.get().to_degrees() * 1e9).round() / 1e9).filter(|a| a.is_finite())
        }
        Some(value) => number(value),
    };
    angle.filter(|angle| field == "azimuth" || angle.abs() <= 90.0)
}

/// How a view of a drawing turns it.
pub(crate) fn turned(view: &View) -> Option<Turn> {
    Some(Turn {
        azimuth: number(view.get("azimuth")?)?,
        elevation: number(view.get("elevation")?)?,
    })
}

/// How a drawing stands in a live session.
#[derive(Debug, Copy, Clone, PartialEq)]
struct Live {
    turn: Turn,
    /// Where the pointer that drags it was.
    held: Option<(f64, f64)>,
    focused: bool,
}

impl Live {
    fn start(fields: &Instance) -> Self {
        Self {
            turn: settled(Turn {
                azimuth: start(fields, "azimuth").unwrap_or(AZIMUTH),
                elevation: start(fields, "elevation").unwrap_or(ELEVATION),
            }),
            held: None,
            focused: false,
        }
    }

    fn encode(self) -> StateBlob {
        let (x, y) = self.held.unwrap_or_default();
        let mut bytes = vec![u8::from(self.held.is_some()) | u8::from(self.focused) << 1];
        for value in [self.turn.azimuth, self.turn.elevation, x, y] {
            bytes.extend(value.to_le_bytes());
        }
        StateBlob::from_bytes(&bytes)
    }

    fn decode(fields: &Instance, state: &StateBlob) -> Self {
        let read = || {
            let (flags, rest) = state.bytes().split_first()?;
            let mut values = rest
                .chunks_exact(8)
                .map(|bytes| f64::from_le_bytes(bytes.try_into().expect("eight bytes")))
                .map(|value| value.is_finite().then_some(value));
            let mut next = || values.next().flatten();
            let (azimuth, elevation, x, y) = (next()?, next()?, next()?, next()?);
            Some(Self {
                turn: settled(Turn { azimuth, elevation }),
                held: (flags & 1 != 0).then_some((x, y)),
                focused: flags & 2 != 0,
            })
        };
        read().unwrap_or_else(|| Self::start(fields))
    }

    /// Turns what is seen `right` and `down` by some degrees.
    fn by(&mut self, right: f64, down: f64) {
        self.turn = settled(Turn {
            azimuth: self.turn.azimuth - right,
            elevation: self.turn.elevation + down,
        });
    }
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
        };
        RuntimeSignature::new()
            .state(name(DRAGGING))
            .state(name(FOCUSED))
            .value(angle("azimuth", turn.azimuth, (0.0, 360.0)))
            .value(angle("elevation", turn.elevation, (-90.0, 90.0)))
            .role(Role::Slider)
            // The arrows go on moving the deck after a drag.
            .focus_by_tab(true)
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
                    (PointerKind::Down, _) => live.held = Some(at),
                    (PointerKind::Move, Some(from)) => {
                        live.by((at.0 - from.0) * PER_POINT, (at.1 - from.1) * PER_POINT);
                        live.held = Some(at);
                    }
                    (PointerKind::Up, _) => live.held = None,
                    _ => {}
                }
            }
            Event::Key(key) => match key {
                Key::Left => live.by(-PER_KEY, 0.0),
                Key::Right => live.by(PER_KEY, 0.0),
                Key::Up => live.by(0.0, -PER_KEY),
                Key::Down => live.by(0.0, PER_KEY),
                Key::Home => live.turn = Live::start(fields).turn,
                _ => {}
            },
            Event::Focus(focused) => live.focused = *focused,
            Event::SlideLeave => live.held = None,
            _ => {}
        }
        *state = live.encode();
    }

    fn settle(&self, fields: &Instance, state: &mut StateBlob) {
        *state = Live::decode(fields, state).encode();
    }

    fn view(&self, fields: &Instance, state: &StateBlob) -> View {
        let live = Live::decode(fields, state);
        let mut view = View::new()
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
