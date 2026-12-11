//! The inputs component runs the component conformance suite (SPEC §3.5,
//! §14.2): deterministic builds and calls, every control on every target
//! with its static fallback, and builds that give the same output after
//! edits and their reverts.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component_inputs::Inputs;
use host::FolioHost;

pub(super) const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[variants.slides]
targets = ["pdf", "docx", "pptx", "live"]
"#;

pub(super) const STYLES: &str = "slider { color: #1f5fa8; }\n";

/// A simulation slide with every control, one group of them in a scope of
/// their own.
pub(super) const LESSON: &str = r#"#doc(title: [Projectiles])

#slide[
  = Launch

  #slider("angle", label: [Launch angle], min: 10, max: 80, step: 1, value: 45, unit: "deg")

  #stepper("n", label: [Balls], min: 1, max: 9)

  #toggle("air", label: [Air resistance], value: true)

  #choice("planet", label: [Planet], options: ("Earth", "Mars"))

  #button("again", label: [New sample]) <again>

  #inputs[#slider("speed", min: 5, max: 25, value: 12.5, unit: "m s^-1") #toggle("drag")]
]
"#;

#[test]
fn inputs_passes_the_conformance_suite() {
    Suite::new(Inputs::new)
        .sample(
            Sample::new("lesson", MANIFEST)
                .file("styles/main.fsty", STYLES)
                .file("main.fol", LESSON),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
