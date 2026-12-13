//! Elements hidden on a step (SPEC §10.6, "Hidden inputs"), states
//! settled across a recompile (§10.5, "Persistence") and the accessible
//! mirror (§10.6, "Static targets and accessibility").

use std::sync::Arc;

use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, Event, Instance, Key, Location,
    PointerKind, PublishedValue, QualifiedName, Role, RuntimeBehaviour, RuntimeSignature,
    StateBlob, StaticFallback, Target, Value, ValueKind, View,
};
use folio_runtime::{Behaviour, Binding, ElementId, Entry, Placement, Session, Slide};

use crate::session::{Lab, add, log, log_all, name, pt, read, rect};

/// A knob at (0, 0) to (50, 20), hidden on the steps given, and a gauge
/// beside it that binds its value as `level`, on the first slide of two
/// of two steps each.
fn knob_and_gauge(hidden: &[u32]) -> Session {
    let mut session = Session::new([Slide::new(2), Slide::new(1)]);
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 50., 20.))
            .hidden_on(hidden.iter().copied())
            .labelled("Angle"),
    );
    add(
        &mut session,
        2,
        "gauge",
        Placement::new(0, rect(100., 0., 50., 20.)).bind(Binding::new(
            name("level"),
            ElementId(1),
            name("value"),
        )),
    );
    session
}

fn level(value: i64) -> (u64, Event) {
    (
        2,
        Event::Input {
            name: name("level"),
            value: Value::Int(value),
        },
    )
}

#[test]
fn a_hidden_element_takes_no_pointer_input_and_no_focus() {
    let mut session = knob_and_gauge(&[1]);
    session.start();
    log(&mut session);
    assert!(session.is_hidden(ElementId(1)));
    session.pointer(PointerKind::Down, pt(30., 10.));
    session.pointer(PointerKind::Click, pt(30., 10.));
    assert_eq!(session.capture(), None);
    assert_eq!(session.focus(), None);
    // Tab passes it, to the gauge and round to the gauge again.
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(2)));
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(2)));
    assert!(log(&mut session).iter().all(|(id, _)| *id != 1));

    // Shown on the next step, it is pressed and focused.
    session.forward();
    assert!(!session.is_hidden(ElementId(1)));
    session.pointer(PointerKind::Click, pt(30., 10.));
    assert_eq!(session.focus(), Some(ElementId(1)));
    session.pointer(PointerKind::Down, pt(30., 10.));
    assert_eq!(session.capture(), Some(ElementId(1)));
    log_all(&mut session);

    // A step that hides it again takes the focus and the pointer away,
    // before the step's own events.
    session.back();
    assert_eq!(session.focus(), None);
    assert_eq!(session.capture(), None);
    let events = log_all(&mut session);
    assert_eq!(events[0], (1, Event::Focus(false)));
    assert_eq!(events[1], (1, Event::StepLeave(2)));
}

#[test]
fn binders_see_a_hidden_elements_default_while_it_keeps_its_own() {
    let mut session = knob_and_gauge(&[1]);
    session.go_to(0, 2);
    session.pointer(PointerKind::Down, pt(30., 10.));
    session.pointer(PointerKind::Up, pt(30., 10.));
    assert_eq!(
        session.seen_value(ElementId(1), "value"),
        Some(Value::Int(30))
    );
    assert!(log(&mut session).contains(&level(30)));

    // Hidden on step 1: the gauge sees the default, after the move's
    // events, and the knob keeps 30.
    session.back();
    let events = log(&mut session);
    assert_eq!(events.last(), Some(&level(0)));
    assert_eq!(
        events.iter().position(|e| *e == level(0)),
        Some(events.len() - 1)
    );
    assert_eq!(read(session.runtime().state(ElementId(1)).unwrap()), 30);
    assert_eq!(
        session.seen_value(ElementId(1), "value"),
        Some(Value::Int(0))
    );

    // Shown again, its own value applies again.
    session.forward();
    assert_eq!(log(&mut session).last(), Some(&level(30)));

    // Off its slide it is not hidden: the gauge hears nothing more.
    session.forward();
    assert!(!session.is_hidden(ElementId(1)));
    assert!(!log(&mut session).contains(&level(0)));
    assert_eq!(
        session.seen_value(ElementId(1), "value"),
        Some(Value::Int(30))
    );
    // An element the session does not have has no value it sees.
    assert_eq!(session.seen_value(ElementId(9), "value"), None);
}

