//! The unit registry (SPEC §8.1, D-1560-1): the units, prefixes and named
//! constants that `qty`, `unit` and `constant` read, with the symbols they
//! are set as and the words a screen reader says for them.
//!
//! The SI units and prefixes, with the few units outside the SI that the
//! brochure accepts beside it (litre, minute, hour, degree, electronvolt,
//! dalton), are the component's own set, [`UnitRegistry::si`]. Components
//! and packages add to it (SPEC §3.2): a unit such as the light-year, a
//! prefix, a named constant such as the standard acceleration of free
//! fall. The component builds a project's registry from the set and what
//! the components in use declare ([`UnitRegistry::of`]), and reads units
//! in it.
//!
//! A unit's *symbol* is what it is set as, in every target: upright in a
//! formula, an upright run (`m:sty` `p`) in Office Math. Its *names* are
//! other spellings a source may write, for a symbol that is hard to type:
//! `ohm` for `Ω`, `degC` for `°C`.

use std::sync::{Arc, OnceLock};

use ecow::{EcoString, EcoVec, eco_format, eco_vec};
use folio_component::{
    ComponentIssue, ComponentsCx, ConstantDecl, PhraseDecl, PrefixDecl, UnitDecl,
};

use folio_component::Decimal;

use crate::unit::Unit;

/// The words a unit's name is said with: its English name in the singular
/// and the plural, and, where given, its Polish forms.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct UnitWords {
    /// The English name in the singular: `metre`, `degree Celsius`.
    pub english: EcoString,
    /// The English name in the plural: `metres`, `degrees Celsius`,
    /// `hertz`.
    pub english_plural: EcoString,
    /// The Polish forms: nominative singular, genitive singular,
    /// nominative plural, genitive plural and accusative singular (`metr`,
    /// `metra`, `metry`, `metrów`, `metr`). Without them, Polish speech
    /// says the English name.
    pub polish: Option<[EcoString; 5]>,
}

impl UnitWords {
    /// Words with an English name whose plural adds `s`, and no Polish
    /// forms.
    pub fn english(singular: &str) -> Self {
        Self {
            english: singular.into(),
            english_plural: eco_format_plural(singular),
            polish: None,
        }
    }

    /// The words with this English plural.
    pub fn with_plural(mut self, plural: &str) -> Self {
        self.english_plural = plural.into();
        self
    }

    /// The words with these Polish forms: nominative singular, genitive
    /// singular, nominative plural, genitive plural, accusative singular.
    pub fn with_polish(mut self, forms: [&str; 5]) -> Self {
        self.polish = Some(forms.map(EcoString::from));
        self
    }
}

fn eco_format_plural(singular: &str) -> EcoString {
    let mut out = EcoString::from(singular);
    out.push('s');
    out
}

/// A phrase said in English and, where given, in Polish: a prefix
/// (`kilo`) or a constant's name.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Phrase {
    /// The English phrase.
    pub english: EcoString,
    /// The Polish phrase; the English one is said where there is none.
    pub polish: Option<EcoString>,
}

impl Phrase {
    /// A phrase in English and Polish.
    pub fn new(english: &str, polish: Option<&str>) -> Self {
        Self {
            english: english.into(),
            polish: polish.map(Into::into),
        }
    }
}

/// A unit of the registry.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct UnitDef {
    /// The symbol it is set as: `m`, `Ω`, `eV`, `ly`.
    pub symbol: EcoString,
    /// Other spellings a source may write for the symbol: `ohm` for `Ω`.
    pub names: EcoVec<EcoString>,
    /// Whether a prefix may stand before one of its names (`kohm`). A
    /// prefix may stand before any symbol, as letters (`km`).
    pub prefixed_names: bool,
    /// The words it is said with, if any; else its symbol is said.
    pub words: Option<UnitWords>,
}

impl UnitDef {
    /// A unit of this symbol, without other names or words.
    pub fn new(symbol: &str) -> Self {
        Self {
            symbol: symbol.into(),
            names: EcoVec::new(),
            prefixed_names: false,
            words: None,
        }
    }

