//! Elements of packages that change in a live presentation (SPEC §10.5,
//! D-1641-1), as a build sees them: what their functions may give, the
//! states a build tries, and the values they publish and bind. What they
//! do live is tested in `folio-testkit` (`live_packages`).

use folio::live::Dynamics;
use folio::{Diagnostic, Name, Target, World};
use folio_component::{Fragment, FragmentItem, Key, Point, PointerKind, SessionTime, Value, View};
use folio_runtime::Session;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"deck.fsty\"]\n\n\
                        [components]\ninputs = {}\n\"@school/quiz\" = { path = \"quiz\" }\n\n\
                        [variants.slides]\ntargets = [\"pdf\"]\n";
const PACKAGE: &str = "[package]\nname = \"@school/quiz\"\nversion = \"1.0.0\"\n\
                       folio-component = \"1\"\nedition = \"2027\"\n\n";
const SCORE: &str = "[dynamic.score]\nstates = [\"counting\", \"won\"]\ninit = \"init\"\n\
                     on = \"on\"\ndraw = \"draw\"\nalt = \"alt\"\n";
const LIB: &str = "\
#element score(target: int = 3, bind: dict(published) = none) { kind: block }
#let init(it) = (state: \"counting\", points: 0)
#let on(it, now, event) = if event.kind == \"click\" {
  let points = now.points + 1
  (state: if points >= it.target { \"won\" } else { \"counting\" }, points: points)
} else if event.kind == \"input\" {
  (..now, points: int(event.value))
} else { now }
#let draw(it, now) = label((0, 0))[#now.points points]
#let alt(it, now) = \"A score\"
";
const STYLE: &str = "doc { presentation: deck; }\npage { page-size: 16cm 9cm; }\n";

fn world(dynamic: &str, lib: &str, slide: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    let package = format!("{PACKAGE}{dynamic}").into_bytes();
    world.set_file("quiz/folio-package.toml", package).unwrap();
    world.set_source("quiz/lib.fol", lib).unwrap();
    world.set_source("deck.fsty", STYLE).unwrap();
    let main = format!("#slide[\n{slide}\n]\n");
    world.set_source("main.fol", &main).unwrap();
    world
}

/// The errors of the deck, each once.
fn errors(world: &World) -> Vec<String> {
    let variant = Name::new("slides").unwrap();
    let found = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    let mut out: Vec<String> = found
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d: &Diagnostic| d.message.to_string())
        .collect();
    out.dedup();
    out
}

/// The deck's dynamic elements and a session at its first step.
fn live(world: &World) -> (Dynamics, Session) {
    let variant = Name::new("slides").unwrap();
    let dynamics = Dynamics::new(world, Some(&variant), |i| {
        Ok(folio::live::slide(world, Some(&variant), i)?.map(Into::into))
    })
    .unwrap();
    let mut session = dynamics.session();
    session.start();
    (dynamics, session)
}

/// Clicks the first element of the deck.
fn click(dynamics: &Dynamics, session: &mut Session) {
    let rect = dynamics.elements()[0].placement.rect;
    let at = Point::new(
        rect.origin.x + rect.size.width * 0.5,
        rect.origin.y + rect.size.height * 0.5,
    );
    session.pointer(PointerKind::Click, at);
}

/// The first element's view.
fn view(dynamics: &Dynamics, session: &Session) -> View {
    session.runtime().view(dynamics.elements()[0].id).unwrap()
}

/// Moves the clock on to `seconds`, a frame at a time.
fn play(session: &mut Session, from: f64, to: f64) {
    let mut at = from;
    while at < to {
        at = (at + 0.05).min(to);
        session.advance_to(SessionTime::from_micros((at * 1e6).round() as u64));
    }
}

/// The glyph runs of the slide as the session has it: text and place.
fn runs(world: &World, dynamics: &Dynamics, session: &Session) -> Vec<(String, Point)> {
    fn collect(fragment: &Fragment, at: Point, out: &mut Vec<(String, Point)>) {
        for (pos, item) in fragment.items.iter() {
            let at = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(inner) => collect(inner, at, out),
                FragmentItem::Text(run) if !run.text.trim().is_empty() => {
                    out.push((run.text.to_string(), at));
                }
                _ => {}
            }
        }
    }
    let variant = Name::new("slides").unwrap();
    let slide = folio::live::slide(world, Some(&variant), 0)
        .unwrap()
        .unwrap();
    let page = &slide.at(1).pages[0];
    let painted = dynamics
        .paint(world, page, 0, 1, |id| session.runtime().view(id))
        .unwrap();
    let mut out = Vec::new();
    let fragment = painted.as_ref().map_or(&page.fragment, |p| &p.fragment);
    collect(fragment, Point::default(), &mut out);
    out
}

fn text(world: &World, dynamics: &Dynamics, session: &Session) -> String {
    let runs = runs(world, dynamics, session);
    runs.into_iter().map(|(text, _)| text).collect()
}

#[test]
fn a_package_s_element_builds_in_its_first_state() {
    let world = world(SCORE, LIB, "#score()");
    assert_eq!(errors(&world), Vec::<String>::new());
}

#[test]
fn what_a_package_declares_is_checked() {
    let errors_of = |dynamic: &str, lib: &str| errors(&world(dynamic, lib, "#score()"));
    let first = |found: Vec<String>| found.first().cloned().unwrap_or_default();
    let found = first(errors_of(
        &SCORE.replace("dynamic.score", "dynamic.goal"),
        LIB,
    ));
    assert!(
        found.contains("`[dynamic.goal]` names no element"),
        "{found}"
    );
    let found = first(errors_of(
        &SCORE.replace("[\"counting\", \"won\"]", "[]"),
        LIB,
    ));
    assert!(found.contains("`score` has no states"), "{found}");
    let found = first(errors_of(&SCORE.replace("\"won\"", "\"paused\""), LIB));
    assert!(found.contains("every dynamic element has"), "{found}");
    let found = first(errors_of(
        SCORE,
        &LIB.replace("kind: block", "kind: inline"),
    ));
    assert!(found.contains("is a block without slots"), "{found}");
    let found = first(errors_of(&SCORE.replace("\"init\"", "\"start\""), LIB));
    assert!(found.contains("start"), "{found}");
}