#[test]
fn a_binder_added_while_its_source_is_hidden_sees_the_default() {
    let mut session = knob_and_gauge(&[2]);
    session.start();
    session.key(Key::Up);
    session.tab(false);
    session.key(Key::Up);
    session.key(Key::Up);
    assert_eq!(
        session.seen_value(ElementId(1), "value"),
        Some(Value::Int(2))
    );
    session.forward();
    log(&mut session);
    // A second gauge comes onto the slide while the knob is hidden: it
    // hears nothing, as it holds the default already.
    add(
        &mut session,
        3,
        "gauge",
        Placement::new(0, rect(200., 0., 50., 20.)).bind(Binding::new(
            name("level"),
            ElementId(1),
            name("value"),
        )),
    );
    assert!(
        log(&mut session)
            .iter()
            .all(|(_, e)| !matches!(e, Event::Input { .. }))
    );
}

#[test]
fn a_session_with_hidden_elements_replays_from_its_log() {
    let mut session = knob_and_gauge(&[1]);
    session.start();
    session.forward();
    session.pointer(PointerKind::Down, pt(20., 10.));
    session.back();
    session.forward();
    let replayed = session.log().replay();
    assert_eq!(replayed.deliveries(), session.deliveries());
    assert_eq!(
        replayed.seen_value(ElementId(1), "value"),
        session.seen_value(ElementId(1), "value")
    );
}

#[test]
fn a_recompile_that_hides_the_focused_element_takes_the_focus() {
    let mut session = knob_and_gauge(&[]);
    session.start();
    session.tab(false);
    assert_eq!(session.focus(), Some(ElementId(1)));
    session.key(Key::Up);
    log_all(&mut session);
    let knob = entry(
        "knob",
        Placement::new(0, rect(0., 0., 50., 20.)).hidden_on([1]),
    );
    let gauge = Entry::new(
        ElementId(2),
        behaviour("gauge"),
        instance("gauge"),
        Placement::new(0, rect(100., 0., 50., 20.)).bind(Binding::new(
            name("level"),
            ElementId(1),
            name("value"),
        )),
    );
    session.recompile([Slide::new(2), Slide::new(1)], [knob, gauge], Some(0));
    assert_eq!(session.focus(), None);
    assert_eq!(log_all(&mut session), [(1, Event::Focus(false)), level(0)]);
    // The knob kept its value.
    assert_eq!(read(session.runtime().state(ElementId(1)).unwrap()), 1);
}

fn instance(element: &str) -> Instance {
    Instance::new(
        QualifiedName::qualified(name("lab"), name(element)),
        Location::DETACHED,
    )
}

fn behaviour(element: &str) -> Behaviour {
    Behaviour::new(Arc::new(Lab), name(element)).unwrap()
}

fn entry(element: &str, placement: Placement) -> Entry {
    Entry::new(
        ElementId(1),
        behaviour(element),
        instance(element),
        placement,
    )
}

/// A count kept within its `max` field: what a recompile keeps is settled
/// within the new `max`, and a key raises it.
#[derive(Debug)]
struct Capped;

fn max(fields: &Instance) -> i64 {
    match fields.field("max") {
        Some(Value::Int(max)) => *max,
        _ => i64::MAX,
    }
}

impl RuntimeBehaviour for Capped {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new()
            .value(PublishedValue::new(
                name("count"),
                ValueKind::Number,
                Value::Int(0),
            ))
            .role(Role::SpinButton)
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }

    fn on_event(&self, fields: &Instance, state: &mut StateBlob, event: &Event) {
        if let Event::Key(Key::Up) = event {
            let count = (read(state) + 1).min(max(fields));
            state.set(&count.to_le_bytes());
        }
    }

    fn settle(&self, fields: &Instance, state: &mut StateBlob) {
        let count = read(state).min(max(fields));
        state.set(&count.to_le_bytes());
    }

    fn view(&self, _: &Instance, state: &StateBlob) -> View {
        View::new().value(name("count"), Value::Int(read(state)))
    }
}

struct Caps;

impl Component for Caps {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("caps").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        Declarations::new()
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        (element == "capped").then_some(&Capped as &dyn RuntimeBehaviour)
    }
}

fn capped(max: i64) -> Entry {
    let mut fields = Instance::new(
        QualifiedName::qualified(name("caps"), name("capped")),
        Location::DETACHED,
    );
    fields.fields = [(name("max"), Value::Int(max))].into_iter().collect();
    Entry::new(
        ElementId(1),
        Behaviour::new(Arc::new(Caps), name("capped")).unwrap(),
        fields,
        Placement::new(0, rect(0., 0., 50., 20.)),
    )
}

