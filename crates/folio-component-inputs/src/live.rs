//! The live half of the controls (SPEC §10.5, §13.5): their state in a
//! live presentation, how pointer input and keys change it, and the view
//! that publishes it.
//!
//! A control's state is its value, the width of its reserved box (from
//! `Resize`), and whether it has the focus and whether it is being
//! dragged. Every call is pure: the state follows from the fields and the
//! events alone, so that replaying a session's log reproduces it.

use ecow::EcoString;
use folio_component::{Event, Instance, Key, PointerKind, Scalar, StateBlob, Value, View};

use super::{Control, bounds, chosen, name, number, options, start};

/// The length of an encoded state: a byte of flags, the value, the box's
/// width and the key of a choice's option.
const LEN: usize = 25;

/// The flag of a control that has the focus.
const FOCUSED: u8 = 1;
/// The flag of a slider being dragged, or a stepper pressed.
const DRAGGING: u8 = 2;
/// The flag of a control whose value pointer input or a key has changed.
const MOVED: u8 = 4;

/// The live state of a control.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(crate) struct Live {
    /// Whether it has the focus.
    focused: bool,
    /// Whether a slider is being dragged, or a stepper pressed: from
    /// `Down` until `Up`.
    dragging: bool,
    /// Whether pointer input or a key has changed its value: until then it
    /// follows its fields' value across recompiles.
    moved: bool,
    /// Its value: a slider's or stepper's number, a toggle's 1 or 0, the
    /// index of a choice's option (or -1 for the option its fields name),
    /// or a button's press count.
    value: f64,
    /// The width of its reserved box in points, 0 until it is known.
    width: f64,
    /// A choice's option by its text's hash, so that an option moved by
    /// an edit of `options` stays chosen.
    key: u64,
}

impl Live {
    /// The state a control starts in: its value as its fields give it,
    /// which its view publishes as its signature's default.
    pub(crate) fn start(control: Control, fields: &Instance) -> Self {
        let value = match control {
            Control::Slider | Control::Stepper => start(fields),
            Control::Toggle => f64::from(u8::from(matches!(
                fields.field("value"),
                Some(Value::Bool(true))
            ))),
            Control::Choice => -1.0,
            Control::Button => 0.0,
        };
        Self {
            focused: false,
            dragging: false,
            moved: false,
            value,
            width: 0.0,
            key: 0,
        }
    }

    /// The state that a blob holds, or the starting state where it holds
    /// none (a blob of another length).
    pub(crate) fn decode(control: Control, fields: &Instance, state: &StateBlob) -> Self {
        let bytes = state.bytes();
        if bytes.len() != LEN {
            return Self::start(control, fields);
        }
        let float = |at: usize| {
            let mut buf = [0; 8];
            buf.copy_from_slice(&bytes[at..at + 8]);
            f64::from_le_bytes(buf)
        };
        let mut live = Self {
            focused: bytes[0] & FOCUSED != 0,
            dragging: bytes[0] & DRAGGING != 0,
            moved: bytes[0] & MOVED != 0,
            value: float(1),
            width: float(9),
            key: u64::from_le_bytes(bytes[17..25].try_into().unwrap_or([0; 8])),
        };
        live.settle(control, fields);
        live
    }

    /// Brings a state kept across a recompile within the control's fields
    /// now (SPEC §10.5, "Persistence"): a control nobody has moved takes
    /// its fields' value; a moved number goes on to its grid and into its
    /// range; a chosen option is found again by its text, and one no longer
    /// there gives way to the option the fields name.
    fn settle(&mut self, control: Control, fields: &Instance) {
        if !self.moved && !matches!(control, Control::Button) {
            self.value = Self::start(control, fields).value;
        } else {
            match control {
                Control::Slider | Control::Stepper => self.value = snap(fields, self.value),
                Control::Choice if self.value >= 0.0 => {
                    let options = options(fields);
                    let kept = options
                        .get(self.value as usize)
                        .is_some_and(|o| hash(o) == self.key);
                    if kept {
                        return self.settle_drag(fields);
                    }
                    match options.iter().position(|o| hash(o) == self.key) {
                        Some(at) => self.value = at as f64,
                        None => {
                            self.value = -1.0;
                            self.moved = false;
                        }
                    }
                }
                _ => {}
            }
        }
        self.settle_drag(fields);
    }

