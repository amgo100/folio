//! Units as `qty` and `unit` read them (SPEC §8.1): factors with powers,
//! `kg m^2 s^-1`, read in a project's [`UnitRegistry`], and what a
//! formula and plain text make of them.

use std::fmt::{self, Debug, Display, Formatter, Write};

use ecow::{EcoString, EcoVec};
use folio_component::{MINUS, MathNode, MathSpace, SymbolClass, TextPiece, signed_integer};

use crate::registry::UnitRegistry;

/// The largest power a unit may be raised to, in either direction.
pub const MAX_UNIT_POWER: i32 = 99;

/// The space of plain text where a formula has a thin space: a narrow
/// no-break space (U+202F), so it does not break.
const NARROW_NO_BREAK: char = '\u{202F}';

/// A unit: factors with powers, `kg m^2 s^-1`.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct Unit {
    /// The factors, in the order they were written.
    pub factors: EcoVec<UnitFactor>,
}

/// A factor of a unit: a symbol with a power, `s^-2`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct UnitFactor {
    /// The symbol, set upright: `m`, `kg`, `Ω`, `°C`.
    pub symbol: EcoString,
    /// The power it is raised to: `1` unless written, never `0`.
    pub power: i32,
}

/// Why a unit could not be read, and where in its text.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct UnitError {
    /// What is wrong.
    pub message: EcoString,
    /// A hint at how to write it, if there is one.
    pub hint: Option<EcoString>,
    /// The bytes of the unit's text it is about.
    pub range: std::ops::Range<usize>,
}

impl Unit {
    /// Reads a unit: factors separated by spaces, each a symbol with an
    /// optional integer power after `^`: `kg m^2 s^-1`. A symbol is
    /// letters of any script and the signs `°`, `′`, `″` and `%`, and may
    /// be or end in a name for a hard-to-type symbol: `ohm` for `Ω`, `deg`
    /// for `°`, `degC` for `°C`, `micro` for `µ` (`microF`), and an SI
    /// prefix before `ohm` (`kohm`, `Mohm`, `mohm`, `microohm`). A symbol of
    /// several letters that ends in a name but is not one of these is an
    /// error, not letters set as they are: `xohm`, `kdegC`. The names are
    /// those of the registry's units and prefixes.
    pub fn parse(text: &str, registry: &UnitRegistry) -> Result<Self, UnitError> {
        let mut factors = EcoVec::new();
        for (start, word) in words(text) {
            let range = start..start + word.len();
            let error = |message: &str, hint: Option<&str>| UnitError {
                message: message.into(),
                hint: hint.map(Into::into),
                range: range.clone(),
            };
            let (symbol, power) = match word.split_once('^') {
                Some((symbol, power)) => (symbol, Some(power)),
                None => (word, None),
            };
            if let Some(bad) = symbol
                .chars()
                .find(|&c| !(c.is_alphabetic() || matches!(c, '°' | '′' | '″' | '%')))
            {
                let hint = match bad {
                    '/' => Some("write a quotient with negative powers: `m s^-1`"),
                    '*' | '.' | '·' | '⋅' => {
                        Some("separate the factors of a unit with spaces: `N m`")
                    }
                    c if c.is_ascii_digit() => Some("a power follows `^`: `m^2`"),
                    _ => None,
                };
                return Err(error(&format!("`{bad}` cannot be part of a unit"), hint));
            }
            if symbol.is_empty() {
                return Err(error("a power needs a unit before it", None));
            }
            let power = match power {
                None => 1,
                Some(power) => {
                    let p = power.strip_prefix('(').and_then(|p| p.strip_suffix(')'));
                    let p = p.unwrap_or(power);
                    let (negative, digits) = match p.strip_prefix(['-', MINUS]) {
                        Some(d) => (true, d),
                        None => (false, p.strip_prefix('+').unwrap_or(p)),
                    };
                    let magnitude = (!digits.is_empty()
                        && digits.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| digits.parse::<i32>().ok())
                    .flatten();
                    let Some(magnitude) = magnitude else {
                        return Err(error(
                            "the power of a unit is an integer",
                            Some("write `m^2` or `s^-1`"),
                        ));
                    };
                    if magnitude == 0 || magnitude > MAX_UNIT_POWER {
                        return Err(error(
                            &format!(
                                "the power of a unit is a whole number from 1 to {MAX_UNIT_POWER}, or its negative"
                            ),
                            None,
                        ));
                    }
                    if negative { -magnitude } else { magnitude }
                }
            };
            let Some(symbol) = expand(symbol, registry) else {
                return Err(unknown_name(symbol, range.start, registry));
            };
            factors.push(UnitFactor { symbol, power });
        }
        if factors.is_empty() {
            return Err(UnitError {
                message: "a unit cannot be empty".into(),
                hint: Some("write its symbols: `m s^-1`".into()),
                range: 0..text.len(),
            });
        }
        Ok(Self { factors })
    }

