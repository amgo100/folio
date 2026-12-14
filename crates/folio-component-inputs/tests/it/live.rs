//! The controls in a live session (SPEC §10.5, §13.5): pointer dragging
//! with capture, keys to the focused control, the states `focused`,
//! `dragging` and `disabled`, the published value, and sessions that
//! replay from their event logs.

use std::sync::Arc;

use folio_component::{
    Abs, Instance, Key, Location, Name, Point, PointerKind, QualifiedName, Rect, Role, Scalar,
    Size, Value, View,
};
use folio_component_inputs::Inputs;
use folio_runtime::{Behaviour, ElementId, Entry, Placement, Session, Slide};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

fn num(value: f64) -> Value {
    Value::Number(Scalar::new(value))
}

fn pt(x: f64, y: f64) -> Point {
    Point::new(Abs::pt(x), Abs::pt(y))
}

/// The box every control stands in: 100pt wide from x = 10pt.
fn rect() -> Rect {
    Rect::new(pt(10., 10.), Size::new(Abs::pt(100.), Abs::pt(20.)))
}

fn control(element: &str, fields: &[(&str, Value)]) -> Instance {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("inputs"), name(element)),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    instance
}

/// A session of two slides with one control on the first, started.
fn session(element: &str, fields: &[(&str, Value)]) -> Session {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    let behaviour = Behaviour::new(Arc::new(Inputs::new()), name(element)).unwrap();
    session.add(
        ElementId(1),
        behaviour,
        control(element, fields),
        Placement::new(0, rect()),
    );
    session.start();
    session
}

fn view(session: &Session) -> View {
    session.runtime().view(ElementId(1)).unwrap()
}

fn value(session: &Session) -> Value {
    view(session).get("value").cloned().unwrap()
}

/// Pointer input at `x` points along the control's box.
fn pointer(session: &mut Session, kind: PointerKind, x: f64) {
    session.pointer(kind, pt(10. + x, 15.));
}

fn angle() -> Vec<(&'static str, Value)> {
    vec![
        ("name", Value::Str("angle".into())),
        ("min", num(10.)),
        ("max", num(80.)),
        ("step", num(1.)),
        ("value", num(45.)),
        ("unit", Value::Str("deg".into())),
    ]
}

#[test]
fn a_slider_is_dragged_along_its_box_with_capture() {
    let mut s = session("slider", &angle());
    assert_eq!(value(&s), num(45.));
    assert!(view(&s).states.is_empty());

    pointer(&mut s, PointerKind::Down, 50.);
    assert_eq!(value(&s), num(45.));
    assert!(view(&s).is("dragging"));
    // The slider keeps the pointer past its box's ends, at its range's.
    pointer(&mut s, PointerKind::Move, 150.);
    assert_eq!(value(&s), num(80.));
    pointer(&mut s, PointerKind::Move, -40.);
    assert_eq!(value(&s), num(10.));
    // A position between steps goes to the nearest: 10 + 0.255 × 70.
    pointer(&mut s, PointerKind::Up, 25.5);
    assert_eq!(value(&s), num(28.));
    assert!(!view(&s).is("dragging"));
    // Moving without a button changes nothing.
    pointer(&mut s, PointerKind::Move, 90.);
    assert_eq!(value(&s), num(28.));
}

#[test]
fn a_slider_steps_by_keys_while_focused() {
    let mut s = session("slider", &angle());
    // Keys reach only the focused control.
    s.key(Key::Right);
    assert_eq!(value(&s), num(45.));
    s.tab(false);
    assert!(view(&s).is("focused"));
    s.key(Key::Right);
    assert_eq!(value(&s), num(46.));
    s.key(Key::PageUp);
    assert_eq!(value(&s), num(56.));
    s.key(Key::Down);
    assert_eq!(value(&s), num(55.));
    s.key(Key::End);
    assert_eq!(value(&s), num(80.));
    s.key(Key::Up);
    assert_eq!(value(&s), num(80.));
    s.key(Key::Home);
    assert_eq!(value(&s), num(10.));
    s.key(Key::PageDown);
    assert_eq!(value(&s), num(10.));
    // Leaving the slide takes the focus away, and the value stays.
    s.forward();
    assert!(view(&s).states.is_empty());
    assert_eq!(value(&s), num(10.));
}

