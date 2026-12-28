//! Selections deleted and typed over on the page (#2098, D-2098-1). A text
//! holds the selection between `‹` and `›`.

use std::ops::Range;

use folio_edit::{EditError, Shown};

use crate::operations::{check, refused};
use crate::{open, schemas};

const ALL: Shown<'static> = Shown {
    ranges: None,
    objects: true,
};

/// A text without its marks, and the selection they stand for.
pub(crate) fn marked(text: &str) -> (String, Range<usize>) {
    let start = text.find('‹').expect("a start");
    let end = text.find('›').expect("an end") - '‹'.len_utf8();
    (text.replace(['‹', '›'], ""), start..end)
}

fn deletes(text: &str, made: &str) {
    types(text, "", made);
}

fn types(text: &str, typed: &str, made: &str) {
    let (text, range) = marked(text);
    check(&text, made, |tx, _| tx.replace_selection(range, typed, ALL));
}

/// The refusal of a selection, with what the pages show of it.
fn refuses(text: &str, shown: Shown<'_>) -> EditError {
    let (text, range) = marked(text);
    refused(&text, |tx, _| tx.replace_selection(range, "", shown))
}

#[test]
fn a_selection_across_the_edge_of_emphasis_goes_and_the_rest_keeps_its_look() {
    for (text, made) in [
        ("the *‹bold› word* here", "the * word* here"),
        ("the *‹bold w›ord* here", "the *ord* here"),
        ("the *bol‹d› word* here", "the *bol word* here"),
        ("the *bold‹ w›ord* here", "the *boldord* here"),
        // Across an edge, a letter coming to stand beside the delimiter.
        ("the *bol‹d* w›ord", "the #strong[bol]ord"),
        ("the *bol‹d* ›word", "the #strong[bol]word"),
        ("the *bol‹d*› word", "the *bol* word"),
        ("th‹e *b›old* word", "th#strong[old] word"),
        ("the‹ *b›old* word", "the#strong[old] word"),
        ("the _i‹t_ w›ord", "the #emph[i]ord"),
        ("*on‹e* and _t›wo_", "*on*_wo_"),
        ("*on‹e _t›wo_ x*", "*on#emph[wo] x*"),
        ("#strong[on‹e] a›nd", "#strong[on]nd"),
        (
            "see #link(\"https://a.b\")[th‹e page] f›or",
            "see #link(\"https://a.b\")[th]or",
        ),
        (
            "a #styled(color: red)[re‹d] w›ord",
            "a #styled(color: red)[re]ord",
        ),
        ("the `co‹de` w›ord", "the `co`ord"),
        // Over a line's end inside a paragraph.
        ("one *tw‹o*\nth›ree", "one #strong[tw]ree"),
        ("- a *b‹c* d›e\n", "- a #strong[b]e\n"),
        ("= A *b‹c* d›e\n", "= A #strong[b]e\n"),
        ("#q[a *b‹c* d›e]", "#q[a #strong[b]e]"),
        (
            "#grid[\n  | a *b‹c* d›e | f |\n]",
            "#grid[\n  | a #strong[b]e | f |\n]",
        ),
    ] {
        deletes(text, made);
    }
}

#[test]
fn markup_whose_whole_text_goes_goes_with_it() {
    for (text, made) in [
        ("the *‹bold›* word", "the  word"),
        ("the ‹*bold*› word", "the  word"),
        ("the ‹*bold›* word", "the  word"),
        ("the *‹bold* w›ord", "the ord"),
        ("the *‹bold* ›word", "the word"),
        ("th‹e *bold*› word", "th word"),
        ("the *_‹it›_* word", "the  word"),
        ("the *_‹it›_ b* word", "the * b* word"),
        ("the * ‹it› * word", "the    word"),
        ("the #strong[‹bold›] word", "the  word"),
        ("the #emph[‹it›]; word", "the ; word"),
        ("the `‹code›` word", "the  word"),
        ("a #link(\"https://a.b\")[‹page›] b", "a  b"),
        ("a #link(\"https://a.b\")[*‹page›*] b", "a  b"),
        ("a #styled(color: red)[‹red›] b", "a  b"),
        ("a ‹https://a.b so› b", "a  b"),
        // An element of its own keeps its call.
        ("#q[‹ans›]", "#q[]"),
        ("#q[*‹ans›*]", "#q[]"),
    ] {
        deletes(text, made);
    }
    // By a key too, a letter at a time.
    for (text, range, made) in [
        ("a *b* c", 3..4, "a  c"),
        ("a *_b_* c", 4..5, "a  c"),
        ("a *b _c_* d", 6..7, "a *b * d"),
        ("a #strong[b] c", 10..11, "a  c"),
        ("a `b` c", 3..4, "a  c"),
        ("a *bc* d", 3..4, "a *c* d"),
        ("#q[a]", 3..4, "#q[]"),
        ("*a* <x>", 1..2, "** <x>"),
    ] {
        check(text, made, |tx, _| tx.replace_text(range, ""));
    }
}

