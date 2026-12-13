//! A test behaviour runs through `init`, events and `view` in the runtime,
//! with ticks carrying the session clock; a behaviour without the live
//! methods stays still at its signature's defaults.

use std::sync::Arc;
use std::time::Duration;

use folio_component::{
    Component, ComponentManifest, ComponentName, Control, Declarations, Event, Instance, Location,
    Name, Point, PointerKind, PublishedValue, QualifiedName, RuntimeBehaviour, RuntimeSignature,
    SessionTime, StateBlob, StaticFallback, Target, Value, ValueKind, View,
};
use folio_runtime::{
    Behaviour, ElementId, LiveRegions, RegionId, RenderKey, Runtime, SessionClock,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A stopwatch: started and stopped by clicks, paused by the presenter,
/// counting the time between ticks while it runs, and publishing its
/// clicks and elapsed time. Its state is the clicks, whether it runs, the
/// elapsed microseconds and the last tick's time, little-endian.
#[derive(Debug)]
struct Stopwatch;

#[derive(Debug, Default, Eq, PartialEq)]
struct Watch {
    clicks: u32,
    running: bool,
    elapsed: u64,
    last: u64,
}

impl Watch {
    fn read(state: &StateBlob) -> Self {
        let b = state.bytes();
        Self {
            clicks: u32::from_le_bytes(b[0..4].try_into().unwrap()),
            running: b[4] == 1,
            elapsed: u64::from_le_bytes(b[5..13].try_into().unwrap()),
            last: u64::from_le_bytes(b[13..21].try_into().unwrap()),
        }
    }

    fn write(&self, state: &mut StateBlob) {
        let mut b = Vec::with_capacity(21);
        b.extend_from_slice(&self.clicks.to_le_bytes());
        b.push(u8::from(self.running));
        b.extend_from_slice(&self.elapsed.to_le_bytes());
        b.extend_from_slice(&self.last.to_le_bytes());
        state.set(&b);
    }
}

impl RuntimeBehaviour for Stopwatch {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new()
            .state(name("running"))
            .value(PublishedValue::new(
                name("clicks"),
                ValueKind::Presses,
                Value::Int(0),
            ))
            .value(PublishedValue::new(
                name("elapsed"),
                ValueKind::Duration,
                Value::Duration(0.0.into()),
            ))
            .control(true)
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn init(&self, fields: &Instance) -> StateBlob {
        let mut state = StateBlob::new();
        let running = matches!(fields.field("running"), Some(Value::Bool(true)));
        Watch {
            running,
            ..Watch::default()
        }
        .write(&mut state);
        state
    }

    fn on_event(&self, _: &Instance, state: &mut StateBlob, event: &Event) {
        let mut watch = Watch::read(state);
        match event {
            Event::Pointer {
                kind: PointerKind::Click,
                ..
            } => {
                watch.clicks += 1;
                watch.running = !watch.running;
            }
            Event::Control(Control::Pause) => watch.running = false,
            Event::Control(Control::Resume) => watch.running = true,
            Event::Tick(time) => {
                if watch.running && watch.last != 0 {
                    watch.elapsed += time.as_micros() - watch.last;
                }
                watch.last = time.as_micros();
            }
            _ => {}
        }
        watch.write(state);
    }

    fn tick_rate(&self, _: &Instance, state: &StateBlob) -> Option<Duration> {
        Watch::read(state)
            .running
            .then_some(Duration::from_millis(100))
    }

    fn view(&self, _: &Instance, state: &StateBlob) -> View {
        let watch = Watch::read(state);
        let mut view = View::new()
            .value(name("clicks"), Value::Int(i64::from(watch.clicks)))
            .value(
                name("elapsed"),
                Value::Duration((watch.elapsed as f64 / 1e6).into()),
            );
        if watch.running {
            view = view.state(name("running"));
        }
        view
    }
}

/// A lamp written before the live methods: only its signature and
/// fallback.
#[derive(Debug)]
struct Lamp;

impl RuntimeBehaviour for Lamp {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new()
            .state(name("lit"))
            .value(PublishedValue::new(
                name("level"),
                ValueKind::Number,
                Value::Int(3),
            ))
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }
}

struct Gadgets;

impl Component for Gadgets {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("gadgets").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        Declarations::new()
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        match element {
            "stopwatch" => Some(&Stopwatch),
            "lamp" => Some(&Lamp),
            _ => None,
        }
    }
}

