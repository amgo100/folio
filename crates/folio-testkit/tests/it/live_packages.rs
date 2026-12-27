//! Elements of packages that change in a live presentation (SPEC §10.5,
//! D-1641-1), on the corpus's `timers`: a timer, a score, a traffic light
//! and a stopwatch, each three functions of the example package.

use std::sync::Arc;
use std::time::{Duration, Instant};

use folio::live::{self, Dynamics};
use folio::{BuildMode, Name, World};
use folio_component::{Control, Event, FragmentItem, Key, PointerKind, SessionTime, Value};
use folio_runtime::{ElementId, Session};
use folio_testkit::corpus;

const MAIN: &str = "main.fol";
const LIB: &str = "school/lib.fol";

fn deck() -> (World, Name) {
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "timers")
        .expect("the timers corpus project");
    (project.world(BuildMode::Ci), Name::new("slides").unwrap())
}

fn dynamics(world: &World, variant: &Name) -> Dynamics {
    Dynamics::new(world, Some(variant), |i| {
        Ok(live::slide(world, Some(variant), i)?.map(Arc::new))
    })
    .unwrap()
}

/// The numbers of the elements named `name`.
fn named(dynamics: &Dynamics, name: &str) -> Vec<ElementId> {
    dynamics
        .elements()
        .iter()
        .filter(|d| d.fields().name.name.as_str() == name)
        .map(|d| d.id)
        .collect()
}

fn click(session: &mut Session, dynamics: &Dynamics, id: ElementId) {
    let rect = dynamics.get(id).unwrap().placement.rect;
    let mut at = rect.origin;
    at.x += rect.size.width * 0.5;
    at.y += rect.size.height * 0.5;
    session.pointer(PointerKind::Click, at);
}

/// Plays the clock on, a frame at a time.
fn play(session: &mut Session, from: f64, to: f64) {
    let mut at = from;
    while at < to {
        at = (at + 0.05).min(to);
        session.advance_to(SessionTime::from_micros((at * 1e6).round() as u64));
    }
}

fn states(session: &Session, id: ElementId) -> Vec<String> {
    let view = session.runtime().view(id).unwrap();
    assert_eq!(view.problem, None);
    view.states.iter().map(ToString::to_string).collect()
}

/// The text a slide shows for the session's views.
fn shown(
    world: &World,
    variant: &Name,
    dynamics: &Dynamics,
    session: &Session,
    slide: usize,
) -> String {
    let laid = live::slide(world, Some(variant), slide).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    let painted = dynamics
        .paint(world, page, slide, 1, |id| session.runtime().view(id))
        .unwrap();
    let mut out = String::new();
    texts(
        painted.as_ref().map_or(&page.fragment, |p| &p.fragment),
        &mut out,
    );
    out
}

fn texts(fragment: &folio_component::Fragment, out: &mut String) {
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(inner) => texts(inner, out),
            FragmentItem::Text(run) => out.push_str(&run.text),
            _ => {}
        }
    }
}

#[test]
fn a_timer_counts_warns_and_ends() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let timer = named(&dynamics, "timer")[0];
    let mut session = dynamics.session();
    session.start();
    assert_eq!(states(&session, timer), ["running"]);
    play(&mut session, 0.0, 60.0);
    let text = shown(&world, &variant, &dynamics, &session, 0);
    assert!(text.contains("5:00"), "{text}");
    // The presenter's pause key holds it, and its picture says so.
    session.deliver(timer, Event::Control(Control::Pause));
    assert_eq!(states(&session, timer), ["running", "paused"]);
    play(&mut session, 60.0, 70.0);
    let text = shown(&world, &variant, &dynamics, &session, 0);
    assert!(text.contains("5:00") && text.contains("Paused"), "{text}");
    session.deliver(timer, Event::Control(Control::Resume));
    // A click pauses it too, by the package's own answer.
    click(&mut session, &dynamics, timer);
    assert_eq!(states(&session, timer), ["running", "paused"]);
    click(&mut session, &dynamics, timer);
    play(&mut session, 70.0, 311.0);
    assert_eq!(states(&session, timer), ["warning"]);
    let text = shown(&world, &variant, &dynamics, &session, 0);
    assert!(
        text.contains("0:59") && text.contains("Last minute"),
        "{text}"
    );
    play(&mut session, 311.0, 371.0);
    assert_eq!(states(&session, timer), ["over"]);
    let text = shown(&world, &variant, &dynamics, &session, 0);
    assert!(text.contains("Pens down") && !text.contains("0:"), "{text}");
}