#[test]
fn a_continuous_slider_moves_by_a_hundredth_of_its_range() {
    let fields = [
        ("name", Value::Str("speed".into())),
        ("min", num(5.)),
        ("max", num(25.)),
        ("value", num(12.5)),
    ];
    let mut s = session("slider", &fields);
    s.tab(false);
    s.key(Key::Right);
    assert_eq!(value(&s), num(12.7));
    s.key(Key::PageDown);
    assert_eq!(value(&s), num(10.7));
    // Dragging lands on a grid of a ten-thousandth of the range or finer.
    pointer(&mut s, PointerKind::Down, 33.333);
    assert_eq!(value(&s), num(11.67));
    pointer(&mut s, PointerKind::Up, 33.333);
}

#[test]
fn a_stepper_steps_by_the_half_clicked_and_by_keys() {
    let fields = [
        ("name", Value::Str("n".into())),
        ("min", num(1.)),
        ("max", num(9.)),
        ("step", Value::Int(1)),
    ];
    let mut s = session("stepper", &fields);
    assert_eq!(value(&s), num(1.));
    // A press shows as `dragging` until the button is released.
    pointer(&mut s, PointerKind::Down, 80.);
    assert!(view(&s).is("dragging"));
    pointer(&mut s, PointerKind::Up, 80.);
    assert!(!view(&s).is("dragging"));
    pointer(&mut s, PointerKind::Click, 80.);
    assert_eq!(value(&s), num(2.));
    assert!(view(&s).is("focused"));
    pointer(&mut s, PointerKind::Click, 20.);
    assert_eq!(value(&s), num(1.));
    pointer(&mut s, PointerKind::Click, 20.);
    assert_eq!(value(&s), num(1.));
    s.key(Key::Up);
    assert_eq!(value(&s), num(2.));
    s.key(Key::End);
    assert_eq!(value(&s), num(9.));
    s.key(Key::Left);
    assert_eq!(value(&s), num(8.));
}

#[test]
fn a_disabled_control_ignores_input() {
    let mut fields = angle();
    fields.push(("disabled", Value::Bool(true)));
    let mut s = session("slider", &fields);
    assert!(view(&s).is("disabled"));
    pointer(&mut s, PointerKind::Down, 90.);
    pointer(&mut s, PointerKind::Up, 90.);
    s.tab(false);
    s.key(Key::End);
    assert_eq!(value(&s), num(45.));
    assert!(!view(&s).is("dragging"));
    assert!(!view(&s).is("focused"));
}

#[test]
fn a_session_of_controls_replays_from_its_log() {
    let mut s = session("slider", &angle());
    pointer(&mut s, PointerKind::Down, 30.);
    pointer(&mut s, PointerKind::Move, 70.);
    pointer(&mut s, PointerKind::Up, 60.);
    s.tab(false);
    s.key(Key::PageUp);
    s.forward();
    s.back();
    s.key(Key::Left);
    let replayed = s.log().replay();
    assert_eq!(replayed.deliveries(), s.deliveries());
    assert_eq!(view(&replayed), view(&s));
    assert_eq!(
        replayed.runtime().state(ElementId(1)),
        s.runtime().state(ElementId(1))
    );
}

#[test]
fn a_toggle_flips_on_a_click_enter_or_space() {
    let fields = [
        ("name", Value::Str("air".into())),
        ("value", Value::Bool(true)),
    ];
    let mut s = session("toggle", &fields);
    assert_eq!(value(&s), Value::Bool(true));
    pointer(&mut s, PointerKind::Down, 50.);
    pointer(&mut s, PointerKind::Up, 50.);
    assert_eq!(value(&s), Value::Bool(true));
    pointer(&mut s, PointerKind::Click, 50.);
    assert_eq!(value(&s), Value::Bool(false));
    assert!(view(&s).is("focused"));
    assert!(!view(&s).is("dragging"));
    s.key(Key::Enter);
    assert_eq!(value(&s), Value::Bool(true));
    s.key(Key::Char(' '));
    assert_eq!(value(&s), Value::Bool(false));
    s.key(Key::Right);
    assert_eq!(value(&s), Value::Bool(false));
}

#[test]
fn a_choice_moves_through_its_options() {
    let options = Value::Array(
        ["Earth", "Mars", "Moon"]
            .map(|o| Value::Str(o.into()))
            .into_iter()
            .collect(),
    );
    let fields = [
        ("name", Value::Str("planet".into())),
        ("options", options),
        ("value", Value::Str("Mars".into())),
    ];
    let mut s = session("choice", &fields);
    let is = |s: &Session, option: &str| assert_eq!(value(s), Value::Str(option.into()));
    is(&s, "Mars");
    pointer(&mut s, PointerKind::Click, 50.);
    is(&s, "Moon");
    // Round from the last to the first.
    pointer(&mut s, PointerKind::Click, 50.);
    is(&s, "Earth");
    s.key(Key::Left);
    is(&s, "Moon");
    s.key(Key::Home);
    is(&s, "Earth");
    s.key(Key::Down);
    is(&s, "Mars");
    s.key(Key::End);
    is(&s, "Moon");
    s.key(Key::Char(' '));
    is(&s, "Earth");
}

