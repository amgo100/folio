//! Scripted sessions: each kind of event delivery (steps and slides,
//! pointer input with capture, keys and focus, ticks, bound values) checked
//! against the log of what reached which element (SPEC §10.5).

use std::sync::Arc;
use std::time::Duration;

use folio_component::{
    Abs, Component, ComponentManifest, ComponentName, Declarations, Event, Instance, Key, Location,
    Name, Point, PointerKind, PublishedValue, QualifiedName, Rect, RuntimeBehaviour,
    RuntimeSignature, SessionTime, Size, StateBlob, StaticFallback, Target, Value, ValueKind, View,
};
use folio_component::{Control, Trigger};
use folio_runtime::{
    Behaviour, Binding, Delivery, ElementId, MAX_CASCADE, Placement, Session, Slide, Start,
};

pub(crate) fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

pub(crate) fn read(state: &StateBlob) -> i64 {
    state
        .bytes()
        .try_into()
        .map(i64::from_le_bytes)
        .unwrap_or(0)
}

fn write(state: &mut StateBlob, value: i64) {
    state.set(&value.to_le_bytes());
}

fn int(value: &Value) -> i64 {
    match value {
        Value::Int(i) => *i,
        other => panic!("not an int: {other:?}"),
    }
}

/// An element with no live methods: it only shows in the log.
#[derive(Debug)]
struct Probe;

impl RuntimeBehaviour for Probe {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new()
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }
}

/// Ticks every 100 ms, up to its `limit` field's number of ticks if it has
/// one.
#[derive(Debug)]
struct Ticker;

impl RuntimeBehaviour for Ticker {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new()
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn on_event(&self, _: &Instance, state: &mut StateBlob, event: &Event) {
        if let Event::Tick(_) = event {
            write(state, read(state) + 1);
        }
    }

    fn tick_rate(&self, fields: &Instance, state: &StateBlob) -> Option<Duration> {
        let limit = fields.field("limit").map(int).unwrap_or(i64::MAX);
        (read(state) < limit).then_some(Duration::from_millis(100))
    }
}

/// A value turned by the arrow keys and set by a press, from the press's
/// horizontal position; it publishes `value`.
#[derive(Debug)]
struct Knob;

impl RuntimeBehaviour for Knob {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new().value(PublishedValue::new(
            name("value"),
            ValueKind::Number,
            Value::Int(0),
        ))
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn on_event(&self, _: &Instance, state: &mut StateBlob, event: &Event) {
        let value = read(state);
        match event {
            Event::Key(Key::Up | Key::Right) => write(state, value + 1),
            Event::Key(Key::Down | Key::Left) => write(state, value - 1),
            Event::Pointer {
                kind: PointerKind::Down,
                pos,
            } => write(state, pos.x.get() as i64),
            _ => {}
        }
    }

    fn view(&self, _: &Instance, state: &StateBlob) -> View {
        View::new().value(name("value"), Value::Int(read(state)))
    }
}

/// Shows the value it binds as `level`; publishes it as `shown`, and
/// ticks every `shown` × 100 ms.
#[derive(Debug)]
struct Gauge;

impl RuntimeBehaviour for Gauge {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new().value(PublishedValue::new(
            name("shown"),
            ValueKind::Number,
            Value::Int(0),
        ))
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn on_event(&self, _: &Instance, state: &mut StateBlob, event: &Event) {
        if let Event::Input { name, value } = event
            && name.as_str() == "level"
        {
            write(state, int(value));
        }
    }

    fn tick_rate(&self, _: &Instance, state: &StateBlob) -> Option<Duration> {
        let shown = read(state);
        (shown > 0).then(|| Duration::from_millis(100 * shown as u64))
    }

    fn view(&self, _: &Instance, state: &StateBlob) -> View {
        View::new().value(name("shown"), Value::Int(read(state)))
    }
}

/// Publishes one more than any value it receives, and counts clicks.
#[derive(Debug)]
struct Echo;

