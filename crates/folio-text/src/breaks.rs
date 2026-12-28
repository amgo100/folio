//! Line-break opportunities (UAX #14), hyphenation points, and the line-end
//! rules of languages (SPEC §7.2).

use std::ops::Range;
use std::sync::LazyLock;

use icu_segmenter::LineSegmenter;
use icu_segmenter::options::LineBreakOptions;

use crate::lang::Lang;
use crate::paragraph::{OBJECT, Paragraph};

/// A place where a line may end.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Break {
    /// The byte offset in the paragraph's text where the next line starts.
    pub offset: usize,
    /// What kind of break it is.
    pub kind: BreakKind,
}

/// The kind of a line-break opportunity.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum BreakKind {
    /// The line must end here: after a forced line break, and at the end of
    /// the paragraph.
    Mandatory,
    /// The line may end here: after a space, after a dash or explicit
    /// hyphen, or between the characters of scripts written without spaces.
    Normal,
    /// The line may end here inside a word, at a hyphenation point or a
    /// soft hyphen, with a hyphen drawn at its end.
    Hyphenate,
    /// The line may end here after an explicit hyphen, which the next line
    /// repeats at its start, as Polish does.
    RepeatHyphen,
}

/// The language and hyphenation setting of a range of a paragraph.
#[derive(Debug, Clone)]
pub(crate) struct LangSpan<'a> {
    pub range: Range<usize>,
    pub lang: Option<&'a Lang>,
    pub hyphenate: bool,
}

/// The UAX #14 segmenter, with the models of the scripts written without
/// spaces (Thai, Lao, Khmer, Burmese). Chinese and Japanese break between
/// ideographs by the rules themselves.
static SEGMENTER: LazyLock<icu_segmenter::LineSegmenterBorrowed<'static>> =
    LazyLock::new(|| LineSegmenter::new_auto(LineBreakOptions::default()));

