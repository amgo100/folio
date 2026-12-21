//! Letter case (D-1339-1): the characters text is shaped as when a
//! stylesheet sets `text-transform`, by the rules of its language. The
//! paragraph's text stays as written; only the glyphs change.

use crate::lang::Lang;

/// The case text is set in.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum Case {
    /// As written.
    #[default]
    AsWritten,
    /// In capitals.
    Upper,
    /// In small letters.
    Lower,
}

/// Calls `out` with each character that `c` is set as in `case`, in the
/// language `lang`: Turkish and Azerbaijani pair dotted and dotless i
/// (`i` and `İ`, `ı` and `I`); other languages take Unicode's default case
/// mappings, by which one character may become several (`ß` → `SS`).
/// `final_sigma` says that a capital sigma ends a word, where its small
/// letter is `ς` ([`ends_word`]).
pub fn map(c: char, case: Case, lang: Option<&Lang>, final_sigma: bool, mut out: impl FnMut(char)) {
    let turkic = lang.is_some_and(|l| matches!(l.primary(), "tr" | "az"));
    match case {
        Case::AsWritten => out(c),
        Case::Upper if turkic && c == 'i' => out('\u{130}'),
        Case::Lower if turkic && c == 'I' => out('\u{131}'),
        Case::Lower if turkic && c == '\u{130}' => out('i'),
        Case::Lower if c == 'Σ' && final_sigma => out('ς'),
        Case::Upper => c.to_uppercase().for_each(out),
        Case::Lower => c.to_lowercase().for_each(out),
    }
}

/// Whether the character at `at` in `text` ends a word, as Unicode's
/// Final_Sigma condition reads it: a letter comes before it and none
/// after it, past the accents and apostrophes a word holds.
pub fn ends_word(text: &str, at: usize) -> bool {
    // Apostrophes, the soft hyphen and the combining diacritical marks
    // that accents are written with.
    let ignorable = |c: char| {
        matches!(
            c,
            '\'' | '\u{2019}' | '\u{AD}' | '\u{B7}' | '\u{300}'..='\u{36F}'
        )
    };
    let Some(c) = text[at..].chars().next() else {
        return false;
    };
    let before = text[..at].chars().rev().find(|c| !ignorable(*c));
    let after = text[at + c.len_utf8()..].chars().find(|c| !ignorable(*c));
    before.is_some_and(char::is_alphabetic) && !after.is_some_and(char::is_alphabetic)
}

/// Calls `out` with each character of `text[range]` in `case`, in the
/// language `lang`, with the offset in `text` of the character it is
/// written as; the text around the range decides where a word ends.
pub fn map_range(
    text: &str,
    range: std::ops::Range<usize>,
    case: Case,
    lang: Option<&Lang>,
    mut out: impl FnMut(char, usize),
) {
    for (i, c) in text[range.clone()].char_indices() {
        let at = range.start + i;
        let final_sigma = case == Case::Lower && c == 'Σ' && ends_word(text, at);
        map(c, case, lang, final_sigma, |m| out(m, at));
    }
}

/// `text` in `case`, in the language `lang`.
pub fn transform(text: &str, case: Case, lang: Option<&Lang>) -> String {
    transform_range(text, 0..text.len(), case, lang)
}

/// The letters of `range` of `text` in `case`, with the text around the
/// range deciding where its words end (a final sigma before a cut that
/// falls inside a word stays `σ`).
pub fn transform_range(
    text: &str,
    range: std::ops::Range<usize>,
    case: Case,
    lang: Option<&Lang>,
) -> String {
    let mut out = String::with_capacity(range.len());
    map_range(text, range, case, lang, |m, _| out.push(m));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cases_follow_the_language() {
        let tr = Lang::new("tr").unwrap();
        let en = Lang::new("en").unwrap();
        assert_eq!(transform("Straße", Case::Upper, Some(&en)), "STRASSE");
        assert_eq!(transform("istanbul", Case::Upper, Some(&tr)), "İSTANBUL");
        assert_eq!(transform("istanbul", Case::Upper, Some(&en)), "ISTANBUL");
        assert_eq!(transform("ISPARTA", Case::Lower, Some(&tr)), "ısparta");
        assert_eq!(transform("Zażółć", Case::Upper, None), "ZAŻÓŁĆ");
        assert_eq!(transform("KEY", Case::Lower, None), "key");
        assert_eq!(transform("Key", Case::AsWritten, None), "Key");
        // Sigma at the end of a word is final.
        let el = Lang::new("el").unwrap();
        assert_eq!(
            transform("ΟΔΟΣ ΣΟΦΟΣ.", Case::Lower, Some(&el)),
            "οδος σοφος."
        );
        assert_eq!(transform("Σ", Case::Lower, Some(&el)), "σ");
    }
}