    /// A disabled control is not dragged.
    fn settle_drag(&mut self, fields: &Instance) {
        if disabled(fields) {
            self.dragging = false;
        }
    }

    /// The state as a blob.
    pub(crate) fn encode(&self) -> StateBlob {
        let mut bytes = [0; LEN];
        bytes[0] = (u8::from(self.focused) * FOCUSED)
            | (u8::from(self.dragging) * DRAGGING)
            | (u8::from(self.moved) * MOVED);
        bytes[1..9].copy_from_slice(&self.value.to_le_bytes());
        bytes[9..17].copy_from_slice(&self.width.to_le_bytes());
        bytes[17..25].copy_from_slice(&self.key.to_le_bytes());
        StateBlob::from_bytes(&bytes)
    }

    /// What the control publishes: its states and its value.
    pub(crate) fn view(&self, control: Control, fields: &Instance) -> View {
        let mut view = View::new();
        if disabled(fields) {
            view = view.state(name("disabled"));
        } else if self.focused {
            view = view.state(name("focused"));
        }
        if self.dragging && matches!(control, Control::Slider | Control::Stepper) {
            view = view.state(name("dragging"));
        }
        let value = match control {
            Control::Slider | Control::Stepper => Value::Number(Scalar::new(self.value)),
            Control::Toggle => Value::Bool(self.value != 0.0),
            Control::Choice => self.option(fields).map_or(Value::None, Value::Str),
            Control::Button => Value::Int(self.value as i64),
        };
        let published = if matches!(control, Control::Button) {
            "presses"
        } else {
            "value"
        };
        view.value(name(published), value)
    }

    /// Changes the state in answer to an event.
    ///
    /// A control is moved once an event changes its published value, or a
    /// choice goes to another option, and stays moved: a slider pressed
    /// where it stands, so that its value does not change, still follows
    /// its fields.
    pub(crate) fn on_event(&mut self, control: Control, fields: &Instance, event: &Event) {
        let (before, index) = (self.view(control, fields).values, self.value);
        self.handle(control, fields, event);
        // A choice also counts as moved when it goes to another copy of a
        // repeated option, which publishes the same text.
        let to_another = matches!(control, Control::Choice) && self.value != index;
        if to_another || self.view(control, fields).values != before {
            self.moved = true;
        }
        if let (Control::Choice, Some(option)) = (control, self.option(fields))
            && self.value >= 0.0
        {
            self.key = hash(&option);
        }
    }

    /// Changes the state for one event, without marking it moved.
    fn handle(&mut self, control: Control, fields: &Instance, event: &Event) {
        match event {
            Event::Resize(size) => {
                let width = size.width.get();
                self.width = if width.is_finite() && width > 0.0 {
                    width
                } else {
                    0.0
                };
            }
            Event::Focus(focused) => {
                self.focused = *focused;
                if !focused {
                    self.dragging = false;
                }
            }
            Event::SlideLeave => {
                self.focused = false;
                self.dragging = false;
            }
            // Another step ends a drag: one that hides the control takes
            // the pointer from it without an `Up`.
            Event::StepLeave(_) => self.dragging = false,
            // A disabled one too: the reader cannot move it, and it goes on
            // showing what it is linked with.
            Event::Set { name, value } => {
                if name.as_str() == "value" && matches!(control, Control::Slider | Control::Stepper)
                {
                    self.set_number(fields, *value);
                }
            }
            _ if disabled(fields) => self.dragging = false,
            Event::Pointer { kind, pos } => self.pointer(control, fields, *kind, pos.x.get()),
            Event::Key(key) => self.key(control, fields, *key),
            _ => {}
        }
    }

