//! Structural editing of formulas (`folio_edit::math`): slots and caret
//! stops, the operations, and the acceptance exam's formulas rebuilt by
//! scripted structural operations into the same native math.

use folio_edit::math::{Formula, MathCaret, Script, SlotKind, Structure};
use folio_edit::{Buffer, EditError, Transaction};
use folio_syntax::{LinkedNode, SyntaxKind};

use crate::{open, schemas};

/// The formula of a buffer around byte `at`.
fn formula(buffer: &Buffer, at: usize) -> Formula {
    Formula::find(buffer.source().root(), at).expect("a formula")
}

/// Runs one transaction, answering what it answers, and checks that undo
/// gives back the text.
fn edit<T>(buffer: &mut Buffer, f: impl FnOnce(&mut Transaction<'_>) -> Result<T, EditError>) -> T {
    let before = buffer.text().to_owned();
    let mut out = None;
    buffer
        .transact(&with_qty(), "math", |tx| {
            out = Some(f(tx)?);
            Ok(())
        })
        .unwrap();
    let after = buffer.text().to_owned();
    if before != after {
        buffer.undo().unwrap();
        assert_eq!(buffer.text(), before);
        buffer.redo().unwrap();
        assert_eq!(buffer.text(), after);
    }
    out.unwrap()
}

#[test]
fn slots_and_stops() {
    let buffer = open("$1/2 + x^(a b)$");
    let f = formula(&buffer, 1);
    let kinds: Vec<_> = f
        .slots
        .iter()
        .map(|s| (s.kind, s.range.clone(), s.parenthesised))
        .collect();
    assert_eq!(
        kinds,
        [
            (SlotKind::Formula, 1..14, false),
            (SlotKind::Numerator, 1..2, false),
            (SlotKind::Denominator, 3..4, false),
            (SlotKind::Superscript, 10..13, true),
        ]
    );
    let stops: Vec<_> = f.stops.iter().map(|s| (s.at, s.slot.start)).collect();
    assert_eq!(
        stops,
        [
            // Before the fraction, then into its numerator.
            (1, 1),
            (1, 1),
            (2, 1),
            (3, 3),
            // Out of the denominator, then after the fraction.
            (4, 3),
            (4, 1),
            (5, 1),
            (6, 1),
            (7, 1),
            (10, 10),
            (11, 10),
            (12, 10),
            (13, 10),
            (14, 1),
        ]
    );
    // The two stops at 1 are told apart by their slot.
    assert_eq!(f.stops[0].slot, 1..14);
    assert_eq!(f.stops[1].slot, 1..2);
    // Up and down between numerator and denominator.
    let num = MathCaret::new(1..2, 2);
    assert_eq!(f.down(&num), Some(MathCaret::new(3..4, 3)));
    assert_eq!(
        f.up(&MathCaret::new(3..4, 3)),
        Some(MathCaret::new(1..2, 2))
    );
    // Tab goes from the numerator to the denominator, then the script.
    assert_eq!(f.next_slot(&num), Some(MathCaret::new(3..4, 3)));
    assert_eq!(
        f.next_slot(&MathCaret::new(3..4, 4)),
        Some(MathCaret::new(10..13, 10))
    );
    assert_eq!(f.exit(&num), Some(MathCaret::new(1..14, 4)));
}

#[test]
fn calls_matrices_and_quantities() {
    let buffer = open("$mat(1, ; , 4) = qty(9.81, \"m s^-2\") + sqrt()$");
    let f = formula(&buffer, 1);
    let kinds: Vec<_> = f.slots.iter().map(|s| s.kind).collect();
    assert_eq!(
        kinds,
        [
            SlotKind::Formula,
            SlotKind::Argument {
                index: 0,
                row: 0,
                column: 0
            },
            SlotKind::Argument {
                index: 1,
                row: 0,
                column: 1
            },
            SlotKind::Argument {
                index: 2,
                row: 1,
                column: 0
            },
            SlotKind::Argument {
                index: 3,
                row: 1,
                column: 1
            },
            SlotKind::Argument {
                index: 0,
                row: 0,
                column: 0
            },
            SlotKind::Text { index: 1 },
            SlotKind::Argument {
                index: 0,
                row: 0,
                column: 0
            },
        ]
    );
    // Empty cells are filled where the delimiter after them stands.
    assert_eq!(f.slots[2].range, 8..8);
    assert_eq!(f.slots[3].range, 10..10);
    assert_eq!(&buffer.text()[f.slots[6].range.clone()], "m s^-2");
    // Down from the first cell to the one below it.
    let first = MathCaret::new(f.slots[1].range.clone(), 6);
    assert_eq!(f.down(&first), Some(MathCaret::new(10..10, 10)));
}

#[test]
fn a_fraction_typed_and_tidied() {
    let mut buffer = open("");
    let caret = edit(&mut buffer, |tx| tx.math_insert_formula(0, false));
    assert_eq!(buffer.text(), "$$");
    let caret = edit(&mut buffer, |tx| {
        tx.math_insert(&caret, &Structure::Fraction)
    });
    assert_eq!(buffer.text(), "$()/()$");
    assert_eq!(caret, MathCaret::new(2..2, 2));
    let caret = edit(&mut buffer, |tx| tx.math_insert_text(&caret, "1"));
    let caret = edit(&mut buffer, |tx| tx.math_tidy(&caret));
    assert_eq!(buffer.text(), "$1/()$");
    let caret = formula(&buffer, 1).next_slot(&caret).unwrap();
    let caret = edit(&mut buffer, |tx| tx.math_insert_text(&caret, "2"));
    let caret = edit(&mut buffer, |tx| tx.math_tidy(&caret));
    assert_eq!(buffer.text(), "$1/2$");
    // Text after the fraction stays out of it.
    let caret = formula(&buffer, 1).exit(&caret).unwrap();
    edit(&mut buffer, |tx| tx.math_insert_text(&caret, "a"));
    assert_eq!(buffer.text(), "$1/2 a$");
}

#[test]
fn text_stays_in_its_slot() {
    // Before the `1` of `1/2`, in the numerator: it gets parentheses.
    let mut buffer = open("$1/2$");
    edit(&mut buffer, |tx| {
        tx.math_insert_text(&MathCaret::new(1..2, 1), "x")
    });
    assert_eq!(buffer.text(), "$(x 1)/2$");
    // Before the fraction: a space keeps it out.
    let mut buffer = open("$1/2$");
    edit(&mut buffer, |tx| {
        tx.math_insert_text(&MathCaret::new(1..4, 1), "x")
    });
    assert_eq!(buffer.text(), "$x 1/2$");
    // After a script, in the script.
    let mut buffer = open("$x^2$");
    edit(&mut buffer, |tx| {
        tx.math_insert_text(&MathCaret::new(3..4, 4), "n")
    });
    assert_eq!(buffer.text(), "$x^(2 n)$");
}

#[test]
fn letters_stay_apart_and_digits_join() {
    let mut buffer = open("$t$");
    edit(&mut buffer, |tx| {
        tx.math_insert_text(&MathCaret::new(1..2, 2), "2")
    });
    assert_eq!(buffer.text(), "$t 2$");
    let mut buffer = open("$1$");
    edit(&mut buffer, |tx| {
        tx.math_insert_text(&MathCaret::new(1..2, 2), "0")
    });
    assert_eq!(buffer.text(), "$10$");
    edit(&mut buffer, |tx| {
        tx.math_insert_text(&MathCaret::new(1..3, 3), ".")
    });
    edit(&mut buffer, |tx| {
        tx.math_insert_text(&MathCaret::new(1..4, 4), "5")
    });
    assert_eq!(buffer.text(), "$10.5$");
    let mut buffer = open("$rho$");
    edit(&mut buffer, |tx| {
        tx.math_insert_text(&MathCaret::new(1..4, 4), "L")
    });
    assert_eq!(buffer.text(), "$rho L$");
}

#[test]
fn text_that_makes_structure_is_refused() {
    let mut buffer = open("$a$");
    for text in ["/", "^", "(", "$", "a/b", "<x>"] {
        let err = buffer
            .transact(&schemas(), "math", |tx| {
                tx.math_insert_text(&MathCaret::new(1..2, 2), text)
                    .map(|_| ())
            })
            .unwrap_err();
        assert_eq!(err, EditError::Unbalanced, "{text}");
        assert_eq!(buffer.text(), "$a$");
    }
    let err = buffer
        .transact(&schemas(), "math", |tx| {
            tx.math_insert_text(&MathCaret::new(0..3, 0), "b")
                .map(|_| ())
        })
        .unwrap_err();
    assert_eq!(err, EditError::NotInMath(0));
}

#[test]
fn scripts() {
    let mut buffer = open("$x$");
    let caret = edit(&mut buffer, |tx| {
        tx.math_attach(&MathCaret::new(1..2, 2), Script::Superscript)
    });
    assert_eq!(buffer.text(), "$x^()$");
    let caret = edit(&mut buffer, |tx| tx.math_insert_text(&caret, "-"));
    let caret = edit(&mut buffer, |tx| tx.math_insert_text(&caret, "7"));
    assert_eq!(buffer.text(), "$x^(-7)$");
    let caret = edit(&mut buffer, |tx| tx.math_tidy(&caret));
    assert_eq!(buffer.text(), "$x^-7$");
    // A subscript joins the same attachment.
    let after = formula(&buffer, 1).exit(&caret).unwrap();
    let caret = edit(&mut buffer, |tx| tx.math_attach(&after, Script::Subscript));
    assert_eq!(buffer.text(), "$x^-7_()$");
    // Its superscript is there already: the caret goes to it.
    let after = formula(&buffer, 1).exit(&caret).unwrap();
    let sup = edit(&mut buffer, |tx| {
        tx.math_attach(&after, Script::Superscript)
    });
    assert_eq!(&buffer.text()[sup.slot.clone()], "-7");
    // Nothing to attach to at the start.
    let mut buffer = open("$x$");
    let err = buffer
        .transact(&schemas(), "math", |tx| {
            tx.math_attach(&MathCaret::new(1..2, 1), Script::Subscript)
                .map(|_| ())
        })
        .unwrap_err();
    assert_eq!(err, EditError::NoBase(1));
}

#[test]
fn tidying_keeps_what_the_formula_needs() {
    for (text, at, slot, after) in [
        ("$v/(2 L)$", 4, 4..7, "$v/(2 L)$"),
        ("$(2)/4$", 2, 2..3, "$2/4$"),
        ("$x^()$", 4, 4..4, "$x^()$"),
        ("$(a)/(b)$", 6, 6..7, "$(a)/b$"),
    ] {
        let mut buffer = open(text);
        edit(&mut buffer, |tx| tx.math_tidy(&MathCaret::new(slot, at)));
        assert_eq!(buffer.text(), after, "{text}");
    }
}

#[test]
fn wrap_and_unwrap() {
    let mut buffer = open("$a b + c$");
    let caret = edit(&mut buffer, |tx| {
        tx.math_wrap(&MathCaret::new(1..8, 1), 1..4, &Structure::Fraction)
    });
    assert_eq!(buffer.text(), "$(a b)/() + c$");
    assert_eq!(caret, MathCaret::new(8..8, 8));
    let mut buffer = open("$a + c$");
    edit(&mut buffer, |tx| {
        tx.math_wrap(&MathCaret::new(1..6, 5), 5..6, &Structure::Root)
    });
    assert_eq!(buffer.text(), "$a + sqrt(c)$");
    let caret = edit(&mut buffer, |tx| {
        tx.math_wrap(&MathCaret::new(1..12, 1), 1..2, &Structure::Quantity)
    });
    assert_eq!(buffer.text(), "$qty(a, \"\") + sqrt(c)$");
    edit(&mut buffer, |tx| tx.math_insert_text(&caret, "m \"s\""));
    assert_eq!(buffer.text(), "$qty(a, \"m \\\"s\\\"\") + sqrt(c)$");
    // A selection that cuts an item is refused.
    let mut buffer = open("$a/b + c$");
    let err = buffer
        .transact(&schemas(), "math", |tx| {
            tx.math_wrap(&MathCaret::new(1..8, 1), 1..2, &Structure::Group)
                .map(|_| ())
        })
        .unwrap_err();
    assert_eq!(err, EditError::Unbalanced);
    // Unwrapping keeps what the slots hold.
    let mut buffer = open("$y = 1/2 x$");
    let caret = edit(&mut buffer, |tx| tx.math_unwrap(&MathCaret::new(5..6, 5)));
    assert_eq!(buffer.text(), "$y = 1 2 x$");
    assert_eq!(caret, MathCaret::new(1..10, 5));
    let mut buffer = open("$a/x^2$");
    edit(&mut buffer, |tx| tx.math_unwrap(&MathCaret::new(5..6, 5)));
    assert_eq!(buffer.text(), "$a/(x 2)$");
    let mut buffer = open("$a + sqrt()$");
    edit(&mut buffer, |tx| {
        tx.math_unwrap(&MathCaret::new(10..10, 10))
    });
    assert_eq!(buffer.text(), "$a + $");
}

#[test]
fn deleting() {
    let mut buffer = open("$a b c$");
    edit(&mut buffer, |tx| {
        tx.math_delete(&MathCaret::new(1..6, 3), 3..4)
    });
    assert_eq!(buffer.text(), "$a  c$");
    let mut buffer = open("$a b$");
    // Without the space, `a` and `b` would be the name `ab`.
    edit(&mut buffer, |tx| {
        tx.math_delete(&MathCaret::new(1..4, 2), 2..3)
    });
    assert_eq!(buffer.text(), "$a b$");
    let mut buffer = open("$102 + 1/2$");
    edit(&mut buffer, |tx| {
        tx.math_delete(&MathCaret::new(1..10, 2), 2..3)
    });
    assert_eq!(buffer.text(), "$12 + 1/2$");
    edit(&mut buffer, |tx| {
        tx.math_delete(&MathCaret::new(1..9, 6), 6..9)
    });
    assert_eq!(buffer.text(), "$12 + $");
    let mut buffer = open("$a + 1/2$");
    let err = buffer
        .transact(&schemas(), "math", |tx| {
            tx.math_delete(&MathCaret::new(1..8, 5), 5..7).map(|_| ())
        })
        .unwrap_err();
    assert_eq!(err, EditError::Unbalanced);
}

#[test]
fn lines_and_labels() {
    let mut buffer = open("$ v = u $");
    let end = formula(&buffer, 1).end().unwrap();
    let caret = edit(&mut buffer, |tx| tx.math_line_break(&end));
    assert_eq!(buffer.text(), "$ v = u \\\n   $");
    edit(&mut buffer, |tx| tx.math_insert_text(&caret, "s"));
    assert_eq!(buffer.text(), "$ v = u \\\n  s $");
    edit(&mut buffer, |tx| {
        tx.math_align_point(&MathCaret::new(2..13, 3))
    });
    assert_eq!(buffer.text(), "$ v & = u \\\n  s $");
    edit(&mut buffer, |tx| tx.math_set_label(2, 0, Some("eq:v")));
    assert_eq!(buffer.text(), "$ v & = u <eq:v> \\\n  s $");
    edit(&mut buffer, |tx| tx.math_set_label(2, 1, Some("eq:s")));
    assert_eq!(buffer.text(), "$ v & = u <eq:v> \\\n  s <eq:s> $");
    edit(&mut buffer, |tx| tx.math_set_label(2, 0, Some("eq:w")));
    edit(&mut buffer, |tx| tx.math_set_label(2, 1, None));
    assert_eq!(buffer.text(), "$ v & = u <eq:w> \\\n  s $");
    let err = buffer
        .transact(&schemas(), "math", |tx| {
            tx.math_set_label(2, 0, Some("not a label"))
        })
        .unwrap_err();
    assert!(matches!(err, EditError::InvalidValue { .. }));
    // A display formula starts between its spaces.
    let mut buffer = open("");
    let caret = edit(&mut buffer, |tx| tx.math_insert_formula(0, true));
    edit(&mut buffer, |tx| tx.math_insert_text(&caret, "x"));
    assert_eq!(buffer.text(), "$ x $");
    assert!(formula(&buffer, 1).display);
}

#[test]
fn review_regressions() {
    // A space on one side of an inline formula does not make it a display.
    let buffer = open("$ x$ and $x $ and $ x $");
    assert!(!formula(&buffer, 2).display);
    assert!(!formula(&buffer, 11).display);
    assert!(formula(&buffer, 20).display);
    // A named argument takes no column: `1` is above `3`.
    let buffer = open("$mat(delim: \"[\", 1, 2; 3, 4)$");
    let f = formula(&buffer, 1);
    let one = f
        .slots
        .iter()
        .find(|s| buffer.text()[s.range.clone()] == *"1")
        .unwrap();
    let down = f
        .down(&MathCaret::new(one.range.clone(), one.range.start))
        .unwrap();
    assert_eq!(&buffer.text()[down.slot.clone()], "3");
    // Wrapping an item with an empty slot puts the caret in the new one.
    let mut buffer = open("$x^()$");
    let caret = edit(&mut buffer, |tx| {
        tx.math_wrap(&MathCaret::new(1..5, 5), 1..5, &Structure::Fraction)
    });
    assert_eq!(buffer.text(), "$x^()/()$");
    assert_eq!(caret, MathCaret::new(7..7, 7));
    // Structures too large to hold are refused.
    let mut buffer = open("$$");
    let err = buffer
        .transact(&schemas(), "math", |tx| {
            tx.math_insert(
                &MathCaret::new(1..1, 1),
                &Structure::Matrix {
                    rows: 100_000,
                    columns: 100_000,
                },
            )
            .map(|_| ())
        })
        .unwrap_err();
    assert!(matches!(err, EditError::InvalidValue { .. }));
}

#[test]
fn latex_has_no_slots() {
    let buffer = open("$:tex \\frac{1}{2}$");
    let f = formula(&buffer, 3);
    assert!(f.tex);
    assert!(f.slots.is_empty());
}

/// The structure of a formula's source, its spaces left out.
fn skeleton(text: &str) -> Vec<(SyntaxKind, String)> {
    fn go(node: &LinkedNode<'_>, out: &mut Vec<(SyntaxKind, String)>) {
        if node.kind() == SyntaxKind::Space {
            return;
        }
        let leaf = node.get().children().len() == 0;
        out.push((
            node.kind(),
            if leaf {
                node.get().leaf_text().to_string()
            } else {
                String::new()
            },
        ));
        for child in node.children() {
            go(&child, out);
        }
    }
    let root = folio_syntax::parse(text);
    let mut out = Vec::new();
    go(&LinkedNode::new(&root), &mut out);
    out
}

/// Writes the items of a target row at a caret, as an editor's user would
/// type them: text, structures from the toolbar, Tab between slots.
struct Builder<'t> {
    target: &'t str,
    line: usize,
}