#[test]
fn what_a_package_s_functions_give_is_checked() {
    for (from, to, message) in [
        // A first state that is none.
        (
            "(state: \"counting\", points: 0)",
            "3",
            "`init` of `score`: a state is a dictionary",
        ),
        (
            "(state: \"counting\", points: 0)",
            "(points: 0)",
            "names it in `state`, one of `counting`, `won`",
        ),
        (
            "(state: \"counting\", points: 0)",
            "(state: \"counting\", points: [x])",
            "which a state cannot keep",
        ),
        (
            "(state: \"counting\", points: 0)",
            "(state: \"counting\", points: 0, next: 0s)",
            "is a duration longer than none",
        ),
        // One a click leads to, which only trying it finds.
        ("{ \"won\" }", "{ \"win\" }", "`win` is none of the states"),
        // A drawing that is none, in one state alone.
        (
            "label((0, 0))[#now.points points]",
            "if now.state == \"won\" { 3 } else { label((0, 0))[x] }",
            "`draw` of `score`: an int is not a drawing",
        ),
        // A function that never ends.
        (
            "  (state: if",
            "  while true { }\n  (state: if",
            "`on` of `score`",
        ),
        ("\"A score\"", "3", "is no description"),
    ] {
        assert!(LIB.contains(from), "{from}");
        let found = errors(&world(SCORE, &LIB.replace(from, to), "#score()"));
        assert!(
            found.iter().any(|e| e.contains(message)),
            "{message}: {found:?}"
        );
    }
}

#[test]
fn a_state_out_of_a_build_s_reach_is_an_error() {
    let found = errors(&world(SCORE, LIB, "#score(target: 30)"));
    assert_eq!(found, Vec::<String>::new());
    let found = errors(&world(SCORE, LIB, "#score(target: 100)"));
    assert!(
        found
            .iter()
            .any(|e| e.contains("did not reach its state `won`")),
        "{found:?}"
    );
    // One that nothing leads to, once everything was tried, is none: this
    // score is never won.
    let never = LIB
        .replace("points >= it.target", "false")
        .replace("now.points + 1", "calc.min(now.points + 1, 2)");
    assert_eq!(
        errors(&world(SCORE, &never, "#score()")),
        Vec::<String>::new()
    );
}

#[test]
fn a_package_s_element_reads_and_publishes_values() {
    // The score reads a slider and a live region reads the score.
    let slide = "#slider(\"angle\", min: 0, max: 8, step: 1, value: 2) <angle>\n\n\
                 #score(target: 5, bind: (angle: <angle>.value)) <score>\n\n\
                 #live(reserve: (6cm, 1cm), bind: (p: <score>.points), (p) => [has #p])";
    let world = world(SCORE, LIB, slide);
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    let score = dynamics.labelled("score").unwrap();
    session.tab(false);
    session.key(Key::Right);
    let view = session.runtime().view(score).unwrap();
    assert_eq!(view.problem, None);
    assert_eq!(view.get("points"), Some(&Value::Int(3)));
}

#[test]
fn an_unknown_published_value_is_an_error() {
    let slide = "#score() <score>\n\n\
                 #live(reserve: (6cm, 1cm), bind: (p: <score>.goals), (p) => [has #p])";
    let found = errors(&world(SCORE, LIB, slide));
    assert!(found.iter().any(|e| e.contains("goals")), "{found:?}");
}

#[test]
fn an_element_without_a_drawing_takes_a_state_no_build_met() {
    // Only the ends of the slider are tried, and the state between them
    // needs no room of its own.
    let dynamic = "[dynamic.level]\nstates = [\"low\", \"mid\", \"high\"]\n\
                   init = \"init\"\non = \"on\"\n";
    let lib = "#element level(text: content = none, bind: dict(published) = none) { kind: block }\n\
               #let init(it) = (state: \"low\")\n\
               #let on(it, now, event) = if event.kind == \"input\" {\n\
               (state: if event.value < 3 { \"low\" } else if event.value < 6 { \"mid\" } \
               else { \"high\" })\n} else { now }\n";
    let slide = "#level(text: [Level], bind: (v: <v>.value)) <level>\n\n\
                 #slider(\"v\", min: 0, max: 8, step: 1, value: 2) <v>";
    let world = world(dynamic, lib, slide);
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    session.tab(false);
    session.tab(false);
    session.key(Key::Right);
    let view = view(&dynamics, &session);
    assert_eq!(view.problem, None);
    assert!(view.is("mid"), "{:?}", view.states);
}

#[test]
fn a_content_field_names_an_element() {
    let lib = LIB.replace("target: int = 3", "label: content = none, target: int = 3");
    let world = world(SCORE, &lib, "#score(label: [Team *A*])");
    let (dynamics, _) = live(&world);
    let label = dynamics.elements()[0].placement.label.clone();
    assert_eq!(label.as_deref(), Some("Team A"));
}

#[test]
fn a_live_region_is_checked_at_the_values_a_build_meets() {
    let slide = "#score() <score>\n\n#live(reserve: (6cm, 1cm), bind: (p: <score>.points), \
                 (p) => [#for i in range(1 + 2 * p) [Line #i.\\\n]])";
    let found = errors(&world(SCORE, LIB, slide));
    assert!(
        found
            .iter()
            .any(|e| e.contains("points") || e.contains("reserve")),
        "{found:?}"
    );
}