#[test]
fn a_recompile_settles_what_it_keeps_within_the_new_fields() {
    let mut session = Session::new([Slide::new(1)]);
    session.recompile([Slide::new(1)], [capped(10)], None);
    session.start();
    session.tab(false);
    for _ in 0..8 {
        session.key(Key::Up);
    }
    assert_eq!(read(session.runtime().state(ElementId(1)).unwrap()), 8);
    // An edit lowers the cap: the count is settled at 5 at once …
    session.recompile([Slide::new(1)], [capped(5)], Some(0));
    assert_eq!(read(session.runtime().state(ElementId(1)).unwrap()), 5);
    // … and stays there when a later edit raises it again.
    session.recompile([Slide::new(1)], [capped(10)], Some(0));
    assert_eq!(read(session.runtime().state(ElementId(1)).unwrap()), 5);
    // The replay settles alike.
    let replayed = session.log().replay();
    assert_eq!(
        replayed.runtime().state(ElementId(1)),
        session.runtime().state(ElementId(1))
    );
}

#[test]
fn the_mirror_shows_each_shown_element_with_its_role_and_value() {
    let mut session = knob_and_gauge(&[1]);
    assert!(session.mirror().is_empty());
    session.start();
    // The knob is hidden on step 1: only the gauge is in the mirror.
    let mirror = session.mirror();
    assert_eq!(mirror.len(), 1);
    assert_eq!(mirror[0].element, ElementId(2));
    assert_eq!(mirror[0].role, Role::Slider);
    assert_eq!(mirror[0].label, None);
    assert_eq!(mirror[0].name, Some(name("shown")));

    session.forward();
    session.tab(false);
    session.key(Key::Up);
    let mirror = session.mirror();
    assert_eq!(
        mirror.iter().map(|m| m.element).collect::<Vec<_>>(),
        [ElementId(1), ElementId(2)]
    );
    let knob = &mirror[0];
    assert_eq!(knob.role, Role::Slider);
    assert_eq!(knob.role.aria(), "slider");
    assert_eq!(knob.label.as_deref(), Some("Angle"));
    assert_eq!(knob.value, Some(Value::Int(1)));
    assert!(knob.focused);
    assert!(!mirror[1].focused);

    // A declared role wins over the value's kind.
    let mut session = Session::new([Slide::new(1)]);
    session.recompile([Slide::new(1)], [capped(3)], None);
    session.start();
    assert_eq!(session.mirror()[0].role, Role::SpinButton);
    assert_eq!(session.mirror()[0].role.aria(), "spinbutton");
}

#[test]
fn any_move_to_another_step_releases_the_pointer() {
    // Nothing hides the knob: a step move still ends its capture, and the
    // next move goes to what is under the pointer.
    let mut session = knob_and_gauge(&[]);
    session.start();
    session.pointer(PointerKind::Down, pt(30., 10.));
    assert_eq!(session.capture(), Some(ElementId(1)));
    session.forward();
    assert_eq!(session.capture(), None);
    log_all(&mut session);
    session.pointer(PointerKind::Move, pt(120., 10.));
    assert_eq!(
        log_all(&mut session),
        [(
            2,
            Event::Pointer {
                kind: PointerKind::Move,
                pos: pt(20., 10.),
            }
        )]
    );

    // A recompile that clamps the step releases it too.
    session.pointer(PointerKind::Down, pt(30., 10.));
    assert_eq!(session.capture(), Some(ElementId(1)));
    let knob = entry("knob", Placement::new(0, rect(0., 0., 50., 20.)));
    session.recompile([Slide::new(1), Slide::new(1)], [knob], Some(0));
    assert_eq!(session.current(), Some((0, 1)));
    assert_eq!(session.capture(), None);

    // One that only renumbers the slide shown keeps it.
    session.pointer(PointerKind::Down, pt(30., 10.));
    let knob = entry("knob", Placement::new(1, rect(0., 0., 50., 20.)));
    session.recompile([Slide::new(1), Slide::new(1)], [knob], Some(1));
    assert_eq!(session.current(), Some((1, 1)));
    assert_eq!(session.capture(), Some(ElementId(1)));

    // One that starts the captured element afresh releases it.
    let probe = entry("probe", Placement::new(1, rect(0., 0., 50., 20.)));
    session.recompile([Slide::new(1), Slide::new(1)], [probe], Some(1));
    assert_eq!(session.capture(), None);
    log_all(&mut session);
    session.pointer(PointerKind::Move, pt(120., 10.));
    assert!(log_all(&mut session).is_empty());
}

#[test]
fn adding_an_element_in_place_of_the_captured_one_releases_the_pointer() {
    let mut session = knob_and_gauge(&[]);
    session.start();
    session.pointer(PointerKind::Down, pt(30., 10.));
    assert_eq!(session.capture(), Some(ElementId(1)));
    // The knob is added again where it stands, shown on the slide shown.
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 50., 20.)),
    );
    assert_eq!(session.capture(), None);
    log_all(&mut session);
    session.pointer(PointerKind::Move, pt(70., 10.));
    assert!(log_all(&mut session).is_empty());
}
