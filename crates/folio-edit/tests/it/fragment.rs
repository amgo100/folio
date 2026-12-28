//! Selections copied as markup and pasted (D-2027-1). A text holds the
//! selection between `‹` and `›`, or the caret as `‹›`.

use std::ops::Range;

use folio_edit::{EditError, Fragment, Shown, copy_markup};

use crate::operations::{check, refused};
use crate::selection::marked;
use crate::{open, schemas};

fn copied(text: &str) -> Option<Fragment> {
    let (text, range) = marked(text);
    let shown = std::slice::from_ref(&range);
    copy_markup(open(&text).source(), &schemas(), range.clone(), shown)
}

fn copies(text: &str, lines: &[&str]) {
    let fragment = copied(text).unwrap_or_else(|| panic!("{text} is copied"));
    assert_eq!(fragment.lines, lines, "{text}");
}

fn paste(text: &str, lines: &[&str], made: &str) {
    let (text, range) = marked(text);
    check(&text, made, |tx, _| {
        tx.insert_markup(range, lines, &[] as &[&str], ALL)
    });
}

const ALL: Shown<'static> = Shown {
    ranges: None,
    objects: true,
};

#[test]
fn text_is_copied_with_its_look() {
    for (text, made) in [
        ("the ‹*bold*› word", "*bold*"),
        ("the *‹bold›* word", "*bold*"),
        ("the *b‹ol›d* word", "*ol*"),
        ("the‹ *bo›ld* word", " *bo*"),
        ("*on‹e* and _t›wo_", "*e* and _t_"),
        ("*a _b‹c_ d›*", "*_c_ d*"),
        ("‹a#strong[b]c›", "a#strong[b]c"),
        ("‹#strong[b] c›", "*b* c"),
        ("#link(\"u\")[on‹e two›]", "#link(\"u\")[e two]"),
        ("#styled(color: red)[‹one› two]", "#styled(color: red)[one]"),
        ("a ‹$x + 1$› b", "$x + 1$"),
        ("*a ‹$x$› b*", "*$x$*"),
        ("see ‹@fig, *now*›", "@fig, *now*"),
        ("in `co‹de` a›", "`de` a"),
        ("‹#question(marks: 1)[A *b*]›", "A *b*"),
        ("= ‹The *title*›", "The *title*"),
        // Over a line's end inside a paragraph.
        ("‹one *two*\nthree›", "one *two* three"),
        ("‹a *b*› <label>", "a *b*"),
        ("‹a /* unseen */ *b*›", "a *b*"),
        // A function of the project, and code in the line.
        ("‹The #hl[big] *dog*›", "The #hl[big] *dog*"),
        ("‹*The #hl[big] dog*›", "*The #hl[big] dog*"),
        ("*‹#hl[big]› dog*", "*#hl[big]*"),
        ("‹a #if true [b], c *d*›", "a b, c *d*"),
        // A body among the arguments.
        (
            "‹see #link(\"u\", [text]) *b*›",
            "see #link(\"u\", [text]) *b*",
        ),
        ("‹#strong([b]) $x$›", "*b* $x$"),
        // Text of a string field.
        ("‹#question(title: \"A -- x\")[*b* c]›", "A \\-\\- x"),
        ("‹#question(title: \"a \\\"b\\\"\")[*b* c]›", "a \"b\""),
        ("a ‹$x/* why */+ 1$›", "$x + 1$"),
        // Values written as they are shown.
        ("‹a #\"b *c\" *d*›", "a b \\*c *d*"),
        ("‹a #3 *b*›", "a 3 *b*"),
        // A line break at the edge of emphasis.
        ("‹*bold\\ *next›", "*bold*\\ next"),
        ("‹a*\\ bold*›", "a\\ *bold*"),
        ("‹*a \\ b*›", "*a \\ b*"),
        ("‹*bold\\ *›", "*bold* "),
        // What was no marker before does not become one.
        ("a‹ - *b*›", " \\- *b*"),
        ("a*b‹*c $x$›", "\\*c $x$"),
    ] {
        let lines = copied(text)
            .unwrap_or_else(|| panic!("{text} is copied"))
            .lines;
        assert_eq!(lines[0], made, "{text}");
        assert_eq!(
            lines.len(),
            1 + usize::from(text.contains("title:")),
            "{text}"
        );
    }
}

#[test]
fn plain_text_has_no_markup_to_copy() {
    for text in [
        "‹one two›",
        "*bold* ‹word›",
        "‹one\n\ntwo›",
        "a ‹\\* b›",
        "‹ ›",
    ] {
        assert_eq!(copied(text), None, "{text}");
    }
}

