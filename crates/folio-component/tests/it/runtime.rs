//! The runtime-behaviour extension point (SPEC §3.2, §10.5): dynamic
//! elements and inputs are declared on elements of their component, an
//! input has a `name`, an input scope is no dynamic element, and a
//! signature says what it publishes.

use ecow::EcoVec;
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, FallbackPiece, FieldDecl, FieldType, Instance, Location, Name, PublishedValue,
    QualifiedName, Registry, RuntimeBehaviour, RuntimeDecl, RuntimeSignature, StaticFallback,
    Target, Value, ValueKind,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component with a dial (an input) and a lamp (dynamic, not an
/// input), whose declarations a test sets.
struct Panel(Declarations);

#[derive(Debug)]
struct Dial;

impl RuntimeBehaviour for Dial {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new()
            .state(name("focused"))
            .value(
                PublishedValue::new(name("value"), ValueKind::Number, Value::Int(3))
                    .unit("deg")
                    .range(0.0, 10.0),
            )
            .value(PublishedValue::new(
                name("turns"),
                ValueKind::Presses,
                Value::Int(0),
            ))
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::new([FallbackPiece::Quantity {
            value: 3.0,
            unit: Some("deg".into()),
        }])
        .labelled(name("label"), true)
    }
}

impl Component for Panel {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("panel").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        self.0.clone()
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        matches!(element, "dial" | "lamp").then_some(&Dial as &dyn RuntimeBehaviour)
    }
}

fn declarations() -> Declarations {
    let element = |n: &str, named: bool| {
        let mut schema = ElementSchema::new(name(n), ElementKind::Inline);
        if named {
            schema.fields = EcoVec::from([FieldDecl::required(name("name"), FieldType::Str)]);
        }
        schema.body = Body::Content(ContentKind::Inline);
        schema
    };
    let mut declarations = Declarations::new();
    declarations.elements = EcoVec::from([
        element("dial", true),
        element("lamp", false),
        element("group", false),
    ]);
    declarations.runtime = EcoVec::from([
        RuntimeDecl::input(name("dial")),
        RuntimeDecl::new(name("lamp")),
    ]);
    declarations.input_scopes = EcoVec::from([name("group")]);
    declarations
}

fn errors(declarations: Declarations) -> Vec<String> {
    match Registry::new().register(Panel(declarations)) {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.to_string()).collect(),
    }
}

#[test]
fn dynamic_elements_register() {
    let mut registry = Registry::new();
    registry.register(Panel(declarations())).unwrap();
    let panel = registry.get("panel").unwrap();
    assert!(panel.runtime_decl("dial").unwrap().input);
    assert!(!panel.runtime_decl("lamp").unwrap().input);
    assert!(panel.runtime_decl("group").is_none());
    assert!(panel.is_input_scope("group"));
    let view = Instance::new(
        QualifiedName::qualified(name("panel"), name("dial")),
        Location::DETACHED,
    );
    let signature = panel.runtime("dial").unwrap().signature(&view);
    assert_eq!(signature.get("value").unwrap().range, Some((0.0, 10.0)));
    assert_eq!(signature.presses().unwrap().name.as_str(), "turns");
    assert!(!signature.control);
    // An element whose text does not depend on its values gives none.
    assert!(panel.runtime("dial").unwrap().text(&view, &[]).is_none());
    // A behaviour the component gives for an element it does not declare
    // dynamic is not reached.
    assert!(panel.runtime("group").is_none());
}

#[test]
fn declarations_are_checked() {
    let mut d = declarations();
    d.runtime.push(RuntimeDecl::new(name("dial")));
    d.runtime.push(RuntimeDecl::new(name("ghost")));
    d.runtime.push(RuntimeDecl::input(name("lamp")));
    d.input_scopes.push(name("nowhere"));
    d.input_scopes.push(name("dial"));
    let found = errors(d);
    let has = |text: &str| found.iter().any(|e| e.contains(text));
    assert!(
        has("runtime behaviour of `dial` is declared twice"),
        "{found:?}"
    );
    assert!(has("`ghost`, which is not an element"), "{found:?}");
    assert!(has("`lamp` is declared an input"), "{found:?}");
    assert!(has("`nowhere` is declared an input scope"), "{found:?}");
    assert!(
        has("`dial` is declared an input scope and a dynamic element"),
        "{found:?}"
    );
    // A dynamic element whose component gives it no behaviour.
    let mut d = declarations();
    d.runtime.push(RuntimeDecl::new(name("group")));
    d.input_scopes = EcoVec::new();
    let found = errors(d);
    assert!(
        found
            .iter()
            .any(|e| e.contains("`group` is declared a dynamic element, but")),
        "{found:?}"
    );
}
