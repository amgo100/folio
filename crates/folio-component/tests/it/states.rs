//! The States extension point (SPEC §3.2, §3.5): an element's named
//! states, each once, on an element of the component, none named as a
//! pseudo-class of the stylesheet language.

use ecow::EcoVec;
use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, ElementKind, ElementSchema, Name,
    Registry, StateDecl, Target,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component with a lamp, whose declarations a test sets.
struct Lamps(Declarations);

impl Component for Lamps {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("lamps").unwrap(),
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
        ElementSchema::new(name("lamp"), ElementKind::Inline),
        ElementSchema::new(name("switch"), ElementKind::Inline),
    ]);
    declarations.states =
        EcoVec::from([StateDecl::new(name("lamp"), [name("on"), name("blinking")])]);
    declarations
}

fn errors(declarations: Declarations) -> Vec<String> {
    match Registry::new().register(Lamps(declarations)) {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.to_string()).collect(),
    }
}

#[test]
fn states_register() {
    let mut registry = Registry::new();
    registry.register(Lamps(declarations())).unwrap();
    let lamps = registry.get("lamps").unwrap();
    let states: Vec<&str> = lamps.states("lamp").iter().map(Name::as_str).collect();
    assert_eq!(states, ["on", "blinking"]);
    assert!(lamps.states("switch").is_empty());
    assert!(lamps.declarations.states[0].has("blinking"));
    assert!(!lamps.declarations.states[0].has("off"));
}

#[test]
fn states_are_checked() {
    let mut d = declarations();
    d.states.push(StateDecl::new(name("lamp"), [name("off")]));
    d.states.push(StateDecl::new(name("ghost"), [name("on")]));
    d.states.push(StateDecl::new(
        name("switch"),
        [name("up"), name("up"), name("first"), name("step")],
    ));
    let found = errors(d);
    let has = |text: &str| found.iter().any(|e| e.contains(text));
    assert!(has("the states of `lamp` are declared twice"), "{found:?}");
    assert!(has("`ghost`, which is not an element"), "{found:?}");
    assert!(has("`switch` declares the state `up` twice"), "{found:?}");
    assert!(has("the state `first`, which is the name"), "{found:?}");
    assert!(has("the state `step`, which is the name"), "{found:?}");
    assert_eq!(found.len(), 5, "{found:?}");
}
