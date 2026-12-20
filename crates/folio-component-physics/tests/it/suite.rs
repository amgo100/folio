//! The physics component runs the component conformance suite (SPEC
//! §3.5, §14.2): deterministic builds on every target, and builds that
//! give the same output after edits and their reverts.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component_physics::Physics;
use host::FolioHost;

pub(super) const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[components]
physics = { version = "0" }

[variants.notes]
targets = ["pdf", "docx", "pptx", "live"]
"#;

/// Notes on light from stars, with constants and astronomical units.
pub(super) const NOTES: &str = r#"#doc(title: [Light from the stars])

= Photons

A photon's energy is $E = constant("h", show: "symbol") f$, where
#constant("h", show: "both", digits: 3) and $f$ is its frequency. Light
travels at #constant("c", digits: 3).

= Distances

Proxima Centauri is $qty(4.24, "ly")$ away, or $qty(1.30, "pc")$; the
Earth is $qty(1, "AU")$ from the Sun.
"#;

#[test]
fn physics_passes_the_conformance_suite() {
    Suite::new(Physics::new)
        .sample(
            Sample::new("notes", MANIFEST)
                .file("styles/main.fsty", "")
                .file("main.fol", NOTES),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