    /// Pointer input at `x` points from the left of the box.
    fn pointer(&mut self, control: Control, fields: &Instance, kind: PointerKind, x: f64) {
        match (control, kind) {
            (Control::Slider, PointerKind::Down) => {
                self.dragging = true;
                self.slide_to(fields, x);
            }
            (Control::Slider, PointerKind::Move) if self.dragging => self.slide_to(fields, x),
            (Control::Slider, PointerKind::Up) if self.dragging => {
                self.slide_to(fields, x);
                self.dragging = false;
            }
            (Control::Stepper, PointerKind::Down) => self.dragging = true,
            (Control::Stepper | Control::Slider, PointerKind::Up) => self.dragging = false,
            (Control::Stepper, PointerKind::Click) => {
                // The left half steps down, the right half up; with no box
                // known, a click steps up.
                let down = self.width > 0.0 && x < self.width / 2.0;
                self.step_by(fields, if down { -1.0 } else { 1.0 });
            }
            (Control::Toggle | Control::Choice | Control::Button, PointerKind::Click) => {
                self.press(control, fields);
            }
            _ => {}
        }
    }

    /// A key, which the session delivers only while the control has the
    /// focus.
    fn key(&mut self, control: Control, fields: &Instance, key: Key) {
        match control {
            Control::Slider | Control::Stepper => match key {
                Key::Right | Key::Up => self.step_by(fields, 1.0),
                Key::Left | Key::Down => self.step_by(fields, -1.0),
                Key::PageUp => self.step_by(fields, 10.0),
                Key::PageDown => self.step_by(fields, -10.0),
                Key::Home => self.set_number(fields, bounds(fields).0),
                Key::End => self.set_number(fields, bounds(fields).1),
                _ => {}
            },
            Control::Choice => {
                let count = options(fields).len();
                if count == 0 {
                    return;
                }
                let at = self.index(fields);
                let to = match key {
                    Key::Right | Key::Down | Key::Enter | Key::Char(' ') => {
                        at.map_or(0, |at| (at + 1) % count)
                    }
                    Key::Left | Key::Up => at.map_or(count - 1, |at| (at + count - 1) % count),
                    Key::Home => 0,
                    Key::End => count - 1,
                    _ => return,
                };
                self.value = to as f64;
            }
            Control::Toggle | Control::Button => {
                if matches!(key, Key::Enter | Key::Char(' ')) {
                    self.press(control, fields);
                }
            }
        }
    }

    /// A click, Enter or Space on a toggle, a choice or a button: the
    /// toggle flips, the choice moves to its next option, round from the
    /// last to the first, and the button counts a press.
    fn press(&mut self, control: Control, fields: &Instance) {
        match control {
            Control::Toggle => self.value = if self.value != 0.0 { 0.0 } else { 1.0 },
            Control::Choice => {
                let count = options(fields).len();
                if count > 0 {
                    self.value = self.index(fields).map_or(0, |at| (at + 1) % count) as f64;
                }
            }
            // A count past 2^53 stays there, where a float stops counting.
            Control::Button => self.value = (self.value + 1.0).min(MAX_PRESSES),
            Control::Slider | Control::Stepper => {}
        }
    }

    /// The index of a choice's option now; `None` while it shows a
    /// `value` that is none of its options (which the lint reports), so
    /// that the first press goes to the first option.
    fn index(&self, fields: &Instance) -> Option<usize> {
        if self.value >= 0.0 {
            return Some(self.value as usize);
        }
        let options = options(fields);
        chosen(fields).and_then(|c| options.iter().position(|o| *o == c))
    }

    /// The option a choice publishes now: the one its fields name until
    /// it moves.
    fn option(&self, fields: &Instance) -> Option<EcoString> {
        match self.index(fields) {
            Some(at) if self.value >= 0.0 => options(fields).get(at).cloned(),
            _ => chosen(fields),
        }
    }

    /// Moves a slider to the value at `x` along its box, the left edge its
    /// least value and the right edge its greatest; nothing while the box
    /// is not known.
    fn slide_to(&mut self, fields: &Instance, x: f64) {
        let (min, max) = bounds(fields);
        if self.width <= 0.0 || !x.is_finite() || !(min.is_finite() && max.is_finite()) {
            return;
        }
        let at = (x / self.width).clamp(0.0, 1.0);
        // Weighted ends, which stay finite where `max - min` would not.
        self.set_number(fields, min * (1.0 - at) + max * at);
    }

