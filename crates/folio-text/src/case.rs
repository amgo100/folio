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
pub fn map(c: char, case: Case, lang: Option<&Lang>, mut out: impl FnMut(char)) {
    let turkic = lang.is_some_and(|l| matches!(l.primary(), "tr" | "az"));
    match case {
        Case::AsWritten => out(c),
        Case::Upper if turkic && c == 'i' => out('\u{130}'),
        Case::Lower if turkic && c == 'I' => out('\u{131}'),
        Case::Lower if turkic && c == '\u{130}' => out('i'),
        Case::Upper => c.to_uppercase().for_each(out),
        Case::Lower => c.to_lowercase().for_each(out),
    }
}

/// `text` in `case`, in the language `lang`.
pub fn transform(text: &str, case: Case, lang: Option<&Lang>) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        map(c, case, lang, |m| out.push(m));
    }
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
    }
}
