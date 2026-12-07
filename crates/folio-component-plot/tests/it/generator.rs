//! The graphic-generator extension point (SPEC §3.2) as any component uses
//! it through `folio-component`: a test component whose generator measures
//! text and samples a function, and draws what it found.

use ecow::EcoVec;
use folio::{FragmentItem, Target, World, WorldBuilder};
use folio_component::{
    Abs, Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, FieldDecl, FieldType, GeneratorDecl, Graphic, GraphicCx, GraphicItem, Instance,
    Name, Primitive, Target as ComponentTarget, Value,
};

/// A component with one element, `ruler`, whose generator draws a line as
/// long, in points, as its `text` is wide at 10pt, and a second line
/// through the function its child `ruler-fn` holds, at 0 and 1.
struct Rulers;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

impl Component for Rulers {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("rulers").unwrap(),
            semver::Version::new(0, 0, 0),
            [ComponentTarget::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut ruler = ElementSchema::new(name("ruler"), ElementKind::Block);
        ruler.fields = EcoVec::from([FieldDecl::required(name("text"), FieldType::Str)]);
        ruler.body = Body::Content(ContentKind::Blocks);
        let mut function = ElementSchema::new(name("ruler-fn"), ElementKind::Block);
        function.fields = EcoVec::from([FieldDecl::required(name("fn"), FieldType::Function)]);
        function.body = Body::Content(ContentKind::Blocks);
        let mut out = Declarations::new();
        out.elements = EcoVec::from([ruler, function]);
        out.generators = EcoVec::from([GeneratorDecl::new(name("ruler"))]);
        out
    }

    fn generate(
        &self,
        element: &str,
        instance: &Instance,
        cx: &mut dyn GraphicCx,
    ) -> Option<Graphic> {
        assert_eq!(element, "ruler");
        // Functions are no plain values: the view leaves them out.
        let child = instance.children().next()?;
        assert!(child.field("fn").is_none());
        let Some(Value::Str(text)) = instance.field("text") else {
            return None;
        };
        let size = cx.measure(text, Abs::pt(10.0))?;
        let mut out = Graphic::new();
        out.push(GraphicItem::new(Primitive::Path {
            points: EcoVec::from([(0.0, 0.0), (size.width.to_pt(), 0.0)]),
            closed: false,
            smooth: false,
        }));
        let (a, b) = (cx.sample(0, "fn", 0.0)?, cx.sample(0, "fn", 1.0)?);
        out.push(
            GraphicItem::new(Primitive::Path {
                points: EcoVec::from([(0.0, a), (1.0, b)]),
                closed: false,
                smooth: false,
            })
            .within(0),
        );
        Some(out)
    }
}

/// The width of the first path drawn on the first page, in points.
fn widths(world: &World) -> Vec<f64> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    fn walk(fragment: &folio::Fragment, out: &mut Vec<f64>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Shape { shape, .. } => {
                    let debug = format!("{:?}", shape.path);
                    let xs: Vec<f64> = debug
                        .split("x: ")
                        .skip(1)
                        .map(|rest| rest[..rest.find("pt").unwrap()].parse().unwrap())
                        .collect();
                    let max = xs.iter().copied().fold(f64::MIN, f64::max);
                    let min = xs.iter().copied().fold(f64::MAX, f64::min);
                    out.push(max - min);
                }
                _ => {}
            }
        }
    }
    walk(&pages.pages[0].fragment, &mut out);
    out
}

fn world(text: &str) -> World {
    let mut registry = WorldBuilder::first_party();
    registry.register(Rulers).unwrap();
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
                    [components]\nrulers = { version = \"0.0.0\" }\n";
    let mut world = World::builder()
        .components(registry)
        .build(manifest, None)
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!("#ruler(text: \"{text}\")[#ruler-fn(fn: x => 2 * x + 1)]\n"),
        )
        .unwrap();
    world
}

/// Text is measured in the initial font: twice the text, twice as wide;
/// and the function was sampled.
#[test]
fn a_generator_measures_text_and_samples_functions() {
    let one = world("Hello");
    let diagnostics = folio::compile(&one, Target::Pdf, None).unwrap().diagnostics;
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let two = world("HelloHello");
    // Each drawing is scaled to the width of a generated drawing, 8cm, so
    // the measured line spans it in both; what tells them apart is the
    // function's line, a unit long, which a wider text leaves shorter.
    let (a, b) = (widths(&one), widths(&two));
    assert_eq!(a.len(), 2, "{a:?}");
    assert!((a[0] - b[0]).abs() < 1e-6, "{a:?} {b:?}");
    let ratio = a[1] / b[1];
    assert!((ratio - 2.0).abs() < 0.01, "{a:?} {b:?}");
}