    /// Moves a slider or stepper by a number of its key steps.
    fn step_by(&mut self, fields: &Instance, steps: f64) {
        let by = key_step(fields);
        self.set_number(fields, self.value + steps * by);
    }

    /// Sets a slider's or stepper's value, on its grid within its range.
    fn set_number(&mut self, fields: &Instance, value: f64) {
        self.value = snap(fields, value);
    }
}

/// The greatest press count a button keeps: past it, a float no longer
/// counts in ones.
const MAX_PRESSES: f64 = 9_007_199_254_740_992.0;

/// A choice option's key: FNV-1a of its text, which the state keeps.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Whether a control is disabled by its `disabled` field.
fn disabled(fields: &Instance) -> bool {
    matches!(fields.field("disabled"), Some(Value::Bool(true)))
}

/// A slider's or stepper's `step`, where it is greater than 0; 1 for a
/// `step` that is not (which the lint reports), as a stepper's default.
fn step(fields: &Instance) -> Option<f64> {
    match fields.field("step") {
        None | Some(Value::None) => None,
        Some(value) => Some(
            number(value)
                .filter(|s| s.is_finite() && *s > 0.0)
                .unwrap_or(1.0),
        ),
    }
}

/// The grid a value lies on: the control's `step`, or for a continuous
/// slider the power of ten that divides its range into between 1,000 and
/// 10,000 parts, so that dragging gives values such as 37.25, not
/// 37.2518….
fn grain(fields: &Instance) -> f64 {
    if let Some(step) = step(fields) {
        return step;
    }
    let (min, max) = bounds(fields);
    let range = max - min;
    if !(range.is_finite() && range > 0.0) {
        return 1.0;
    }
    // Far below any quantity a lesson needs, where powers of ten run into
    // subnormal floats, the range itself is the grid.
    if range < 1e-290 {
        return range;
    }
    // The range's decimal exponent, from its shortest decimal form: a
    // range of m × 10^e (1 ≤ m < 10) has 1,000 to 10,000 parts of
    // 10^(e - 3), read as its decimal form says, so that 1e-10 is the
    // float nearest it, not a product of tenths.
    let text = format!("{range:e}");
    let exponent: i32 = text
        .split_once('e')
        .and_then(|(_, e)| e.parse().ok())
        .unwrap_or(0);
    format!("1e{}", exponent - 3).parse().unwrap_or(1.0)
}

/// How far an arrow key moves a value: the control's `step`, or a
/// hundredth of a continuous slider's range, on its grid.
fn key_step(fields: &Instance) -> f64 {
    if let Some(step) = step(fields) {
        return step;
    }
    let (min, max) = bounds(fields);
    let grain = grain(fields);
    // A hundredth of each end apart, which stays finite for any range.
    let hundredth = max / 100.0 - min / 100.0;
    ((hundredth / grain).round() * grain)
        .max(grain)
        .min(hundredth)
}

/// A value on the control's grid within its range: the nearest multiple of
/// the grid above the least value, at most the last that the range holds,
/// rounded to the grid's decimal places so that 0.1 × 3 is 0.3.
fn snap(fields: &Instance, value: f64) -> f64 {
    let (min, max) = bounds(fields);
    if !(min.is_finite() && max.is_finite()) {
        // A range without ends has no grid: the value stays.
        return value;
    }
    if !value.is_finite() || max <= min {
        return min;
    }
    if !(max - min).is_finite() {
        // A range wider than the floats has no grid either.
        return value.clamp(min, max);
    }
    let grain = grain(fields);
    // The last step the range holds, with a margin of the quotient's own
    // rounding, so that 1e8 / 0.1 counts 1e9 steps.
    let parts = (max - min) / grain;
    let last = (parts + parts * 1e-12 + 1e-9).floor();
    let steps = ((value - min) / grain).round().clamp(0.0, last);
    let value = min + steps * grain;
    let places = decimals(grain).max(decimals(min));
    let value = format!("{value:.places$}").parse().unwrap_or(value);
    value.clamp(min, max)
}