impl RuntimeBehaviour for Echo {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new().value(PublishedValue::new(
            name("value"),
            ValueKind::Number,
            Value::Int(0),
        ))
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn on_event(&self, _: &Instance, state: &mut StateBlob, event: &Event) {
        match event {
            Event::Pointer {
                kind: PointerKind::Click,
                ..
            } => write(state, read(state) + 1),
            Event::Input { value, .. } => write(state, int(value) + 1),
            _ => {}
        }
    }

    fn view(&self, _: &Instance, state: &StateBlob) -> View {
        View::new().value(name("value"), Value::Int(read(state)))
    }
}

pub(crate) struct Lab;

impl Component for Lab {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("lab").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        Declarations::new()
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        match element {
            "probe" => Some(&Probe),
            "ticker" => Some(&Ticker),
            "knob" => Some(&Knob),
            "gauge" => Some(&Gauge),
            "echo" => Some(&Echo),
            _ => None,
        }
    }
}

pub(crate) fn pt(x: f64, y: f64) -> Point {
    Point::new(Abs::pt(x), Abs::pt(y))
}

pub(crate) fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect::new(pt(x, y), Size::new(Abs::pt(w), Abs::pt(h)))
}

pub(crate) fn add(session: &mut Session, id: u64, element: &str, placement: Placement) {
    add_with(session, id, element, &[], placement);
}

pub(crate) fn add_with(
    session: &mut Session,
    id: u64,
    element: &str,
    fields: &[(&str, Value)],
    placement: Placement,
) {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("lab"), name(element)),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    let behaviour = Behaviour::new(Arc::new(Lab), name(element)).unwrap();
    session.add(ElementId(id), behaviour, instance, placement);
}

/// The log since the last call, as (element, event) pairs, without the
/// `Resize` and `Focus` events, which `focus_and_size_reach_the_element`
/// checks.
pub(crate) fn log(session: &mut Session) -> Vec<(u64, Event)> {
    log_all(session)
        .into_iter()
        .filter(|(_, event)| !matches!(event, Event::Resize(_) | Event::Focus(_)))
        .collect()
}

/// The whole log since the last call, as (element, event) pairs.
pub(crate) fn log_all(session: &mut Session) -> Vec<(u64, Event)> {
    session
        .take_deliveries()
        .into_iter()
        .map(|Delivery { element, event }| (element.0, event))
        .collect()
}

fn pointer(kind: PointerKind, x: f64, y: f64) -> Event {
    Event::Pointer {
        kind,
        pos: pt(x, y),
    }
}

