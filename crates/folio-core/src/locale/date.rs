//! How dates are written (SPEC §4.4, D-594-1): the named forms `long`,
//! `numeric` and `iso`, and patterns of fields in brackets, with the month
//! names of English and Polish. Another language is written as English.

use ecow::EcoString;
use folio_text::Lang;

use crate::project::Date;

/// The months in English.
const MONTHS_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The months in Polish in the genitive, the case a month takes in a date:
/// *24 listopada 2026*.
const MONTHS_PL_GENITIVE: [&str; 12] = [
    "stycznia",
    "lutego",
    "marca",
    "kwietnia",
    "maja",
    "czerwca",
    "lipca",
    "sierpnia",
    "września",
    "października",
    "listopada",
    "grudnia",
];

/// The months in Polish in the nominative, the case of a month named on its
/// own: *listopad 2026*.
const MONTHS_PL_NOMINATIVE: [&str; 12] = [
    "styczeń",
    "luty",
    "marzec",
    "kwiecień",
    "maj",
    "czerwiec",
    "lipiec",
    "sierpień",
    "wrzesień",
    "październik",
    "listopad",
    "grudzień",
];

/// The named forms a date can be written in.
pub const DATE_FORMS: [&str; 3] = ["long", "numeric", "iso"];

/// What is wrong with a date pattern ([`date_pattern`]).
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum PatternError {
    /// A field that is not one of [`DATE_FIELDS`], as written between its
    /// brackets.
    Field(EcoString),
    /// A `[` with no `]` after it.
    Unclosed,
}

/// The fields of a date pattern, as written between brackets.
pub const DATE_FIELDS: [&str; 7] = ["day", "dd", "month", "month-alone", "m", "mm", "year"];

fn is_polish(lang: &Lang) -> bool {
    lang.primary() == "pl"
}

/// The name of a date's month as it stands in a date (*November*,
/// *listopada*), or on its own (*November*, *listopad*).
fn month_name(date: Date, lang: &Lang, alone: bool) -> &'static str {
    let i = usize::from(date.month.clamp(1, 12) - 1);
    match (is_polish(lang), alone) {
        (true, false) => MONTHS_PL_GENITIVE[i],
        (true, true) => MONTHS_PL_NOMINATIVE[i],
        (false, _) => MONTHS_EN[i],
    }
}

/// A date in a named form: `long` (*24 November 2026*, *24 listopada
/// 2026*, with a no-break space after the day, which keeps it with its
/// month), `numeric` (*24/11/2026*, *24.11.2026*) or `iso`
/// (*2026-11-24*). `None` for a name that is not a form.
pub fn date_form(date: Date, lang: &Lang, form: &str) -> Option<EcoString> {
    Some(match form {
        "long" => date_pattern(date, lang, "[day]\u{a0}[month] [year]").ok()?,
        "numeric" if is_polish(lang) => date_pattern(date, lang, "[dd].[mm].[year]").ok()?,
        "numeric" => date_pattern(date, lang, "[dd]/[mm]/[year]").ok()?,
        "iso" => date_pattern(date, lang, "[year]-[mm]-[dd]").ok()?,
        _ => return None,
    })
}

/// A date written by a pattern: text as it is, with fields in brackets
/// replaced (`[day]` 5, `[dd]` 05, `[month]` the month's name as it stands
/// in a date, `[month-alone]` as it stands on its own, `[m]` 3, `[mm]` 03,
/// `[year]` 2026) and `[[` written as `[`.
pub fn date_pattern(date: Date, lang: &Lang, pattern: &str) -> Result<EcoString, PatternError> {
    let mut out = EcoString::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        rest = &rest[open + 1..];
        if let Some(after) = rest.strip_prefix('[') {
            out.push('[');
            rest = after;
            continue;
        }
        let Some(close) = rest.find(']') else {
            return Err(PatternError::Unclosed);
        };
        let field = rest[..close].trim();
        match field {
            "day" => out.push_str(&date.day.to_string()),
            "dd" => out.push_str(&format!("{:02}", date.day)),
            "month" => out.push_str(month_name(date, lang, false)),
            "month-alone" => out.push_str(month_name(date, lang, true)),
            "m" => out.push_str(&date.month.to_string()),
            "mm" => out.push_str(&format!("{:02}", date.month)),
            "year" => out.push_str(&format!("{:04}", date.year)),
            other => return Err(PatternError::Field(other.into())),
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    #[test]
    fn forms_in_english_and_polish() {
        let en = Lang::new("en").unwrap();
        let pl = Lang::new("pl").unwrap();
        let d = date("2026-11-24");
        assert_eq!(date_form(d, &en, "long").unwrap(), "24\u{a0}November 2026");
        assert_eq!(date_form(d, &pl, "long").unwrap(), "24\u{a0}listopada 2026");
        assert_eq!(date_form(d, &en, "numeric").unwrap(), "24/11/2026");
        assert_eq!(date_form(d, &pl, "numeric").unwrap(), "24.11.2026");
        assert_eq!(date_form(d, &pl, "iso").unwrap(), "2026-11-24");
        let d = date("2027-03-05");
        assert_eq!(date_form(d, &en, "long").unwrap(), "5\u{a0}March 2027");
        assert_eq!(date_form(d, &pl, "long").unwrap(), "5\u{a0}marca 2027");
        assert_eq!(date_form(d, &en, "numeric").unwrap(), "05/03/2027");
        // Another language is written as English.
        let de = Lang::new("de").unwrap();
        assert_eq!(date_form(d, &de, "long").unwrap(), "5\u{a0}March 2027");
        assert_eq!(date_form(d, &en, "short"), None);
    }

    #[test]
    fn patterns() {
        let pl = Lang::new("pl").unwrap();
        let en = Lang::new("en-GB").unwrap();
        let d = date("2026-09-01");
        assert_eq!(
            date_pattern(d, &pl, "[month-alone] [year]").unwrap(),
            "wrzesień 2026"
        );
        assert_eq!(
            date_pattern(d, &en, "[month] [day], [year]").unwrap(),
            "September 1, 2026"
        );
        assert_eq!(date_pattern(d, &en, "[m]/[day] [[x]").unwrap(), "9/1 [x]");
        assert_eq!(date_pattern(d, &en, "no fields").unwrap(), "no fields");
        assert_eq!(
            date_pattern(d, &en, "[weekday]").unwrap_err(),
            PatternError::Field("weekday".into())
        );
        assert_eq!(
            date_pattern(d, &en, "[ ]").unwrap_err(),
            PatternError::Field("".into())
        );
        assert_eq!(
            date_pattern(d, &en, "[day").unwrap_err(),
            PatternError::Unclosed
        );
    }
}