impl Builder<'_> {
    fn row(
        &mut self,
        tx: &mut Transaction<'_>,
        mut caret: MathCaret,
        nodes: Vec<LinkedNode<'_>>,
    ) -> MathCaret {
        for node in nodes {
            caret = self.item(tx, caret, &node);
        }
        caret
    }

    fn item(
        &mut self,
        tx: &mut Transaction<'_>,
        caret: MathCaret,
        node: &LinkedNode<'_>,
    ) -> MathCaret {
        use SyntaxKind as K;
        let leaf = || node.get().leaf_text().to_string();
        match node.kind() {
            K::Space => caret,
            K::MathText | K::MathIdent | K::MathShorthand | K::Escape => {
                tx.math_insert_text(&caret, &leaf()).unwrap()
            }
            K::Linebreak => {
                self.line += 1;
                tx.math_line_break(&caret).unwrap()
            }
            K::MathAlignPoint => tx.math_align_point(&caret).unwrap(),
            K::Label => {
                let name = leaf();
                tx.math_set_label(caret.at, self.line, Some(&name[1..name.len() - 1]))
                    .unwrap();
                // The caret goes on after the label.
                let f = Formula::find(tx.source().root(), caret.at).unwrap();
                let label = f.lines[self.line].label.clone().unwrap();
                MathCaret::new(f.slots[0].range.clone(), label.end)
            }
            K::Math => self.row(tx, caret, node.children().collect()),
            K::MathFrac => {
                let parts: Vec<_> = node.children().filter(|c| !c.kind().is_trivia()).collect();
                let caret = tx.math_insert(&caret, &Structure::Fraction).unwrap();
                let caret = self.operand(tx, caret, &parts[0]);
                let next = Formula::find(tx.source().root(), caret.at)
                    .unwrap()
                    .next_slot(&caret)
                    .unwrap();
                let caret = self.operand(tx, next, &parts[parts.len() - 1]);
                Formula::find(tx.source().root(), caret.at)
                    .unwrap()
                    .exit(&caret)
                    .unwrap()
            }
            K::MathAttach => {
                let parts: Vec<_> = node.children().filter(|c| !c.kind().is_trivia()).collect();
                let mut caret = self.item(tx, caret, &parts[0]);
                let mut rest = parts[1..].iter();
                while let Some(op) = rest.next() {
                    let script = match op.kind() {
                        K::Hat => Script::Superscript,
                        K::Underscore => Script::Subscript,
                        kind => panic!("unexpected {kind:?} in an attachment"),
                    };
                    let inside = tx.math_attach(&caret, script).unwrap();
                    let inside = self.operand(tx, inside, rest.next().unwrap());
                    caret = Formula::find(tx.source().root(), inside.at)
                        .unwrap()
                        .exit(&inside)
                        .unwrap();
                }
                caret
            }
            K::MathDelimited => {
                let parts: Vec<_> = node.children().collect();
                assert_eq!(parts[0].get().leaf_text(), "(");
                let inside = tx.math_insert(&caret, &Structure::Group).unwrap();
                let body = parts.iter().find(|p| p.kind() == K::Math).unwrap();
                let inside = self.row(tx, inside, body.children().collect());
                Formula::find(tx.source().root(), inside.at)
                    .unwrap()
                    .exit(&inside)
                    .unwrap()
            }
            K::MathCall => self.call(tx, caret, node),
            kind => panic!("the builder does not write {kind:?} in {}", self.target),
        }
    }

    /// Fills an operand's slot, then tidies it unless the target keeps
    /// its parentheses.
    fn operand(
        &mut self,
        tx: &mut Transaction<'_>,
        caret: MathCaret,
        node: &LinkedNode<'_>,
    ) -> MathCaret {
        let children: Vec<_> = node.children().collect();
        let parenthesised = node.kind() == SyntaxKind::Math
            && children
                .first()
                .is_some_and(|c| c.kind() == SyntaxKind::LeftParen)
            && children
                .last()
                .is_some_and(|c| c.kind() == SyntaxKind::RightParen);
        if parenthesised {
            self.row(tx, caret, children[1..children.len() - 1].to_vec())
        } else {
            let caret = self.item(tx, caret, node);
            tx.math_tidy(&caret).unwrap()
        }
    }

    fn call(
        &mut self,
        tx: &mut Transaction<'_>,
        caret: MathCaret,
        node: &LinkedNode<'_>,
    ) -> MathCaret {
        let name = node
            .children()
            .next()
            .unwrap()
            .get()
            .full_text()
            .to_string();
        let args = node
            .children()
            .find(|c| c.kind() == SyntaxKind::MathArgs)
            .unwrap();
        // The arguments, row by row.
        let mut rows = vec![vec![Vec::new()]];
        for child in args.children() {
            match child.kind() {
                SyntaxKind::LeftParen | SyntaxKind::RightParen => {}
                SyntaxKind::Comma => rows.last_mut().unwrap().push(Vec::new()),
                SyntaxKind::Semicolon => rows.push(vec![Vec::new()]),
                kind if kind.is_trivia() => {}
                _ => rows.last_mut().unwrap().last_mut().unwrap().push(child),
            }
        }
        let cells: Vec<_> = rows.iter().flatten().collect();
        let structure = match name.as_str() {
            "sqrt" if cells.len() == 1 => Structure::Root,
            "qty" if cells.len() == 2 => Structure::Quantity,
            "mat" => Structure::Matrix {
                rows: rows.len(),
                columns: rows[0].len(),
            },
            _ => Structure::Call {
                name: name.as_str().into(),
                args: cells.len(),
            },
        };
        let mut caret = tx.math_insert(&caret, &structure).unwrap();
        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                caret = Formula::find(tx.source().root(), caret.at)
                    .unwrap()
                    .next_slot(&caret)
                    .unwrap();
            }
            for part in cell.iter() {
                caret = if part.kind() == SyntaxKind::Str {
                    let text = part.get().leaf_text();
                    tx.math_insert_text(&caret, &text[1..text.len() - 1])
                        .unwrap()
                } else {
                    self.item(tx, caret, part)
                };
            }
        }
        Formula::find(tx.source().root(), caret.at)
            .unwrap()
            .exit(&caret)
            .unwrap()
    }
}

