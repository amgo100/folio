//! The exam written as a package (#1588) against the native exam
//! component it is to replace: every build of every corpus project that
//! uses the exam gives the same bytes and the same diagnostics with either.

use std::path::{Path, PathBuf};

use folio::loader::Loader;
use folio::{World, WorldBuilder};
use folio_component::Registry;

/// The first-party components without the native exam.
pub(crate) fn without_native_exam() -> Registry {
    let first_party = WorldBuilder::first_party();
    let mut registry = Registry::new();
    registry
        .register(folio_component_plot::Plot::new())
        .unwrap();
    registry
        .register(folio_component_timer::Timer::new())
        .unwrap();
    registry
        .register(folio_component_inputs::Inputs::new())
        .unwrap();
    registry
        .register(folio_component_multicol::Multicol::new())
        .unwrap();
    registry
        .register(folio_component_physics::Physics::new())
        .unwrap();
    registry
        .register(folio_component_citations::Citations::new())
        .unwrap();
    registry
        .register(folio_component_units::Units::new())
        .unwrap();
    // The same components as the first-party ones, the exam aside.
    let names = |r: &Registry| -> Vec<String> {
        r.components()
            .map(|c| c.name().as_str().to_owned())
            .filter(|n| n != "exam")
            .collect()
    };
    assert_eq!(names(&registry), names(&first_party));
    registry
}

fn load(dir: &Path, builder: WorldBuilder) -> World {
    let mut loader = Loader::new(dir).unwrap();
    let mut world = loader.world(builder).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world
}

/// Every build's output and diagnostics, by build.
pub(crate) fn builds(world: &World) -> Vec<(String, Option<Vec<u8>>, Vec<String>)> {
    folio::compile_all(world)
        .into_iter()
        .map(|output| {
            let key = format!(
                "{:?} {:?} {:?}",
                output.variant, output.version, output.target
            );
            let compiled = output.result.unwrap();
            let mut diagnostics: Vec<String> = compiled
                .diagnostics
                .iter()
                .map(|d| format!("{:?} {:?} {}", d.severity, d.code, d.message))
                .collect();
            diagnostics.sort();
            (key, compiled.output.map(|b| b.to_vec()), diagnostics)
        })
        .collect()
}

pub(crate) fn compare(project: &str) {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(project);
    let native = load(&dir, World::builder());
    let package = load(
        &dir,
        World::builder()
            .components(without_native_exam())
            .bundled_packages([folio::bundled::EXAM]),
    );
    let (native, package) = (builds(&native), builds(&package));
    assert_eq!(native.len(), package.len());
    for ((key, native_out, native_diags), (_, package_out, package_diags)) in
        native.iter().zip(&package)
    {
        assert_eq!(
            native_diags, package_diags,
            "{project}: diagnostics of {key}"
        );
        assert!(
            native_out == package_out,
            "{project}: the output of {key} differs"
        );
    }
}

#[test]
fn the_acceptance_exam_is_the_same_with_the_package() {
    compare("acceptance");
}

#[test]
fn the_paper_is_the_same_with_the_package() {
    compare("paper");
}

#[test]
fn the_gaps_project_is_the_same_with_the_package() {
    compare("gaps");
}

#[test]
fn the_strict_project_is_the_same_with_the_package() {
    compare("strict");
}

/// A world of `main` with the native exam or the package.
pub(crate) fn world(package: bool, lang: &str, main: &str, style: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"main.fsty\"]\n\n[components]\nexam = {{}}\n\n\
         [variants.exam]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n\
         [variants.markscheme]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n\n\
         [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n"
    );
    let builder = match package {
        false => World::builder(),
        true => World::builder()
            .components(without_native_exam())
            .bundled_packages([folio::bundled::EXAM]),
    };
    let mut world = builder.build(&manifest, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("main.fsty", style).unwrap();
    world
}

/// Every diagnostic in full: its message, hints and related places, with
/// where each is.
pub(crate) fn full(world: &World) -> Vec<(String, Option<Vec<u8>>, Vec<String>)> {
    let snapshot = world.snapshot();
    builds(world)
        .into_iter()
        .zip(folio::compile_all(world))
        .map(|((key, out, _), output)| {
            let mut diagnostics: Vec<String> = output
                .result
                .unwrap()
                .diagnostics
                .iter()
                .map(|d| without_file_ids(&format!("{:?}", folio::diag::resolve(&snapshot, d))))
                .collect();
            diagnostics.sort();
            (key, out, diagnostics)
        })
        .collect()
}

pub(crate) const LINTED: &str = "\
#question(marks: 5)[
  A ball is thrown. Total: #exam.total-marks().
  #part(marks: 2)[Find its speed. #answer(lines: 0)[]]
  #part(marks: 1.5)[Find its height. #answer(lines: 50)[#mark(\"M1\") 2 m]]
  #part[Find its range. #answer(lines: 3)[]]
]

