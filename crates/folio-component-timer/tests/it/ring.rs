//! The timer's ring (SPEC §13.4, #1641) on a live slide: what each state
//! shows, painted in the box laid out for the state it starts in.

use std::path::Path;

use folio::live::{self, Dynamics};
use folio::{Name, Page, Pages, Target, World};
use folio_component::{Control, Event, Fragment, FragmentItem, Paint, SessionTime};
use folio_runtime::Session;

use super::suite::MANIFEST;

const STYLES: &str = "";

const LESSON: &str = r#"#doc(title: [Projectiles])

#slide[
  = Task

  #timer(6min, start: on-step(1), after: [Next: *question 3*])

  Work on your own.
]
"#;

fn world(main: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", STYLES).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

fn variant() -> Name {
    Name::new("slides").unwrap()
}

fn dynamics(world: &World) -> Dynamics {
    Dynamics::new(world, Some(&variant()), |i| {
        Ok(live::slide(world, Some(&variant()), i)?.map(Into::into))
    })
    .unwrap()
}

/// A session with the deck's first slide shown.
fn session(dynamics: &Dynamics) -> Session {
    let mut session = dynamics.session();
    session.start();
    session.go_to(0, 1);
    session
}

/// The first slide's page, painted for the views of a session.
fn painted(world: &World, dynamics: &Dynamics, session: &Session) -> Page {
    let laid = live::slide(world, Some(&variant()), 0).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    dynamics
        .paint(world, page, 0, 1, |id| session.runtime().view(id))
        .unwrap()
        .unwrap_or_else(|| page.clone())
}

fn seconds(session: &mut Session, at: u64) {
    let mut now = session.runtime().now().as_micros() / 1000;
    while now < at * 1000 {
        now += 50;
        session.advance_to(SessionTime::from_millis(now));
    }
}

/// The texts a page shows, each run's on its own, from the top.
fn texts(fragment: &Fragment) -> Vec<String> {
    fn walk(fragment: &Fragment, y: f64, out: &mut Vec<(f64, String)>) {
        for (at, item) in fragment.items.iter() {
            let y = y + at.y.to_pt();
            match item {
                FragmentItem::Group(inner) => walk(inner, y, out),
                FragmentItem::Text(run) => out.push((y, run.text.to_string())),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(fragment, 0.0, &mut out);
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Runs of one line are one text.
    let mut lines: Vec<(f64, String)> = Vec::new();
    for (y, text) in out {
        match lines.last_mut() {
            Some((at, line)) if (*at - y).abs() < 0.5 => line.push_str(&text),
            _ => lines.push((y, text)),
        }
    }
    lines.into_iter().map(|(_, text)| text).collect()
}

/// The colours of the lines and fills a page draws, in drawing order.
fn paints(fragment: &Fragment) -> Vec<String> {
    let mut out = Vec::new();
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(inner) => out.extend(paints(inner)),
            FragmentItem::Shape { shape, .. } => {
                let paint = shape
                    .fill
                    .as_ref()
                    .or(shape.stroke.as_ref().map(|s| &s.paint));
                if let Some(Paint::Solid(c)) = paint {
                    out.push(format!("{:02x}{:02x}{:02x}", c.r, c.g, c.b));
                }
            }
            _ => {}
        }
    }
    out
}

#[test]
fn each_state_shows_its_ring_figures_and_words() {
    let world = world(LESSON);
    let dynamics = dynamics(&world);
    let mut session = session(&dynamics);
    let laid = live::slide(&world, Some(&variant()), 0).unwrap().unwrap();
    let laid = &laid.at(1).pages[0];
    let id = dynamics.elements()[0].id;

    let mut pages = Vec::new();
    let mut expect = |session: &Session, state: &str, lines: &[&str], colors: &[&str]| {
        let view = session.runtime().view(id).unwrap();
        assert_eq!(view.states[0].as_str(), state);
        let page = painted(&world, &dynamics, session);
        assert_eq!(texts(&page.fragment), lines, "{state}");
        assert_eq!(paints(&page.fragment), colors, "{state}");
        assert_eq!(page.fragment.size, laid.fragment.size);
        pages.push(page);
    };
    let (panel, track, arc, ink) = ("eaf1f8", "ffffff", "1f5fa8", "1a1a1a");
    // It started with its slide: one tick has run.
    seconds(&mut session, 100);
    expect(
        &session,
        "running",
        &[
            "Task",
            "4:20",
            "of 6\u{a0}min",
            "Next: question 3",
            "Work on your own.",
        ],
        &[panel, track, arc],
    );
    session.deliver(id, Event::Control(Control::Pause));
    expect(
        &session,
        "paused",
        &[
            "Task",
            "4:20",
            "of 6\u{a0}min",
            "Paused",
            "Next: question 3",
            "Work on your own.",
        ],
        &[panel, track, arc],
    );
    session.deliver(id, Event::Control(Control::Resume));
    seconds(&mut session, 330);
    expect(
        &session,
        "warning",
        &[
            "Task",
            "0:30",
            "of 6\u{a0}min",
            "Last minute",
            "Next: question 3",
            "Work on your own.",
        ],
        &[panel, track, ink],
    );
    seconds(&mut session, 361);
    expect(
        &session,
        "expired",
        &[
            "Task",
            "Time’s up",
            "of 6\u{a0}min",
            "Pens down",
            "Next: question 3",
            "Work on your own.",
        ],
        &[panel, track, "ffffff", ink],
    );

    // Their pages, as the golden file holds them.
    let mut whole: Pages = folio::pages(&world, Target::Live, Some(&variant()))
        .unwrap()
        .unwrap();
    if std::env::var_os("RING_PNG").is_some() {
        whole.pages = pages.iter().cloned().collect();
        for (i, image) in folio_testkit::golden::page_images(&world, &whole)
            .iter()
            .enumerate()
        {
            std::fs::write(format!("/tmp/t/s{i}.png"), image.png().unwrap()).unwrap();
        }
    }
    whole.pages = pages.into_iter().collect();
    let dump = folio_testkit::golden::dump_pages(&world, &whole);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/ring-states.live.txt");
    folio_testkit::golden::check(&path, &dump).unwrap();
}
