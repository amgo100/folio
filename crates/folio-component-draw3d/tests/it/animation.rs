//! A drawing in an `#animate` (SPEC §10.3): what it shows at a time, turned
//! or not.

use std::time::Duration;

use folio::live::{Animations, Dynamics};
use folio_component::Key;
use folio_runtime::Session;

use super::drawings::{Drawn, world};

/// An animation of a scene, `t` its time, of 4 s from 0 to 4 s.
fn animated(arguments: &str, scene: &str) -> folio::World {
    styled("", arguments, scene)
}

/// [`animated`] in a stylesheet's rules.
fn styled(rules: &str, arguments: &str, scene: &str) -> folio::World {
    world(
        &format!("doc {{ presentation: deck; }} {rules}"),
        &format!(
            "#slide[#animate(from: 0s, to: 4s, duration: 4s, start: on-step(1), t => \
             [#draw3d({arguments}, alt: \"A\")[{scene}]])]\n"
        ),
    )
}

/// What the slide shows with its animation at a time, in a session's views.
struct Show {
    world: folio::World,
    dynamics: Dynamics,
    animations: Animations,
    session: Session,
}

impl Show {
    fn new(world: folio::World) -> Self {
        let slide = |i| Ok(folio::live::slide(&world, None, i)?.map(Into::into));
        let dynamics = Dynamics::new(&world, None, slide).unwrap();
        let animations = Animations::new(&world, None, &dynamics, slide).unwrap();
        let mut session = dynamics.session();
        session.start();
        Self {
            dynamics,
            animations,
            session,
            world,
        }
    }

    fn at(&self, millis: u64) -> Drawn {
        let slide = folio::live::slide(&self.world, None, 0).unwrap().unwrap();
        let page = &slide.at(1).pages[0];
        let view = |id| self.session.runtime().view(id);
        let viewed = self.dynamics.paint(&self.world, page, 0, 1, view).unwrap();
        let viewed = viewed.as_ref().unwrap_or(page);
        let painted = self
            .animations
            .paint_viewed(
                &self.world,
                &self.dynamics,
                viewed,
                0,
                1,
                |_| Some(Duration::from_millis(millis)),
                view,
            )
            .unwrap();
        Drawn::of(&painted.as_ref().unwrap_or(viewed).fragment)
    }
}

const SPIRAL: &str = "#curve(fn: u => (0.25 * u, calc.cos(u), calc.sin(u)), \
                      domain: (0, 0.01 + 6.28 * t / 1s))";

#[test]
fn a_path_that_grows_plays() {
    let show = Show::new(animated("azimuth: -60, elevation: 20", SPIRAL));
    let drawn: Vec<Drawn> = [0, 1000, 2000, 4000].map(|t| show.at(t)).into();
    for pair in drawn.windows(2) {
        assert_ne!(pair[0].shapes, pair[1].shapes);
    }
}

#[test]
fn a_state_is_what_a_build_draws_then_turned_or_not() {
    // Solids that move, one behind another at some times, and a label.
    let scene = "
        #cuboid((0, 0, 0), (1, 1, 1))
        #sphere((2 - t / 1s, 2, 0.5), 0.4)
        #vector((0, 0, 0), (1 + t / 4s, 2, 1), label: [v])
        #curve(((-3, -3, -3), (3, 3, 3)))";
    let arguments = "rotate: true, unit: 1cm, center: (0, 0, 0)";
    let mut show = Show::new(animated(arguments, scene));
    for turned in [false, true] {
        if turned {
            show.session.tab(false);
            for _ in 0..13 {
                show.session.key(Key::Left);
            }
        }
        for seconds in [0, 1, 3] {
            let then = scene.replace("t / 1s", &seconds.to_string());
            let then = then.replace("t / 4s", &format!("{seconds} / 4"));
            // The same room, which the last state's sphere and vector set.
            let (azimuth, elevation) = match turned {
                true => (95, 20),
                false => (30, 20),
            };
            let arguments = format!("{arguments}, azimuth: {azimuth}, elevation: {elevation}");
            let text = format!("#slide[#draw3d({arguments}, alt: \"A\")[{then}]]\n");
            let built = Show::new(world("doc { presentation: deck; }", &text));
            let (a, b) = (show.at(seconds * 1000), built.at(0));
            a.assert_same(&b, &format!("{seconds} s, turned: {turned}"));
        }
    }
}

