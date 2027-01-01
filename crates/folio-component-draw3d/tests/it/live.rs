//! Turning a drawing in a live session (SPEC §10.5, §13.11): by dragging
//! it and by keys, and what a slide shows of it then.

use std::sync::Arc;

use folio::live::{Dynamics, Regions};
use folio_component::{
    Abs, Instance, Key, Location, Name, Point, PointerKind, QualifiedName, Rect, Scalar,
    SessionTime, Size, Value,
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
        turned.assert_same(&built, &format!("{turns:?}"));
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

#[test]
fn a_vector_turned_end_on_becomes_its_sign_and_an_arrow_again() {
    let text = |azimuth: u32| {
        format!(
            "#slide[#draw3d(rotate: true, azimuth: {azimuth}, elevation: 0, alt: \"A\")[
              #vector((0, 0, 0), (2, 0, 0), label: [I])
              #vector((0, 0, 0), (0, 0, 2), label: [F])
            ]]\n"
        )
    };
    let world_at = |azimuth| world("doc { presentation: deck; }", &text(azimuth));
    let world = world_at(30);
    let dynamics = live(&world);
    let mut session = dynamics.session();
    session.start();
    session.tab(false);
    let arrow = shown(&world, &dynamics, &session);
    // Each way round to where it points at the reader, and away.
    for (turns, azimuth) in [(6, 0), (36, 180), (30, 30)] {
        for _ in 0..turns {
            session.key(Key::Right);
        }
        let turned = shown(&world, &dynamics, &session);
        let fresh = world_at(azimuth);
        let there = live(&fresh);
        let built = shown(&fresh, &there, &there.session());
        turned.assert_same(&built, &azimuth.to_string());
        assert_eq!(turned.texts.len(), 2);
        assert_eq!(turned == arrow, azimuth == 30);
    }
}

#[test]
fn a_drawing_turns_about_its_middle_which_stays_where_it_is() {
    // Lopsided, with labels that reach out of its room on one side.
    let world = world(
        "doc { presentation: deck; } .middle { stroke-color: #ff0000; symbol: circle 4pt; }",
        "#slide[#draw3d(rotate: true, azimuth: 35, elevation: 25, alt: \"A\")[
          #axes(x: (-1, 3), y: 3, z: 3)
          #vector((0.5, 0, 0), (0.5, 2, 0), label: [A long name])
          #spot((1, 1.5, 1.5), class: \"middle\")
        ]]\n",
    );
    let dynamics = live(&world);
    let mut session = dynamics.session();
    session.start();
    session.tab(false);
    let red = folio_component::Paint::Solid(folio_component::Color::rgba(255, 0, 0, 255));
    let middle = |session: &Session| {
        let shown = shown(&world, &dynamics, session);
        let (at, shape) = shown
            .shapes
            .iter()
            .find(|(_, shape)| shape.fill == Some(red.clone()))
            .expect("the spot");
        let folio_component::PathItem::MoveTo(p) = shape.path.0[0] else {
            panic!("{shape:?}");
        };
        ((at.x + p.x).to_pt(), (at.y + p.y).to_pt())
    };
    let start = middle(&session);
    for key in [Key::Left, Key::Up, Key::Right, Key::Right, Key::Down] {
        for _ in 0..9 {
            session.key(key);
        }
        let now = middle(&session);
        let off = (now.0 - start.0).abs().max((now.1 - start.1).abs());
        assert!(off < 1e-6, "{start:?} to {now:?}");
    }
}

/// A slide with a drawing that turns to a view on step 2, to another on
/// step 4 and to a third as a button is pressed.
const VIEWS: &str = "#slide[
  #draw3d(rotate: true, azimuth: 350, elevation: 20, alt: \"A\", views: (
    along: (azimuth: 30deg, start: on-step(2)),
    above: (elevation: 90, start: on-step(4)),
    pressed: (azimuth: 100, elevation: -10, start: on(<turn>)),
  ))[#cuboid((0, 0, 0), (1, 2, 3))]
  #button(\"turn\", label: [Turn]) <turn>
]

#slide[After]
";

/// The session of [`VIEWS`], the drawing's number and the button's.
fn views() -> (Dynamics, Session, ElementId, ElementId) {
    let world = world("doc { presentation: deck; }", VIEWS);
    let dynamics = live(&world);
    assert_eq!(dynamics.slides()[0], Slide::new(4), "its steps count");
    let mut session = dynamics.session();
    session.start();
    let button = dynamics.labelled("turn").unwrap();
    let drawing = dynamics.elements().iter().find(|d| d.id != button);
    let drawing = drawing.unwrap().id;
    (dynamics, session, drawing, button)
}

