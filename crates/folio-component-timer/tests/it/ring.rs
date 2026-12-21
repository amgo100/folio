//! The timer's ring (SPEC §13.4, #1641) on a live slide: what each state
//! shows, painted in the box laid out for the state it starts in.

use std::path::Path;

use folio::live::{self, Dynamics};
use folio::{Name, Page, Pages, Target, World};
use folio_component::{Control, Event, Fragment, FragmentItem, Paint, SessionTime};
use folio_runtime::Session;

use super::suite::MANIFEST;

const LESSON: &str = r#"#doc(title: [Projectiles])

#slide[
  = Task

  #timer(6min, start: on-step(1), after: [Next: *question 3*])

  Work on your own.
]
"#;

fn world(main: &str) -> World {
    world_in("en-GB", main)
}

fn world_in(lang: &str, main: &str) -> World {
    let mut world = World::new(&MANIFEST.replace("en-GB", lang)).unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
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
    whole.pages = pages.into_iter().collect();
    let dump = folio_testkit::golden::dump_pages(&world, &whole);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/ring-states.live.txt");
    folio_testkit::golden::check(&path, &dump).unwrap();
}

/// The figures and words a timer shows as it starts and at some seconds of
/// its run.
fn shown(lang: &str, timer: &str, at: &[u64]) -> Vec<Vec<String>> {
    let world = world_in(lang, &format!("#slide[\n{timer}\n]\n"));
    let dynamics = dynamics(&world);
    let mut session = session(&dynamics);
    std::iter::once(&0)
        .chain(at)
        .map(|&at| {
            seconds(&mut session, at);
            texts(&painted(&world, &dynamics, &session).fragment)
        })
        .collect()
}

#[test]
fn its_words_follow_its_fields_and_its_language() {
    // No longer than its warning, it gives none; `done: none` says nothing.
    let short = shown(
        "en-GB",
        "#timer(1min, start: on-step(1), done: none)",
        &[30, 61],
    );
    assert_eq!(short[1], ["0:30", "of 1\u{a0}min"]);
    assert_eq!(short[2], ["Time’s up", "of 1\u{a0}min"]);
    let own = shown(
        "en-GB",
        r#"#timer(90s, start: on-step(1), warn-at: 30s, done: "Hand it in")"#,
        &[70, 91],
    );
    assert_eq!(own[0], ["1:30", "of 1\u{a0}min 30\u{a0}s"]);
    assert_eq!(own[1][2], "Last 30\u{a0}s");
    assert_eq!(own[2][2], "Hand it in");
    let polish = shown("pl", "#timer(5min, start: on-step(1))", &[290, 301]);
    assert_eq!(polish[0], ["5:00", "z 5\u{a0}min"]);
    assert_eq!(polish[1][2], "Ostatnia minuta");
    assert_eq!(
        polish[2],
        ["Koniec czasu", "z 5\u{a0}min", "Odłóżcie długopisy"]
    );
    // From ten minutes on the figures are wider: those after them are
    // centred like them.
    let long = shown("en-GB", "#timer(10min, start: on-step(1))", &[1]);
    assert_eq!((&*long[0][0], &*long[1][0]), ("10:00", "9:59"));
}

#[test]
fn a_static_target_shows_it_as_it_starts() {
    let world = world(LESSON);
    let pages = folio::pages(&world, Target::Pdf, Some(&variant()))
        .unwrap()
        .unwrap();
    let page = &pages.pages[0].fragment;
    assert_eq!(
        texts(page),
        [
            "Task",
            "6:00",
            "of 6\u{a0}min",
            "Next: question 3",
            "Work on your own."
        ]
    );
    // The panel, the track and the whole arc; the line after it has no box.
    assert_eq!(paints(page), ["eaf1f8", "ffffff", "1f5fa8"]);
    // Its drawing is described in the document's language, and its `after`
    // content stands in the document once.
    let text = folio::text(&world, Target::Pdf, Some(&variant()))
        .unwrap()
        .unwrap();
    let alts: Vec<_> = text
        .paragraphs
        .iter()
        .flat_map(|p| p.objects.iter())
        .filter_map(|o| o.drawing.as_ref()?.alt.clone())
        .collect();
    assert_eq!(alts, ["Timer: 6\u{a0}min"]);
}

#[test]
fn a_stylesheet_may_show_text_or_nothing_in_its_place() {
    let shown = |style: &str| {
        let mut world = world(LESSON);
        world.set_source("styles/main.fsty", style).unwrap();
        let pages = folio::pages(&world, Target::Pdf, Some(&variant()))
            .unwrap()
            .unwrap();
        texts(&pages.pages[0].fragment)
    };
    assert_eq!(
        shown("@target pdf { timer { fallback: text(\"6 minutes\"); } }"),
        ["Task", "6 minutes", "Work on your own."]
    );
    assert_eq!(
        shown("@target pdf { timer { fallback: none; } }"),
        ["Task", "Work on your own."]
    );
}

#[test]
fn a_view_after_another_draws_as_if_alone() {
    // A page is painted from what layout drew, never from the page before.
    let world = world(LESSON);
    let dynamics = dynamics(&world);
    let mut first = session(&dynamics);
    seconds(&mut first, 200);
    let before = painted(&world, &dynamics, &first);
    seconds(&mut first, 361);
    painted(&world, &dynamics, &first);
    let mut again = session(&dynamics);
    seconds(&mut again, 200);
    assert_eq!(painted(&world, &dynamics, &again).fragment, before.fragment);
}

#[test]
#[ignore]
fn tmp_paint_time() {
    let world = world(LESSON);
    let dynamics = dynamics(&world);
    let mut s = session(&dynamics);
    seconds(&mut s, 5);
    painted(&world, &dynamics, &s);
    let laid = live::slide(&world, Some(&variant()), 0).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    for i in 0..5u64 {
        seconds(&mut s, 6 + i * 80);
        let v = s.runtime().view(dynamics.elements()[0].id).unwrap();
        let t = std::time::Instant::now();
        for _ in 0..100 {
            dynamics.paint(&world, page, 0, 1, |_| Some(v.clone())).unwrap();
        }
        eprintln!("PAINT {:?} {:?}", v.states, t.elapsed() / 100);
    }
}