#[test]
fn what_stands_still_stays_as_another_part_moves() {
    // The middle of the scene moves with the sphere.
    let scene = "
        #cuboid((0, 0, 0), (1, 1, 1))
        #sphere((0.5, 0.5, 6 - t / 1s), 0.4)";
    let mut show = Show::new(animated("rotate: true", scene));
    for _ in 0..2 {
        // The cuboid's faces are drawn first.
        let cuboid = |drawn: &Drawn| drawn.shapes[0].clone();
        let start = cuboid(&show.at(0));
        assert_ne!(show.at(0).shapes, show.at(4000).shapes);
        for millis in [1000, 2500, 4000] {
            assert_eq!(cuboid(&show.at(millis)), start, "{millis}");
        }
        show.session.tab(false);
        show.session.key(Key::Right);
    }
}

#[test]
fn a_drawing_that_cannot_play_is_warned_of() {
    let warnings = |arguments: &str, scene: &str| {
        let world = animated(arguments, scene);
        let compiled = folio::compile(&world, folio::Target::Live, None).unwrap();
        let messages = compiled.diagnostics.iter();
        messages
            .map(|d| d.message.to_string())
            .filter(|message| message.contains("does not play"))
            .count()
    };
    assert_eq!(warnings("rotate: true", SPIRAL), 0);
    // Another number of things, and a view that changes with the time.
    let more = "#spot((0, 0, 0)) #if t > 1s [#spot((1, 1, 1))]";
    assert_eq!(warnings("rotate: true", more), 1);
    let meanwhile = "#spot((0, 0, 0)) #if t > 1s and t < 3s [#spot((1, 1, 1))]";
    assert_eq!(warnings("rotate: true", meanwhile), 1);
    assert_eq!(warnings("azimuth: 20 * t / 1s", "#spot((0, 0, 0))"), 1);
}

#[test]
fn a_vector_grows_from_nothing() {
    let scene = "#spot((0, 0, 0)) #vector((0, 0, 0), (t / 1s, 0, 0), label: [v])";
    let show = Show::new(animated("rotate: true, azimuth: -60", scene));
    assert_eq!(show.at(0).texts, []);
    assert_eq!(show.at(2000).texts.len(), 1);
    assert_ne!(show.at(2000).shapes, show.at(4000).shapes);
}

#[test]
fn what_a_step_hides_stays_hidden_as_the_rest_plays() {
    let scene = "#spot((t / 1s, 0, 0))
        #uncover(\"2-\")[#vector((0, 0, 0), (1, 1, 1), label: [Later])]";
    let mut show = Show::new(animated("rotate: true", scene));
    for _ in 0..2 {
        for millis in [0, 1000, 4000] {
            assert_eq!(show.at(millis).texts, [], "{millis}");
        }
        show.session.tab(false);
        show.session.key(Key::Right);
    }
}

#[test]
fn a_state_restyles_it_while_it_plays() {
    let rules = "draw3d:focused vector { stroke-color: #ff0000; }";
    let scene = "#vector((0, 0, 0), (1, t / 1s, 1))";
    let mut show = Show::new(styled(rules, "rotate: true", scene));
    let red = |drawn: Drawn| {
        let mut shapes = drawn.shapes.iter();
        let red = folio_component::Paint::Solid(folio_component::Color::rgb(255, 0, 0));
        shapes.any(|(_, shape)| shape.stroke.as_ref().is_some_and(|s| s.paint == red))
    };
    assert!(!red(show.at(1000)));
    show.session.tab(false);
    assert!(red(show.at(1000)));
    show.session.key(Key::Right);
    assert!(red(show.at(1000)) && red(show.at(4000)));
}
