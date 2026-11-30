//! The two-letter language codes of ISO 639-1, which a language tag's
//! primary subtag is checked against (SPEC §4.5, D-591-1).

/// The codes of ISO 639-1, sorted, without those it has withdrawn
/// (`in`, `iw`, `ji`, `jw`, `mo`, `sh`, `bh`).
const ISO_639_1: [&str; 183] = [
    "aa", "ab", "ae", "af", "ak", "am", "an", "ar", "as", "av", "ay", "az", "ba", "be", "bg", "bi",
    "bm", "bn", "bo", "br", "bs", "ca", "ce", "ch", "co", "cr", "cs", "cu", "cv", "cy", "da", "de",
    "dv", "dz", "ee", "el", "en", "eo", "es", "et", "eu", "fa", "ff", "fi", "fj", "fo", "fr", "fy",
    "ga", "gd", "gl", "gn", "gu", "gv", "ha", "he", "hi", "ho", "hr", "ht", "hu", "hy", "hz", "ia",
    "id", "ie", "ig", "ii", "ik", "io", "is", "it", "iu", "ja", "jv", "ka", "kg", "ki", "kj", "kk",
    "kl", "km", "kn", "ko", "kr", "ks", "ku", "kv", "kw", "ky", "la", "lb", "lg", "li", "ln", "lo",
    "lt", "lu", "lv", "mg", "mh", "mi", "mk", "ml", "mn", "mr", "ms", "mt", "my", "na", "nb", "nd",
    "ne", "ng", "nl", "nn", "no", "nr", "nv", "ny", "oc", "oj", "om", "or", "os", "pa", "pi", "pl",
    "ps", "pt", "qu", "rm", "rn", "ro", "ru", "rw", "sa", "sc", "sd", "se", "sg", "si", "sk", "sl",
    "sm", "sn", "so", "sq", "sr", "ss", "st", "su", "sv", "sw", "ta", "te", "tg", "th", "ti", "tk",
    "tl", "tn", "to", "tr", "ts", "tt", "tw", "ty", "ug", "uk", "ur", "uz", "ve", "vi", "vo", "wa",
    "wo", "xh", "yi", "yo", "za", "zh", "zu",
];

/// Whether the primary subtag of a language tag is a language code: one of
/// ISO 639-1 for two letters, in any case. A code of three letters is taken
/// as one of ISO 639-2 or 639-3, which list thousands; it is not checked.
pub(crate) fn is_language(primary: &str) -> bool {
    match primary.len() {
        2 => ISO_639_1
            .binary_search(&primary.to_ascii_lowercase().as_str())
            .is_ok(),
        _ => true,
    }
}

/// The warning for a language tag whose primary subtag is not a language
/// code, if it is not: the tag is still used, with no rules of its own.
pub(crate) fn unknown_language(tag: &str) -> Option<ecow::EcoString> {
    let primary = tag.split('-').next().unwrap_or_default();
    if is_language(primary) {
        return None;
    }
    let what = if primary == tag {
        ecow::eco_format!("`{tag}`")
    } else {
        ecow::eco_format!("`{primary}` in `{tag}`")
    };
    Some(ecow::eco_format!(
        "{what} is not a language code of ISO 639, so Folio knows no rules for it"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert!(ISO_639_1.windows(2).all(|w| w[0] < w[1]));
        for code in ["en", "PL", "de", "uk", "zh"] {
            assert!(is_language(code), "{code}");
        }
        for code in ["xx", "pk", "sh", "qq"] {
            assert!(!is_language(code), "{code}");
        }
        assert!(is_language("fil"));
        assert!(unknown_language("en-GB").is_none());
        assert!(unknown_language("xx-ZZ").is_some());
    }
}