fn angles(session: &Session, id: ElementId) -> (f64, f64) {
    let view = session.runtime().view(id).unwrap();
    let at = |field: &str| match view.get(field) {
        Some(Value::Number(n)) => n.get(),
        other => panic!("{other:?}"),
    };
    (at("azimuth"), at("elevation"))
}

/// Lets a session run for some milliseconds, frame by frame.
fn run(session: &mut Session, clock: &mut u64, millis: u64) {
    for _ in 0..millis / 10 {
        *clock += 10;
        session.advance_to(SessionTime::from_millis(*clock));
    }
}

#[test]
fn a_step_turns_it_smoothly_to_its_view_and_back() {
    let (_, mut s, drawing, _) = views();
    let mut clock = 0;
    assert_eq!(angles(&s, drawing), (350., 20.));
    s.forward();
    assert_eq!(angles(&s, drawing), (350., 20.), "it starts where it is");
    run(&mut s, &mut clock, 420);
    let (half, _) = angles(&s, drawing);
    assert!(half > 0. && half < 30., "the shorter way: {half}");
    run(&mut s, &mut clock, 600);
    assert_eq!(angles(&s, drawing), (30., 20.));
    assert_eq!(s.runtime().tick_rate(drawing), None, "it is still");
    // Step 3 has no view of its own, so that it stays, dragged or not.
    s.tab(false);
    s.key(Key::Right);
    s.forward();
    run(&mut s, &mut clock, 1000);
    assert_eq!(angles(&s, drawing), (25., 20.));
    s.forward();
    run(&mut s, &mut clock, 1000);
    assert_eq!(angles(&s, drawing), (350., 90.));
    for _ in 0..3 {
        s.back();
    }
    run(&mut s, &mut clock, 1000);
    assert_eq!(angles(&s, drawing), (350., 20.), "its own before the first");
}

#[test]
fn a_press_turns_it_and_a_drag_takes_over() {
    let (dynamics, mut s, drawing, button) = views();
    let mut clock = 0;
    let press = |s: &mut Session| {
        while s.focus() != Some(button) {
            s.tab(false);
        }
        s.key(Key::Enter);
    };
    press(&mut s);
    run(&mut s, &mut clock, 1000);
    assert_eq!(angles(&s, drawing), (100., -10.));
    // Turned away by hand, and back by another press.
    while s.focus() != Some(drawing) {
        s.tab(false);
    }
    s.key(Key::Home);
    assert_eq!(angles(&s, drawing), (350., 20.));
    press(&mut s);
    run(&mut s, &mut clock, 300);
    let box_ = dynamics.get(drawing).unwrap().placement.rect;
    let at = |x: f64| Point::new(box_.origin.x + Abs::pt(x), box_.origin.y + Abs::pt(20.));
    s.pointer(PointerKind::Down, at(20.));
    let held = angles(&s, drawing);
    assert_ne!(held, (350., 20.));
    run(&mut s, &mut clock, 1000);
    assert_eq!(angles(&s, drawing), held, "a drag stops it");
    s.pointer(PointerKind::Move, at(30.));
    let (azimuth, _) = angles(&s, drawing);
    assert!(((held.0 - azimuth).rem_euclid(360.) - 6.).abs() < 1e-9);
}

#[test]
fn a_slide_comes_in_at_the_view_of_its_step() {
    let (_, mut s, drawing, _) = views();
    s.go_to(1, 1);
    s.back();
    assert_eq!(angles(&s, drawing), (350., 90.), "step 4, at once");
    assert_eq!(s.runtime().tick_rate(drawing), None);
}

