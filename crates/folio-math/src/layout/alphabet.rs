//! Math alphabets (SPEC §8.2): letters and digits mapped to the
//! Mathematical Alphanumeric Symbols of Unicode, which math fonts draw in
//! each style.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::MathVariant;

/// The style a character is set in.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(crate) enum Alphabet {
    Upright,
    Italic,
    Bold,
    BoldItalic,
    Script,
    Fraktur,
    DoubleStruck,
    SansSerif,
    Monospace,
}

/// Every alphabet.
pub(crate) const ALPHABETS: [Alphabet; 9] = [
    Alphabet::Upright,
    Alphabet::Italic,
    Alphabet::Bold,
    Alphabet::BoldItalic,
    Alphabet::Script,
    Alphabet::Fraktur,
    Alphabet::DoubleStruck,
    Alphabet::SansSerif,
    Alphabet::Monospace,
];

impl Alphabet {
    /// The alphabet of a variant written in the source.
    pub(crate) fn of(variant: MathVariant) -> Self {
        match variant {
            MathVariant::Upright => Self::Upright,
            MathVariant::Italic => Self::Italic,
            MathVariant::Bold => Self::Bold,
            MathVariant::Calligraphic => Self::Script,
            MathVariant::Fraktur => Self::Fraktur,
            MathVariant::DoubleStruck => Self::DoubleStruck,
            MathVariant::SansSerif => Self::SansSerif,
            MathVariant::Monospace => Self::Monospace,
        }
    }
}

/// The alphabet a variable is set in without a variant: italic for Latin
/// letters and lowercase Greek, upright for uppercase Greek and anything
/// else, as TeX sets them.
pub(crate) fn auto(c: char) -> Alphabet {
    match c {
        'a'..='z' | 'A'..='Z' | 'ı' | 'ȷ' => Alphabet::Italic,
        'α'..='ω' | 'ϵ' | 'ϑ' | 'ϰ' | 'ϕ' | 'ϱ' | 'ϖ' | '∂' => Alphabet::Italic,
        _ => Alphabet::Upright,
    }
}

/// A text with each character mapped to an alphabet.
pub(crate) fn style(text: &str, alphabet: impl Fn(char) -> Alphabet) -> String {
    text.chars().map(|c| map(c, alphabet(c))).collect()
}

/// A character in an alphabet, or itself where the alphabet has no form
/// of it.
pub(crate) fn map(c: char, alphabet: Alphabet) -> char {
    use Alphabet as A;
    let latin = |upper: u32, lower: u32| -> Option<u32> {
        match c {
            'A'..='Z' => Some(upper + (c as u32 - 'A' as u32)),
            'a'..='z' => Some(lower + (c as u32 - 'a' as u32)),
            _ => None,
        }
    };
    let digits = |zero: u32| -> Option<u32> {
        c.to_digit(10)
            .filter(|_| c.is_ascii_digit())
            .map(|d| zero + d)
    };
    let mapped = match alphabet {
        A::Upright => None,
        A::Italic => match c {
            'h' => Some(0x210E),
            'ı' => Some(0x1D6A4),
            'ȷ' => Some(0x1D6A5),
            _ => latin(0x1D434, 0x1D44E).or_else(|| greek(c, 0x1D6E2, 0x1D6FC)),
        },
        A::Bold => latin(0x1D400, 0x1D41A)
            .or_else(|| greek(c, 0x1D6A8, 0x1D6C2))
            .or_else(|| digits(0x1D7CE)),
        A::BoldItalic => latin(0x1D468, 0x1D482).or_else(|| greek(c, 0x1D71C, 0x1D736)),
        A::Script => match c {
            'B' => Some(0x212C),
            'E' => Some(0x2130),
            'F' => Some(0x2131),
            'H' => Some(0x210B),
            'I' => Some(0x2110),
            'L' => Some(0x2112),
            'M' => Some(0x2133),
            'R' => Some(0x211B),
            'e' => Some(0x212F),
            'g' => Some(0x210A),
            'o' => Some(0x2134),
            _ => latin(0x1D49C, 0x1D4B6),
        },
        A::Fraktur => match c {
            'C' => Some(0x212D),
            'H' => Some(0x210C),
            'I' => Some(0x2111),
            'R' => Some(0x211C),
            'Z' => Some(0x2128),
            _ => latin(0x1D504, 0x1D51E),
        },
        A::DoubleStruck => match c {
            'C' => Some(0x2102),
            'H' => Some(0x210D),
            'N' => Some(0x2115),
            'P' => Some(0x2119),
            'Q' => Some(0x211A),
            'R' => Some(0x211D),
            'Z' => Some(0x2124),
            _ => latin(0x1D538, 0x1D552).or_else(|| digits(0x1D7D8)),
        },
        A::SansSerif => latin(0x1D5A0, 0x1D5BA).or_else(|| digits(0x1D7E2)),
        A::Monospace => latin(0x1D670, 0x1D68A).or_else(|| digits(0x1D7F6)),
    };
    mapped.and_then(char::from_u32).unwrap_or(c)
}

