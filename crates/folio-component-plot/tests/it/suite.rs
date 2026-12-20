//! The plot component runs the component conformance suite (SPEC §3.5,
//! §14.2): deterministic builds and calls, every element on every target,
//! and drawings that run again only when what they read changes.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component_plot::Plot;
use host::FolioHost;

pub(super) const MANIFEST: &str = r#"
[components]
units = {}
plot = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[variants.notes]
targets = ["pdf", "docx", "pptx", "live"]
"#;

/// Gridlines shown, so that every element of the component is drawn.
pub(super) const STYLES: &str =
    "plot gridline { display: block; }\nseries.answer { stroke: 1pt #c0392b; }\n";

/// A function series, and a data series with error bars and a line
/// fitted to it, on titled axes.
pub(super) const NOTES: &str = r#"#doc(title: [Motion])

The speed of a falling ball rises steadily.

#plot(x: (0, 4, "t", "s"), y: (0, 20, "v", "m s^-1"), alt: "Speed against time.")[
  #series(data: ((t: 0, v: 0.1, e: 0.4), (t: 1, v: 4.8, e: 0.5), (t: 2, v: 9.9, e: 0.4), (t: 3, v: 14.6, e: 0.6)), x: "t", y: "v", errors: "e", class: "measured", name: "Measured")
  #fit(of: "measured", model: "linear")
  #series(fn: t => 4.9 * t, domain: (0, 4), class: "answer")
]

After the plot.
"#;

#[test]
fn plot_passes_the_conformance_suite() {
    Suite::new(Plot::new)
        .sample(
            Sample::new("motion", MANIFEST)
                .file("styles/main.fsty", STYLES)
                .file("main.fol", NOTES),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