#[test]
fn steps_and_slides() {
    let mut session = Session::new([Slide::new(2), Slide::new(0)]);
    add(
        &mut session,
        1,
        "probe",
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    add(
        &mut session,
        2,
        "probe",
        Placement::new(1, rect(0., 0., 10., 10.)),
    );
    assert_eq!(session.current(), None);

    session.start();
    assert_eq!(session.current(), Some((0, 1)));
    assert_eq!(log(&mut session), [(1, Event::StepEnter(1))]);

    assert!(session.forward());
    assert_eq!(
        log(&mut session),
        [(1, Event::StepLeave(1)), (1, Event::StepEnter(2))]
    );

    assert!(session.forward());
    assert_eq!(session.current(), Some((1, 1)));
    assert_eq!(
        log(&mut session),
        [
            (1, Event::StepLeave(2)),
            (1, Event::SlideLeave),
            (2, Event::StepEnter(1)),
        ]
    );

    // Past the end, and to steps that do not exist, nothing moves.
    assert!(!session.forward());
    assert!(!session.go_to(1, 2));
    assert!(!session.go_to(2, 1));
    assert!(!session.go_to(0, 0));
    assert!(log(&mut session).is_empty());

    // Back to the last step of the slide before.
    assert!(session.back());
    assert_eq!(session.current(), Some((0, 2)));
    assert_eq!(
        log(&mut session),
        [
            (2, Event::StepLeave(1)),
            (2, Event::SlideLeave),
            (1, Event::StepEnter(2)),
        ]
    );
    assert!(session.back());
    assert!(!session.back());
    assert_eq!(session.current(), Some((0, 1)));
}

#[test]
fn pointer_goes_to_the_element_under_it_or_the_one_that_captured_it() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    add(
        &mut session,
        1,
        "probe",
        Placement::new(0, rect(0., 0., 100., 50.)),
    );
    // Added later, so above the first where they overlap.
    add(
        &mut session,
        2,
        "probe",
        Placement::new(0, rect(50., 0., 100., 50.)),
    );
    // On another slide, under the same points.
    add(
        &mut session,
        3,
        "probe",
        Placement::new(1, rect(0., 0., 500., 500.)),
    );
    session.start();
    log(&mut session);

    session.pointer(PointerKind::Move, pt(60., 10.));
    session.pointer(PointerKind::Move, pt(10., 10.));
    session.pointer(PointerKind::Move, pt(400., 400.));
    assert_eq!(
        log(&mut session),
        [
            (2, pointer(PointerKind::Move, 10., 10.)),
            (1, pointer(PointerKind::Move, 10., 10.)),
        ]
    );

    // A press captures the pointer until it is released, wherever it goes.
    session.pointer(PointerKind::Down, pt(10., 20.));
    assert_eq!(session.capture(), Some(ElementId(1)));
    session.pointer(PointerKind::Move, pt(200., 10.));
    session.pointer(PointerKind::Up, pt(60., 10.));
    assert_eq!(session.capture(), None);
    session.pointer(PointerKind::Move, pt(60., 10.));
    assert_eq!(
        log(&mut session),
        [
            (1, pointer(PointerKind::Down, 10., 20.)),
            (1, pointer(PointerKind::Move, 200., 10.)),
            (1, pointer(PointerKind::Up, 60., 10.)),
            (2, pointer(PointerKind::Move, 10., 10.)),
        ]
    );

    // A press on nothing captures nothing.
    session.pointer(PointerKind::Down, pt(400., 400.));
    session.pointer(PointerKind::Move, pt(10., 10.));
    assert_eq!(session.capture(), None);
    assert_eq!(
        log(&mut session),
        [(1, pointer(PointerKind::Move, 10., 10.))]
    );

    // Leaving the slide releases the pointer.
    session.pointer(PointerKind::Down, pt(10., 10.));
    session.forward();
    assert_eq!(session.capture(), None);
    log(&mut session);
    session.pointer(PointerKind::Move, pt(10., 10.));
    assert_eq!(
        log(&mut session),
        [(3, pointer(PointerKind::Move, 10., 10.))]
    );
}

#[test]
fn keys_go_to_the_focused_element_focused_by_click_or_tab() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    add(
        &mut session,
        1,
        "probe",
        Placement::new(0, rect(0., 0., 50., 50.)),
    );
    add(
        &mut session,
        2,
        "probe",
        Placement::new(0, rect(100., 0., 50., 50.)),
    );
    add(
        &mut session,
        3,
        "probe",
        Placement::new(1, rect(0., 0., 50., 50.)),
    );
    session.start();
    log(&mut session);

    // No focus: keys reach nobody.
    session.key(Key::Enter);
    assert!(log(&mut session).is_empty());

    // A click focuses.
    session.pointer(PointerKind::Click, pt(110., 10.));
    assert_eq!(session.focus(), Some(ElementId(2)));
    session.key(Key::Char('a'));
    assert_eq!(
        log(&mut session),
        [
            (2, pointer(PointerKind::Click, 10., 10.)),
            (2, Event::Key(Key::Char('a'))),
        ]
    );

    // Tab goes round the slide's elements in document order, and back.
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(1)));
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(2)));
    session.tab(true);
    assert_eq!(session.focus(), Some(ElementId(1)));
    session.key(Key::Left);
    assert_eq!(log(&mut session), [(1, Event::Key(Key::Left))]);

    // A click on nothing takes the focus away.
    session.pointer(PointerKind::Click, pt(300., 300.));
    assert_eq!(session.focus(), None);
    session.key(Key::Left);
    assert!(log(&mut session).is_empty());

    // So does one that starts and ends beside every element.
    session.tab(false);
    session.pointer(PointerKind::Down, pt(300., 300.));
    assert_eq!(session.focus(), Some(ElementId(1)));
    session.pointer(PointerKind::Up, pt(310., 300.));
    session.pointer(PointerKind::Click, pt(310., 300.));
    assert_eq!(session.focus(), None);
    log(&mut session);

    // Leaving the slide takes it away too; Tab finds the new slide's.
    session.tab(true);
    assert_eq!(session.focus(), Some(ElementId(2)));
    session.forward();
    assert_eq!(session.focus(), None);
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(3)));

    // Blurring takes the focus away without leaving the slide.
    log(&mut session);
    session.blur();
    assert_eq!(session.focus(), None);
    session.key(Key::Left);
    assert!(log(&mut session).is_empty());
}

