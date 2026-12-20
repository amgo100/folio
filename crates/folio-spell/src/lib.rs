//! Spell checking for Folio's editor (SPEC §12.4): Hunspell-compatible
//! dictionaries read by [`spellbook`], which the host loads per language
//! (D-1587-1). The compiler carries no dictionary: the repository's
//! [`dictionaries`](https://github.com/amgo100/folio/tree/main/dictionaries)
//! directory holds British and American English and Polish, with their
//! sources and licences in its `README.md`, and hosts ship the ones they
//! want beside their binary.
//!
//! The core hands this crate text with its language, as the text stage sets
//! it from `lang` per run; it splits the text into words by the word
//! boundaries of Unicode (UAX #29) and checks each word that has a letter
//! in the dictionary its language chooses among those loaded
//! ([`Checker::dictionary_for`]). A language with no dictionary is not
//! checked. Loading a dictionary only keeps its files: they are read the
//! first time text in its language is checked, since reading Polish takes a
//! few hundred milliseconds and the editor checks off the typing path.
//!
//! ```
//! let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dictionaries");
//! let checker = folio_spell::Checker::new();
//! checker.load_files(&dir, "en-GB").unwrap();
//! let words = checker.misspelled("en-GB", "The colour of teh sea.");
//! assert_eq!(words, vec![14..17]);
//! assert!(checker.suggest("en-GB", "teh").contains(&"the".to_string()));
//! // Polish is not loaded, and a language without a dictionary is not
//! // checked.
//! assert!(checker.misspelled("pl", "Zażółć gęślą jaźń.").is_empty());
//! assert!(checker.misspelled("xx", "qwzx").is_empty());
//! ```

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use foldhash::fast::FixedState;
use icu_segmenter::WordSegmenter;
use icu_segmenter::options::WordBreakInvariantOptions;

/// A dictionary of one language, as `spellbook` reads it, with a hasher of
/// fixed seed so that its suggestions come in the same order in every
/// process.
type Dictionary = spellbook::Dictionary<FixedState>;

/// A dictionary a host loaded: its files, read into a [`Dictionary`] the
/// first time it is asked for.
struct Loaded {
    aff: String,
    /// The word list, as given.
    dic: Vec<u8>,
    /// Whether the word list is compressed with zlib, not UTF-8 text.
    compressed: bool,
    read: OnceLock<Option<Dictionary>>,
}

impl Loaded {
    fn dictionary(&self) -> Option<&Dictionary> {
        self.read
            .get_or_init(|| {
                let dic = if self.compressed {
                    let mut text = String::new();
                    flate2::read::ZlibDecoder::new(self.dic.as_slice())
                        .read_to_string(&mut text)
                        .ok()?;
                    text
                } else {
                    String::from_utf8(self.dic.clone()).ok()?
                };
                Dictionary::new_with_hasher(&self.aff, &dic, FixedState::default()).ok()
            })
            .as_ref()
    }
}

/// Whether bytes start with a zlib header.
fn is_zlib(bytes: &[u8]) -> bool {
    match bytes {
        [cmf, flg, ..] => cmf & 0x0f == 8 && (u16::from(*cmf) * 256 + u16::from(*flg)) % 31 == 0,
        _ => false,
    }
}

/// Whether bytes are a Hunspell word list as text: UTF-8 whose first line
/// is its count of words. A word list whose count starts with `80` also
/// reads as a zlib header, so text is recognised first.
fn is_word_list(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let count = text
        .lines()
        .next()
        .unwrap_or("")
        .trim_start_matches('\u{feff}');
    let count = count.trim();
    !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit())
}

/// Why a dictionary was not loaded.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct LoadError(pub String);

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LoadError {}

/// What a checker and its clones share.
#[derive(Default)]
struct Shared {
    /// The loaded dictionaries by their names in lower case, with the names
    /// as given.
    dictionaries: Mutex<BTreeMap<String, (String, Arc<Loaded>)>>,
    /// What was found for each word, by dictionary (lower case) and word.
    known: Mutex<HashMap<(String, String), bool>>,
}

/// Checks words against the dictionaries a host loaded, keeping what it
/// found for each word, so that checking a document again after an edit
/// checks only its new words. Clones share their dictionaries and what
/// they keep.
#[derive(Clone, Default)]
pub struct Checker {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Checker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checker")
            .field("dictionaries", &self.dictionaries())
            .finish_non_exhaustive()
    }
}

/// The most words a checker keeps what it found for; past it, it forgets
/// them all and starts again.
const KEPT: usize = 200_000;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The longest dictionary name a checker takes.
const MAX_NAME: usize = 64;

