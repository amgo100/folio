//! Numbering patterns (SPEC §5.1, §5.2): the strings of `numbering`, such as
//! `"1."`, `"(a)"`, `"i"` or `"1.1"`, which format a counter's values.
//!
//! A pattern is text with counting symbols in it: `1` (1, 2, 3), `a` and `A`
//! (a, b, …, z, aa), `i` and `I` (roman numerals) and `*` (*, †, ‡, §, ¶,
//! ‖, then doubled). A letter is a symbol only where no other letter stands
//! next to it, so words can surround the number (`"Task 1."`). The first
//! symbol formats the first value, the second the second, and the last
//! symbol formats every value after; the text before a symbol separates
//! its value from the one before, and the text after the last symbol ends
//! the number. A value past the symbols is separated by the text before
//! the last symbol where there are two symbols or more, and by `.`
//! otherwise: `"1."` formats the values 2 and 3 as `2.3.`, `"(1)"` as
//! `(2.3)`, and `"1.a"` as `2.c`. A pattern without a counting symbol is
//! shown as it is.

use ecow::{EcoString, eco_format};
use folio_component::roman;

/// A parsed numbering pattern.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Pattern {
    /// Each counting symbol with the text before it.
    pieces: Vec<(EcoString, Symbol)>,
    /// The text after the last symbol.
    suffix: EcoString,
}

/// A counting symbol, or the text that stands in place of one.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Symbol {
    Arabic,
    LowerLatin,
    UpperLatin,
    LowerRoman,
    UpperRoman,
    Symbols,
    /// Text shown whatever the value: the number of a chapter
    /// ([`Pattern::within`]).
    Text(EcoString),
}

impl Symbol {
    fn of(c: char) -> Option<Self> {
        Some(match c {
            '1' => Self::Arabic,
            'a' => Self::LowerLatin,
            'A' => Self::UpperLatin,
            'i' => Self::LowerRoman,
            'I' => Self::UpperRoman,
            '*' => Self::Symbols,
            _ => return None,
        })
    }

    /// Formats a value. Zero, which a heading level that was skipped has,
    /// is `0` in every system.
    fn format(&self, n: u64) -> EcoString {
        if let Self::Text(text) = self {
            return text.clone();
        }
        if n == 0 {
            return "0".into();
        }
        match self {
            Self::Text(text) => text.clone(),
            Self::Arabic => eco_format!("{n}"),
            Self::LowerLatin => latin(n, b'a'),
            Self::UpperLatin => latin(n, b'A'),
            Self::LowerRoman => roman(n).to_lowercase(),
            Self::UpperRoman => roman(n),
            Self::Symbols => {
                const SYMBOLS: [char; 6] = ['*', '†', '‡', '§', '¶', '‖'];
                let len = SYMBOLS.len() as u64;
                let symbol = SYMBOLS[((n - 1) % len) as usize];
                // Far beyond any document's notes: shown as a number.
                let times = (n - 1) / len + 1;
                if times > 8 {
                    return eco_format!("{n}");
                }
                std::iter::repeat_n(symbol, times as usize).collect()
            }
        }
    }
}

/// `n` in bijective base 26: a, …, z, aa, ab, …
fn latin(mut n: u64, a: u8) -> EcoString {
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push(char::from(a + (n % 26) as u8));
        n /= 26;
    }
    letters.iter().rev().copied().collect()
}

impl Pattern {
    /// Parses a pattern. Every string is a pattern.
    pub fn parse(text: &str) -> Self {
        let mut pieces = Vec::new();
        let mut current = EcoString::new();
        for (_, c, symbol) in symbols(text) {
            match symbol {
                Some(symbol) => pieces.push((std::mem::take(&mut current), symbol)),
                None => current.push(c),
            }
        }
        Self {
            pieces,
            suffix: current,
        }
    }

    /// Whether the pattern has a counting symbol, so that it shows the
    /// values; one without is shown as written.
    pub fn counts(&self) -> bool {
        !self.pieces.is_empty()
    }