#[test]
fn a_press_focuses_its_element_wherever_it_ends() {
    // #2120: a browser sends a click where a captured drag ends, too.
    let mut session = Session::new([Slide::new(1)]);
    for (id, x) in [(1, 0.), (2, 100.)] {
        add(
            &mut session,
            id,
            "probe",
            Placement::new(0, rect(x, 0., 50., 50.)).start(Start::Click),
        );
    }
    session.start();
    log(&mut session);
    let drag = |session: &mut Session, from: Point, to: Point| {
        session.pointer(PointerKind::Down, from);
        session.pointer(PointerKind::Move, to);
        session.pointer(PointerKind::Up, to);
        session.pointer(PointerKind::Click, to);
    };

    // Let go beside every element: the element pressed has the focus and
    // takes the keys, and the click reaches nothing.
    drag(&mut session, pt(10., 10.), pt(60., 10.));
    assert_eq!(session.focus(), Some(ElementId(1)));
    session.key(Key::Right);
    assert_eq!(
        log_all(&mut session),
        [
            (1, Event::Focus(true)),
            (1, pointer(PointerKind::Down, 10., 10.)),
            (1, pointer(PointerKind::Move, 60., 10.)),
            (1, pointer(PointerKind::Up, 60., 10.)),
            (1, Event::Key(Key::Right)),
        ]
    );

    // Dragged again, it keeps the focus; let go over another element, it
    // does not press or start that one.
    drag(&mut session, pt(10., 10.), pt(110., 10.));
    assert_eq!(session.focus(), Some(ElementId(1)));
    assert_eq!(
        log_all(&mut session),
        [
            (1, pointer(PointerKind::Down, 10., 10.)),
            (1, pointer(PointerKind::Move, 110., 10.)),
            (1, pointer(PointerKind::Up, 110., 10.)),
        ]
    );

    // A press beside every element that ends over one takes the focus away
    // and does not click it.
    drag(&mut session, pt(300., 10.), pt(110., 10.));
    assert_eq!(session.focus(), None);
    assert!(!log_all(&mut session).iter().any(|(_, event)| matches!(
        event,
        Event::Pointer {
            kind: PointerKind::Click,
            ..
        } | Event::Triggered(_)
    )));

    // A press and its click on one element click it once.
    drag(&mut session, pt(110., 10.), pt(120., 10.));
    assert_eq!(session.focus(), Some(ElementId(2)));
    let events = log_all(&mut session);
    assert_eq!(events[0], (2, Event::Focus(true)));
    assert!(events.contains(&(2, pointer(PointerKind::Click, 20., 10.))));
    assert_eq!(events.last(), Some(&(2, Event::Triggered(Trigger::Click))));
}

