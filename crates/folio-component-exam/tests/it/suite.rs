//! The exam component runs the component conformance suite (SPEC §3.5,
//! §14.2): deterministic builds and calls, every element on every target,
//! and calls that run again only when what they read changes.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Probe, Sample, Suite};
use folio_component_exam::Exam;
use host::FolioHost;

/// A paper and its mark scheme in a numbering group, with every element
/// of the component, the mark-scheme table and the total marks.
pub(super) const MANIFEST: &str = r#"
[components]
exam = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[variants.exam]
targets = ["pdf", "docx", "pptx", "live"]

[variants.markscheme]
targets = ["pdf", "docx", "pptx", "live"]

[numbering-groups.paper]
variants = ["exam", "markscheme"]
shared-counters = ["question", "part"]
"#;

pub(super) const STYLES: &str =
    "@variant markscheme { question.table { template: markscheme-table; } }\n";

/// `first` is a part's marks, which the lints, the aggregate and the
/// computed totals read; `code` is a mark's code, which none of them
/// reads.
pub(super) const PAPER: &str = r#"#doc(title: [Forces])

#let first = 2
#let code = "M1"

Total: #exam.total-marks() marks.

#question[
  A ball is thrown upwards.
  #part(marks: first)[
    Calculate the greatest height.
    #answer(lines: 3)[The height is 7.3 m. #mark(code: code) #mark("A1")]
  ]
  #part(marks: 1)[
    State the time of flight.
    #answer(lines: 2)[2.4 s. #markscheme-note[Accept 2.5 s.]]
  ]
]

#question(marks: 3, class: "table")[
  A trolley is pushed.
  #part(marks: 3)[
    Find the force. #answer(lines: 2)[0.75 N. #mark("B1")]
  ]
]
"#;

/// A project without variants.
const PLAIN_MANIFEST: &str = r#"
[components]
exam = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
"#;

const PLAIN: &str = r#"#doc(title: [Notes])

#question(marks: 1)[State Newton's third law. #answer[Equal and opposite forces.]]
"#;

#[test]
fn the_exam_passes_the_conformance_suite() {
    Suite::new(Exam::new)
        .sample(
            Sample::new("paper", MANIFEST)
                .file("styles/main.fsty", STYLES)
                .file("main.fol", PAPER)
                .probe(Probe::unread(
                    "main.fol",
                    "#let code = \"M1\"",
                    "#let code = \"B1\"",
                ))
                .probe(Probe::read("main.fol", "#let first = 2", "#let first = 4")),
        )
        .sample(Sample::new("plain", PLAIN_MANIFEST).file("main.fol", PLAIN))
        .run(&mut FolioHost::new())
        .assert_passed();
}