#[test]
fn a_score_counts_clicks_and_keys_until_it_is_won() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let scores = named(&dynamics, "score");
    let mut session = dynamics.session();
    session.start();
    session.go_to(2, 1);
    click(&mut session, &dynamics, scores[1]);
    click(&mut session, &dynamics, scores[1]);
    let points = |session: &Session, i: usize| {
        let view = session.runtime().view(scores[i]).unwrap();
        view.get("points").cloned()
    };
    assert_eq!(points(&session, 1), Some(Value::Int(2)));
    assert_eq!(points(&session, 0), Some(Value::Int(0)));
    // The click focused it, so that a key reaches it.
    session.key(Key::Enter);
    assert_eq!(states(&session, scores[1]), ["won"]);
    click(&mut session, &dynamics, scores[1]);
    assert_eq!(points(&session, 1), Some(Value::Int(3)));
}

#[test]
fn a_light_goes_round_and_a_stopwatch_adds_up_its_runs() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let light = named(&dynamics, "traffic-light")[0];
    let watch = named(&dynamics, "stopwatch")[0];
    let mut session = dynamics.session();
    session.start();
    session.go_to(2, 1);
    assert_eq!(states(&session, light), ["red"]);
    let mut at = 0.0;
    for (until, state) in [
        (5.5, "red-amber"),
        (6.5, "green"),
        (11.5, "amber"),
        (13.5, "red"),
        (18.5, "red-amber"),
    ] {
        play(&mut session, at, until);
        at = until;
        assert_eq!(states(&session, light), [state], "at {until}");
    }
    let total = |session: &Session| {
        let view = session.runtime().view(watch).unwrap();
        match view.get("total") {
            Some(Value::Duration(total)) => total.get(),
            other => panic!("{other:?}"),
        }
    };
    click(&mut session, &dynamics, watch);
    play(&mut session, at, at + 3.0);
    let text = shown(&world, &variant, &dynamics, &session, 2);
    assert!(text.contains("0:03"), "{text}");
    click(&mut session, &dynamics, watch);
    play(&mut session, at + 3.0, at + 10.0);
    click(&mut session, &dynamics, watch);
    play(&mut session, at + 10.0, at + 12.0);
    click(&mut session, &dynamics, watch);
    assert!((total(&session) - 5.0).abs() < 0.11, "{}", total(&session));
}

#[test]
fn replaying_a_session_gives_the_same_views() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let mut session = dynamics.recorded_session();
    session.start();
    play(&mut session, 0.0, 2.0);
    session.go_to(2, 1);
    for id in named(&dynamics, "score") {
        click(&mut session, &dynamics, id);
    }
    play(&mut session, 2.0, 9.0);
    let again = session.log().replay();
    for element in dynamics.elements() {
        assert_eq!(
            session.runtime().view(element.id),
            again.runtime().view(element.id),
            "{}",
            element.fields().name
        );
    }
}

/// An edit of a source of the deck.
fn edit(world: &mut World, path: &str, from: &str, to: &str) {
    let text = world.source(path).unwrap().text().to_string();
    assert!(text.contains(from), "{from}");
    world.set_source(path, &text.replace(from, to)).unwrap();
}