#[test]
fn a_button_counts_its_presses() {
    let fields = [("name", Value::Str("again".into()))];
    let mut s = session("button", &fields);
    let presses = |s: &Session| view(s).get("presses").cloned().unwrap();
    assert_eq!(presses(&s), Value::Int(0));
    assert_eq!(view(&s).get("value"), None);
    pointer(&mut s, PointerKind::Down, 50.);
    pointer(&mut s, PointerKind::Up, 50.);
    pointer(&mut s, PointerKind::Click, 50.);
    assert_eq!(presses(&s), Value::Int(1));
    s.key(Key::Enter);
    s.key(Key::Char(' '));
    s.key(Key::Char('x'));
    assert_eq!(presses(&s), Value::Int(3));
}

/// Recompiles the session with the one control's new fields.
fn edit(s: &mut Session, element: &str, fields: &[(&str, Value)]) {
    let behaviour = Behaviour::new(Arc::new(Inputs::new()), name(element)).unwrap();
    s.recompile(
        [Slide::new(1), Slide::new(1)],
        [Entry::new(
            ElementId(1),
            behaviour,
            control(element, fields),
            Placement::new(0, rect()),
        )],
        Some(0),
    );
}

#[test]
fn an_edit_during_the_lesson_keeps_values_within_the_new_fields() {
    let mut s = session("slider", &angle());
    // A slider nobody has moved follows its new value.
    let mut fields = angle();
    fields[4] = ("value", num(60.));
    edit(&mut s, "slider", &fields);
    assert_eq!(value(&s), num(60.));
    s.tab(false);
    s.key(Key::End);
    assert_eq!(value(&s), num(80.));
    // The teacher lowers the greatest value while the slider is at 80.
    fields[2] = ("max", num(40.));
    edit(&mut s, "slider", &fields);
    assert_eq!(value(&s), num(40.));
    assert!(view(&s).is("focused"));
    // The clamped value is the slider's now: raising the greatest value
    // again leaves it at 40, where the teacher last saw it.
    fields[2] = ("max", num(80.));
    edit(&mut s, "slider", &fields);
    assert_eq!(value(&s), num(40.));
}

#[test]
fn a_choice_whose_option_went_and_came_back_stays_on_the_fields_one() {
    let options =
        |list: &[&str]| Value::Array(list.iter().map(|o| Value::Str((*o).into())).collect());
    let fields = |list: &[&str]| {
        vec![
            ("name", Value::Str("planet".into())),
            ("options", options(list)),
        ]
    };
    let mut s = session("choice", &fields(&["Earth", "Mars", "Moon"]));
    s.tab(false);
    s.key(Key::End);
    edit(&mut s, "choice", &fields(&["Earth", "Mars"]));
    assert_eq!(value(&s), Value::Str("Earth".into()));
    // The option comes back, but the choice was settled on the first.
    edit(&mut s, "choice", &fields(&["Earth", "Mars", "Moon"]));
    assert_eq!(value(&s), Value::Str("Earth".into()));
}

#[test]
fn a_hidden_slider_shows_its_default_to_binders_and_keeps_its_value() {
    let mut s = Session::new([Slide::new(2)]);
    let behaviour = Behaviour::new(Arc::new(Inputs::new()), name("slider")).unwrap();
    s.add(
        ElementId(1),
        behaviour,
        control("slider", &angle()),
        Placement::new(0, rect()).hidden_on([2]),
    );
    s.start();
    s.tab(false);
    s.key(Key::End);
    assert_eq!(s.seen_value(ElementId(1), "value"), Some(num(80.)));
    // On step 2 the slider is hidden: regions see 45, its default.
    s.forward();
    assert_eq!(s.seen_value(ElementId(1), "value"), Some(num(45.)));
    assert_eq!(value(&s), num(80.));
    assert_eq!(s.focus(), None);
    s.back();
    assert_eq!(s.seen_value(ElementId(1), "value"), Some(num(80.)));

    // A step that hides it mid-drag ends the drag: shown again, it is not
    // dragging, and a move over it changes nothing.
    pointer(&mut s, PointerKind::Down, 50.);
    assert!(view(&s).is("dragging"));
    s.forward();
    s.back();
    assert!(!view(&s).is("dragging"));
    let before = value(&s);
    pointer(&mut s, PointerKind::Move, 90.);
    assert_eq!(value(&s), before);
}