#[test]
fn ticks_come_at_each_rate_and_keep_coming_off_the_slide() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    add_with(
        &mut session,
        1,
        "ticker",
        &[("limit", Value::Int(3))],
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    add(
        &mut session,
        2,
        "ticker",
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    add(
        &mut session,
        3,
        "probe",
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    session.start();
    log(&mut session);
    let tick = |ms| Event::Tick(SessionTime::from_millis(ms));

    session.advance_to(SessionTime::from_millis(50));
    assert!(log(&mut session).is_empty());
    session.advance_to(SessionTime::from_millis(100));
    assert_eq!(log(&mut session), [(1, tick(100)), (2, tick(100))]);

    // A late advance gives one tick, at the clock's time, and the next is
    // due a rate later.
    session.advance_to(SessionTime::from_millis(350));
    assert_eq!(log(&mut session), [(1, tick(350)), (2, tick(350))]);
    session.advance_to(SessionTime::from_millis(420));
    assert!(log(&mut session).is_empty());

    // The clock never goes back.
    session.advance_to(SessionTime::from_millis(10));
    assert_eq!(session.runtime().now(), SessionTime::from_millis(420));

    // After its third tick the first stops asking for ticks; the second
    // keeps ticking when its slide is left.
    session.advance_to(SessionTime::from_millis(450));
    assert_eq!(log(&mut session), [(1, tick(450)), (2, tick(450))]);
    session.forward();
    log(&mut session);
    session.advance_to(SessionTime::from_millis(560));
    assert_eq!(log(&mut session), [(2, tick(560))]);
}

#[test]
fn bound_values_arrive_as_input() {
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 100., 20.)),
    );
    add(
        &mut session,
        2,
        "gauge",
        Placement::new(0, rect(0., 50., 100., 20.)).bind(Binding::new(
            name("level"),
            ElementId(1),
            name("value"),
        )),
    );
    session.start();
    log(&mut session);
    let level = |v| Event::Input {
        name: name("level"),
        value: Value::Int(v),
    };

    session.tab(false);
    session.key(Key::Up);
    assert_eq!(log(&mut session), [(1, Event::Key(Key::Up)), (2, level(1))]);
    assert_eq!(
        session.runtime().view(ElementId(2)).unwrap().get("shown"),
        Some(&Value::Int(1))
    );

    // A key that changes nothing sends nothing on.
    session.key(Key::Escape);
    assert_eq!(log(&mut session), [(1, Event::Key(Key::Escape))]);

    // A drag sets it from the press.
    session.pointer(PointerKind::Down, pt(42., 5.));
    assert_eq!(
        log(&mut session),
        [(1, pointer(PointerKind::Down, 42., 5.)), (2, level(42))]
    );
}

#[test]
fn a_cycle_of_bound_values_stops() {
    let mut session = Session::new([Slide::new(1)]);
    let bind = |source| Binding::new(name("other"), ElementId(source), name("value"));
    add(
        &mut session,
        1,
        "echo",
        Placement::new(0, rect(0., 0., 10., 10.)).bind(bind(2)),
    );
    add(
        &mut session,
        2,
        "echo",
        Placement::new(0, rect(20., 0., 10., 10.)).bind(bind(1)),
    );
    session.start();
    log(&mut session);
    session.pointer(PointerKind::Click, pt(5., 5.));
    assert_eq!(session.cut_cascades(), 1);
    // The focus the click gives counts among the report's events.
    let log = log_all(&mut session);
    assert_eq!(log.len(), MAX_CASCADE);
    assert_eq!(log[0], (1, Event::Focus(true)));
    assert_eq!(log[1], (1, pointer(PointerKind::Click, 5., 5.)));
    assert_eq!(
        log[2],
        (
            2,
            Event::Input {
                name: name("other"),
                value: Value::Int(1)
            }
        )
    );
}

