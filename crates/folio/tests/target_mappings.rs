//! Target mappings and the fallback chain (SPEC §3.2, §3.5): a component
//! that maps none of its elements to PPTX still builds for PPTX, each of its
//! elements falling back to a generic mapping, or to a placeholder, with a
//! warning once per element.

use ecow::EcoVec;
use folio::{Name, Registry, Severity, Target, World};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, Fallback, FieldDecl, FieldType, MappingDecl, TemplateDecl,
};

const MANIFEST: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"

[variants.slides]
targets = [\"pdf\", \"docx\", \"pptx\"]

[components]
widgets = { version = \"0.0.0\" }
";

const MAIN: &str = "\
#widgets.card[A ball is thrown upwards.]

#widgets.card[It falls back.]

#widgets.card[#rule card { color: #d62728; }]

#widgets.card[#widgets.chart[]]

#widgets.boxed[Take $g = 9.81$.]

#widgets.chart[The path of the ball.]

#widgets.native[Mapped by the component.]

A stamp: #widgets.stamp(code: \"A1\"), and a #widgets.tag[tagged] word.
";

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component that maps only `native` to PPTX, and its other elements
/// to DOCX at most.
struct Widgets;

impl Component for Widgets {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("widgets").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf, Target::Docx],
        )
    }

    fn declarations(&self) -> Declarations {
        let block = |n: &str| {
            let mut element = ElementSchema::new(name(n), ElementKind::Block);
            element.body = Body::Content(ContentKind::Blocks);
            element
        };
        let mut stamp = ElementSchema::new(name("stamp"), ElementKind::Inline);
        stamp.fields = EcoVec::from([FieldDecl::required(name("code"), FieldType::Str)]);
        let mut tag = ElementSchema::new(name("tag"), ElementKind::Inline);
        tag.body = Body::Content(ContentKind::Inline);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([
            block("card"),
            block("boxed"),
            block("chart"),
            block("native"),
            stamp,
            tag,
        ]);
        declarations.templates = EcoVec::from([TemplateDecl::new(
            name("boxed"),
            "header: strong(\"Hint\"); body: slot();",
        )]);
        declarations.mappings = EcoVec::from([
            MappingDecl::new(name("chart"), []).with_fallback(Fallback::Picture),
            MappingDecl::new(name("native"), [Target::Pptx]),
        ]);
        declarations
    }
}

fn world() -> World {
    let mut registry = Registry::new();
    registry.register(Widgets).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world
}

/// The warnings of a build about target mappings, as `code: message`.
fn mapping_warnings(world: &World, target: Target) -> Vec<String> {
    let compiled = folio::compile(world, target, Some(&name("slides"))).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    compiled
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref().is_some_and(|c| c.starts_with("mapping-")))
        .inspect(|d| assert_eq!(d.severity, Severity::Warning))
        .map(|d| format!("{}: {}", d.code.as_deref().unwrap(), d.message))
        .collect()
}

#[test]
fn elements_without_a_pptx_mapping_fall_back_with_a_warning() {
    let world = world();
    assert_eq!(
        mapping_warnings(&world, Target::Pptx),
        [
            "mapping-fallback: `widgets.card` has no PPTX mapping of its own: exported as its \
             text",
            "mapping-placeholder: `widgets.card` has no PPTX mapping of its own: a placeholder \
             stands in its place, as it holds nothing to show",
            "mapping-fallback: `widgets.chart` has no PPTX mapping of its own: exported as a \
             picture",
            "mapping-fallback: `widgets.boxed` has no PPTX mapping of its own: exported as its \
             render template exports",
            "mapping-placeholder: `widgets.stamp` has no PPTX mapping of its own: a placeholder \
             stands in its place, as it holds nothing to show",
            "mapping-fallback: `widgets.tag` has no PPTX mapping of its own: exported as its text",
        ]
    );
}

#[test]
fn mapped_targets_and_laid_out_targets_do_not_fall_back() {
    let world = world();
    // DOCX: the manifest's targets map every element but `chart` and
    // `native`, whose declarations name their own.
    assert_eq!(
        mapping_warnings(&world, Target::Docx),
        [
            "mapping-fallback: `widgets.chart` has no DOCX mapping of its own: exported as a \
             picture",
            "mapping-fallback: `widgets.native` has no DOCX mapping of its own: exported as its \
             text",
        ]
    );
    // PDF lays every element out.
    assert_eq!(mapping_warnings(&world, Target::Pdf), Vec::<String>::new());
}

/// The exam component maps nothing to Office yet, and builds for PPTX with
/// its elements exported as their templates or their text: its aggregate
/// as its value's text, and answers that the paper shows as answer space
/// as that space, with no fallback.
#[test]
fn the_exam_component_falls_back_on_pptx() {
    let manifest = MANIFEST.replace("widgets = { version = \"0.0.0\" }", "");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#question(marks: 2)[A ball falls.\n\n#answer(lines: 2)[$v = 4$]]\n\n\
             Total: #exam.total-marks()\n",
        )
        .unwrap();
    let warnings = mapping_warnings(&world, Target::Pptx);
    let about = |element: &str| {
        warnings
            .iter()
            .filter(|w| w.contains(&format!("`exam.{element}`")))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(about("question").len(), 1, "{warnings:?}");
    assert_eq!(about("answer"), Vec::<String>::new());
    assert_eq!(
        about("total-marks"),
        [
            "mapping-fallback: `exam.total-marks` has no PPTX mapping of its own: exported as \
             its text"
        ]
    );
}

/// A project's own elements have no mapping of their own, and fall back
/// without a warning.
#[test]
fn project_elements_fall_back_quietly() {
    let manifest = MANIFEST.replace("widgets = { version = \"0.0.0\" }", "");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#element callout() { kind: block }\n\n#callout[Mind the units.]\n",
        )
        .unwrap();
    assert_eq!(mapping_warnings(&world, Target::Pptx), Vec::<String>::new());
}
