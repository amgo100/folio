//! Graphic editing (`folio_edit::graphic`): the points a primitive's call
//! writes, and dragging them, on the free-body diagram of SPEC §9.1.

use folio_edit::graphic::{coordinate, primitive};
use folio_edit::{Buffer, EditError};

use crate::{open, schemas};

const FBD: &str = r#"#draw(unit: 1cm)[
  #shape(rect((0, 0), (3, 1.5)), class: "block")
  #arrow((1.5, 1.5), (1.5, 3), class: "force", label: $R$)
  #arrow((1.5, 0), (1.5, -1.5), class: "force weight", label: $W$)
] <fig:fbd>
"#;

fn at(text: &str, needle: &str) -> usize {
    text.find(needle).expect(needle)
}

fn drag(
    buffer: &mut Buffer,
    f: impl FnOnce(&mut folio_edit::Transaction<'_>) -> Result<(), EditError>,
) {
    let before = buffer.text().to_owned();
    buffer.transact(&schemas(), "drag", f).unwrap();
    let after = buffer.text().to_owned();
    buffer.undo().unwrap();
    assert_eq!(buffer.text(), before);
    buffer.redo().unwrap();
    assert_eq!(buffer.text(), after);
}

#[test]
fn points_of_the_free_body_diagram() {
    let buffer = open(FBD);
    let root = buffer.source().root();
    let block = primitive(root, at(FBD, "#shape")..at(FBD, "#shape") + 1).unwrap();
    assert_eq!(block.element, "shape");
    assert_eq!(block.geometry.as_deref(), Some("rect"));
    let values: Vec<_> = block.points.iter().map(|p| p.value.unwrap()).collect();
    assert_eq!(values, [[0.0, 0.0], [3.0, 1.5]]);
    assert_eq!(&FBD[block.points[1].range.clone()], "(3, 1.5)");
    let weight = primitive(root, at(FBD, "(1.5, -1.5)")..at(FBD, "(1.5, -1.5)")).unwrap();
    assert_eq!(weight.element, "arrow");
    assert_eq!(weight.points[1].value, Some([1.5, -1.5]));
    assert!(weight.movable());
    // A point inside a label's maths is no primitive's.
    assert!(primitive(root, at(FBD, "<fig")..at(FBD, "<fig")).is_none());
}

#[test]
fn other_ways_of_writing_points() {
    let text = "#let p = (1, 2)\n#draw[\n  #shape(circle((1, 1), 0.5))\n  #shape(geometry: \"polygon\", points: ((0, 0), (1, 0), (0.5, 1)))\n  #path(p, (2, 2), closed: true)\n  #label((0, -1))[Hi]\n  #axis((0, 0), (4, 0), step: 1)\n]\n";
    let buffer = open(text);
    let root = buffer.source().root();
    let read = |needle: &str| primitive(root, at(text, needle)..at(text, needle) + 1).unwrap();
    let circle = read("#shape(circle");
    assert_eq!(circle.points.len(), 1, "a circle's centre, not its radius");
    assert_eq!(circle.points[0].value, Some([1.0, 1.0]));
    let polygon = read("#shape(geometry");
    assert_eq!(polygon.geometry.as_deref(), Some("polygon"));
    assert_eq!(polygon.points.len(), 3);
    let path = read("#path");
    assert_eq!(path.points[0].value, None, "a variable is not dragged");
    assert!(!path.movable());
    assert_eq!(read("#label").points[0].value, Some([0.0, -1.0]));
    assert_eq!(read("#axis").points.len(), 2);
}

#[test]
fn dragging_writes_clean_coordinates() {
    let mut buffer = open(FBD);
    let point = at(FBD, "(1.5, 3)")..at(FBD, "(1.5, 3)") + "(1.5, 3)".len();
    drag(&mut buffer, |tx| {
        tx.graphic_set_point(point.clone(), 1.5, 3.4999999999)
    });
    assert!(
        buffer
            .text()
            .contains("#arrow((1.5, 1.5), (1.5, 3.5), class: \"force\"")
    );
    // The whole block moved by half a unit to the right.
    let call = at(buffer.text(), "#shape");
    drag(&mut buffer, |tx| tx.graphic_move(call..call + 1, 0.5, 0.0));
    assert!(
        buffer
            .text()
            .contains("#shape(rect((0.5, 0), (3.5, 1.5)), class: \"block\")")
    );
    // A point that is not a literal, and coordinates out of range.
    let text = "#let p = (1, 2)\n#draw[#path(p, (2, 2))]\n";
    let mut buffer = open(text);
    let p = at(text, "(p,") + 1;
    let err = buffer
        .transact(&schemas(), "drag", |tx| {
            tx.graphic_set_point(p..p + 1, 0.0, 0.0)
        })
        .unwrap_err();
    assert_eq!(err, EditError::NotAPoint(p));
    let err = buffer
        .transact(&schemas(), "drag", |tx| tx.graphic_move(p..p, 1.0, 0.0))
        .unwrap_err();
    assert_eq!(err, EditError::NotAPoint(p));
    let q = at(text, "(2, 2)")..at(text, "(2, 2)") + 6;
    let err = buffer
        .transact(&schemas(), "drag", |tx| {
            tx.graphic_set_point(q.clone(), f64::NAN, 0.0)
        })
        .unwrap_err();
    assert!(matches!(err, EditError::InvalidValue { .. }));
    let err = buffer
        .transact(&schemas(), "drag", |tx| {
            tx.graphic_set_point(0..3, 0.0, 0.0)
        })
        .unwrap_err();
    assert_eq!(err, EditError::NotAPrimitive(0));
}

#[test]
fn coordinates() {
    assert_eq!(coordinate(3.0), "3");
    assert_eq!(coordinate(-0.00001), "0");
    assert_eq!(coordinate(1.23456), "1.2346");
    assert_eq!(coordinate(-2.5), "-2.5");
}

#[test]
fn spread_points_are_not_written() {
    // Points a spread gives are not in the call, so the primitive cannot
    // move whole; its written points still drag.
    for text in [
        "#let more = ((1, 0), (1, 1))\n#draw[#path((0, 0), ..more, closed: true)]\n",
        "#let more = ((1, 0), (1, 1))\n#draw[#shape(polygon((0, 0), ..more))]\n",
    ] {
        let buffer = open(text);
        let root = buffer.source().root();
        let start = text
            .rfind("#path")
            .or_else(|| text.rfind("#shape"))
            .unwrap();
        let found = primitive(root, start..start + 1).unwrap();
        assert!(!found.movable(), "{text}");
        assert_eq!(found.points[0].value, Some([0.0, 0.0]), "{text}");
    }
}

mod new_primitives {
    use folio_edit::graphic::NewPrimitive;
    use folio_edit::{EditError, Transaction};

    use crate::{open, schemas};

    /// Adds `primitive` to the drawing at `needle`, checks the text and the
    /// call's range, then undo.
    fn add(text: &str, needle: &str, primitive: NewPrimitive, expected: &str) {
        let mut buffer = open(text);
        let at = text.find(needle).unwrap();
        let mut call = 0..0;
        buffer
            .transact(&schemas(), "add", |tx: &mut Transaction<'_>| {
                call = tx.graphic_add(at..at, &primitive)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(buffer.text(), expected);
        assert!(buffer.text()[call.clone()].starts_with(&*primitive.call().unwrap()));
        assert_eq!(&buffer.text()[call.start - 1..call.start], "#");
        buffer.undo().unwrap();
        assert_eq!(buffer.text(), text);
    }

    #[test]
    fn each_primitive_goes_on_a_line_of_its_own() {
        let text = "#draw(unit: 1cm)[\n  #shape(rect((0, 0), (8, 5)))\n]\n";
        add(
            text,
            "#draw",
            NewPrimitive::Rect {
                from: [1.0, 1.0],
                to: [3.0, 2.5],
            },
            "#draw(unit: 1cm)[\n  #shape(rect((0, 0), (8, 5)))\n  #shape(rect((1, 1), (3, 2.5)))\n]\n",
        );
        add(
            text,
            "rect",
            NewPrimitive::Circle {
                centre: [4.0, 2.0],
                radius: 0.5,
            },
            "#draw(unit: 1cm)[\n  #shape(rect((0, 0), (8, 5)))\n  #shape(circle((4, 2), 0.5))\n]\n",
        );
        add(
            text,
            "draw",
            NewPrimitive::Path {
                points: vec![[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]],
            },
            "#draw(unit: 1cm)[\n  #shape(rect((0, 0), (8, 5)))\n  #path((0, 0), (1, 1), (2, 0))\n]\n",
        );
        add(
            text,
            "#draw",
            NewPrimitive::Arrow {
                from: [0.0, 0.0],
                to: [-1.25, 3.0],
            },
            "#draw(unit: 1cm)[\n  #shape(rect((0, 0), (8, 5)))\n  #arrow((0, 0), (-1.25, 3))\n]\n",
        );
        // A label's text as it reads: markup escaped.
        add(
            text,
            "#draw",
            NewPrimitive::Label {
                at: [1.0, 2.0],
                text: "F = m*a #1".into(),
            },
            "#draw(unit: 1cm)[\n  #shape(rect((0, 0), (8, 5)))\n  #label((1, 2))[F \\= m\\*a \\#1]\n]\n",
        );
    }

    #[test]
    fn a_number_at_the_start_of_a_label_is_no_list() {
        add(
            "#draw[]\n",
            "#draw",
            NewPrimitive::Label {
                at: [0.0, 0.0],
                text: "1. Force 2.5".into(),
            },
            "#draw[\n  #label((0, 0))[1\\. Force 2.5]\n]\n",
        );
    }

    #[test]
    fn empty_and_one_line_bodies() {
        add(
            "  #draw[]\n",
            "#draw",
            NewPrimitive::Arrow {
                from: [0.0, 0.0],
                to: [1.0, 0.0],
            },
            "  #draw[\n    #arrow((0, 0), (1, 0))\n  ]\n",
        );
        add(
            "#draw[#arrow((0, 0), (1, 0))]\n",
            "#draw",
            NewPrimitive::Label {
                at: [0.0, 0.0],
                text: String::new().into(),
            },
            "#draw[#arrow((0, 0), (1, 0))\n  #label((0, 0))[Label]\n]\n",
        );
    }

    #[test]
    fn refused_where_no_drawing_or_values_do_not_do() {
        let mut buffer = open("Text.\n#draw[]\n");
        let refused = |buffer: &mut folio_edit::Buffer, at: usize, p: NewPrimitive| {
            buffer
                .transact(&schemas(), "add", |tx| tx.graphic_add(at..at, &p).map(drop))
                .unwrap_err()
        };
        let arrow = NewPrimitive::Arrow {
            from: [0.0, 0.0],
            to: [1.0, 0.0],
        };
        assert!(matches!(
            refused(&mut buffer, 0, arrow.clone()),
            EditError::NotADrawing(0)
        ));
        assert!(matches!(
            refused(
                &mut buffer,
                6,
                NewPrimitive::Circle {
                    centre: [0.0, 0.0],
                    radius: 0.0
                }
            ),
            EditError::InvalidValue { .. }
        ));
        assert!(matches!(
            refused(
                &mut buffer,
                6,
                NewPrimitive::Path {
                    points: vec![[0.0, 0.0]]
                }
            ),
            EditError::InvalidValue { .. }
        ));
        assert!(matches!(
            refused(
                &mut buffer,
                6,
                NewPrimitive::Label {
                    at: [0.0, 0.0],
                    text: "a\nb".into()
                }
            ),
            EditError::LineBreakInText
        ));
        assert_eq!(buffer.text(), "Text.\n#draw[]\n");
    }

    fn delete(text: &str, needle: &str, expected: &str) {
        let mut buffer = open(text);
        let at = text.find(needle).unwrap();
        buffer
            .transact(&schemas(), "delete", |tx| tx.graphic_delete(at..at))
            .unwrap();
        assert_eq!(buffer.text(), expected);
        buffer.undo().unwrap();
        assert_eq!(buffer.text(), text);
    }

    #[test]
    fn delete_takes_a_label_and_keeps_the_last_part() {
        delete(
            "#draw[\n  #arrow((0, 0), (1, 0)) <arrow:1>\n  #label((0, 0))[a]\n]\n",
            "arrow(",
            "#draw[\n  #label((0, 0))[a]\n]\n",
        );
        let mut buffer = open("#draw[\n  #only(\"2\")[#arrow((0, 0), (1, 0))]\n]\n");
        let at = buffer.text().find("arrow").unwrap();
        let refused = buffer
            .transact(&schemas(), "delete", |tx| tx.graphic_delete(at..at))
            .unwrap_err();
        assert!(
            matches!(refused, EditError::InvalidValue { .. }),
            "{refused:?}"
        );
    }

    #[test]
    fn delete_takes_its_line_and_an_empty_call_around_it() {
        let text = "#draw[\n  #arrow((0, 0), (1, 0))\n  #only(\"2-\")[#arrow((0, 0), (0, 1))]\n  #label((0, 0))[a] #label((1, 1))[b]\n]\n";
        delete(
            text,
            "arrow((0, 0), (1",
            "#draw[\n  #only(\"2-\")[#arrow((0, 0), (0, 1))]\n  #label((0, 0))[a] #label((1, 1))[b]\n]\n",
        );
        delete(
            text,
            "arrow((0, 0), (0",
            "#draw[\n  #arrow((0, 0), (1, 0))\n  #label((0, 0))[a] #label((1, 1))[b]\n]\n",
        );
        delete(
            text,
            "label((1",
            "#draw[\n  #arrow((0, 0), (1, 0))\n  #only(\"2-\")[#arrow((0, 0), (0, 1))]\n  #label((0, 0))[a] \n]\n",
        );
    }

    #[test]
    fn parts_code_may_make_twice_are_neither_added_nor_deleted() {
        // A drawing a function, loop or `#let` makes, and a part a loop
        // makes in a drawing written once, would change in every copy.
        let arrow = NewPrimitive::Arrow {
            from: [0.0, 0.0],
            to: [1.0, 0.0],
        };
        for text in [
            "#let fbd() = draw[#arrow((0, 0), (1, 0)) #label((0, 0))[a]]\n#fbd()\n#fbd()\n",
            "#for i in range(2) [#draw[#arrow((0, 0), (1, 0)) #label((0, 0))[a]]]\n",
            "#let d = draw[#arrow((0, 0), (1, 0)) #label((0, 0))[a]]\n#d #d\n",
        ] {
            let mut buffer = open(text);
            let at = text.find("draw[").unwrap();
            let refused = buffer
                .transact(&schemas(), "add", |tx| {
                    tx.graphic_add(at..at, &arrow).map(drop)
                })
                .unwrap_err();
            assert!(
                matches!(refused, EditError::InvalidValue { .. }),
                "{refused:?}"
            );
            let at = text.find("arrow(").unwrap();
            let refused = buffer
                .transact(&schemas(), "delete", |tx| tx.graphic_delete(at..at))
                .unwrap_err();
            assert!(
                matches!(refused, EditError::InvalidValue { .. }),
                "{refused:?}"
            );
            assert_eq!(buffer.text(), text);
        }
        let text =
            "#draw[\n  #for i in range(3) [#arrow((i, 0), (i, 1))]\n  #label((0, 0))[a]\n]\n";
        let mut buffer = open(text);
        let at = text.find("arrow(").unwrap();
        let refused = buffer
            .transact(&schemas(), "delete", |tx| tx.graphic_delete(at..at))
            .unwrap_err();
        assert!(
            matches!(refused, EditError::InvalidValue { .. }),
            "{refused:?}"
        );
        // The drawing itself is written once, so it still takes new parts.
        let at = text.find("draw[").unwrap();
        buffer
            .transact(&schemas(), "add", |tx| {
                tx.graphic_add(at..at, &arrow).map(drop)
            })
            .unwrap();
    }

    #[test]
    fn the_last_part_is_kept_past_comments_and_pipes_read_as_typed() {
        let text = "#draw[\n  // frame\n  #shape(rect((0, 0), (8, 5)))\n]\n";
        let mut buffer = open(text);
        let at = text.find("shape").unwrap();
        let refused = buffer
            .transact(&schemas(), "delete", |tx| tx.graphic_delete(at..at))
            .unwrap_err();
        assert!(
            matches!(refused, EditError::InvalidValue { .. }),
            "{refused:?}"
        );
        // Nor do a `#let` and the calls in its value, while a variable shown
        // in the body is a part.
        let text = "#draw[\n  #let c = rgb(\"000\")\n  #arrow((0, 0), (1, 0))\n]\n";
        let mut buffer = open(text);
        let at = text.find("arrow").unwrap();
        assert!(
            buffer
                .transact(&schemas(), "delete", |tx| tx.graphic_delete(at..at))
                .is_err()
        );
        let text = "#let extra = arrow((0, 0), (1, 0))\n#draw[#path((0, 0), (1, 1)) #extra]\n";
        let at = text.find("path(").unwrap();
        assert!(
            folio_edit::graphic::deleted_range(open(text).source().root(), text, at..at).is_ok()
        );
        // A code block draws nothing; a wrapper goes with a labelled part.
        let text = "#draw[\n  #{ let k = 2 }\n  #arrow((0, 0), (1, 0))\n]\n";
        let at = text.find("arrow").unwrap();
        assert!(
            folio_edit::graphic::deleted_range(open(text).source().root(), text, at..at).is_err()
        );
        let text = "#draw[\n  #only(\"2-\")[#arrow((0, 0), (1, 1)) <f>]\n  #label((0, 0))[a]\n]\n";
        let at = text.find("arrow").unwrap();
        let range =
            folio_edit::graphic::deleted_range(open(text).source().root(), text, at..at).unwrap();
        assert_eq!(
            &text[range],
            "  #only(\"2-\")[#arrow((0, 0), (1, 1)) <f>]\n"
        );
        // A call with another content argument stays.
        let text = "#draw[\n  #alt[#arrow((0, 0), (1, 0))][#shape(rect((0, 0), (2, 1)))]\n]\n";
        let at = text.find("arrow").unwrap();
        let range =
            folio_edit::graphic::deleted_range(open(text).source().root(), text, at..at).unwrap();
        assert_eq!(&text[range], "#arrow((0, 0), (1, 0))");
        // A body whose `]` is being typed takes nothing.
        let text = "#draw[\n  #arrow((0, 0), (1, 0))\n  é";
        let mut buffer = open(text);
        let refused = buffer
            .transact(&schemas(), "add", |tx| {
                tx.graphic_add(
                    1..1,
                    &NewPrimitive::Label {
                        at: [0.0, 0.0],
                        text: "a".into(),
                    },
                )
                .map(drop)
            })
            .unwrap_err();
        assert!(matches!(refused, EditError::NotADrawing(_)), "{refused:?}");
        // A label's text with pipes, and a drawing found by its `#` beside
        // another that ends there.
        let text = "#draw[#arrow((0, 0), (1, 0))]#draw[#arrow((0, 0), (1, 0))]\n";
        let mut buffer = open(text);
        let second = text.rfind("#draw").unwrap();
        let label = NewPrimitive::Label {
            at: [0.0, 0.0],
            text: "|v| = 3...".into(),
        };
        buffer
            .transact(&schemas(), "add", |tx| {
                tx.graphic_add(second..second + 5, &label).map(drop)
            })
            .unwrap();
        let written = buffer.text();
        assert!(
            written.starts_with("#draw[#arrow((0, 0), (1, 0))]#draw["),
            "{written}"
        );
        assert!(
            written.contains("#label((0, 0))[\\|v\\| \\= 3\\...]"),
            "{written}"
        );
    }
}
