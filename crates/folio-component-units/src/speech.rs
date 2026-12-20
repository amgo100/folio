//! What speech says for a quantity's unit and a constant (SPEC §8.1,
//! §12.4): unit words in English and Polish, in the number and case the
//! value before them asks for, read from the project's registry.

use folio_component::Decimal;

use crate::registry::{UnitRegistry, UnitWords};
use crate::unit::Unit;

/// A language speech says words in.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) enum Lang {
    /// English.
    English,
    /// Polish.
    Polish,
}

/// How many a number counts, for the grammar of the unit after it.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) enum Count {
    /// Exactly one.
    One,
    /// A whole number whose Polish noun takes the nominative plural (2–4,
    /// 22–24, …).
    Few,
    /// Any other whole number.
    Many,
    /// A number with a fractional part or a power of ten.
    Fraction,
}

pub(crate) fn count(number: &Decimal) -> Count {
    if !number.frac.is_empty() || number.exponent.is_some() {
        return Count::Fraction;
    }
    let int = number.int.as_str();
    if int == "1" && !number.negative {
        return Count::One;
    }
    let last = int.bytes().last().unwrap_or(b'0');
    let tens = int.len() >= 2 && int.as_bytes()[int.len() - 2] == b'1';
    if matches!(last, b'2'..=b'4') && !tens {
        Count::Few
    } else {
        Count::Many
    }
}

/// A unit in words: its factors with positive powers, then "per" those
/// with negative ones. The first is in the number the count asks for.
pub(crate) fn unit_words(
    unit: &Unit,
    count: Option<Count>,
    lang: Lang,
    registry: &UnitRegistry,
) -> String {
    let mut out: Vec<String> = Vec::new();
    let positive: Vec<_> = unit.factors.iter().filter(|f| f.power > 0).collect();
    let negative: Vec<_> = unit.factors.iter().filter(|f| f.power < 0).collect();
    for (i, factor) in positive.iter().enumerate() {
        // Only the last unit before "per" takes the number of the count:
        // "newton metres", "niutonometry".
        let form = if i + 1 == positive.len() {
            count.map_or(Form::Singular, |c| Form::after(c, lang))
        } else {
            Form::Singular
        };
        out.push(unit_name(&factor.symbol, form, lang, registry));
        if let Some(power) = power_words(factor.power, lang) {
            out.push(power);
        }
    }
    if !negative.is_empty() {
        for factor in negative {
            out.push(
                match lang {
                    Lang::English => "per",
                    Lang::Polish => "na",
                }
                .to_owned(),
            );
            let form = match lang {
                Lang::English => Form::Singular,
                Lang::Polish => Form::Accusative,
            };
            out.push(unit_name(&factor.symbol, form, lang, registry));
            if let Some(power) = power_words(-factor.power, lang) {
                out.push(power);
            }
        }
    }
    out.join(" ")
}

/// The words for a unit's power: none for 1.
fn power_words(power: i32, lang: Lang) -> Option<String> {
    Some(match (power, lang) {
        (1, _) => return None,
        (2, Lang::English) => "squared".to_owned(),
        (3, Lang::English) => "cubed".to_owned(),
        (2, Lang::Polish) => "do kwadratu".to_owned(),
        (3, Lang::Polish) => "do sześcianu".to_owned(),
        (n, Lang::English) => format!("to the power {n}"),
        (n, Lang::Polish) => format!("do potęgi {n}"),
    })
}

/// The grammatical form of a unit's name.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Form {
    Singular,
    /// English plural; Polish nominative plural (2–4).
    Plural,
    /// Polish genitive plural (5 and more).
    GenitivePlural,
    /// Polish genitive singular (a fraction).
    GenitiveSingular,
    /// Polish accusative singular (after "na").
    Accusative,
}

impl Form {
    fn after(count: Count, lang: Lang) -> Self {
        match (lang, count) {
            (_, Count::One) => Self::Singular,
            (Lang::English, _) => Self::Plural,
            (Lang::Polish, Count::Few) => Self::Plural,
            (Lang::Polish, Count::Many) => Self::GenitivePlural,
            (Lang::Polish, Count::Fraction) => Self::GenitiveSingular,
        }
    }
}

/// A unit's name in a form: the unit's own name where the symbol is one,
/// else a prefix's and a unit's, else the symbol as it is.
fn unit_name(symbol: &str, form: Form, lang: Lang, registry: &UnitRegistry) -> String {
    let named = |symbol: &str| registry.unit(symbol).and_then(|u| u.words.as_ref());
    let say = |words: &UnitWords| -> String {
        match (lang, &words.polish) {
            (Lang::Polish, Some(pl)) => match form {
                Form::Singular => &pl[0],
                Form::GenitiveSingular => &pl[1],
                Form::Plural => &pl[2],
                Form::GenitivePlural => &pl[3],
                Form::Accusative => &pl[4],
            }
            .to_string(),
            _ => match form {
                // Polish forms that have no Polish words say the English
                // name, in the number English says: a fraction is plural.
                Form::Singular | Form::Accusative => words.english.to_string(),
                Form::Plural | Form::GenitivePlural | Form::GenitiveSingular => {
                    words.english_plural.to_string()
                }
            },
        }
    };
    if let Some(words) = named(symbol) {
        return say(words);
    }
    for prefix in &registry.prefixes {
        if let Some(rest) = symbol.strip_prefix(prefix.symbol.as_str())
            && let Some(words) = named(rest)
            && let Some(phrase) = &prefix.words
        {
            let prefix = match (lang, &phrase.polish) {
                (Lang::Polish, Some(pl)) => pl,
                _ => &phrase.english,
            };
            return format!("{prefix}{}", say(words));
        }
    }
    symbol.to_owned()
}