#[test]
fn a_view_that_cannot_be_read_is_an_error() {
    let problem = |arguments: &str| {
        let text =
            format!("#slide[#draw3d({arguments}, alt: \"A\")[#cuboid((0, 0, 0), (1, 1, 1))]]\n");
        let world = world("doc { presentation: deck; }", &text);
        let compiled = folio::compile(&world, folio::Target::Pdf, None).unwrap();
        let messages = compiled.diagnostics.iter();
        messages
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    for (arguments, says) in [
        (
            "views: (a: (start: on-step(2)))",
            "only with `rotate: true`",
        ),
        ("rotate: true, views: 3", "`views` names views"),
        ("rotate: true, views: (a: 3)", "`a` is a dictionary"),
        (
            "rotate: true, views: (a: (azimuth: 3))",
            "what turns the drawing",
        ),
        (
            "rotate: true, views: (a: (start: on-click))",
            "what turns the drawing",
        ),
        (
            "rotate: true, views: (a: (azimut: 3, start: on-step(2)))",
            "no `azimut`",
        ),
        (
            "rotate: true, views: (a: (elevation: 91, start: on-step(2)))",
            "from `-90deg`",
        ),
        ("rotate: true, views: (a: (start: on(<none>)))", "none"),
        (
            "rotate: true, views: (\"a b\": (start: on-step(2)))",
            "keys must be names",
        ),
    ] {
        let found = problem(arguments);
        assert!(found.contains(says), "{arguments}: {found}");
    }
    assert_eq!(problem("rotate: true, views: ()"), "");
    assert_eq!(problem("rotate: true, views: (a: (start: on-step(2)))"), "");
}

#[test]
fn a_step_turns_it_back_to_a_view_it_was_turned_from_by_hand() {
    let text = VIEWS
        .replace("azimuth: 30deg, start", "start")
        .replace("elevation: 90, start", "start");
    let world = world("doc { presentation: deck; }", &text);
    let dynamics = live(&world);
    let mut s = dynamics.session();
    s.start();
    let drawing = dynamics.elements()[0].id;
    let mut clock = 0;
    for _ in 0..3 {
        s.tab(false);
        s.key(Key::Right);
        assert_eq!(angles(&s, drawing), (345., 20.));
        // Steps 2 and 4 name the drawing's own view, and 3 none.
        s.forward();
        run(&mut s, &mut clock, 1000);
        if s.current() == Some((0, 3)) {
            assert_eq!(angles(&s, drawing), (345., 20.));
            s.forward();
            run(&mut s, &mut clock, 1000);
            break;
        }
        assert_eq!(angles(&s, drawing), (350., 20.));
        while s.focus().is_some() {
            s.blur();
        }
    }
    assert_eq!(angles(&s, drawing), (350., 20.));
}

#[test]
fn a_step_with_a_view_shows_the_page_of_the_drawing() {
    // The slide takes two pages, and the drawing stands on the first.
    let filler = "Filler\n\n".repeat(40);
    let text = VIEWS.replacen("\n]\n", &format!("\n\n{filler}]\n"), 1);
    let world = world("doc { presentation: deck; }", &text);
    let slide = folio::live::slide(&world, None, 0).unwrap().unwrap();
    for step in [2, 4] {
        assert!(slide.places.contains(&(step, 0)), "{:?}", slide.places);
    }
}

#[test]
fn a_drawing_in_a_live_region_keeps_its_view_as_an_input_changes_it() {
    let deck = |n: u32, azimuth: u32| {
        let text = format!(
            "#slide[
              #slider(\"n\", label: [N], min: 1, max: 9, step: 1, value: {n})
              #live((n) => [#draw3d(rotate: true, unit: 2mm, azimuth: {azimuth}, center: (0, 0, 0),
                alt: \"A\")[
                #cuboid((0, 0, 0), (1, 1, 1))
                #vector((0, 0, 0), (n, 1, 0), label: [B])
                #curve(((-9, -9, -9), (9, 9, 9)))
              ]])
            ]\n"
        );
        world("doc { presentation: deck; }", &text)
    };
    let world = deck(2, 30);
    let dynamics = live(&world);
    let slide = |i| Ok(folio::live::slide(&world, None, i)?.map(Into::into));
    let regions = Regions::new(&world, None, &dynamics, slide).unwrap();
    let mut set = regions.set(&world);
    let mut session = dynamics.session();
    session.start();
    let mut shown = |session: &Session| {
        let view = |id| session.runtime().view(id);
        let now = session.runtime().now();
        let (id, key, rendering) = set.shown(session, now).regions.remove(0);
        let viewed = regions.viewed(&mut set, &dynamics, id, &key, view);
        let rendering = viewed.or(rendering).unwrap();
        let laid = folio::live::slide(&world, None, 0).unwrap().unwrap();
        let page = &laid.at(1).pages[0];
        let region = regions.get(id).unwrap();
        let page = folio::live::compose(page, 0, &[(region, &rendering)]).unwrap_or(page.clone());
        Drawn::of(&page.fragment)
    };
    // Without the slider's own, which shows another number.
    let drawing = |mut drawn: Drawn| {
        drawn.texts.retain(|(text, _)| text == "B");
        drawn
    };
    let built = |n, azimuth| {
        let world = deck(n, azimuth);
        let dynamics = live(&world);
        drawing(self::shown(
            &world,
            &dynamics,
            &Session::new([Slide::new(1)]),
        ))
    };
    // The drawing turned by the keys, then the slider moved, then the
    // drawing turned on.
    session.tab(false);
    session.tab(false);
    for _ in 0..4 {
        session.key(Key::Right);
    }
    let view = |session: &Session| {
        let view = session.runtime().view(dynamics.elements()[1].id).unwrap();
        match view.get("azimuth") {
            Some(Value::Number(n)) => n.get().round() as u32,
            other => panic!("{other:?}"),
        }
    };
    let azimuth = view(&session);
    assert_ne!(azimuth, 30);
    drawing(shown(&session)).assert_same(&built(2, azimuth), "turned");
    session.tab(true);
    session.key(Key::Right);
    session.advance_to(SessionTime::from_millis(500));
    assert_eq!(view(&session), azimuth);
    drawing(shown(&session)).assert_same(&built(3, azimuth), "the slider moved");
    session.tab(false);
    session.key(Key::Home);
    session.advance_to(SessionTime::from_millis(1000));
    drawing(shown(&session)).assert_same(&built(3, 30), "turned back");
}

