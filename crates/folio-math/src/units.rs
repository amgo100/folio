//! The unit registry (SPEC §8.1, D-1560-1): the units, prefixes and named
//! constants that `qty`, `unit` and `num` read, with the symbols they are
//! set as and the words a screen reader says for them.
//!
//! The SI units and prefixes, with the few units outside the SI that the
//! brochure accepts beside it (litre, minute, hour, degree, electronvolt,
//! dalton), are the core's set, [`UnitRegistry::si`]. Components and
//! packages add to it (SPEC §3.2): a unit such as the light-year, a prefix,
//! a named constant such as the standard acceleration of free fall. The
//! core builds a build's registry from the set and what the components in
//! use declare, and evaluation reads units in it.
//!
//! A unit's *symbol* is what it is set as, in every target: upright in a
//! formula, an upright run (`m:sty` `p`) in Office Math. Its *names* are
//! other spellings a source may write, for a symbol that is hard to type:
//! `ohm` for `Ω`, `degC` for `°C`.

use std::sync::{Arc, OnceLock};

use ecow::{EcoString, EcoVec, eco_vec};

use crate::Number;
use crate::quantity::Unit;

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
    pub value: Number,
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
