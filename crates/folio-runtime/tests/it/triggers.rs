//! Start conditions and presenter controls (SPEC §10.3, §10.5): each
//! trigger kind, `retrigger`, the start and pause keys and `#animate`
//! timelines, checked against the log of what reached which element.

use std::sync::Arc;
use std::time::Duration;

use folio_component::{
    Abs, Component, ComponentManifest, ComponentName, Control, Declarations, Event, Instance,
    Location, Point, PointerKind, PublishedValue, QualifiedName, RuntimeBehaviour,
    RuntimeSignature, SessionTime, StateBlob, StaticFallback, Target, Trigger, Value, ValueKind,
    View,
};
use folio_runtime::{
    Behaviour, ElementId, Entry, Placement, Retrigger, Session, Slide, Standing, Start, Timeline,
    TimelineRun,
};

use crate::session::{log, name, pt, read, rect};

fn write(state: &mut StateBlob, value: i64) {
    state.set(&value.to_le_bytes());
}

/// Runs for five ticks of 100 ms from each trigger, holds while paused
/// and accepts `Control`; its state is the ticks left, negative while
/// held.
#[derive(Debug)]
struct Run;

impl RuntimeBehaviour for Run {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new().control(true)
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn on_event(&self, _: &Instance, state: &mut StateBlob, event: &Event) {
        let left = read(state);
        match event {
            Event::Triggered(_) => write(state, 5),
            Event::Tick(_) if left > 0 => write(state, left - 1),
            Event::Control(Control::Pause) if left > 0 => write(state, -left),
            Event::Control(Control::Resume) if left < 0 => write(state, -left),
            _ => {}
        }
    }

    fn tick_rate(&self, _: &Instance, state: &StateBlob) -> Option<Duration> {
        (read(state) > 0).then_some(Duration::from_millis(100))
    }
}

/// A button: it publishes how often it was clicked as a press count.
#[derive(Debug)]
struct Button;

impl RuntimeBehaviour for Button {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new().value(PublishedValue::new(
            name("presses"),
            ValueKind::Presses,
            Value::Int(0),
        ))
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn on_event(&self, _: &Instance, state: &mut StateBlob, event: &Event) {
        if let Event::Pointer {
            kind: PointerKind::Click,
            ..
        } = event
        {
            write(state, read(state) + 1);
        }
    }

    fn view(&self, _: &Instance, state: &StateBlob) -> View {
        View::new().value(name("presses"), Value::Int(read(state)))
    }
}

/// What a drag moves, which passes a click on.
#[derive(Debug)]
struct Handle;

impl RuntimeBehaviour for Handle {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new().passes_clicks(true)
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }
}

struct Rig;

impl Component for Rig {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("rig").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        Declarations::new()
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        match element {
            "run" => Some(&Run),
            "button" => Some(&Button),
            "handle" => Some(&Handle),
            _ => None,
        }
    }
}

fn entry(id: u64, element: &str, placement: Placement) -> Entry {
    let instance = Instance::new(
        QualifiedName::qualified(name("rig"), name(element)),
        Location::DETACHED,
    );
    let behaviour = Behaviour::new(Arc::new(Rig), name(element)).unwrap();
    Entry::new(ElementId(id), behaviour, instance, placement)
}

fn add(session: &mut Session, id: u64, element: &str, placement: Placement) {
    let Entry {
        id,
        behaviour,
        fields,
        placement,
        ..
    } = entry(id, element, placement);
    session.add(id, behaviour, fields, placement);
}

fn at(slide: usize, x: f64) -> Placement {
    Placement::new(slide, rect(x, 0., 50., 20.))
}

fn click(session: &mut Session, x: f64) {
    session.pointer(PointerKind::Click, pt(x + 10., 10.));
}

fn triggers(session: &mut Session) -> Vec<(u64, Event)> {
    log(session)
        .into_iter()
        .filter(|(_, e)| matches!(e, Event::Triggered(_) | Event::Control(_)))
        .collect()
}

fn ms(millis: u64) -> SessionTime {
    SessionTime::from_millis(millis)
}

/// Moves the clock on to a time in steps of 100 ms, so that every tick
/// due on the way comes.
fn run_to(session: &mut Session, millis: u64) {
    let mut now = session.runtime().now().as_micros() / 1000;
    while now < millis {
        now = (now + 100).min(millis);
        session.advance_to(ms(now));
    }
}