#[test]
fn a_bound_value_reaches_an_element_in_a_table() {
    // The mistake is in the answer to the slider alone.
    let lib = LIB.replace("points: int(event.value)", "points: nothing");
    let slide = "#slider(\"angle\", min: 0, max: 8, step: 1, value: 2) <angle>\n\n\
                 #grid(rows: (([#score(bind: (angle: <angle>.value))], [Team]),))";
    let found = errors(&world(SCORE, &lib, slide));
    assert!(found.iter().any(|e| e.contains("nothing")), "{found:?}");
}

#[test]
fn names_the_core_gives_are_refused() {
    let lib = LIB.replace("target: int = 3", "lang: str = \"en\", target: int = 3");
    let found = errors(&world(SCORE, &lib, "#score()"));
    assert!(
        found.iter().any(|e| e.contains("a field `lang`")),
        "{found:?}"
    );
    let lib = LIB.replace("points: 0)", "points: 0, left: 3)");
    let found = errors(&world(SCORE, &lib, "#score()"));
    assert!(
        found
            .iter()
            .any(|e| e.contains("`left` is what the core gives")),
        "{found:?}"
    );
}

/// A timer of ten seconds that a click starts and starts again.
const TIMER: &str = "[dynamic.timer]\nstates = [\"ready\", \"running\", \"over\"]\n\
                     init = \"init\"\non = \"on\"\ndraw = \"draw\"\nalt = \"alt\"\n";
const TIMER_LIB: &str = "\
#element timer(start: start = none) { kind: block }
#let init(it) = (state: \"ready\")
#let on(it, now, event) = if event.kind == \"start\" {
  (state: \"running\", next: 10s)
} else if event.kind == \"time\" { (state: \"over\") } else { now }
#let draw(it, now) = label((0, 0))[#if now.left == none { now.state } else { str(calc.ceil(now.left / 1s)) }]
#let alt(it, now) = \"A timer\"
";

#[test]
fn a_click_starts_a_timer_again_once_it_is_over() {
    let world = world(TIMER, TIMER_LIB, "#timer()");
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    click(&dynamics, &mut session);
    play(&mut session, 0.0, 5.0);
    // While it runs, a click is the package's, which ignores it.
    click(&dynamics, &mut session);
    play(&mut session, 5.0, 11.0);
    assert!(view(&dynamics, &session).is("over"));
    click(&dynamics, &mut session);
    assert!(view(&dynamics, &session).is("running"));
    play(&mut session, 11.0, 12.0);
    assert_eq!(text(&world, &dynamics, &session), "9");
}

#[test]
fn a_drawing_that_fails_as_the_clock_runs_leaves_the_last_one() {
    // It fails with three seconds left, which no build draws.
    let lib = TIMER_LIB.replace("#let draw(it, now) = ", "#let picture(now) = ");
    let lib = lib
        + "#let draw(it, now) = if now.left != none and now.left < 3s and now.left > 2s \
           { nothing } else { picture(now) }\n";
    let world = world(TIMER, &lib, "#timer()");
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    click(&dynamics, &mut session);
    play(&mut session, 0.0, 7.5);
    assert_eq!(text(&world, &dynamics, &session), "3");
    let problem = view(&dynamics, &session).problem.expect("a problem");
    assert!(problem.contains("nothing"), "{problem}");
    play(&mut session, 7.5, 8.5);
    assert_eq!(text(&world, &dynamics, &session), "2");
    assert_eq!(view(&dynamics, &session).problem, None);
    play(&mut session, 8.5, 11.0);
    assert!(view(&dynamics, &session).is("over"));
}

#[test]
fn a_label_that_starts_empty_shows_its_text_later() {
    let lib = LIB.replace(
        "[#now.points points]",
        "[#if now.points == 1 { \"One!\" } else { \"\" }]",
    );
    let lib = lib.replace("= label(", "= {\n  shape(circle((0, 0), 9))\n  label(") + "";
    let lib = lib.replace("{ \"\" }]", "{ \"\" }]\n}");
    let world = world(SCORE, &lib, "#score()");
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    assert_eq!(text(&world, &dynamics, &session), "");
    click(&dynamics, &mut session);
    assert_eq!(view(&dynamics, &session).problem, None);
    assert_eq!(text(&world, &dynamics, &session), "One!");
}

#[test]
fn two_pictures_of_one_state_do_not_push_each_other_s_labels() {
    let lib = LIB.replace(
        "label((0, 0))[#now.points points]",
        "if now.points == 0 { label((0, 0))[a] } else { label((0, 0), class: \"high\")[a] }",
    );
    let world = world(SCORE, &lib, "#score()");
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    let before = runs(&world, &dynamics, &session);
    click(&dynamics, &mut session);
    let after = runs(&world, &dynamics, &session);
    assert_eq!(before, after);
    assert_eq!(after.len(), 1);
}

#[test]
fn an_event_while_the_drawing_fails_keeps_the_last_picture() {
    // A click raises a score beside the clock, which it leaves running.
    let lib = TIMER_LIB
        .replace(
            "(state: \"running\", next: 10s)",
            "(state: \"running\", next: 10s, score: 0)",
        )
        .replace(
            "{ (state: \"over\") } else { now }",
            "{ (state: \"over\") } else if now.state == \"running\" {\n  \
             (..now, score: now.score + 1)\n} else { now }",
        )
        .replace("#let draw(it, now) = ", "#let picture(now) = ")
        + "#let draw(it, now) = if now.left != none and now.left < 3s and now.left > 2s \
           { nothing } else { picture(now) }\n";
    let world = world(TIMER, &lib, "#timer()");
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    click(&dynamics, &mut session);
    play(&mut session, 0.0, 7.5);
    assert_eq!(text(&world, &dynamics, &session), "3");
    click(&dynamics, &mut session);
    assert_eq!(text(&world, &dynamics, &session), "3");
}

