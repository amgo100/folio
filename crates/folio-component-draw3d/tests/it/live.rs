//! Turning a drawing in a live session (SPEC §10.5, §13.11): by dragging
//! it and by keys, and what a slide shows of it then.

use std::sync::Arc;

use folio::live::Dynamics;
use folio_component::{
    Abs, Instance, Key, Location, Name, Point, PointerKind, QualifiedName, Rect, Scalar, Size,
    Value,
};
use folio_component_draw3d::{DRAW3D, Draw3d};
use folio_runtime::{Behaviour, ElementId, Placement, Session, Slide};

use super::drawings::{Drawn, world};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

pub(crate) fn drawing(fields: &[(&str, Value)]) -> Instance {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("draw3d"), name(DRAW3D)),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    instance
}

/// A session of two slides with a drawing on the first, started.
fn session(fields: &[(&str, Value)]) -> Session {
    let mut session = Session::new([Slide::new(1), Slide::new(1)]);
    let behaviour = Behaviour::new(Arc::new(Draw3d::new()), name(DRAW3D)).unwrap();
    let rect = Rect::new(Point::default(), Size::new(Abs::pt(200.), Abs::pt(100.)));
    let mut fields = fields.to_vec();
    fields.push(("rotate", Value::Bool(true)));
    session.add(
        ElementId(1),
        behaviour,
        drawing(&fields),
        Placement::new(0, rect),
    );
    session.start();
    session
}

fn number(value: f64) -> Value {
    Value::Number(Scalar::new(value))
}

/// Its azimuth and elevation, and the states it is in.
fn seen(session: &Session) -> (i64, i64, Vec<String>) {
    let view = session.runtime().view(ElementId(1)).unwrap();
    let degrees = |field: &str| match view.get(field) {
        Some(Value::Number(n)) => n.get().round() as i64,
        other => panic!("{field} is {other:?}"),
    };
    let states = view.states.iter().map(ToString::to_string).collect();
    (degrees("azimuth"), degrees("elevation"), states)
}

fn pointer(session: &mut Session, kind: PointerKind, x: f64, y: f64) {
    session.pointer(kind, Point::new(Abs::pt(x), Abs::pt(y)));
}

#[test]
fn a_drag_turns_it_with_capture() {
    let mut s = session(&[]);
    assert_eq!(seen(&s), (30, 20, vec![]));
    pointer(&mut s, PointerKind::Move, 90., 90.);
    assert_eq!(seen(&s), (30, 20, vec![]), "no button is held");
    pointer(&mut s, PointerKind::Down, 100., 50.);
    assert!(seen(&s).2.contains(&"dragging".to_owned()));
    pointer(&mut s, PointerKind::Move, 110., 60.);
    assert_eq!((seen(&s).0, seen(&s).1), (24, 26));
    // Past the edge of its box, round the upright axis and up to the top.
    pointer(&mut s, PointerKind::Move, 210., 400.);
    assert_eq!((seen(&s).0, seen(&s).1), (324, 90));
    pointer(&mut s, PointerKind::Up, 210., 400.);
    pointer(&mut s, PointerKind::Move, 0., 0.);
    assert_eq!(seen(&s), (324, 90, vec![]));
}

#[test]
fn the_arrows_turn_it_once_tab_reached_it_and_home_turns_it_back() {
    let mut s = session(&[
        ("azimuth", number(2.0)),
        ("elevation", Value::Angle(Scalar::new(0.5_f64.to_radians()))),
    ]);
    // A drag leaves the arrows to the deck.
    pointer(&mut s, PointerKind::Down, 100., 50.);
    pointer(&mut s, PointerKind::Up, 100., 50.);
    assert_eq!(s.focus(), None);
    s.tab(false);
    assert!(seen(&s).2.contains(&"focused".to_owned()));
    s.key(Key::Right);
    s.key(Key::Down);
    assert_eq!((seen(&s).0, seen(&s).1), (357, 6));
    s.key(Key::Home);
    assert_eq!((seen(&s).0, seen(&s).1), (2, 1));
}

/// Solids whose labels stand inside the room of the drawing: one that reaches
/// out of it gets room as the drawing first stands.
const SOLIDS: &str = "
    #axes(x: 3, y: 3, z: 3, labels: none)
    #cuboid((0, 0, 0), (1, 2, 1))
    #sphere((2, 1, 1), 0.6)
    #cylinder((2.2, 2.2, 0), (2.2, 2.2, 1), 0.4)
    #cone((0, 3, 0), (0, 3, 1), 0.4, class: \"open\")
    #vector((0, 0, 0), (2, 2, 2), label: [F])
    #surface((x, y) => x * y / 9, x: (-1, 3), y: (-1, 3), squares: 3)
    #spot((1, 2, 1), label: [P])";

fn slides(arguments: &str) -> folio::World {
    world(
        "doc { presentation: deck; } .open { fill: none; }",
        &format!("#slide[#draw3d({arguments}, alt: \"Solids\")[{SOLIDS}]]\n"),
    )
}

fn live(world: &folio::World) -> Dynamics {
    Dynamics::new(world, None, |i| {
        Ok(folio::live::slide(world, None, i)?.map(Into::into))
    })
    .unwrap()
}

