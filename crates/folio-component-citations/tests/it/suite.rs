//! The citations component runs the component conformance suite (SPEC
//! §3.5, §14.2): deterministic builds on every target, and builds that
//! give the same output after edits and their reverts.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component_citations::Citations;
use host::FolioHost;

pub(super) const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[components]
citations = {}

[variants.notes]
targets = ["pdf", "docx", "pptx", "live"]
"#;

/// Notes that cite two works and list them.
pub(super) const NOTES: &str = r#"#doc(title: [Further reading])

= Reading

Newton set out his laws of motion in the _Principia_ #cite(<newton>).
Einstein's paper on moving bodies #cite(<einstein>) came two centuries
later, and builds on Newton #cite(<newton>).

= References

#bibliography("refs.bib")
"#;

const BIB: &str = r#"@book{newton,
  author = {Newton, Isaac},
  title = {Philosophiae Naturalis Principia Mathematica},
  year = {1687},
  publisher = {Royal Society},
}

@article{einstein,
  author = {Einstein, Albert},
  title = {Zur Elektrodynamik bewegter K{\"o}rper},
  journal = {Annalen der Physik},
  year = {1905},
  volume = {17},
  pages = {891--921},
}
"#;

#[test]
fn citations_pass_the_conformance_suite() {
    Suite::new(Citations::new)
        .sample(
            Sample::new("notes", MANIFEST)
                .file("styles/main.fsty", "doc { citation-style: \"apa\"; }\n")
                .file("refs.bib", BIB)
                .file("main.fol", NOTES),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