#[test]
fn the_mirror_exposes_every_control_with_its_role_and_value() {
    let text = |t: &str| Value::Str(t.into());
    type Expected<'a> = (&'a str, Vec<(&'a str, Value)>, Role, Value);
    let controls: [Expected<'_>; 5] = [
        ("slider", angle(), Role::Slider, num(45.)),
        (
            "stepper",
            vec![("name", text("n")), ("min", num(1.)), ("max", num(9.))],
            Role::SpinButton,
            num(1.),
        ),
        (
            "toggle",
            vec![("name", text("air"))],
            Role::Switch,
            Value::Bool(false),
        ),
        (
            "choice",
            vec![
                ("name", text("planet")),
                (
                    "options",
                    Value::Array([text("Earth"), text("Mars")].into_iter().collect()),
                ),
            ],
            Role::RadioGroup,
            text("Earth"),
        ),
        (
            "button",
            vec![("name", text("go"))],
            Role::Button,
            Value::Int(0),
        ),
    ];
    let mut s = Session::new([Slide::new(1)]);
    for (i, (element, fields, ..)) in controls.iter().enumerate() {
        let behaviour = Behaviour::new(Arc::new(Inputs::new()), name(element)).unwrap();
        s.add(
            ElementId(i as u64),
            behaviour,
            control(element, fields),
            Placement::new(0, rect()).labelled(*element),
        );
    }
    s.start();
    s.tab(false);
    let mirror = s.mirror();
    assert_eq!(mirror.len(), 5);
    for (item, (element, _, role, value)) in mirror.iter().zip(&controls) {
        assert_eq!(item.role, *role, "{element}");
        assert_eq!(item.value.as_ref(), Some(value), "{element}");
        assert_eq!(item.label.as_deref(), Some(*element));
    }
    assert_eq!(mirror[0].unit.as_deref(), Some("deg"));
    assert_eq!(mirror[0].range, Some((10., 80.)));
    assert!(mirror[0].focused && mirror[0].is("focused"));
    assert_eq!(mirror[3].options.len(), 2);
    assert_eq!(mirror[4].name, Some(name("presses")));
}

#[test]
fn an_edit_of_a_choices_options_keeps_the_chosen_one() {
    let options =
        |list: &[&str]| Value::Array(list.iter().map(|o| Value::Str((*o).into())).collect());
    let fields = |list: &[&str]| {
        vec![
            ("name", Value::Str("planet".into())),
            ("options", options(list)),
        ]
    };
    let mut s = session("choice", &fields(&["Earth", "Mars", "Moon"]));
    s.tab(false);
    s.key(Key::End);
    assert_eq!(value(&s), Value::Str("Moon".into()));
    // An option inserted before it leaves it chosen.
    edit(
        &mut s,
        "choice",
        &fields(&["Earth", "Mars", "Venus", "Moon"]),
    );
    assert_eq!(value(&s), Value::Str("Moon".into()));
    s.key(Key::Left);
    assert_eq!(value(&s), Value::Str("Venus".into()));
    // An option taken away gives way to the first.
    edit(&mut s, "choice", &fields(&["Earth", "Mars"]));
    assert_eq!(value(&s), Value::Str("Earth".into()));
}

#[test]
fn a_choice_with_repeated_options_reaches_each() {
    let options = ["A", "A", "B"].map(|o| Value::Str(o.into()));
    let fields = [
        ("name", Value::Str("c".into())),
        ("options", Value::Array(options.into_iter().collect())),
    ];
    let mut s = session("choice", &fields);
    let mut seen = Vec::new();
    for _ in 0..3 {
        pointer(&mut s, PointerKind::Click, 50.);
        seen.push(value(&s));
    }
    assert_eq!(seen, ["A", "B", "A"].map(|o| Value::Str(o.into())));
}

#[test]
fn a_stepper_with_a_bad_step_steps_by_one() {
    let fields = [
        ("name", Value::Str("n".into())),
        ("min", num(1.)),
        ("max", num(9.)),
        ("step", num(0.)),
    ];
    let mut s = session("stepper", &fields);
    pointer(&mut s, PointerKind::Click, 80.);
    assert_eq!(value(&s), num(2.));
}
