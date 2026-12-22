//! First-party components the compiler carries as packages (SPEC §3.4,
//! decision D-1588-1): a project declares one without a source and uses it
//! as a native one, its files are the world's own, and nothing locks it.

use folio::bundled::BundledPackage;
use folio::style::NodeName;
use folio::{Diagnostic, Target, World, WorldError};
use folio_component::Registry;

const PACKAGE: &str = "\
[package]
name = \"exam\"
version = \"0.0.0\"
folio-component = \"1\"
edition = \"2027\"
style = \"exam.fsty\"
";

const LIB: &str = "\
#element question(marks: number = none) {
  kind: block
  counter: auto
  ref-key: \"question\"
  words: (en: \"Question\", pl: \"zad.\")
}
";

const SHEET: &str = "question { numbering: \"1\"; }\n";

/// A first-party `exam` carried as a package, in a world with no native
/// components, so that nothing stands for it.
const EXAM: BundledPackage = BundledPackage {
    name: "exam",
    elements: &["question"],
    files: &[
        ("folio-package.toml", PACKAGE.as_bytes()),
        ("lib.fol", LIB.as_bytes()),
        ("exam.fsty", SHEET.as_bytes()),
    ],
};

const MAIN: &str = "#question(marks: 2)[What is a newton?] <q:newton>\n\nSee @q:newton.\n";

fn manifest(components: &str) -> String {
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\n\n[components]\n{components}"
    )
}

fn world(components: &str) -> World {
    let mut world = World::builder()
        .components(Registry::new())
        .bundled_packages([EXAM])
        .build(&manifest(components), None)
        .unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world
}

fn compile(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| !d.message.contains("not laid out") && !d.message.contains("not implemented"))
        .cloned()
        .collect()
}

#[test]
fn a_declared_bundled_package_is_used_without_a_lock() {
    let mut world = world("exam = {}\n");
    world.set_mode(folio::BuildMode::Ci);
    assert_eq!(compile(&world), Vec::new());
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let questions = styled
        .nodes()
        .into_iter()
        .filter(|n| match &n.name {
            NodeName::Element(q) => {
                q.name.as_str() == "question"
                    && q.namespace.as_ref().is_some_and(|n| n.as_str() == "exam")
            }
            _ => false,
        })
        .count();
    assert_eq!(questions, 1);
    // Listed as a first-party component, which nothing locks.
    let listed = folio::loader::components(&world);
    let exam = listed.iter().find(|c| c.name == "exam").unwrap();
    assert_eq!(exam.kind, "first-party");
    assert!(exam.declared);
    assert!(folio::loader::package_pins(&world).0.is_empty());
}

#[test]
fn an_undeclared_bundled_package_says_to_declare_it() {
    let world = world("");
    let undeclared: Vec<Diagnostic> = compile(&world)
        .into_iter()
        .filter(|d| d.code.as_deref() == Some("component-undeclared"))
        .collect();
    assert!(!undeclared.is_empty(), "{:?}", compile(&world));
    assert!(undeclared[0].message.contains("exam"), "{undeclared:?}");
    assert!(!undeclared[0].fixes.is_empty());
}

/// A bundled `exam` that cannot be read as a package: its manifest names a
/// stylesheet it lacks.
const BROKEN: BundledPackage = BundledPackage {
    name: "exam",
    elements: &["question"],
    files: &[
        (
            "folio-package.toml",
            b"[package]\nname = \"exam\"\nversion = \"0.0.0\"\nfolio-component = \"1\"\n\
              edition = \"2027\"\nstyle = \"missing.fsty\"\n\n\
              [properties.marks-colour]\ntype = \"color\"\ninitial = \"#000000\"\n\n\
              [furniture.turn-over]\nfunction = \"turn-over\"\n\n\
              [aggregates.total-marks]\nfunction = \"total-marks\"\n",
        ),
        ("lib.fol", LIB.as_bytes()),
    ],
};

#[test]
fn an_undeclared_bundled_package_gives_its_names_without_being_read() {
    // #1624: a project that does not declare the package reads only its
    // names, so the package's own errors do not reach the build, and each
    // kind of name still says to declare it.
    let mut world = World::builder()
        .components(Registry::new())
        .bundled_packages([BROKEN])
        .build(
            &manifest("").replace(
                "lang = \"en\"\n",
                "lang = \"en\"\nstyles = [\"main.fsty\"]\n",
            ),
            None,
        )
        .unwrap();
    world
        .set_source("main.fol", &format!("{MAIN}\nTotal: #total-marks()\n"))
        .unwrap();
    world
        .set_source(
            "main.fsty",
            "question { marks-colour: #ff0000; }\npage footer { content: turn-over(); }\n",
        )
        .unwrap();
    let diagnostics = compile(&world);
    assert!(
        !diagnostics
            .iter()
            .any(|d| d.message.contains("missing.fsty")),
        "{diagnostics:?}"
    );
    let undeclared: Vec<&str> = diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("component-undeclared"))
        .map(|d| d.message.as_str())
        .collect();
    for name in [
        "`question`",
        "`total-marks`",
        "`marks-colour`",
        "`turn-over()`",
    ] {
        assert!(
            undeclared
                .iter()
                .any(|m| m.contains(name) && m.contains("`exam`")),
            "{name}: {diagnostics:?}"
        );
    }
    // Declared, it is read, and its error is reported.
    let mut world = World::builder()
        .components(Registry::new())
        .bundled_packages([BROKEN])
        .build(&manifest("exam = {}\n"), None)
        .unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    let diagnostics = compile(&world);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("missing.fsty")),
        "{diagnostics:?}"
    );
}