#[test]
fn typed_text_takes_the_look_of_the_first_letter_selected() {
    for (text, typed, made) in [
        ("the *‹bold›* word", "x", "the *x* word"),
        ("the ‹*bold*› word", "x", "the *x* word"),
        ("the *bol‹d* w›ord", "x", "the #strong[bolx]ord"),
        ("the *bol‹d*› word", "x y", "the *bolx y* word"),
        ("the‹ *b›old* word", "x", "thex#strong[old] word"),
        ("the ‹word *b›old*", "x", "the x#strong[old]"),
        ("the *bo‹ld* w›ord", "*#", "the *bo\\*\\#*ord"),
        ("‹Speed *is*› great", "It was", "It was great"),
        ("‹*Speed*›", "y", "*y*"),
        ("‹Speed›", "y", "y"),
        ("‹Speed›\n\nb", "- y", "\\- y\n\nb"),
        // Raw text takes all but a backtick, which goes behind it.
        ("the `co‹de` w›ord", "`*", "the `co`\\`\\*ord"),
        ("the `co‹de` w›ord", "x", "the `cox`ord"),
        ("the `‹code›` word", "x", "the x word"),
        ("a ‹`co›de` b", "*x", "a `*xde` b"),
        ("a ‹`co›de` b", "`", "a \\``de` b"),
        ("a `‹co›de` b", "x", "a `xde` b"),
        // Blanks keep no markup.
        ("the *‹bold›* word", " ", "the   word"),
        ("the ‹$x$ is› b", "y", "the y b"),
        ("to ‹https://a.b› so", "y", "to y so"),
    ] {
        types(text, typed, made);
    }
}

#[test]
fn what_is_left_starts_no_block_and_ends_none() {
    // A cell ends with its markup, not with the line.
    let grid = |row: &str| format!("#grid(column-tracks: 2)[\n  {row}\n]");
    deletes(&grid("| ‹aa› | b |"), &grid("|  | b |"));
    deletes(&grid("| ‹*aa*› | b |"), &grid("|  | b |"));
    deletes(&grid("| a | ‹bb› |"), &grid("| a |  |"));
    types(&grid("| a | ‹bb› |"), "x", &grid("| a | x |"));
    // Code from its backticks on.
    deletes("a ‹`co›de` b", "a `de` b");
    deletes("a ‹`code›` b", "a  b");
    deletes("a ‹`code`› b", "a  b");
    deletes("a `co‹de`› b", "a `co` b");
    // The space left would put the rest into the item before it.
    deletes("- item\n\n‹See› this", "- item\n\nthis");
    deletes("- item\n\n‹*See*› - this", "- item\n\n\\- this");
    deletes("text\n\n‹See› this", "text\n\n this");
    for (text, made) in [
        ("‹Speed› - fast", " \\- fast"),
        ("‹Speed ›- fast", "\\- fast"),
        ("‹*Speed* ›= fast", "\\= fast"),
        ("a\n\n‹In ›2. place", "a\n\n2\\. place"),
        ("- ‹Speed ›- fast", "- \\- fast"),
        ("#q[‹Speed ›- fast]", "#q[\\- fast]"),
        // A line left empty goes.
        ("one\n‹two›\nthree", "one\nthree"),
        ("one\n*‹two›*\nthree", "one\nthree"),
        ("one\n\n‹two›\n\nthree", "one\n\n\n\nthree"),
    ] {
        deletes(text, made);
    }
}

#[test]
fn objects_go_whole_and_where_they_are_shown() {
    for (text, made) in [
        ("the ‹speed $v$ is› so", "the  so"),
        ("see ‹@fig and› b", "see  b"),
        ("see *a‹b @fig›* b", "see *a* b"),
        ("is ‹#qty(3, \"m\") lo›ng", "is ng"),
        ("is #‹qty(3, \"m\") lo›ng", "is ng"),
    ] {
        deletes(text, made);
    }
    let across = |text: &str| {
        assert!(
            matches!(refuses(text, ALL), EditError::AcrossBlocks(_)),
            "{text}"
        );
    };
    across("on‹e\n\nt›wo");
    across("= on‹e\nt›wo");
    across("- on‹e\n- t›wo");
    across("on‹e\n#q[a]\nt›wo");
    across("on‹e $ x $ t›wo");
    across("#grid[\n  | a‹b | c›d |\n]");
    let hidden = |text: &str| {
        assert!(
            matches!(refuses(text, ALL), EditError::NotShown(_)),
            "{text}"
        );
    };
    hidden("on‹e /* c */ t›wo");
    hidden("on‹e <lab> t›wo");
    hidden("on‹e#footnote[note] t›wo");
    hidden("on‹e #q[a›b] two");
    hidden("on‹e #x t›wo");
    hidden("on‹e $x› + y$ two");
    hidden("on‹e @f›ig two");
    hidden("one ‹*two*› <lab>");
    let (text, range) = marked("a ‹$x$› b");
    let cut = Shown {
        ranges: None,
        objects: false,
    };
    assert!(matches!(
        refused(&text, |tx, _| tx.replace_selection(range, "", cut)),
        EditError::NotShown(_)
    ));
}

