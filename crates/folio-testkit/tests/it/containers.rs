//! The prototype column container keeps the layout-container rules of the
//! conformance suite (SPEC §3.3, §3.5, #1147); the faulty one it can be
//! made as does not.

use folio_component::conformance::{Check, check_containers};
use folio_testkit::columns::Columns;

#[test]
fn the_prototype_column_container_keeps_the_container_rules() {
    check_containers(&Columns::new(false)).assert_passed();
}

#[test]
fn the_faulty_prototype_fails_the_container_rules() {
    let report = check_containers(&Columns::new(true));
    assert!(
        report
            .of(Check::Containers)
            .any(|f| f.message.contains("NoFit on a fresh region")),
        "{report:?}"
    );
}