#[test]
fn clicks_after_the_time_is_up_and_after_a_skip_are_both_tried() {
    // `over` is reached by time, where a click starts the timer again, and
    // by a click, where more clicks show the answers one by one.
    let states = "[\"ready\", \"running\", \"over\", \"one\", \"two\", \"three\"]";
    let dynamic = TIMER.replace("[\"ready\", \"running\", \"over\"]", states);
    let lib = "\
#element timer(start: start = none) { kind: block }
#let init(it) = (state: \"ready\")
#let on(it, now, event) = if event.kind == \"start\" {
  (state: \"running\", next: 10s)
} else if event.kind == \"time\" { (state: \"over\") } else {
  let after = (running: \"over\", over: \"one\", one: \"two\", two: \"three\", three: \"three\")
  (state: after.at(now.state))
}
#let draw(it, now) = {
  label((0, 0))[#now.state]
  if now.state == \"three\" { shape(circle((0, 0), 9)) }
}
#let alt(it, now) = \"A timer\"
";
    let world = world(&dynamic, lib, "#timer()");
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    for state in ["running", "over", "one", "two", "three"] {
        click(&dynamics, &mut session);
        let view = view(&dynamics, &session);
        assert_eq!(view.problem, None);
        assert!(view.is(state), "{:?} is not {state}", view.states);
    }
}

#[test]
fn a_live_region_is_checked_at_values_an_element_has_at_one_time() {
    // The two always add up to 3, whatever the clicks.
    let lib = LIB
        .replace("points: 0)", "points: 0, todo: 3)")
        .replace(
            "#let on(it, now, event) = if",
            "#let both(now) = (..now, todo: 3 - now.points)\n\
             #let on(it, now, event) = both(if",
        )
        .replace("} else { now }", "} else { now })");
    let slide = "#score() <score>\n\n#live(reserve: (6cm, 2cm), \
                 bind: (p: <score>.points, t: <score>.todo), (p, t) => [\
                 #if p + t != 3 { nothing } else [Three]])";
    assert_eq!(errors(&world(SCORE, &lib, slide)), Vec::<String>::new());
}

/// A list of 2^40 items that shares its parts is walked in the time its
/// parts take (#491).
#[test]
fn a_list_that_shares_itself_on_a_slide_is_walked_once() {
    let doubled = "#let a = (a, a)\n".repeat(40);
    let lib = format!("{LIB}#element notes(items: any) {{ kind: block }}\n");
    let slide = "#notes(items: a)\n\n#slider(\"v\", min: 0, max: 2, value: 1) <v>\n\n\
                 #score(bind: (points: <v>.value))";
    let mut world = world(SCORE, &lib, slide);
    let main = format!("#let a = ([x],)\n{doubled}#slide[\n{slide}\n]\n");
    world.set_source("main.fol", &main).unwrap();
    let start = std::time::Instant::now();
    let found = folio::evaluate(&world, None).unwrap();
    assert!(found.is_some(), "the document evaluates");
    assert!(start.elapsed() < std::time::Duration::from_secs(20));
}

/// A count of clicks in a line, which its package's `text` words.
const COUNT: &str = "[dynamic.count]\nstates = [\"counting\", \"won\"]\ninit = \"init\"\n\
                     on = \"on\"\ntext = \"words\"\n";