#[test]
fn same_input_gives_the_same_log() {
    let run = || {
        let mut session = Session::new([Slide::new(2)]);
        add(
            &mut session,
            1,
            "knob",
            Placement::new(0, rect(0., 0., 100., 20.)),
        );
        add(
            &mut session,
            2,
            "ticker",
            Placement::new(0, rect(0., 0., 10., 10.)),
        );
        session.start();
        session.pointer(PointerKind::Down, pt(30., 5.));
        session.pointer(PointerKind::Up, pt(30., 5.));
        session.advance_to(SessionTime::from_millis(250));
        session.forward();
        session.deliveries().to_vec()
    };
    assert_eq!(run(), run());
}

#[test]
fn leaving_a_slide_sends_step_leave_to_all_before_slide_leave() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    add(
        &mut session,
        1,
        "probe",
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    add(
        &mut session,
        2,
        "probe",
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    session.start();
    log(&mut session);
    session.forward();
    assert_eq!(
        log(&mut session),
        [
            (1, Event::StepLeave(1)),
            (2, Event::StepLeave(1)),
            (1, Event::SlideLeave),
            (2, Event::SlideLeave),
        ]
    );
}

#[test]
fn elements_added_during_a_session_catch_up() {
    let mut session = Session::new([Slide::new(2), Slide::new(1)]);
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 100., 20.)),
    );
    session.start();
    session.forward();
    log(&mut session);
    let level = |v| Event::Input {
        name: name("level"),
        value: Value::Int(v),
    };
    let binds = || {
        Placement::new(0, rect(0., 50., 10., 10.)).bind(Binding::new(
            name("level"),
            ElementId(1),
            name("value"),
        ))
    };

    // On the current slide: the step shown. A binder of a value at its
    // default gets nothing more.
    add(&mut session, 2, "gauge", binds());
    assert_eq!(log(&mut session), [(2, Event::StepEnter(2))]);

    // A binder of a value moved from its default gets it.
    session.pointer(PointerKind::Down, pt(7., 5.));
    log(&mut session);
    add(&mut session, 3, "gauge", binds());
    assert_eq!(log(&mut session), [(3, Event::StepEnter(2)), (3, level(7))]);

    // A source added again starts over, and its binders hear of it.
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 100., 20.)),
    );
    assert_eq!(
        log(&mut session),
        [(1, Event::StepEnter(2)), (2, level(0)), (3, level(0))]
    );

    // An element added again on another slide loses the focus.
    assert_eq!(session.focus(), Some(ElementId(1)));
    add(
        &mut session,
        1,
        "knob",
        Placement::new(1, rect(0., 0., 100., 20.)),
    );
    assert_eq!(session.focus(), None);
}

#[test]
fn a_new_tick_rate_takes_effect_at_once() {
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 100., 20.)),
    );
    add(
        &mut session,
        2,
        "gauge",
        Placement::new(0, rect(0., 50., 10., 10.)).bind(Binding::new(
            name("level"),
            ElementId(1),
            name("value"),
        )),
    );
    session.start();
    session.tab(false);
    // 100 ms ticks from 0 ms; at 50 ms, 300 ms ticks from then.
    session.key(Key::Up);
    session.advance_to(SessionTime::from_millis(50));
    session.key(Key::Up);
    session.key(Key::Up);
    log(&mut session);
    session.advance_to(SessionTime::from_millis(340));
    assert!(log(&mut session).is_empty());
    session.advance_to(SessionTime::from_millis(350));
    assert_eq!(
        log(&mut session),
        [(2, Event::Tick(SessionTime::from_millis(350)))]
    );
}

/// A stand-in renderer: each element's states and published values.
fn render(session: &Session) -> String {
    let runtime = session.runtime();
    let mut out = String::new();
    for id in runtime.ids() {
        let view = runtime.view(id).unwrap();
        out.push_str(&format!("{}:{:?}{:?};", id.0, view.states, view.values));
    }
    out
}