    /// The unit with another spelling a source may write.
    pub fn with_name(mut self, name: &str) -> Self {
        self.names.push(name.into());
        self
    }

    /// The unit, its names taking a prefix (`kohm`).
    pub fn with_prefixed_names(mut self) -> Self {
        self.prefixed_names = true;
        self
    }

    /// The unit with words to say it with.
    pub fn with_words(mut self, words: UnitWords) -> Self {
        self.words = Some(words);
        self
    }
}

/// A prefix of the registry.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PrefixDef {
    /// The symbol it is set as: `k`, `µ`.
    pub symbol: EcoString,
    /// Other spellings a source may write: `micro` and `μ` (the Greek
    /// letter) for `µ` (the micro sign). A spelling of several characters
    /// may stand alone, as a unit's name does, and before any symbol.
    pub names: EcoVec<EcoString>,
    /// The words it is said with, joined to the unit's name: `kilo`.
    pub words: Option<Phrase>,
}

impl PrefixDef {
    /// A prefix of this symbol, without other spellings or words.
    pub fn new(symbol: &str) -> Self {
        Self {
            symbol: symbol.into(),
            names: EcoVec::new(),
            words: None,
        }
    }

    /// The prefix with another spelling a source may write.
    pub fn with_name(mut self, name: &str) -> Self {
        self.names.push(name.into());
        self
    }

    /// The prefix with words to say it with.
    pub fn with_words(mut self, words: Phrase) -> Self {
        self.words = Some(words);
        self
    }
}

/// A named constant of the registry: a symbol, a value with a unit, and
/// the words it is said with (SPEC §8.1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ConstantDef {
    /// The name `constant(..)` takes: `g`, `c`, `N_A`.
    pub name: EcoString,
    /// The symbol it is set as, in italic: `g`, `N`.
    pub symbol: EcoString,
    /// The symbol's subscript, set upright: `A` of `N_A`.
    pub subscript: Option<EcoString>,
    /// Its value, as written: `9.81`.
    pub value: Decimal,
    /// Its unit, if any.
    pub unit: Option<Unit>,
    /// What it is called: `acceleration of free fall`.
    pub words: Option<Phrase>,
}

/// The units, prefixes and named constants a build reads quantities in.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct UnitRegistry {
    /// The units, the core's first.
    pub units: EcoVec<UnitDef>,
    /// The prefixes, the core's first.
    pub prefixes: EcoVec<PrefixDef>,
    /// The named constants.
    pub constants: EcoVec<ConstantDef>,
}

impl UnitRegistry {
    /// The core's set: the SI units and prefixes, and the units outside
    /// the SI accepted beside it, with their names and words in English
    /// and Polish.
    pub fn si() -> &'static Arc<UnitRegistry> {
        static SI: OnceLock<Arc<UnitRegistry>> = OnceLock::new();
        SI.get_or_init(|| Arc::new(si()))
    }

    /// The unit whose symbol is `symbol`.
    pub fn unit(&self, symbol: &str) -> Option<&UnitDef> {
        self.units.iter().find(|u| u.symbol == symbol)
    }

    /// The prefix whose symbol is `symbol`.
    pub fn prefix(&self, symbol: &str) -> Option<&PrefixDef> {
        self.prefixes.iter().find(|p| p.symbol == symbol)
    }

    /// The named constant `name`.
    pub fn constant(&self, name: &str) -> Option<&ConstantDef> {
        self.constants.iter().find(|c| c.name == name)
    }

    /// The symbol a unit's name stands for: `Ω` for `ohm`.
    pub(crate) fn unit_name(&self, name: &str) -> Option<&UnitDef> {
        self.units
            .iter()
            .find(|u| u.names.iter().any(|n| n == name))
    }

    /// The prefix a spelling stands for, its symbol or another spelling:
    /// `µ` for `micro`, `μ` and `µ`.
    pub(crate) fn prefix_spelling(&self, spelling: &str) -> Option<&PrefixDef> {
        self.prefixes
            .iter()
            .find(|p| p.symbol == spelling || p.names.iter().any(|n| n == spelling))
    }

    /// The names a symbol of several letters may not end in after other
    /// letters (`xohm`): the units' names, and the prefixes' spellings of
    /// several characters (`micro`), each with whether it is a unit's name
    /// that takes a prefix.
    pub(crate) fn names(&self) -> impl Iterator<Item = (&str, Option<&UnitDef>)> {
        let units = self
            .units
            .iter()
            .flat_map(|u| u.names.iter().map(move |n| (n.as_str(), Some(u))));
        let prefixes = self.prefixes.iter().flat_map(|p| {
            p.names
                .iter()
                .filter(|n| n.chars().count() > 1)
                .map(|n| (n.as_str(), None))
        });
        units.chain(prefixes)
    }
}