#[test]
fn an_edit_keeps_the_state_where_it_still_fits() {
    let (mut world, variant) = deck();
    let before = dynamics(&world, &variant);
    let mut session = before.session();
    session.start();
    session.go_to(2, 1);
    let score = named(&before, "score")[1];
    click(&mut session, &before, score);
    let mut recompile = |world: &World| {
        let dynamics = dynamics(world, &variant);
        let entries = dynamics.elements().iter().map(|d| d.entry());
        session.recompile(dynamics.slides(), entries, Some(2));
        let score = named(&dynamics, "score")[1];
        let view = session.runtime().view(score).unwrap();
        (view.get("points").cloned(), view.states.to_vec())
    };
    let counting = vec![Name::new("counting").unwrap()];
    // Another text, and another drawing in the package: a point stays.
    edit(&mut world, MAIN, "Team B", "Team C");
    assert_eq!(recompile(&world), (Some(Value::Int(1)), counting.clone()));
    edit(&mut world, LIB, "circle((0, 0), 18)", "circle((0, 0), 20)");
    assert_eq!(recompile(&world), (Some(Value::Int(1)), counting.clone()));
    // A state of another form starts over.
    edit(
        &mut world,
        LIB,
        "(state: \"counting\", points: 0)",
        "(state: \"counting\", points: 0, rounds: 1)",
    );
    assert_eq!(recompile(&world), (Some(Value::Int(0)), counting));
}

#[test]
fn a_package_that_fails_keeps_the_state_and_says_why() {
    let (mut world, variant) = deck();
    // It runs on for ever at a time no build tries.
    edit(
        &mut world,
        LIB,
        "  (state: \"stopped\", total: now.total + event.elapsed)\n",
        "  if event.elapsed > 1s { while true { } }\n  (state: \"stopped\", total: now.total)\n",
    );
    let dynamics = dynamics(&world, &variant);
    let watch = named(&dynamics, "stopwatch")[0];
    let mut session = dynamics.session();
    session.start();
    session.go_to(2, 1);
    click(&mut session, &dynamics, watch);
    play(&mut session, 0.0, 2.0);
    let started = Instant::now();
    click(&mut session, &dynamics, watch);
    let took = started.elapsed();
    let view = session.runtime().view(watch).unwrap();
    assert!(view.is("running"));
    let problem = view.problem.expect("a problem");
    assert!(problem.contains("`watch-on` of `stopwatch`"), "{problem}");
    // The sandbox stopped it; generous, for a debug build.
    assert!(took < Duration::from_secs(10), "{took:?}");
    // Its clock runs on.
    play(&mut session, 2.0, 4.0);
    let text = shown(&world, &variant, &dynamics, &session, 2);
    assert!(text.contains("0:04"), "{text}");
}

/// `visibility` follows the states of the parts that Folio makes of a
/// package's element: the block of a content field and the drawing (SPEC
/// §6.3, D-1712-1). A variant that leaves the block out shows it in no
/// state, and the leak check, which goes through the states, agrees.
#[test]
fn a_state_shows_and_hides_the_parts_of_an_element() {
    let (mut world, variant) = deck();
    let sheet = "\ntimer-after { visibility: hidden; }\n\
                 timer-after:over { visibility: visible; }\n\
                 timer-drawing:over { visibility: hidden; }\n";
    let style = |world: &mut World, more: &str| {
        let deck = include_str!("../../../../tests/corpus/timers/styles/deck.fsty");
        world
            .set_source("styles/deck.fsty", &format!("{deck}{sheet}{more}"))
            .unwrap();
    };
    let ended = |world: &World| {
        let dynamics = dynamics(world, &variant);
        let mut session = dynamics.session();
        session.start();
        play(&mut session, 0.0, 1.0);
        let before = shown(world, &variant, &dynamics, &session, 0);
        play(&mut session, 1.0, 371.0);
        let timer = named(&dynamics, "timer")[0];
        assert_eq!(states(&session, timer), ["over"]);
        (before, shown(world, &variant, &dynamics, &session, 0))
    };
    style(&mut world, "");
    let (before, after) = ended(&world);
    assert!(before.contains("5:59"), "{before}");
    assert!(!before.contains("projectiles"), "{before}");
    assert!(after.contains("projectiles"), "{after}");
    assert!(!after.contains("Pens down"), "{after}");
    let leaks = |world: &World| {
        let found = folio::check_leaks(world, folio::Target::Live, Some(&variant), None).unwrap();
        found
            .into_iter()
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(leaks(&world), Vec::<String>::new());
    // Left out by the variant, whatever the state's rule says.
    style(
        &mut world,
        "@variant slides { timer-after { display: none; } }\n",
    );
    let (before, after) = ended(&world);
    assert!(!before.contains("projectiles"), "{before}");
    assert!(!after.contains("projectiles"), "{after}");
    assert_eq!(leaks(&world), Vec::<String>::new());
}
