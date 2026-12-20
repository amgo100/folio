//! The inputs component runs the component conformance suite (SPEC §3.5,
//! §14.2): deterministic builds and calls, every control on every target
//! with its static fallback, and builds that give the same output after
//! edits and their reverts.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component::{Instance, Location, Name, QualifiedName, Scalar, Value};
use folio_component_inputs::Inputs;
use host::FolioHost;

pub(super) const MANIFEST: &str = r#"
[components]
units = {}
inputs = {}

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

/// An instance of a control with fields as a document gives them, which
/// the suite replays besides the one it makes from the schema.
fn control(element: &str, fields: &[(&str, Value)]) -> Instance {
    let name = |text: &str| Name::new(text).unwrap();
    let mut instance = Instance::new(
        QualifiedName::qualified(name("inputs"), name(element)),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    instance
}

#[test]
fn inputs_passes_the_conformance_suite() {
    let num = |v: f64| Value::Number(Scalar::new(v));
    let text = |t: &str| Value::Str(t.into());
    Suite::new(Inputs::new)
        .instance(control(
            "slider",
            &[
                ("name", text("angle")),
                ("min", num(10.)),
                ("max", num(80.)),
                ("step", num(1.)),
                ("value", num(45.)),
            ],
        ))
        .instance(control(
            "slider",
            &[("name", text("speed")), ("min", num(5.)), ("max", num(25.))],
        ))
        .instance(control(
            "stepper",
            &[
                ("name", text("n")),
                ("min", num(1.)),
                ("max", num(9.)),
                ("step", Value::Int(1)),
                ("disabled", Value::Bool(true)),
            ],
        ))
        .instance(control(
            "choice",
            &[
                ("name", text("planet")),
                (
                    "options",
                    Value::Array([text("Earth"), text("Mars")].into_iter().collect()),
                ),
                ("value", text("Mars")),
            ],
        ))
        .sample(
            Sample::new("lesson", MANIFEST)
                .file("styles/main.fsty", STYLES)
                .file("main.fol", LESSON),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
