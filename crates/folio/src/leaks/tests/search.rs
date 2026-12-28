//! The text search and the hidden passages it looks for.

use ecow::EcoString;
use folio_component::{Name, Target};
use folio_core::db::Build;
use folio_pdf::Extracted;
use folio_syntax::Span;

use crate::World;
use crate::leaks::found::Found;
use crate::leaks::hidden::{Hidden, Passage};
use crate::leaks::search::{normalise, search, words, words_at};

use super::{MANIFEST, passages};

/// A hidden passage as [`search`] reads it, against output text.
fn searched(passages: &[&str], shown: &str, output: &str) -> Vec<EcoString> {
    allowing(passages, shown, output, &[])
}

/// As [`searched`], with an allowlist.
fn allowing(passages: &[&str], shown: &str, output: &str, allow: &[&str]) -> Vec<EcoString> {
    let allow: Vec<String> = allow.iter().map(|a| normalise(a)).collect();
    let hidden = Hidden {
        passages: passages
            .iter()
            .map(|p| Passage {
                at: Span::detached(),
                text: EcoString::from(*p),
                marks: Vec::new(),
            })
            .collect(),
        shown: shown.into(),
        ..Hidden::default()
    };
    let extracted = Extracted {
        pages: vec![output.into()],
        ..Extracted::default()
    };
    let mut found = Found::new(Some("exam"));
    search(&hidden, &extracted, &allow, &mut found);
    found
        .diagnostics
        .iter()
        .map(|d| d.message.clone())
        .collect()
}

#[test]
fn words_are_split_as_split_whitespace_splits_them() {
    for text in ["", "  ", "one", " one  two\tthree\n", "é ü\u{a0}x  ", "a"] {
        let words: Vec<&str> = words_at(text).map(|(_, w)| w).collect();
        assert_eq!(
            words,
            text.split_whitespace().collect::<Vec<_>>(),
            "{text:?}"
        );
        for (at, word) in words_at(text) {
            assert_eq!(&text[at..at + word.len()], word, "{text:?}");
        }
    }
}

#[test]
fn a_letter_matched_before_an_allowed_phrase_is_no_leak() {
    // #549, D-549-1: the `s` of `uses` and of `physics` match, but
    // the output holds neither word whole there.
    let note =
        "Award the marks only for working that uses the equations of uniformly accelerated motion.";
    let subject = "Year 12 physics: the equations of uniformly accelerated motion";
    let phrase = "the equations of uniformly accelerated motion";
    assert_eq!(
        allowing(&[note], "", subject, &[phrase]),
        Vec::<EcoString>::new()
    );
    // Without the allowlist, the error quotes the words that match
    // whole, which the phrase covers.
    let found = searched(&[note], "", subject);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("\u{201c}the equations of uniformly accelerated"),
        "{found:?}"
    );
    // A phrase that leaves out a word the output holds whole allows
    // nothing.
    let found = allowing(
        &[note],
        "",
        subject,
        &["equations of uniformly accelerated motion"],
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("\u{201c}the equations"), "{found:?}");
    // Where the output holds the word before the phrase whole, it is
    // part of the match, and the phrase does not cover it.
    let found = allowing(
        &[note],
        "",
        "A ball that uses the equations of uniformly accelerated motion",
        &[phrase],
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("that uses the equations"), "{found:?}");
    // A match inside one long word keeps it.
    let found = searched(
        &["pneumonoultramicroscopicsilicovolcanoconiosis"],
        "",
        "xpneumonoultramicroscopicsilicovolcanoconiosisx",
    );
    assert_eq!(found.len(), 1, "{found:?}");
}

#[test]
fn allowing_the_words_an_error_quotes_silences_it() {
    // The quote holds every match that follows the first without a
    // break, so allowing it allows each of them.
    let note =
        "Award the marks only for working that uses the equations of uniformly accelerated motion.";
    for subject in [
        "Topic 3: the equations of uniformly accelerated motion",
        "Year 12 physics: the equations of uniformly accelerated motion",
        "the equations of uniformly accelerated motion and more",
    ] {
        let found = searched(&[note], "", subject);
        assert_eq!(found.len(), 1, "{subject}: {found:?}");
        let quote = found[0]
            .split('\u{201c}')
            .nth(1)
            .and_then(|q| q.strip_suffix('\u{201d}'))
            .unwrap();
        assert_eq!(
            quote, "the equations of uniformly accelerated motion.",
            "{subject}"
        );
        assert_eq!(
            allowing(&[note], "", subject, &[quote]),
            Vec::<EcoString>::new(),
            "{subject}"
        );
    }
}

#[test]
fn edge_words_left_out_leave_a_match_of_their_own() {
    // Thirty letters of two long words around a short one, neither
    // long word whole in the output: a phrase that holds the short
    // word does not allow them.
    let hidden = "internationalisation of electroencephalogram";
    let output = "ationalisation of electroencephal";
    let found = allowing(&[hidden], "", output, &["the equations of motion"]);
    assert_eq!(found.len(), 1, "{found:?}");
    // A word held only inside a longer one is not held whole.
    let note =
        "Award the marks only for working that uses the equations of uniformly accelerated motion.";
    let subject = "Year 12 focuses: the equations of uniformly accelerated motion";
    assert_eq!(
        allowing(
            &[note],
            "",
            subject,
            &["the equations of uniformly accelerated motion"]
        ),
        Vec::<EcoString>::new()
    );
}

