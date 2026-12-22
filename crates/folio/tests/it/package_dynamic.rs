//! Elements of packages that change in a live presentation (SPEC §10.5,
//! D-1641-1), as a build sees them: what their functions may give, the
//! states a build tries, and the values they publish and bind. What they
//! do live is tested in `folio-testkit` (`live_packages`).

use folio::live::Dynamics;
use folio::{Diagnostic, Name, Target, World};
use folio_component::{Key, Value};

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
    let variant = Name::new("slides").unwrap();
    let dynamics = Dynamics::new(&world, Some(&variant), |i| {
        Ok(folio::live::slide(&world, Some(&variant), i)?.map(Into::into))
    })
    .unwrap();
    let mut session = dynamics.session();
    session.start();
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
