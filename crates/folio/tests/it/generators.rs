//! Graphic generators in the Style stage (SPEC §3.2, §9.1, #1131): a test
//! component draws one of each primitive, which stylesheet rules style; its
//! generator reads the computed values of the properties it declares; a
//! child that a stylesheet hides in some variants of the numbering group
//! is marked as for some variants; a `:step` rule may not set a property a
//! generator reads; and a selector on the instance does not see what the
//! generator draws; a generator's legend is laid out by the core in the
//! styled font.

use ecow::{EcoString, EcoVec, eco_format};
use folio::{FragmentItem, Target, World, WorldBuilder};
use folio_component::{
    AxisTitle, AxisTitleForm, Body, Color, Component, ComponentManifest, ComponentName,
    ContentKind, Declarations, ElementKind, ElementSchema, FieldDecl, FieldType, GeneratorDecl,
    Geometry, Graphic, GraphicCx, GraphicItem, Instance, LabelSide, LabelText, Name, Paint,
    Primitive, PropertyDecl, PropertyType, QualifiedName, Target as ComponentTarget, Value,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component whose element `diagram` draws one of each primitive: a bar
/// inside each `slab` child, a circle, an ellipse, a polygon, a polyline,
/// a labelled arrow, a group of two paths wrapped in a `bundle`, a label of
/// text, maths and a quantity, and an axis with a title. With
/// `diagram-style: boxed` it draws a frame too, and with `title-form:
/// parentheses` its axis title takes parentheses. A child for some
/// variants gets a dot.
struct Shapes;

impl Component for Shapes {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("shapes").unwrap(),
            semver::Version::new(0, 0, 0),
            [ComponentTarget::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut diagram = ElementSchema::new(name("diagram"), ElementKind::Block);
        diagram.body = Body::Content(ContentKind::Blocks);
        let mut slab = ElementSchema::new(name("slab"), ElementKind::Block);
        slab.fields = EcoVec::from([FieldDecl::with_default(
            name("height"),
            FieldType::Number,
            Value::Number(1.0.into()),
        )]);
        slab.body = Body::Content(ContentKind::Blocks);
        let mut bundle = ElementSchema::new(name("bundle"), ElementKind::Block);
        bundle.body = Body::Content(ContentKind::Blocks);
        let mut out = Declarations::new();
        out.elements = EcoVec::from([diagram, slab, bundle]);
        out.properties = EcoVec::from([
            PropertyDecl::new(
                name("diagram-style"),
                PropertyType::Keyword(EcoVec::from([name("plain"), name("boxed")])),
                Value::Keyword(name("plain")),
            ),
            PropertyDecl::new(
                name("title-form"),
                PropertyType::Keyword(EcoVec::from([name("slash"), name("parentheses")])),
                Value::Keyword(name("slash")),
            ),
        ]);
        out.generators = EcoVec::from([GeneratorDecl::new(name("diagram")).reading([
            QualifiedName::new("diagram-style").unwrap(),
            QualifiedName::new("shapes.title-form").unwrap(),
            QualifiedName::new("font-size").unwrap(),
        ])]);
        out
    }

    fn generate(
        &self,
        element: &str,
        instance: &Instance,
        cx: &mut dyn GraphicCx,
    ) -> Option<Graphic> {
        assert_eq!(element, "diagram");
        let mut out = Graphic::new();
        // The core's property is read too: the instance's font size.
        assert!(matches!(
            cx.property(None, "font-size"),
            Some(Value::Length(_))
        ));
        assert_eq!(cx.property(None, "color"), None, "an undeclared property");
        let boxed = matches!(
            cx.property(None, "diagram-style"),
            Some(Value::Keyword(k)) if k.as_str() == "boxed"
        );
        if boxed {
            out.push(
                GraphicItem::new(Primitive::Shape {
                    geometry: Geometry::Rect((-1.0, -1.0), (11.0, 6.0)),
                })
                .class("frame"),
            );
        }
        for (i, part) in instance.children().enumerate() {
            let height = match part.field("height") {
                Some(Value::Number(h)) => h.get(),
                Some(Value::Int(h)) => *h as f64,
                _ => 1.0,
            };
            let x = i as f64;
            out.push(
                GraphicItem::new(Primitive::Shape {
                    geometry: Geometry::Rect((x, 0.0), (x + 0.8, height)),
                })
                .within(i)
                .class("bar"),
            );
            if cx.in_some_variants(i) {
                out.push(
                    GraphicItem::new(Primitive::Shape {
                        geometry: Geometry::Circle((x + 0.4, -0.5), 0.1),
                    })
                    .class("some"),
                );
            }
        }
        out.push(
            GraphicItem::new(Primitive::Shape {
                geometry: Geometry::Circle((5.0, 1.0), 0.5),
            })
            .class("dot"),
        );
        out.push(
            GraphicItem::new(Primitive::Shape {
                geometry: Geometry::Ellipse((7.0, 1.0), 1.0, 0.5),
            })
            .class("oval"),
        );
        out.push(
            GraphicItem::new(Primitive::Shape {
                geometry: Geometry::Polygon(EcoVec::from([(8.0, 0.0), (9.0, 0.0), (8.5, 1.0)])),
            })
            .class("tri"),
        );
        out.push(
            GraphicItem::new(Primitive::Shape {
                geometry: Geometry::Polyline(EcoVec::from([(0.0, 3.0), (1.0, 4.0), (2.0, 3.0)])),
            })
            .class("zig"),
        );
        out.push(
            GraphicItem::new(Primitive::Arrow {
                points: EcoVec::from([(3.0, 3.0), (5.0, 4.0)]),
            })
            .label(LabelText::new().math("F")),
        );
        out.push(
            GraphicItem::new(Primitive::Group {
                items: EcoVec::from([
                    GraphicItem::new(Primitive::Path {
                        points: EcoVec::from([(6.0, 3.0), (7.0, 4.0)]),
                        closed: false,
                        smooth: false,
                    }),
                    GraphicItem::new(Primitive::Path {
                        points: EcoVec::from([(7.0, 3.0), (8.0, 4.0)]),
                        closed: false,
                        smooth: false,
                    }),
                ]),
            })
            .wrapped(name("bundle")),
        );
        out.push(GraphicItem::new(Primitive::Text {
            at: (9.0, 4.0),
            text: LabelText::new()
                .text("Mass ")
                .math("m")
                .text(" is ")
                .quantity(2.5, Some("kg".into())),
        }));
        let form = match cx.property(None, "shapes.title-form") {
            Some(Value::Keyword(k)) if k.as_str() == "parentheses" => AxisTitleForm::Parentheses,
            _ => AxisTitleForm::Slash,
        };
        out.push(
            GraphicItem::new(Primitive::Axis {
                from: (0.0, -2.0),
                to: (10.0, -2.0),
                range: (0.0, 10.0),
                ticks: EcoVec::from([0.0, 5.0, 10.0]),
                title: Some(AxisTitle::new("t", Some("s".into())).form(form)),
            })
            .minor_ticks([1.0, 2.0, 3.0, 4.0, 6.0, 7.0, 8.0, 9.0]),
        );
        // A sample of each slab's line in a group of their own, drawn there
        // with the slab's style (`within` in a group).
        let samples = instance
            .children()
            .enumerate()
            .map(|(i, _)| {
                let y = 1.0 + i as f64 * 0.5;
                GraphicItem::new(Primitive::Path {
                    points: EcoVec::from([(14.0, y), (15.0, y)]),
                    closed: false,
                    smooth: false,
                })
                .within(i)
                .class("sample")
            })
            .collect();
        out.push(GraphicItem::new(Primitive::Group { items: samples }));
        // A legend of the bars, its swatches in each slab's style, which
        // the core lays out in a corner, and
        // a label that prefers to stand below its point.
        let entries = instance
            .children()
            .enumerate()
            .map(|(i, _)| {
                GraphicItem::new(Primitive::Group {
                    items: EcoVec::from([
                        GraphicItem::new(Primitive::Shape {
                            geometry: Geometry::Rect((0.0, 0.0), (1.0, 1.0)),
                        })
                        .class("bar")
                        .within(i),
                        GraphicItem::new(Primitive::Label {
                            at: (0.0, 0.0),
                            text: eco_format!("Slab {}", i + 1),
                        }),
                    ]),
                })
            })
            .collect();
        out.push(GraphicItem::new(Primitive::Group { items: entries }).legend());
        out.push(
            GraphicItem::new(Primitive::Label {
                at: (12.0, -4.0),
                text: "Below".into(),
            })
            .side(LabelSide::Below),
        );
        Some(out)
    }
}

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        styles = [\"main.fsty\"]\n\n\
                        [components]\nunits = {}\nshapes = { version = \"0.0.0\" }\n";

const GROUPED: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                       styles = [\"main.fsty\"]\n\n\
                       [variants.paper]\ntargets = [\"pdf\"]\n\n\
                       [variants.scheme]\ntargets = [\"pdf\"]\n\n\
                       [numbering-groups.group]\nvariants = [\"paper\", \"scheme\"]\n\
                       shared-counters = []\n\n\
                       [components]\nunits = {}\nshapes = { version = \"0.0.0\" }\n";

const MAIN: &str = "#diagram[\n  #slab(height: 2)\n  #slab(height: 3, class: \"answer\")\n]\n";

/// Rules that give each primitive a colour of its own.
const SHEET: &str = "slab shape.bar { fill: #ff0000; }\n\
                     diagram shape.dot { fill: #00ff00; }\n\
                     diagram shape.oval { fill: #0000ff; }\n\
                     diagram shape.tri { fill: #ffff00; }\n\
                     diagram shape.zig { stroke-color: #ff00ff; }\n\
                     diagram arrow { stroke-color: #00ffff; }\n\
                     diagram bundle { stroke-color: #123456; }\n\
                     diagram shape.frame { fill: #abcdef; }\n\
                     diagram shape.some { fill: #fedcba; }\n";

fn world(manifest: &str, main: &str, sheet: &str) -> World {
    let mut registry = WorldBuilder::first_party();
    registry.register(Shapes).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(manifest, None)
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("main.fsty", sheet).unwrap();
    world
}

/// The fill and stroke colours of every shape on the first page.
fn colours(world: &World, variant: Option<&str>) -> Vec<Color> {
    let variant = variant.map(name);
    let pages = folio::pages(world, Target::Pdf, variant.as_ref())
        .unwrap()
        .unwrap();
    let mut out = Vec::new();
    fn walk(fragment: &folio::Fragment, out: &mut Vec<Color>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Shape { shape, .. } => {
                    if let Some(Paint::Solid(fill)) = &shape.fill {
                        out.push(*fill);
                    }
                    if let Some(stroke) = &shape.stroke {
                        let Paint::Solid(colour) = &stroke.paint;
                        out.push(*colour);
                    }
                }
                _ => {}
            }
        }
    }
    walk(&pages.pages[0].fragment, &mut out);
    out
}

/// The text of every paragraph of a build.
fn texts(world: &World, variant: Option<&str>) -> Vec<EcoString> {
    let variant = variant.map(name);
    let text = folio::text(world, Target::Pdf, variant.as_ref())
        .unwrap()
        .unwrap();
    text.paragraphs
        .iter()
        .map(|p| p.shaped.paragraph.text.clone())
        .collect()
}

#[test]
fn a_generator_draws_every_primitive_styled_by_rules() {
    let world = world(MANIFEST, MAIN, SHEET);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(compiled.output.is_some());
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let colours = colours(&world, None);
    for (colour, what) in [
        (Color::rgb(0xff, 0, 0), "the bars inside the parts"),
        (Color::rgb(0, 0xff, 0), "the circle"),
        (Color::rgb(0, 0, 0xff), "the ellipse"),
        (Color::rgb(0xff, 0xff, 0), "the polygon"),
        (Color::rgb(0xff, 0, 0xff), "the polyline"),
        (Color::rgb(0, 0xff, 0xff), "the arrow"),
        (
            Color::rgb(0x12, 0x34, 0x56),
            "the group's paths, through its wrapper",
        ),
    ] {
        assert!(colours.contains(&colour), "{what}: {colours:?}");
    }
    // Two bars, one inside each slab.
    let bars = colours
        .iter()
        .filter(|c| **c == Color::rgb(0xff, 0, 0))
        .count();
    assert_eq!(bars, 2, "{colours:?}");
    // The undeclared `diagram-style` is `plain`: no frame.
    assert!(!colours.contains(&Color::rgb(0xab, 0xcd, 0xef)));
    // The label's text, maths and quantity, and the axis title, are set.
    let texts = texts(&world, None);
    let all = texts.join("|");
    assert!(all.contains("Mass \u{fffc} is \u{fffc}"), "{all}");
    // The axis title in its default form: the quantity, a slash, the unit.
    assert!(all.contains("\u{fffc} / \u{fffc}"), "{all}");
}

#[test]
fn a_generator_reads_the_properties_it_declares() {
    let boxed = format!("{SHEET}diagram {{ diagram-style: boxed; title-form: parentheses; }}\n");
    let world = world(MANIFEST, MAIN, &boxed);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    // The frame crosses the labels, which is a warning only.
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.severity != folio::Severity::Error),
        "{:?}",
        compiled.diagnostics
    );
    assert!(colours(&world, None).contains(&Color::rgb(0xab, 0xcd, 0xef)));
    // The axis title in parentheses, as the generator asked.
    let all = texts(&world, None).join("|");
    assert!(all.contains("\u{fffc} (\u{fffc})"), "{all}");
}