#[test]
fn on_step_fires_entering_its_step_forward_and_not_while_running() {
    let mut session = Session::new([Slide::new(1), Slide::new(3), Slide::new(1)]);
    add(&mut session, 1, "run", at(1, 0.).start(Start::Step(2)));
    session.start();
    session.forward();
    assert_eq!(triggers(&mut session), []);

    // Step 2 entered moving forward: after `StepEnter`.
    session.forward();
    assert_eq!(
        log(&mut session),
        [
            (1, Event::StepLeave(1)),
            (1, Event::StepEnter(2)),
            (1, Event::Triggered(Trigger::Step(2))),
        ]
    );
    assert!(session.is_active(ElementId(1)));

    // Stepping back and forward again, or leaving the slide and coming
    // back, does not restart it while it runs, whatever `retrigger` says.
    session.back();
    session.forward();
    session.forward();
    session.forward();
    session.back();
    session.back();
    assert_eq!(triggers(&mut session), []);
    assert_eq!(session.current(), Some((1, 2)));

    // Coming back to step 2 moving backward does not start it either,
    // even once it has stopped.
    run_to(&mut session, 1000);
    assert!(!session.is_active(ElementId(1)));
    session.forward();
    session.back();
    assert_eq!(triggers(&mut session), []);

    // Once it has stopped, entering step 2 forward starts it again,
    // from the slide before as well.
    session.back();
    session.forward();
    assert_eq!(
        triggers(&mut session),
        [(1, Event::Triggered(Trigger::Step(2)))]
    );
    run_to(&mut session, 2000);
    session.go_to(0, 1);
    session.go_to(1, 2);
    assert_eq!(
        triggers(&mut session),
        [(1, Event::Triggered(Trigger::Step(2)))]
    );
}

#[test]
fn on_step_one_fires_entering_the_slide() {
    let mut session = Session::new([Slide::new(1), Slide::new(2)]);
    add(&mut session, 1, "run", at(1, 0.).start(Start::Step(1)));
    session.start();
    session.forward();
    assert_eq!(
        triggers(&mut session),
        [(1, Event::Triggered(Trigger::Step(1)))]
    );
}

#[test]
fn on_click_fires_on_a_click_on_the_element_by_retrigger() {
    let mut session = Session::new([Slide::new(1)]);
    add(&mut session, 1, "run", at(0, 0.).start(Start::Click));
    add(
        &mut session,
        2,
        "run",
        at(0, 100.).start(Start::Click).retrigger(Retrigger::Ignore),
    );
    session.start();
    log(&mut session);

    // A click elsewhere triggers nothing.
    session.pointer(PointerKind::Click, pt(300., 10.));
    assert_eq!(log(&mut session), []);

    // The click reaches the element, then the trigger.
    click(&mut session, 0.);
    assert_eq!(
        log(&mut session),
        [
            (
                1,
                Event::Pointer {
                    kind: PointerKind::Click,
                    pos: pt(10., 10.)
                }
            ),
            (1, Event::Triggered(Trigger::Click)),
        ]
    );
    // `restart` (the default) triggers it again while it runs.
    click(&mut session, 0.);
    assert_eq!(
        triggers(&mut session),
        [(1, Event::Triggered(Trigger::Click))]
    );

    // `ignore` does not, until it has stopped.
    click(&mut session, 100.);
    click(&mut session, 100.);
    assert_eq!(
        triggers(&mut session),
        [(2, Event::Triggered(Trigger::Click))]
    );
    run_to(&mut session, 1000);
    click(&mut session, 100.);
    assert_eq!(
        triggers(&mut session),
        [(2, Event::Triggered(Trigger::Click))]
    );

    // Down and up are not clicks.
    session.pointer(PointerKind::Down, pt(10., 10.));
    session.pointer(PointerKind::Up, pt(10., 10.));
    assert_eq!(triggers(&mut session), []);
}

#[test]
fn on_label_fires_when_the_press_count_goes_up() {
    let mut session = Session::new([Slide::new(1)]);
    add(&mut session, 1, "button", at(0, 0.));
    let go = Start::Label {
        source: ElementId(1),
        label: "go".into(),
    };
    add(&mut session, 2, "run", at(0, 100.).start(go.clone()));
    add(
        &mut session,
        3,
        "run",
        at(0, 200.).start(go).retrigger(Retrigger::Ignore),
    );
    // A label the build does not place, as one the variant hides: the
    // trigger never fires (§4.5).
    add(
        &mut session,
        4,
        "run",
        at(0, 300.).start(Start::Label {
            source: ElementId(9),
            label: "hidden".into(),
        }),
    );
    session.start();
    log(&mut session);

    click(&mut session, 0.);
    assert_eq!(
        log(&mut session),
        [
            (
                1,
                Event::Pointer {
                    kind: PointerKind::Click,
                    pos: pt(10., 10.)
                }
            ),
            (2, Event::Triggered(Trigger::Label("go".into()))),
            (3, Event::Triggered(Trigger::Label("go".into()))),
        ]
    );
    // A second press restarts the one that restarts and leaves the other.
    click(&mut session, 0.);
    assert_eq!(
        triggers(&mut session),
        [(2, Event::Triggered(Trigger::Label("go".into())))]
    );
    // A click on the triggered element is not a press.
    click(&mut session, 100.);
    assert_eq!(triggers(&mut session), []);
}

