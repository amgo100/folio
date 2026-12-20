//! Spell checking with the repository's dictionaries, loaded per language
//! (SPEC §12.4, #148, D-1587-1).

use std::path::PathBuf;

use folio_spell::{Checker, words};

/// The repository's dictionaries.
const DICTIONARIES: [&str; 3] = ["en-GB", "en-US", "pl"];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../dictionaries")
}

/// A checker with every dictionary of the repository loaded.
fn loaded() -> Checker {
    let checker = Checker::new();
    for name in DICTIONARIES {
        checker.load_files(&dir(), name).unwrap();
    }
    checker
}

#[test]
fn languages_choose_their_dictionaries() {
    let checker = loaded();
    let chosen = |lang| checker.dictionary_for(lang);
    assert_eq!(chosen("en").as_deref(), Some("en-GB"));
    assert_eq!(chosen("en-GB").as_deref(), Some("en-GB"));
    assert_eq!(chosen("EN-us").as_deref(), Some("en-US"));
    assert_eq!(chosen("en-Latn-US").as_deref(), Some("en-US"));
    assert_eq!(chosen("en_AU").as_deref(), Some("en-GB"));
    assert_eq!(chosen("pl").as_deref(), Some("pl"));
    assert_eq!(chosen("pl-PL").as_deref(), Some("pl"));
    assert_eq!(chosen("de"), None);
    assert_eq!(chosen(""), None);
    assert_eq!(checker.dictionaries(), DICTIONARIES);
}

#[test]
fn a_language_takes_what_is_loaded() {
    // Nothing is loaded: nothing is checked.
    let checker = Checker::new();
    assert_eq!(checker.dictionary_for("en"), None);
    assert!(checker.check("en-GB", "qzxvbnw"));
    // American English alone serves British text too, and a region's
    // dictionary its language without a region.
    let source = loaded();
    let aff = std::fs::read(dir().join("en-US.aff")).unwrap();
    let dic = std::fs::read(dir().join("en-US.dic.zz")).unwrap();
    checker.load("en-US", &aff, &dic).unwrap();
    assert_eq!(checker.dictionary_for("en-GB").as_deref(), Some("en-US"));
    assert!(!checker.check("en-GB", "colour"));
    let aff = std::fs::read(dir().join("pl.aff")).unwrap();
    let dic = std::fs::read(dir().join("pl.dic.zz")).unwrap();
    checker.load("pl-PL", &aff, &dic).unwrap();
    assert_eq!(checker.dictionary_for("pl").as_deref(), Some("pl-PL"));
    // A word list as plain text reads as the compressed one does, and
    // replaces the dictionary of its name, with what was found with it.
    let plain = b"2\ncolour\nqzxvbnw\n";
    let aff = std::fs::read(dir().join("en-GB.aff")).unwrap();
    checker.load("EN-us", &aff, plain).unwrap();
    assert_eq!(checker.dictionaries(), ["EN-us", "pl-PL"]);
    assert!(checker.check("en-GB", "colour"));
    assert!(checker.check("en-GB", "qzxvbnw"));
    assert!(!checker.check("en-GB", "physics"));
    assert!(source.check("en-GB", "physics"));
    // A word list whose count reads as a zlib header is still text.
    let eighty: String = std::iter::once("80".to_owned())
        .chain((0..80).map(|i| {
            format!(
                "w{}",
                char::from(b'a' + (i % 26) as u8)
                    .to_string()
                    .repeat(i / 26 + 1)
            )
        }))
        .map(|line| line + "\n")
        .collect();
    assert_eq!(&eighty.as_bytes()[..2], b"80");
    checker
        .load("xx", b"SET UTF-8\n", eighty.as_bytes())
        .unwrap();
    assert!(checker.check("xx", "wa"));
    assert!(!checker.check("xx", "qq"));
    // What is not a dictionary is refused.
    for (name, aff, dic) in [
        ("", &b""[..], &b""[..]),
        ("en GB", b"", b""),
        ("-en", b"", b""),
        ("en", b"\xff", b"1\na\n"),
        ("en", b"", b"\xff\xfe"),
    ] {
        assert!(checker.load(name, aff, dic).is_err(), "{name:?}");
    }
    assert!(checker.load_files(&dir(), "de").is_err());
}

#[test]
fn every_dictionary_reads() {
    let checker = loaded();
    for name in DICTIONARIES {
        // A word each has, and one none has.
        let word = if name == "pl" { "fizyka" } else { "physics" };
        assert!(checker.check(name, word), "{name}");
        assert!(!checker.check(name, "qzxvbnw"), "{name}");
    }
}

#[test]
fn british_and_american_spellings() {
    let checker = loaded();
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
    let checker = loaded();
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
    let checker = loaded();
    let text = "A wave of recieved energy, definately.";
    let found: Vec<&str> = checker
        .misspelled("en-GB", text)
        .into_iter()
        .map(|r| &text[r])
        .collect();
    assert_eq!(found, ["recieved", "definately"]);
    let first = checker.suggest("en-GB", "recieved");
    assert_eq!(first.first().map(String::as_str), Some("received"));
    assert_eq!(first, loaded().suggest("en-GB", "recieved"));
    // A language without a dictionary is not checked and has no
    // suggestions.
    assert!(checker.misspelled("fr", "qzxvbnw").is_empty());
    assert!(checker.suggest("fr", "qzxvbnw").is_empty());
}