#[test]
fn a_long_leak_is_quoted_in_part() {
    let answer = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
    let hidden = Hidden {
        passages: vec![Passage {
            at: Span::detached(),
            text: answer.into(),
            marks: Vec::new(),
        }],
        ..Hidden::default()
    };
    let extracted = Extracted {
        pages: vec![answer.into()],
        ..Extracted::default()
    };
    let mut cut = Found::new(Some("exam"));
    search(&hidden, &extracted, &[], &mut cut);
    assert!(
        cut.diagnostics[0].hints[0].contains("whole passage"),
        "{:?}",
        cut.diagnostics
    );
    let found = searched(&[answer], "", answer);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("\u{201c}one two three four five six seven eight nine ten eleven twelve \u{2026}\u{201d}"),
        "{found:?}"
    );
}

#[test]
fn a_match_of_letters_and_six_words_apart_are_each_reported() {
    let hidden = "Electromagnetic induction explains generators well. Then we go up to it now.";
    let output = "Electromagnetic induction explains generators well, and so we go up to it now.";
    let found = searched(&[hidden], "", output);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found[0].contains("\u{201c}Electromagnetic induction"),
        "{found:?}"
    );
    assert!(
        found[1].contains("\u{201c}we go up to it now.\u{201d}"),
        "{found:?}"
    );
}

#[test]
fn one_edge_word_is_left_out_where_both_cannot_be() {
    // Twenty-eight letters between a letter of `xa` and one of `bob`,
    // neither whole in the output: without `xa`, `bob` keeps the match
    // at 30 letters, which the phrase holds.
    let middle = "abcdefghijklmnopqrstuvwxyzab";
    let hidden = format!("xa {middle} bob");
    let output = format!("za {middle} bobw");
    let phrase = format!("{middle} bob");
    assert_eq!(
        allowing(&[&hidden], "", &output, &[&phrase]),
        Vec::<EcoString>::new()
    );
    assert_eq!(allowing(&[&hidden], "", &output, &[]).len(), 1);
}

#[test]
fn six_words_match_as_whole_words() {
    // Six short words whose letters run together elsewhere are no
    // leak; the same six words are.
    assert!(searched(&["1 B 2 D 3 A"], "", "Q 21 B2 D3 A4 options").is_empty());
    let found = searched(&["1 B 2 D 3 A"], "", "Key: 1 b 2 d 3 a.");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("\u{201c}1 B 2 D 3 A\u{201d}"),
        "{found:?}"
    );
    // Five words are not enough.
    assert!(searched(&["one two three four five"], "", "one two three four five").is_empty());
    // Nor are six that the variant shows.
    assert!(searched(&["a b c d e f"], "x a b c d e f", "a b c d e f").is_empty());
}

#[test]
fn thirty_letters_match_across_lines_and_hyphens() {
    let answer = "Acceleration is proportional to resultant force";
    let found = searched(
        &[answer],
        "",
        "accelera-\ntion is proportional to resultant forces",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        searched(
            &[answer],
            answer,
            "acceleration is proportional to resultant force"
        )
        .is_empty()
    );
}

#[test]
fn hidden_runs_of_a_loop_are_each_searched() {
    // Two iterations make hidden runs that start at one node.
    let world = {
        let mut world = World::new(MANIFEST).unwrap();
        world.set_source("paper.fsty", "").unwrap();
        world
            .set_source(
                "main.fol",
                "#for a in (\"alpha beta gamma delta epsilon zeta\", \"one two three four five six\") {\n\
                 if variant == \"markscheme\" [Answer: #a]\n}\n",
            )
            .unwrap();
        world
    };
    let db = world.db();
    let build = Build::new(
        db,
        world.project(),
        Target::Pdf,
        Some(Name::new("exam").unwrap()),
    );
    let hidden = Hidden::of(db, build).unwrap();
    let text: Vec<&str> = hidden.passages.iter().map(|p| p.text.as_str()).collect();
    assert!(text.iter().any(|t| t.contains("alpha")), "{text:?}");
    assert!(text.iter().any(|t| t.contains("one two")), "{text:?}");
}

#[test]
fn a_hidden_sentence_is_one_passage_whatever_it_holds() {
    let found = passages(
        "",
        "Find the speed. #if variant == \"markscheme\" [The answer is *nineteen point six* \"metres\" per second.]\n",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(words(&found[0]).len(), 9, "{found:?}");
}

#[test]
fn apostrophes_and_inline_elements_split_no_word() {
    let found = passages(
        "",
        "Find g. #if variant == \"markscheme\" [It's g, it's down, so #emph[un]likely v = gt]\n",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    let words = words(&found[0]);
    assert!(words.contains(&"its".to_string()), "{words:?}");
    assert!(words.contains(&"unlikely".to_string()), "{words:?}");
    // And the six words are found in output that writes them so.
    let hit = searched(
        &[found[0].as_str()],
        "",
        "Its g, its down, so unlikely v = gt",
    );
    assert_eq!(hit.len(), 1, "{hit:?}");
}

#[test]
fn leaks_that_start_at_one_node_are_each_reported() {
    let found = searched(
        &[
            "alpha beta gamma delta epsilon zeta",
            "one two three four five six",
        ],
        "",
        "alpha beta gamma delta epsilon zeta and one two three four five six",
    );
    assert_eq!(found.len(), 2, "{found:?}");
}

#[test]
fn fields_a_placeholder_leaves_out_are_hidden() {
    let found = passages(
        "math { display: placeholder(\"[2 marks]\"); }\n",
        "The speed is $v = 19.6 + 42 + 7$.\n",
    );
    assert!(found.iter().any(|p| p.contains("19.6")), "{found:?}");
}

#[test]
fn text_is_compared_without_case_spaces_or_punctuation() {
    assert_eq!(normalise("Nine-teen  Point,\nSIX"), "nineteenpointsix");
    assert_eq!(normalise("Łódź 9.8 m/s²"), "łódź98ms²");
}
