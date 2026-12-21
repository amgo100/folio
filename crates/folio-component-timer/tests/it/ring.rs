//! The slide timer (SPEC §13.4, #1641) on a live slide: what each state
//! shows, painted in the box laid out for the state it starts in, with the
//! component's own face and with one that a package draws (§10.5,
//! D-1641-1), the theme of the corpus project `timers`.

use std::path::Path;

use folio::live::{self, Dynamics};
use folio::{Name, Page, Pages, Target, World};
use folio_component::{Control, Event, Fragment, FragmentItem, Paint, PathItem, SessionTime};
use folio_runtime::Session;

use super::suite::MANIFEST;

const LESSON: &str = r#"#doc(title: [Projectiles])

#slide[
  = Task

  #timer(6min, start: on-step(1), after: [Next: *question 3*])

  Work on your own.
]
"#;

/// A world with the component's own face.
fn world(main: &str) -> World {
    world_of("en-GB", main, &[])
}

/// A world in which the theme package of `tests/corpus/timers` draws the
/// timers.
fn themed(lang: &str, main: &str) -> World {
    let theme = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/timers/ahs");
    let files = ["folio-package.toml", "lib.fol", "theme.fsty"]
        .map(|name| (name, std::fs::read_to_string(theme.join(name)).unwrap()));
    world_of(lang, main, &files)
}

