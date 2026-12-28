//! Each operation: the text it makes, and undo back to the bytes before.

use folio_edit::{Buffer, EditError, Transaction};

use crate::{call, open, schemas};

/// Runs one transaction on a text, checks the text it makes, then that
/// undo restores the text byte for byte and redo makes it again.
pub(crate) fn check(
    text: &str,
    expected: &str,
    f: impl FnOnce(&mut Transaction<'_>, &Buffer) -> Result<(), EditError>,
) {
    let mut buffer = open(text);
    let copy = buffer.clone();
    buffer
        .transact(&schemas(), "test", |tx| f(tx, &copy))
        .unwrap();
    assert_eq!(buffer.text(), expected);
    if text == expected {
        assert!(!buffer.can_undo(), "a change of nothing is no step");
        return;
    }
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), text);
    assert!(!buffer.is_modified());
    buffer.redo().unwrap();
    assert_eq!(buffer.text(), expected);
}

/// Runs one transaction that must fail, and checks the buffer is unchanged.
pub(crate) fn refused(
    text: &str,
    f: impl FnOnce(&mut Transaction<'_>, &Buffer) -> Result<(), EditError>,
) -> EditError {
    let mut buffer = open(text);
    let copy = buffer.clone();
    let error = buffer
        .transact(&schemas(), "test", |tx| f(tx, &copy))
        .unwrap_err();
    assert_eq!(buffer.text(), text);
    assert!(!buffer.can_undo());
    error
}

#[test]
fn insert_text_plain() {
    check("Hello world", "Hello, wide world", |tx, _| {
        tx.insert_text(5, ", wide")
    });
}

#[test]
fn insert_text_keeps_syntax_inside_words() {
    check("A word.", "A snake_case*x word.", |tx, _| {
        tx.insert_text(2, "snake_case*x ")
    });
}

#[test]
fn insert_text_escapes_what_markup_would_read() {
    check("A b", r"A \#x \[1\] \$5\$ b", |tx, _| {
        tx.insert_text(2, "#x [1] $5$ ")
    });
    check("A b", r"A \*bold\* b", |tx, _| tx.insert_text(2, "*bold* "));
    check(r"x", r"x\\", |tx, _| tx.insert_text(1, r"\"));
}

#[test]
fn insert_text_escapes_markers_at_line_start() {
    check("Text\n\nmore", "Text\n\n\\- more", |tx, _| {
        tx.insert_text(6, "- ")
    });
    check("Text\n\nmore", "Text\n\n\\= more", |tx, _| {
        tx.insert_text(6, "= ")
    });
}

#[test]
fn insert_text_beside_an_emphasis_goes_inside_it() {
    // A letter beside the delimiter would put it inside a word and undo
    // the emphasis: it goes in on the other side of the delimiter (#2067).
    // Beside two delimiters neither is inside a word.
    for (text, at, made) in [
        ("a *strong* b", 10, "a *strongx* b"),
        ("a *strong* b", 2, "a *xstrong* b"),
        ("a _em_ b", 6, "a _emx_ b"),
        ("a _em_ b", 2, "a _xem_ b"),
        ("*_both_*", 8, "*_both_*x"),
        ("*_both_*", 7, "*_bothx_*"),
        ("*_both_*", 0, "x*_both_*"),
        ("*a* _b_", 3, "*ax* _b_"),
        ("*a*", 3, "*ax*"),
        ("= *a*\n", 5, "= *ax*\n"),
        ("#grid[\n  | *a* | b |\n]", 14, "#grid[\n  | *ax* | b |\n]"),
    ] {
        check(text, made, |tx, _| tx.insert_text(at, "x"));
    }
    check("*a*", "*a1 b*", |tx, _| tx.insert_text(3, "1 b"));
    // What leaves the delimiter one stays where it was typed.
    for (typed, made) in [
        (" ", "*a*  b"),
        (",", "*a*, b"),
        (" x", "*a* x b"),
        ("*", "*a*\\* b"),
    ] {
        check("*a* b", made, |tx, _| tx.insert_text(3, typed));
    }
}

#[test]
fn insert_text_inside_strong_and_headings() {
    check("*ab*", "*axb*", |tx, _| tx.insert_text(2, "x"));
    check("= Title\n", "= Long Title\n", |tx, _| {
        tx.insert_text(2, "Long ")
    });
    check("= Title\n", "= Title\n", |tx, _| tx.insert_text(2, ""));
}

#[test]
fn insert_text_refuses_code_strings_and_line_breaks() {
    assert_eq!(
        refused("#question(marks: 3)[x]", |tx, _| tx.insert_text(12, "y")),
        EditError::NotInMarkup(12)
    );
    assert_eq!(
        refused("#image(\"a.png\")", |tx, _| tx.insert_text(9, "b")),
        EditError::NotInMarkup(9)
    );
    assert_eq!(
        refused("a", |tx, _| tx.insert_text(1, "b\nc")),
        EditError::LineBreakInText
    );
    assert!(matches!(
        refused("ż", |tx, _| tx.insert_text(1, "x")),
        EditError::NotCharBoundary(_)
    ));
}

#[test]
fn split_block_paragraph() {
    check("One two", "One\n\ntwo", |tx, _| tx.split_block(4));
    check("  One two", "  One\n\n  two", |tx, _| tx.split_block(5));
}

#[test]
fn split_block_list_items() {
    check("- one two\n", "- one\n- two\n", |tx, _| tx.split_block(5));
    check("  + one\n", "  + one\n  + \n", |tx, _| tx.split_block(7));
    check("3. three four\n", "3. three\n4. four\n", |tx, _| {
        tx.split_block(8)
    });
}

#[test]
fn split_block_keeps_a_pipe_row_whole() {
    let refuses = |marked: &str| {
        let at = marked.find('^').unwrap();
        let error = refused(&marked.replace('^', ""), |tx, _| tx.split_block(at));
        assert_eq!(error, EditError::InPipeRow(at), "{marked}");
    };
    for marked in [
        "#grid(columns: 2)[\n  | a^b | cd |\n  | e | f |\n]",
        "#grid[\n  | ^ab | cd |\n]",
        "#grid[\n  | ab^ | cd |\n]",
        "#grid[\n  | ab  ^  | cd |\n]",
        "#grid[\n  | ^ | cd |\n]",
        "#grid[\n  |^| cd |\n]",
        "#grid[\n  | ab | c^d\n]",
        "#grid[\n  | ab | cd^\n]",
        "#grid[\n  | ab | cd ^\n  | e | f\n]",
        "#grid[\n  | ab | cd^]",
        "#grid[\n  | #cell[a]^ | b |\n]",
        "#grid[\n  | *a^b* | cd |\n]",
        "#grid[\n  #for i in range(3) [\n    | a^b | cd |\n  ]\n]",
        "- #grid[\n    | a^b | cd |\n  ]",
    ] {
        refuses(marked);
    }
    // In brackets inside a row, and in a `#cell[..]`, a paragraph starts.
    check(
        "#grid[\n  | #cell[ab] | c |\n]",
        "#grid[\n  | #cell[a\n\n  b] | c |\n]",
        |tx, _| tx.split_block(18),
    );
    // After a row's last pipe the row stays whole.
    check(
        "#grid[\n  | a |\n  | b |\n]",
        "#grid[\n  | a |\n\n  \n  | b |\n]",
        |tx, _| tx.split_block(14),
    );
    check("#grid[#cell[ab]]", "#grid[#cell[a\n\nb]]", |tx, _| {
        tx.split_block(13)
    });
}

#[test]
fn join_blocks_undoes_a_split() {
    // Paragraphs, and a split block joined back.
    check("one\n\ntwo\n", "onetwo\n", |tx, _| tx.join_blocks(5));
    check("- one\n- two\n", "- onetwo\n", |tx, _| tx.join_blocks(8));
    check("3. three\n4. four\n", "3. threefour\n", |tx, _| {
        tx.join_blocks(12)
    });
    // A heading's text continues the paragraph before it, and a
    // paragraph's the heading.
    check("Text\n\n== Head\n", "TextHead\n", |tx, _| tx.join_blocks(9));
    check("= Head\n\nText\n", "= HeadText\n", |tx, _| {
        tx.join_blocks(8)
    });
    // Emphasis on either side stays whole.
    check("*bold*\n\n_it_\n", "*bold*_it_\n", |tx, _| {
        tx.join_blocks(8)
    });
    // Inside an element's body.
    check("#q[\n  one\n\n  two\n]\n", "#q[\n  onetwo\n]\n", |tx, _| {
        tx.join_blocks(13)
    });
    // A paragraph after a single line break still leaves an item, and
    // an empty item or heading before keeps its marker and takes the text.
    check("- one\ntwo\n", "- onetwo\n", |tx, _| tx.join_blocks(6));
    check("- \n\ntwo\n", "- two\n", |tx, _| tx.join_blocks(4));
    check("= \n\nText\n", "= Text\n", |tx, _| tx.join_blocks(4));
    // An offset among the spaces after a marker joins without them.
    check("- one\n-   two\n", "- onetwo\n", |tx, _| tx.join_blocks(8));
    // Labels, references and links end a block as text does, and an
    // embedded call may start the block after.
    check(
        "= Intro <intro>\n\nText\n",
        "= Intro <intro>Text\n",
        |tx, _| tx.join_blocks(17),
    );
    check("see @fig\n\ntwo\n", "see #[@fig]two\n", |tx, _| {
        tx.join_blocks(10)
    });
    check("one\n\n#q[x] two\n", "one#q[x] two\n", |tx, _| {
        tx.join_blocks(5)
    });
    // A nested item joins the item it is nested in.
    check("- a\n  - b\n", "- ab\n", |tx, _| tx.join_blocks(8));
}

#[test]
fn join_blocks_refuses_what_is_not_a_join() {
    // Not at the start of a block's text.
    assert_eq!(
        refused("one\n\ntwo\n", |tx, _| tx.join_blocks(6)),
        EditError::NotAtBlockStart(6)
    );
    assert_eq!(
        refused("- one\n- two\n", |tx, _| tx.join_blocks(6)),
        EditError::NotAtBlockStart(6)
    );
    // A line break inside a paragraph or an item is no block break.
    assert_eq!(
        refused("one\ntwo\n", |tx, _| tx.join_blocks(4)),
        EditError::NotAtBlockStart(4)
    );
    assert_eq!(
        refused("- one\n  two\n", |tx, _| tx.join_blocks(8)),
        EditError::NotAtBlockStart(8)
    );
    // Nothing before, an element's closing bracket before, or the start
    // of a body.
    assert_eq!(
        refused("one\n", |tx, _| tx.join_blocks(0)),
        EditError::NothingToJoin(0)
    );
    assert_eq!(
        refused("#q[a]\n\ntwo\n", |tx, _| tx.join_blocks(7)),
        EditError::NothingToJoin(7)
    );
    assert_eq!(
        refused("#q[\n  one\n]\n", |tx, _| tx.join_blocks(6)),
        EditError::NothingToJoin(6)
    );
    assert_eq!(
        refused("$ x $\n\ntwo\n", |tx, _| tx.join_blocks(7)),
        EditError::NothingToJoin(7)
    );
}

#[test]
fn delete_range_within_and_across_blocks() {
    // Text alone.
    check("Hello wide world", "Hello world", |tx, _| {
        tx.delete_range(6..11)
    });
    // Across paragraphs: the second joins the first.
    check("one two\n\nthree four\n", "one four\n", |tx, _| {
        tx.delete_range(4..15)
    });
    // Into a heading and out of an item: the heading's marker goes, an
    // item's stays where the range starts in it.
    check("Text\n\n= Head\n", "Tead\n", |tx, _| tx.delete_range(2..10));
    check("- one\n- two\n", "- owo\n", |tx, _| tx.delete_range(3..9));
    // Into and out of emphasis: its delimiters stay.
    check("a *bold* b\n", "a *bo* b\n", |tx, _| tx.delete_range(5..7));
    check("a *bold* b\n", "a *ld* b\n", |tx, _| tx.delete_range(2..5));
    // Where the kept delimiter would no longer read as one, the emphasis
    // is written as a call.
    check("a *bold* b\n", "a#strong[ld] b\n", |tx, _| {
        tx.delete_range(1..5)
    });
    // Across an element: its call and brackets stay, its text goes.
    let text = "one\n\n#q(marks: 2)[ans wer]\n\ntwo\n";
    check(text, "one\n\n#q(marks: 2)[an]wo\n", |tx, _| {
        tx.delete_range(20..29)
    });
    check(text, "o#q(marks: 2)[s wer]\n\ntwo\n", |tx, _| {
        tx.delete_range(1..20)
    });
    // Deleting only the break before a heading or item joins it too.
    check("Text\n\n= Head\n", "TextHead\n", |tx, _| {
        tx.delete_range(4..6)
    });
    check("one\n- two\n", "onetwo\n", |tx, _| tx.delete_range(3..4));
    check("- a\n  - b\n", "- ab\n", |tx, _| tx.delete_range(3..5));
    // A range ending inside a longer marker takes it whole.
    check("Text\n\n== Head\n", "TeHead\n", |tx, _| {
        tx.delete_range(2..7)
    });
    check("Text\n\n10. Head\n", "TeHead\n", |tx, _| {
        tx.delete_range(2..8)
    });
    // A break left before it keeps it what it is.
    check("Text\n\n= Head\n", "Text\n= Head\n", |tx, _| {
        tx.delete_range(5..6)
    });
    // Into a reference's supplement and a table row: the reference and
    // the pipes stay.
    check("see @fig[p. 2] and\n", "s@fig[2] and\n", |tx, _| {
        tx.delete_range(1..12)
    });
    check("a\n\n| b | c |\n", "|  | c |\n", |tx, _| {
        tx.delete_range(0..6)
    });
    // An escape or shorthand the range cuts into goes whole.
    check("a \\# b --- c\n", "a  c\n", |tx, _| tx.delete_range(3..9));
    // All of a span's or a body's text: the delimiters stay.
    check("a *bold* b\n", "a ** b\n", |tx, _| tx.delete_range(3..7));
    check("#q[ans]\n", "#q[]\n", |tx, _| tx.delete_range(3..6));
    // A call the range holds whole takes its `#` with it, even when the
    // range starts after the `#`.
    check("a #q[x] b\n", "a  b\n", |tx, _| tx.delete_range(3..7));
    // A whole element inside the range goes with its `#`.
    check("a #q[x] b\n", "a b\n", |tx, _| tx.delete_range(2..8));
}

#[test]
fn deleting_text_keeps_the_markup_beside_it() {
    // The space goes and the emphasis stays on its letters (#2083).
    for (text, range, made) in [
        ("the *bold* word", 10..11, "the #strong[bold]word"),
        ("the *bold* word", 3..4, "the#strong[bold] word"),
        ("the _it_ word", 8..9, "the #emph[it]word"),
        ("the _it_ word", 3..4, "the#emph[it] word"),
        ("1 *2* 3", 1..2, "1#strong[2] 3"),
        ("= A *b* c\n", 7..8, "= A #strong[b]c\n"),
        ("#q[a *b* c]", 8..9, "#q[a #strong[b]c]"),
        (
            "#grid[\n  | *a* b |\n]",
            14..15,
            "#grid[\n  | #strong[a]b |\n]",
        ),
        // Only the emphasis beside it.
        ("*a _b_ c*", 6..7, "*a #emph[b]c*"),
        ("*_a_* b", 5..6, "*_a_*b"),
        ("*a* *b*", 3..4, "*a**b*"),
        // Punctuation goes from inside or outside.
        ("x*(a)* b", 2..3, "x#strong[a)] b"),
        ("*a*, b", 3..5, "#strong[a]b"),
        // What a call would take in stays text.
        ("see *fig* (a)", 9..10, "see *fig*(a)"),
        ("see *fig*(a)", 3..4, "see#strong[fig]\\(a)"),
        ("see *fig*.a", 3..4, "see#strong[fig]\\.a"),
        ("see *fig*. A", 3..4, "see#strong[fig]. A"),
        // A star that was a character stays one.
        ("a*b c", 0..1, "\\*b c"),
        ("a*b c", 2..3, "a\\* c"),
        ("x*y z*w", 2..5, "x\\*\\*w"),
        ("*a*b*", 3..4, "*a\\**"),
        ("a_b c", 2..3, "a\\_ c"),
        // References, links and variables end where they ended.
        ("see @fig shows", 8..9, "see #[@fig]shows"),
        ("see @fig: so", 9..10, "see #[@fig]:so"),
        ("see @fig[p. 2] so", 14..15, "see @fig[p. 2]so"),
        ("a #x is", 4..5, "a #[#x]is"),
        ("a #x. The", 5..6, "a #x\\.The"),
        ("a #f() (b)", 6..7, "a #f()\\(b)"),
        ("a #f() b", 6..7, "a #f()b"),
        ("to https://a.b so", 14..15, "to #[https://a.b]so"),
        ("to https://a.b. So", 15..16, "to #[https://a.b]\\.So"),
        ("to https://a.b (c)", 14..15, "to #[https://a.b]\\(c)"),
        ("the `code` so", 10..11, "the `code`so"),
        ("the $x$ so", 7..8, "the $x$so"),
        ("a #[b] (c)", 6..7, "a #[b]\\(c)"),
        // A bracket goes with the one that closes it.
        ("see @fig [2] now", 8..9, "see #[@fig]\\[2\\] now"),
        ("a #b [x [y] z] c", 4..5, "a #b\\[x [y] z\\] c"),
        (
            "#grid[\n| #b [x | y] | z |\n]",
            11..12,
            "#grid[\n| #b\\[x \\| y\\] | z |\n]",
        ),
        ("a #b [x) c", 4..5, "a #b\\[x) c"),
        ("the *a [0, 1) b* is", 16..17, "the #strong[a \\[0, 1) b]is"),
        ("the *a [b] c* is", 13..14, "the #strong[a [b] c]is"),
        // A label's name goes on over a colon before a letter.
        ("see @fig :b", 8..9, "see #[@fig]:b"),
        ("see @fig : b", 8..9, "see @fig: b"),
        ("meet @ home", 6..7, "meet \\@home"),
        ("a < b > c", 3..4, "a \\<b > c"),
        // The start of the text is no start of a line.
        ("see *2. Way* now", 12..13, "see #strong[2\\. Way]now"),
        ("see *- a* b", 9..10, "see #strong[\\- a]b"),
        ("see _== a_ b", 10..11, "see #emph[\\== a]b"),
        // No comment is made.
        ("a / / b", 3..4, "a /\\/ b"),
        ("a/ *b* c", 2..3, "a/#strong[b] c"),
        ("*b* /c", 3..4, "#strong[b]/c"),
    ] {
        check(text, made, |tx, _| tx.replace_text(range.clone(), ""));
        check(text, made, |tx, _| tx.delete_range(range));
    }
    // Text of a string goes too.
    check("#f(\"a b\")", "#f(\"ab\")", |tx, _| {
        tx.replace_text(5..6, "")
    });
    // An edit that would leave an error is refused.
    assert_eq!(
        refused("a *b* c", |tx, _| tx.replace_text(4..5, "")),
        EditError::Unbalanced
    );
    // In a file with errors, deleting goes on.
    check("a ] *b*c d", "a ] *b*cd", |tx, _| tx.replace_text(8..9, ""));
}

#[test]
fn replace_text_types_over_a_range() {
    for (text, range, with, made) in [
        ("a teh b", 2..5, "the", "a the b"),
        ("a*teh b", 2..5, "the", "a*the b"),
        ("*teh* b", 1..4, "the", "*the* b"),
        ("*a* b", 3..4, ",", "*a*,b"),
        ("*a* b", 3..4, "s", "#strong[a]sb"),
        ("a b", 2..3, "#c", "a \\#c"),
        ("a*b c", 2..3, "#", "a\\*\\# c"),
        ("ab", 1..1, "x", "axb"),
    ] {
        check(text, made, |tx, _| tx.replace_text(range, with));
    }
}

#[test]
fn other_edits_keep_the_markup_beside_them() {
    // Typing beside a star that is a character.
    check("a*b", "a \\*b", |tx, _| tx.insert_text(1, " "));
    check("a*b", "a\\* b", |tx, _| tx.insert_text(2, " "));
    // Typing after a character that a letter would make syntax.
    check("a <", "a \\<b", |tx, _| tx.insert_text(3, "b"));
    check("a@", "a\\@b", |tx, _| tx.insert_text(2, "b"));
    check("a*b", "a\n\n\\*b", |tx, _| tx.split_block(1));
    check("*a*\n\nb\n", "#strong[a]b\n", |tx, _| tx.join_blocks(5));
    check("*a* #term[x]b", "*a* b", |tx, b| tx.delete_node(call(b, 0)));
    check("*a*#term[x]b", "#strong[a]b", |tx, b| {
        tx.delete_node(call(b, 0))
    });
    // Emphasis beside emphasis that is taken off.
    check("_a_*b*", "#emph[a]b", |tx, _| {
        tx.toggle_emphasis(4..5, folio_edit::Emphasis::Strong)
    });
    // An element inserted beside a star that is a character, or around it.
    check("a*b", "a\\*#term[]b", |tx, _| {
        tx.insert_element(2, "term", &[], None)
    });
    check("a*b", "a\\*#f()b", |tx, _| tx.insert_call(2..2, "#f()"));
    check("a*b", "a#term[\\*b]", |tx, _| tx.wrap_in(1..3, "term"));
}

#[test]
fn moving_markup_keeps_it_and_what_it_lands_beside() {
    use folio_syntax::{LinkedNode, SyntaxKind};
    let moved = |text: &str, kind: SyntaxKind, to: usize| {
        let mut buffer = open(text);
        let node = LinkedNode::new(buffer.source().root())
            .children()
            .find(|n| n.kind() == kind)
            .and_then(|n| buffer.node_id(n.span()))
            .expect("the node");
        buffer
            .transact(&schemas(), "move", |tx| tx.move_node(node, to))
            .expect("moved");
        let made = buffer.text().to_string();
        buffer.undo().expect("undone");
        assert_eq!(buffer.text(), text);
        made
    };
    // Emphasis moved into a word, before a bracket.
    assert_eq!(
        moved("*1. b* and a(c)", SyntaxKind::Strong, 12),
        " and a#strong[1\\. b]\\(c)"
    );
    assert_eq!(
        moved("_b [_ and a[c] d", SyntaxKind::Emph, 11),
        " and a#emph[b \\[]\\[c\\] d"
    );
    // Not whole: moved as it is.
    assert_eq!(moved("a b *café", SyntaxKind::Strong, 1), "a*café b ");
    // A call behind a link stays out of it.
    assert_eq!(
        moved("#term[x] see https://a.b", SyntaxKind::FuncCall, 24),
        " see #[https://a.b]#term[x]"
    );
}

#[test]
fn delete_range_refuses_code_and_math() {
    assert_eq!(
        refused("a #q(marks: 2)[x]\n", |tx, _| tx.delete_range(1..10)),
        EditError::NotInMarkup(5)
    );
    assert_eq!(
        refused("a #f(\"hello\") b\n", |tx, _| tx.delete_range(7..14)),
        EditError::NotInMarkup(7)
    );
    assert_eq!(
        refused("a $x + y$ b\n", |tx, _| tx.delete_range(1..5)),
        EditError::NotInMarkup(2)
    );
}

#[test]
fn set_field_replaces_a_value() {
    check(
        "#question(marks: 3)[Q]",
        "#question(marks: 4)[Q]",
        |tx, b| tx.set_field(call(b, 0), "marks", "4"),
    );
}

#[test]
fn set_field_adds_after_the_last_argument() {
    check(
        "#question(marks: 3)[Q]",
        "#question(marks: 3, level: \"core\")[Q]",
        |tx, b| tx.set_field(call(b, 0), "level", "\"core\""),
    );
    check("#question()[Q]", "#question(marks: 2)[Q]", |tx, b| {
        tx.set_field(call(b, 0), "marks", "2")
    });
}

#[test]
fn set_field_replaces_a_value_given_by_position() {
    check("#image(\"a.png\")", "#image(\"b.png\")", |tx, b| {
        tx.set_field(call(b, 0), "path", "\"b.png\"")
    });
    check(
        "#figure[#image(\"a.png\")][Old caption] <fig>",
        "#figure[#image(\"a.png\")][New caption] <fig>",
        |tx, b| tx.set_field(call(b, 0), "caption", "[New caption]"),
    );
    check("#figure([B], [Old])", "#figure([B], [New])", |tx, b| {
        tx.set_field(call(b, 0), "caption", "[New]")
    });
    // A caption not given by position is given by name.
    check("#figure[B]", "#figure(caption: [C])[B]", |tx, b| {
        tx.set_field(call(b, 0), "caption", "[C]")
    });
    // Behind a spread, positions are not the text's: the field is given
    // by name, and evaluation reports a clash.
    check(
        "#figure(..xs)[Old]",
        "#figure(..xs, caption: [New])[Old]",
        |tx, b| tx.set_field(call(b, 0), "caption", "[New]"),
    );
    // A trailing content block takes only a content block.
    let error = refused("#figure[B][Old]", |tx, b| {
        tx.set_field(call(b, 0), "caption", "none")
    });
    assert!(matches!(error, EditError::InvalidValue { .. }));
}

#[test]
fn set_field_opens_parentheses() {
    check(
        "#question[Q] /* c */",
        "#question(marks: 2)[Q] /* c */",
        |tx, b| tx.set_field(call(b, 0), "marks", "2"),
    );
    check("#exam.part[P]", "#exam.part(marks: 1)[P]", |tx, b| {
        tx.set_field(call(b, 0), "marks", "1")
    });
}

#[test]
fn set_field_keeps_a_multiline_layout() {
    check(
        "#question(\n  marks: 3,\n)[Q]",
        "#question(\n  marks: 3,\n  level: \"extension\",\n)[Q]",
        |tx, b| tx.set_field(call(b, 0), "level", "\"extension\""),
    );
}

#[test]
fn set_field_leaves_a_scoped_argument() {
    check(
        "#question(override@markscheme: (marks: 1))[Q]",
        "#question(override@markscheme: (marks: 1), override: (fill: red))[Q]",
        |tx, b| tx.set_field(call(b, 0), "override", "(fill: red)"),
    );
}

#[test]
fn set_field_checks_the_schema() {
    let unknown = refused("#question[Q]", |tx, b| {
        tx.set_field(call(b, 0), "colour", "1")
    });
    assert!(matches!(unknown, EditError::UnknownField { .. }));
    let body = refused("#question[Q]", |tx, b| {
        tx.set_field(call(b, 0), "body", "[x]")
    });
    assert!(matches!(body, EditError::UnknownField { .. }));
    let ty = refused("#question[Q]", |tx, b| {
        tx.set_field(call(b, 0), "marks", "\"3\"")
    });
    assert!(matches!(ty, EditError::InvalidValue { .. }));
    let choice = refused("#question[Q]", |tx, b| {
        tx.set_field(call(b, 0), "level", "\"hard\"")
    });
    assert!(matches!(choice, EditError::InvalidValue { .. }));
    let two = refused("#question[Q]", |tx, b| {
        tx.set_field(call(b, 0), "marks", "1, 2")
    });
    assert!(matches!(two, EditError::InvalidValue { .. }));
    let element = refused("#unknown[Q]", |tx, b| {
        tx.set_field(call(b, 0), "marks", "1")
    });
    assert_eq!(element, EditError::UnknownElement("unknown".into()));
    // An expression that is not a literal is left for evaluation to check.
    check("#question[Q]", "#question(marks: total / 2)[Q]", |tx, b| {
        tx.set_field(call(b, 0), "marks", "total / 2")
    });
}

/// The content of a call that names switches is its body, not its variant
/// (SPEC §6.2).
#[test]
fn set_field_beside_a_switch() {
    check(
        "#in-variant(audience: \"teacher\")[a]",
        "#in-variant(audience: \"student\")[a]",
        |tx, b| tx.set_field(call(b, 0), "audience", "\"student\""),
    );
    check(
        "#in-variant(audience: \"teacher\")[a]",
        "#in-variant(audience: \"teacher\", variant: \"key\")[a]",
        |tx, b| tx.set_field(call(b, 0), "variant", "\"key\""),
    );
    check(
        "#in-variant(\"key\")[a]",
        "#in-variant(\"exam\")[a]",
        |tx, b| tx.set_field(call(b, 0), "variant", "\"exam\""),
    );
}

#[test]
fn remove_field() {
    check("#question(marks: 3)[Q]", "#question[Q]", |tx, b| {
        tx.remove_field(call(b, 0), "marks")
    });
    check(
        "#question(marks: 3, level: \"core\")[Q]",
        "#question(level: \"core\")[Q]",
        |tx, b| tx.remove_field(call(b, 0), "marks"),
    );
    check(
        "#question(marks: 3, level: \"core\")[Q]",
        "#question(marks: 3)[Q]",
        |tx, b| tx.remove_field(call(b, 0), "level"),
    );
    check(
        "#question(\n  marks: 3,\n  level: \"core\",\n)[Q]",
        "#question(\n  marks: 3,\n)[Q]",
        |tx, b| tx.remove_field(call(b, 0), "level"),
    );
    check("#question[Q]", "#question[Q]", |tx, b| {
        tx.remove_field(call(b, 0), "marks")
    });
    let required = refused("#image(path: \"a.png\")", |tx, b| {
        tx.remove_field(call(b, 0), "path")
    });
    assert_eq!(required, EditError::RequiredField("path".into()));
}

#[test]
fn set_class_and_hints() {
    check(
        "#question[Q]",
        "#question(class: \"hard long\")[Q]",
        |tx, b| tx.set_class(call(b, 0), &["hard", "long"]),
    );
    check("#question(class: \"hard\")[Q]", "#question[Q]", |tx, b| {
        tx.set_class(call(b, 0), &[])
    });
    check(
        "#question[Q]",
        "#question(placement: \"top\")[Q]",
        |tx, b| tx.set_hint(call(b, 0), "placement", Some("\"top\"")),
    );
    check(
        "#question(placement: \"top\")[Q]",
        "#question[Q]",
        |tx, b| tx.set_hint(call(b, 0), "placement", None),
    );
    let class = refused("#question[Q]", |tx, b| tx.set_class(call(b, 0), &["a b"]));
    assert!(matches!(class, EditError::InvalidValue { .. }));
    let hint = refused("#question[Q]", |tx, b| {
        tx.set_hint(call(b, 0), "marks", Some("1"))
    });
    assert_eq!(hint, EditError::NotAHint("marks".into()));
}

#[test]
fn wrap_in() {
    check(
        "Newton's law holds.",
        "#term[Newton's law] holds.",
        |tx, _| tx.wrap_in(0..12, "term"),
    );
    check("a *b* c", "a #term[*b*] c", |tx, _| {
        tx.wrap_in(2..5, "term")
    });
    let unbalanced = refused("a *b c* d", |tx, _| tx.wrap_in(2..5, "term"));
    assert_eq!(unbalanced, EditError::Unbalanced);
    let no_body = refused("a b", |tx, _| tx.wrap_in(0..1, "image"));
    assert_eq!(no_body, EditError::NoBody("image".into()));
    let unknown = refused("a b", |tx, _| tx.wrap_in(0..1, "nope"));
    assert_eq!(unknown, EditError::UnknownElement("nope".into()));
}

#[test]
fn delete_and_move_nodes() {
    check("A #term[x] b", "A  b", |tx, b| tx.delete_node(call(b, 0)));
    check("#term[x] a #term[y]", " a #term[y]#term[x]", |tx, b| {
        tx.move_node(call(b, 0), 19)
    });
    let inside = refused("#term[xyz]", |tx, b| tx.move_node(call(b, 0), 7));
    assert_eq!(inside, EditError::MoveInsideItself);
}

#[test]
fn operations_see_each_other() {
    // A transaction of several operations is one step of the history.
    let mut buffer = open("#question[Q]");
    let id = call(&buffer, 0);
    buffer
        .transact(&schemas(), "Edit question", |tx| {
            tx.set_field(id, "marks", "2")?;
            tx.set_field(id, "level", "\"core\"")?;
            tx.insert_text(tx.text().len() - 1, " more")
        })
        .unwrap();
    assert_eq!(
        buffer.text(),
        "#question(marks: 2, level: \"core\")[Q more]"
    );
    assert_eq!(buffer.undo_label(), Some("Edit question"));
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), "#question[Q]");
    assert!(!buffer.can_undo());
}

#[test]
fn insert_element() {
    check("A b", "A #term[]b", |tx, _| {
        tx.insert_element(2, "term", &[], None)
    });
    check(
        "Q\n\n",
        "Q\n\n#question(marks: 2, level: \"core\")[Text]",
        |tx, _| {
            tx.insert_element(
                3,
                "question",
                &[("marks", "2"), ("level", "\"core\"")],
                Some("Text"),
            )
        },
    );
    check("See ", "See #image(path: \"a.png\")", |tx, _| {
        tx.insert_element(4, "image", &[("path", "\"a.png\"")], None)
    });
    check("x", "x#exam.part[]", |tx, _| {
        tx.insert_element(1, "exam.part", &[], None)
    });
    let required = refused("x", |tx, _| tx.insert_element(1, "image", &[], None));
    assert_eq!(required, EditError::RequiredField("path".into()));
    let no_body = refused("x", |tx, _| {
        tx.insert_element(1, "image", &[("path", "\"a\"")], Some("b"))
    });
    assert_eq!(no_body, EditError::NoBody("image".into()));
    let twice = refused("x", |tx, _| {
        tx.insert_element(1, "question", &[("marks", "1"), ("marks", "2")], None)
    });
    assert!(matches!(twice, EditError::InvalidValue { .. }));
    let ty = refused("x", |tx, _| {
        tx.insert_element(1, "question", &[("marks", "\"1\"")], None)
    });
    assert!(matches!(ty, EditError::InvalidValue { .. }));
    let code = refused("#question(marks: 1)[x]", |tx, _| {
        tx.insert_element(17, "term", &[], None)
    });
    assert!(matches!(
        code,
        EditError::NotInMarkup(17) | EditError::Unbalanced
    ));
    let body = refused("x", |tx, _| tx.insert_element(1, "term", &[], Some("a]")));
    assert_eq!(body, EditError::Unbalanced);
}

#[test]
fn may_be_content_follows_evaluation() {
    let arg = |code: &str| {
        let root = folio_syntax::parse_code(code);
        let expr = root
            .children()
            .find(|c| !c.kind().is_trivia())
            .expect("an expression")
            .clone();
        folio_edit::may_be_content(&expr)
    };
    assert!(arg("[a]"));
    assert!(arg("body"));
    assert!(arg("[a] + [b]"));
    assert!(arg("([a])"));
    assert!(!arg("\"2-\""));
    assert!(!arg("1 + 2"));
    assert!(!arg("<intro>"));
    assert!(!arg("$v$"));
    assert!(!arg("(1, 2)"));
}

#[test]
fn insert_call() {
    let q = "#qty(40, \"m\")";
    check("At 40 here", "At #qty(40, \"m\") here", |tx, _| {
        tx.insert_call(3..5, q)
    });
    check("At ", "At #qty(40, \"m\")", |tx, _| tx.insert_call(3..3, q));
    check("*At b*", "*At #qty(40, \"m\")b*", |tx, _| {
        tx.insert_call(4..4, q)
    });
    check("*b*", "*#qty(40, \"m\")b*", |tx, _| tx.insert_call(1..1, q));
    check("#mark[3]", "#mark[3#qty(40, \"m\")]", |tx, _| {
        tx.insert_call(7..7, q)
    });
    check("= T", "= #qty(40, \"m\")T", |tx, _| tx.insert_call(2..2, q));
    // Never inside a string, code or maths, nor over a call's syntax.
    for (text, range) in [
        ("#figure(caption: \"Speed 40\")[x]", 24..26),
        ("#figure(caption: \"Speed \")[x]", 24..24),
        ("#let g = 40\n", 9..11),
        ("$40$", 1..3),
        ("*a* b", 0..3),
        ("A #foobar(1) b", 6..6),
        ("See @fig here", 7..7),
        ("$x + y$", 3..3),
        ("\n= Forces\n", 1..1),
        ("- item", 0..0),
    ] {
        let error = refused(text, |tx, _| tx.insert_call(range.clone(), q));
        assert!(
            matches!(error, EditError::NotInMarkup(_) | EditError::Unbalanced),
            "{text}: {error:?}"
        );
    }
    let bad = refused("x", |tx, _| tx.insert_call(0..0, "qty(1)"));
    assert!(matches!(bad, EditError::InvalidValue { .. }));
}

/// Types `typed` a character at a time at the `^` of `at`, as the page view
/// does, undoing each step after.
fn typed(at: &str, typed: &str) -> String {
    let text = at.replace('^', "");
    let mut buffer = open(&text);
    let mut place = at.find('^').unwrap();
    for c in typed.chars() {
        let before = buffer.text().len();
        buffer
            .transact(&schemas(), "type", |tx| {
                tx.insert_text(place, c.encode_utf8(&mut [0; 4]))
            })
            .unwrap_or_else(|e| panic!("{c:?} in {at:?} after {:?}: {e}", buffer.text()));
        place += buffer.text().len() - before;
    }
    let made = buffer.text().to_owned();
    while buffer.can_undo() {
        buffer.undo().unwrap();
    }
    assert_eq!(buffer.text(), text);
    made
}

#[test]
fn insert_text_keeps_spaces_typed_at_the_ends_of_a_node() {
    for at in [
        // Cells: empty, at an end of their text, in their blank, in the
        // last cell of an open row and in a call.
        "#grid[\n  | ^ | b |\n]\n",
        "#grid[\n  |^| b |\n]\n",
        "#grid[\n  | a^ | b |\n]\n",
        "#grid[\n  | ^a | b |\n]\n",
        "#grid[\n  | a  ^  | b |\n]\n",
        "#grid[\n  | a | ^ |\n]\n",
        "#grid[\n  | a | b^\n]\n",
        "#grid[\n  | $x$^ | b |\n]\n",
        "#grid[#cell[^]]\n",
        "#grid[#cell[a^]]\n",
        // Items, headings and paragraphs.
        "- a^\n- b\n",
        "- ^\n- b\n",
        "+ a^",
        "- a\n\n  b^\n",
        "/ T^: a\n",
        "/ T: a^\n",
        "= A^\n\nb\n",
        "= A^",
        "= A^ <l>\n",
        "a^\n\nb\n",
        "a^",
        // Bodies.
        "#question[^]\n",
        "#question[a^]\n",
        "#question[\n  a^\n]\n",
    ] {
        for text in ["0 m/s", " top speed", "a  b ", "x"] {
            assert_eq!(typed(at, text), at.replace('^', text));
        }
    }
}

#[test]
fn insert_text_refuses_a_space_that_changes_the_structure() {
    // The item becomes nested in the item before it.
    refused("- a\n- b", |tx, _| tx.insert_text(4, " "));
    // The body becomes text after the call.
    refused("#term[a]", |tx, _| tx.insert_text(5, " "));
    refused("#(1 + 2)", |tx, _| tx.insert_text(3, " "));
    // An empty line between two paragraphs, where a word after it is none.
    refused("ab\n\n\n\ncd", |tx, _| tx.insert_text(4, " "));
    // A cell of its own after the row's last pipe.
    refused("#grid[\n  | a |\n]", |tx, _| tx.insert_text(14, "x"));
}

#[test]
fn insert_text_after_a_name_stays_out_of_it() {
    // A letter would go on the name of a reference, a variable or a link
    // (D-2229-1): it is put in brackets in the same step.
    for (text, at, typed, made) in [
        ("see @fig b", 8, "s", "see #[@fig]s b"),
        ("see @fig", 8, "1 b", "see #[@fig]1 b"),
        ("a @fig- b", 7, "x", "a #[@fig]-x b"),
        ("*@fig*", 5, "s", "*#[@fig]s*"),
        ("- @fig", 6, "s", "- #[@fig]s"),
        ("a #speed b", 8, "s", "a #[#speed]s b"),
        ("a #a.b", 6, "s", "a #[#a.b]s"),
        ("a #speed. b", 9, "s", "a #speed\\.s b"),
        ("a #5", 4, "1", "a #[#5]1"),
        ("at https://a.b so", 14, "s", "at #[https://a.b]s so"),
        // What does not go on the name leaves it as it is.
        ("see @fig b", 8, ",", "see @fig, b"),
        ("see @fig b", 8, " s", "see @fig s b"),
        ("a #speed b", 8, "(", "a #speed\\( b"),
        ("a $x$ b", 5, "s", "a $x$s b"),
    ] {
        check(text, made, |tx, _| tx.insert_text(at, typed));
    }
    assert_eq!(typed("see @fig^ b", "s, so"), "see #[@fig]s, so b");
    assert_eq!(typed("a #speed^", ".x"), "a #speed\\.x");
}

#[test]
fn insert_text_keeps_the_characters_beside_it_characters() {
    // A marker typed before a line's text, a sign made of two characters.
    for (text, at, typed, made) in [
        ("-b", 1, " ", "\\- b"),
        ("=b", 1, " ", "\\= b"),
        ("1.b", 2, " ", "1\\. b"),
        (". b", 0, "1", "1\\. b"),
        ("a - b", 3, "5", "a \\-5 b"),
        ("a@ b", 2, "x", "a\\@x b"),
        ("a*b", 1, " ", "a \\*b"),
    ] {
        check(text, made, |tx, _| tx.insert_text(at, typed));
    }
    assert_eq!(typed("^b", "- "), "\\- b");
    assert_eq!(typed("a = ^", "-5"), "a = \\-5");
    // A marker that is one stays.
    check("- b", "- xb", |tx, _| tx.insert_text(2, "x"));
}

#[test]
fn insert_text_into_raw_text() {
    for (at, made) in [
        (3, "a `*xcode` b"),
        (5, "a `co*xde` b"),
        (7, "a `code*x` b"),
        (8, "a `code`\\*x b"),
    ] {
        check("a `code` b", made, |tx, _| tx.insert_text(at, "*x"));
    }
    check("```py\na = 1\n```", "```py\na \\ = 1\n```", |tx, _| {
        tx.insert_text(7, " \\")
    });
    check("a `code` b", "a `cxe` b", |tx, _| {
        tx.replace_text(4..6, "x")
    });
    // A backtick would end it, and there are no escapes; the tag is no text.
    refused("a `code` b", |tx, _| tx.insert_text(5, "`"));
    refused("a `code` b", |tx, _| tx.replace_text(4..6, "`"));
    refused("```py\na\n```", |tx, _| tx.insert_text(4, "x"));
    // A line break goes on in the block, and makes two of code in a line.
    // The block's own indentation, which is not shown, goes on in each line.
    check(
        "```\n  a = 1\n  b\n  ```",
        "```\n  a =\n   1\n  b\n  ```",
        |tx, _| tx.split_block(9),
    );
    check("```\n    a\n```", "```\n    a\n\n```", |tx, _| {
        tx.split_block(9)
    });
    check("```\n    a\n```", "```\n\n    a\n```", |tx, _| {
        tx.split_block(4)
    });
    let empty = "- ```\n  a\n\n    b\n  ```";
    check(empty, "- ```\n  a\n  x\n    b\n  ```", |tx, _| {
        tx.insert_text(10, "x")
    });
    check(empty, "- ```\n  a\n    \n    b\n  ```", |tx, _| {
        tx.insert_text(10, "  ")
    });
    for (at, made) in [
        (5, "a `co`\n\n`de` b"),
        (7, "a `code`\n\nb"),
        (3, "a\n\n`code` b"),
    ] {
        check("a `code` b", made, |tx, _| tx.split_block(at));
    }
    check("- a `code`", "- a `co`\n- `de`", |tx, _| tx.split_block(7));
    refused("a ```py co``` b", |tx, _| tx.split_block(9));
    // In code it is a value.
    refused("#f(`code`)", |tx, _| tx.insert_text(5, "x"));
}

#[test]
fn replace_text_leaves_no_marker_at_the_start_of_a_line() {
    for (text, range, made) in [
        ("b - c", 0..1, " \\- c"),
        ("b - c", 0..2, "\\- c"),
        ("In = c", 0..3, "\\= c"),
        ("a1. b", 0..1, "1\\. b"),
        ("1x. b", 1..2, "1\\. b"),
        ("-x b", 1..2, "\\- b"),
        ("x\nb + c", 2..4, "x\n\\+ c"),
        ("- b - c", 2..4, "- \\- c"),
        ("#term[b - c]", 6..8, "#term[\\- c]"),
        // An item before the line does not take it in.
        ("- a\nb - c", 4..5, "- a\n\\- c"),
        // What was no marker before is none after.
        ("= 1. Intro", 9..10, "= 1. Intr"),
        ("#grid[\n  | - 5 |\n]", 13..14, "#grid[\n  | -  |\n]"),
        ("$x$ = 5", 0..3, " \\= 5"),
        // A blank alone leaves the markup it was in.
        ("#link(\"a\")[ ]", 11..12, "#link(\"a\")[]"),
        // Hyphens stay two.
        ("a -x- b", 3..4, "a -\\- b"),
        // Markers that are ones stay.
        ("- ab", 2..3, "- b"),
        ("x a\n\n- b", 0..2, "a\n\n- b"),
    ] {
        check(text, made, |tx, _| tx.replace_text(range, ""));
    }
}

/// On the empty line that Enter at a paragraph's end leaves, text is a
/// paragraph of its own (D-2235-1).
#[test]
fn text_on_an_empty_line_is_a_paragraph() {
    for (text, at, typed, expected) in [
        ("One\n\n\n", 5, "b", "One\n\nb\n"),
        ("One\n\n\n\nTwo\n", 5, "b", "One\n\nb\n\nTwo\n"),
        ("One\n\n  \n\nTwo\n", 7, "- b", "One\n\n  \\- b\n\nTwo\n"),
        ("One\n\n\n\nTwo\n", 5, " \tb", "One\n\nb\n\nTwo\n"),
        ("= One\n\n\n", 7, "b", "= One\n\nb\n"),
        ("- a\n\n\n\n- b\n", 5, "=", "- a\n\n\\=\n\n- b\n"),
        (
            "One\n\n\n\n#term[a]\n",
            5,
            "a*b*",
            "One\n\na\\*b\\*\n\n#term[a]\n",
        ),
        ("#q[\n  One\n\n  \n]\n", 13, "b", "#q[\n  One\n\n  b\n]\n"),
        ("#q[One\n\n]", 8, "b", "#q[One\n\nb]"),
    ] {
        check(text, expected, |tx, _| tx.insert_text(at, typed));
    }
    // It would join the paragraph after it, or the one before.
    refused("One\n\n\nTwo\n", |tx, _| tx.insert_text(5, "b"));
    refused("One\n\n\n\nTwo\n", |tx, _| tx.insert_text(4, "b"));
}
