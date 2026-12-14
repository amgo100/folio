//! The live countdown (SPEC §13.4, §10.5) in a runtime session: each
//! start mode, pausing by the presenter and by a click, the warning
//! period, expiry and `retrigger`, checked against the log of events and
//! the views it publishes.

use folio_component::{
    Abs, Control, Event, Instance, Location, Name, Point, PointerKind, QualifiedName, Rect,
    SessionTime, Size, Trigger, Value, View,
};
use folio_component_timer::{TICK, Timer};
use folio_runtime::{Behaviour, Delivery, ElementId, Placement, Retrigger, Session, Slide, Start};
use std::sync::Arc;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

fn trigger(kind: &str) -> Value {
    Value::Dict(
        [(name("trigger"), Value::Str(kind.into()))]
            .into_iter()
            .collect(),
    )
}

/// A countdown with fields, on slide 0 at `x`, with the start condition
/// the host reads from its `start` field.
fn add(session: &mut Session, id: u64, x: f64, fields: &[(&str, Value)], start: Option<Start>) {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("timer"), name("countdown")),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    let retrigger = match fields.iter().find(|(n, _)| *n == "retrigger") {
        Some((_, Value::Str(s))) if s.as_str() == "ignore" => Retrigger::Ignore,
        _ => Retrigger::Restart,
    };
    let mut placement = Placement::new(0, rect(x)).retrigger(retrigger);
    if let Some(start) = start {
        placement = placement.start(start);
    }
    let behaviour = Behaviour::new(Arc::new(Timer::new()), name("countdown")).unwrap();
    session.add(ElementId(id), behaviour, instance, placement);
}

fn rect(x: f64) -> Rect {
    Rect::new(
        Point::new(Abs::pt(x), Abs::pt(0.0)),
        Size::new(Abs::pt(80.0), Abs::pt(30.0)),
    )
}

fn click(session: &mut Session, x: f64) {
    session.pointer(
        PointerKind::Click,
        Point::new(Abs::pt(x + 5.0), Abs::pt(5.0)),
    );
}

fn secs(s: f64) -> Value {
    Value::Duration(s.into())
}

/// Moves the clock on to a time, a frame (16 ms) at a time, as a host
/// does.
fn run_to(session: &mut Session, millis: u64) {
    let mut now = session.runtime().now().as_micros() / 1000;
    while now < millis {
        now = (now + 16).min(millis);
        session.advance_to(SessionTime::from_millis(now));
    }
}

fn view(session: &Session, id: u64) -> View {
    session.runtime().view(ElementId(id)).unwrap()
}

fn state(session: &Session, id: u64) -> String {
    view(session, id).states.first().unwrap().to_string()
}

/// The time left, in milliseconds.
fn remaining(session: &Session, id: u64) -> i64 {
    match view(session, id).get("remaining") {
        Some(Value::Duration(s)) => (s.get() * 1000.0).round() as i64,
        other => panic!("no remaining: {other:?}"),
    }
}

/// The triggers and controls since the last call.
fn log(session: &mut Session) -> Vec<(u64, Event)> {
    session
        .take_deliveries()
        .into_iter()
        .filter(|d| matches!(d.event, Event::Triggered(_) | Event::Control(_)))
        .map(|Delivery { element, event }| (element.0, event))
        .collect()
}

#[test]
fn on_step_starts_it_and_it_counts_down_to_expiry() {
    let mut session = Session::new([Slide::new(2)]);
    add(
        &mut session,
        1,
        0.0,
        &[
            ("duration", secs(2.0)),
            ("start", trigger("on-step")),
            ("warn-at", secs(0.5)),
        ],
        Some(Start::Step(2)),
    );
    session.start();
    assert_eq!(state(&session, 1), "waiting");
    assert_eq!(remaining(&session, 1), 2000);
    run_to(&mut session, 1000);
    assert_eq!(remaining(&session, 1), 2000);

    session.forward();
    assert!(log(&mut session).contains(&(1, Event::Triggered(Trigger::Step(2)))));
    assert_eq!(state(&session, 1), "running");

    // It counts from its trigger, to within a tick.
    run_to(&mut session, 2000);
    let left = remaining(&session, 1);
    let tick = TICK.as_millis() as i64;
    assert!((1000 - tick..=1000 + 16).contains(&left), "{left}");
    run_to(&mut session, 2600);
    assert_eq!(state(&session, 1), "warning");

    run_to(&mut session, 3100);
    assert_eq!(state(&session, 1), "expired");
    assert_eq!(remaining(&session, 1), 0);
    assert_eq!(view(&session, 1).get("elapsed"), Some(&secs(2.0)));
    // Expired, it asks for no more ticks.
    assert_eq!(session.runtime().tick_rate(ElementId(1)), None);
}

