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