const COUNT_LIB: &str = "\
#element count(target: int = 3) { kind: inline }
#let init(it) = (state: \"counting\", points: 0)
#let on(it, now, event) = if event.kind == \"click\" {
  let points = now.points + 1
  (state: if points >= it.target { \"won\" } else { \"counting\" }, points: points)
} else { now }
#let words(it, now) = if now.state == \"won\" { \"all done\" } else { str(now.points) + \" points\" }
";

#[test]
fn a_text_in_a_line_changes_in_its_place() {
    let world = world(COUNT, COUNT_LIB, "So far #count() scored.");
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    let shown =
        |session: &Session| text(&world, &dynamics, session).replace(char::is_whitespace, "");
    assert_eq!(shown(&session), "Sofar0pointsscored.");
    // Its box holds the widest of its texts, and what follows stays put.
    let after = |session: &Session| {
        let runs = runs(&world, &dynamics, session);
        runs.iter().find(|(t, _)| t.contains("scored")).unwrap().1
    };
    let at = after(&session);
    click(&dynamics, &mut session);
    assert_eq!(shown(&session), "Sofar1pointsscored.");
    assert_eq!(view(&dynamics, &session).words.as_deref(), Some("1 points"));
    click(&dynamics, &mut session);
    click(&dynamics, &mut session);
    assert_eq!(shown(&session), "Sofaralldonescored.");
    assert_eq!(after(&session), at);
    assert_eq!(session.mirror()[0].words.as_deref(), Some("all done"));
}

#[test]
fn a_text_that_fails_keeps_the_state_before() {
    let lib = COUNT_LIB.replace("{ \"all done\" }", "{ 5 }");
    let found = errors(&world(COUNT, &lib, "#count()"));
    assert!(found[0].contains("an int is no text"), "{found:?}");
    // Met only live, the last text stays and the presenter is told.
    let lib = COUNT_LIB.replace(
        "str(now.points) + ",
        "if now.points > 90 { panic(\"too many\") } else { str(now.points) } + ",
    );
    let counting = COUNT.replace(", \"won\"", "");
    let world = world(&counting, &lib, "#count(target: 100)");
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    for _ in 0..95 {
        click(&dynamics, &mut session);
    }
    let now = view(&dynamics, &session);
    assert_eq!(now.words.as_deref(), Some("90 points"));
    assert!(now.problem.unwrap().contains("too many"));
    assert_eq!(text(&world, &dynamics, &session), "90\u{a0}points");
}

#[test]
fn what_an_element_with_a_text_declares_is_checked() {
    let first = |dynamic: &str, lib: &str| {
        let found = errors(&world(dynamic, lib, "Text."));
        found.first().cloned().unwrap_or_default()
    };
    let both = format!("{COUNT}draw = \"words\"\n");
    assert!(first(&both, COUNT_LIB).contains("so it has no drawing"));
    let block = COUNT_LIB.replace("kind: inline", "kind: block");
    assert!(first(COUNT, &block).contains("is inline and has no fields of content"));
    let content = COUNT_LIB.replace(
        "(target: int = 3)",
        "(target: int = 3, note: content = none)",
    );
    assert!(first(COUNT, &content).contains("is inline and has no fields of content"));
    // Nothing to put a later text in the place of.
    let empty = COUNT_LIB.replace("str(now.points) + \" points\"", "\"\"");
    let found = errors(&world(COUNT, &empty, "#count()"));
    assert!(
        found[0].contains("shows no text in the state it starts in"),
        "{found:?}"
    );
}

#[test]
fn a_text_of_several_words_stays_on_one_line() {
    // Whatever stands before it, its later text finds the first whole.
    let lib = COUNT_LIB.replace("\" points\"", "\" points so far in this long game\"");
    for words in 90..134 {
        let before = "i ".repeat(words);
        let world = world(COUNT, &lib, &format!("{before}#count(target: 1)"));
        let (dynamics, mut session) = live(&world);
        let laid = runs(&world, &dynamics, &session);
        assert!(laid.last().unwrap().0.starts_with('0'), "{words}: {laid:?}");
        click(&dynamics, &mut session);
        let shown = text(&world, &dynamics, &session);
        assert!(shown.contains("all done"), "{words}: {shown}");
    }
}

/// The warnings of the deck.
fn warnings(world: &World) -> Vec<String> {
    let variant = Name::new("slides").unwrap();
    let found = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    let found = found.diagnostics.iter().filter(|d| !d.is_error());
    found.map(|d| d.message.to_string()).collect()
}

#[test]
fn a_text_grows_in_the_middle_and_at_its_ends() {
    // The number after a word, before one and between two, and words that
    // are new altogether.
    for (words, shown) in [
        ("\"Score \" + str(now.points)", "Score10"),
        ("str(now.points) + \" points\"", "10points"),
        ("\"Now \" + str(now.points) + \" points\"", "Now10points"),
        (
            "if now.points > 0 { \"Now \" + str(now.points) + \" in all\" } else { \"Now in all\" }",
            "Now10inall",
        ),
    ] {
        let lib = COUNT_LIB.replace(
            "{ str(now.points) + \" points\" }",
            &format!("{{ {words} }}"),
        );
        let world = world(COUNT, &lib, "#count(target: 12)");
        let (dynamics, mut session) = live(&world);
        for _ in 0..10 {
            click(&dynamics, &mut session);
        }
        let now = text(&world, &dynamics, &session).replace(char::is_whitespace, "");
        assert_eq!(now, shown, "{words}");
    }
}

#[test]
fn a_later_text_in_another_font_is_a_warning() {
    let lib = COUNT_LIB.replace("\"all done\"", "\"\u{2200} done\"");
    let found = warnings(&world(COUNT, &lib, "#count()"));
    assert!(
        found
            .iter()
            .any(|w| w.contains("needs another font than `0 points`")),
        "{found:?}"
    );
    // A character that both texts have there does not change.
    let lib = COUNT_LIB
        .replace("\"all done\"", "\"\u{2200} 9 points\"")
        .replace("str(now.points) + ", "\"\u{2200} \" + str(now.points) + ");
    for lib in [&lib, COUNT_LIB] {
        let found = warnings(&world(COUNT, lib, "#count()"));
        assert!(!found.iter().any(|w| w.contains("font")), "{found:?}");
    }
}

#[test]
fn an_edit_gives_a_waiting_element_its_new_words() {
    let lib = COUNT_LIB.replace("str(now.points) + ", "str(it.target - now.points) + ");
    let mut world = world(COUNT, &lib, "#count(target: 5)");
    let (dynamics, mut session) = live(&world);
    click(&dynamics, &mut session);
    assert_eq!(view(&dynamics, &session).words.as_deref(), Some("4 points"));
    world
        .set_source("main.fol", "#slide[\n#count(target: 8)\n]\n")
        .unwrap();
    let (edited, _) = live(&world);
    let entries = edited.elements().iter().map(|d| d.entry());
    session.recompile(edited.slides(), entries, Some(0));
    assert_eq!(view(&edited, &session).words.as_deref(), Some("7 points"));
    assert_eq!(text(&world, &edited, &session), "7\u{a0}points");
}

/// The score's package with a hint that stands beside it.
fn hinted(rules: &str, slide: &str) -> World {
    let lib = format!("{LIB}#element hint() {{\n  kind: block\n}}\n");
    let mut world = world(SCORE, &lib, slide);
    world
        .set_source("deck.fsty", &format!("{STYLE}{rules}"))
        .unwrap();
    world
}

/// The fill of the glyph runs of the slide's page as laid out and as the
/// session has it.
fn painted(world: &World, dynamics: &Dynamics, session: &Session) -> Fragment {
    let variant = Name::new("slides").unwrap();
    let slide = folio::live::slide(world, Some(&variant), 0)
        .unwrap()
        .unwrap();
    let page = &slide.at(1).pages[0];
    let painted = dynamics
        .paint(world, page, 0, 1, |id| session.runtime().view(id))
        .unwrap();
    painted.map_or_else(|| page.fragment.clone(), |page| page.fragment)
}

/// The text of a fragment in a colour.
fn in_colour(fragment: &Fragment, colour: folio_component::Color) -> String {
    let mut out = String::new();
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(inner) => out.push_str(&in_colour(inner, colour)),
            FragmentItem::Text(run) if run.fill == folio_component::Paint::Solid(colour) => {
                out.push_str(&run.text);
            }
            _ => {}
        }
    }
    out
}

