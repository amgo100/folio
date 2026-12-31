//! The default stylesheets of the first-party components compiled ahead of
//! time (#438): `folio`'s `first_party_sheets.rs`, which `folio` hands to
//! the core when it registers them (#1558), is what compiling their text gives,
//! the sheets compile without diagnostics and hold nothing that cannot be
//! compiled so, and a build's cascade holds their rules at the components'
//! origin, in the blocks that apply to it. The list of components here is
//! the first-party one (`folio::WorldBuilder::first_party`); the test
//! `first_party_sheets_are_precompiled` of `folio` checks that they agree.
//! `FOLIO_BLESS=1 cargo test -p folio-core --test it component_rules::` writes
//! `first_party_sheets.rs` again after a sheet changes.

use crate::support;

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
        .register(folio_component_plot::Plot::new())
        .unwrap();
    registry
        .register(folio_component_inputs::Inputs::new())
        .unwrap();
    registry
        .register(folio_component_multicol::Multicol::new())
        .unwrap();
    registry
        .register(folio_component_media::Media::new())
        .unwrap();
    registry
        .register(folio_component_draw3d::Draw3d::new())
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
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../folio/src/first_party_sheets.rs");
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
        "folio's first_party_sheets.rs is out of date: run \
         `FOLIO_BLESS=1 cargo test -p folio-core --test it component_rules::`"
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
            let offset = folio_core::style::base_items();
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

/// A component with a default sheet, an element `item` and a property
/// `gap`. Its name is a
/// first-party one, so a project uses it without declaring it.
struct Sheeted(&'static str, &'static str);

impl folio_component::Component for Sheeted {
    fn manifest(&self) -> folio_component::ComponentManifest {
        folio_component::ComponentManifest::new(
            folio_component::ComponentName::new(self.0).unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> folio_component::Declarations {
        let mut declarations = folio_component::Declarations::new();
        declarations.elements = ecow::EcoVec::from([folio_component::ElementSchema::new(
            Name::new("item").unwrap(),
            folio_component::ElementKind::Block,
        )]);
        declarations.properties = ecow::EcoVec::from([folio_component::PropertyDecl::new(
            Name::new("gap").unwrap(),
            folio_component::PropertyType::Length,
            folio_component::Value::Length(folio_component::Abs::zero()),
        )]);
        declarations.stylesheet = Some(self.1.into());
        declarations
    }
}

/// What the host would reject, and what another component's presence
/// could change, is reported, so it is never compiled ahead of time.
#[test]
fn sheets_that_cannot_be_precompiled_are_reported() {
    for (sheet, expected) in [
        ("paragraph { indent: 1em;\n", "unclosed"),
        (
            "@target paper { paragraph { indent: 1em; } }\n",
            "unknown target",
        ),
        (
            "plot.item, paragraph { plot.gap: 1em; }\n",
            "a name of another component",
        ),
        ("$gap: 1em;\n", "a token"),
    ] {
        let mut registry = Registry::new();
        registry.register(Sheeted("exam", sheet)).unwrap();
        registry
            .register(Sheeted("plot", "paragraph { indent: 0pt; }\n"))
            .unwrap();
        let (db, project) = support::project_with("Text.\n", Limits::default(), registry);
        let _ = component_sheets_from_source(&db, project);
        let reported: Vec<String> =
            component_sheets_from_source::accumulated::<Reported>(&db, project)
                .into_iter()
                .map(|r| r.0.message.to_string())
                .collect();
        assert!(
            reported.iter().any(|m| m.contains(expected)),
            "{sheet:?}: {reported:?}"
        );
    }
}
