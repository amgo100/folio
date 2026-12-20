//! The unit-registry extension point (SPEC §3.2, §8.1, D-1560-1): units,
//! prefixes and named constants a component adds to the core's set of SI
//! units and prefixes, which `qty`, `unit`, `num` and `constant` read.
//!
//! A declaration here is plain text: the core reads each value and unit
//! when it builds a build's registry, and reports one it cannot read.

use ecow::{EcoString, EcoVec};

/// Words a unit is said with: its English name in the singular and the
/// plural, and its Polish forms where given.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct UnitWordsDecl {
    /// The English name in the singular: `light-year`.
    pub english: EcoString,
    /// The English name in the plural: `light-years`.
    pub english_plural: EcoString,
    /// The Polish forms: nominative singular, genitive singular,
    /// nominative plural, genitive plural and accusative singular.
    pub polish: Option<[EcoString; 5]>,
}

impl UnitWordsDecl {
    /// Words with an English name whose plural adds `s`.
    pub fn new(english: impl Into<EcoString>) -> Self {
        let english = english.into();
        let mut english_plural = english.clone();
        english_plural.push('s');
        Self {
            english,
            english_plural,
            polish: None,
        }
    }

    /// The words with this English plural.
    pub fn with_plural(mut self, plural: impl Into<EcoString>) -> Self {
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

/// A phrase in English and, where given, in Polish: a prefix's words or a
/// constant's name.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct PhraseDecl {
    /// The English phrase.
    pub english: EcoString,
    /// The Polish phrase.
    pub polish: Option<EcoString>,
}

impl PhraseDecl {
    /// A phrase in English.
    pub fn new(english: impl Into<EcoString>) -> Self {
        Self {
            english: english.into(),
            polish: None,
        }
    }

    /// The phrase, said so in Polish.
    pub fn with_polish(mut self, polish: impl Into<EcoString>) -> Self {
        self.polish = Some(polish.into());
        self
    }
}

/// A unit a component adds: the symbol it is set as, other spellings a
/// source may write for it, and its words.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct UnitDecl {
    /// The symbol it is set as, upright in every target: `ly`, `eV`.
    pub symbol: EcoString,
    /// Other spellings, of letters, a source may write for a symbol that
    /// is hard to type.
    pub names: EcoVec<EcoString>,
    /// Whether a prefix may stand before one of its names, as `kohm` is
    /// `kΩ`. A prefix may stand before any symbol as letters (`kly`).
    pub prefixed_names: bool,
    /// The words it is said with; else its symbol is said.
    pub words: Option<UnitWordsDecl>,
}

impl UnitDecl {
    /// A unit of this symbol.
    pub fn new(symbol: impl Into<EcoString>) -> Self {
        Self {
            symbol: symbol.into(),
            names: EcoVec::new(),
            prefixed_names: false,
            words: None,
        }
    }

    /// The unit with another spelling a source may write.
    pub fn with_name(mut self, name: impl Into<EcoString>) -> Self {
        self.names.push(name.into());
        self
    }

    /// The unit, its names taking a prefix.
    pub fn with_prefixed_names(mut self) -> Self {
        self.prefixed_names = true;
        self
    }

    /// The unit with words to say it with.
    pub fn with_words(mut self, words: UnitWordsDecl) -> Self {
        self.words = Some(words);
        self
    }
}

/// A prefix a component adds.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct PrefixDecl {
    /// The symbol it is set as: `Ki`.
    pub symbol: EcoString,
    /// Other spellings a source may write.
    pub names: EcoVec<EcoString>,
    /// The words it is said with, joined to a unit's name: `kibi`.
    pub words: Option<PhraseDecl>,
}

impl PrefixDecl {
    /// A prefix of this symbol.
    pub fn new(symbol: impl Into<EcoString>) -> Self {
        Self {
            symbol: symbol.into(),
            names: EcoVec::new(),
            words: None,
        }
    }

    /// The prefix with another spelling a source may write.
    pub fn with_name(mut self, name: impl Into<EcoString>) -> Self {
        self.names.push(name.into());
        self
    }

    /// The prefix with words to say it with.
    pub fn with_words(mut self, words: PhraseDecl) -> Self {
        self.words = Some(words);
        self
    }
}

/// A named constant a component adds, which `constant(name)` shows.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ConstantDecl {
    /// The name `constant(..)` takes: letters, digits and `_`, starting
    /// with a letter: `g`, `c`, `N_A`.
    pub name: EcoString,
    /// The symbol, set in italic: `N`.
    pub symbol: EcoString,
    /// The symbol's subscript, set upright: `A`.
    pub subscript: Option<EcoString>,
    /// The value, as a decimal literal: `9.81`, `6.022e23`.
    pub value: EcoString,
    /// The unit, as `unit(..)` reads it: `m s^-2`.
    pub unit: Option<EcoString>,
    /// What it is called: `acceleration of free fall`.
    pub words: Option<PhraseDecl>,
}

impl ConstantDecl {
    /// A constant of this name and value, its symbol the name.
    pub fn new(name: impl Into<EcoString>, value: impl Into<EcoString>) -> Self {
        let name = name.into();
        Self {
            symbol: name.clone(),
            name,
            subscript: None,
            value: value.into(),
            unit: None,
            words: None,
        }
    }

    /// The constant, set as this symbol with this subscript.
    pub fn with_symbol(mut self, symbol: impl Into<EcoString>, subscript: Option<&str>) -> Self {
        self.symbol = symbol.into();
        self.subscript = subscript.map(Into::into);
        self
    }

    /// The constant with a unit.
    pub fn with_unit(mut self, unit: impl Into<EcoString>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    /// The constant with words to say it with.
    pub fn with_words(mut self, words: PhraseDecl) -> Self {
        self.words = Some(words);
        self
    }
}