#[test]
fn a_child_a_stylesheet_hides_in_some_variants_is_for_some_variants() {
    let sheet = format!("{SHEET}@variant paper {{ slab.answer {{ display: none; }} }}\n");
    let world = world(GROUPED, MAIN, &sheet);
    let some = Color::rgb(0xfe, 0xdc, 0xba);
    // The paper hides the answer, the scheme shows it: drawn for both,
    // marked as for some variants, so a dot stands under it in both.
    for variant in ["paper", "scheme"] {
        let compiled = folio::compile(&world, Target::Pdf, Some(&name(variant))).unwrap();
        assert!(
            compiled.diagnostics.is_empty(),
            "{:?}",
            compiled.diagnostics
        );
        let colours = colours(&world, Some(variant));
        assert_eq!(
            colours.iter().filter(|c| **c == some).count(),
            1,
            "{variant}: {colours:?}"
        );
    }
    // The paper leaves the answer's bar out with the answer.
    let bars = |variant| {
        colours(&world, Some(variant))
            .iter()
            .filter(|c| **c == Color::rgb(0xff, 0, 0))
            .count()
    };
    assert_eq!(bars("paper"), 1);
    assert_eq!(bars("scheme"), 2);

    // A child every variant hides is not drawn at all.
    let sheet = format!("{SHEET}slab.answer {{ display: none; }}\n");
    let world = self::world(GROUPED, MAIN, &sheet);
    for variant in ["paper", "scheme"] {
        let colours = colours(&world, Some(variant));
        assert!(!colours.contains(&some), "{variant}: {colours:?}");
    }
}