#[test]
fn on_click_starts_it_and_a_click_restarts_it_by_retrigger() {
    let mut session = Session::new([Slide::new(1)]);
    // No start condition starts it on a click.
    add(
        &mut session,
        1,
        0.0,
        &[("duration", secs(10.0))],
        Some(Start::Click),
    );
    add(
        &mut session,
        2,
        100.0,
        &[
            ("duration", secs(10.0)),
            ("start", trigger("on-click")),
            ("retrigger", Value::Str("ignore".into())),
        ],
        Some(Start::Click),
    );
    session.start();
    click(&mut session, 0.0);
    click(&mut session, 100.0);
    assert_eq!(
        log(&mut session),
        [
            (1, Event::Triggered(Trigger::Click)),
            (2, Event::Triggered(Trigger::Click)),
        ]
    );
    run_to(&mut session, 3000);
    assert_eq!(state(&session, 1), "running");

    // A click on an `on-click` countdown is a trigger, never a pause:
    // `restart` starts it again from its duration, `ignore` keeps it.
    click(&mut session, 0.0);
    click(&mut session, 100.0);
    assert_eq!(log(&mut session), [(1, Event::Triggered(Trigger::Click))]);
    assert_eq!(remaining(&session, 1), 10_000);
    assert!(remaining(&session, 2) < 7100);
    assert_eq!(state(&session, 2), "running");
}

#[test]
fn on_label_of_a_countdown_never_fires() {
    // A countdown publishes no press count, so `on(<label>)` of one never
    // fires; the core makes it a compile error (§10.5).
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        0.0,
        &[("duration", secs(5.0))],
        Some(Start::Click),
    );
    add(
        &mut session,
        2,
        100.0,
        &[("duration", secs(5.0))],
        Some(Start::Label {
            source: ElementId(1),
            label: "timer:task".into(),
        }),
    );
    session.start();
    click(&mut session, 0.0);
    run_to(&mut session, 1000);
    assert_eq!(log(&mut session), [(1, Event::Triggered(Trigger::Click))]);
    assert_eq!(state(&session, 2), "waiting");
}

#[test]
fn manual_starts_it_by_the_start_key_and_the_pause_key_holds_it() {
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        0.0,
        &[("duration", secs(60.0)), ("start", trigger("manual"))],
        Some(Start::Manual),
    );
    add(
        &mut session,
        2,
        100.0,
        &[
            ("duration", secs(60.0)),
            ("start", trigger("manual")),
            ("pausable", Value::Bool(false)),
        ],
        Some(Start::Manual),
    );
    session.start();
    assert_eq!(session.waiting(), [ElementId(1), ElementId(2)]);
    session.start_key();
    assert_eq!(
        log(&mut session),
        [
            (1, Event::Triggered(Trigger::Presenter)),
            (2, Event::Triggered(Trigger::Presenter)),
        ]
    );
    run_to(&mut session, 10_000);

    // With none waiting, the start key pauses: only the pausable one
    // accepts `Control`.
    session.start_key();
    assert_eq!(log(&mut session), [(1, Event::Control(Control::Pause))]);
    assert_eq!(state(&session, 1), "paused");
    let held = remaining(&session, 1);
    run_to(&mut session, 20_000);
    assert_eq!(remaining(&session, 1), held);
    assert_eq!(state(&session, 2), "running");
    assert!(remaining(&session, 2) <= 40_100);

    // Resumed, it goes on from where it was held; `Control` never
    // retriggers it.
    session.pause_key();
    assert_eq!(log(&mut session), [(1, Event::Control(Control::Resume))]);
    run_to(&mut session, 25_000);
    let left = remaining(&session, 1);
    assert!(
        (held - 5000 - 16..=held - 5000 + 16).contains(&left),
        "{left} {held}"
    );
}