#[test]
fn the_start_key_starts_the_waiting_and_then_pauses() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    add(&mut session, 1, "run", at(0, 0.).start(Start::Manual));
    add(&mut session, 2, "run", at(0, 100.).start(Start::Click));
    add(&mut session, 3, "run", at(0, 200.).start(Start::Manual));
    add(&mut session, 4, "run", at(1, 0.).start(Start::Manual));
    add(&mut session, 5, "button", at(0, 300.));
    session.start();
    log(&mut session);
    assert_eq!(session.waiting(), [ElementId(1), ElementId(3)]);

    // Every waiting element of the slide, and only those: starting one
    // pauses no other.
    click(&mut session, 100.);
    session.start_key();
    assert_eq!(
        triggers(&mut session),
        [
            (2, Event::Triggered(Trigger::Click)),
            (1, Event::Triggered(Trigger::Presenter)),
            (3, Event::Triggered(Trigger::Presenter)),
        ]
    );
    assert_eq!(session.waiting(), []);
    assert!(!session.is_paused(0));

    // With none waiting, it is the pause key: `Control` to every element
    // that accepts it, the button left out.
    session.start_key();
    let pause = |id| (id, Event::Control(Control::Pause));
    assert_eq!(triggers(&mut session), [pause(1), pause(2), pause(3)]);
    assert!(session.is_paused(0));
    assert!(session.is_active(ElementId(1)));

    // Held, they do not tick.
    session.advance_to(ms(1000));
    assert_eq!(read(session.runtime().state(ElementId(1)).unwrap()), -5);
    assert!(session.is_active(ElementId(1)));

    // The pause key resumes them.
    session.pause_key();
    let resume = |id| (id, Event::Control(Control::Resume));
    assert_eq!(triggers(&mut session), [resume(1), resume(2), resume(3)]);
    assert!(!session.is_paused(0));
    assert_eq!(read(session.runtime().state(ElementId(1)).unwrap()), 5);

    // On the next slide its own element waits.
    session.forward();
    assert_eq!(session.waiting(), [ElementId(4)]);
    session.start_key();
    assert_eq!(
        triggers(&mut session),
        [(4, Event::Triggered(Trigger::Presenter))]
    );
}

#[test]
fn where_a_timeline_stands_changes_only_on_events() {
    // What a host tells a client that runs the clock itself (#1306).
    let mut session = Session::new([Slide::new(2)]);
    session.set_timelines([(
        ElementId(10),
        Timeline::new(
            0,
            rect(0., 100., 100., 100.),
            Duration::ZERO,
            Duration::from_millis(2400),
            Duration::from_secs(4),
            Start::Step(2),
        ),
    )]);
    session.start();
    assert_eq!(
        session.timeline_run(ElementId(10)),
        Some(TimelineRun::Waiting)
    );
    assert_eq!(session.timeline_run(ElementId(11)), None);
    session.advance_to(ms(500));
    session.forward();
    let running = Some(TimelineRun::Running {
        since: ms(500),
        before: Duration::ZERO,
    });
    assert_eq!(session.timeline_run(ElementId(10)), running);
    // The clock moves on; where it stands does not change.
    session.advance_to(ms(1500));
    assert_eq!(session.timeline_run(ElementId(10)), running);
    session.pause_key();
    assert_eq!(
        session.timeline_run(ElementId(10)),
        Some(TimelineRun::Held {
            elapsed: Duration::from_secs(1)
        })
    );
    session.advance_to(ms(2000));
    session.pause_key();
    assert_eq!(
        session.timeline_run(ElementId(10)),
        Some(TimelineRun::Running {
            since: ms(2000),
            before: Duration::from_secs(1),
        })
    );
}

