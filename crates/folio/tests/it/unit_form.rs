//! Units with a solidus (SPEC §8.1, §13.8, D-1647-1): `unit-form:
//! solidus` writes the same `qty(2.0, "m s^-2")` as `m/s²`, in text and in
//! formulas, a linear fraction in Office Math, while `power`, the initial
//! value, keeps `m s⁻²`. The choice follows the stylesheets, so one source
//! gives both forms in two variants.

use std::io::{Cursor, Read};

use folio::eval::{Content, Node, Value};
use folio::{Name, Target, World};

const MANIFEST: &str = "\
[components]
units = {}

[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
styles = [\"main.fsty\"]

[variants.ial]
targets = [\"pdf\", \"docx\", \"pptx\"]

[variants.gcse]
targets = [\"pdf\", \"docx\", \"pptx\"]
";

const SHEET: &str = "@variant gcse { doc { unit-form: solidus; } }\n";

const MAIN: &str = "\
The ball falls at #qty(2.0, \"m s^-2\"), and water holds #qty(4200, \"J kg^-1 K^-1\").

Its density is $rho = qty(1000, \"kg m^-3\")$, at #qty(50, \"s^-1\") and #unit(\"m^2\").
";

fn world(main: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    world
}

fn variant(name: &str) -> Name {
    Name::new(name).unwrap()
}

/// The plain text of each maths call of the selected document, in order,
/// with plain spaces, and whether any call left is still a choice of
/// forms or holds a linear fraction.
fn calls(world: &World, name: &str) -> (Vec<String>, bool, bool) {
    fn walk_row(row: &folio_math::Row, out: &mut Vec<String>, forms: &mut bool, linear: &mut bool) {
        for node in row.nodes() {
            match node {
                folio_math::Node::Call(call) => {
                    *forms |= !call.forms.is_empty();
                    *linear |= call
                        .body
                        .nodes()
                        .iter()
                        .any(|n| matches!(n, folio_math::Node::Frac(frac) if frac.linear));
                    let format = folio_math::number::NumberFormat::POINT;
                    let text = call.plain_text(&format).unwrap_or_default();
                    out.push(text.as_str().replace(['\u{202f}', '\u{a0}'], " "));
                }
                _ => {}
            }
        }
    }
    fn walk(content: &Content, out: &mut Vec<String>, forms: &mut bool, linear: &mut bool) {
        for node in content.nodes() {
            let Node::Element(element) = node else {
                continue;
            };
            if element.name.to_string() == "math"
                && let Some(Value::Math(formula)) = element.field("tree")
            {
                for line in formula.lines() {
                    walk_row(&line.row, out, forms, linear);
                }
            }
            for (_, value) in element.fields.iter() {
                if let Value::Content(inner) = value {
                    walk(inner, out, forms, linear);
                }
            }
        }
    }
    let document = folio::select(world, Target::Pdf, Some(&variant(name)))
        .unwrap()
        .unwrap();
    let (mut out, mut forms, mut linear) = (Vec::new(), false, false);
    for (_, value) in document.root.fields.iter() {
        if let Value::Content(content) = value {
            walk(content, &mut out, &mut forms, &mut linear);
        }
    }
    (out, forms, linear)
}

#[test]
fn the_solidus_form_follows_the_stylesheet() {
    let world = world(MAIN);
    let (ial, forms, linear) = calls(&world, "ial");
    assert!(!forms && !linear, "{ial:?}");
    assert_eq!(
        ial,
        [
            "2.0 m s⁻²",
            "4200 J kg⁻¹ K⁻¹",
            "1000 kg m⁻³",
            "50 s⁻¹",
            "m²"
        ]
    );
    let (gcse, forms, linear) = calls(&world, "gcse");
    assert!(!forms && linear, "{gcse:?}");
    // Several factors after the solidus are in parentheses; a unit with
    // no factor of either sign keeps its powers.
    assert_eq!(
        gcse,
        ["2.0 m/s²", "4200 J/(kg K)", "1000 kg/m³", "50 s⁻¹", "m²"]
    );
    let compiled = folio::compile(&world, Target::Pdf, Some(&variant("gcse"))).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
}

/// The parts of an Office build, by name.
fn parts(world: &World, target: Target, name: &str) -> Vec<(String, String)> {
    let compiled = folio::compile(world, target, Some(&variant(name))).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let bytes = compiled.output.expect("an Office build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect()
}

/// Word writes a lone quantity as text with a solidus, and a formula's
/// quantity as a linear fraction in Office Math.
#[test]
fn word_writes_text_and_linear_fractions() {
    let world = world(MAIN);
    let document = |name: &str| {
        parts(&world, Target::Docx, name)
            .into_iter()
            .find(|(n, _)| n == "word/document.xml")
            .unwrap()
            .1
    };
    let gcse = document("gcse");
    assert!(gcse.contains("m/s"), "{gcse}");
    assert!(gcse.contains("<m:type m:val=\"lin\"/>"), "{gcse}");
    let ial = document("ial");
    assert!(!ial.contains("m/s"), "{ial}");
    assert!(!ial.contains("m:val=\"lin\""), "{ial}");
}

/// PowerPoint writes the formula's quantity as a linear fraction too.
#[test]
fn powerpoint_writes_linear_fractions() {
    let world =
        world("#slide[= Density\n\n$rho = qty(1000, \"kg m^-3\")$ and #qty(2.0, \"m s^-2\").]\n");
    let slides = |name: &str| {
        parts(&world, Target::Pptx, name)
            .into_iter()
            .filter(|(n, _)| n.starts_with("ppt/slides/slide"))
            .map(|(_, xml)| xml)
            .collect::<String>()
    };
    let gcse = slides("gcse");
    assert!(gcse.contains("<m:type m:val=\"lin\"/>"), "{gcse}");
    assert!(gcse.contains("m/s"), "{gcse}");
    let ial = slides("ial");
    assert!(!ial.contains("m:val=\"lin\""), "{ial}");
}

/// The text of a fragment's glyph runs, in drawing order.
fn runs_text(fragment: &folio_component::Fragment, out: &mut String) {
    for (_, item) in &fragment.items {
        match item {
            folio::FragmentItem::Group(group) => runs_text(group, out),
            folio::FragmentItem::Text(run) => out.push_str(&run.text),
            _ => {}
        }
    }
}

#[test]
fn a_sliders_unit_follows_the_form_on_a_live_slide() {
    // A slider's caption writes its unit as `qty` does, in the form its
    // text's `unit-form` chooses, at its defaults and at a value painted
    // live.
    let manifest = "\
[components]
units = {}
inputs = {}

[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
styles = [\"main.fsty\"]

[variants.ial]
targets = [\"live\"]

[variants.gcse]
targets = [\"live\"]
";
    let mut world = World::builder().build(manifest, None).unwrap();
    world
        .set_source(
            "main.fol",
            "#slide[\n  #slider(\"speed\", label: [Speed], min: 10, max: 80, value: 45, unit: \"m s^-1\")\n]\n",
        )
        .unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    let painted = |name: &str| {
        let name = variant(name);
        let mut presentation = folio::live::Presentation::new(&world, Some(&name))
            .unwrap()
            .unwrap();
        presentation.prepare_all(&world).unwrap();
        let dynamics =
            folio::live::Dynamics::new(&world, Some(&name), |i| Ok(presentation.slide(i).cloned()))
                .unwrap();
        let slide = presentation.slide(0).unwrap();
        let page = &slide.at(0).pages[0];
        let mut before = String::new();
        runs_text(&page.fragment, &mut before);
        let view = folio_component::View::new().value(
            folio_component::Name::new("value").unwrap(),
            folio_component::Value::Number(30.0.into()),
        );
        let after = dynamics
            .paint(&world, page, 0, 0, |_| Some(view.clone()))
            .unwrap()
            .expect("a painted page");
        let mut text = String::new();
        runs_text(&after.fragment, &mut text);
        (before, text)
    };
    // Runs are joined without their spaces: `45ms−1` is `45 m s⁻¹`.
    let (before, after) = painted("ial");
    assert!(before.contains("45ms−1"), "{before}");
    assert!(after.contains("30ms−1"), "{after}");
    let (before, after) = painted("gcse");
    assert!(
        before.contains("45m/s") && !before.contains('−'),
        "{before}"
    );
    assert!(after.contains("30m/s") && !after.contains('−'), "{after}");
}
