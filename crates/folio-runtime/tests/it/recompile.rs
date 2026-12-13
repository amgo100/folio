//! State kept across recompiles (SPEC §10.5, "Persistence") and the
//! one-frame budget ("Budget").

use std::sync::Arc;
use std::time::Duration;

use folio_component::{Event, Instance, Location, QualifiedName, SessionTime, Value};
use folio_runtime::{
    Behaviour, ElementId, Entry, FRAME, Frames, Missed, Placement, Session, Slide,
};

use crate::session::{Lab, add, add_with, log, name, read, rect};

fn entry(id: u64, element: &str, fields: &[(&str, Value)], slide: usize) -> Entry {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("lab"), name(element)),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    Entry::new(
        ElementId(id),
        Behaviour::new(Arc::new(Lab), name(element)).unwrap(),
        instance,
        Placement::new(slide, rect(0., 0., 50., 20.)),
    )
}

fn ticks(session: &Session, id: u64) -> i64 {
    read(session.runtime().state(ElementId(id)).unwrap())
}

#[test]
fn editing_a_slide_keeps_a_running_timer() {
    let mut session = Session::new([Slide::new(1), Slide::new(2)]);
    add_with(
        &mut session,
        1,
        "ticker",
        &[("limit", Value::Int(100))],
        Placement::new(1, rect(0., 0., 50., 20.)),
    );
    add(
        &mut session,
        2,
        "probe",
        Placement::new(1, rect(0., 0., 50., 20.)),
    );
    session.go_to(1, 2);
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(1)));
    session.advance_to(SessionTime::from_millis(100));
    session.advance_to(SessionTime::from_millis(200));
    assert_eq!(ticks(&session, 1), 2);
    log(&mut session);

    // The teacher edits the slide: a field of the timer changes, the probe
    // goes, a new probe comes, and a slide is added before it.
    session.recompile(
        [Slide::new(1), Slide::new(1), Slide::new(2)],
        [
            entry(1, "ticker", &[("limit", Value::Int(200))], 1),
            entry(3, "probe", &[], 1),
        ],
    );
    assert_eq!(ticks(&session, 1), 2);
    assert_eq!(
        session
            .runtime()
            .fields(ElementId(1))
            .unwrap()
            .field("limit"),
        Some(&Value::Int(200))
    );
    assert!(!session.runtime().contains(ElementId(2)));
    // The presentation stays where it was, the focus too, and only the new
    // element hears of the step.
    assert_eq!(session.current(), Some((1, 1)));
    assert_eq!(session.focus(), Some(ElementId(1)));
    assert_eq!(log(&mut session), [(3, Event::StepEnter(1))]);
    // The timer keeps ticking on its schedule.
    session.advance_to(SessionTime::from_millis(300));
    assert_eq!(ticks(&session, 1), 3);
}

#[test]
fn a_changed_behaviour_or_a_moved_element_starts_afresh_or_leaves() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    add(
        &mut session,
        1,
        "ticker",
        Placement::new(0, rect(0., 0., 50., 20.)),
    );
    add(
        &mut session,
        2,
        "ticker",
        Placement::new(0, rect(0., 0., 50., 20.)),
    );
    session.start();
    session.advance_to(SessionTime::from_millis(100));
    assert_eq!(ticks(&session, 1), 1);
    session.tab(false);
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(2)));
    log(&mut session);

    // The first becomes a knob; the second moves to the next slide.
    session.recompile(
        [Slide::new(1), Slide::new(1)],
        [entry(1, "knob", &[], 0), entry(2, "ticker", &[], 1)],
    );
    assert_eq!(ticks(&session, 1), 0);
    assert_eq!(ticks(&session, 2), 1);
    assert_eq!(session.focus(), None);
    assert_eq!(
        log(&mut session),
        [
            (1, Event::StepEnter(1)),
            (2, Event::StepLeave(1)),
            (2, Event::SlideLeave),
        ]
    );
}

#[test]
fn a_removed_slide_moves_the_presentation_to_the_nearest() {
    let mut session = Session::new([Slide::new(1), Slide::new(3)]);
    session.go_to(1, 3);
    session.recompile([Slide::new(2)], []);
    assert_eq!(session.current(), Some((0, 2)));
    session.recompile([], []);
    assert_eq!(session.current(), None);
}

#[test]
fn a_recompile_replays() {
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        "ticker",
        Placement::new(0, rect(0., 0., 50., 20.)),
    );
    session.start();
    session.advance_to(SessionTime::from_millis(150));
    session.recompile([Slide::new(2)], [entry(1, "ticker", &[], 0)]);
    session.advance_to(SessionTime::from_millis(250));
    let replayed = session.log().replay();
    assert_eq!(replayed.deliveries(), session.deliveries());
    assert_eq!(ticks(&replayed, 1), ticks(&session, 1));
}

#[test]
fn a_slow_update_keeps_the_last_rendering_and_warns() {
    let mut frames = Frames::new(FRAME);
    let at = SessionTime::from_millis;
    // The first rendering is shown even when late: there is nothing else.
    assert!(frames.offer(at(0), Duration::from_millis(40), Some("first")));
    assert_eq!(frames.shown(), Some(&"first"));
    assert!(frames.offer(at(20), Duration::from_millis(5), Some("second")));
    assert!(!frames.offer(at(40), Duration::from_millis(30), Some("slow")));
    assert!(!frames.offer(at(60), Duration::from_millis(2), None));
    assert_eq!(frames.shown(), Some(&"second"));
    assert_eq!(
        frames.take_missed(),
        [
            Missed {
                at: at(0),
                took: Some(Duration::from_millis(40))
            },
            Missed {
                at: at(40),
                took: Some(Duration::from_millis(30))
            },
            Missed {
                at: at(60),
                took: None
            },
        ]
    );
    assert!(frames.missed().is_empty());
    // An update exactly on budget is in time.
    assert!(frames.offer(at(80), FRAME, Some("third")));
    assert_eq!(frames.shown(), Some(&"third"));
    assert_eq!(Frames::<()>::default().budget(), FRAME);
}