/// The core's set.
fn si() -> UnitRegistry {
    let unit = |symbol: &str, en: &str, pl: [&str; 5]| {
        UnitDef::new(symbol).with_words(UnitWords::english(en).with_polish(pl))
    };
    let units = eco_vec![
        unit("m", "metre", ["metr", "metra", "metry", "metrów", "metr"]),
        unit("g", "gram", ["gram", "grama", "gramy", "gramów", "gram"]),
        unit(
            "s",
            "second",
            ["sekunda", "sekundy", "sekundy", "sekund", "sekundę"]
        ),
        unit(
            "A",
            "ampere",
            ["amper", "ampera", "ampery", "amperów", "amper"]
        ),
        unit(
            "K",
            "kelvin",
            ["kelwin", "kelwina", "kelwiny", "kelwinów", "kelwin"]
        ),
        unit("mol", "mole", ["mol", "mola", "mole", "moli", "mol"]),
        unit(
            "cd",
            "candela",
            ["kandela", "kandeli", "kandele", "kandeli", "kandelę"]
        ),
        unit(
            "N",
            "newton",
            ["niuton", "niutona", "niutony", "niutonów", "niuton"]
        ),
        unit("J", "joule", ["dżul", "dżula", "dżule", "dżuli", "dżul"]),
        unit("W", "watt", ["wat", "wata", "waty", "watów", "wat"]),
        unit(
            "Pa",
            "pascal",
            ["paskal", "paskala", "paskale", "paskali", "paskal"]
        ),
        unit("Hz", "hertz", ["herc", "herca", "herce", "herców", "herc"])
            .map_words(|w| w.with_plural("hertz")),
        unit(
            "C",
            "coulomb",
            ["kulomb", "kulomba", "kulomby", "kulombów", "kulomb"]
        ),
        unit("V", "volt", ["wolt", "wolta", "wolty", "woltów", "wolt"]),
        unit("Ω", "ohm", ["om", "oma", "omy", "omów", "om"])
            .with_name("ohm")
            .with_prefixed_names(),
        unit(
            "F",
            "farad",
            ["farad", "farada", "farady", "faradów", "farad"]
        ),
        unit("T", "tesla", ["tesla", "tesli", "tesle", "tesli", "teslę"]),
        unit(
            "Wb",
            "weber",
            ["weber", "webera", "webery", "weberów", "weber"]
        ),
        unit("H", "henry", ["henr", "henra", "henry", "henrów", "henr"])
            .map_words(|w| w.with_plural("henries")),
        unit(
            "S",
            "siemens",
            ["simens", "simensa", "simensy", "simensów", "simens"]
        )
        .map_words(|w| w.with_plural("siemens")),
        unit(
            "Bq",
            "becquerel",
            ["bekerel", "bekerela", "bekerele", "bekereli", "bekerel"]
        ),
        unit("Gy", "gray", ["grej", "greja", "greje", "grejów", "grej"]),
        unit(
            "Sv",
            "sievert",
            ["siwert", "siwerta", "siwerty", "siwertów", "siwert"]
        ),
        unit(
            "eV",
            "electronvolt",
            [
                "elektronowolt",
                "elektronowolta",
                "elektronowolty",
                "elektronowoltów",
                "elektronowolt",
            ]
        ),
        unit("L", "litre", ["litr", "litra", "litry", "litrów", "litr"]),
        unit("l", "litre", ["litr", "litra", "litry", "litrów", "litr"]),
        unit(
            "min",
            "minute",
            ["minuta", "minuty", "minuty", "minut", "minutę"]
        ),
        unit(
            "h",
            "hour",
            ["godzina", "godziny", "godziny", "godzin", "godzinę"]
        ),
        unit(
            "rad",
            "radian",
            ["radian", "radiana", "radiany", "radianów", "radian"]
        ),
        unit(
            "sr",
            "steradian",
            [
                "steradian",
                "steradiana",
                "steradiany",
                "steradianów",
                "steradian",
            ]
        ),
        unit(
            "u",
            "atomic mass unit",
            [
                "jednostka masy atomowej",
                "jednostki masy atomowej",
                "jednostki masy atomowej",
                "jednostek masy atomowej",
                "jednostkę masy atomowej",
            ]
        ),
        unit(
            "°C",
            "degree Celsius",
            [
                "stopień Celsjusza",
                "stopnia Celsjusza",
                "stopnie Celsjusza",
                "stopni Celsjusza",
                "stopień Celsjusza",
            ]
        )
        .with_name("degC")
        .map_words(|w| w.with_plural("degrees Celsius")),
        unit(
            "°",
            "degree",
            ["stopień", "stopnia", "stopnie", "stopni", "stopień"]
        )
        .with_name("deg"),
        UnitDef::new("′").with_name("arcmin"),
        UnitDef::new("″").with_name("arcsec"),
        unit(
            "Å",
            "ångström",
            [
                "angstrem",
                "angstrema",
                "angstremy",
                "angstremów",
                "angstrem",
            ]
        )
        .with_name("angstrom"),
        unit(
            "%",
            "percent",
            ["procent", "procenta", "procent", "procent", "procent"]
        )
        .map_words(|w| w.with_plural("percent")),
    ];
    let prefix = |symbol: &str, en: &str, pl: &str| {
        PrefixDef::new(symbol).with_words(Phrase::new(en, Some(pl)))
    };
    let prefixes = eco_vec![
        prefix("Q", "quetta", "kwetta"),
        prefix("R", "ronna", "ronna"),
        prefix("Y", "yotta", "jotta"),
        prefix("Z", "zetta", "zetta"),
        prefix("E", "exa", "eksa"),
        prefix("P", "peta", "peta"),
        prefix("T", "tera", "tera"),
        prefix("G", "giga", "giga"),
        prefix("M", "mega", "mega"),
        prefix("k", "kilo", "kilo"),
        prefix("h", "hecto", "hekto"),
        prefix("da", "deca", "deka"),
        prefix("d", "deci", "decy"),
        prefix("c", "centi", "centy"),
        prefix("m", "milli", "mili"),
        // `micro` is spelt out, as `µ` is hard to type, and the Greek small
        // letter mu (U+03BC), which looks the same as the micro sign and is
        // what many keyboards type, is the micro sign before any symbol.
        prefix("µ", "micro", "mikro")
            .with_name("micro")
            .with_name("\u{3bc}"),
        prefix("n", "nano", "nano"),
        prefix("p", "pico", "piko"),
        prefix("f", "femto", "femto"),
        prefix("a", "atto", "atto"),
        prefix("z", "zepto", "zepto"),
        prefix("y", "yocto", "jokto"),
        prefix("r", "ronto", "ronto"),
        prefix("q", "quecto", "kwekto"),
    ];
    UnitRegistry {
        units,
        prefixes,
        constants: EcoVec::new(),
    }
}