#[test]
fn a_step_rule_cannot_set_a_property_a_generator_reads() {
    let sheet = format!("{SHEET}diagram:step(2) {{ diagram-style: boxed; }}\n");
    let world = world(MANIFEST, MAIN, &sheet);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let messages: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`shapes.diagram-style` cannot be set in a `:step` rule")),
        "{messages:?}"
    );
    // A core property the generator reads, on its element.
    let sheet = format!("{SHEET}diagram:step(2) {{ font-size: 20pt; }}\n");
    let world = self::world(MANIFEST, MAIN, &sheet);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.iter().any(|d| d
            .message
            .contains("`font-size` cannot be set in a `:step` rule")),
        "{:?}",
        compiled.diagnostics
    );
    // Elsewhere, a step may set it.
    let sheet = format!("{SHEET}heading:step(2) {{ font-size: 20pt; }}\n");
    let world = self::world(MANIFEST, MAIN, &sheet);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        !compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("cannot be set in a `:step` rule")),
        "{:?}",
        compiled.diagnostics
    );
}

#[test]
fn a_selector_on_the_instance_does_not_see_what_it_draws() {
    // The diagram holds no `bundle` as written: the rule does not match, so
    // the style stays `plain` and no frame is drawn.
    let sheet = format!("{SHEET}diagram:has(bundle) {{ diagram-style: boxed; }}\n");
    let world = world(MANIFEST, MAIN, &sheet);
    folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!colours(&world, None).contains(&Color::rgb(0xab, 0xcd, 0xef)));
    // A child written in it is seen.
    let sheet = format!("{SHEET}diagram:has(slab) {{ diagram-style: boxed; }}\n");
    let world = self::world(MANIFEST, MAIN, &sheet);
    folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(colours(&world, None).contains(&Color::rgb(0xab, 0xcd, 0xef)));
}

