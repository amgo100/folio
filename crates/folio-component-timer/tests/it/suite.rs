//! The timer component runs the component conformance suite (SPEC §3.5,
//! §14.2): deterministic builds and calls, its countdowns and timers on every target
//! with their static fallbacks, and builds that give the same output after
//! edits and their reverts.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component_timer::Timer;
use host::FolioHost;

pub(super) const MANIFEST: &str = r#"
[components]
timer = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[variants.slides]
targets = ["pdf", "docx", "pptx", "live"]
"#;

pub(super) const STYLES: &str = "countdown.quiet { color: #7a7a7a; }\n";

/// A lesson's task slide: a countdown started on a step, one started by
/// another, and one in text, with a countdown's warning time, and timers.
pub(super) const LESSON: &str = r#"#doc(title: [Projectiles])

#slide[
  = Task

  Work through the questions. #pause

  Time left: #countdown(5min, start: on-step(2), warn-at: 1min) <timer:task>

  #countdown(1min, start: (published: <timer:task>, value: "remaining"), class: "quiet")
]

#slide[
  = Plenary

  Discuss your answers: #countdown(90s, start: manual, pausable: false).
]

#slide[
  = Exit ticket

  #timer(6min, start: on-step(1), after: [Next: *question 3*])

  #timer(45s, done: "Hand it in")
]
"#;

#[test]
fn timer_passes_the_conformance_suite() {
    Suite::new(Timer::new)
        .sample(
            Sample::new("lesson", MANIFEST)
                .file("styles/main.fsty", STYLES)
                .file("main.fol", LESSON),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