impl UnitDef {
    fn map_words(mut self, f: impl FnOnce(UnitWords) -> UnitWords) -> Self {
        self.words = self.words.map(f);
        self
    }
}

/// The code of the errors in what a component adds to the registry.
pub const CODE: &str = "unit-registry";

impl UnitRegistry {
    /// The registry of the components in use: the component's own set,
    /// then what each adds, in registration order, with the problems of
    /// what it leaves out. A declaration that clashes with one before it,
    /// or whose value or unit cannot be read, is left out.
    pub fn of(cx: &ComponentsCx) -> (Self, Vec<ComponentIssue>) {
        let mut registry = Self::si().as_ref().clone();
        let mut issues = Vec::new();
        for (name, decls) in cx.components() {
            let mut error = |message: EcoString| {
                issues.push(ComponentIssue::new(name.clone(), CODE, message));
            };
            for decl in &decls.prefixes {
                match add_prefix(&registry, decl) {
                    Ok(prefix) => registry.prefixes.push(prefix),
                    Err(why) => error(eco_format!("prefix `{}` of `{name}` {why}", decl.symbol)),
                }
            }
            for decl in &decls.units {
                match add_unit(&registry, decl) {
                    Ok(unit) => registry.units.push(unit),
                    Err(why) => error(eco_format!("unit `{}` of `{name}` {why}", decl.symbol)),
                }
            }
            for decl in &decls.constants {
                match add_constant(&registry, decl) {
                    Ok(constant) => registry.constants.push(constant),
                    Err(why) => error(eco_format!("constant `{}` of `{name}` {why}", decl.name)),
                }
            }
        }
        (registry, issues)
    }
}

