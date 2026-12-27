//! The text search: the windows of the hidden passages, looked for in the
//! text of an output.

use std::collections::{HashMap, HashSet};

use folio_pdf::Extracted;

use super::found::Found;
use super::hidden::{Hidden, Passage};
use super::{CHARS, WORDS};

/// What splits the text a variant shows where something it does not show,
/// or a page break, stands between: no run of shown text crosses it.
pub(super) const GAP: char = '\u{0}';

/// Text as [`normalise`] gives it, with case folded so that a capital that
/// is two letters in lower case (`ß` set in capitals as `SS`) compares
/// equal.
pub(super) fn fold(text: &str) -> String {
    normalise(&text.to_uppercase())
}

/// Searches the text of a PDF for the text the variant does not show.
/// `allow` holds text that may appear, normalised ([`normalise`]).
pub(super) fn search(
    hidden: &Hidden,
    extracted: &Extracted,
    allow: &[String],
    found: &mut Found<'_>,
) {
    search_in(hidden, &extracted.pages, &extracted.strings, allow, found);
}

/// Searches the text of an output, its pages and its strings, for the
/// text the variant does not show; `allow` as for [`search`].
pub(super) fn search_in(
    hidden: &Hidden,
    pages: &[String],
    strings: &[String],
    allow: &[String],
    found: &mut Found<'_>,
) {
    // Each hidden passage: its words as written, and as compared (words
    // with no letter or digit left out), its compared characters, and
    // where each word starts in them.
    struct Searched<'a> {
        of: &'a Passage,
        written: Vec<&'a str>,
        /// Where each written word starts in the passage's text, by byte.
        offsets: Vec<usize>,
        compared: Vec<String>,
        starts: Vec<usize>,
        all: Vec<char>,
    }
    let passages: Vec<Searched<'_>> = hidden
        .passages
        .iter()
        .map(|passage| {
            let (offsets, written): (Vec<usize>, Vec<&str>) = words_at(&passage.text)
                .filter(|(_, w)| w.chars().any(char::is_alphanumeric))
                .unzip();
            let compared: Vec<String> = written.iter().map(|w| normalise(w)).collect();
            let mut starts = Vec::with_capacity(compared.len());
            let mut all: Vec<char> = Vec::new();
            for word in &compared {
                starts.push(all.len());
                all.extend(word.chars());
            }
            Searched {
                of: passage,
                written,
                offsets,
                compared,
                starts,
                all,
            }
        })
        .collect();
    // The windows of the passages, which the output's and the shown text's
    // are looked up among: the passages are short, and the texts long.
    let mut char_windows = Windows::default();
    let mut word_windows = Windows::default();
    for p in &passages {
        for w in p.all.windows(CHARS) {
            char_windows.add(w);
        }
        let hashes: Vec<u64> = p.compared.iter().map(|w| word_hash(w)).collect();
        for (w, h) in p.compared.windows(WORDS).zip(hashes.windows(WORDS)) {
            word_windows.add_hashed(w, h);
        }
    }
    // Which of them the output holds: its characters, with text of
    // different pages and strings kept apart, and its runs of six words.
    let mut output = Matched::default();
    // The output's parts as compared, with where their words start and
    // end, in which a match is looked for as whole words (D-549-1).
    let mut compared: Vec<OutputPart> = Vec::new();
    for part in pages.iter().chain(strings) {
        let words = words(part);
        let mut text = String::new();
        let mut bounds = vec![0];
        for word in &words {
            text.push_str(word);
            bounds.push(text.len());
        }
        let chars: Vec<char> = text.chars().collect();
        char_windows.scan(&chars, &mut output.chars);
        compared.push(OutputPart { text, bounds });
        word_windows.scan_words(&words, &mut output.words);
    }
    // Which of them the variant shows, which is no leak wherever it
    // appears: its nodes' text, and the text of its pages that provenance
    // traces to what it shows, which holds the text it generates
    // (references, markers, template words, outline and bibliography
    // entries) where it stands among the rest (#570). Its parts apart, as
    // the output's are.
    let mut shown = Matched::default();
    for part in hidden.shown.split(GAP).chain(found.drawn.split(GAP)) {
        if !output.chars.is_empty() {
            let chars: Vec<char> = normalise(part).chars().collect();
            char_windows.scan(&chars, &mut shown.chars);
        }
        if !output.words.is_empty() {
            word_windows.scan_words(&words(part), &mut shown.words);
        }
    }
    let allowed = |text: &str| allow.iter().any(|a| a.contains(text));

    // Whether the output holds a text, starting at the start of a word of
    // its own where `left`, and ending at the end of one where `right`:
    // worked out once for each, as passages repeat.
    let mut held: HashMap<(String, bool, bool), bool> = HashMap::new();
    let mut holds = |text: String, left: bool, right: bool| -> bool {
        *held
            .entry((text, left, right))
            .or_insert_with_key(|(text, left, right)| {
                compared.iter().any(|part| part.holds(text, *left, *right))
            })
    };

    for p in &passages {
        // Where the word `k` ends in the compared characters.
        let end = |k: usize| p.starts.get(k + 1).copied().unwrap_or(p.all.len());
        let text = |from: usize, to: usize| -> String { p.all[from..to].iter().collect() };
        // The words that hold the characters `from..to`, as the first and
        // the last word's index.
        let edges = |from: usize, to: usize| {
            let first = p.starts.partition_point(|&s| s <= from).saturating_sub(1);
            let last = p.starts.partition_point(|&s| s < to).saturating_sub(1);
            (first, last)
        };
        // The words `a..=b` less those at the edges that `drop` says, where
        // what is left still holds a match: whole words, at least `CHARS`
        // letters and digits.
        let trim = |a: usize, b: usize, drop: (bool, bool)| -> Option<(usize, usize)> {
            let a = a + usize::from(drop.0);
            let b = b.checked_sub(usize::from(drop.1))?;
            (a <= b && end(b) - p.starts[a] >= CHARS).then_some((a, b))
        };
        // A match of the characters `from..to` as whole words (D-549-1):
        // the words that hold it, less a word at either edge that the
        // output does not hold whole there, as when the letter before an
        // allowed phrase happens to match, or a word ends another of the
        // output's, as long as what is left is a match itself.
        let mut whole = |from: usize, to: usize| -> (usize, usize) {
            let (first, last) = edges(from, to);
            // Where no word can be left out, as in a run of text without
            // spaces, the output need not be looked through.
            if trim(first, last, (true, false)).is_none()
                && trim(first, last, (false, true)).is_none()
            {
                return (first, last);
            }
            let left = !holds(text(p.starts[first], to), true, false);
            let right = !holds(text(from, end(last)), false, true);
            [(left, right), (left, false), (false, right)]
                .into_iter()
                .find_map(|drop| trim(first, last, drop))
                .unwrap_or((first, last))
        };
        let words = |(a, b): (usize, usize)| text(p.starts[a], end(b));
        // Whether the characters `from..to` are a leak: the output holds
        // them, the variant does not show them, and no allowed phrase
        // holds them as whole words ([`whole`]). Where no phrase holds any
        // of the words they can be taken as, the output is not looked
        // through again.
        let mut leaks = |from: usize, to: usize| -> bool {
            let key = text(from, to);
            if !output.chars.contains(&key) || shown.chars.contains(&key) {
                return false;
            }
            let (first, last) = edges(from, to);
            let mut could = [(false, false), (true, false), (false, true), (true, true)]
                .into_iter()
                .filter_map(|drop| trim(first, last, drop));
            if !could.any(|range| allowed(&words(range))) {
                return true;
            }
            !allowed(&words(whole(from, to)))
        };
        // Any 30 letters and digits in a row, taken as whole words, quoted
        // with the matches that follow it without a break, so that a
        // phrase that covers the words quoted allows each of them: from
        // the first word any of them starts at to the last any ends at,
        // which only those that touch the first or the last word they
        // touch together can widen.
        let mut run: Option<(usize, usize)> = None;
        for i in 0..p.all.len().saturating_sub(CHARS - 1) {
            if leaks(i, i + CHARS) {
                run.get_or_insert((i, i)).1 = i;
            } else if run.is_some() {
                break;
            }
        }
        let hit = run.map(|(i, j)| {
            let window = |k: usize| (k, k + CHARS);
            let (first, _) = edges(i, i + CHARS);
            let (_, last) = edges(j, j + CHARS);
            let a = (i..=j)
                .map(window)
                .take_while(|&(f, t)| edges(f, t).0 == first)
                .map(|(f, t)| whole(f, t).0)
                .min()
                .unwrap_or(first);
            let b = (i..=j)
                .rev()
                .map(window)
                .take_while(|&(f, t)| edges(f, t).1 == last)
                .map(|(f, t)| whole(f, t).1)
                .max()
                .unwrap_or(last);
            (a, b)
        });
        // Any six whole words in a row, quoted in the same way, and with
        // a match of letters that shares words with them, as one.
        let six = |i: usize| {
            let w = &p.compared[i..i + WORDS];
            let key = w.join(" ");
            output.words.contains(&key) && !shown.words.contains(&key) && !allowed(&w.concat())
        };
        let count = p.compared.len().saturating_sub(WORDS - 1);
        let words_hit = (0..count).find(|&i| six(i)).map(|i| {
            let last = (i..count).take_while(|&j| six(j)).last().unwrap_or(i);
            (i, last + WORDS - 1)
        });
        let (hit, words_hit) = match (hit, words_hit) {
            (Some((a, b)), Some((c, d))) if a <= d && c <= b => (Some((a.min(c), b.max(d))), None),
            other => other,
        };
        // Each at the node of the first letter or digit it quotes (#548),
        // narrowed to the words it quotes, up to the last quoted (#678).
        for (a, b) in hit.into_iter().chain(words_hit) {
            let words = &p.written[a..=b];
            let quoted_words = &words[..words.len().min(QUOTED)];
            let first = quoted_words[0].find(char::is_alphanumeric).unwrap_or(0);
            let last = quoted_words[quoted_words.len() - 1];
            let end = last
                .char_indices()
                .rfind(|(_, c)| c.is_alphanumeric())
                .map_or(last.len(), |(i, c)| i + c.len_utf8());
            let quote = p.offsets[a] + first..p.offsets[a + quoted_words.len() - 1] + end;
            found.text(p.of, quote, &quoted(words), words.len() > QUOTED);
        }
    }
}

