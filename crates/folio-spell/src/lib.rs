//! Spell checking for Folio's editor (SPEC §12.4): Hunspell-compatible
//! dictionaries read by [`spellbook`], with British and American English
//! and Polish built in ([`bundled`](https://github.com/amgo100/folio/tree/main/crates/folio-spell/bundled),
//! their sources and licences in its `README.md`).
//!
//! The core hands this crate text with its language, as the text stage sets
//! it from `lang` per run; it splits the text into words by the word
//! boundaries of Unicode (UAX #29) and checks each word that has a letter
//! in the dictionary of its language. A language with no dictionary is not
//! checked. Dictionaries are read the first time a language asks for one,
//! once per process, and shared: reading Polish takes a few hundred
//! milliseconds, so the editor checks off the typing path.
//!
//! ```
//! let checker = folio_spell::Checker::new();
//! let words = checker.misspelled("en-GB", "The colour of teh sea.");
//! assert_eq!(words, vec![14..17]);
//! assert!(checker.suggest("en-GB", "teh").contains(&"the".to_string()));
//! // Polish has its own dictionary; an unknown language is not checked.
//! assert!(checker.misspelled("pl", "Zażółć gęślą jaźń.").is_empty());
//! assert!(checker.misspelled("xx", "qwzx").is_empty());
//! ```

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock};

use foldhash::fast::FixedState;
use icu_segmenter::WordSegmenter;
use icu_segmenter::options::WordBreakInvariantOptions;

/// A dictionary of one language, as `spellbook` reads it, with a hasher of
/// fixed seed so that its suggestions come in the same order in every
/// process.
type Dictionary = spellbook::Dictionary<FixedState>;

/// A bundled dictionary: its affix file and its word list compressed with
/// zlib.
struct Bundled {
    aff: &'static str,
    dic: &'static [u8],
}

const EN_GB: Bundled = Bundled {
    aff: include_str!("../bundled/en-GB.aff"),
    dic: include_bytes!("../bundled/en-GB.dic.zz"),
};
const EN_US: Bundled = Bundled {
    aff: include_str!("../bundled/en-US.aff"),
    dic: include_bytes!("../bundled/en-US.dic.zz"),
};
const PL: Bundled = Bundled {
    aff: include_str!("../bundled/pl.aff"),
    dic: include_bytes!("../bundled/pl.dic.zz"),
};

/// The dictionary a language tag chooses (BCP 47, case ignored): American
/// English for `en-US` and the regions that spell as it does, British
/// English for every other English, Polish for `pl`. `None` for a language
/// without one.
pub fn dictionary_for(lang: &str) -> Option<&'static str> {
    let lower = lang.to_ascii_lowercase();
    let mut parts = lower.split(['-', '_']);
    match parts.next()? {
        "en" => {
            let region = parts
                .find(|p| p.len() == 2 || p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()));
            Some(match region {
                Some("us" | "ph" | "pr" | "um" | "vi" | "as" | "gu" | "mp") => "en-US",
                _ => "en-GB",
            })
        }
        "pl" => Some("pl"),
        _ => None,
    }
}

/// The names of the bundled dictionaries, as [`dictionary_for`] gives them.
pub const DICTIONARIES: [&str; 3] = ["en-GB", "en-US", "pl"];

fn bundled(name: &str) -> Option<&'static Bundled> {
    match name {
        "en-GB" => Some(&EN_GB),
        "en-US" => Some(&EN_US),
        "pl" => Some(&PL),
        _ => None,
    }
}

/// Every bundled dictionary, read once per process when first asked for.
fn dictionary(name: &str) -> Option<&'static Dictionary> {
    static READ: [OnceLock<Option<Dictionary>>; 3] =
        [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    let index = DICTIONARIES.iter().position(|d| *d == name)?;
    READ[index]
        .get_or_init(|| {
            let source = bundled(name)?;
            let mut dic = String::new();
            flate2::read::ZlibDecoder::new(source.dic)
                .read_to_string(&mut dic)
                .ok()?;
            Dictionary::new_with_hasher(source.aff, &dic, FixedState::default()).ok()
        })
        .as_ref()
}

/// Checks words against the bundled dictionaries, keeping what it found
/// for each word, so that checking a document again after an edit checks
/// only its new words. Clones share what they keep.
#[derive(Clone, Default)]
pub struct Checker {
    known: Arc<Mutex<HashMap<(&'static str, String), bool>>>,
}

impl std::fmt::Debug for Checker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checker").finish_non_exhaustive()
    }
}

/// The most words a checker keeps what it found for; past it, it forgets
/// them all and starts again.
const KEPT: usize = 200_000;

impl Checker {
    /// A checker that has checked no word yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the dictionary of language `lang` has `word`; `true` for a
    /// language without a dictionary.
    pub fn check(&self, lang: &str, word: &str) -> bool {
        let Some(name) = dictionary_for(lang) else {
            return true;
        };
        let key = (name, word.to_owned());
        if let Some(&known) = self.lock().get(&key) {
            return known;
        }
        let found = dictionary(name).is_none_or(|d| d.check(word));
        let mut known = self.lock();
        if known.len() >= KEPT {
            known.clear();
        }
        known.insert(key, found);
        found
    }

    /// The byte ranges of `text`'s words that the dictionary of `lang` does
    /// not have, in order. A word is a stretch between word boundaries
    /// (UAX #29) that holds a letter and no digit, so numbers, `H2O` and
    /// punctuation are left alone.
    pub fn misspelled(&self, lang: &str, text: &str) -> Vec<Range<usize>> {
        if dictionary_for(lang).is_none() {
            return Vec::new();
        }
        words(text)
            .filter(|range| !self.check(lang, &text[range.clone()]))
            .collect()
    }

    /// The dictionary's suggestions for `word` in `lang`, best first; none
    /// for a language without a dictionary.
    pub fn suggest(&self, lang: &str, word: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(dictionary) = dictionary_for(lang).and_then(dictionary) {
            dictionary.suggest(word, &mut out);
        }
        out
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(&'static str, String), bool>> {
        self.known
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The words of a text to check, as byte ranges: the word-like segments of
/// UAX #29 with a letter and no digit.
pub fn words(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let segmenter =
        WordSegmenter::new_for_non_complex_scripts(WordBreakInvariantOptions::default());
    let mut breaks = segmenter.segment_str(text);
    let mut start = breaks.next().unwrap_or(0);
    std::iter::from_fn(move || {
        loop {
            let end = breaks.next()?;
            let word_like = breaks.is_word_like();
            let range = start..end;
            start = end;
            let word = &text[range.clone()];
            if word_like
                && word.chars().any(char::is_alphabetic)
                && !word.chars().any(|c| c.is_numeric())
            {
                return Some(range);
            }
        }
    })
}