/// A number's decimal places, as its shortest decimal form writes it: 0
/// for 5 or 5e3, 1 for 0.5, 2 for 0.25, 10 for 1e-10. Rounding a value
/// to them by formatting is exact and cannot overflow.
fn decimals(value: f64) -> usize {
    let text = format!("{value:e}");
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let digits = mantissa.split_once('.').map_or(0, |(_, f)| f.len()) as i64;
    let exponent: i64 = exponent.parse().unwrap_or(0);
    (digits - exponent).clamp(0, 400) as usize
}

#[cfg(test)]
mod tests {
    use folio_component::{Location, QualifiedName};

    use super::*;

    fn slider(fields: &[(&str, Value)]) -> Instance {
        let mut instance = Instance::new(
            QualifiedName::qualified(name("inputs"), name("slider")),
            Location::DETACHED,
        );
        instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
        instance
    }

    fn num(v: f64) -> Value {
        Value::Number(Scalar::new(v))
    }

    #[test]
    fn values_snap_to_the_step_within_the_range() {
        let f = slider(&[("min", num(0.0)), ("max", num(1.0)), ("step", num(0.1))]);
        assert_eq!(snap(&f, 0.29), 0.3);
        assert_eq!(snap(&f, 2.0), 1.0);
        assert_eq!(snap(&f, -1.0), 0.0);
        // The greatest value a step reaches, not the range's end.
        let f = slider(&[("min", num(10.0)), ("max", num(25.0)), ("step", num(4.0))]);
        assert_eq!(snap(&f, 25.0), 22.0);
        assert_eq!(snap(&f, 12.1), 14.0);
    }

    #[test]
    fn a_continuous_slider_has_a_fine_grid() {
        let f = slider(&[("min", num(5.0)), ("max", num(25.0))]);
        assert_eq!(grain(&f), 0.01);
        assert_eq!(snap(&f, 12.345_678), 12.35);
        assert_eq!(key_step(&f), 0.2);
        let f = slider(&[("min", num(0.0)), ("max", num(50_000.0))]);
        assert_eq!(grain(&f), 10.0);
    }

    #[test]
    fn tiny_and_huge_ranges_keep_their_values() {
        let f = slider(&[("min", num(0.0)), ("max", num(1e-6))]);
        assert_eq!(grain(&f), 1e-9);
        assert_eq!(snap(&f, 3e-7), 3e-7);
        assert_eq!(snap(&f, 1e-6), 1e-6);
        let f = slider(&[("min", num(0.123_456_789_012)), ("max", num(1e300))]);
        assert!(snap(&f, 5e299) < 1e300);
        let f = slider(&[("min", num(0.0)), ("max", num(1e-320))]);
        assert_eq!(snap(&f, 1e-320), 1e-320);
        assert_eq!(decimals(0.25), 2);
        let f = slider(&[("min", num(-1e308)), ("max", num(1e308))]);
        assert_eq!(key_step(&f), 2e306);
        assert_eq!(snap(&f, 2e306), 2e306);
        let f = slider(&[("min", num(0.0)), ("max", num(1e8)), ("step", num(0.1))]);
        assert_eq!(snap(&f, 1e8), 1e8);
        let f = slider(&[("min", num(f64::NEG_INFINITY)), ("max", num(f64::INFINITY))]);
        assert_eq!(snap(&f, 3.0), 3.0);
        assert_eq!(decimals(5e3), 0);
    }

    #[test]
    fn a_state_round_trips_through_its_blob() {
        let f = slider(&[("min", num(0.0)), ("max", num(1.0))]);
        let live = Live {
            focused: true,
            dragging: true,
            moved: true,
            value: 0.25,
            width: 120.0,
            key: 7,
        };
        assert_eq!(Live::decode(Control::Slider, &f, &live.encode()), live);
        assert_eq!(
            Live::decode(Control::Slider, &f, &StateBlob::new()),
            Live::start(Control::Slider, &f)
        );
    }
}