/// A state of a package's element restyles what stands beside it (D-1712-1,
/// #1712), and only in that state.
#[test]
fn a_package_s_state_restyles_its_neighbour() {
    let red = folio_component::Color::rgb(0xd6, 0x27, 0x28);
    let world = hinted(
        "score:won + hint { color: #d62728; }\n",
        "#score(target: 2)\n\n#hint[Well done]\n\n#hint[Another]",
    );
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    let before = runs(&world, &dynamics, &session);
    let lit = |session: &Session| in_colour(&painted(&world, &dynamics, session), red);
    assert_eq!(lit(&session), "");
    click(&dynamics, &mut session);
    assert_eq!(lit(&session), "");
    click(&dynamics, &mut session);
    assert!(view(&dynamics, &session).is("won"));
    assert_eq!(lit(&session), "Well done");
    // Nothing but the score's own text moved.
    let after = runs(&world, &dynamics, &session);
    assert_eq!(before[before.len() - 2..], after[after.len() - 2..]);
}

/// What `visibility: hidden` hides keeps its space until a state shows it,
/// and a state hides what it names, with nothing moving.
#[test]
fn a_state_shows_and_hides_text_in_its_place() {
    let world = hinted(
        "hint.end { visibility: hidden; }\n\
         score:won + hint.end { visibility: visible; }\n\
         slide:has(score:won) hint.start { visibility: hidden; }\n",
        "#score(target: 1)\n\n#hint(class: \"end\")[Well *done*]\n\n\
         #hint(class: \"start\")[Keep going]\n\n#hint[The end]",
    );
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    let before = text(&world, &dynamics, &session);
    assert!(before.contains("Keep going"), "{before}");
    assert!(!before.contains("Well"), "{before}");
    assert!(!before.contains("done"), "{before}");
    let end = |session: &Session| runs(&world, &dynamics, session).last().cloned();
    let last = end(&session);
    click(&dynamics, &mut session);
    let after = text(&world, &dynamics, &session);
    assert!(after.contains("Well done"), "{after}");
    assert!(!after.contains("Keep going"), "{after}");
    assert_eq!(end(&session), last);
}

/// An element in a line shows its words in the state `static-state` names,
/// on one line, in PDF and Word.
#[test]
fn a_text_in_a_line_shows_its_static_state() {
    let slide = "#outline(target: heading)\n\n= Result #count()\n\nSo far #count() scored.";
    let mut world = world(COUNT, COUNT_LIB, slide);
    let manifest = MANIFEST.replace("[\"pdf\"]", "[\"pdf\", \"docx\"]");
    world.set_manifest(&manifest).unwrap();
    let variant = Name::new("slides").unwrap();
    let texts = |world: &World| {
        [Target::Pdf, Target::Docx].map(|target| {
            let compiled = folio::compile(world, target, Some(&variant)).unwrap();
            assert!(
                !compiled.diagnostics.iter().any(|d| d.is_error()),
                "{:?}",
                compiled.diagnostics
            );
            let output = compiled.output.expect("an output");
            let text = match target {
                Target::Pdf => folio_pdf::extract_text(&output).unwrap().pages.join(" "),
                _ => format!("{:?}", folio_ooxml::extract::extract_text(&output).unwrap()),
            };
            text.replace("\\u{a0}", " ").replace('\u{a0}', " ")
        })
    };
    for text in texts(&world) {
        assert_eq!(text.matches("0 points").count(), 3, "{text}");
    }
    let style = format!(
        "{STYLE}\ncount {{ static-state: won; }}\nrender count {{ body: \"<\" slot() \">\"; }}\n"
    );
    world.set_source("deck.fsty", &style).unwrap();
    for text in texts(&world) {
        assert_eq!(text.matches("all done").count(), 3, "{text}");
        assert!(text.contains("<all done>"), "{text}");
        assert!(!text.contains("0 points"), "{text}");
    }
}

/// What starts hidden reaches no file: not the PDF, nor the package of Word
/// or PowerPoint, in any form.
#[test]
fn hidden_text_is_in_no_file() {
    let mut world = hinted(
        "hint.end { visibility: hidden; }\nscore:won + hint.end { visibility: visible; }\n",
        "#score(target: 1)\n\n#hint(class: \"end\")[Zebra]\n\n#hint[Giraffe]",
    );
    let manifest = MANIFEST.replace("[\"pdf\"]", "[\"pdf\", \"docx\", \"pptx\"]");
    world.set_manifest(&manifest).unwrap();
    let variant = Name::new("slides").unwrap();
    let place = |world: &World| {
        let pages = folio::pages(world, Target::Pdf, Some(&variant)).unwrap();
        let page = &pages.unwrap().pages[0];
        fn find(fragment: &Fragment, at: Point) -> Option<Point> {
            fragment.items.iter().find_map(|(pos, item)| {
                let at = Point::new(at.x + pos.x, at.y + pos.y);
                match item {
                    FragmentItem::Group(inner) => find(inner, at),
                    FragmentItem::Text(run) if run.text.contains("Giraffe") => Some(at),
                    _ => None,
                }
            })
        }
        find(&page.fragment, Point::default()).unwrap()
    };
    let hidden = place(&world);
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        let compiled = folio::compile(&world, target, Some(&variant)).unwrap();
        let output = compiled.output.expect("an output");
        let text = match target {
            Target::Pdf => folio_pdf::extract_text(&output).unwrap().pages.join(" "),
            _ => format!("{:?}", folio_ooxml::extract::extract_text(&output).unwrap()),
        };
        assert!(text.contains("Giraffe"), "{target:?}: {text}");
        assert!(!text.contains("Zebra"), "{target:?}: {text}");
    }
    // Its space is kept.
    world.set_source("deck.fsty", STYLE).unwrap();
    assert_eq!(place(&world), hidden);
}