/// A slide whose drawing stands in a live region of inputs.
fn region(inputs: &str, arguments: &str) -> (Dynamics, Session) {
    let text = format!(
        "#slide[
          {inputs}
          #live((a, b) => [#draw3d(rotate: true, unit: 2mm, center: (0, 0, 0), alt: \"A\",
            {arguments})[#cuboid((0, 0, 0), (1, 1, 1))]])
        ]\n"
    );
    let world = world("doc { presentation: deck; }", &text);
    let dynamics = live(&world);
    let mut session = dynamics.recorded_session();
    session.start();
    (dynamics, session)
}

/// What the inputs `a` and `b` are at.
fn inputs(dynamics: &Dynamics, session: &Session) -> (f64, f64) {
    let at = |i: usize| {
        let view = session.runtime().view(dynamics.elements()[i].id).unwrap();
        match view.get("value") {
            Some(Value::Number(n)) => n.get(),
            other => panic!("{other:?}"),
        }
    };
    (at(0), at(1))
}

const ANGLES: &str = "#slider(\"a\", label: [A], min: -180, max: 180, step: 10, value: 30)
  #stepper(\"b\", label: [B], min: -90, max: 90, step: 5, value: 20)";

#[test]
fn the_inputs_that_set_its_angles_follow_it_and_it_follows_them() {
    let (dynamics, mut s) = region(ANGLES, "azimuth: a, elevation: b * 1deg");
    let drawing = dynamics.elements()[2].id;
    let rect = dynamics.elements()[2].placement.rect;
    let (x, y) = (rect.origin.x.to_pt() + 5., rect.origin.y.to_pt() + 5.);
    // 24 degrees round and 18 up: each input takes the step nearest, and
    // the drawing stays where the drag has it.
    pointer(&mut s, PointerKind::Down, x, y);
    pointer(&mut s, PointerKind::Move, x - 40., y + 30.);
    assert_eq!(angles(&s, drawing), (54., 38.));
    assert_eq!(inputs(&dynamics, &s), (50., 40.));
    // Past 180 degrees the slider goes on from its other end.
    pointer(&mut s, PointerKind::Move, x - 290., y + 30.);
    pointer(&mut s, PointerKind::Up, x - 290., y + 30.);
    assert_eq!(angles(&s, drawing), (204., 38.));
    assert_eq!(inputs(&dynamics, &s), (-160., 40.));
    // A replay of what the host reported does the same.
    let again = s.log().replay();
    assert_eq!(angles(&again, drawing), (204., 38.));
    assert_eq!(inputs(&dynamics, &again), (-160., 40.));
    // The slider turns it, and leaves the other angle.
    s.tab(false);
    s.key(Key::Right);
    assert_eq!(angles(&s, drawing), (210., 38.));
    assert_eq!(inputs(&dynamics, &s), (-150., 40.));
    s.tab(false);
    s.key(Key::Left);
    assert_eq!(angles(&s, drawing), (210., 35.));
    // Home turns it back to where the inputs put it last.
    s.tab(false);
    s.key(Key::Right);
    assert_eq!(angles(&s, drawing), (205., 35.));
    s.key(Key::Home);
    assert_eq!(angles(&s, drawing), (210., 35.));
    assert_eq!(inputs(&dynamics, &s), (-150., 35.));
}

