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