/// No rule on a state shows what the variant leaves out: it is on no page
/// the live view can paint, and `display` in such a rule is an error.
#[test]
fn a_state_shows_nothing_the_variant_hides() {
    let world = hinted(
        "hint.end { display: none; }\n\
         score:won + hint.end { visibility: visible; display: block; }\n",
        "#score(target: 1)\n\n#hint(class: \"end\")[Zebra]\n\n\
         #in-variant(\"other\")[Lion]\n\n#hint[Giraffe]",
    );
    let found = errors(&world);
    assert!(
        found
            .iter()
            .any(|e| e.contains("`display` affects layout, so it cannot be set in a state rule")),
        "{found:?}"
    );
    let variant = Name::new("slides").unwrap();
    let slide = folio::live::slide(&world, Some(&variant), 0)
        .unwrap()
        .unwrap();
    let (dynamics, mut session) = live(&world);
    click(&dynamics, &mut session);
    let shown = text(&world, &dynamics, &session);
    for text in [shown, format!("{:?}", slide.at(1).pages[0])] {
        assert!(text.contains("Giraffe"));
        assert!(!text.contains("Zebra") && !text.contains("Lion"), "{text}");
    }
}

/// `visibility` hides no element that runs, and no step rule sets it.
#[test]
fn visibility_is_refused_where_it_cannot_work() {
    let variant = Name::new("slides").unwrap();
    let errors_of = |rules: &str| {
        let mut world = hinted(rules, "#hint[#score(target: 1)]\n\n#hint[*Bold*]");
        let manifest = MANIFEST.replace("[\"pdf\"]", "[\"live\"]");
        world.set_manifest(&manifest).unwrap();
        let found = folio::check(&world, Target::Live, Some(&variant)).unwrap();
        let errors = found.diagnostics.into_iter().filter(|d| d.is_error());
        errors.map(|d| d.message.to_string()).collect::<Vec<_>>()
    };
    let ran = "`visibility: hidden` hides this `quiz.score`, which would still run";
    let runs = "this hides a `quiz.score`, which would still run while it is hidden";
    let step = "`visibility` cannot be set in a `:step` rule";
    for (rules, expected) in [
        ("hint { visibility: hidden; }\n", &[ran][..]),
        ("hint:has(score:won) { visibility: hidden; }\n", &[runs]),
        ("score:won { visibility: hidden; }\n", &[runs]),
        ("hint:step(1) { visibility: hidden; }\n", &[step]),
        ("hint:has(score:won) + hint { visibility: hidden; }\n", &[]),
    ] {
        assert_eq!(errors_of(rules), expected, "{rules}");
    }
}

/// A drawing that a state restyles keeps what the step hides hidden, a
/// primitive as well as a label after a pause.
#[test]
fn a_restyled_drawing_shows_no_later_step() {
    let world = hinted(
        "slide:has(score:won) shape.now { fill: #d62728; }\n",
        "#score(target: 1)\n\n#draw[\n  #shape(rect((0, 0), (1, 1)), class: \"now\")\n  \
         #only(\"2\")[#label((2, 0))[Later]]\n  #arrow((3, 0), (5, 0), label: [Now #pause Then])\n]",
    );
    assert_eq!(errors(&world), Vec::<String>::new());
    // A run keeps its text where a step leaves out some of its glyphs.
    fn glyphs(fragment: &Fragment) -> usize {
        let of = |item: &FragmentItem| match item {
            FragmentItem::Group(inner) => glyphs(inner),
            FragmentItem::Text(run) => run.glyphs.len(),
            _ => 0,
        };
        fragment.items.iter().map(|(_, item)| of(item)).sum()
    }
    let (dynamics, mut session) = live(&world);
    let laid = painted(&world, &dynamics, &session);
    click(&dynamics, &mut session);
    let after = painted(&world, &dynamics, &session);
    // The shape is red: the drawing was drawn again.
    let red = format!("{:?}", folio_component::Color::rgb(0xd6, 0x27, 0x28));
    assert!(!format!("{laid:?}").contains(&red));
    assert!(format!("{after:?}").contains(&red), "{after:?}");
    // The score's text has as many glyphs before and after the click.
    assert_eq!(glyphs(&laid), glyphs(&after));
    let shown = text(&world, &dynamics, &session);
    assert!(shown.contains("Now"), "{shown}");
    assert!(!shown.contains("Later"), "{shown}");
}

/// The states of a package's element restyle the primitives it draws and
/// those of another drawing, each by a rule on the primitive alone, two of
/// one drawing at once.
#[test]
fn a_state_restyles_primitives_alone() {
    let red = folio_component::Color::rgb(0xd6, 0x27, 0x28);
    let blue = folio_component::Color::rgb(0x1f, 0x77, 0xb4);
    let lib = LIB.replace(
        "#let draw(it, now) = label",
        "#let draw(it, now) = shape(rect((0, 0), (1, 1)), class: \"own\") + label",
    );
    let mut world = world(
        SCORE,
        &lib,
        "#score(target: 1)\n\n#draw[\n  #shape(rect((0, 0), (1, 1)), class: \"a\")\n  \
         #shape(rect((2, 0), (3, 1)), class: \"b\")\n]",
    );
    let count = |fragment: &Fragment, colour: folio_component::Color| {
        let fill = format!("fill: Some(Solid({colour:?}))");
        format!("{fragment:?}").matches(&fill).count()
    };
    for (rules, reds, blues) in [
        (
            "slide:has(score:won) shape.a { fill: #d62728; }\n\
          slide:has(score:won) shape.b { fill: #1f77b4; }\n",
            1,
            1,
        ),
        ("score:won shape.own { fill: #d62728; }\n", 1, 0),
        ("slide:has(score:won) shape { fill: #1f77b4; }\n", 0, 3),
    ] {
        let sheet = format!("{STYLE}{rules}");
        world.set_source("deck.fsty", &sheet).unwrap();
        assert_eq!(errors(&world), Vec::<String>::new());
        let (dynamics, mut session) = live(&world);
        click(&dynamics, &mut session);
        let after = painted(&world, &dynamics, &session);
        assert_eq!(
            (count(&after, red), count(&after, blue)),
            (reds, blues),
            "{rules}"
        );
    }
}