#[test]
fn the_children_keep_their_places_among_what_was_written() {
    // The first slab is still the first, though the drawing's own
    // primitives stand before it in the instance's body.
    let sheet = format!("{SHEET}diagram slab:first shape.bar {{ fill: #00aa00; }}\n");
    let world = world(MANIFEST, MAIN, &sheet);
    let colours = colours(&world, None);
    let count = |c: Color| colours.iter().filter(|x| **x == c).count();
    assert_eq!(count(Color::rgb(0, 0xaa, 0)), 1, "{colours:?}");
    assert_eq!(count(Color::rgb(0xff, 0, 0)), 1, "{colours:?}");
}

#[test]
fn a_placeholder_or_a_hidden_drawing_counts_as_select_shows_it() {
    let some = Color::rgb(0xfe, 0xdc, 0xba);
    // A placeholder in the paper: the answer is for some variants.
    let sheet =
        format!("{SHEET}@variant paper {{ slab.answer {{ display: placeholder(\"x\"); }} }}\n");
    let world = world(GROUPED, MAIN, &sheet);
    assert!(colours(&world, Some("scheme")).contains(&some));
    // A paper that hides the whole drawing does not count: the scheme
    // shows every slab, so none is for some variants.
    let main = format!("#block(class: \"wrap\")[\n{MAIN}]\n");
    let sheet = format!(
        "{SHEET}@variant paper {{ block.wrap {{ display: none; }} slab.answer {{ display: none; }} }}\n"
    );
    let world = self::world(GROUPED, &main, &sheet);
    let colours = colours(&world, Some("scheme"));
    assert!(!colours.contains(&some), "{colours:?}");
}