#[test]
fn timelines_run_on_the_session_clock_and_hold_while_paused() {
    let mut session = Session::new([Slide::new(2)]);
    let animate = |start| {
        Timeline::new(
            0,
            rect(0., 100., 100., 100.),
            Duration::ZERO,
            Duration::from_millis(2400),
            Duration::from_secs(4),
            start,
        )
    };
    session.set_timelines([
        (ElementId(10), animate(Start::Step(2))),
        (
            ElementId(11),
            animate(Start::Manual).retrigger(Retrigger::Ignore),
        ),
    ]);
    session.start();
    assert_eq!(session.waiting(), [ElementId(11)]);
    assert_eq!(session.timeline_time(ElementId(10)), Some(Duration::ZERO));

    session.forward();
    assert_eq!(
        triggers(&mut session),
        [(10, Event::Triggered(Trigger::Step(2)))]
    );
    session.advance_to(ms(1000));
    assert_eq!(
        session.timeline_time(ElementId(10)),
        Some(Duration::from_millis(600))
    );

    // The start key starts the manual one; the step one is not waiting.
    session.start_key();
    assert_eq!(
        triggers(&mut session),
        [(11, Event::Triggered(Trigger::Presenter))]
    );

    // The pause key holds both, and the clock moves on without them.
    session.pause_key();
    assert_eq!(
        triggers(&mut session),
        [
            (10, Event::Control(Control::Pause)),
            (11, Event::Control(Control::Pause)),
        ]
    );
    session.advance_to(ms(3000));
    assert_eq!(
        session.timeline_time(ElementId(10)),
        Some(Duration::from_millis(600))
    );
    assert_eq!(session.timeline_time(ElementId(11)), Some(Duration::ZERO));

    // Resumed, they go on from where they were held.
    session.pause_key();
    session.advance_to(ms(4000));
    assert_eq!(
        session.timeline_time(ElementId(10)),
        Some(Duration::from_millis(1200))
    );
    assert_eq!(
        session.timeline_time(ElementId(11)),
        Some(Duration::from_millis(600))
    );

    // A click on the box of one that starts on a step does nothing; the
    // end is `to`, and it stays there.
    session.pointer(PointerKind::Click, pt(10., 110.));
    session.advance_to(ms(10_000));
    assert_eq!(
        session.timeline_time(ElementId(10)),
        Some(Duration::from_millis(2400))
    );
    assert!(!session.is_active(ElementId(10)));
    log(&mut session);

    // Ended, it starts again entering its step forward.
    session.back();
    session.forward();
    assert_eq!(
        triggers(&mut session),
        [(10, Event::Triggered(Trigger::Step(2)))]
    );
    assert_eq!(session.timeline_time(ElementId(10)), Some(Duration::ZERO));
}

#[test]
fn a_click_restarts_a_timeline_by_retrigger() {
    let mut session = Session::new([Slide::new(1)]);
    let timeline = Timeline::new(
        0,
        rect(0., 0., 100., 100.),
        Duration::from_secs(1),
        Duration::from_secs(3),
        Duration::from_secs(2),
        Start::Click,
    );
    session.set_timelines([(ElementId(7), timeline.clone())]);
    session.start();
    session.pointer(PointerKind::Click, pt(50., 50.));
    session.advance_to(ms(1000));
    assert_eq!(
        session.timeline_time(ElementId(7)),
        Some(Duration::from_secs(2))
    );
    session.pointer(PointerKind::Click, pt(50., 50.));
    assert_eq!(
        session.timeline_time(ElementId(7)),
        Some(Duration::from_secs(1))
    );
    assert_eq!(
        triggers(&mut session),
        [
            (7, Event::Triggered(Trigger::Click)),
            (7, Event::Triggered(Trigger::Click)),
        ]
    );

    // Set again under its number, it keeps running.
    session.advance_to(ms(1500));
    session.set_timelines([(ElementId(7), timeline.retrigger(Retrigger::Ignore))]);
    assert_eq!(
        session.timeline_time(ElementId(7)),
        Some(Duration::from_millis(1500))
    );
    session.pointer(PointerKind::Click, pt(50., 50.));
    assert_eq!(triggers(&mut session), []);
}

#[test]
fn a_recompile_keeps_who_has_started_and_the_pause() {
    let mut session = Session::new([Slide::new(1)]);
    add(&mut session, 1, "run", at(0, 0.).start(Start::Manual));
    add(&mut session, 2, "run", at(0, 100.).start(Start::Manual));
    session.start();
    session.start_key();
    session.pause_key();
    assert!(session.is_paused(0));

    // Element 2 is new in the edit: it waits again. Element 1 is kept,
    // started and held.
    session.recompile(
        [Slide::new(1), Slide::new(1)],
        [
            entry(1, "run", at(1, 0.).start(Start::Manual)),
            entry(2, "button", at(1, 100.)),
            entry(3, "run", at(1, 200.).start(Start::Manual)),
        ],
        Some(1),
    );
    assert_eq!(session.current(), Some((1, 1)));
    assert!(session.is_paused(1));
    assert!(!session.is_paused(0));
    assert_eq!(session.waiting(), [ElementId(3)]);
    assert!(session.is_active(ElementId(1)));
}

