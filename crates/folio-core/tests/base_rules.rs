//! The base stylesheet compiled ahead of time (#438): `base_rules.rs` is
//! what compiling `base.fsty` gives, the sheet compiles without
//! diagnostics, and every build's cascade starts with those rules.
//! `FOLIO_BLESS=1 cargo test -p folio-core --test base_rules` writes
//! `base_rules.rs` again after `base.fsty` changes.

mod support;

use std::path::Path;

use folio_component::Target;
use folio_core::db::Build;
use folio_core::diag::Reported;
use folio_core::eval::Limits;
use folio_core::style::{Origin, Properties, base_from_source, cascade, rust_of_rules};

#[test]
fn base_rules_are_compiled_from_base_fsty() {
    let (db, project) = support::project("Text.\n", Limits::default());
    let rules = base_from_source(&db, project);
    let reported: Vec<String> = base_from_source::accumulated::<Reported>(&db, project)
        .into_iter()
        .map(|r| r.0.message.to_string())
        .collect();
    assert!(reported.is_empty(), "base.fsty reports {reported:?}");

    let props = Properties::new(None, std::iter::empty());
    let code = rust_of_rules(rules, &props);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/style/base_rules.rs");
    if std::env::var_os("FOLIO_BLESS").is_some() {
        std::fs::write(&file, &code).unwrap();
        return;
    }
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        code,
        "base_rules.rs is out of date: run `FOLIO_BLESS=1 cargo test -p folio-core --test base_rules`"
    );

    // A build's cascade takes exactly those rules at the base origin,
    // sources aside.
    let shape = |r: &folio_core::style::Rule| {
        let decls: Vec<String> = r
            .declarations
            .iter()
            .map(|d| format!("{:?} {:?}", d.prop, d.value))
            .collect();
        format!("{:?} {:?} {decls:?}", r.priority, r.selector)
    };
    let build = Build::new(&db, project, Target::Pdf, None);
    let mut base: Vec<String> = cascade(&db, build)
        .rules
        .iter()
        .filter(|r| r.priority.origin == Origin::Base)
        .map(shape)
        .collect();
    let mut expected: Vec<String> = rules.iter().map(shape).collect();
    base.sort();
    expected.sort();
    assert_eq!(base, expected);
}
