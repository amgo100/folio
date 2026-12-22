//! The multicol component runs the component conformance suite (SPEC
//! §3.5, §14.2): deterministic builds and calls, every target, and builds
//! that give the same output after edits and their reverts.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component_multicol::Multicol;
use host::FolioHost;

pub(super) const MANIFEST: &str = r#"
[components]
multicol = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[variants.notes]
targets = ["pdf", "docx", "pptx", "live"]
"#;

pub(super) const STYLES: &str = "page { page-size: A5; }\n\
                      .two { columns: 2; column-gap: 4mm; column-rule: 0.4pt solid; }\n\
                      .three { columns: 3; footnote-columns: per-column; }\n\
                      .two heading { column-span: all; }\n\
                      figure { placement: auto; min-height: 20mm; border: 0.4pt; }\n\
                      figure.page-area { float-area: page; }\n";

/// A two-column set long enough to break across pages, with a heading
/// that spans its columns, a figure floated in a column, one that spans the
/// page (`float-area: page`, D-1127-1) and a note, and a three-column set
/// whose notes stand under its columns.
pub(super) fn notes() -> String {
    let mut out = String::from(
        "#doc(title: [Columns])\n\n#element set() {\n  kind: block\n  body: blocks\n}\n\n\
         Before the sets.\n\n#set(class: \"two\")[\n",
    );
    for p in 0..12 {
        match p {
            3 => out.push_str("= Across the columns\n\n"),
            5 => out.push_str("#figure[][In a column.]\n\n"),
            8 => out.push_str("#figure(class: \"page-area\")[][Across the page.]\n\n"),
            _ => {}
        }
        out.push_str(&format!(
            "Paragraph {p} of the set, long enough to take a few lines of a narrow column \
             on a small page.\n\n"
        ));
    }
    out.push_str(
        "A note at the end.#footnote[At the foot of the page.]\n]\n\n\
         Between the sets.\n\n#set(class: \"three\")[\nOne.#footnote[Under its column.] \
         Two. Three. Four. Five. Six.\n]\n\nAfter the sets.\n",
    );
    out
}

#[test]
fn multicol_passes_the_conformance_suite() {
    Suite::new(Multicol::new)
        .sample(
            Sample::new("notes", MANIFEST)
                .file("styles/main.fsty", STYLES)
                .file("main.fol", notes()),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}
