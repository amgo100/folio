//! The physics component of Folio (SPEC §13.6): named constants and the
//! units beyond SI that physics teaching uses, added to the unit registry
//! (§3.2, §8.1, D-1560-1).
//!
//! A project that declares the component can write `constant("g")`,
//! `constant("h", show: "both")` and quantities in light-years, parsecs,
//! astronomical units, atmospheres, bars and kilowatt-hours. The values
//! are those of the 2018 CODATA adjustment, with SI's exact constants
//! exact, and `g` as A-level data sheets give it. The units the SI
//! brochure accepts beside SI (electronvolt, atomic mass unit, minute,
//! hour, ångström) are the core's own.
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

use folio_component::{
    Component, ComponentManifest, ComponentName, ConstantDecl, Declarations, PhraseDecl, Target,
    UnitDecl, UnitWordsDecl,
};

/// The component's name, which is also its namespace.
pub const NAME: &str = "physics";

/// The physics component.
#[derive(Debug, Default, Copy, Clone)]
pub struct Physics;

impl Physics {
    /// The physics component.
    pub fn new() -> Self {
        Self
    }
}

impl Component for Physics {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`physics` is a component name"),
            version,
            // It has no elements: its constants and units are quantities,
            // which every target writes.
            [Target::Pdf, Target::Pptx, Target::Docx],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.units = units().into_iter().collect();
        declarations.constants = constants().into_iter().collect();
        declarations
    }
}

/// A unit with its English words and the five Polish forms speech uses:
/// the nominative and genitive singular, the nominative and genitive
/// plural and the accusative singular.
fn unit(symbol: &str, english: &str, polish: [&str; 5]) -> UnitDecl {
    UnitDecl::new(symbol).with_words(UnitWordsDecl::new(english).with_polish(polish))
}

/// The units beyond SI.
pub fn units() -> Vec<UnitDecl> {
    vec![
        unit(
            "ly",
            "light-year",
            [
                "rok świetlny",
                "roku świetlnego",
                "lata świetlne",
                "lat świetlnych",
                "rok świetlny",
            ],
        )
        .with_name("lightyear"),
        unit(
            "pc",
            "parsec",
            ["parsek", "parseka", "parseki", "parseków", "parsek"],
        )
        .with_name("parsec"),
        unit(
            "AU",
            "astronomical unit",
            [
                "jednostka astronomiczna",
                "jednostki astronomicznej",
                "jednostki astronomiczne",
                "jednostek astronomicznych",
                "jednostkę astronomiczną",
            ],
        ),
        unit(
            "atm",
            "atmosphere",
            [
                "atmosfera",
                "atmosfery",
                "atmosfery",
                "atmosfer",
                "atmosferę",
            ],
        ),
        unit("bar", "bar", ["bar", "bara", "bary", "barów", "bar"]),
        unit(
            "kWh",
            "kilowatt-hour",
            [
                "kilowatogodzina",
                "kilowatogodziny",
                "kilowatogodziny",
                "kilowatogodzin",
                "kilowatogodzinę",
            ],
        ),
    ]
}

/// A constant: its name, symbol and subscript, value, unit and words.
fn constant(
    name: &str,
    symbol: &str,
    subscript: Option<&str>,
    value: &str,
    unit: &str,
    english: &str,
    polish: &str,
) -> ConstantDecl {
    ConstantDecl::new(name, value)
        .with_symbol(symbol, subscript)
        .with_unit(unit)
        .with_words(PhraseDecl::new(english).with_polish(polish))
}

/// The named constants.
pub fn constants() -> Vec<ConstantDecl> {
    vec![
        constant(
            "c",
            "c",
            None,
            "2.99792458e8",
            "m s^-1",
            "speed of light in vacuum",
            "prędkość światła w próżni",
        ),
        constant(
            "g",
            "g",
            None,
            "9.81",
            "m s^-2",
            "acceleration of free fall",
            "przyspieszenie ziemskie",
        ),
        constant(
            "G",
            "G",
            None,
            "6.67430e-11",
            "N m^2 kg^-2",
            "gravitational constant",
            "stała grawitacji",
        ),
        constant(
            "e",
            "e",
            None,
            "1.602176634e-19",
            "C",
            "elementary charge",
            "ładunek elementarny",
        ),
        constant(
            "h",
            "h",
            None,
            "6.62607015e-34",
            "J s",
            "Planck constant",
            "stała Plancka",
        ),
        constant(
            "N_A",
            "N",
            Some("A"),
            "6.02214076e23",
            "mol^-1",
            "Avogadro constant",
            "stała Avogadra",
        ),
        constant(
            "k_B",
            "k",
            Some("B"),
            "1.380649e-23",
            "J K^-1",
            "Boltzmann constant",
            "stała Boltzmanna",
        ),
        constant(
            "R",
            "R",
            None,
            "8.31446261815324",
            "J mol^-1 K^-1",
            "molar gas constant",
            "stała gazowa",
        ),
        constant(
            "sigma",
            "σ",
            None,
            "5.670374419e-8",
            "W m^-2 K^-4",
            "Stefan–Boltzmann constant",
            "stała Stefana–Boltzmanna",
        ),
        constant(
            "epsilon_0",
            "ε",
            Some("0"),
            "8.8541878128e-12",
            "F m^-1",
            "permittivity of free space",
            "przenikalność elektryczna próżni",
        ),
        constant(
            "mu_0",
            "μ",
            Some("0"),
            "1.25663706212e-6",
            "H m^-1",
            "permeability of free space",
            "przenikalność magnetyczna próżni",
        ),
        constant(
            "m_e",
            "m",
            Some("e"),
            "9.1093837015e-31",
            "kg",
            "electron rest mass",
            "masa spoczynkowa elektronu",
        ),
        constant(
            "m_p",
            "m",
            Some("p"),
            "1.67262192369e-27",
            "kg",
            "proton rest mass",
            "masa spoczynkowa protonu",
        ),
        constant(
            "m_n",
            "m",
            Some("n"),
            "1.67492749804e-27",
            "kg",
            "neutron rest mass",
            "masa spoczynkowa neutronu",
        ),
        constant(
            "u",
            "u",
            None,
            "1.66053906660e-27",
            "kg",
            "atomic mass unit",
            "jednostka masy atomowej",
        ),
    ]
}