impl Checker {
    /// A checker with no dictionary, which has checked no word yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads the dictionary of language `name` (a BCP 47 tag such as
    /// `en-GB` or `pl`) from its affix file and its word list, the latter
    /// as UTF-8 text or compressed with zlib (`.dic.zz`). It replaces a
    /// dictionary of the same name, case ignored. The files are read the
    /// first time text in the language is checked; a dictionary
    /// `spellbook` cannot read then checks nothing.
    pub fn load(&self, name: &str, aff: &[u8], dic: &[u8]) -> Result<(), LoadError> {
        if name.is_empty()
            || name.len() > MAX_NAME
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || name.starts_with('-')
            || name.ends_with('-')
        {
            return Err(LoadError(format!(
                "`{name}` is not a language tag such as `en-GB` or `pl`"
            )));
        }
        let aff = std::str::from_utf8(aff)
            .map_err(|_| LoadError(format!("the affix file of `{name}` is not UTF-8")))?;
        let compressed = if is_word_list(dic) {
            false
        } else if is_zlib(dic) {
            true
        } else {
            return Err(LoadError(format!(
                "the word list of `{name}` is neither a Hunspell word list (UTF-8, its count of words on the first line) nor compressed with zlib"
            )));
        };
        let loaded = Arc::new(Loaded {
            aff: aff.to_owned(),
            dic: dic.to_owned(),
            compressed,
            read: OnceLock::new(),
        });
        let key = name.to_ascii_lowercase();
        lock(&self.shared.dictionaries).insert(key.clone(), (name.to_owned(), loaded));
        // What was found with a dictionary it replaces no longer holds.
        lock(&self.shared.known).retain(|(dictionary, _), _| *dictionary != key);
        Ok(())
    }

    /// Loads the dictionary `name` from the files of directory `dir`, as the
    /// repository's `dictionaries` directory names them: `<name>.aff` and
    /// `<name>.dic.zz` or `<name>.dic`.
    pub fn load_files(&self, dir: &Path, name: &str) -> Result<(), LoadError> {
        let read = |file: String| {
            std::fs::read(dir.join(&file))
                .map_err(|e| LoadError(format!("{}: {e}", dir.join(file).display())))
        };
        let aff = read(format!("{name}.aff"))?;
        let dic = read(format!("{name}.dic.zz")).or_else(|_| read(format!("{name}.dic")))?;
        self.load(name, &aff, &dic)
    }

    /// The names of the loaded dictionaries, as they were given, in order of
    /// their names.
    pub fn dictionaries(&self) -> Vec<String> {
        lock(&self.shared.dictionaries)
            .values()
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// The loaded dictionary a language tag (BCP 47, case ignored) chooses:
    /// one of its own name; for English, `en-US` for American English and
    /// the regions that spell as it does and `en-GB` for every other
    /// English, then the other of the two; the dictionary of its primary
    /// language alone; then the first, by name, of another region of it.
    /// `None` for a language without one.
    pub fn dictionary_for(&self, lang: &str) -> Option<String> {
        self.chosen(lang).map(|(_, name, _)| name)
    }

    /// The dictionary a language chooses: its key, its name and its files.
    fn chosen(&self, lang: &str) -> Option<(String, String, Arc<Loaded>)> {
        let lower = lang.to_ascii_lowercase().replace('_', "-");
        let mut parts = lower.split('-');
        let primary = parts.next().filter(|p| !p.is_empty())?;
        let dictionaries = lock(&self.shared.dictionaries);
        let mut candidates = vec![lower.clone()];
        if primary == "en" {
            let region = parts
                .find(|p| p.len() == 2 || p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()));
            let american = matches!(
                region,
                Some("us" | "ph" | "pr" | "um" | "vi" | "as" | "gu" | "mp")
            );
            let (first, second) = if american {
                ("en-us", "en-gb")
            } else {
                ("en-gb", "en-us")
            };
            candidates.extend([first.to_owned(), second.to_owned()]);
        }
        candidates.push(primary.to_owned());
        let key = candidates
            .into_iter()
            .find(|c| dictionaries.contains_key(c))
            .or_else(|| {
                let prefix = format!("{primary}-");
                dictionaries
                    .keys()
                    .find(|k| k.starts_with(&prefix))
                    .cloned()
            })?;
        let (name, loaded) = dictionaries.get(&key)?.clone();
        Some((key, name, loaded))
    }

    /// Whether the dictionary of language `lang` has `word`; `true` for a
    /// language without a dictionary.
    pub fn check(&self, lang: &str, word: &str) -> bool {
        let Some((key, _, loaded)) = self.chosen(lang) else {
            return true;
        };
        let key = (key, word.to_owned());
        if let Some(&known) = lock(&self.shared.known).get(&key) {
            return known;
        }
        let found = loaded.dictionary().is_none_or(|d| d.check(word));
        let mut known = lock(&self.shared.known);
        // Kept only while the dictionary is still the one loaded: `load`
        // replaces it before it forgets what was found with the old one.
        let current = lock(&self.shared.dictionaries)
            .get(&key.0)
            .is_some_and(|(_, now)| Arc::ptr_eq(now, &loaded));
        if current {
            if known.len() >= KEPT {
                known.clear();
            }
            known.insert(key, found);
        }
        found
    }

    /// The byte ranges of `text`'s words that the dictionary of `lang` does
    /// not have, in order. A word is a stretch between word boundaries
    /// (UAX #29) that holds a letter and no digit, so numbers, `H2O` and
    /// punctuation are left alone.
    pub fn misspelled(&self, lang: &str, text: &str) -> Vec<Range<usize>> {
        if self.chosen(lang).is_none() {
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
        if let Some((_, _, loaded)) = self.chosen(lang)
            && let Some(dictionary) = loaded.dictionary()
        {
            dictionary.suggest(word, &mut out);
        }
        out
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