#[test]
fn blocks_are_copied_as_lines() {
    copies("= ‹One\n\nTwo *b*\n\nThr›ee", &["One", "Two *b*", "Thr"]);
    copies(
        "- ‹One\n- _Two_\n  - $x$\n\nEnd›",
        &["One", "_Two_", "$x$", "End"],
    );
    copies("| ‹a | *b* |\n| c | d› |", &["a *b*", "c d"]);
    copies(
        "‹One\n\n#question(marks: 1)[*A*\n\nB]\n\nTwo›",
        &["One", "*A*", "B", "Two"],
    );
}

#[test]
fn only_what_the_pages_show_is_copied() {
    let text = "a *b* c $x$";
    let copy = |shown: &[Range<usize>]| {
        copy_markup(open(text).source(), &schemas(), 0..text.len(), shown).map(|f| f.lines)
    };
    assert_eq!(copy(&[0..1, 3..4]).unwrap(), ["a *b* "]);
    assert_eq!(copy(&[0..1, 9..10]).unwrap(), ["a $x$"]);
    assert_eq!(copy(&[0..1, 6..7]), None);
}

#[test]
fn a_note_that_holds_what_the_pages_leave_out_is_not_copied() {
    let copy = |text: &str, all: bool| {
        let start = text.find("A note.").expect("a note");
        let shown = if all { 0..text.len() } else { start..start + 7 };
        copy_markup(
            open(text).source(),
            &schemas(),
            0..text.len(),
            &[0..1, shown],
        )
        .map(|f| f.lines)
    };
    let whole = "a#footnote[A note.] *b*";
    assert_eq!(copy(whole, true).expect("markup"), [whole]);
    for note in ["A note. /* why */", "A note. <n>"] {
        assert_eq!(copy(&format!("a#footnote[{note}] b"), true), None);
    }
    let hidden = "a#footnote[A note. #in-variant(\"markscheme\")[The answer]] b";
    assert_eq!(copy(hidden, false), None);
}

#[test]
fn names_the_file_defines_go_with_the_markup() {
    let names = |text: &str| copied(text).expect("markup").names;
    assert_eq!(names("#let v0 = 1\n\n‹$v0 + x$›"), ["v0"]);
    assert_eq!(names("#let f(x) = x\n\n‹#f(1)›"), ["f"]);
    assert_eq!(
        names("#import \"a.fol\": g, h as k\n\n‹#g(1) #k(2)›"),
        ["g", "k"]
    );
    assert_eq!(names("‹$x$›"), [] as [&str; 0]);
    // A wildcard import may give what the file does not say.
    let import = |rest: &str| names(&format!("#import \"a.fol\": *\n\n{rest}"));
    assert_eq!(import("‹#speed›"), ["\"a.fol\""]);
    assert_eq!(import("‹*b* $x$›"), [] as [&str; 0]);
    assert_eq!(names("#import \"a.fol\"\n\n‹#a.speed›"), ["a"]);
    // A name of the block around the text means nothing outside it, but after
    // a loop its name is the file's again.
    copies("#question(marks: 1)[#let v = 1\n\n‹#v *b*›]", &["v *b*"]);
    copies(
        "#let n = 3\n\n‹#for n in (1, 2) [a]\n\n$n$ *c*›",
        &["a", "$n$ *c*"],
    );
    // A loop's variable means nothing outside it.
    copies("#for i in (1, 2) [\n  ‹#i *b*›\n]", &["i *b*"]);

    let names = &["v0"];
    let (text, range) = marked("a ‹›");
    assert!(matches!(
        refused(&text, |tx, _| tx.insert_markup(
            range,
            &["$v0$"],
            names,
            ALL
        )),
        EditError::NotInMarkup(_)
    ));
    // A name of Folio's that the file gives another meaning.
    let (text, range) = marked("#let alpha = 3\n\na ‹›");
    refused(&text, |tx, _| {
        tx.insert_markup(range, &["$alpha$"], &[] as &[&str], ALL)
    });
    for text in [
        "#import \"a.fol\": v0 as v\n\na ‹›",
        "a ‹›\n\n#let v0 = 1",
        "#question(marks: 1)[#let v0 = 1\n\n#v0]\n\na ‹›",
        "#let v0 = 1\n\n#question(marks: 1)[#let v0 = 2\n\na ‹›]",
    ] {
        let (text, range) = marked(text);
        refused(&text, |tx, _| {
            tx.insert_markup(range, &["$v0$"], names, ALL)
        });
    }
    let (text, range) = marked("#let v0 = 1\n\na ‹›");
    check(&text, "#let v0 = 1\n\na $v0$", |tx, _| {
        tx.insert_markup(range, &["$v0$"], names, ALL)
    });
}

