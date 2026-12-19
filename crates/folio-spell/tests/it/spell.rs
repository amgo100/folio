//! Spell checking with the bundled dictionaries (SPEC §12.4, #148).

use folio_spell::{Checker, DICTIONARIES, dictionary_for, words};

#[test]
fn languages_choose_their_dictionaries() {
    assert_eq!(dictionary_for("en"), Some("en-GB"));
    assert_eq!(dictionary_for("en-GB"), Some("en-GB"));
    assert_eq!(dictionary_for("EN-us"), Some("en-US"));
    assert_eq!(dictionary_for("en-Latn-US"), Some("en-US"));
    assert_eq!(dictionary_for("en_AU"), Some("en-GB"));
    assert_eq!(dictionary_for("pl"), Some("pl"));
    assert_eq!(dictionary_for("pl-PL"), Some("pl"));
    assert_eq!(dictionary_for("de"), None);
    assert_eq!(dictionary_for(""), None);
}

#[test]
fn every_bundled_dictionary_reads() {
    let checker = Checker::new();
    for name in DICTIONARIES {
        // A word each has, and one none has.
        let word = if name == "pl" { "fizyka" } else { "physics" };
        assert!(checker.check(name, word), "{name}");
        assert!(!checker.check(name, "qzxvbnw"), "{name}");
    }
}

#[test]
fn british_and_american_spellings() {
    let checker = Checker::new();
    assert!(checker.check("en-GB", "colour"));
    assert!(checker.check("en-GB", "metre"));
    assert!(!checker.check("en-US", "colour"));
    assert!(checker.check("en-US", "color"));
    // Capitals at the start of a sentence and in titles are words too.
    assert!(checker.check("en-GB", "Energy"));
    assert!(checker.check("en-GB", "ENERGY"));
}

#[test]
fn polish_words_with_their_endings() {
    let checker = Checker::new();
    for word in [
        "prędkość",
        "prędkości",
        "Żółw",
        "zażółć",
        "przyspieszeniem",
        "siłą",
    ] {
        assert!(checker.check("pl", word), "{word}");
    }
    for word in ["predkosc", "przyspieszenem", "żołw"] {
        assert!(!checker.check("pl", word), "{word}");
    }
    assert!(
        checker
            .suggest("pl", "predkosc")
            .contains(&"prędkość".to_string()),
        "{:?}",
        checker.suggest("pl", "predkosc")
    );
}

#[test]
fn words_leave_numbers_and_punctuation_alone() {
    let text = "Don't heat H2O to 100 °C — it's e-mail, x² and «cytat».";
    let found: Vec<&str> = words(text).map(|r| &text[r]).collect();
    assert_eq!(
        found,
        [
            "Don't", "heat", "to", "C", "it's", "e", "mail", "x", "and", "cytat"
        ]
    );
}

#[test]
fn misspellings_in_order_and_suggestions_the_same_each_time() {
    let checker = Checker::new();
    let text = "A wave of recieved energy, definately.";
    let found: Vec<&str> = checker
        .misspelled("en-GB", text)
        .into_iter()
        .map(|r| &text[r])
        .collect();
    assert_eq!(found, ["recieved", "definately"]);
    let first = checker.suggest("en-GB", "recieved");
    assert_eq!(first.first().map(String::as_str), Some("received"));
    assert_eq!(first, Checker::new().suggest("en-GB", "recieved"));
    // A language without a dictionary is not checked and has no
    // suggestions.
    assert!(checker.misspelled("fr", "qzxvbnw").is_empty());
    assert!(checker.suggest("fr", "qzxvbnw").is_empty());
}
