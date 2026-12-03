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
fn the_exam_component_maps_itself_on_pptx() {
    let manifest = MANIFEST.replace("widgets = { version = \"0.0.0\" }", "");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#question(marks: 2)[A ball falls.\n\n#answer(lines: 2)[$v = 4$]]\n\n\
             Total: #exam.total-marks()\n",
        )
        .unwrap();
    // PowerPoint: its own mapping, so no element falls back (SPEC §13.1).
    let warnings = mapping_warnings(&world, Target::Pptx);
    let exam: Vec<_> = warnings.iter().filter(|w| w.contains("`exam.")).collect();
    assert_eq!(exam, Vec::<&String>::new(), "{warnings:?}");
    // Word: none of its own yet, so a question exports as its template does.
    let warnings = mapping_warnings(&world, Target::Docx);
    assert!(
        warnings.iter().any(|w| w.contains("`exam.question`")),
        "{warnings:?}"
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

/// A plot is a drawing: the Office writers export it, the series it holds
/// and the gridlines it draws as one picture, as they export `#draw`'s
/// drawings, so nothing falls back (D-948-1). Another component's element
/// written inside it takes its own chain.
#[test]
fn generated_drawings_map_as_drawings() {
    let manifest = MANIFEST.replace("widgets = { version = \"0.0.0\" }", "");
    let mut world = World::new(&manifest).unwrap();
    let plot = "#plot(x: (0, 4), y: (0, 16), alt: \"A parabola.\")[\n  \
                #series(fn: x => x * x, domain: (0, 4))\n  \
                #only(\"2-\")[#series(fn: x => 2 * x, domain: (0, 4))]\n]\n";
    world.set_source("main.fol", plot).unwrap();
    for target in [Target::Pptx, Target::Docx] {
        assert_eq!(mapping_warnings(&world, target), Vec::<String>::new());
    }
    // The deck shows the plot as a picture with its description.
    let compiled = folio::compile(&world, Target::Pptx, Some(&name("slides"))).unwrap();
    let bytes = compiled.output.expect("a PPTX build writes a file");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut slide = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("ppt/slides/slide1.xml").unwrap(),
        &mut slide,
    )
    .unwrap();
    assert!(slide.contains("<p:pic>"), "{slide}");
    assert!(slide.contains("descr=\"A parabola.\""), "{slide}");

    // The exam component maps nothing to Word: its aggregate inside the
    // plot still falls back there, with its warning.
    let inside = plot.replace("\n]\n", "\n  #exam.total-marks()\n]\n");
    world.set_source("main.fol", &inside).unwrap();
    let warnings = mapping_warnings(&world, Target::Docx);
    assert!(
        warnings.iter().any(|w| w.contains("`exam.total-marks`")),
        "{warnings:?}"
    );
    assert!(
        !warnings.iter().any(|w| w.contains("`plot.")),
        "{warnings:?}"
    );
}
