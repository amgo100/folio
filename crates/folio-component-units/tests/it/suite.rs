//! The units component runs the component conformance suite (SPEC §3.5,
//! §14.2): deterministic builds on every target, and builds that give the
//! same output after edits and their reverts, with compound units written
//! with powers and with a solidus.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component_units::Units;
use host::FolioHost;

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[components]
units = {}

[variants.notes]
targets = ["pdf", "docx", "pptx", "live"]

[variants.gcse]
targets = ["pdf", "docx", "pptx", "live"]
"#;

/// The `gcse` variant writes compound units with a solidus (D-1647-1).
const STYLES: &str = "@variant gcse { doc { unit-form: solidus; } }\n";

/// Notes on motion, with quantities in text and formulas.
const NOTES: &str = r#"#doc(title: [Falling])

= Acceleration

A ball falls at $qty(9.81, "m s^-2", pm: 0.02)$, measured in
$unit("m s^-2")$. Its mass is #qty(0.145, "kg", digits: 2), and the
Avogadro constant is #qty(6.02e23, "mol^-1"). Water holds
#qty(4200, "J kg^-1 K^-1").

$ v = qty(4.0, "m s^-1") + a t $
"#;

#[test]
fn units_passes_the_conformance_suite() {
    Suite::new(Units::new)
        .sample(
            Sample::new("notes", MANIFEST)
                .file("styles/main.fsty", STYLES)
                .file("main.fol", NOTES),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