#[test]
fn nothing_changes_a_bundled_package_s_files() {
    let mut world = world("exam = {}\n");
    assert!(world.is_bundled("@exam/lib.fol"));
    assert!(!world.is_bundled("@examination/lib.fol"));
    assert!(matches!(
        world.set_source("@exam/lib.fol", "#let x = 1\n"),
        Err(WorldError::Bundled(_))
    ));
    assert!(matches!(
        world.set_source("@exam/other.fol", ""),
        Err(WorldError::Bundled(_))
    ));
    assert!(matches!(
        world.set_file("@exam/folio-package.toml", b"".to_vec()),
        Err(WorldError::Bundled(_))
    ));
    assert!(matches!(
        world.edit_source("@exam/lib.fol", 0..0, "x"),
        Err(WorldError::Bundled(_))
    ));
    assert!(!world.remove_source("@exam/lib.fol"));
    assert!(!world.remove_file("@exam/folio-package.toml"));
    assert!(folio::served::serve(&mut world, "exam", [("lib.fol".into(), b"".to_vec())]).is_err());
    assert_eq!(world.source("@exam/lib.fol").unwrap().text(), LIB);
    assert_eq!(compile(&world), Vec::new());
    // A portable copy leaves them out: they come with the compiler.
    let copy = folio::portable::export(&world);
    let files = copy.portable.files();
    assert!(
        files.keys().all(|p| !p.starts_with("@exam")),
        "{:?}",
        files.keys()
    );
}

#[test]
fn a_native_component_stands_for_a_bundled_package_of_its_name() {
    // The default registry has a native `exam`.
    let mut world = World::builder()
        .bundled_packages([EXAM])
        .build(&manifest("exam = {}\n"), None)
        .unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    assert_eq!(compile(&world), Vec::new());
    let listed = folio::loader::components(&world);
    assert_eq!(listed.iter().filter(|c| c.name == "exam").count(), 1);
}

#[test]
fn a_load_keeps_the_bundled_files_and_leaves_out_the_project_s_own_there() {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("folio.toml", &manifest("exam = {}\n"));
    write("main.fol", MAIN);
    write("@exam/lib.fol", "#let broken = (\n");
    write("@exam/extra.fol", "");
    let builder = World::builder()
        .components(Registry::new())
        .bundled_packages([EXAM]);
    let mut loader = folio::loader::Loader::new(dir.path()).unwrap();
    let mut world = loader.world(builder).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].message.contains("`@exam`"), "{warnings:?}");
    assert_eq!(world.source("@exam/lib.fol").unwrap().text(), LIB);
    assert!(world.source("@exam/extra.fol").is_none());
    assert_eq!(compile(&world), Vec::new());
    // A change on disk under the root changes nothing.
    write("@exam/lib.fol", "#let other = 1\n");
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    assert_eq!(world.source("@exam/lib.fol").unwrap().text(), LIB);
}

#[test]
fn a_first_party_name_is_no_package_s_scope() {
    let errors = World::new(&manifest("\"@exam/house\" = { path = \"house\" }\n")).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.to_string().contains("`@exam` is reserved")),
        "{errors:?}"
    );
}

#[test]
fn a_project_cannot_import_a_bundled_package_s_files() {
    let mut world = world("");
    world
        .set_source("main.fol", "#import \"@exam/lib.fol\"\n\n#question[A]\n")
        .unwrap();
    let diagnostics = compile(&world);
    // The import fails, and the package's elements are not the project's.
    assert!(
        diagnostics
            .iter()
            .any(|d| d.severity == folio::Severity::Error && d.code.is_none()),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("component-undeclared")),
        "{diagnostics:?}"
    );
    // Nor through a path that does not start with `@`.
    world
        .set_source("dir/main.fol", "#import \"../@exam/lib.fol\"\n")
        .unwrap();
    world
        .set_source("main.fol", "#include \"dir/main.fol\"\n\n#question[A]\n")
        .unwrap();
    let diagnostics = compile(&world);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("component-undeclared")),
        "{diagnostics:?}"
    );
}