/// What the slide shows in a session.
fn shown(world: &folio::World, dynamics: &Dynamics, session: &Session) -> Drawn {
    shown_at(world, dynamics, session, 1)
}

/// What the slide shows in a session at a step.
fn shown_at(world: &folio::World, dynamics: &Dynamics, session: &Session, step: u32) -> Drawn {
    let slide = folio::live::slide(world, None, 0).unwrap().unwrap();
    let page = &slide.at(step).pages[0];
    let painted = dynamics
        .paint(world, page, 0, step, |id| session.runtime().view(id))
        .unwrap();
    Drawn::of(painted.as_ref().map_or(&page.fragment, |p| &p.fragment))
}

#[test]
fn a_turned_drawing_is_what_a_build_draws_from_there() {
    let world = slides("rotate: true, azimuth: 40, elevation: 10");
    let dynamics = live(&world);
    let mut session = dynamics.session();
    session.start();
    let start = shown(&world, &dynamics, &session);
    session.tab(false);
    for turns in [(Key::Left, 7), (Key::Up, 5), (Key::Right, 30)] {
        for _ in 0..turns.1 {
            session.key(turns.0);
        }
        let view = session.runtime().view(dynamics.elements()[0].id).unwrap();
        let at = |field: &str| match view.get(field) {
            Some(Value::Number(n)) => n.get(),
            other => panic!("{other:?}"),
        };
        let turned = shown(&world, &dynamics, &session);
        assert_ne!(turned, start);
        let fresh = slides(&format!(
            "rotate: true, azimuth: {}, elevation: {}",
            at("azimuth"),
            at("elevation")
        ));
        let dynamics = live(&fresh);
        let built = shown(&fresh, &dynamics, &dynamics.session());
        assert_eq!(turned.texts, built.texts);
        assert_eq!(turned.shapes.len(), built.shapes.len());
        for (turned, built) in turned.shapes.iter().zip(&built.shapes) {
            assert_eq!(turned, built);
        }
    }
}

#[test]
fn a_drawing_that_does_not_turn_publishes_nothing() {
    let errors = |rotate: bool| {
        let text = format!(
            "#slide[
              #draw3d(rotate: {rotate}, alt: \"A\")[#cuboid((0, 0, 0), (1, 1, 1))] <box>
              #live(bind: (a: <box>.azimuth), (a) => [At #a])
            ]\n"
        );
        let world = world("doc { presentation: deck; }", &text);
        let compiled = folio::compile(&world, folio::Target::Pdf, None).unwrap();
        let messages = compiled.diagnostics.iter();
        messages.map(|d| d.message.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(errors(true), Vec::<String>::new());
    let found = errors(false).join("\n");
    assert!(found.contains("publishes no values"), "{found}");
}

#[test]
fn a_drawing_that_does_not_turn_takes_no_input() {
    let world = slides("rotate: false");
    assert_eq!(live(&world).elements().len(), 0);
}

#[test]
fn what_a_step_uncovers_stays_covered_as_it_turns() {
    let world = world(
        "doc { presentation: deck; }",
        "#slide[#draw3d(rotate: true, alt: \"A\")[
          #cuboid((0, 0, 0), (1, 1, 1))
          #uncover(\"2-\")[#vector((2, 0, 0), (2, 0, 2), label: [Later])]
        ]]\n",
    );
    let dynamics = live(&world);
    let mut session = dynamics.session();
    session.start();
    let names = |session: &Session, step| {
        let shown = shown_at(&world, &dynamics, session, step);
        let texts = shown.texts.into_iter().map(|(text, _)| text);
        (texts.collect::<Vec<_>>().concat(), shown.shapes.len())
    };
    let first = names(&session, 1);
    assert_eq!(first.0, "");
    let second = names(&session, 2);
    assert_eq!(second.0, "Later");
    assert!(second.1 > first.1);
    session.tab(false);
    session.key(Key::Right);
    assert_eq!(names(&session, 1), first);
    assert_eq!(names(&session, 2), second);
}

#[test]
fn a_label_comes_and_goes_as_what_it_names_does() {
    let text = |azimuth: u32| {
        format!(
            "#slide[#draw3d(rotate: true, azimuth: {azimuth}, elevation: 0, alt: \"A\")[
              #cuboid((0, -1, -1), (1, 1, 1))
              #spot((-0.5, 0, 0), label: [P])
            ]]\n"
        )
    };
    let world_at = |azimuth| world("doc { presentation: deck; }", &text(azimuth));
    let world = world_at(0);
    let dynamics = live(&world);
    let mut session = dynamics.session();
    session.start();
    session.tab(false);
    assert_eq!(shown(&world, &dynamics, &session).texts, []);
    for _ in 0..36 {
        session.key(Key::Left);
    }
    // Half way round it is before the cuboid, where a build has it.
    let behind = shown(&world, &dynamics, &session);
    let fresh = world_at(180);
    let dynamics_there = live(&fresh);
    let built = shown(&fresh, &dynamics_there, &dynamics_there.session());
    assert_eq!(built.texts.len(), 1);
    assert_eq!(behind.texts, built.texts);
    for _ in 0..36 {
        session.key(Key::Left);
    }
    assert_eq!(shown(&world, &dynamics, &session).texts, []);
}