/// Rebuilds a formula from nothing by structural operations.
fn rebuild(target: &str) -> String {
    let root = folio_syntax::parse(target);
    let linked = LinkedNode::new(&root);
    let equation = linked
        .children()
        .find(|c| c.kind() == SyntaxKind::Equation)
        .unwrap();
    let display = Formula::find(&root, 1).unwrap().display;
    let body = equation
        .children()
        .find(|c| c.kind() == SyntaxKind::Math)
        .unwrap();
    let mut buffer = open("");
    buffer
        .transact(&with_qty(), "rebuild", |tx| {
            let caret = tx.math_insert_formula(0, display)?;
            let mut builder = Builder { target, line: 0 };
            builder.row(tx, caret, body.children().collect());
            Ok(())
        })
        .unwrap();
    buffer.text().to_owned()
}

#[test]
fn the_acceptance_exams_formulas_rebuilt() {
    let exam = include_str!("../../../../tests/corpus/acceptance/main.fol");
    let root = folio_syntax::parse(exam);
    let mut formulas = Vec::new();
    fn collect(node: &LinkedNode<'_>, text: &str, out: &mut Vec<String>) {
        if node.kind() == SyntaxKind::Equation {
            out.push(text[node.range()].to_owned());
            return;
        }
        for child in node.children() {
            collect(&child, text, out);
        }
    }
    collect(&LinkedNode::new(&root), exam, &mut formulas);
    assert!(formulas.len() > 60, "{} formulas", formulas.len());
    let mut exact = 0;
    for target in &formulas {
        let rebuilt = rebuild(target);
        assert_eq!(
            skeleton(&rebuilt),
            skeleton(target),
            "{target}\nrebuilt as\n{rebuilt}"
        );
        // The source is the same but for the spaces around a fraction's
        // slash, which a fraction from the toolbar is written without.
        let plain = target.replace(" / ", "/");
        assert_eq!(rebuilt, plain, "{target}");
        exact += usize::from(rebuilt == *target);
    }
    // Most are written byte for byte as the exam writes them.
    assert!(
        exact * 5 > formulas.len() * 4,
        "{exact} of {}",
        formulas.len()
    );
}