    /// The pattern for the values of a counter that `counters-within` counts
    /// in a chapter (SPEC §4.5): the first `levels` values are the chapter's,
    /// whose number shows as `chapter`, and the last is the counter's own,
    /// which the last symbol formats. The text before the last symbol
    /// separates them, or `.` where the pattern has one symbol: in chapter
    /// B, `"(1)"` formats its third as `(B.3)` and `"1-a"` as `B-c`.
    pub fn within(&self, levels: usize, chapter: &str) -> Self {
        let (Some((before, _)), Some((_, own))) = (self.pieces.first(), self.pieces.last()) else {
            return self.clone();
        };
        let mut pieces = vec![(before.clone(), Symbol::Text(chapter.into()))];
        // The chapter's number stands for all its values.
        pieces.extend((1..levels).map(|_| (EcoString::new(), Symbol::Text(EcoString::new()))));
        pieces.push((self.separator(), own.clone()));
        Self {
            pieces,
            suffix: self.suffix.clone(),
        }
    }

    /// The pattern for the counter's own value alone, without the chapter's
    /// that [`Pattern::within`] sets before it: `"(1-a)"` gives *(b)*.
    pub fn alone(&self) -> Self {
        let (Some((before, _)), Some((_, own))) = (self.pieces.first(), self.pieces.last()) else {
            return self.clone();
        };
        Self {
            pieces: vec![(before.clone(), own.clone())],
            suffix: self.suffix.clone(),
        }
    }

    /// What separates a value past the symbols from the one before.
    fn separator(&self) -> EcoString {
        match &self.pieces[..] {
            [_, .., (before, _)] if !before.is_empty() => before.clone(),
            _ => ".".into(),
        }
    }

    /// Formats a counter's values, as an element shows its number:
    /// `"(a)"` formats 2 as `(b)`.
    pub fn format(&self, values: &[u64]) -> EcoString {
        self.apply(values, false)
    }

    /// Formats a counter's values without the text before the first symbol
    /// and after the last, as a reference shows the number: `"(a)"` formats
    /// 2 as `b`, and `"1."` formats 1 and 2 as `1.2`.
    pub fn format_trimmed(&self, values: &[u64]) -> EcoString {
        self.apply(values, true)
    }

    fn apply(&self, values: &[u64], trimmed: bool) -> EcoString {
        let Some((_, last)) = self.pieces.last() else {
            return self.suffix.clone();
        };
        let separator = self.separator();
        let mut out = EcoString::new();
        for (i, &n) in values.iter().enumerate() {
            let (prefix, symbol) = match self.pieces.get(i) {
                Some((prefix, symbol)) => (prefix, symbol),
                None => (&separator, last),
            };
            if i > 0 || !trimmed {
                out.push_str(prefix);
            }
            out.push_str(&symbol.format(n));
        }
        if !trimmed {
            out.push_str(&self.suffix);
        }
        out
    }
}

/// Each character of a pattern, with where it starts, and the counting
/// symbol it is, if it is one.
fn symbols(text: &str) -> impl Iterator<Item = (usize, char, Option<Symbol>)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    (0..chars.len()).map(move |i| {
        let letter = |j: Option<usize>| {
            j.and_then(|j| chars.get(j))
                .is_some_and(|(_, c)| c.is_alphabetic())
        };
        let (at, c) = chars[i];
        let in_word = c.is_alphabetic() && (letter(i.checked_sub(1)) || letter(Some(i + 1)));
        (at, c, Symbol::of(c).filter(|_| !in_word))
    })
}

/// A pattern for one value (`page-numbering`, SPEC §7.1, D-881-1): its last
/// counting symbol counts, and everything around it is text, so that
/// `"A-1"` gives A-1, A-2.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct PagePattern<'a> {
    /// The text before the number.
    pub prefix: &'a str,
    /// The counting symbol: `1`, `a`, `A`, `i`, `I` or `*`.
    pub symbol: char,
    /// The text after the number.
    pub suffix: &'a str,
}

impl<'a> PagePattern<'a> {
    /// Parses a pattern; `None` for one without a counting symbol.
    pub fn parse(text: &'a str) -> Option<Self> {
        let (at, symbol, _) = symbols(text).filter(|(.., s)| s.is_some()).last()?;
        Some(Self {
            prefix: &text[..at],
            symbol,
            suffix: &text[at + symbol.len_utf8()..],
        })
    }