/// How many words of a match an error quotes at most.
pub(super) const QUOTED: usize = 12;

/// The words an error quotes: those of the match, up to [`QUOTED`], with an
/// ellipsis where there are more.
pub(super) fn quoted(words: &[&str]) -> String {
    let mut quote = words[..words.len().min(QUOTED)].join(" ");
    if words.len() > QUOTED {
        quote.push_str(" \u{2026}");
    }
    quote
}

/// A part of the output as the text search compares it: its letters and
/// digits, and where its words start and end in them, by byte.
pub(super) struct OutputPart {
    text: String,
    /// In order, as they are written.
    bounds: Vec<usize>,
}

impl OutputPart {
    /// Whether the part holds `text`, starting at the start of a word
    /// where `left`, and ending at the end of one where `right`.
    fn holds(&self, text: &str, left: bool, right: bool) -> bool {
        let mut from = 0;
        while let Some(at) = self.text[from..].find(text) {
            let start = from + at;
            let bound = |at: usize| self.bounds.binary_search(&at).is_ok();
            if (!left || bound(start)) && (!right || bound(start + text.len())) {
                return true;
            }
            // Matches may overlap: look again from the next character.
            from = start + self.text[start..].chars().next().map_or(1, char::len_utf8);
        }
        false
    }
}