#[test]
fn replaying_the_log_reproduces_the_session() {
    let mut session = Session::new([Slide::new(2), Slide::new(1)]);
    let mut frames = Vec::new();
    let mut step = |session: &mut Session, f: &dyn Fn(&mut Session)| {
        f(session);
        frames.push(render(session));
    };
    step(&mut session, &|s| {
        add(s, 1, "knob", Placement::new(0, rect(0., 0., 100., 20.)))
    });
    step(&mut session, &|s| {
        add(
            s,
            2,
            "gauge",
            Placement::new(0, rect(0., 50., 10., 10.)).bind(Binding::new(
                name("level"),
                ElementId(1),
                name("value"),
            )),
        )
    });
    step(&mut session, &|s| {
        add(s, 3, "ticker", Placement::new(1, rect(0., 0., 10., 10.)))
    });
    step(&mut session, &|s| s.start());
    step(&mut session, &|s| s.pointer(PointerKind::Down, pt(3., 3.)));
    step(&mut session, &|s| s.pointer(PointerKind::Up, pt(3., 3.)));
    step(&mut session, &|s| s.tab(false));
    step(&mut session, &|s| s.key(Key::Up));
    step(&mut session, &|s| s.blur());
    step(&mut session, &|s| s.tab(false));
    step(&mut session, &|s| {
        s.advance_to(SessionTime::from_millis(450))
    });
    step(&mut session, &|s| {
        s.deliver(ElementId(2), Event::Triggered(Trigger::Presenter))
    });
    step(&mut session, &|s| {
        s.deliver(ElementId(2), Event::Control(Control::Pause))
    });
    step(&mut session, &|s| {
        s.forward();
    });
    step(&mut session, &|s| {
        s.forward();
    });
    step(&mut session, &|s| {
        s.advance_to(SessionTime::from_millis(900))
    });
    step(&mut session, &|s| {
        s.back();
    });
    step(&mut session, &|s| {
        s.go_to(1, 1);
    });

    let log = session.log();
    assert_eq!(log.inputs.len(), frames.len());
    let replayed = log.replay();
    assert_eq!(replayed.deliveries(), session.deliveries());
    assert_eq!(replayed.current(), session.current());
    assert_eq!(replayed.focus(), session.focus());
    assert_eq!(replayed.runtime().now(), session.runtime().now());
    for id in session.runtime().ids() {
        assert_eq!(replayed.runtime().state(id), session.runtime().state(id));
    }
    assert_eq!(log.replay_with(render), frames);
    // A replay logs the same reports again.
    assert_eq!(replayed.log().inputs.len(), log.inputs.len());
}

#[test]
fn an_unrecorded_session_keeps_nothing_and_stands_where_a_recorded_one_does() {
    let present = |mut session: Session| {
        let ticker = Placement::new(0, rect(0., 0., 10., 10.));
        add(&mut session, 1, "ticker", ticker);
        let knob = Placement::new(0, rect(0., 50., 100., 20.));
        add(&mut session, 2, "knob", knob);
        session.set_timelines(Vec::new());
        session.start();
        session.start_key();
        session.pause_key();
        session.pause_key();
        // An hour of ticks at the ticker's rate, with input among them.
        for tick in 0..36_000 {
            session.advance_to(SessionTime::from_millis(tick * 100));
            session.pointer(PointerKind::Move, pt(3., 53.));
        }
        session.tab(false);
        session.key(Key::Up);
        session.blur();
        session.forward();
        session.back();
        session.deliver(ElementId(1), Event::Triggered(Trigger::Presenter));
        session
    };
    let slides = [Slide::new(2)];
    let kept = present(Session::new(slides));
    let mut bare = present(Session::unrecorded(slides));
    assert!(kept.deliveries().len() > 36_000);
    assert!(kept.log().inputs.len() > 72_000);
    assert!(bare.deliveries().is_empty());
    assert!(bare.log().inputs.is_empty());
    assert_eq!(render(&bare), render(&kept));
    assert_eq!(bare.current(), kept.current());
    // A recompile is not kept either.
    bare.recompile(slides, [], Some(0));
    assert!(bare.log().inputs.is_empty());
}

