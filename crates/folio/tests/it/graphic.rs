//! Graphic editing (SPEC §9.6, #156): the free-body diagram of §9.1 read
//! as parts, each with the rule that styles it, and edited by dragging:
//! an arrow's end and the whole block written as new coordinates, a label
//! dragged along its arrow as a `label-position` override, in local and in
//! strict mode, the source staying clean.

use folio::edit::Editor;
use folio::graphic::{DEFAULT_GRID, Graphic, graphic};
use folio::style_edit::StyleChange;
use folio::{Abs, Point, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n";

const SHEET: &str = "arrow.force  { stroke: 1.2pt; head: stealth 5pt; label-side: right; }\n\
                     arrow.weight { stroke-color: rgb(\"d62728\"); }\n\
                     shape.block  { fill: rgb(\"eeeeee\"); stroke: 0.6pt; }\n";

const FBD: &str = "#draw(unit: 1cm)[\n\
                   \x20 #shape(rect((0, 0), (3, 1.5)), class: \"block\")\n\
                   \x20 #arrow((1.5, 1.5), (1.5, 3), class: \"force\", label: $R$)\n\
                   \x20 #arrow((1.5, 0), (1.5, -1.5), class: \"force weight\", label: $W$)\n\
                   ] <fig:fbd>\n";

fn world_with(manifest: &str) -> World {
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", SHEET).unwrap();
    world.set_source("styles/overrides.fsty", "").unwrap();
    world.set_source("main.fol", FBD).unwrap();
    world
}

fn read(world: &World) -> Graphic {
    graphic(world, Target::Pdf, None, "main.fol", 3)
        .unwrap()
        .unwrap()
}

fn text(world: &World, path: &str) -> String {
    world.source(path).unwrap().text().to_owned()
}

fn apply(world: &mut World, change: &StyleChange) {
    for file in &change.files {
        let mut text = text(world, &file.path);
        text.replace_range(file.range.clone(), &file.text);
        world.set_source(&file.path, &text).unwrap();
    }
}

/// The ends of every straight segment the first page draws.
fn drawn_points(world: &World) -> Vec<Point> {
    use folio::FragmentItem;
    use folio_component::PathItem;
    fn walk(fragment: &folio::Fragment, at: Point, out: &mut Vec<Point>) {
        for (pos, item) in &fragment.items {
            let origin = at + *pos;
            match item {
                FragmentItem::Group(group) => walk(group, origin, out),
                FragmentItem::Shape { shape, .. } => {
                    for item in shape.path.0.iter() {
                        if let PathItem::MoveTo(p) | PathItem::LineTo(p) = item {
                            out.push(origin + *p);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, Point::zero(), &mut out);
    out
}

fn close(a: Point, b: Point) -> bool {
    (a.x - b.x).to_pt().abs() < 0.01 && (a.y - b.y).to_pt().abs() < 0.01
}

#[test]
fn parts_of_the_free_body_diagram() {
    let world = world_with(MANIFEST);
    let g = read(&world);
    assert_eq!(g.page, 0);
    assert_eq!(&FBD[g.call.clone()][..4], "draw");
    assert!((g.unit[0] - 28.3465).abs() < 0.01, "1cm");
    assert_eq!(g.grid, [DEFAULT_GRID, DEFAULT_GRID]);
    let names: Vec<_> = g.parts.iter().map(|p| p.element.as_str()).collect();
    assert_eq!(names, ["shape", "arrow", "arrow"]);
    let [block, reaction, weight] = &g.parts[..] else {
        unreachable!()
    };
    assert_eq!(block.classes, ["block"]);
    assert_eq!(weight.classes, ["force", "weight"]);
    assert_eq!(block.geometry.as_deref(), Some("rect"));
    // The rules that style them.
    assert_eq!(block.rules[0].selector, "shape.block");
    let rule = &reaction.rules[0];
    assert_eq!(rule.selector, "arrow.force");
    assert_eq!(rule.place.as_ref().unwrap().0, "styles/main.fsty");
    assert!(rule.properties.iter().any(|p| p == "label-side"));
    // The weight: both its rules, the later first, as the cascade ranks
    // rules of the same specificity.
    let selectors: Vec<_> = weight.rules.iter().map(|r| r.selector.as_str()).collect();
    assert_eq!(selectors, ["arrow.weight", "arrow.force"]);
    assert_eq!(weight.rules[0].properties, ["stroke-color"]);
    // Each point stands on the page where layout draws it.
    for part in &g.parts[1..] {
        assert_eq!(part.points.len(), 2);
        for (point, drawn) in part.points.iter().zip(&part.outline) {
            assert!(close(point.page, *drawn), "{point:?} {drawn:?}");
            assert!(point.draggable);
        }
        assert!(part.movable);
        assert!(part.label_box.is_some());
    }
    assert!(close(block.points[0].page, g.to_page([0.0, 0.0])));
    // Where the page itself draws the block's corners.
    let drawn = drawn_points(&world);
    for corner in [[0.0, 0.0], [3.0, 1.5]] {
        let at = g.to_page(corner);
        assert!(
            drawn.iter().any(|p| close(*p, at)),
            "{corner:?} at {at:?} among {drawn:?}"
        );
    }
    assert!(close(
        g.to_page(g.from_page(block.points[1].page)),
        block.points[1].page
    ));
    // A click on each part's line selects it; a label's box selects its
    // arrow.
    let mid = |a: Point, b: Point| Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    let on_weight = mid(weight.outline[0], weight.outline[1]);
    assert_eq!(g.part_at(on_weight, 2.0), Some(2));
    let label = reaction.label_box.unwrap();
    let in_label = Point::new(
        label.origin.x + label.size.width / 2.0,
        label.origin.y + label.size.height / 2.0,
    );
    assert_eq!(g.part_at(in_label, 0.0), Some(1));
    // Inside the block, which is closed.
    assert_eq!(g.part_at(g.to_page([0.5, 0.5]), 0.0), Some(0));
    assert_eq!(g.part_at(g.to_page([5.0, 5.0]), 2.0), None);
    // A byte outside the drawing reads nothing.
    assert!(
        graphic(&world, Target::Pdf, None, "main.fol", FBD.len())
            .unwrap()
            .is_none()
    );
}

#[test]
fn the_free_body_diagram_edited_by_dragging() {
    let mut world = world_with(MANIFEST);
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let g = read(&world);
    // The reaction's head dragged up and a little to the right, snapped.
    let head = &g.parts[1].points[1];
    let pointer = Point::new(head.page.x + Abs::pt(1.2), head.page.y - Abs::pt(14.0));
    let [x, y] = g.snap(g.from_page(pointer));
    let range = head.range.clone();
    editor
        .transact(&mut world, "main.fol", "Drag point", None, |tx| {
            tx.graphic_set_point(range.clone(), x, y)
        })
        .unwrap();
    // The block dragged half a unit to the right.
    let g = read(&world);
    let call = g.parts[0].call.clone().unwrap();
    editor
        .transact(&mut world, "main.fol", "Move", None, |tx| {
            tx.graphic_move(call.clone(), 0.5, 0.0)
        })
        .unwrap();
    // The weight's label dragged to the middle of its arrow.
    let g = read(&world);
    let weight = &g.parts[2];
    let middle = Point::new(
        (weight.outline[0].x + weight.outline[1].x) / 2.0 + Abs::pt(8.0),
        (weight.outline[0].y + weight.outline[1].y) / 2.0,
    );
    let change = folio::graphic::label_position(&world, Target::Pdf, None, &g, 2, middle).unwrap();
    // As a host makes it: an edit of the open buffer.
    let [file] = &change.files[..] else {
        panic!("{change:?}")
    };
    editor
        .transact(&mut world, "main.fol", "Move label", None, |tx| {
            tx.edit_source(file.range.clone(), &file.text)
        })
        .unwrap();
    assert_eq!(
        text(&world, "main.fol"),
        "#draw(unit: 1cm)[\n\
         \x20 #shape(rect((0.5, 0), (3.5, 1.5)), class: \"block\")\n\
         \x20 #arrow((1.5, 1.5), (1.5, 3.5), class: \"force\", label: $R$)\n\
         \x20 #arrow((1.5, 0), (1.5, -1.5), class: \"force weight\", label: $W$, \
         override: (label-position: \"middle\"))\n\
         ] <fig:fbd>\n"
    );
    // It builds, and the drawing stands where the drags put it.
    let built = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        !built
            .diagnostics
            .iter()
            .any(|d| d.severity == folio::Severity::Error)
    );
    let g = read(&world);
    assert!(close(g.parts[1].outline[1], g.to_page([1.5, 3.5])));
    assert!(close(g.parts[0].outline[0], g.to_page([0.5, 0.0])));
    // Undo takes the drags back.
    for _ in 0..3 {
        editor.undo(&mut world, "main.fol").unwrap();
    }
    assert_eq!(text(&world, "main.fol"), FBD);
    assert!(text(&world, "main.fol").contains("#arrow((1.5, 1.5), (1.5, 3), class"));
}

#[test]
fn in_strict_mode_a_label_drag_writes_the_overrides_sheet() {
    let manifest = MANIFEST.replace("[formatting]\n", "[formatting]\nmode = \"strict\"\n");
    let mut world = world_with(&manifest);
    let g = read(&world);
    let at = g.parts[1].outline[0];
    let change = folio::graphic::label_position(&world, Target::Pdf, None, &g, 1, at).unwrap();
    apply(&mut world, &change);
    let sheet = text(&world, "styles/overrides.fsty");
    assert!(sheet.contains("label-position: start;"), "{sheet}");
    // The arrow gets a label for its id rule, and nothing else changes.
    let main = text(&world, "main.fol");
    assert!(!main.contains("override"), "{main}");
    // A shape's label has no line to stand along.
    assert!(
        folio::graphic::label_position(&world, Target::Pdf, None, &read(&world), 0, at).is_err()
    );
}

/// A component whose `board` holds drawings and declares a snapping grid
/// of half a centimetre (SPEC §3.2).
struct Sketch;

impl folio_component::Component for Sketch {
    fn manifest(&self) -> folio_component::ComponentManifest {
        folio_component::ComponentManifest::new(
            folio_component::ComponentName::new("sketch").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> folio_component::Declarations {
        use folio_component::{
            AffordanceDecl, Body, ContentKind, ElementKind, ElementSchema, SnapGrid,
        };
        let board = folio::Name::new("board").unwrap();
        let mut schema = ElementSchema::new(board.clone(), ElementKind::Block);
        schema.body = Body::Content(ContentKind::Blocks);
        let mut declarations = folio_component::Declarations::new();
        declarations.elements = ecow::EcoVec::from([schema]);
        declarations.affordances = ecow::EcoVec::from([
            AffordanceDecl::new(board).with_grid(SnapGrid::square(Abs::cm(0.5)))
        ]);
        declarations
    }
}

#[test]
fn drags_snap_to_a_components_grid() {
    let mut registry = folio::Registry::new();
    registry.register(Sketch).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(
            &format!("{MANIFEST}\n[components]\nsketch = {{ version = \"0.0.0\" }}\n"),
            None,
        )
        .unwrap();
    world.set_source("styles/main.fsty", SHEET).unwrap();
    world.set_source("styles/overrides.fsty", "").unwrap();
    world
        .set_source("main.fol", &format!("#sketch.board[\n{FBD}]\n"))
        .unwrap();
    let g = graphic(&world, Target::Pdf, None, "main.fol", 20)
        .unwrap()
        .unwrap();
    assert!(
        (g.grid[0] - 0.5).abs() < 1e-9 && (g.grid[1] - 0.5).abs() < 1e-9,
        "{:?}",
        g.grid
    );
    assert_eq!(g.snap([1.3, -0.7]), [1.5, -0.5]);
    // Halfway, away from zero on both sides of the origin.
    assert_eq!(g.snap([0.75, -0.75]), [1.0, -1.0]);
}

#[test]
fn a_smooth_path_and_a_call_made_twice() {
    // The path's label is measured along the curve layout draws, and an
    // arrow a function makes in two drawings drags in neither.
    let source = "#let post(x) = arrow((x, 0), (x, 1))\n\
                  #draw(unit: 1cm)[\n\
                  \x20 #path((0, 0), (2, 2), (4, 0), smooth: true, label: [a])\n\
                  \x20 #post(1)\n\
                  ]\n\n\
                  #draw(unit: 1cm)[#post(2)]\n";
    let mut world = world_with(MANIFEST);
    world.set_source("main.fol", source).unwrap();
    let at = source.find("#draw").unwrap() + 2;
    let g = graphic(&world, Target::Pdf, None, "main.fol", at)
        .unwrap()
        .unwrap();
    let path = g.parts.iter().find(|p| p.element == "path").unwrap();
    assert!(path.outline.len() > 3, "the curve is flattened");
    // The curve passes through its middle point, the top of its arch,
    // and arrives there level, so it bulges above the straight line from
    // (0, 0) to (2, 2) that the written points make.
    let top = g.to_page([2.0, 2.0]);
    assert_eq!(
        folio::graphic::label_value(path, top).as_deref(),
        Some("middle")
    );
    assert!(
        path.outline.iter().any(|&p| {
            let [x, y] = g.from_page(p);
            x > 0.2 && x < 1.8 && y > x + 0.05
        }),
        "the outline follows the curve, not the polyline"
    );
    let post = g.parts.iter().find(|p| p.element == "arrow").unwrap();
    assert!(!post.movable);
    assert!(post.points.iter().all(|p| !p.draggable));
    // Nor is it deleted here (a function writes it), while the path,
    // written in the body, is; the drawing takes new parts.
    assert!(!post.deletable);
    assert!(path.deletable);
    assert!(g.extendable);
    // A drawing a function makes takes none.
    let source = "#let fbd() = draw(unit: 1cm)[#arrow((0, 0), (1, 0))]\n#fbd()\n#fbd()\n";
    world.set_source("main.fol", source).unwrap();
    let at = source.find("draw(").unwrap() + 1;
    let g = graphic(&world, Target::Pdf, None, "main.fol", at)
        .unwrap()
        .unwrap();
    assert!(!g.extendable);
    assert!(g.parts.iter().all(|p| !p.deletable));
}

/// A drawing's own centre and baseline (SPEC §7.1, #965): the middle and
/// the foot of its box until its call gives them, written by a drag, and
/// left alone where the call computes them.
#[test]
fn a_drawings_own_centre_and_baseline_are_written_by_dragging() {
    let mut world = world_with(MANIFEST);
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let g = read(&world);
    let (frame, middle, foot) = (g.frame, g.center, g.baseline);
    assert!(!middle.written && middle.draggable && !foot.written && foot.draggable);
    let half = |a: Abs, b: Abs| a + b / 2.0;
    assert!(close(
        middle.page,
        Point::new(
            half(frame.origin.x, frame.size.width),
            half(frame.origin.y, frame.size.height)
        )
    ));
    assert!(close(
        foot.page,
        Point::new(frame.origin.x, frame.origin.y + frame.size.height)
    ));
    let mut set = |world: &mut World, y: f64| {
        let draw = read(world).call;
        editor
            .transact(world, "main.fol", "Move centre", None, |tx| {
                tx.graphic_set_center(draw.clone(), 1.5, y)
            })
            .unwrap();
        let draw = read(world).call;
        editor
            .transact(world, "main.fol", "Move baseline", None, |tx| {
                tx.graphic_set_baseline(draw.clone(), y)
            })
            .unwrap();
    };
    set(&mut world, 0.75);
    set(&mut world, -0.5);
    assert_eq!(
        text(&world, "main.fol"),
        FBD.replace(
            "#draw(unit: 1cm)",
            "#draw(unit: 1cm, center: (1.5, -0.5), baseline: -0.5)"
        )
    );
    let g = read(&world);
    assert_eq!(g.center.at, [1.5, -0.5]);
    assert_eq!(g.baseline.at[1], -0.5);
    assert!(g.center.written && g.baseline.written);
    assert!(close(g.center.page, g.to_page([1.5, -0.5])));
    // Still where the page draws the block's corner.
    let corner = g.to_page([3.0, 1.5]);
    assert!(drawn_points(&world).iter().any(|p| close(*p, corner)));

    // One written as an expression, one a spread gives, that of a drawing a
    // function makes, and that of a call of another name.
    for (source, at) in [
        (
            "#let y = 1\n#draw(baseline: y, center: (0, y))[#arrow((0, 0), (1, 0))]\n",
            "draw(",
        ),
        (
            "#let f() = draw(baseline: 1)[#arrow((0, 0), (1, 0))]\n#f()\n",
            "draw(",
        ),
        (
            "#let o = (baseline: 1)\n#draw(..o)[#arrow((0, 0), (1, 0))]\n",
            "draw(",
        ),
        (
            "#let fig = draw.with(baseline: 1)\n#fig[#arrow((0, 0), (1, 0))]\n",
            "fig[",
        ),
    ] {
        world.set_source("main.fol", source).unwrap();
        let g = graphic(
            &world,
            Target::Pdf,
            None,
            "main.fol",
            source.find(at).unwrap() + 1,
        )
        .unwrap()
        .unwrap();
        assert!(!g.center.draggable && !g.baseline.draggable, "{source}");
        assert!(g.baseline.written);
        let mut editor = Editor::new();
        editor.open(&world, "main.fol").unwrap();
        let refused = editor.transact(&mut world, "main.fol", "Move", None, |tx| {
            tx.graphic_set_baseline(g.call.clone(), 0.0)
        });
        assert!(refused.is_err(), "{source}");
    }

    // One that `draw` was given before the call: a second would be an error.
    let source = "#let draw = draw.with(baseline: 1)\n#draw(unit: 1cm)[#arrow((0, 0), (1, 0))]\n";
    world.set_source("main.fol", source).unwrap();
    let at = source.find("draw(unit").unwrap() + 1;
    let g = graphic(&world, Target::Pdf, None, "main.fol", at)
        .unwrap()
        .unwrap();
    assert!(g.baseline.written && !g.baseline.draggable);
    assert!(!g.center.written && g.center.draggable);
}