#[test]
fn a_click_pauses_and_resumes_one_that_starts_otherwise() {
    let mut session = Session::new([Slide::new(2)]);
    add(
        &mut session,
        1,
        0.0,
        &[
            ("duration", secs(30.0)),
            ("start", trigger("on-step")),
            ("warn-at", secs(25.0)),
        ],
        Some(Start::Step(1)),
    );
    add(
        &mut session,
        2,
        100.0,
        &[
            ("duration", secs(30.0)),
            ("start", trigger("on-step")),
            ("pausable", Value::Bool(false)),
        ],
        Some(Start::Step(1)),
    );
    session.start();
    run_to(&mut session, 6000);
    assert_eq!(state(&session, 1), "warning");

    // A paused countdown inside its warning period is `paused`.
    click(&mut session, 0.0);
    click(&mut session, 100.0);
    assert_eq!(state(&session, 1), "paused");
    assert_eq!(state(&session, 2), "running");
    let held = remaining(&session, 1);
    run_to(&mut session, 9000);
    assert_eq!(remaining(&session, 1), held);
    click(&mut session, 0.0);
    run_to(&mut session, 10_000);
    assert_eq!(state(&session, 1), "warning");
    assert!(remaining(&session, 1) < held);

    // Paused by a click, a step forward onto its start step does not
    // restart it either.
    click(&mut session, 0.0);
    assert_eq!(state(&session, 1), "paused");
    let paused = remaining(&session, 1);
    session.deliver(ElementId(1), Event::Triggered(Trigger::Step(1)));
    assert_eq!(remaining(&session, 1), paused);
    assert_eq!(state(&session, 1), "paused");
    log(&mut session);
    click(&mut session, 0.0);

    // On-step does not restart it while it runs or is paused.
    session.forward();
    session.back();
    session.forward();
    assert!(log(&mut session).is_empty());
}

#[test]
fn replaying_the_log_gives_the_same_countdowns() {
    let mut session = Session::new([Slide::new(2)]);
    add(
        &mut session,
        1,
        0.0,
        &[("duration", secs(5.0)), ("warn-at", secs(2.0))],
        Some(Start::Click),
    );
    add(
        &mut session,
        2,
        100.0,
        &[("duration", secs(3.0)), ("start", trigger("manual"))],
        Some(Start::Manual),
    );
    session.start();
    click(&mut session, 0.0);
    run_to(&mut session, 1500);
    session.start_key();
    run_to(&mut session, 2500);
    session.pause_key();
    run_to(&mut session, 4000);
    session.pause_key();
    run_to(&mut session, 9000);

    let replayed = session.log().replay();
    assert_eq!(replayed.deliveries(), session.deliveries());
    for id in [1, 2] {
        assert_eq!(view(&replayed, id), view(&session, id));
        assert_eq!(state(&session, id), "expired");
    }
}

#[test]
fn the_pause_key_resumes_a_countdown_a_click_paused() {
    // #1363: the session reads that the countdown is paused from its view
    // (`paused`), so the first press of the pause key resumes it.
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        0.0,
        &[("duration", secs(30.0)), ("start", trigger("on-step"))],
        Some(Start::Step(1)),
    );
    add(
        &mut session,
        2,
        100.0,
        &[("duration", secs(30.0)), ("start", trigger("on-step"))],
        Some(Start::Step(1)),
    );
    session.start();
    run_to(&mut session, 2000);
    click(&mut session, 0.0);
    assert_eq!(state(&session, 1), "paused");
    assert!(!session.is_held(0), "the other countdown runs");

    // Something runs: the key pauses everything.
    log(&mut session);
    session.pause_key();
    assert_eq!(state(&session, 2), "paused");
    assert!(session.is_paused(0) && session.is_held(0));
    // Nothing runs and something is paused: the key resumes both.
    session.pause_key();
    assert_eq!(state(&session, 1), "running");
    assert_eq!(state(&session, 2), "running");
    assert!(!session.is_paused(0) && !session.is_held(0));
    log(&mut session);

    // Both paused by clicks while the slide's flag is off: the slide is
    // held, and one press of the key resumes them.
    click(&mut session, 0.0);
    click(&mut session, 100.0);
    assert!(!session.is_paused(0));
    assert!(session.is_held(0));
    let held = remaining(&session, 1);
    session.pause_key();
    assert_eq!(
        log(&mut session),
        [
            (1, Event::Control(Control::Resume)),
            (2, Event::Control(Control::Resume))
        ]
    );
    run_to(&mut session, 4000);
    assert_eq!(state(&session, 1), "running");
    assert!(remaining(&session, 1) < held);
    assert!(!session.is_held(0));
}