#[test]
fn a_log_taken_in_parts_replays_whole() {
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        "ticker",
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    session.start();
    session.advance_to(SessionTime::from_millis(100));
    let mut log = session.take_log();
    assert!(session.log().inputs.is_empty());
    session.advance_to(SessionTime::from_millis(200));
    session.advance_to(SessionTime::from_millis(300));
    log.append(session.take_log());
    let replayed = log.replay();
    assert_eq!(replayed.deliveries(), session.deliveries());
    assert_eq!(
        replayed.runtime().state(ElementId(1)),
        session.runtime().state(ElementId(1))
    );
}

#[test]
fn focus_and_size_reach_the_element() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    session.start();
    add(
        &mut session,
        1,
        "probe",
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    add(
        &mut session,
        2,
        "probe",
        Placement::new(0, rect(20., 0., 30., 5.)),
    );
    add(
        &mut session,
        3,
        "probe",
        Placement::new(1, rect(0., 0., 10., 10.)),
    );
    let size = |w, h| Event::Resize(Size::new(Abs::pt(w), Abs::pt(h)));
    // The size comes first, then the step of the current slide.
    assert_eq!(
        log_all(&mut session),
        [
            (1, size(10., 10.)),
            (1, Event::StepEnter(1)),
            (2, size(30., 5.)),
            (2, Event::StepEnter(1)),
            (3, size(10., 10.)),
        ]
    );
    // Tab gives the focus, and the next Tab moves it.
    session.tab(false);
    assert_eq!(log_all(&mut session), [(1, Event::Focus(true))]);
    session.tab(false);
    assert_eq!(
        log_all(&mut session),
        [(1, Event::Focus(false)), (2, Event::Focus(true))]
    );
    // A click on the focused element changes nothing but the click; one
    // elsewhere moves the focus before the click.
    session.pointer(PointerKind::Click, pt(25., 1.));
    assert_eq!(
        log_all(&mut session),
        [(2, pointer(PointerKind::Click, 5., 1.))]
    );
    session.pointer(PointerKind::Click, pt(5., 5.));
    assert_eq!(
        log_all(&mut session),
        [
            (2, Event::Focus(false)),
            (1, Event::Focus(true)),
            (1, pointer(PointerKind::Click, 5., 5.)),
        ]
    );
    // The focused element replaced in place keeps the focus.
    add(
        &mut session,
        1,
        "probe",
        Placement::new(0, rect(0., 0., 12., 10.)),
    );
    assert_eq!(
        log_all(&mut session),
        [
            (1, size(12., 10.)),
            (1, Event::Focus(true)),
            (1, Event::StepEnter(1)),
        ]
    );
    assert_eq!(session.focus(), Some(ElementId(1)));
    // Leaving the slide takes the focus away first.
    session.forward();
    assert_eq!(
        log_all(&mut session),
        [
            (1, Event::Focus(false)),
            (1, Event::StepLeave(1)),
            (2, Event::StepLeave(1)),
            (1, Event::SlideLeave),
            (2, Event::SlideLeave),
            (3, Event::StepEnter(1)),
        ]
    );
    // A click on nothing takes the focus from the element that has it.
    session.tab(false);
    assert_eq!(log_all(&mut session), [(3, Event::Focus(true))]);
    session.pointer(PointerKind::Click, pt(50., 50.));
    assert_eq!(log_all(&mut session), [(3, Event::Focus(false))]);
    assert_eq!(session.focus(), None);
}

#[test]
fn the_host_cannot_deliver_the_sessions_own_events() {
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        "probe",
        Placement::new(0, rect(0., 0., 10., 10.)),
    );
    session.start();
    log_all(&mut session);
    session.deliver(ElementId(1), Event::Focus(true));
    session.deliver(ElementId(1), Event::Resize(Size::zero()));
    assert_eq!(log_all(&mut session), []);
    assert_eq!(session.focus(), None);
}
