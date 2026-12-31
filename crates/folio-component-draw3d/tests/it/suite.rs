//! The 3D drawing component runs the component conformance suite (SPEC
//! §3.5, §14.2): deterministic builds and calls, every element on every
//! target, and drawings that run again only when what they read changes.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::Value;
use folio_component::conformance::{Sample, Suite};
use folio_component_draw3d::Draw3d;
use host::FolioHost;

use super::live::drawing;

const MANIFEST: &str = r#"
[components]
draw3d = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[variants.slides]
targets = ["pdf", "docx", "pptx", "live"]
"#;

const LESSON: &str = r#"#doc(title: [Solids])

#slide[
  = Every element

  #draw3d(rotate: true, azimuth: 40deg, alt: "Solids on a table.")[
    #axes(x: 3, y: (-1, 3), z: 2, labels: ("a", "b", "c"))
    #cuboid((0, 0, 0), (1, 1, 1))
    #sphere((2, 2, 0.5), 0.5)
    #cylinder((2, 0, 0), (2, 0, 1), 0.4)
    #cone((0, 2, 0), (0, 2, 1), 0.4, class: "open")
    #face(((-1, -1, 0), (3, -1, 0), (3, 3, 0), (-1, 3, 0)))
    #vector((1, 1, 1), (1, 1, 2), label: [$F$])
    #curve(((0, 0, 1), (1, 0, 1), (1, 1, 2)), closed: true)
    #spot((2, 2, 1), label: [P])
  ]
]

#slide[
  = A surface

  #draw3d(alt: "A saddle.")[
    #surface((x, y) => x * y, x: (-1, 1), y: (-1, 1), squares: 4)
  ]
]
"#;

#[test]
fn draw3d_passes_the_conformance_suite() {
    Suite::new(Draw3d::new)
        .instance(drawing(&[("rotate", Value::Bool(true))]))
        .instance(drawing(&[]))
        .sample(
            Sample::new("solids", MANIFEST)
                .file("styles/main.fsty", ".open { fill: none; }\n")
                .file("main.fol", LESSON),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