#[test]
fn an_input_follows_it_through_a_sum_and_stops_at_its_range() {
    let inputs_at = "#slider(\"a\", label: [A], min: 0, max: 40, value: 10)
      #slider(\"b\", label: [B], min: 0, max: 9, value: 3)";
    let (dynamics, mut s) = region(inputs_at, "azimuth: 90 - 2 * a, elevation: calc.pow(b, 2)");
    let drawing = dynamics.elements()[2].id;
    for _ in 0..3 {
        s.tab(false);
    }
    s.key(Key::Left);
    s.key(Key::Down);
    assert_eq!(angles(&s, drawing), (75., 14.));
    // A square is no proportion: that input keeps its value.
    assert_eq!(inputs(&dynamics, &s), (7.5, 3.));
    for _ in 0..10 {
        s.key(Key::Left);
    }
    assert_eq!(angles(&s, drawing), (125., 14.));
    assert_eq!(inputs(&dynamics, &s), (0., 3.));
}

#[test]
fn a_view_takes_the_slider_along() {
    let views = "azimuth: a, views: (side: (azimuth: 90, start: on-step(2)))";
    let (dynamics, mut s) = region(ANGLES, views);
    s.forward();
    let mut clock = 0;
    run(&mut s, &mut clock, 420);
    let (half, _) = inputs(&dynamics, &s);
    assert!(half > 30. && half < 90., "{half}");
    run(&mut s, &mut clock, 600);
    assert_eq!(inputs(&dynamics, &s), (90., 20.));
}

#[test]
fn an_angle_a_view_leaves_out_stays_where_the_slider_has_it() {
    let views = "azimuth: a, elevation: b, views: (above: (elevation: 90, start: on-step(2)))";
    let (dynamics, mut s) = region(ANGLES, views);
    s.tab(false);
    s.key(Key::Right);
    s.forward();
    run(&mut s, &mut 0, 1000);
    assert_eq!(angles(&s, dynamics.elements()[2].id), (40., 90.));
    assert_eq!(inputs(&dynamics, &s), (40., 90.));
}

#[test]
fn a_slider_leaves_an_unturned_drawing_to_its_region() {
    let (dynamics, mut s) = region(ANGLES, "azimuth: a, elevation: calc.abs(b)");
    let given = |s: &Session| {
        let view = s.runtime().view(dynamics.elements()[2].id).unwrap();
        view.as_given
    };
    s.tab(false);
    s.key(Key::Right);
    assert!(given(&s), "the region draws it, with what else it reads");
    s.tab(false);
    s.tab(false);
    s.key(Key::Left);
    assert!(!given(&s));
}

#[test]
fn two_drawings_that_share_a_slider_turn_each_to_its_view() {
    let world = world(
        "doc { presentation: deck; }",
        "#slide[
          #slider(\"a\", label: [A], min: 0, max: 360, step: 5, value: 30)
          #live((a) => [
            #draw3d(rotate: true, azimuth: a, alt: \"A\",
              views: (side: (azimuth: 90, start: on-step(2))))[#cuboid((0, 0, 0), (1, 1, 1))]
            #draw3d(rotate: true, azimuth: a, alt: \"B\",
              views: (above: (elevation: 90, start: on-step(2))))[#cuboid((0, 0, 0), (1, 1, 1))]
          ])
        ]\n",
    );
    let dynamics = live(&world);
    let mut s = dynamics.session();
    s.start();
    s.forward();
    run(&mut s, &mut 0, 1000);
    assert_eq!(angles(&s, dynamics.elements()[1].id).0, 90.);
    assert_eq!(angles(&s, dynamics.elements()[2].id), (90., 90.));
}