/// Schemas with one component's maths function, `qty(value, unit)` (also
/// as `sci.qty`), whose value is a number, as the units component
/// declares it.
struct WithQty(Vec<folio_component::ElementSchema>);

/// The test schemas with `qty`.
fn with_qty() -> WithQty {
    WithQty(schemas())
}

impl folio_edit::Schemas for WithQty {
    fn element(&self, callee: &str) -> Option<&folio_component::ElementSchema> {
        self.0.element(callee)
    }

    fn math_function(&self, callee: &str) -> Option<folio_component::MathFunctionDecl> {
        use folio_component::{MathFunctionDecl, MathParamDecl, MathParamKind, Name};
        let name = |n: &str| Name::new(n).unwrap();
        matches!(callee, "qty" | "sci.qty").then(|| {
            MathFunctionDecl::new(name("qty"))
                .with_param(MathParamDecl::positional(
                    name("value"),
                    MathParamKind::Number,
                ))
                .with_param(MathParamDecl::positional(name("unit"), MathParamKind::Text))
        })
    }
}

#[test]
fn a_number_parameter_of_a_maths_function_is_typed_as_one_word() {
    let schemas = WithQty(Vec::new());
    for (text, typed) in [
        ("$sci.qty(2, \"m\")$", "$sci.qty(2e3, \"m\")$"),
        // A function the schemas do not know takes math, where `e` is a
        // name of its own.
        ("$sci.other(2, \"m\")$", "$sci.other(2 e3, \"m\")$"),
    ] {
        let mut buffer = open(text);
        let at = text.find('2').unwrap();
        let f = formula(&buffer, at);
        let slot = f
            .slots
            .iter()
            .find(|s| matches!(s.kind, SlotKind::Argument { index: 0, .. }))
            .unwrap()
            .range
            .clone();
        buffer
            .transact(&schemas, "math", |tx| {
                tx.math_insert_text(&MathCaret::new(slot, at + 1), "e3")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(buffer.text(), typed, "{text}");
    }
}

#[test]
fn a_quantity_is_written_from_the_declaration_of_qty() {
    // Its value is a number, typed as one word.
    let mut buffer = open("$x$");
    let caret = edit(&mut buffer, |tx| {
        tx.math_insert(&MathCaret::new(1..2, 2), &Structure::Quantity)
    });
    assert_eq!(buffer.text(), "$x qty(, \"\")$");
    edit(&mut buffer, |tx| tx.math_insert_text(&caret, "2.5e3"));
    assert_eq!(buffer.text(), "$x qty(2.5e3, \"\")$");
    // Where no component in use declares `qty`, the editor has no
    // quantity to write, and refuses it.
    let mut buffer = open("$x$");
    let err = buffer
        .transact(&schemas(), "math", |tx| {
            tx.math_insert(&MathCaret::new(1..2, 2), &Structure::Quantity)?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err, EditError::UnknownElement("qty".into()));
    assert_eq!(buffer.text(), "$x$");
    // Nor is a number in its first argument typed as one word.
    let text = "$qty(2, \"m\")$";
    let mut buffer = open(text);
    buffer
        .transact(&schemas(), "math", |tx| {
            tx.math_insert_text(&MathCaret::new(5..6, 6), "e3")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(buffer.text(), "$qty(2 e3, \"m\")$");
}