#[test]
fn another_variants_style_diagnostics_stay_its_own() {
    // The paper's build styles the scheme without the drawings, to find
    // which slabs it shows; what that walk reports is the scheme's.
    let sheet = format!("{SHEET}@variant scheme {{ slab {{ template: nosuch; }} }}\n");
    let world = world(GROUPED, MAIN, &sheet);
    let names = |variant: &str| -> Vec<String> {
        folio::compile(&world, Target::Pdf, Some(&name(variant)))
            .unwrap()
            .diagnostics
            .iter()
            .map(|d| d.message.to_string())
            .filter(|m| m.contains("nosuch"))
            .collect()
    };
    assert!(names("paper").is_empty(), "{:?}", names("paper"));
    assert!(!names("scheme").is_empty());
}

#[test]
fn a_generated_axis_has_minor_ticks_a_rule_shows() {
    let minor = Color::rgb(0x0a, 0x0b, 0x0c);
    // Hidden by default.
    let world = world(MANIFEST, MAIN, SHEET);
    assert!(!colours(&world, None).contains(&minor));
    // Shown and coloured by the axis's part, through the generator's
    // element: `diagram minor-tick`.
    let sheet = format!("{SHEET}diagram minor-tick {{ display: block; stroke-color: #0a0b0c; }}\n");
    let world = self::world(MANIFEST, MAIN, &sheet);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert!(colours(&world, None).contains(&minor));
}

#[test]
fn an_item_in_a_group_takes_the_style_of_its_child() {
    let first = Color::rgb(0x11, 0x11, 0x11);
    let second = Color::rgb(0x22, 0x22, 0x22);
    let ruled = Color::rgb(0x0c, 0x0c, 0x0c);
    let count = |drawn: &[Color], c: Color| drawn.iter().filter(|d| **d == c).count();
    // Each slab's colour is its bar's line, inside the slab, its
    // sample's, in a group, and its legend swatch's: three times. The samples take each slab's palette
    // colour by its place.
    let sheet = format!("{SHEET}diagram {{ palette: #111111, #222222; }}\n");
    let world = world(MANIFEST, MAIN, &sheet);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let drawn = colours(&world, None);
    assert_eq!(count(&drawn, first), 3, "{drawn:?}");
    assert_eq!(count(&drawn, second), 3, "{drawn:?}");
    // And a rule on a slab: the answer's sample in its colour.
    let sheet = format!("{sheet}diagram slab.answer {{ stroke-color: #0c0c0c; }}\n");
    let world = self::world(MANIFEST, MAIN, &sheet);
    let drawn = colours(&world, None);
    assert_eq!(count(&drawn, ruled), 3, "{drawn:?}");
    // A variant that hides the answer leaves its sample out, with it.
    let sheet = format!("{sheet}@variant paper {{ slab.answer {{ display: none; }} }}\n");
    let world = self::world(GROUPED, MAIN, &sheet);
    assert_eq!(count(&colours(&world, Some("paper")), ruled), 0);
    assert_eq!(count(&colours(&world, Some("scheme")), ruled), 3);
}