#question[
  #part(marks: 0.1)[A.]
  #part(marks: 0.2)[B.]
]

#question(marks: 5)[
  #part(marks: 1)[Same. #answer(lines: 2)[]]
  #part(marks: 1)[Same. #answer(lines: 2)[]]
]

#question(marks: 6)[
  #part(marks: 2)[#part(marks: 1)[Inner.] #part(marks: 1)[Inner.]]
  #part(marks: 1)[Outer.]
]

#question(marks: 3)[
  #part(marks: 1e308 * 10 - 1e308 * 10)[Not a number.]
  #part(marks: 1)[One.]
]

#question[
  #part(marks: 9223372036854775807)[Huge.]
  #part(marks: 9223372036854775807)[Huge.]
]

#question(marks: 1)[One mark. #markscheme-note[Accept either.]]

#lorem
";

pub(crate) const FURNISHED: &str = "\
page { page-size: A5; sides: two; }
page footer { content: turn-over() \" \" continuation-note(); }
";

#[test]
fn lints_totals_and_furniture_are_the_same_with_the_package() {
    let long = (1..40)
        .map(|n| format!("Line {n} of a long question."))
        .collect::<Vec<_>>()
        .join("\n\n");
    let main = LINTED.replace("#lorem", &format!("#question(marks: 2)[{long}]"));
    for lang in ["en", "pl"] {
        let native = full(&world(false, lang, &main, FURNISHED));
        let package = full(&world(true, lang, &main, FURNISHED));
        assert_eq!(native.len(), package.len());
        for (n, p) in native.iter().zip(&package) {
            assert_eq!(n.2, p.2, "{lang}: diagnostics of {}", n.0);
            assert!(n.1 == p.1, "{lang}: the output of {} differs", n.0);
        }
        // The lints fired.
        let all: Vec<&String> = native.iter().flat_map(|b| &b.2).collect();
        assert!(all.iter().any(|d| d.contains("marks-sum")), "{all:?}");
        assert!(all.iter().any(|d| d.contains("answer-lines")), "{all:?}");
    }
}

/// Marks past what a float holds: the native exam's sums are infinite, which
/// a script's are never, so the package keeps them at the largest float and
/// still warns, with no error.
#[test]
fn the_package_warns_of_marks_past_the_largest_float() {
    let main = "\
#question(marks: 2)[
  #part(marks: 1e308)[One.]
  #part(marks: 1e308)[Two.]
]

#question(marks: 1)[
  #part(marks: -1e308)[One.]
  #part(marks: 1e308)[Two.]
]
";
    let all: Vec<String> = full(&world(true, "en", main, FURNISHED))
        .into_iter()
        .flat_map(|b| b.2)
        .collect();
    assert!(all.iter().all(|d| !d.contains("error")), "{all:?}");
    assert!(
        all.iter().filter(|d| d.contains("exam.marks-sum")).count() >= 2,
        "{all:?}"
    );
}

#[test]
fn the_package_declares_what_the_native_exam_does() {
    let native = World::builder()
        .build(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
             [components]\nexam = {}\n",
            None,
        )
        .unwrap();
    let package = world(true, "en", "", "");
    let info = |world: &World| {
        let listed = folio::loader::components(world);
        let exam = listed.into_iter().find(|c| c.name == "exam").unwrap();
        (
            exam.namespace,
            exam.elements,
            exam.properties,
            exam.formatting,
        )
    };
    assert_eq!(info(&native), info(&package));
    // The insert menu and the inspector's forms.
    let menu = |world: &World| format!("{:?}", folio::affordance::insert_menu(world, "en"));
    assert_eq!(menu(&native), menu(&package));
}

/// A resolved diagnostic's text without the file ids, which differ between
/// worlds that read the same files in another order; paths and bytes stay.
pub(crate) fn without_file_ids(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("FileId(") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        rest = &tail[tail.find(')').map_or(tail.len(), |end| end + 1)..];
    }
    out.push_str(rest);
    out
}

/// The package's project template is the native component's, file for file,
/// and the package carries each of its files.
#[test]
fn the_package_offers_the_native_exam_template() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let native = root.join("../folio-component-exam/templates/exam");
    for file in ["folio.toml", "main.fol", "styles/exam.fsty"] {
        let ours = std::fs::read(root.join("packages/exam/template").join(file)).unwrap();
        assert_eq!(ours, std::fs::read(native.join(file)).unwrap(), "{file}");
        let bundled = folio::bundled::EXAM
            .files
            .iter()
            .find(|(path, _)| *path == format!("template/{file}"))
            .map(|(_, bytes)| *bytes);
        assert_eq!(bundled, Some(ours.as_slice()), "{file}");
    }
}
