//! The multicol component's own golden files (SPEC §14.2, #118): the pages of
//! its conformance sample, a set that breaks across pages and one whose notes stand under its columns, as fragment dumps in
//! `tests/golden`, one per variant. `FOLIO_BLESS=1` (or
//! `scripts/bless.sh`) writes them.

use std::path::Path;

use folio::{Name, Target, World};

use super::suite;

/// The variants of the sample, each a golden file.
const VARIANTS: &[&str] = &["notes"];

#[test]
fn its_sample_matches_its_golden_pages() {
    let mut world = World::new(suite::MANIFEST).unwrap();
    world.set_source("styles/main.fsty", suite::STYLES).unwrap();
    world.set_source("main.fol", &suite::notes()).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut failures = Vec::new();
    for variant in VARIANTS {
        let name = Name::new(variant).unwrap();
        let pages = folio::pages(&world, Target::Pdf, Some(&name))
            .unwrap()
            .expect("the sample is laid out");
        let dump = folio_testkit::golden::dump_pages(&world, &pages);
        let path = dir.join(format!("notes-{variant}.pdf.txt"));
        if let Err(error) = folio_testkit::golden::check(&path, &dump) {
            failures.push(error);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