    /// The number of the page counted `n`.
    pub fn format(&self, n: u64) -> EcoString {
        eco_format!("{}{}{}", self.prefix, self.number(n), self.suffix)
    }

    /// The number alone, without the text around it.
    pub fn number(&self, n: u64) -> EcoString {
        Symbol::of(self.symbol).map_or_else(EcoString::new, |s| s.format(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(pattern: &str, values: &[u64]) -> String {
        Pattern::parse(pattern).format(values).to_string()
    }

    fn trimmed(pattern: &str, values: &[u64]) -> String {
        Pattern::parse(pattern).format_trimmed(values).to_string()
    }

    #[test]
    fn patterns() {
        assert_eq!(format("1.", &[3]), "3.");
        assert_eq!(format("1.", &[2, 3]), "2.3.");
        assert_eq!(format("1.1", &[2, 3, 4]), "2.3.4");
        assert_eq!(format("1.1", &[2]), "2");
        assert_eq!(format("1", &[1, 2]), "1.2");
        assert_eq!(format("(1)", &[2, 1]), "(2.1)");
        assert_eq!(format("1)", &[2, 1]), "2.1)");
        assert_eq!(format("I.", &[1, 2]), "I.II.");
        assert_eq!(format("Task 1.", &[3]), "Task 3.");
        assert_eq!(format("Question i", &[4]), "Question iv");
        assert_eq!(format("(a)", &[2]), "(b)");
        assert_eq!(format("1.a)", &[2, 3]), "2.c)");
        assert_eq!(format("i", &[4]), "iv");
        assert_eq!(format("I.", &[1994]), "MCMXCIV.");
        assert_eq!(format("A", &[28]), "AB");
        assert_eq!(format("a", &[26]), "z");
        assert_eq!(format("*", &[2]), "†");
        assert_eq!(format("*", &[8]), "††");
        assert_eq!(format("1.", &[0, 2]), "0.2.");
        assert_eq!(format("§", &[1]), "§");
        assert_eq!(format("", &[1]), "");
    }

    #[test]
    fn trimmed_patterns() {
        assert_eq!(trimmed("1.", &[3]), "3");
        assert_eq!(trimmed("1.", &[2, 3]), "2.3");
        assert_eq!(trimmed("(a)", &[2]), "b");
        assert_eq!(trimmed("(1)", &[4]), "4");
        assert_eq!(trimmed("1.1", &[1, 2]), "1.2");
        assert_eq!(trimmed("(1)", &[2, 1]), "2.1");
    }

    #[test]
    fn numbers_within_a_chapter() {
        let within = |pattern: &str, levels, chapter, values: &[u64]| {
            let pattern = Pattern::parse(pattern).within(levels, chapter);
            (
                pattern.format(values).to_string(),
                pattern.format_trimmed(values).to_string(),
            )
        };
        let both = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(within("1", 1, "2", &[2, 3]), both("2.3", "2.3"));
        assert_eq!(within("(1)", 1, "B", &[2, 3]), both("(B.3)", "B.3"));
        assert_eq!(within("1-a.", 1, "IV", &[4, 3]), both("IV-c.", "IV-c"));
        assert_eq!(within("1.1", 2, "2.3", &[2, 3, 1]), both("2.3.1", "2.3.1"));
        assert_eq!(Pattern::parse("(1-a)").alone().format(&[2]), "(b)");
        assert_eq!(within("§", 1, "2", &[2, 3]), both("§", "§"));
    }

    #[test]
    fn page_patterns_count_with_their_last_symbol() {
        let page = |pattern, n| PagePattern::parse(pattern).map(|p| p.format(n).to_string());
        assert_eq!(page("i", 4).as_deref(), Some("iv"));
        assert_eq!(page("A-1", 4).as_deref(), Some("A-4"));
        assert_eq!(page("(a)", 2).as_deref(), Some("(b)"));
        assert_eq!(page("Załącznik 1", 3).as_deref(), Some("Załącznik 3"));
        assert_eq!(page("Cover", 1), None);
        assert_eq!(page("", 1), None);
    }

    #[test]
    fn large_numbers() {
        assert_eq!(format("i", &[4000]), "4000");
        assert_eq!(format("*", &[100]), "100");
        assert_eq!(format("a", &[u64::MAX]).len(), 14);
    }
}
