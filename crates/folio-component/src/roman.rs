//! Roman numerals, as every counter and target writes them.

use ecow::{EcoString, eco_format};

/// The largest number written in roman numerals; larger ones are written in
/// digits.
pub const MAX_ROMAN: u64 = 3999;

/// `n` in upper-case roman numerals up to [`MAX_ROMAN`], and in digits above
/// it. Zero, which the numerals do not have, is empty.
pub fn roman(mut n: u64) -> EcoString {
    if n > MAX_ROMAN {
        return eco_format!("{n}");
    }
    const TABLE: [(u64, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = EcoString::new();
    for (value, letters) in TABLE {
        while n >= value {
            out.push_str(letters);
            n -= value;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numerals_end_at_3999() {
        assert_eq!(roman(0), "");
        assert_eq!(roman(4), "IV");
        assert_eq!(roman(1994), "MCMXCIV");
        assert_eq!(roman(3999), "MMMCMXCIX");
        assert_eq!(roman(4000), "4000");
        assert_eq!(roman(u64::MAX), "18446744073709551615");
    }
}