/// The drawing a template draws of an element keeps its own look when a
/// state restyles the element.
#[test]
fn a_restyled_element_keeps_its_template_s_drawing() {
    let green = folio_component::Color::rgb(0x2c, 0xa0, 0x2c);
    let badge = folio_component::Color::rgb(0xd6, 0x27, 0x28);
    let world = hinted(
        "hint { template: badged; }\n\
         render hint as badged { body: shape(rect((0, 0), (1, 1)), class: \"badge\") slot(body); }\n\
         hint shape.badge { fill: #d62728; }\n\
         score:won + hint { color: #2ca02c; }\n",
        "#score(target: 1)\n\n#hint[Well done]",
    );
    assert_eq!(errors(&world), Vec::<String>::new());
    let (dynamics, mut session) = live(&world);
    let fill = format!("fill: Some(Solid({badge:?}))");
    let before = painted(&world, &dynamics, &session);
    assert!(format!("{before:?}").contains(&fill), "{before:?}");
    click(&dynamics, &mut session);
    let after = painted(&world, &dynamics, &session);
    assert_eq!(in_colour(&after, green), "Well done");
    assert!(format!("{after:?}").contains(&fill), "{after:?}");
}

/// A state restyles nothing in a live region, and a build says so.
#[test]
fn a_state_rule_on_a_live_region_s_content_is_warned_of() {
    let variant = Name::new("slides").unwrap();
    let warnings = |rules: &str| {
        let mut world = hinted(
            rules,
            "#score(target: 1)\n\n#hint[Well done]\n\n#live(samples: (), () => [#hint[Inside]])",
        );
        let manifest = MANIFEST.replace("[\"pdf\"]", "[\"live\"]");
        world.set_manifest(&manifest).unwrap();
        let found = folio::check(&world, Target::Live, Some(&variant)).unwrap();
        let of = found.diagnostics.into_iter();
        of.map(|d| d.message.to_string())
            .filter(|m| !m.contains("is not locked"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        warnings("score:won + hint { color: #d62728; }\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        warnings("slide:has(score:won) hint { color: #d62728; }\n"),
        ["this rule matches content of a live region, which a state does not restyle"]
    );
}

/// The text of the PDF build's pages, by page.
fn printed(world: &World) -> Vec<String> {
    let variant = Name::new("slides").unwrap();
    let pages = folio::deck_pages(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    let pages = pages.pages.iter();
    pages
        .map(|page| {
            let black = folio_component::Color::rgb(0, 0, 0);
            let red = folio_component::Color::rgb(0xd6, 0x27, 0x28);
            let (black, red) = (
                in_colour(&page.fragment, black),
                in_colour(&page.fragment, red),
            );
            format!("{black}|{red}")
        })
        .collect()
}

/// A PDF shows a package's element, and all its states restyle, in the state
/// it starts in, or in the one `static-state` names (SPEC §10.5).
#[test]
fn a_pdf_shows_the_static_state() {
    let slide = "#score(target: 2)\n\n#hint(class: \"end\")[Well done]\n\n\
                 #hint(class: \"start\")[Keep going]\n\n#hint[The end]";
    let rules = "hint.end { visibility: hidden; }\n\
                 score:won + hint.end { visibility: visible; color: #d62728; }\n\
                 slide:has(score:won) hint.start { visibility: hidden; }\n\
                 slide:has(score:counting) hint.start { color: #d62728; }\n";
    let first = hinted(rules, slide);
    assert_eq!(errors(&first), Vec::<String>::new());
    assert_eq!(printed(&first), ["0 pointsThe end|Keep going"]);
    let won = hinted(&format!("{rules}score {{ static-state: won; }}\n"), slide);
    assert_eq!(errors(&won), Vec::<String>::new());
    assert_eq!(printed(&won), ["2 pointsThe end|Well done"]);
    // What the state does not show is in no part of the file.
    let variant = Name::new("slides").unwrap();
    let leaks = folio::check_leaks(&won, Target::Pdf, Some(&variant), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:?}");
    // A live build begins in the first state all the same.
    let (dynamics, session) = live(&won);
    let shown = text(&won, &dynamics, &session);
    assert!(shown.contains("0 points") && shown.contains("Keep going"));
    assert!(!shown.contains("Well done"), "{shown}");
}

/// A step's rules and the static state's hold together.
#[test]
fn a_static_state_holds_on_every_step() {
    let world = hinted(
        "score { static-state: won; }\n\
         score:won + hint { color: #d62728; }\n\
         hint:step(2) { background: #eeeeee; }\n",
        "#score(target: 1)\n\n#hint[Well done]\n\n#pause\n\n#hint[More]",
    );
    assert_eq!(errors(&world), Vec::<String>::new());
    assert_eq!(
        printed(&world),
        ["1 points|Well done", "1 pointsMore|Well done"]
    );
}

/// `static-state` names a state its element declares and a build can reach.
#[test]
fn a_static_state_is_checked_at_its_declaration() {
    let found = |rules: &str, slide: &str| {
        let world = hinted(rules, slide);
        let variant = Name::new("slides").unwrap();
        let found = folio::check(&world, Target::Pdf, Some(&variant)).unwrap();
        let of = found.diagnostics.into_iter();
        of.filter(|d| !d.message.contains("is not locked"))
            .map(|d| {
                assert!(!d.span.is_detached());
                let hints: Vec<_> = d.hints.iter().map(ToString::to_string).collect();
                format!("{}; {}", d.message, hints.join("; "))
            })
            .collect::<Vec<_>>()
    };
    let score = "#score(target: 1)";
    assert_eq!(
        found("score { static-state: lost; }\n", score),
        ["`quiz.score` has no state `lost`; its states are `counting`, `won`"]
    );
    assert_eq!(
        found("score { static-state: paused; }\n", score),
        ["`quiz.score` has no state `paused`; its states are `counting`, `won`"]
    );
    assert_eq!(
        found(
            "hint { static-state: won; }\n",
            "#score(target: 1)\n\n#hint[Well done]"
        ),
        [
            "`quiz.hint` has no states, so `static-state` does nothing on it; \
          set it on the element whose state changes"
        ]
    );
}