/// The line-break opportunities of a paragraph, in order, ending with the
/// mandatory break at its end. Empty text has none.
///
/// `spans` give the language of every byte and whether it may be
/// hyphenated; text outside them has no language. A word is hyphenated
/// when its first letter's span allows it and its language has patterns,
/// unless the author placed soft hyphens in it. A space after a word that
/// its language binds to the next ([`Lang::binds_to_next`]) is not a
/// break, nor is a slash between short parts, as in `m/s`.
pub(crate) fn breaks(text: &str, spans: &[LangSpan<'_>]) -> Vec<Break> {
    // Spans are sorted and do not overlap, so a binary search finds the
    // span of an offset.
    let lang_at = |offset: usize| {
        let i = spans.partition_point(|s| s.range.end <= offset);
        spans
            .get(i)
            .filter(|s| s.range.contains(&offset))
            .or_else(|| spans.last().filter(|s| s.range.end == offset))
    };
    let any_hyphenate = spans.iter().any(|s| s.hyphenate);
    let mut out: Vec<Break> = Vec::new();
    let mut prev = 0;
    for offset in SEGMENTER.segment_str(text) {
        if offset == 0 {
            continue;
        }
        let before = text[..offset].chars().next_back();
        let kind = match before {
            _ if offset == text.len() => BreakKind::Mandatory,
            Some('\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}') => {
                BreakKind::Mandatory
            }
            Some('\u{AD}') => BreakKind::Hyphenate,
            Some('-' | '\u{2010}')
                if lang_at(offset - 1)
                    .and_then(|s| s.lang)
                    .is_some_and(Lang::repeats_hyphen) =>
            {
                BreakKind::RepeatHyphen
            }
            _ => BreakKind::Normal,
        };

        // Hyphenation points of the word in this segment.
        if any_hyphenate {
            hyphenate(text, prev..offset, &lang_at, &mut out);
        }
        prev = offset;

        if kind == BreakKind::Normal
            && (binds(text, offset, &lang_at) || in_short_slash(text, offset))
        {
            continue;
        }
        out.push(Break { offset, kind });
    }
    out
}

/// The line-break opportunities of a paragraph with anchors
/// ([`Segment::anchor`](crate::Segment::anchor)): those its text has
/// without the anchors that draw nothing, each after the anchors that stand
/// there, so that they stay on the line of the text before them; anchors
/// after a forced line break start the next line. A line does not end
/// before an anchor that is text, but at a space.
pub(crate) fn breaks_past_anchors(paragraph: &Paragraph, spans: &[LangSpan<'_>]) -> Vec<Break> {
    let text = paragraph.text.as_str();
    // The text between the hidden anchors, and for each piece of it, where
    // it starts there and in the paragraph.
    let mut shown = String::with_capacity(text.len());
    let mut pieces: Vec<(usize, usize)> = vec![(0, 0)];
    let mut from = 0;
    for segment in paragraph.segments.iter().filter(|s| s.is_hidden()) {
        shown.push_str(&text[from..segment.range.start]);
        from = segment.range.end;
        match pieces.last_mut() {
            Some(last) if last.0 == shown.len() => last.1 = from,
            _ => pieces.push((shown.len(), from)),
        }
    }
    shown.push_str(&text[from..]);
    if shown.is_empty() {
        return match text.len() {
            0 => Vec::new(),
            offset => vec![Break {
                offset,
                kind: BreakKind::Mandatory,
            }],
        };
    }
    let spans: Vec<LangSpan<'_>> = paragraph
        .segments
        .iter()
        .zip(spans)
        .filter(|(segment, _)| !segment.is_hidden())
        .scan(0, |at, (_, span)| {
            let start = *at;
            *at += span.range.len();
            Some(LangSpan {
                range: start..*at,
                ..span.clone()
            })
        })
        .collect();
    let mut out = breaks(&shown, &spans);
    let mut piece = 0;
    for b in &mut out {
        let forced = b.kind == BreakKind::Mandatory;
        b.offset = if b.offset == shown.len() {
            text.len()
        } else {
            while (pieces.get(piece + 1))
                .is_some_and(|p| p.0 < b.offset || p.0 == b.offset && !forced)
            {
                piece += 1;
            }
            let (at, start) = pieces[piece];
            start + b.offset - at
        };
    }
    // A note's marker stays on the line of the word it follows.
    for segment in &paragraph.segments {
        if segment.anchor
            && !segment.is_hidden()
            && let Ok(i) = out.binary_search_by_key(&segment.range.start, |b| b.offset)
            && out[i].kind != BreakKind::Mandatory
            && !text[..paragraph.before_anchors(segment.range.start)].ends_with(char::is_whitespace)
        {
            out.remove(i);
        }
    }
    out
}

/// Pushes the hyphenation points of the word in a segment between two
/// break opportunities: its letters, without the punctuation and spaces
/// around them.
fn hyphenate<'a>(
    text: &str,
    segment: Range<usize>,
    lang_at: &impl Fn(usize) -> Option<&'a LangSpan<'a>>,
    out: &mut Vec<Break>,
) {
    let piece = &text[segment.clone()];
    // The author's soft hyphens replace automatic hyphenation of the word.
    let after_soft = text[..segment.start].ends_with('\u{AD}');
    if after_soft || piece.contains('\u{AD}') {
        return;
    }
    let Some(first) = piece.find(char::is_alphabetic) else {
        return;
    };
    let rest = &piece[first..];
    let len = rest
        .char_indices()
        .find(|&(_, c)| !c.is_alphabetic() && !is_combining_mark(c))
        .map_or(rest.len(), |(i, _)| i);
    let word = &rest[..len];
    // A word that continues past letters (`H2O`, `don't`) is left whole;
    // a closing quotation mark after it (`’`) does not continue it.
    let mut tail = rest[len..].chars();
    let continues = match tail.next() {
        Some('\'' | '’') => tail.next().is_some_and(char::is_alphabetic),
        Some(c) => c.is_alphanumeric(),
        None => false,
    };
    if continues {
        return;
    }
    let start = segment.start + first;
    let Some(span) = lang_at(start) else { return };
    if !span.hyphenate {
        return;
    }
    let Some(hyphenation) = span.lang.and_then(Lang::hyphenation) else {
        return;
    };
    for point in hyphenation.points(word) {
        out.push(Break {
            offset: start + point,
            kind: BreakKind::Hyphenate,
        });
    }
}

/// Whether the break at `offset`, after a space, follows a word that its
/// language binds to the next word.
fn binds<'a>(
    text: &str,
    offset: usize,
    lang_at: &impl Fn(usize) -> Option<&'a LangSpan<'a>>,
) -> bool {
    let head = &text[..offset];
    let word_end = head.trim_end_matches(|c: char| c.is_whitespace() && c != '\u{2028}');
    if word_end.len() == head.len() {
        return false;
    }
    let start = word_end
        .char_indices()
        .rev()
        .find(|&(_, c)| !c.is_alphanumeric() && !is_combining_mark(c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let word = &word_end[start..];
    if word.is_empty() {
        return false;
    }
    lang_at(start)
        .and_then(|s| s.lang)
        .is_some_and(|lang| lang.binds_to_next(word))
}

/// The most letters and digits a part beside a slash may have for the slash
/// to keep both parts on one line.
const SHORT_PART: usize = 2;

/// The most they may have beside a unit's sign: a single letter or digit,
/// as in `rad/s`, or a part with a raised digit, as in `mol/dm³`.
const SHORT_UNIT: usize = 4;

/// The most other characters, such as brackets and punctuation, that such a
/// part may have beside them.
const SHORT_PART_MARKS: usize = 4;

/// The most slashes a run of text without spaces may have for them to keep
/// their parts on one line, as in `m/s/s`.
const SHORT_RUN_SLASHES: usize = 2;

/// Whether the break at `offset` follows a slash between two short parts,
/// as in `m/s`, `rad/s`, `mol/dm³` or `w/o`, which stay on one line
/// (D-1954-1). A part reaches to the next space or slash; one that holds an
/// inline object is not short, as its length is not known here. A chain of
/// more slashes breaks after each, so that what stays whole is always short.
fn in_short_slash(text: &str, offset: usize) -> bool {
    let Some(before) = text[..offset].strip_suffix('/') else {
        return false;
    };
    let after = &text[offset..];
    let (Some(left), Some(right)) = (short_part(before.chars().rev()), short_part(after.chars()))
    else {
        return false;
    };
    let most = match left.is_sign() || right.is_sign() {
        true => SHORT_UNIT,
        false => SHORT_PART,
    };
    left.letters.max(right.letters) <= most
        && slashes(before.chars().rev()) + slashes(after.chars()) < SHORT_RUN_SLASHES
}

/// A part of a text beside a slash.
struct Part {
    /// Its letters and digits.
    letters: usize,
    /// Whether one of them is a raised digit.
    raised: bool,
}

impl Part {
    /// Whether it can only be read as the sign of a unit or a number.
    fn is_sign(&self) -> bool {
        self.letters == 1 || self.raised
    }
}

/// The part of a text that `chars` walks, away from a slash, unless it is
/// empty, holds an object or is longer than any short part.
fn short_part(chars: impl Iterator<Item = char>) -> Option<Part> {
    let (mut letters, mut marks, mut raised) = (0, 0, false);
    for c in chars.take_while(|&c| c != '/' && !c.is_whitespace()) {
        if c.is_alphanumeric() {
            letters += 1;
            raised |= matches!(c, '¹' | '²' | '³' | '⁰' | '⁴'..='⁹');
        } else {
            marks += 1;
        }
        if letters > SHORT_UNIT || marks > SHORT_PART_MARKS || c == OBJECT {
            return None;
        }
    }
    (letters + marks > 0).then_some(Part { letters, raised })
}

/// The slashes that `chars` walks up to the next space, counted no further
/// than decides whether the run is short.
fn slashes(chars: impl Iterator<Item = char>) -> usize {
    chars
        .take_while(|c| !c.is_whitespace())
        .filter(|&c| c == '/')
        .take(SHORT_RUN_SLASHES)
        .count()
}

/// Whether a character is a combining mark, which belongs to the character
/// before it and which shapers attach to it.
pub fn is_combining_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, lang: &Lang, hyphenate: bool) -> Vec<(usize, BreakKind)> {
        let spans = [LangSpan {
            range: 0..text.len(),
            lang: Some(lang),
            hyphenate,
        }];
        breaks(text, &spans)
            .into_iter()
            .map(|b| (b.offset, b.kind))
            .collect()
    }

    /// The text with `|` at normal breaks, `-` at hyphenation points, `=`
    /// at repeated hyphens and `¶` at mandatory breaks.
    fn marked(text: &str, lang: &Lang, hyphenate: bool) -> String {
        let breaks = run(text, lang, hyphenate);
        let mut out = String::new();
        for (i, c) in text.char_indices() {
            for (_, kind) in breaks.iter().filter(|(o, _)| *o == i) {
                out.push(match kind {
                    BreakKind::Normal => '|',
                    BreakKind::Hyphenate => '-',
                    BreakKind::RepeatHyphen => '=',
                    BreakKind::Mandatory => '¶',
                });
            }
            out.push(c);
        }
        if breaks.last().is_some_and(|b| b.1 == BreakKind::Mandatory) {
            out.push('¶');
        }
        out
    }

    #[test]
    fn breaks_between_words() {
        let en = Lang::english();
        assert_eq!(marked("A ball, thrown.", &en, false), "A |ball, |thrown.¶");
        assert_eq!(marked("", &en, false), "");
        assert_eq!(marked("line\u{2028}next", &en, false), "line\u{2028}¶next¶");
    }

    #[test]
    fn hyphenates_words() {
        let en = Lang::english();
        assert_eq!(
            marked("An extensive, (wonderful) test", &en, true),
            "An |ex-ten-sive, |(won-der-ful) |test¶"
        );
        // Soft hyphens replace the patterns; words with digits or an
        // apostrophe stay whole, but not words in quotation marks.
        assert_eq!(
            marked(
                "exten\u{AD}sive H2Oextensive wonderful’s ‘wonderful’",
                &en,
                true
            ),
            "exten\u{AD}-sive |H2Oextensive |wonderful’s |‘won-der-ful’¶"
        );
    }

    #[test]
    fn polish_single_letters_stay_with_the_next_word() {
        let pl = Lang::polish();
        assert_eq!(
            marked(
                "Kot i pies, a w domu (z bratem) o tym. W lesie u nas",
                &pl,
                false
            ),
            "Kot |i pies, |a w domu |(z bratem) |o tym. |W lesie |u nas¶"
        );
        // In English, `a` and `I` are ordinary words.
        let en = Lang::english();
        assert_eq!(marked("I saw a cat", &en, false), "I |saw |a |cat¶");
    }

    #[test]
    fn short_parts_beside_a_slash_stay_together() {
        for lang in [Lang::english(), Lang::polish()] {
            for whole in [
                "m/s", "(km/h),", "N/kg", "kg/m³", "m/s/s", "°C/s", "%/K", "1/2", "w/o", "J/(kg",
                "rad/s", "J/mol", "mol/dm³", "g/cm³", "kPa/m",
            ] {
                assert_eq!(marked(whole, &lang, true), format!("{whole}¶"));
            }
            assert_eq!(
                marked("at 3.0 m/s in\u{A0}m/s", &lang, false),
                "at |3.0 |m/s |in\u{A0}m/s¶"
            );
        }
        // Longer parts, addresses and objects still break after a slash.
        let en = Lang::english();
        assert_eq!(marked("and/or or/and", &en, false), "and/|or |or/|and¶");
        assert_eq!(
            marked("https://example.org/ab/notes", &en, false),
            "https://|example.org/|ab/|notes¶"
        );
        assert_eq!(marked("\u{FFFC}/s", &en, false), "\u{FFFC}/|s¶");
        // What stays whole is always short: a blank to fill in and a chain
        // of short parts break.
        assert_eq!(marked("_____/_____", &en, false), "_____/|_____¶");
        assert_eq!(marked("A/B/C/D", &en, false), "A/|B/|C/|D¶");
        // A zero-width space after the slash allows the break.
        assert_eq!(marked("m/\u{200B}s", &en, false), "m/\u{200B}|s¶");
    }

    #[test]
    fn polish_repeats_explicit_hyphens() {
        assert_eq!(
            marked("biało-czerwony", &Lang::polish(), false),
            "biało-=czerwony¶"
        );
        assert_eq!(
            marked("well-known", &Lang::english(), false),
            "well-|known¶"
        );
    }

    #[test]
    fn breaks_scripts_without_spaces() {
        let th = Lang::new("th").unwrap();
        let breaks = run("ภาษาไทยง่ายนิดเดียว", &th, false);
        assert!(breaks.len() > 2, "{breaks:?}");
        let ja = Lang::new("ja").unwrap();
        let breaks = run("日本語の文章", &ja, false);
        assert!(breaks.len() > 2, "{breaks:?}");
    }
}