/// A world with the files of a package `@ahs/theme`, if any.
fn world_of(lang: &str, main: &str, package: &[(&str, String)]) -> World {
    let mut manifest = MANIFEST.replace("en-GB", lang);
    if !package.is_empty() {
        manifest = manifest.replace(
            "timer = {}",
            "timer = {}\n\"@ahs/theme\" = { path = \"ahs\" }",
        );
    }
    let mut world = World::new(&manifest).unwrap();
    for (name, text) in package {
        let path = format!("ahs/{name}");
        if name.ends_with(".toml") {
            world.set_file(&path, text.as_bytes().to_vec()).unwrap();
        } else {
            world.set_source(&path, text).unwrap();
        }
    }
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
fn a_package_draws_each_state() {
    let world = themed("en-GB", LESSON);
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
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/theme-states.live.txt");
    folio_testkit::golden::check(&path, &dump).unwrap();
}

#[test]
fn its_own_face_is_a_ring_round_the_figures() {
    let world = world(LESSON);
    let dynamics = dynamics(&world);
    let mut session = session(&dynamics);
    let mut shows = |at, figures: &str, colors: &[&str]| {
        seconds(&mut session, at);
        let page = painted(&world, &dynamics, &session);
        assert_eq!(
            texts(&page.fragment),
            ["Task", figures, "Next: question 3", "Work on your own."]
        );
        assert_eq!(paints(&page.fragment), colors, "{at} s");
    };
    shows(100, "4:20", &["dddddd", "1f5fa8"]);
    shows(330, "0:30", &["dddddd", "1a1a1a"]);
    // The arc is gone when the time is up.
    shows(361, "0:00", &["dddddd"]);
}

/// The figures and words a timer shows as it starts and at some seconds of
/// its run.
fn shown(lang: &str, timer: &str, at: &[u64]) -> Vec<Vec<String>> {
    let world = themed(lang, &format!("#slide[\n{timer}\n]\n"));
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
    // No longer than its warning, it gives none.
    let short = shown("en-GB", "#timer(1min, start: on-step(1))", &[30, 61]);
    assert_eq!(short[1], ["0:30", "of 1\u{a0}min"]);
    assert_eq!(short[2], ["Time’s up", "of 1\u{a0}min", "Pens down"]);
    let own = shown(
        "en-GB",
        "#timer(90s, start: on-step(1), warn-at: 30s)",
        &[70],
    );
    assert_eq!(own[0], ["1:30", "of 90\u{a0}s"]);
    assert_eq!(own[1][2], "Last 30\u{a0}s");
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
    let world = themed("en-GB", LESSON);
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
    let world = themed("en-GB", LESSON);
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

/// The errors and warnings of a deck with one timer whose face a package
/// draws with `body`.
fn problems(body: &str) -> Vec<String> {
    let manifest = "[package]\nname = \"@ahs/theme\"\nversion = \"1.0.0\"\n\
                    folio-component = \"1\"\nedition = \"2027\"\nstyle = \"theme.fsty\"\n\n\
                    [faces.ring]\nfunction = \"ring\"\n";
    let world = world_of(
        "en-GB",
        "#slide[#timer(6min)]\n",
        &[
            ("folio-package.toml", manifest.into()),
            ("lib.fol", body.into()),
            ("theme.fsty", "timer.timer-face { face: ring(); }".into()),
        ],
    );
    folio::compile(&world, Target::Pdf, Some(&variant()))
        .unwrap()
        .diagnostics
        .iter()
        // Not the notice of a package that no lockfile pins.
        .filter(|d| !d.message.contains("folio.lock"))
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn a_face_that_fails_names_its_package() {
    assert_eq!(
        problems("#let ring(t) = path((0, 0), (1, t.remaining / t.duration))"),
        [""; 0]
    );
    let prefix = "package `@ahs/theme`: face `theme.ring`:";
    for (body, message) in [
        ("#let other = 1", "`ahs/lib.fol` defines no function `ring`"),
        ("#let ring(t) = 5", "an int is not a drawing"),
        (
            "#let ring(t) = [Six minutes]",
            "text is not a drawing primitive",
        ),
        (
            "#let ring(t) = strong[six]",
            "`strong` is not a drawing primitive",
        ),
        ("#let ring(t) = t.left", "x"),
    ] {
        let found = problems(body);
        assert_eq!(found.len(), 1, "{body}: {found:?}");
        assert!(found[0].starts_with(prefix), "{found:?}");
        assert!(message == "x" || found[0].ends_with(message), "{found:?}");
    }
}

#[test]
fn a_face_that_draws_other_things_within_a_state_stays_as_laid_out() {
    // It gains a primitive once half the time has run.
    let body = "#let ring(t) = {\n  label((0, 0))[#calc.ceil(t.remaining / 1s)]\n  \
                if t.remaining < 3min { path((0, 0), (1, 0)) }\n}";
    let world = world_of(
        "en-GB",
        "#slide[#timer(6min, start: on-step(1))]\n",
        &[
            (
                "folio-package.toml",
                "[package]\nname = \"@ahs/theme\"\nversion = \"1.0.0\"\nfolio-component = \"1\"\n\
                 edition = \"2027\"\nstyle = \"theme.fsty\"\n\n[faces.ring]\nfunction = \"ring\"\n"
                    .into(),
            ),
            ("lib.fol", body.into()),
            ("theme.fsty", "timer.timer-face { face: ring(); }".into()),
        ],
    );
    let dynamics = dynamics(&world);
    let mut session = session(&dynamics);
    let mut at = |s| {
        seconds(&mut session, s);
        texts(&painted(&world, &dynamics, &session).fragment)
    };
    assert_eq!(at(60), ["300"]);
    assert_eq!(at(200), ["360"]);
}

const MANIFEST_OF_RING: &str = "[package]\nname = \"@ahs/theme\"\nversion = \"1.0.0\"\n\
                                folio-component = \"1\"\nedition = \"2027\"\n\
                                style = \"theme.fsty\"\n\n[faces.ring]\nfunction = \"ring\"\n";

/// A world whose stylesheet is `style`, with the component's own face.
fn styled(style: &str, main: &str) -> World {
    let mut world = world(main);
    world.set_source("styles/main.fsty", style).unwrap();
    world
}

/// The colours a page's lines are drawn in.
fn lines(fragment: &Fragment) -> Vec<(u8, u8, u8)> {
    let mut out = Vec::new();
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(inner) => out.extend(lines(inner)),
            FragmentItem::Shape { shape, .. } => {
                if let Some(stroke) = &shape.stroke {
                    let Paint::Solid(c) = stroke.paint;
                    out.push((c.r, c.g, c.b));
                }
            }
            _ => {}
        }
    }
    out
}

#[test]
fn a_frame_a_state_brings_out_is_drawn_once() {
    // The drawing in the face names the face too, and is not its box.
    let world = styled(
        "timer-face { border: 1pt solid #00ff00; border-color: none; padding: 6pt; }\n\
         timer-face:expired { border-color: #00ff00; }",
        LESSON,
    );
    let dynamics = dynamics(&world);
    let mut session = session(&dynamics);
    let green = |page: Page| {
        let lines = lines(&page.fragment);
        lines.into_iter().filter(|c| *c == (0, 255, 0)).count()
    };
    assert_eq!(green(painted(&world, &dynamics, &session)), 0);
    seconds(&mut session, 361);
    // Its four sides.
    assert_eq!(green(painted(&world, &dynamics, &session)), 4);
}

const STEPS: &str = "#slide[\n#timer(6min, start: on-step(1), warn-at: 1min, after: [Next])\n\n\
                     #pause\n\nMore.\n]\n";

/// Whether something is red on a step of [`STEPS`] some seconds after the
/// timer starts.
fn red_at(style: &str, step: u32, at: u64) -> bool {
    let world = styled(style, STEPS);
    let dynamics = dynamics(&world);
    let laid = live::slide(&world, Some(&variant()), 0).unwrap().unwrap();
    let mut session = session(&dynamics);
    seconds(&mut session, at);
    let page = &laid.at(step).pages[0];
    let painted = dynamics
        .paint(&world, page, 0, step, |id| session.runtime().view(id))
        .unwrap();
    format!("{:?}", painted.as_ref().unwrap_or(page).fragment).contains("r: 255, g: 0, b: 0")
}

#[test]
fn a_step_keeps_its_look_of_the_ring() {
    let arc = "timer-arc:step(2) { stroke-color: #ff0000; }\n\
               timer-arc:warning { line-cap: round; }";
    assert!(!red_at(arc, 1, 60));
    assert!(red_at(arc, 2, 60));
    // The default sheet's `timer-arc:warning` turns it to ink on every
    // step, also where that is its colour in no state.
    assert!(!red_at(arc, 2, 330));
    let ink = "timer-arc { stroke-color: #1a1a1a; }\n\
               timer-arc:step(2) { stroke-color: #ff0000; }";
    assert!(red_at(ink, 2, 60));
    assert!(!red_at(ink, 2, 330));
}

#[test]
fn a_state_s_box_and_text_go_over_the_step_s() {
    let boxed = "timer-after:step(2) { background: #eeeeee; }\n\
                 timer-after { border: 1pt solid #1a1a1a; border-color: none; }\n\
                 timer-after:expired { border-color: #ff0000; }";
    assert!(!red_at(boxed, 2, 60));
    assert!(red_at(boxed, 1, 361));
    assert!(red_at(boxed, 2, 361));
    let text = "timer-figures:step(2) { color: #0000ff; }\n\
                timer-figures:warning { color: #ff0000; }";
    assert!(!red_at(text, 2, 60));
    assert!(red_at(text, 1, 330));
    assert!(red_at(text, 2, 330));
}

#[test]
fn a_label_of_a_later_state_is_placed_when_the_slide_is_laid_out() {
    // It stands on the ring's line, where only a side beside it is free.
    let world = world_of(
        "en-GB",
        "#slide[#timer(6min, start: on-step(1))]\n",
        &[
            ("folio-package.toml", MANIFEST_OF_RING.into()),
            (
                "lib.fol",
                "#let ring(t) = {\n  path((-50, 0), (50, 0))\n  \
                 if t.state == \"expired\" { label((0, 0))[Pens down] }\n}"
                    .into(),
            ),
            ("theme.fsty", "timer.timer-face { face: ring(); }".into()),
        ],
    );
    let dynamics = dynamics(&world);
    let mut session = session(&dynamics);
    seconds(&mut session, 361);
    let page = painted(&world, &dynamics, &session);
    // The text is clear of the line, and the page keeps its room.
    fn found(fragment: &Fragment, at: f64, text: &mut Option<f64>, line: &mut Option<f64>) {
        for (pos, item) in fragment.items.iter() {
            let y = at + pos.y.to_pt();
            match item {
                FragmentItem::Group(inner) => found(inner, y, text, line),
                FragmentItem::Text(run) if run.text.contains("Pens") => *text = Some(y),
                FragmentItem::Shape { shape, .. } => {
                    if let Some(PathItem::MoveTo(start)) = shape.path.0.first() {
                        *line = Some(y + start.y.to_pt());
                    }
                }
                _ => {}
            }
        }
    }
    let (mut text, mut line) = (None, None);
    found(&page.fragment, 0.0, &mut text, &mut line);
    let (text, line) = (text.unwrap(), line.unwrap());
    // Below the line, or its descenders above it.
    assert!(text > line + 5.0 || text < line - 2.0, "{text} {line}");
}

#[test]
fn a_click_beside_the_timer_is_none_on_it() {
    let world = world(LESSON);
    let dynamics = dynamics(&world);
    let area = dynamics.elements()[0].placement.rect;
    // As wide as the panel or the line below it, in the middle.
    assert!(area.size.width.to_pt() < 300.0, "{area:?}");
    assert!(area.origin.x.to_pt() > 200.0, "{area:?}");
    assert!(area.size.height.to_pt() > 100.0, "{area:?}");
}

#[test]
fn a_package_s_sheet_calls_its_own_face() {
    let mut world = themed("en-GB", LESSON);
    // Another package, hosted before it, has a face of the name.
    let manifest = MANIFEST.replace(
        "timer = {}",
        "timer = {}\n\"@school/house\" = { path = \"house\" }\n\"@ahs/theme\" = { path = \"ahs\" }",
    );
    world.set_manifest(&manifest).unwrap();
    let house = MANIFEST_OF_RING
        .replace("@ahs/theme", "@school/house")
        .replace("style = \"theme.fsty\"\n", "");
    world
        .set_file("house/folio-package.toml", house.into_bytes())
        .unwrap();
    world
        .set_source("house/lib.fol", "#let ring(t) = label((0, 0))[House]")
        .unwrap();
    let shown = |world: &World| {
        let pages = folio::pages(world, Target::Pdf, Some(&variant()))
            .unwrap()
            .unwrap();
        texts(&pages.pages[0].fragment)
    };
    assert!(
        shown(&world).contains(&"6:00".to_string()),
        "{:?}",
        shown(&world)
    );
    world
        .set_source("styles/main.fsty", "timer-face { face: house.ring(); }")
        .unwrap();
    assert!(
        shown(&world).contains(&"House".to_string()),
        "{:?}",
        shown(&world)
    );
}

#[test]
fn a_rule_sees_whether_a_timer_says_what_comes_next() {
    let red = |after: &str| {
        let world = styled(
            "timer[after] { color: #ff0000; }",
            &format!("#slide[\n#timer(6min{after})\n]\n"),
        );
        let page = folio::pages(&world, Target::Pdf, Some(&variant()))
            .unwrap()
            .unwrap();
        format!("{:?}", page.pages[0].fragment).contains("r: 255, g: 0, b: 0")
    };
    assert!(red(", after: [Next: *question 3*]"));
    assert!(!red(""));
}

#[test]
fn a_template_primitive_shows_nothing_for_what_the_timer_says_below() {
    let world = styled(
        "render timer { body: shape(circle((0, 0), 10), label: field(after)) slot(); }",
        "#slide[\n#timer(6min, after: [Next])\n]\n",
    );
    let pages = folio::pages(&world, Target::Pdf, Some(&variant()))
        .unwrap()
        .unwrap();
    let shown = texts(&pages.pages[0].fragment);
    assert!(!shown.iter().any(|t| t.contains("()")), "{shown:?}");
}

#[test]
fn a_label_of_a_later_state_is_clear_of_the_legend() {
    // The legend stands above it, on the side the label prefers.
    let world = world_of(
        "en-GB",
        "#slide[#timer(6min, start: on-step(1))]\n",
        &[
            ("folio-package.toml", MANIFEST_OF_RING.into()),
            (
                "lib.fol",
                "#let ring(t) = {\n  shape(rect((-60, -30), (60, 30)))\n  \
                 group(legend: true)[#path((0, 0), (10, 0), label: [Sample])]\n  \
                 if t.state == \"expired\" { label((46, 22), label-side: \"above\")[Pens down] }\n}"
                    .into(),
            ),
            (
                "theme.fsty",
                "timer.timer-face { face: ring(); width: 20em; }\n\
                 timer.timer-face group { legend-position: top-right; }"
                    .into(),
            ),
        ],
    );
    let dynamics = dynamics(&world);
    let mut session = session(&dynamics);
    seconds(&mut session, 361);
    let page = painted(&world, &dynamics, &session);
    // The boxes of the two texts, from the top left.
    fn found(fragment: &Fragment, at: (f64, f64), out: &mut Vec<(f64, f64, f64)>) {
        for (pos, item) in fragment.items.iter() {
            let (x, y) = (at.0 + pos.x.to_pt(), at.1 + pos.y.to_pt());
            match item {
                FragmentItem::Group(inner) => found(inner, (x, y), out),
                FragmentItem::Text(run) => {
                    let width: f64 = run.glyphs.iter().map(|g| g.x_advance.get()).sum();
                    out.push((x, y, width * run.size.to_pt()));
                }
                _ => {}
            }
        }
    }
    let mut runs = Vec::new();
    found(&page.fragment, (0.0, 0.0), &mut runs);
    let [a, b] = runs[..] else { panic!("{runs:?}") };
    let apart = (a.1 - b.1).abs() > 12.0 || a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0;
    assert!(apart, "{runs:?}");
}
