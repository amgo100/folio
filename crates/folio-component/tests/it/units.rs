//! The units extension point (SPEC §3.2, §8.1, D-1560-1): units, prefixes
//! and named constants a component adds to the unit registry, checked when
//! it registers.

use ecow::EcoVec;
use folio_component::{
    Component, ComponentManifest, ComponentName, ConstantDecl, Declarations, PhraseDecl,
    PrefixDecl, Registry, Target, UnitDecl, UnitWordsDecl,
};

/// A component of units, whose declarations a test sets.
struct Astronomy(Declarations);

impl Component for Astronomy {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("astronomy").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        self.0.clone()
    }
}

fn declarations() -> Declarations {
    let mut d = Declarations::new();
    d.units = EcoVec::from([
        UnitDecl::new("ly")
            .with_name("lightyear")
            .with_prefixed_names()
            .with_words(UnitWordsDecl::new("light-year")),
        UnitDecl::new("pc").with_words(UnitWordsDecl::new("parsec").with_polish([
            "parsek",
            "parseka",
            "parseki",
            "parseków",
            "parsek",
        ])),
    ]);
    d.prefixes = EcoVec::from([PrefixDecl::new("X").with_name("xenna")]);
    d.constants = EcoVec::from([ConstantDecl::new("N_A", "6.02214076e23")
        .with_symbol("N", Some("A"))
        .with_unit("mol^-1")
        .with_words(PhraseDecl::new("Avogadro constant").with_polish("stała Avogadra"))]);
    d
}

fn errors(declarations: Declarations) -> Vec<String> {
    match Registry::new().register(Astronomy(declarations)) {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.to_string()).collect(),
    }
}

#[test]
fn units_prefixes_and_constants_register() {
    assert_eq!(errors(declarations()), Vec::<String>::new());
}

#[test]
fn bad_declarations_are_refused() {
    let mut d = declarations();
    d.units.push(UnitDecl::new("light year"));
    d.units.push(UnitDecl::new("ly"));
    d.units.push(UnitDecl::new("au").with_name("astro-unit"));
    d.prefixes.push(PrefixDecl::new("X"));
    d.prefixes.push(PrefixDecl::new("2"));
    d.constants.push(ConstantDecl::new("2g", "9.81"));
    d.constants.push(ConstantDecl::new("N_A", "6"));
    let errors = errors(d);
    assert_eq!(errors.len(), 7, "{errors:#?}");
}
