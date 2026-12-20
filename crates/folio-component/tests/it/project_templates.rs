//! The project-template extension point (SPEC §3.2, §12.1, D-1564-1): the
//! projects a component offers to start from, each named once among every
//! registered component's and never as the core's, its manifest first,
//! pinning the compiler and declaring the component, its paths a
//! project's.

use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, Name, ProjectTemplateDecl, Registry,
    Target,
};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"{compiler}\"\n\n[components]\nquiz = {}\n";

/// A component named `name` that offers the templates a test gives.
struct Quiz(&'static str, Vec<ProjectTemplateDecl>);

impl Component for Quiz {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new(self.0).unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.project_templates = self.1.iter().cloned().collect();
        declarations
    }
}

fn template(name: &str) -> ProjectTemplateDecl {
    ProjectTemplateDecl::new(Name::new(name).unwrap(), "a quiz")
        .with_file("folio.toml", MANIFEST)
        .with_file("main.fol", "Text.\n")
}

fn errors(registry: &mut Registry, component: Quiz) -> Vec<String> {
    match registry.register(component) {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.to_string()).collect(),
    }
}

#[test]
fn a_template_registers() {
    let mut registry = Registry::new();
    registry
        .register(Quiz("quiz", vec![template("quiz")]))
        .unwrap();
    let quiz = registry.get("quiz").unwrap();
    assert_eq!(quiz.declarations.project_templates[0].name.as_str(), "quiz");
}

#[test]
fn templates_are_checked() {
    let mut registry = Registry::new();
    let bad = vec![
        template("quiz"),
        template("quiz"),
        template("notes"),
        ProjectTemplateDecl::new(Name::new("loose").unwrap(), "no manifest")
            .with_file("main.fol", ""),
        ProjectTemplateDecl::new(Name::new("unpinned").unwrap(), "a quiz")
            .with_file("folio.toml", "[project]\ncompiler = \"1.0.0\"\n"),
        template("paths")
            .with_file("../out.fol", "")
            .with_file("/abs.fol", "")
            .with_file("a\\b.fol", "")
            .with_file("main.fol", ""),
    ];
    let found = errors(&mut registry, Quiz("quiz", bad));
    let has = |text: &str| found.iter().any(|e| e.contains(text));
    assert!(
        has("project template `quiz` is declared twice"),
        "{found:?}"
    );
    assert!(
        has("`notes` has the name of one of the core's own"),
        "{found:?}"
    );
    assert!(has("`loose` does not start with its manifest"), "{found:?}");
    assert!(
        has("`unpinned`: its manifest does not pin the compiler"),
        "{found:?}"
    );
    assert!(
        has("`unpinned`: its manifest does not declare the component as `quiz = {}`"),
        "{found:?}"
    );
    for path in ["../out.fol", "/abs.fol", "a\\b.fol"] {
        assert!(has(&format!("has the file `{path}`: a path")), "{found:?}");
    }
    assert!(has("has the file `main.fol` twice"), "{found:?}");
    assert_eq!(found.len(), 9, "{found:?}");
}

#[test]
fn a_name_is_offered_by_one_component() {
    let mut registry = Registry::new();
    registry
        .register(Quiz("quiz", vec![template("quiz")]))
        .unwrap();
    let found = errors(&mut registry, Quiz("other", vec![template("quiz")]));
    assert!(
        found
            .iter()
            .any(|e| e.contains("`quiz` is already offered by component `quiz`")),
        "{found:?}"
    );
}
