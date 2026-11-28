//! The default stylesheets of the first-party components compiled ahead of
//! time (#438): `component_rules.rs` is what compiling their text gives,
//! the sheets compile without diagnostics and hold nothing that cannot be
//! compiled so, and a build's cascade holds their rules at the components'
//! origin, in the blocks that apply to it. The list of components here is
//! the first-party one (`folio::WorldBuilder::first_party`); the test
//! `first_party_sheets_are_precompiled` of `folio` checks that they agree.
//! `FOLIO_BLESS=1 cargo test -p folio-core --test component_rules` writes
//! `component_rules.rs` again after a sheet changes.

mod support;

use std::path::Path;

use folio_component::{Name, Registry, Target};
use folio_core::db::Build;
use folio_core::diag::Reported;
use folio_core::eval::Limits;
use folio_core::style::{
    Origin, Properties, Rule, cascade, component_sheets_from_source, rust_of_component_sheets,
};

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register(folio_component_exam::Exam::new())
        .unwrap();
    registry
}

/// A rule as the cascade compares it, sources aside.
fn shape(rule: &Rule) -> String {
    let decls: Vec<String> = rule
        .declarations
        .iter()
        .map(|d| format!("{:?} {:?}", d.prop, d.value))
        .collect();
    format!("{:?} {:?} {decls:?}", rule.priority, rule.selector)
}

#[test]
fn component_rules_are_compiled_from_the_sheets() {
    let (db, project) = support::project_with("Text.\n", Limits::default(), registry());
    let sheets = component_sheets_from_source(&db, project);
    let reported: Vec<String> = component_sheets_from_source::accumulated::<Reported>(&db, project)
        .into_iter()
        .map(|r| r.0.message.to_string())
        .collect();
    assert!(
        reported.is_empty(),
        "the default sheets report {reported:?}"
    );
    assert!(
        !sheets.is_empty(),
        "a first-party component has a default sheet"
    );

    let host = folio_core::db::component_host(&db, project).as_ref();
    let props = Properties::new(host, std::iter::empty());
    let code = rust_of_component_sheets(sheets, &props);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/style/component_rules.rs");
    if std::env::var_os("FOLIO_BLESS").is_some() {
        // Code that does not compile would stop this test from building.
        assert!(
            !code.contains("unsupported("),
            "a default sheet holds a value `rust_of_component_sheets` cannot write yet:\n{code}"
        );
        std::fs::write(&file, &code).unwrap();
        // The cascade below still holds the rules this binary was built
        // with; the next run without FOLIO_BLESS checks the new ones.
        return;
    }
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        code,
        "component_rules.rs is out of date: run \
         `FOLIO_BLESS=1 cargo test -p folio-core --test component_rules`"
    );

    // A build's cascade takes exactly the rules in blocks that apply to it,
    // their order following the base sheet's.
    for variant in [None, Some("markscheme"), Some("other")] {
        for target in [Target::Pdf, Target::Docx] {
            let variant = variant.map(|v| Name::new(v).unwrap());
            let build = Build::new(&db, project, target, variant.clone());
            let cascade = cascade(&db, build);
            let mut got: Vec<String> = cascade
                .rules
                .iter()
                .filter(|r| r.priority.origin == Origin::ComponentDefault)
                .map(shape)
                .collect();
            let offset = cascade
                .rules
                .iter()
                .filter(|r| r.priority.origin == Origin::Base)
                .map(|r| r.priority.order)
                .max()
                .unwrap_or(0);
            let applies = |kind: &str, names: &[ecow::EcoString]| match kind {
                "variant" => variant
                    .as_ref()
                    .is_some_and(|v| names.iter().any(|n| n == v.as_str())),
                "target" => names.iter().any(|n| Target::from_name(n) == Some(target)),
                _ => false,
            };
            let mut expected: Vec<String> = Vec::new();
            let mut sheet_offset = offset;
            for sheet in sheets {
                for (blocks, rule) in &sheet.rules {
                    if blocks.iter().all(|(kind, names)| applies(kind, names)) {
                        let mut rule = rule.clone();
                        rule.priority.order += sheet_offset;
                        expected.push(shape(&rule));
                    }
                }
                sheet_offset += sheet.items;
            }
            got.sort();
            expected.sort();
            assert_eq!(got, expected, "{variant:?} {target:?}");
        }
    }
}
