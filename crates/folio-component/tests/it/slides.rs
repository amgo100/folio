//! The slide-element extension point (SPEC §3.2, §11.3, D-1314-1): the
//! elements whose instances start a slide in a deck build, each declared
//! once, a block of the component, and no dynamic element or input scope.

use ecow::EcoVec;
use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, ElementKind, ElementSchema, Name,
    Registry, SlideDecl, Target,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component of questions, whose declarations a test sets.
struct Quiz(Declarations);

impl Component for Quiz {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("quiz").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        self.0.clone()
    }
}

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.elements = EcoVec::from([
        ElementSchema::new(name("question"), ElementKind::Block),
        ElementSchema::new(name("hint"), ElementKind::Inline),
        ElementSchema::new(name("dial"), ElementKind::Block),
    ]);
    declarations.slides = EcoVec::from([SlideDecl::new(name("question"))]);
    declarations
}

fn errors(declarations: Declarations) -> Vec<String> {
    match Registry::new().register(Quiz(declarations)) {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.to_string()).collect(),
    }
}

#[test]
fn slide_elements_register() {
    let mut registry = Registry::new();
    registry.register(Quiz(declarations())).unwrap();
    let quiz = registry.get("quiz").unwrap();
    assert!(quiz.starts_slide("question"));
    assert!(!quiz.starts_slide("hint"));
    assert!(!quiz.starts_slide("nowhere"));
}

#[test]
fn slide_elements_are_checked() {
    let mut d = declarations();
    d.slides.push(SlideDecl::new(name("question")));
    d.slides.push(SlideDecl::new(name("ghost")));
    d.slides.push(SlideDecl::new(name("hint")));
    let found = errors(d);
    let has = |text: &str| found.iter().any(|e| e.contains(text));
    assert!(
        has("`question` is declared a slide element twice"),
        "{found:?}"
    );
    assert!(has(
        "`ghost` is declared a slide element, but it is not an element"
    ));
    assert!(has(
        "`hint` is declared a slide element, but it is not a block"
    ));
    assert_eq!(found.len(), 3, "{found:?}");
}

#[test]
fn a_slide_element_is_no_input_scope() {
    let mut d = declarations();
    d.input_scopes = EcoVec::from([name("dial")]);
    d.slides.push(SlideDecl::new(name("dial")));
    let found = errors(d);
    assert!(
        found
            .iter()
            .any(|e| e.contains("`dial` is declared a slide element and a dynamic element")),
        "{found:?}"
    );
}