fn instance(element: &str, fields: &[(&str, Value)]) -> Instance {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("gadgets"), name(element)),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    instance
}

fn behaviour(element: &str) -> Behaviour {
    Behaviour::new(Arc::new(Gadgets), name(element)).unwrap()
}

fn click() -> Event {
    Event::Pointer {
        kind: PointerKind::Click,
        pos: Point::zero(),
    }
}

fn elapsed(view: &View) -> f64 {
    match view.get("elapsed") {
        Some(Value::Duration(s)) => s.get(),
        other => panic!("no elapsed time: {other:?}"),
    }
}

#[test]
fn behaviour_runs_through_init_events_and_view() {
    let mut runtime = Runtime::new();
    let id = ElementId(7);
    runtime.insert(id, behaviour("stopwatch"), instance("stopwatch", &[]));

    // Init: stopped, nothing published but the defaults' values.
    let view = runtime.view(id).unwrap();
    assert!(!view.is("running"));
    assert_eq!(view.get("clicks"), Some(&Value::Int(0)));
    assert_eq!(runtime.tick_rate(id), None);

    // A click starts it, and it asks for ticks.
    assert_eq!(runtime.deliver(id, &click()), Some(true));
    assert!(runtime.view(id).unwrap().is("running"));
    assert_eq!(runtime.tick_rate(id), Some(Duration::from_millis(100)));

    // Ticks carry the session clock.
    for millis in [100, 200, 350] {
        let now = runtime.advance_to(SessionTime::from_millis(millis));
        runtime.deliver(id, &Event::Tick(now));
    }
    assert_eq!(elapsed(&runtime.view(id).unwrap()), 0.25);

    // The presenter pauses it: no ticks, and ticks change nothing more
    // than their time.
    runtime.deliver(id, &Event::Control(Control::Pause));
    assert_eq!(runtime.tick_rate(id), None);
    let now = runtime.advance_to(SessionTime::from_millis(900));
    runtime.deliver(id, &Event::Tick(now));
    let view = runtime.view(id).unwrap();
    assert!(!view.is("running"));
    assert_eq!(elapsed(&view), 0.25);
    assert_eq!(view.get("clicks"), Some(&Value::Int(1)));

    // An event it ignores leaves the state as it was.
    assert_eq!(runtime.deliver(id, &Event::SlideLeave), Some(false));
    assert_eq!(runtime.deliver(ElementId(8), &click()), None);
}

#[test]
fn ticks_carry_the_clock_and_control_needs_the_signature() {
    let mut runtime = Runtime::new();
    let watch = ElementId(1);
    let lamp = ElementId(2);
    runtime.insert(watch, behaviour("stopwatch"), instance("stopwatch", &[]));
    runtime.insert(lamp, behaviour("lamp"), instance("lamp", &[]));
    runtime.deliver(watch, &click());
    runtime.advance_to(SessionTime::from_millis(500));
    runtime.tick(watch);
    // A tick made with an earlier time still carries the clock's.
    runtime.advance_to(SessionTime::from_millis(700));
    runtime.deliver(watch, &Event::Tick(SessionTime::from_millis(50)));
    assert_eq!(elapsed(&runtime.view(watch).unwrap()), 0.2);
    // The lamp's signature accepts no Control.
    assert_eq!(
        runtime.deliver(lamp, &Event::Control(Control::Pause)),
        Some(false)
    );
    assert_eq!(
        runtime.deliver(watch, &Event::Control(Control::Pause)),
        Some(true)
    );
}

#[test]
fn set_fields_keeps_the_state() {
    let mut runtime = Runtime::new();
    let id = ElementId(1);
    runtime.insert(id, behaviour("stopwatch"), instance("stopwatch", &[]));
    runtime.deliver(id, &click());
    let fields = instance("stopwatch", &[("running", Value::Bool(false))]);
    assert!(runtime.set_fields(id, fields.clone()));
    assert!(runtime.view(id).unwrap().is("running"));
    assert_eq!(runtime.fields(id), Some(&fields));
    assert!(!runtime.set_fields(ElementId(9), fields));
}

#[test]
fn init_reads_the_fields() {
    let mut runtime = Runtime::new();
    runtime.insert(
        ElementId(1),
        behaviour("stopwatch"),
        instance("stopwatch", &[("running", Value::Bool(true))]),
    );
    assert!(runtime.view(ElementId(1)).unwrap().is("running"));
    assert_eq!(
        runtime.fields(ElementId(1)).unwrap().field("running"),
        Some(&Value::Bool(true))
    );
}