#[test]
fn items_drawn_from_children_a_loop_made_tell_them_apart() {
    let main = "#diagram[\n  #for h in (2, 3) [#slab(height: h)]\n]\n";
    let sheet = format!("{SHEET}diagram {{ palette: #111111, #222222; }}\n");
    let world = world(MANIFEST, main, &sheet);
    let drawn = colours(&world, None);
    let count = |c: Color| drawn.iter().filter(|d| **d == c).count();
    // Each slab's bar, sample and swatch: the two children share a span,
    // but each sample and swatch takes its own child's colour.
    assert_eq!(count(Color::rgb(0x11, 0x11, 0x11)), 3, "{drawn:?}");
    assert_eq!(count(Color::rgb(0x22, 0x22, 0x22)), 3, "{drawn:?}");
}

#[test]
fn a_hidden_first_child_takes_its_items_and_only_its_own() {
    let main = "#diagram[\n  #slab(height: 3, class: \"answer\")\n  #slab(height: 2)\n]\n";
    let other = Color::rgb(0x0d, 0x0d, 0x0d);
    let ruled = Color::rgb(0x0c, 0x0c, 0x0c);
    let sheet = format!(
        "{SHEET}diagram slab {{ stroke-color: #0d0d0d; }}\n\
         diagram slab.answer {{ stroke-color: #0c0c0c; }}\n\
         @variant paper {{ slab.answer {{ display: none; }} }}\n"
    );
    let world = world(GROUPED, main, &sheet);
    let count = |variant: &str, c: Color| {
        colours(&world, Some(variant))
            .iter()
            .filter(|d| **d == c)
            .count()
    };
    // The paper hides the answer, the first slab: its bar and its sample
    // go, and the other slab's sample keeps that slab's colour.
    assert_eq!(count("paper", ruled), 0);
    assert_eq!(count("paper", other), 3);
    assert_eq!(count("scheme", ruled), 3);
    assert_eq!(count("scheme", other), 3);
}

/// The baselines of the text runs whose glyphs come from the paragraphs
/// of the legend's texts, on the first page.
fn legend_texts(world: &World) -> Vec<(f64, f64)> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut runs = Vec::new();
    fn walk(fragment: &folio::Fragment, origin: folio::Point, runs: &mut Vec<(f64, f64, usize)>) {
        for (at, item) in fragment.items.iter() {
            let at = folio::Point::new(origin.x + at.x, origin.y + at.y);
            match item {
                FragmentItem::Text(run) => {
                    runs.push((at.x.to_pt(), at.y.to_pt(), run.glyphs.len()))
                }
                FragmentItem::Group(inner) => walk(inner, at, runs),
                _ => {}
            }
        }
    }
    walk(&pages.pages[0].fragment, folio::Point::zero(), &mut runs);
    // "Slab 1" and "Slab 2": six glyphs each.
    runs.iter()
        .filter(|(_, _, n)| *n == 6)
        .map(|(x, y, _)| (*x, *y))
        .collect()
}

#[test]
fn a_generated_legend_is_laid_out_in_the_styled_font() {
    let world = world(MANIFEST, MAIN, SHEET);
    let small = legend_texts(&world);
    assert_eq!(small.len(), 2, "{small:?}");
    // One entry above the other, the texts aligned.
    assert!((small[0].0 - small[1].0).abs() < 0.01, "{small:?}");
    assert!(small[1].1 > small[0].1, "{small:?}");
    // A larger font in the stylesheet spaces the entries further apart,
    // with no change to what the generator draws.
    let sheet = format!("{SHEET}diagram group label {{ font-size: 24pt; }}\n");
    let large = legend_texts(&self::world(MANIFEST, MAIN, &sheet));
    assert_eq!(large.len(), 2, "{large:?}");
    assert!(
        large[1].1 - large[0].1 > small[1].1 - small[0].1 + 8.0,
        "{small:?} {large:?}"
    );
}