/// A character of a formula in bold, whatever alphabet it is mapped to:
/// `𝒙` for `𝑥`, `𝟐` for `2`. Itself where Unicode has no bold form of it,
/// as for operators, brackets and double-struck letters.
pub(crate) fn bolder(c: char) -> char {
    // The bold script, Fraktur and sans-serif alphabets, which no variant
    // of the source names: where their capitals and their digits start.
    let offset = match c {
        '\u{1D7E2}'..='\u{1D7EB}' => 0x1D7EC - 0x1D7E2,
        '\u{1D5A0}'..='\u{1D5D3}' => 0x1D5D4 - 0x1D5A0,
        // The micro sign of units, a character apart from the letter mu.
        '\u{B5}' => 0x1D6CD - 0xB5,
        _ => 0,
    };
    if offset > 0 {
        return char::from_u32(c as u32 + offset).unwrap_or(c);
    }
    let plain = unmap(c);
    let latin = |upper: u32| match plain {
        'A'..='Z' => char::from_u32(upper + (plain as u32 - 'A' as u32)),
        'a'..='z' => char::from_u32(upper + 26 + (plain as u32 - 'a' as u32)),
        _ => None,
    };
    if c == plain {
        return map(c, Alphabet::Bold);
    }
    let is = |alphabet| map(plain, alphabet) == c;
    if is(Alphabet::Italic) {
        // Without a form of its own, such as a dotless `i`, it stays.
        match map(plain, Alphabet::BoldItalic) {
            bold if bold != plain => bold,
            _ => c,
        }
    } else if is(Alphabet::Script) {
        latin(0x1D4D0).unwrap_or(c)
    } else if is(Alphabet::Fraktur) {
        latin(0x1D56C).unwrap_or(c)
    } else {
        c
    }
}

/// The character that [`map`] maps to `c` in some alphabet, or `c` itself:
/// `x` for `𝑥`.
pub(crate) fn unmap(c: char) -> char {
    static PLAIN: LazyLock<HashMap<char, char>> = LazyLock::new(|| {
        let letters = ('A'..='Z').chain('a'..='z').chain('0'..='9');
        let greek = ('Α'..='ω').chain("ıȷϴ∇∂ϵϑϰϕϱϖ".chars());
        letters
            .chain(greek)
            .flat_map(|plain| ALPHABETS.map(|alphabet| (map(plain, alphabet), plain)))
            .filter(|(mapped, plain)| mapped != plain)
            .collect()
    });
    // No letter below the letterlike symbols is mapped to.
    if c < '\u{2100}' {
        return c;
    }
    PLAIN.get(&c).copied().unwrap_or(c)
}

/// A Greek letter in a math alphabet whose capitals start at `upper` and
/// whose small letters start at `lower`.
fn greek(c: char, upper: u32, lower: u32) -> Option<u32> {
    let code = c as u32;
    match c {
        'Α'..='Ω' => Some(upper + (code - 0x391)),
        'ϴ' => Some(upper + 17),
        '∇' => Some(upper + 25),
        'α'..='ω' => Some(lower + (code - 0x3B1)),
        '∂' => Some(lower + 25),
        'ϵ' => Some(lower + 26),
        'ϑ' => Some(lower + 27),
        'ϰ' => Some(lower + 28),
        'ϕ' => Some(lower + 29),
        'ϱ' => Some(lower + 30),
        'ϖ' => Some(lower + 31),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_map_to_their_alphabets() {
        assert_eq!(map('x', Alphabet::Italic), '𝑥');
        assert_eq!(map('h', Alphabet::Italic), 'ℎ');
        assert_eq!(map('R', Alphabet::DoubleStruck), 'ℝ');
        assert_eq!(map('L', Alphabet::Script), 'ℒ');
        assert_eq!(map('F', Alphabet::Bold), '𝐅');
        assert_eq!(map('α', Alphabet::Italic), '𝛼');
        assert_eq!(map('Ω', Alphabet::Italic), '𝛺');
        assert_eq!(map('2', Alphabet::Bold), '𝟐');
        assert_eq!(map('2', Alphabet::Italic), '2');
        assert_eq!(map('+', Alphabet::Bold), '+');
        assert_eq!(auto('Γ'), Alphabet::Upright);
        for (c, bold) in "x2ΔΩµ𝑥ℎ𝛼𝛺ℒ𝒜𝒶ℭ𝔤𝖠𝟤".chars().zip("𝐱𝟐𝚫𝛀𝛍𝒙𝒉𝜶𝜴𝓛𝓐𝓪𝕮𝖌𝗔𝟮".chars())
        {
            assert_eq!(bolder(c), bold, "{c}");
        }
        for c in "𝐱𝟐𝒙ℝ𝟚𝚡𝚤+=(×.,Ż".chars() {
            assert_eq!(bolder(c), c, "{c} has no bolder form");
        }
        assert_eq!(auto('γ'), Alphabet::Italic);
    }
}