#[test]
fn replaying_the_log_reproduces_triggers_and_controls() {
    let mut session = Session::new([Slide::new(2)]);
    add(&mut session, 1, "button", at(0, 0.));
    add(
        &mut session,
        2,
        "run",
        at(0, 100.).start(Start::Label {
            source: ElementId(1),
            label: "go".into(),
        }),
    );
    add(&mut session, 3, "run", at(0, 200.).start(Start::Step(2)));
    session.set_timelines([(
        ElementId(4),
        Timeline::new(
            0,
            rect(0., 100., 100., 100.),
            Duration::ZERO,
            Duration::from_secs(1),
            Duration::from_secs(1),
            Start::Manual,
        ),
    )]);
    session.start();
    click(&mut session, 0.);
    session.forward();
    session.start_key();
    session.advance_to(ms(300));
    session.pause_key();
    session.advance_to(ms(600));
    session.start_key();
    session.advance_to(ms(900));

    let replayed = session.log().replay();
    assert_eq!(replayed.deliveries(), session.deliveries());
    assert_eq!(
        replayed.timeline_time(ElementId(4)),
        session.timeline_time(ElementId(4))
    );
    assert_eq!(
        session.timeline_time(ElementId(4)),
        Some(Duration::from_millis(600))
    );
}

#[test]
fn what_starts_on_a_paused_slide_starts_held() {
    let mut session = Session::new([Slide::new(2)]);
    add(&mut session, 1, "run", at(0, 0.).start(Start::Step(2)));
    add(&mut session, 2, "run", at(0, 100.).start(Start::Manual));
    session.set_timelines([(
        ElementId(3),
        Timeline::new(
            0,
            rect(0., 100., 100., 100.),
            Duration::ZERO,
            Duration::from_secs(1),
            Duration::from_secs(1),
            Start::Step(2),
        ),
    )]);
    session.start();
    session.pause_key();
    log(&mut session);

    // Entering step 2 on the paused slide: the element is triggered and
    // held, the timeline held at its start.
    session.forward();
    assert_eq!(
        triggers(&mut session),
        [
            (1, Event::Triggered(Trigger::Step(2))),
            (1, Event::Control(Control::Pause)),
            (3, Event::Triggered(Trigger::Step(2))),
        ]
    );
    run_to(&mut session, 500);
    assert_eq!(session.timeline_time(ElementId(3)), Some(Duration::ZERO));
    assert_eq!(read(session.runtime().state(ElementId(1)).unwrap()), -5);

    // The start key resumes the slide, then starts the waiting element.
    session.start_key();
    assert_eq!(
        triggers(&mut session),
        [
            (1, Event::Control(Control::Resume)),
            (2, Event::Control(Control::Resume)),
            (3, Event::Control(Control::Resume)),
            (2, Event::Triggered(Trigger::Presenter)),
        ]
    );
    assert!(!session.is_paused(0));
    run_to(&mut session, 1000);
    assert_eq!(
        session.timeline_time(ElementId(3)),
        Some(Duration::from_millis(500))
    );
}

#[test]
fn a_replaced_element_or_a_changed_start_waits_again() {
    let mut session = Session::new([Slide::new(1)]);
    add(&mut session, 1, "run", at(0, 0.).start(Start::Manual));
    add(&mut session, 2, "run", at(0, 100.).start(Start::Click));
    session.start();
    session.start_key();
    click(&mut session, 100.);
    assert_eq!(session.waiting(), []);

    // Replaced by `add`, it waits again.
    add(&mut session, 1, "run", at(0, 0.).start(Start::Manual));
    assert_eq!(session.waiting(), [ElementId(1)]);
    session.start_key();

    // An edit makes the clicked one manual: it waits for the start key.
    session.recompile(
        [Slide::new(1)],
        [
            entry(1, "run", at(0, 0.).start(Start::Manual)),
            entry(2, "run", at(0, 100.).start(Start::Manual)),
        ],
        Some(0),
    );
    assert_eq!(session.waiting(), [ElementId(2)]);
}