    /// Whether the unit is one of plane angle written right after its
    /// number: `°`, `′` or `″`.
    pub fn is_angle(&self) -> bool {
        matches!(self.factors.as_slice(), [f] if f.power == 1 && matches!(f.symbol.as_str(), "°" | "′" | "″"))
    }

    /// The nodes of the unit: each factor upright, with its power, and a
    /// thin space between factors. A symbol is one symbol of the ordinary
    /// class, shaped as one run (`kg`, `°C`): layout sets it upright, or in
    /// the alphabet chosen around the formula (bold, sans), as it sets
    /// numbers, and spaces it as an ordinary atom. Quoted text would be
    /// spaced from its neighbours like a word, which a unit is not: only
    /// the thin spaces put in separate it from its number and from the
    /// other factors.
    pub fn nodes(&self, out: &mut Vec<MathNode>) {
        for (i, factor) in self.factors.iter().enumerate() {
            if i > 0 {
                out.push(MathNode::Space(MathSpace::Thin));
            }
            let symbol = MathNode::symbol_of(factor.symbol.clone(), SymbolClass::Normal);
            if factor.power == 1 {
                out.push(symbol);
            } else {
                out.push(MathNode::Attach {
                    base: EcoVec::from([symbol]),
                    sub: None,
                    sup: Some(signed_integer(factor.power).into_iter().collect()),
                    pre_sub: None,
                    pre_sup: None,
                });
            }
        }
    }

    /// The unit with a solidus (D-1647-1): its factors of positive power,
    /// then those of negative power with their powers made positive,
    /// `m/s²`, `J/(kg K)`; a unit with only negative powers has no factor
    /// above the line, written `1/s` (Adam's choice). `None` for a unit
    /// with no negative power, written with powers in either form: `m²`.
    pub fn solidus(&self) -> Option<(Unit, Unit)> {
        let num: EcoVec<UnitFactor> = self
            .factors
            .iter()
            .filter(|f| f.power > 0)
            .cloned()
            .collect();
        let den: EcoVec<UnitFactor> = self
            .factors
            .iter()
            .filter(|f| f.power < 0)
            .map(|f| UnitFactor {
                symbol: f.symbol.clone(),
                power: -f.power,
            })
            .collect();
        (!den.is_empty()).then(|| (Unit { factors: num }, Unit { factors: den }))
    }

    /// The nodes of the unit with a solidus ([`Unit::solidus`]): a linear
    /// fraction, its denominator in parentheses where it has several
    /// factors. `false` where the unit has no solidus form.
    pub fn solidus_nodes(&self, out: &mut Vec<MathNode>) -> bool {
        let Some((num, den)) = self.solidus() else {
            return false;
        };
        let mut top = Vec::new();
        if num.factors.is_empty() {
            top.push(MathNode::Number("1".into()));
        } else {
            num.nodes(&mut top);
        }
        let mut bottom = Vec::new();
        let grouped = den.factors.len() > 1;
        if grouped {
            bottom.push(MathNode::symbol_of("(", SymbolClass::Opening));
        }
        den.nodes(&mut bottom);
        if grouped {
            bottom.push(MathNode::symbol_of(")", SymbolClass::Closing));
        }
        out.push(MathNode::Slash {
            num: top.into_iter().collect(),
            den: bottom.into_iter().collect(),
        });
        true
    }

    /// The unit with a solidus as plain text: `m/s²`, `J/(kg K)`. `false`
    /// where the unit has no solidus form.
    pub fn solidus_plain(&self, out: &mut Vec<TextPiece>) -> bool {
        let Some((num, den)) = self.solidus() else {
            return false;
        };
        if num.factors.is_empty() {
            out.push(TextPiece::Number("1".into()));
        } else {
            num.plain(out);
        }
        out.push(TextPiece::text('/'));
        let grouped = den.factors.len() > 1;
        if grouped {
            out.push(TextPiece::text('('));
        }
        den.plain(out);
        if grouped {
            out.push(TextPiece::text(')'));
        }
        true
    }

    /// The unit as plain text: its symbols with narrow no-break spaces
    /// between them and their powers raised.
    pub fn plain(&self, out: &mut Vec<TextPiece>) {
        for (i, factor) in self.factors.iter().enumerate() {
            if i > 0 {
                out.push(TextPiece::text(NARROW_NO_BREAK));
            }
            out.push(TextPiece::text(factor.symbol.clone()));
            if factor.power != 1 {
                out.push(TextPiece::raised(factor.power));
            }
        }
    }
}