#[test]
fn text_the_pages_do_not_show_is_never_deleted() {
    // `a *b* c`, its bold letter left out by a stylesheet.
    let shown = |ranges: &[Range<usize>]| {
        refuses(
            "‹a *b* c›",
            Shown {
                ranges: Some(ranges),
                objects: true,
            },
        )
    };
    assert!(matches!(shown(&[0..1, 6..7]), EditError::NotShown(_)));
    check("a *b* c", "", |tx, _| {
        tx.replace_selection(
            0..7,
            "",
            Shown {
                ranges: Some(&[0..1, 3..4, 6..7]),
                objects: true,
            },
        )
    });
    // A call is shown where glyphs stand for the whole of it.
    let call = "‹#qty(3, \"m\") a›";
    let part = Shown {
        ranges: Some(&[9..10, 13..14]),
        objects: true,
    };
    assert!(matches!(refuses(call, part), EditError::NotShown(_)));
    // Part of a string goes only where it is shown.
    let (text, range) = marked("#f(\"a ‹b› c\")");
    let ranges = [range.clone()];
    let shown = Shown {
        ranges: Some(&ranges),
        objects: false,
    };
    check(&text, "#f(\"a  c\")", |tx, _| {
        tx.replace_selection(range, "", shown)
    });
    let none = Shown {
        ranges: Some(&[]),
        objects: false,
    };
    assert!(matches!(
        refuses("#f(\"a ‹b› c\")", none),
        EditError::NotShown(_)
    ));
}

#[test]
fn backspace_on_the_last_letter_of_markup_deletes_it_with_its_markup() {
    for (text, made) in [
        ("the *‹a›* b", "the  b"),
        ("the ` ‹a› ` b", "the    b"),
        ("*‹a›* - fast", " \\- fast"),
        ("- item\n\n*‹a›* b", "- item\n\nb"),
        ("*b‹a›* c", "*b* c"),
        // A value of code stays one.
        (
            "#let f(x) = [Hi #x]\n#f(`‹a›`)",
            "#let f(x) = [Hi #x]\n#f(``)",
        ),
    ] {
        let (text, range) = marked(text);
        check(&text, made, |tx, _| tx.replace_text(range.clone(), ""));
        check(&text, made, |tx, _| tx.replace_selection(range, "", ALL));
    }
}

#[test]
fn a_line_break_beside_a_call_in_the_line_is_none_of_a_block() {
    deletes("is #total(3)‹\nlo›ng", "is #total(3)ng");
    deletes("so‹\nlo›ng #x", "song #x");
    deletes("a‹\n›#total(3) b", "a#total(3) b");
    assert!(matches!(
        refuses("so‹\n#total(3)›\n", ALL),
        EditError::AcrossBlocks(_)
    ));
    assert!(matches!(
        refuses("#figure[A]‹\nlo›ng", ALL),
        EditError::AcrossBlocks(_)
    ));
}

#[test]
fn what_comes_to_stand_together_makes_no_dash() {
    deletes("a-‹*b*›-c", "a-\\-c");
    deletes("one.‹ *a*›.. b", "one.\\.. b");
    deletes("a-‹b›--c", "a\\---c");
}

#[test]
fn a_file_with_errors_keeps_the_markup_beside_a_selection() {
    deletes("*open\n\nsee @fig‹ x›y", "*open\n\nsee #[@fig]y");
}

#[test]
fn any_selection_is_made_or_refused() {
    let text = "a `c d` *b _i_* #link(\"u\")[l] @r $x$ #q(1)[n]; \\* --\n| *c* | d |\n- e";
    let at: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    for (i, &start) in at.iter().enumerate() {
        for &end in &at[i..] {
            for typed in ["", "x", " "] {
                let mut buffer = open(text);
                let _ = buffer.transact(&schemas(), "Edit", |tx| {
                    tx.replace_selection(start..end, typed, ALL)
                });
                if buffer.text() != text {
                    buffer.undo().expect("an undo");
                    assert_eq!(buffer.text(), text, "{start}..{end}");
                }
            }
        }
    }
}
