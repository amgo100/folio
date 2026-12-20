//! Handles of elements on laid-out pages and the marks an editor draws
//! beside the caret (SPEC §12.4, #144): block handles with element names,
//! breadcrumb anchors, drag grips, snap targets, override markers and
//! diagnostic marks, made from the core's pages.

use folio::caret::CaretMap;
use folio::handles::{Handles, diagnostic_marks};
use folio::{Point, Target, World, span_map};
use folio_render::{HandleKind, Mark};

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";

fn world(text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn handles(world: &World) -> (Handles, folio::Pages) {
    let document = folio::document(world, None).unwrap().unwrap();
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    (Handles::new(&document, &fragments), pages)
}

/// The handles of a mark list, as `(kind, element)`.
fn kinds(marks: &[Mark]) -> Vec<(HandleKind, String)> {
    marks
        .iter()
        .filter_map(|m| match m {
            Mark::Handle(h) => Some((h.kind, h.element.to_string())),
            _ => None,
        })
        .collect()
}

#[test]
fn the_block_the_caret_is_in_with_its_breadcrumb() {
    let text = "First.\n\n#question(marks: 2)[Find the speed.]\n";
    let world = world(text);
    let (handles, pages) = handles(&world);
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let carets = CaretMap::new(&world, &fragments);
    let stop = carets.at("main.fol", text.find("speed").unwrap()).unwrap();
    let caret = carets.caret(stop).unwrap();
    let middle = Point::new(caret.pos.x, caret.pos.y + caret.height / 2.0);
    let block = handles.block_at(caret.page, middle).unwrap();
    assert_eq!(handles.name(block), "paragraph");
    let question = handles.parent(block).unwrap();
    assert_eq!(handles.name(question), "exam.question");
    assert_eq!(handles.ancestors(block), vec![question]);
    assert_eq!(
        handles.parent(question).map(|d| handles.name(d)),
        Some("doc")
    );

    let marks = handles.handles(caret.page, block);
    assert_eq!(
        kinds(&marks),
        vec![
            (HandleKind::Breadcrumb, "exam.question".into()),
            (HandleKind::Block, "paragraph".into()),
            (HandleKind::Drag, "paragraph".into()),
        ]
    );
    // The block's handle is its box, inside the question's.
    let rect = |m: &Mark| match m {
        Mark::Handle(h) => h.rect,
        _ => unreachable!(),
    };
    let (outer, inner) = (rect(&marks[0]), rect(&marks[1]));
    assert!(outer.x <= inner.x && outer.y <= inner.y);
    assert!(inner.x + inner.width <= outer.x + outer.width + 0.01);
    let Mark::Handle(h) = &marks[1] else {
        unreachable!()
    };
    assert_eq!(h.span.source, handles.location(block).source);
    assert_eq!(h.span.instance, handles.location(block).instance);
    // Nothing on a page past the last.
    assert!(handles.handles(pages.pages.len(), block).is_empty());
    // A point between pages' margins is in no block.
    assert_eq!(handles.block_at(caret.page, Point::zero()), None);
}

#[test]
fn snap_targets_between_the_blocks_around_a_dragged_one() {
    let world = world("One.\n\nTwo.\n\nThree.\n\nFour.\n");
    let (handles, _) = handles(&world);
    let paragraphs: Vec<usize> = (0..handles.len())
        .filter(|&i| handles.name(i) == "paragraph")
        .collect();
    assert_eq!(paragraphs.len(), 4);
    let top = |i: usize| handles.boxes(i).next().unwrap().1.origin.y.to_pt() as f32;
    let bottom = |i: usize| {
        let r = handles.boxes(i).next().unwrap().1;
        (r.origin.y + r.size.height).to_pt() as f32
    };
    // Dragging the second: before the first, before the fourth (between
    // the third and the fourth) and after the last; not beside itself.
    let marks = handles.snap_targets(0, paragraphs[1]);
    let lines: Vec<(f32, String)> = marks
        .iter()
        .map(|m| match m {
            Mark::Handle(h) => {
                assert_eq!(h.kind, HandleKind::Snap);
                assert_eq!(h.rect.height, 0.0);
                (h.rect.y, h.element.to_string())
            }
            _ => panic!("a snap target"),
        })
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0].0, top(paragraphs[0]));
    let between = (bottom(paragraphs[2]) + top(paragraphs[3])) / 2.0;
    assert!((lines[1].0 - between).abs() < 0.01, "{lines:?}");
    assert!((lines[2].0 - bottom(paragraphs[3])).abs() < 0.01);
    assert_eq!(lines[2].1, "doc");
    let Mark::Handle(before_fourth) = &marks[1] else {
        unreachable!()
    };
    assert_eq!(
        before_fourth.span.source,
        handles.location(paragraphs[3]).source
    );
}

#[test]
fn override_markers_at_the_elements_they_style() {
    let world = world(
        "Plain.\n\n#question(marks: 2, override: (space-before: 12pt))[Find it.]\n\n\
         #question(marks: 1)[Then this.]\n",
    );
    let (handles, _) = handles(&world);
    let keys = world.versioned_builds();
    let overrides = folio::overrides(&world, keys).unwrap();
    assert_eq!(overrides.len(), 1, "{overrides:?}");
    let marks = handles.override_marks(0, &overrides);
    assert_eq!(marks.len(), 1);
    let Mark::Override { rect, span } = &marks[0] else {
        panic!("an override marker");
    };
    let first = (0..handles.len())
        .find(|&i| handles.name(i) == "exam.question")
        .unwrap();
    assert_eq!(span.source, handles.location(first).source);
    let (_, box_) = handles.boxes(first).next().unwrap();
    assert_eq!(rect.y, box_.origin.y.to_pt() as f32);
    assert!(handles.override_marks(1, &overrides).is_empty());
}

#[test]
fn diagnostic_marks_under_what_they_point_at() {
    let text = "See @nowhere for more.\n";
    let world = world(text);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!compiled.diagnostics.is_empty());
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let index = span_map::Index::new(&world, &fragments);
    let marks = diagnostic_marks(&world, &index, &compiled.diagnostics, 0);
    assert!(!marks.is_empty(), "{:?}", compiled.diagnostics);
    for mark in &marks {
        let Mark::Diagnostic { rect, severity } = mark else {
            panic!("a diagnostic's mark");
        };
        assert_eq!(*severity, folio_render::Severity::Warning);
        assert!(rect.width > 0.0);
    }
    assert!(diagnostic_marks(&world, &index, &compiled.diagnostics, 1).is_empty());
}

/// The marks encode in the wire format's overlay and decode the same.
#[test]
fn the_marks_travel_in_an_overlay() {
    let world = world("#question(marks: 2)[Find it.]\n\nNext.\n");
    let (handles, _) = handles(&world);
    let block = (0..handles.len())
        .find(|&i| handles.name(i) == "paragraph")
        .unwrap();
    let mut marks = handles.handles(0, block);
    marks.extend(handles.snap_targets(0, block));
    let overlay = folio_render::Overlay { marks };
    let bytes = folio_render::wire::encode_overlay(&overlay);
    let folio_render::wire::Message::Overlay(back) = folio_render::wire::decode(&bytes).unwrap()
    else {
        panic!("an overlay");
    };
    assert_eq!(back, overlay);
}