fn phrase(decl: &PhraseDecl) -> Phrase {
    Phrase {
        english: decl.english.clone(),
        polish: decl.polish.clone(),
    }
}

/// Whether a spelling is taken: a unit's symbol or name, or a prefix's.
fn taken(registry: &UnitRegistry, spelling: &str) -> bool {
    registry
        .units
        .iter()
        .any(|u| u.symbol == spelling || u.names.iter().any(|n| n == spelling))
        || registry
            .prefixes
            .iter()
            .any(|p| p.symbol == spelling || p.names.iter().any(|n| n == spelling))
}

/// Whether a spelling is a unit's or a prefix's name, which a source's
/// symbol is read as before anything else.
fn named(registry: &UnitRegistry, spelling: &str) -> bool {
    registry
        .units
        .iter()
        .any(|u| u.names.iter().any(|n| n == spelling))
        || registry
            .prefixes
            .iter()
            .any(|p| p.names.iter().any(|n| n == spelling))
}

/// The spellings of the registry's units: each symbol and name.
fn unit_spellings(registry: &UnitRegistry) -> impl Iterator<Item = &EcoString> {
    registry
        .units
        .iter()
        .flat_map(|u| std::iter::once(&u.symbol).chain(&u.names))
}

/// What the registry so far reads a symbol as, where that is not its own
/// letters: `micron` is `µ` before `n`. A unit of that symbol could never
/// be written.
fn parsed_otherwise(registry: &UnitRegistry, spelling: &str) -> Option<EcoString> {
    match Unit::parse(spelling, registry) {
        Ok(unit) => match unit.factors.as_slice() {
            [factor] if factor.symbol == spelling && factor.power == 1 => None,
            _ => Some(unit.to_string().into()),
        },
        Err(error) => Some(error.message),
    }
}

/// What the registry so far reads a name as, where that is not its own
/// letters: `km` is a kilometre, `kohm` a prefixed ohm. A name taking it
/// over would change what a quantity means.
fn read_otherwise(registry: &UnitRegistry, spelling: &str) -> Option<EcoString> {
    // A prefixed symbol is letters to the parser, but means its unit.
    for unit in &registry.units {
        if let Some(prefix) = spelling.strip_suffix(unit.symbol.as_str())
            && registry.prefixes.iter().any(|p| p.symbol == prefix)
        {
            return Some(eco_format!("{prefix}{}", unit.symbol));
        }
    }
    parsed_otherwise(registry, spelling)
}