#[test]
fn a_held_timeline_keeps_its_slide_paused_where_an_edit_moves_it() {
    let timeline = |slide| {
        Timeline::new(
            slide,
            rect(0., 0., 100., 100.),
            Duration::ZERO,
            Duration::from_secs(1),
            Duration::from_secs(1),
            Start::Manual,
        )
    };
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    session.set_timelines([(ElementId(5), timeline(1))]);
    session.go_to(1, 1);
    session.start_key();
    session.pause_key();
    session.go_to(0, 1);
    assert!(session.is_paused(1));

    // A slide is inserted before both; the host sets the timelines again.
    session.recompile([Slide::new(1); 3], [], Some(1));
    session.set_timelines([(ElementId(5), timeline(2))]);
    assert_eq!(session.current(), Some((1, 1)));
    assert!(!session.is_paused(0));
    assert!(!session.is_paused(1));
    assert!(session.is_paused(2));

    // Removed, it leaves no slide paused.
    session.set_timelines([]);
    assert!(!session.is_paused(2));

    // A duration under a microsecond ends at once.
    session.set_timelines([(
        ElementId(6),
        Timeline::new(
            1,
            rect(0., 0., 100., 100.),
            Duration::ZERO,
            Duration::from_secs(1),
            Duration::from_nanos(500),
            Start::Manual,
        ),
    )]);
    session.start_key();
    assert_eq!(
        session.timeline_time(ElementId(6)),
        Some(Duration::from_secs(1))
    );
}

#[test]
fn a_slide_paused_ahead_stays_paused_when_an_edit_moves_it() {
    let timeline = |slide| {
        let second = Duration::from_secs(1);
        let to = rect(0., 0., 100., 100.);
        Timeline::new(slide, to, Duration::ZERO, second, second, Start::Manual)
    };
    let mut session = Session::new([Slide::new(1)]);
    session.set_timelines([(ElementId(5), timeline(0))]);
    session.start();
    session.pause_key();
    assert!(session.is_paused(0));
    session.recompile([Slide::new(1); 2], [], Some(1));
    session.set_timelines([(ElementId(5), timeline(1))]);
    assert!(session.is_paused(1));
    // Without its animation there is nothing to pause.
    session.set_timelines([]);
    assert!(!session.is_paused(1));
}

#[test]
fn a_press_on_a_track_is_on_its_own_element() {
    let mut session = Session::new([Slide::new(1)]);
    // The second box reaches up into the first one's track.
    let above = Placement::new(0, rect(0., 0., 50., 20.)).track(Abs::pt(6.));
    add(&mut session, 1, "button", above);
    let below = Placement::new(0, rect(0., 12., 50., 20.));
    add(&mut session, 2, "button", below);
    session.start();
    for (y, id) in [(5., 1), (13., 2), (15., 1), (21., 2)] {
        let at = Point::new(Abs::pt(10.), Abs::pt(y));
        session.pointer(PointerKind::Down, at);
        session.pointer(PointerKind::Up, at);
        assert_eq!(session.focus(), Some(ElementId(id)), "{y}");
    }
}

#[test]
fn a_jump_forward_enters_the_steps_it_passes() {
    let mut session = Session::new([Slide::new(1), Slide::new(3)]);
    add(&mut session, 1, "run", at(1, 0.).start(Start::Step(2)));
    add(&mut session, 2, "run", at(1, 100.).start(Start::Step(1)));
    add(&mut session, 3, "run", at(1, 200.).start(Start::Step(3)));
    session.start();
    session.go_to(1, 2);
    assert_eq!(
        triggers(&mut session),
        [
            (1, Event::Triggered(Trigger::Step(2))),
            (2, Event::Triggered(Trigger::Step(1))),
        ]
    );
}

/// Two runs that the first step starts and two that the start key does, one
/// of each on each of the two pages of the first slide's first step (SPEC
/// §11.4, D-2044-1).
fn two_pages() -> Session {
    let mut session = Session::new([Slide::new(2), Slide::new(1)]);
    let second = || {
        Standing::new([
            (1, [(1, rect(0., 0., 50., 20.))]),
            (2, [(1, rect(0., 0., 50., 20.))]),
        ])
    };
    for (id, start) in [(1, Start::Step(1)), (2, Start::Manual)] {
        add(&mut session, id, "run", at(0, 0.0).start(start.clone()));
        add(
            &mut session,
            id + 2,
            "run",
            at(0, 0.0).start(start).standing(second()),
        );
    }
    session
}

#[test]
fn what_starts_on_a_step_waits_for_its_page() {
    let mut session = two_pages();
    session.start();
    let started = |session: &mut Session| -> Vec<u64> {
        triggers(session).into_iter().map(|(id, _)| id).collect()
    };
    assert_eq!(started(&mut session), [1]);
    // The start key starts what waits on the page shown.
    session.start_key();
    assert_eq!(started(&mut session), [2]);
    // Turning the page starts what the step starts there, and only once.
    assert!(session.go_to_part(0, 1, 1));
    assert_eq!((session.current(), session.part()), (Some((0, 1)), 1));
    assert_eq!(started(&mut session), [3]);
    assert!(session.go_to_part(0, 1, 0));
    assert!(session.go_to_part(0, 1, 1));
    assert_eq!(started(&mut session), []);
    session.start_key();
    assert_eq!(started(&mut session), [4]);
    // The log replays to the same page and deliveries.
    let replayed = session.log().replay();
    assert_eq!(replayed.part(), session.part());
    assert_eq!(replayed.current(), session.current());
    assert_eq!(replayed.waiting(), session.waiting());
}