/// The words of a text separated by whitespace, with the byte offset each
/// starts at.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = text;
    let mut offset = 0;
    std::iter::from_fn(move || {
        let trimmed = rest.trim_start();
        offset += rest.len() - trimmed.len();
        if trimmed.is_empty() {
            return None;
        }
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        let word = (offset, &trimmed[..end]);
        rest = &trimmed[end..];
        offset += end;
        Some(word)
    })
}

/// A symbol with a name for a hard-to-type symbol expanded: `ohm` is `Ω`,
/// `microF` is `µF`, `kohm` is `kΩ`. `None` for a symbol of several
/// letters that ends in a name but is neither the name, nor a prefix's
/// spelled-out name (`micro`) before a symbol, nor a prefix before a name
/// that takes one: `xohm`, `kdeg`, which would otherwise be set as the
/// letters they are.
fn expand(symbol: &str, registry: &UnitRegistry) -> Option<EcoString> {
    if let Some(unit) = registry.unit_name(symbol) {
        return Some(unit.symbol.clone());
    }
    // A prefix spelt out alone: `micro` is `µ`.
    if symbol.chars().count() > 1
        && let Some(prefix) = registry
            .prefixes
            .iter()
            .find(|p| p.names.iter().any(|n| n == symbol))
    {
        return Some(prefix.symbol.clone());
    }
    // A prefix before a name that takes one: `kohm`, `microohm`.
    for unit in registry.units.iter().filter(|u| u.prefixed_names) {
        for name in &unit.names {
            if let Some(prefix) = symbol.strip_suffix(name.as_str())
                && let Some(prefix) = registry.prefix_spelling(prefix)
            {
                let mut out = prefix.symbol.clone();
                out.push_str(&unit.symbol);
                return Some(out);
            }
        }
    }
    // A prefix's other spelling before a symbol: `micro`, or the Greek
    // small letter mu (U+03BC), which many keyboards type and which is the
    // micro sign (U+00B5) before any symbol, so that a document has one
    // micro: `microF` and `μF` are `µF`.
    for prefix in &registry.prefixes {
        for name in &prefix.names {
            if let Some(rest) = symbol.strip_prefix(name.as_str())
                && !rest.is_empty()
                // A name that takes no prefix takes none spelt out either
                // (`microdeg`), and one that takes a prefix takes only one
                // (`microkohm`).
                && !registry.names().any(|(n, _)| n == rest)
                && !registry
                    .units
                    .iter()
                    .filter(|u| u.prefixed_names)
                    .flat_map(|u| &u.names)
                    .any(|n| rest.ends_with(n.as_str()))
            {
                let mut out = prefix.symbol.clone();
                out.push_str(&expand(rest, registry)?);
                return Some(out);
            }
        }
    }
    if ends_in_name(symbol, registry) {
        return None;
    }
    Some(symbol.into())
}

/// Whether a symbol ends in a unit's name, or a prefix spelt out, after
/// other letters: `xohm`, `kdegC`.
fn ends_in_name(symbol: &str, registry: &UnitRegistry) -> bool {
    registry
        .names()
        .any(|(name, _)| symbol.len() > name.len() && symbol.ends_with(name))
}

/// The error for a symbol that ends in a name it cannot be read with:
/// `xohm`, `kdegC`. It points at the symbol, which starts at `start` in the
/// unit's text.
fn unknown_name(symbol: &str, start: usize, registry: &UnitRegistry) -> UnitError {
    let (name, unit) = registry
        .names()
        .filter(|(name, _)| symbol.len() > name.len() && symbol.ends_with(name))
        .max_by_key(|(name, _)| name.len())
        .expect("the symbol ends in a name");
    let prefix = &symbol[..symbol.len() - name.len()];
    let (message, hint) = if unit.is_some_and(|u| u.prefixed_names) {
        (
            format!("`{prefix}` is not an SI prefix of `{name}`"),
            format!(
                "write an SI prefix before `{name}`: `k{name}`, `M{name}`, `m{name}`, `micro{name}`"
            ),
        )
    } else {
        (
            format!("`{name}` takes no prefix, so `{symbol}` is not a unit"),
            format!("write `{name}` alone, or separate the factors with spaces"),
        )
    };
    UnitError {
        message: message.into(),
        hint: Some(hint.into()),
        range: start..start + symbol.len(),
    }
}

impl Display for Unit {
    /// The unit as [`Unit::parse`] reads it back: `kg m^2 s^-1`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (i, factor) in self.factors.iter().enumerate() {
            if i > 0 {
                f.write_char(' ')?;
            }
            f.write_str(&factor.symbol)?;
            if factor.power != 1 {
                write!(f, "^{}", factor.power)?;
            }
        }
        Ok(())
    }
}

impl Debug for Unit {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Unit({self})")
    }
}
