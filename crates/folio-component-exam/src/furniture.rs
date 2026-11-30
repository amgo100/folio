//! The exam's page furniture (SPEC §13.1, §7.8): functions that a page's
//! header or footer calls in `content`.
//!
//! - `turn-over()`: *Turn over* on every right-hand page but the last.
//! - `continuation-note()`: *Question N continues on the next page* on a
//!   page that a question breaks, N its number.
//!
//! The words follow the document's language: English, or Polish.

use ecow::{EcoString, EcoVec};
use folio_component::{FurnitureDecl, LocaleString, PageView};

use crate::name;

/// The function that prints *Turn over*.
pub const TURN_OVER: &str = "turn-over";

/// The function that prints *Question N continues on the next page*.
pub const CONTINUATION_NOTE: &str = "continuation-note";

/// The key of the words *Question N continues on the next page*, with `{n}`
/// for the question's number.
const CONTINUES: &str = "continues";

/// The component's furniture functions.
pub fn declarations() -> EcoVec<FurnitureDecl> {
    EcoVec::from([
        FurnitureDecl::new(name(TURN_OVER)),
        FurnitureDecl::new(name(CONTINUATION_NOTE)),
    ])
}

/// The words the functions print, in English and Polish.
pub fn locale_strings() -> EcoVec<LocaleString> {
    EcoVec::from([
        LocaleString::new("en", name(TURN_OVER), "Turn over"),
        LocaleString::new("pl", name(TURN_OVER), "Proszę odwrócić kartkę"),
        LocaleString::new(
            "en",
            name(CONTINUES),
            "Question {n} continues on the next page",
        ),
        LocaleString::new(
            "pl",
            name(CONTINUES),
            "Ciąg dalszy zadania {n} na następnej stronie",
        ),
    ])
}

/// The text of function `function` on `page`.
pub fn furniture(function: &str, page: &PageView) -> Option<EcoString> {
    match function {
        // Every right-hand page but the last: an odd one.
        TURN_OVER if !page.left && !page.last => Some(word(page, TURN_OVER)),
        CONTINUATION_NOTE => {
            let question = page.last_mark("exam.question")?;
            if !page.continues(question) {
                return None;
            }
            // A question's mark is the text of its first paragraph, which
            // starts with its number.
            let number = question.text.split_whitespace().next()?;
            Some(word(page, CONTINUES).replace("{n}", number))
        }
        _ => None,
    }
}

/// A word in the page's language: Polish for a Polish document, else
/// English.
fn word(page: &PageView, key: &str) -> EcoString {
    let polish = page
        .lang
        .split('-')
        .next()
        .is_some_and(|primary| primary.eq_ignore_ascii_case("pl"));
    let strings = locale_strings();
    let lang = if polish { "pl" } else { "en" };
    strings
        .iter()
        .find(|s| s.lang.eq_ignore_ascii_case(lang) && s.key.as_str() == key)
        .map(|s| s.text.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use folio_component::{Location, Mark, QualifiedName};

    use super::*;

    fn question(number: &str, location: Location) -> Mark {
        Mark::new(
            QualifiedName::new("exam.question").unwrap(),
            number.into(),
            location,
            true,
        )
    }

    #[test]
    fn turn_over_on_right_hand_pages_but_the_last() {
        let page = |number: usize, last: bool| {
            PageView::new(number, number % 2 == 0, EcoVec::new()).with_last(last)
        };
        assert_eq!(
            furniture(TURN_OVER, &page(1, false)).as_deref(),
            Some("Turn over")
        );
        assert_eq!(furniture(TURN_OVER, &page(2, false)), None);
        assert_eq!(furniture(TURN_OVER, &page(3, true)), None);
        let polish = page(3, false).with_lang("pl-PL");
        assert_eq!(
            furniture(TURN_OVER, &polish).as_deref(),
            Some("Proszę odwrócić kartkę")
        );
    }

    #[test]
    fn a_question_the_page_breaks_continues() {
        let open = Location::DETACHED;
        let marks = EcoVec::from([question("3 A child pulls a sledge", open)]);
        let broken = PageView::new(2, true, marks.clone()).with_open(EcoVec::from([open]));
        assert_eq!(
            furniture(CONTINUATION_NOTE, &broken).as_deref(),
            Some("Question 3 continues on the next page")
        );
        assert_eq!(
            furniture(CONTINUATION_NOTE, &broken.clone().with_lang("pl")).as_deref(),
            Some("Ciąg dalszy zadania 3 na następnej stronie")
        );
        let whole = PageView::new(2, true, marks);
        assert_eq!(furniture(CONTINUATION_NOTE, &whole), None);
    }
}