#[test]
fn a_page_left_out_starts_with_the_next_step_or_not_at_all() {
    // The next step starts what the step before it could not show.
    let mut session = two_pages();
    session.start();
    triggers(&mut session);
    assert!(session.go_to_part(0, 2, 0));
    assert_eq!(triggers(&mut session).len(), 1);
    // Leaving the slide forgets it.
    let mut session = two_pages();
    session.start();
    triggers(&mut session);
    assert!(session.go_to_part(1, 1, 0));
    assert_eq!(triggers(&mut session), []);
}

#[test]
fn only_the_page_shown_takes_input() {
    let mut session = Session::new([Slide::new(1)]);
    add(&mut session, 1, "button", at(0, 0.0));
    add(
        &mut session,
        2,
        "button",
        at(0, 0.0).standing(Standing::new([(1, [(1, rect(0., 0., 50., 20.))])])),
    );
    session.start();
    let presses = |session: &Session, id| {
        let view = session.runtime().view(ElementId(id)).unwrap();
        folio_component::published_value(&view.values, "presses").cloned()
    };
    click(&mut session, 5.0);
    assert_eq!(session.focus(), Some(ElementId(1)));
    session.go_to_part(0, 1, 1);
    // The focus stays with the page it was on.
    assert_eq!(session.focus(), None);
    click(&mut session, 5.0);
    click(&mut session, 5.0);
    assert_eq!(presses(&session, 1), Some(Value::Int(1)));
    assert_eq!(presses(&session, 2), Some(Value::Int(2)));
    let seen: Vec<_> = session.mirror().iter().map(|item| item.element).collect();
    assert_eq!(seen, [ElementId(2)]);
}

#[test]
fn an_edit_that_brings_an_element_onto_the_page_shown_starts_it() {
    let second = || Standing::new([(1, [(1, rect(0., 0., 50., 20.))])]);
    for (after, started) in [
        // The slide fits its page after the edit.
        (at(0, 0.0).start(Start::Step(1)), 1),
        (at(0, 0.0).start(Start::Step(1)).standing(second()), 0),
        // The edit gave it another start.
        (at(0, 0.0).start(Start::Manual), 0),
        // The edit moved it to the next slide.
        (at(1, 0.0).start(Start::Step(1)), 0),
    ] {
        let slides = || [Slide::new(1), Slide::new(1)];
        let mut session = Session::new(slides());
        let before = at(0, 0.0).start(Start::Step(1)).standing(second());
        session.recompile(slides(), [entry(1, "run", before)], None);
        session.start();
        assert_eq!(triggers(&mut session), []);
        session.recompile(slides(), [entry(1, "run", after)], Some(0));
        session.go_to_part(0, 1, 0);
        assert_eq!(triggers(&mut session).len(), started);
        assert_eq!(session.log().replay().part(), session.part());
    }
}

#[test]
fn what_its_step_hides_waits_for_no_page() {
    let mut session = Session::new([Slide::new(2)]);
    let hidden = |start| at(0, 0.0).start(start).hidden_on([2]);
    add(&mut session, 1, "run", hidden(Start::Step(2)));
    add(&mut session, 2, "run", hidden(Start::Manual));
    session.start();
    session.go_to_part(0, 2, 1);
    assert_eq!(triggers(&mut session).len(), 1);
    assert_eq!(session.waiting(), [ElementId(2)]);
}

#[test]
fn what_breaks_across_pages_takes_input_on_each() {
    let here = |x| rect(x, 0., 50., 20.);
    let mut session = Session::new([Slide::new(1)]);
    let both = Standing::new([(1, [(0, here(0.)), (1, here(100.))])]);
    add(&mut session, 1, "button", at(0, 0.0).standing(both.clone()));
    let duration = Duration::from_secs(2);
    let moving = Timeline::new(
        0,
        here(0.),
        Duration::ZERO,
        duration,
        duration,
        Start::Click,
    );
    let below = Standing::new([(1, [(0, here(200.)), (1, here(300.))])]);
    session.set_timelines([(ElementId(9), moving.standing(below))]);
    session.start();
    session.go_to_part(0, 1, 1);
    assert_eq!(session.mirror().len(), 1);
    click(&mut session, 0.0);
    assert_eq!(session.focus(), None, "it is not there on this page");
    click(&mut session, 100.0);
    assert_eq!(session.focus(), Some(ElementId(1)));
    click(&mut session, 200.0);
    assert_eq!(
        session.timeline_run(ElementId(9)),
        Some(TimelineRun::Waiting)
    );
    click(&mut session, 300.0);
    assert_ne!(
        session.timeline_run(ElementId(9)),
        Some(TimelineRun::Waiting)
    );
}