/// The words of a text split at whitespace, as [`str::split_whitespace`]
/// gives them, each with the byte it starts at.
pub(super) fn words_at(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = text.char_indices().peekable();
    std::iter::from_fn(move || {
        while rest.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let (start, _) = rest.next()?;
        let mut end = text.len();
        while let Some(&(i, c)) = rest.peek() {
            if c.is_whitespace() {
                end = i;
                break;
            }
            rest.next();
        }
        Some((start, &text[start..end]))
    })
}

/// The windows of hidden passages found in a text: runs of characters,
/// and runs of words joined by spaces.
#[derive(Default)]
pub(super) struct Matched {
    chars: HashSet<String>,
    words: HashSet<String>,
}

/// The windows of the hidden passages, by a hash that a text's windows are
/// rolled into one character or word at a time, so that a long text is
/// looked through without hashing each of its windows whole. A hash is
/// only a lead: a window is found where its characters or words are equal.
#[derive(Default)]
pub(super) struct Windows {
    chars: HashMap<u64, Vec<String>>,
    words: HashMap<u64, Vec<Vec<String>>>,
}

/// The base of the rolling hashes.
pub(super) const BASE: u64 = 0x100_0000_01b3;

impl Windows {
    /// Adds a window of `CHARS` characters.
    fn add(&mut self, window: &[char]) {
        let key: String = window.iter().collect();
        let list = self.chars.entry(roll(window)).or_default();
        if !list.contains(&key) {
            list.push(key);
        }
    }

