//! State kept across recompiles (SPEC §10.5, "Persistence") and the
//! one-frame budget ("Budget").

use std::sync::Arc;
use std::time::Duration;

use folio_component::{
    Abs, Event, Instance, Location, PointerKind, QualifiedName, SessionTime, Size, Value,
};
use folio_runtime::{
    Behaviour, Binding, ElementId, Entry, FRAME, Frames, KEPT_MISSES, Missed, Placement, Session,
    Slide,
};

use crate::session::{Lab, add, add_with, log, log_all, name, pt, read, rect};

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
            entry(1, "ticker", &[("limit", Value::Int(200))], 2),
            entry(3, "probe", &[], 2),
        ],
        Some(2),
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
    assert_eq!(session.current(), Some((2, 2)));
    assert_eq!(session.focus(), Some(ElementId(1)));
    assert_eq!(log(&mut session), [(3, Event::StepEnter(2))]);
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
        Some(0),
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
    add(
        &mut session,
        1,
        "probe",
        Placement::new(1, rect(0., 0., 50., 20.)),
    );
    session.go_to(1, 3);
    log(&mut session);
    // The slide shown loses a step: its elements hear of the step it now
    // stands at.
    session.recompile(
        [Slide::new(1), Slide::new(2)],
        [entry(1, "probe", &[], 1)],
        Some(1),
    );
    assert_eq!(session.current(), Some((1, 2)));
    assert_eq!(
        log(&mut session),
        [(1, Event::StepLeave(3)), (1, Event::StepEnter(2))]
    );
    // The slide shown is removed: the presentation stands at the first
    // step of the slide now at its number, or the last.
    session.recompile([Slide::new(2)], [entry(1, "probe", &[], 0)], None);
    assert_eq!(session.current(), Some((0, 1)));
    assert_eq!(
        log(&mut session),
        [(1, Event::StepLeave(2)), (1, Event::StepEnter(1))]
    );
    session.recompile([], [], None);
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
    session.recompile([Slide::new(2)], [entry(1, "ticker", &[], 0)], Some(0));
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

#[test]
fn missed_updates_are_kept_within_bounds() {
    let mut frames = Frames::new(FRAME);
    for i in 0..(KEPT_MISSES as u64 + 10) {
        frames.offer(SessionTime::from_millis(i), FRAME * 2, Some(i));
    }
    assert_eq!(frames.missed_count(), KEPT_MISSES as u64 + 10);
    assert_eq!(frames.missed().len(), KEPT_MISSES);
    assert_eq!(frames.missed()[0].at, SessionTime::from_millis(10));
    assert_eq!(frames.shown(), Some(&0));
}

#[test]
fn binders_follow_a_replaced_source_and_a_new_binding() {
    let bind = || Binding::new(name("level"), ElementId(1), name("value"));
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 50., 20.)),
    );
    add(
        &mut session,
        2,
        "gauge",
        Placement::new(0, rect(0., 50., 50., 20.)).bind(bind()),
    );
    add(
        &mut session,
        3,
        "gauge",
        Placement::new(0, rect(0., 80., 50., 20.)),
    );
    session.start();
    session.pointer(PointerKind::Down, pt(7., 5.));
    log(&mut session);
    let level = |v| Event::Input {
        name: name("level"),
        value: Value::Int(v),
    };
    let gauge = |id, binds: bool| {
        let mut e = entry(id, "gauge", &[], 0);
        if binds {
            e.placement = e.placement.bind(bind());
        }
        e
    };

    // The third gauge binds the knob anew: it gets the knob's value.
    session.recompile(
        [Slide::new(1)],
        [entry(1, "knob", &[], 0), gauge(2, true), gauge(3, true)],
        Some(0),
    );
    assert_eq!(log(&mut session), [(3, level(7))]);

    // The knob becomes another knob element (an echo publishes `value`
    // too), starting at 0: both gauges hear of it.
    session.recompile(
        [Slide::new(1)],
        [entry(1, "echo", &[], 0), gauge(2, true), gauge(3, true)],
        Some(0),
    );
    assert_eq!(
        log(&mut session),
        [(1, Event::StepEnter(1)), (2, level(0)), (3, level(0))]
    );
}

#[test]
fn a_number_given_twice_counts_once() {
    let mut session = Session::new([Slide::new(1)]);
    session.recompile(
        [Slide::new(1)],
        [
            entry(1, "probe", &[], 0),
            entry(2, "probe", &[], 0),
            entry(1, "ticker", &[], 0),
        ],
        None,
    );
    session.start();
    assert_eq!(
        log(&mut session),
        [(1, Event::StepEnter(1)), (2, Event::StepEnter(1))]
    );
    assert_eq!(session.runtime().tick_rate(ElementId(1)), None);
}

#[test]
fn a_recompile_sends_new_sizes_and_moves_the_focus() {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    add(
        &mut session,
        1,
        "probe",
        Placement::new(0, rect(0., 0., 50., 20.)),
    );
    add(
        &mut session,
        2,
        "probe",
        Placement::new(0, rect(0., 30., 50., 20.)),
    );
    session.start();
    session.tab(false);
    log_all(&mut session);
    let resize = |w, h| Event::Resize(Size::new(Abs::pt(w), Abs::pt(h)));
    let moved = |id, slide, x, w| {
        let mut entry = entry(id, "probe", &[], slide);
        entry.placement = Placement::new(slide, rect(x, 0., w, 20.));
        entry
    };

    // Moving a box without resizing it says nothing; a new size is sent.
    session.recompile(
        [Slide::new(1), Slide::new(1)],
        [moved(1, 0, 5., 50.), moved(2, 0, 0., 60.)],
        Some(0),
    );
    assert_eq!(log_all(&mut session), [(2, resize(60., 20.))]);

    // The focused element moved off the slide shown loses the focus first.
    session.recompile(
        [Slide::new(1), Slide::new(1)],
        [moved(1, 1, 5., 50.), moved(2, 0, 0., 60.)],
        Some(0),
    );
    assert_eq!(
        log_all(&mut session),
        [
            (1, Event::Focus(false)),
            (1, Event::StepLeave(1)),
            (1, Event::SlideLeave),
        ]
    );
    assert_eq!(session.focus(), None);

    // A focused element whose behaviour changed starts afresh, with its
    // size and the focus.
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(2)));
    log_all(&mut session);
    let mut ticker = entry(2, "ticker", &[], 0);
    ticker.placement = Placement::new(0, rect(0., 0., 60., 20.));
    session.recompile(
        [Slide::new(1), Slide::new(1)],
        [moved(1, 1, 5., 50.), ticker],
        Some(0),
    );
    assert_eq!(
        log_all(&mut session),
        [
            (2, resize(60., 20.)),
            (2, Event::Focus(true)),
            (2, Event::StepEnter(1)),
        ]
    );
}