#[test]
fn same_events_give_the_same_states() {
    let run = || {
        let mut runtime = Runtime::new();
        runtime.insert(
            ElementId(1),
            behaviour("stopwatch"),
            instance("stopwatch", &[]),
        );
        runtime.deliver(ElementId(1), &click());
        for millis in [40, 140, 260] {
            let now = runtime.advance_to(SessionTime::from_millis(millis));
            runtime.deliver(ElementId(1), &Event::Tick(now));
        }
        runtime.state(ElementId(1)).unwrap().clone()
    };
    assert_eq!(run(), run());
}

#[test]
fn defaults_keep_an_element_still() {
    let mut runtime = Runtime::new();
    let id = ElementId(2);
    runtime.insert(id, behaviour("lamp"), instance("lamp", &[]));
    assert_eq!(runtime.state(id), Some(&StateBlob::new()));
    assert_eq!(runtime.deliver(id, &click()), Some(false));
    assert_eq!(runtime.tick_rate(id), None);
    let view = runtime.view(id).unwrap();
    assert!(view.states.is_empty());
    assert_eq!(view.get("level"), Some(&Value::Int(3)));
    assert_eq!(
        runtime.signature(id).unwrap().states.as_slice(),
        &[name("lit")]
    );
}

#[test]
fn behaviour_needs_one_from_the_component() {
    assert!(Behaviour::new(Arc::new(Gadgets), name("knob")).is_none());
}

#[test]
fn insert_replaces_and_remove_removes() {
    let mut runtime = Runtime::new();
    let id = ElementId(3);
    runtime.insert(id, behaviour("stopwatch"), instance("stopwatch", &[]));
    runtime.deliver(id, &click());
    runtime.insert(id, behaviour("stopwatch"), instance("stopwatch", &[]));
    assert!(!runtime.view(id).unwrap().is("running"));
    assert_eq!(runtime.ids().collect::<Vec<_>>(), [id]);
    assert!(runtime.remove(id));
    assert!(!runtime.contains(id));
    assert!(!runtime.remove(id));
}

#[test]
fn session_clock_only_moves_forward() {
    let mut clock = SessionClock::new();
    assert_eq!(clock.now(), SessionTime::ZERO);
    assert_eq!(
        clock.advance_to(SessionTime::from_millis(500)),
        SessionTime::from_millis(500)
    );
    assert_eq!(
        clock.advance_to(SessionTime::from_millis(200)),
        SessionTime::from_millis(500)
    );
    assert_eq!(
        clock.advance_by(Duration::from_micros(1500)),
        SessionTime::from_micros(501_500)
    );
    let now = clock.now();
    assert_eq!(
        now.since(SessionTime::from_millis(1)),
        Duration::from_micros(500_500)
    );
    assert_eq!(SessionTime::from_millis(1).since(now), Duration::ZERO);
    assert_eq!(
        SessionTime::from_micros(u64::MAX).after(Duration::from_secs(1)),
        SessionTime::from_micros(u64::MAX)
    );
}

#[test]
fn view_value_replaces_one_of_the_same_name() {
    let view = View::new()
        .value(name("a"), Value::Int(1))
        .value(name("a"), Value::Int(2));
    assert_eq!(view.values.len(), 1);
    assert_eq!(view.get("a"), Some(&Value::Int(2)));
    let view = View::new().state(name("on")).state(name("on"));
    assert_eq!(view.states.len(), 1);
}

#[test]
fn a_closure_is_a_live_region_pipeline() {
    let mut calls = 0;
    let mut pipeline = |region: RegionId, key: &RenderKey| {
        calls += 1;
        Some(format!("{}:{}:{}", region.0, key.step, key.values.len()))
    };
    let key = RenderKey {
        step: 2,
        values: [(name("x"), Value::Int(1))].into_iter().collect(),
        seed: 0,
    };
    let rendering = pipeline.render(RegionId(4), &key);
    assert_eq!(rendering.as_deref(), Some("4:2:1"));
    assert_eq!(calls, 1);
}

#[test]
fn state_blob_debug_is_hex() {
    assert_eq!(
        format!("{:?}", StateBlob::from_bytes(&[0, 171])),
        "StateBlob(00ab)"
    );
}