#[test]
fn markup_is_pasted_as_it_was() {
    for (text, line, made) in [
        ("the ‹› word", "*bold*", "the *bold* word"),
        ("the wo‹›rd", "*bold*", "the wo#strong[bold]rd"),
        ("the ‹›word", "*bold*", "the #strong[bold]word"),
        ("the word‹›", " _i_", "the word _i_"),
        ("a ‹› b", "$x + 1$", "a $x + 1$ b"),
        ("a ‹›b", "@fig", "a #[@fig]b"),
        ("a ‹›b", "*x* @fig", "a *x* #[@fig]b"),
        ("*bold*‹› b", "$x$", "*bold*$x$ b"),
        ("*bo‹›ld* b", "$x$", "*bo$x$ld* b"),
        // Bold in bold text is bold.
        ("*bo‹›ld* b", "*x*", "*boxld* b"),
        ("*bo‹›ld* b", "_x_", "*bo#emph[x]ld* b"),
        ("a ‹›(b)", "#strong[x]", "a *x*(b)"),
        ("a ‹›; b", "#f(1)", "a #f(1); b"),
        ("a‹›(b)", "*x*", "a#strong[x]\\(b)"),
        (
            "#question(marks: 1)[a ‹›]",
            "*x*",
            "#question(marks: 1)[a *x*]",
        ),
        ("- a ‹›\n- b", "*x*", "- a *x*\n- b"),
        ("= A ‹›", "$x$", "= A $x$"),
        ("| a ‹› | b |", "*x*", "| a *x* | b |"),
        ("| a ‹› | b |", "$|x|$", "| a $|x|$ | b |"),
        ("‹›", "*x*", "*x*"),
        ("a\n\n‹›", "*x*", "a\n\n*x*"),
        // In place of a selection, with the look of its first letter.
        ("the ‹word› here", "$x$ *y*", "the $x$ *y* here"),
        ("the *‹bold›* here", "_x_", "the *_x_* here"),
        ("the *bo‹ld* he›re", "$x$", "the *bo$x$*re"),
        ("a ‹$x$› b", "*y*", "a *y* b"),
    ] {
        paste(text, &[line], made);
    }
}

#[test]
fn lines_are_pasted_as_blocks() {
    paste("a‹›b", &["*x*", "$y$"], "a#strong[x]\n\n$y$b");
    paste("- a ‹›", &["*x*", "y"], "- a *x*\n- y");
    paste("| a‹› | b |", &[" *x*", "y"], "| a *x* y | b |");
    paste("a ‹b› c", &["*x*", "y", "$z$"], "a *x*\n\ny\n\n$z$ c");
}

#[test]
fn markup_goes_only_where_it_stays_what_it_is() {
    let refuses = |text: &str, line: &str| {
        let (text, range) = marked(text);
        refused(&text, |tx, _| {
            tx.insert_markup(range, &[line], &[] as &[&str], ALL)
        });
    };
    refuses("`a‹›b`", "*x*");
    refuses("#f(\"a‹›b\")", "*x*");
    refuses("$a‹›b$", "*x*");
    refuses("| a‹› | b |", "`x\n`");
    refuses("a ‹›", "*x");
    refuses("a ‹›", "x\n\ny");
    paste("a ‹›", &["= x"], "a x");
    refuses("a ‹›", "");
    refuses("a ‹b\n\nc›", "*x*");
    refuses("a ‹b /* c */ d›", "*x*");
}

#[test]
fn any_selection_is_pasted_or_refused() {
    let text =
        "a `c d` *b _i_* #link(\"u\")[l] @r $x$ #question(marks: 1)[n]; \\* --\n| *c* | d |\n- e";
    let at: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    for (i, &start) in at.iter().enumerate() {
        for &end in &at[i..] {
            let shown = start..end;
            let source = open(text);
            let Some(copied) = copy_markup(
                source.source(),
                &schemas(),
                start..end,
                std::slice::from_ref(&shown),
            ) else {
                continue;
            };
            // Copied once more where it was pasted, it is the same.
            let mut buffer = open("k  m");
            buffer
                .transact(&schemas(), "Paste", |tx| {
                    tx.insert_markup(2..2, &copied.lines, &copied.names, ALL)
                })
                .unwrap_or_else(|e| panic!("{start}..{end} {:?}: {e}", copied.lines));
            let whole = 2..buffer.text().len() - 2;
            let again = copy_markup(
                buffer.source(),
                &schemas(),
                whole.clone(),
                std::slice::from_ref(&whole),
            )
            .unwrap_or_else(|| panic!("{start}..{end}: {}", buffer.text()));
            let trimmed = |f: &Fragment| -> Vec<String> {
                f.lines.iter().map(|l| l.trim().to_owned()).collect()
            };
            assert_eq!(trimmed(&again), trimmed(&copied), "{start}..{end}");
            buffer.undo().expect("an undo");
            assert_eq!(buffer.text(), "k  m");
        }
    }
}