fn add_prefix(registry: &UnitRegistry, decl: &PrefixDecl) -> Result<PrefixDef, EcoString> {
    if let Some(name) = decl.names.iter().find(|n| n.chars().count() < 2) {
        // A spelling of one letter would be read before any symbol it
        // starts: `b` would make `bar` a prefixed `ar`.
        return Err(eco_format!(
            "is left out: its name `{name}` is one letter, and a prefix's names have several"
        ));
    }
    for spelling in std::iter::once(&decl.symbol).chain(&decl.names) {
        if taken(registry, spelling) {
            return Err(eco_format!(
                "is left out: `{spelling}` is already a unit or a prefix"
            ));
        }
    }
    for name in &decl.names {
        // A prefix's name is read before the rest of a symbol it starts,
        // so one that starts a unit would change it: `mi` would make `min`
        // `Xn`. A symbol that ends in one after other letters is an error,
        // so one that ends a unit would break it: `ol` would break `mol`.
        if let Some(unit) = unit_spellings(registry)
            .find(|u| u.starts_with(name.as_str()) || u.ends_with(name.as_str()))
        {
            return Err(eco_format!(
                "is left out: its name `{name}` starts or ends the unit `{unit}`"
            ));
        }
        // A name spelt alone is read as its prefix: `kg` would stop being
        // a kilogram.
        if let Some(read) = read_otherwise(registry, name) {
            return Err(eco_format!(
                "is left out: `{name}` is already read otherwise ({read})"
            ));
        }
    }
    Ok(PrefixDef {
        symbol: decl.symbol.clone(),
        names: decl.names.clone(),
        words: decl.words.as_ref().map(phrase),
    })
}

fn add_unit(registry: &UnitRegistry, decl: &UnitDecl) -> Result<UnitDef, EcoString> {
    if registry.unit(&decl.symbol).is_some() {
        return Err("is left out: the registry already has that unit".into());
    }
    // A unit's name or a prefix's spelling is read before any symbol, so a
    // symbol spelt as one, or read as something else, could never be
    // written, and one that is a prefixed unit (`nm`) would change what
    // that means. A prefix's symbol alone is no such spelling: `d` stays
    // letters.
    if named(registry, &decl.symbol) {
        return Err(eco_format!(
            "is left out: `{}` is already a unit's name or a prefix",
            decl.symbol
        ));
    }
    if let Some(read) = read_otherwise(registry, &decl.symbol) {
        return Err(eco_format!(
            "is left out: `{}` is already read otherwise ({read})",
            decl.symbol
        ));
    }
    for name in &decl.names {
        if name.chars().count() < 2 {
            return Err(eco_format!(
                "is left out: its name `{name}` is one letter, and a unit's names have several"
            ));
        }
        if taken(registry, name) {
            return Err(eco_format!(
                "is left out: `{name}` is already a unit or a prefix"
            ));
        }
        if let Some(read) = read_otherwise(registry, name) {
            return Err(eco_format!(
                "is left out: `{name}` is already read otherwise ({read})"
            ));
        }
        // A symbol that ends in a name after other letters is an error, so
        // a name that ends a unit would break it: `in` would break `min`.
        if let Some(unit) = unit_spellings(registry).find(|u| u.ends_with(name.as_str())) {
            return Err(eco_format!(
                "is left out: its name `{name}` ends the unit `{unit}`"
            ));
        }
    }
    Ok(UnitDef {
        symbol: decl.symbol.clone(),
        names: decl.names.clone(),
        prefixed_names: decl.prefixed_names,
        words: decl.words.as_ref().map(|w| UnitWords {
            english: w.english.clone(),
            english_plural: w.english_plural.clone(),
            polish: w.polish.clone(),
        }),
    })
}

fn add_constant(registry: &UnitRegistry, decl: &ConstantDecl) -> Result<ConstantDef, EcoString> {
    if registry.constant(&decl.name).is_some() {
        return Err("is left out: the registry already has a constant of that name".into());
    }
    let value = Decimal::parse(&decl.value)
        .map_err(|message| eco_format!("is left out: its value cannot be read: {message}"))?;
    let unit = match &decl.unit {
        None => None,
        Some(text) => Some(Unit::parse(text, registry).map_err(|error| {
            eco_format!("is left out: its unit cannot be read: {}", error.message)
        })?),
    };
    Ok(ConstantDef {
        name: decl.name.clone(),
        symbol: decl.symbol.clone(),
        subscript: decl.subscript.clone(),
        value,
        unit,
        words: decl.words.as_ref().map(phrase),
    })
}