#[test]
fn a_button_that_counts_its_angle_turns_it_on_after_a_drag() {
    let pressed = "#button(\"a\", label: [Turn])
      #slider(\"b\", label: [B], min: -90, max: 90, value: 20)";
    let (dynamics, mut s) = region(pressed, "azimuth: 45 * a, elevation: b");
    let drawing = dynamics.elements()[2].id;
    s.tab(true);
    s.key(Key::Left);
    assert_eq!(angles(&s, drawing), (5., 20.));
    s.tab(false);
    s.key(Key::Enter);
    assert_eq!(angles(&s, drawing), (45., 20.));
}

/// Recompiles a session into another deck, and gives its elements.
fn recompiled(session: &mut Session, text: &str) -> Dynamics {
    let world = world("doc { presentation: deck; }", text);
    let dynamics = live(&world);
    let entries = dynamics.elements().iter().map(|d| d.entry());
    session.recompile(dynamics.slides(), entries, Some(0));
    dynamics
}

#[test]
fn two_drawings_on_the_same_two_sliders_turn_together() {
    let drawing = "#draw3d(rotate: true, azimuth: a, elevation: b, alt: \"A\")[
      #cuboid((0, 0, 0), (1, 1, 1))]";
    let text = format!("#slide[{ANGLES} #live((a, b) => [{drawing} {drawing}])]\n");
    let world = world("doc { presentation: deck; }", &text);
    let dynamics = live(&world);
    let mut s = dynamics.session();
    s.start();
    let rect = dynamics.elements()[2].placement.rect;
    let (x, y) = (rect.origin.x.to_pt() + 5., rect.origin.y.to_pt() + 5.);
    pointer(&mut s, PointerKind::Down, x, y);
    pointer(&mut s, PointerKind::Move, x - 40., y + 30.);
    assert_eq!(angles(&s, dynamics.elements()[2].id), (54., 38.));
    assert_eq!(angles(&s, dynamics.elements()[3].id), (50., 40.));
}

#[test]
fn an_edit_keeps_a_drawing_with_what_sets_its_angle_then() {
    let deck = |arguments: &str| {
        format!(
            "#slide[{ANGLES} #live((a, b) => [#draw3d(rotate: true, unit: 2mm, alt: \"A\",
              {arguments})[#cuboid((0, 0, 0), (1, 1, 1))]])]\n"
        )
    };
    let first = world("doc { presentation: deck; }", &deck("azimuth: a"));
    let dynamics = live(&first);
    let mut s = dynamics.session();
    s.start();
    s.tab(false);
    s.key(Key::Right);
    let turned = |s: &Session, d: &Dynamics| angles(s, d.elements()[2].id);
    assert_eq!(turned(&s, &dynamics), (40., 20.));
    // Another formula, and then none.
    let d = recompiled(&mut s, &deck("azimuth: a + 30"));
    assert_eq!(turned(&s, &d), (70., 20.));
    assert_eq!(inputs(&d, &s), (40., 20.));
    let d = recompiled(&mut s, &deck("azimuth: 45"));
    assert_eq!(turned(&s, &d), (45., 20.));
    // One turned by hand stays as it is.
    let d = recompiled(&mut s, &deck("azimuth: a"));
    s.tab(false);
    s.tab(false);
    s.key(Key::Left);
    s.key(Key::Left);
    s.key(Key::Left);
    assert_eq!(turned(&s, &d), (55., 20.));
    assert_eq!(inputs(&d, &s).0, 60.);
    let d = recompiled(&mut s, &deck("azimuth: a, center: (0, 0, 0)"));
    assert_eq!(turned(&s, &d), (55., 20.));
    assert_eq!(inputs(&d, &s).0, 60.);
}

#[test]
fn a_hidden_slider_leaves_the_drawing_as_its_region_shows_it() {
    let text = "#slide[
      #uncover(\"1\")[#slider(\"a\", label: [A], min: 0, max: 90, step: 10, value: 30)]
      #uncover(\"2-\")[Later]
      #live((a) => [#draw3d(rotate: true, azimuth: a, alt: \"A\")[
        #cuboid((0, 0, 0), (1, 1, 1))]])
    ]\n";
    let world = world("doc { presentation: deck; }", text);
    let dynamics = live(&world);
    let drawing = dynamics.elements()[1].id;
    let mut s = dynamics.session();
    s.start();
    s.tab(false);
    s.key(Key::Right);
    assert_eq!(angles(&s, drawing).0, 40.);
    s.forward();
    assert_eq!(angles(&s, drawing).0, 30.);
    s.back();
    assert_eq!(angles(&s, drawing).0, 40.);
}