    /// Adds a window of `WORDS` words, with their hashes.
    fn add_hashed(&mut self, window: &[String], hashes: &[u64]) {
        let list = self.words.entry(roll_hashes(hashes)).or_default();
        if !list.iter().any(|w| w == window) {
            list.push(window.to_vec());
        }
    }

    /// Notes the windows of characters that `text` holds.
    fn scan(&self, text: &[char], seen: &mut HashSet<String>) {
        if self.chars.is_empty() || text.len() < CHARS {
            return;
        }
        let top = BASE.wrapping_pow(CHARS as u32 - 1);
        let mut hash = roll(&text[..CHARS]);
        for i in 0..=text.len() - CHARS {
            if i > 0 {
                hash = hash
                    .wrapping_sub(u64::from(text[i - 1]).wrapping_mul(top))
                    .wrapping_mul(BASE)
                    .wrapping_add(u64::from(text[i + CHARS - 1]));
            }
            if let Some(list) = self.chars.get(&hash) {
                let window = &text[i..i + CHARS];
                for key in list {
                    if key.chars().eq(window.iter().copied()) {
                        seen.insert(key.clone());
                    }
                }
            }
        }
    }

    /// Notes the windows of words that `text`, a text's words, holds.
    fn scan_words(&self, text: &[String], seen: &mut HashSet<String>) {
        if self.words.is_empty() || text.len() < WORDS {
            return;
        }
        let hashes: Vec<u64> = text.iter().map(|w| word_hash(w)).collect();
        let top = BASE.wrapping_pow(WORDS as u32 - 1);
        let mut hash = roll_hashes(&hashes[..WORDS]);
        for i in 0..=text.len() - WORDS {
            if i > 0 {
                hash = hash
                    .wrapping_sub(hashes[i - 1].wrapping_mul(top))
                    .wrapping_mul(BASE)
                    .wrapping_add(hashes[i + WORDS - 1]);
            }
            if let Some(list) = self.words.get(&hash) {
                let window = &text[i..i + WORDS];
                if list.iter().any(|w| w == window) {
                    seen.insert(window.join(" "));
                }
            }
        }
    }
}

/// The polynomial hash of a window of characters.
pub(super) fn roll(window: &[char]) -> u64 {
    roll_hashes(&window.iter().map(|&c| u64::from(c)).collect::<Vec<_>>())
}

/// The polynomial hash of a sequence of values.
pub(super) fn roll_hashes(values: &[u64]) -> u64 {
    values
        .iter()
        .fold(0u64, |hash, &v| hash.wrapping_mul(BASE).wrapping_add(v))
}

/// A word's hash, the same in every run (FNV-1a), as a rolling hash's
/// values must be.
pub(super) fn word_hash(word: &str) -> u64 {
    word.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// The words of a text as the text search compares them: split at
/// whitespace, each [`normalise`]d, and those with no letter or digit left
/// out.
pub(super) fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(normalise)
        .filter(|w| !w.is_empty())
        .collect()
}

/// The runs of six words in a row of words, each joined by spaces.
#[cfg(test)]
pub(super) fn six_words(words: &[String]) -> impl Iterator<Item = String> + '_ {
    words.windows(WORDS).map(|w| w.join(" "))
}

/// Text as the text search compares it: its letters and digits, in lower
/// case, without spaces, punctuation or marks, so that the way an output
/// breaks lines, hyphenates or spaces words does not matter.
pub(crate) fn normalise(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