#[test]
fn the_pause_is_offered_only_while_there_is_something_to_pause() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    add(&mut session, 1, "run", at(0, 0.).start(Start::Manual));
    add(&mut session, 2, "button", at(1, 0.));
    session.start();
    // Before it starts the slide can be paused ahead, while it runs it can
    // be paused, and paused it can go on.
    assert!(session.is_pausable(0));
    session.start_key();
    assert!(session.is_pausable(0) && !session.is_held(0));
    session.pause_key();
    assert!(session.is_pausable(0) && session.is_held(0));
    session.pause_key();
    run_to(&mut session, 1000);
    log(&mut session);

    // Ended, there is nothing to pause: neither key does anything.
    assert!(!session.is_pausable(0));
    session.pause_key();
    session.start_key();
    assert!(!session.is_held(0) && !session.is_paused(0));
    assert_eq!(triggers(&mut session), []);

    // Nor is there on a slide with a control alone.
    session.forward();
    assert!(!session.is_pausable(1));
    session.pause_key();
    assert!(!session.is_held(1));
}

#[test]
fn a_pause_ends_with_what_it_held() {
    let mut session = Session::new([Slide::new(1)]);
    add(&mut session, 1, "run", at(0, 0.).start(Start::Click));
    session.start();
    click(&mut session, 0.);
    session.pause_key();
    assert!(session.is_held(0));
    // Something else lets it go on, as a click on a countdown does, and it
    // runs out: the slide is no longer paused, and a click starts it again,
    // running.
    session.deliver(ElementId(1), Event::Control(Control::Resume));
    run_to(&mut session, 1000);
    assert!(!session.is_pausable(0));
    assert!(!session.is_held(0) && !session.is_paused(0));
    assert!(!session.is_active(ElementId(1)));
    log(&mut session);
    click(&mut session, 0.);
    assert_eq!(
        triggers(&mut session),
        [(1, Event::Triggered(Trigger::Click))]
    );
}

#[test]
fn an_animation_that_has_ended_leaves_nothing_to_pause() {
    let mut session = Session::new([Slide::new(1)]);
    session.set_timelines([(
        ElementId(1),
        Timeline::new(
            0,
            rect(0., 0., 100., 100.),
            Duration::ZERO,
            Duration::from_secs(1),
            Duration::from_secs(2),
            Start::Manual,
        ),
    )]);
    session.start();
    assert!(session.is_pausable(0));
    assert_eq!(session.next_end(0), None);
    session.start_key();
    assert_eq!(session.next_end(0), Some(ms(2000)));
    session.advance_to(ms(500));
    session.pause_key();
    assert_eq!(session.next_end(0), None);
    session.advance_to(ms(1000));
    session.pause_key();
    assert_eq!(session.next_end(0), Some(ms(2500)));
    session.advance_to(ms(2500));
    assert_eq!(session.next_end(0), None);
    assert!(!session.is_pausable(0) && !session.is_held(0));
}

#[test]
fn a_click_on_an_element_for_drags_starts_the_animation_under_it() {
    let mut session = Session::new([Slide::new(1)]);
    add(&mut session, 1, "handle", at(0, 0.));
    let timeline = Timeline::new(
        0,
        rect(0., 0., 50., 20.),
        Duration::ZERO,
        Duration::from_secs(2),
        Duration::from_secs(2),
        Start::Click,
    );
    session.set_timelines([(ElementId(7), timeline)]);
    session.start();
    // A drag turns the element, and its click starts nothing.
    for (kind, x) in [
        (PointerKind::Down, 10.),
        (PointerKind::Move, 40.),
        (PointerKind::Move, 10.),
        (PointerKind::Up, 10.),
        (PointerKind::Click, 10.),
    ] {
        session.pointer(kind, pt(x, 10.));
    }
    assert_eq!(triggers(&mut session), []);
    for (kind, x) in [
        (PointerKind::Down, 10.),
        (PointerKind::Move, 11.),
        (PointerKind::Up, 11.),
        (PointerKind::Click, 11.),
    ] {
        session.pointer(kind, pt(x, 10.));
    }
    let click = Event::Triggered(Trigger::Click);
    assert_eq!(triggers(&mut session), [(7, click)]);
}
