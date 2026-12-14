//! Each operation: the text it makes, and undo back to the bytes before.

use folio_edit::{Buffer, EditError, Transaction};

use crate::{call, open, schemas};

/// Runs one transaction on a text, checks the text it makes, then that
/// undo restores the text byte for byte and redo makes it again.
fn check(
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
fn refused(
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
fn insert_text_does_not_join_an_emphasis() {
    // `z` before `_b_` would put the underscore inside a word and undo the
    // emphasis; the underscore after the insertion is not escaped, so the
    // inserted text's own characters cannot help, and it is refused.
    let error = refused("a _b_ c", |tx, _| tx.insert_text(2, "z"));
    assert_eq!(error, EditError::NotInMarkup(2));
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
