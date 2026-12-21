//! The replay check of the conformance suite (SPEC §3.5, §10.5): a
//! well-behaved runtime behaviour passes it, and a behaviour that breaks
//! each rule fails it with a message that names the rule.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use ecow::EcoVec;
use folio_component::conformance::{Check, Report, check_replay};
use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, ElementKind, ElementSchema, Event,
    FallbackElement, FallbackPiece, FieldDecl, FieldType, GeneratorDecl, Geometry, Graphic,
    GraphicCx, GraphicItem, Instance, Location, Name, PointerKind, Primitive, PublishedValue,
    QualifiedName, RuntimeBehaviour, RuntimeDecl, RuntimeSignature, StateBlob, StaticFallback,
    Target, Value, ValueKind, View,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// How a test behaviour goes wrong.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Fault {
    None,
    /// Each copy of the component counts from another number.
    Copies,
    /// Its view is in a state it does not declare.
    State,
    /// Its view publishes a value it does not declare.
    Value,
    /// Its view after init is not at the default.
    Default,
    /// Its press count goes down on a key.
    Presses,
    /// It panics on a key.
    Panic,
    /// The drawing of its lamp has one item more while it runs.
    Items,
    /// The drawing of its lamp has an item in a state it does not declare.
    DrawnState,
}

/// A button that counts clicks, runs after a trigger and ticks while it
/// runs, up to its `limit` field's number of ticks.
#[derive(Debug)]
struct Button {
    fault: Fault,
    seed: u8,
}

fn read(state: &StateBlob) -> (u8, bool, u8) {
    match state.bytes() {
        [presses, running, ticks] => (*presses, *running == 1, *ticks),
        _ => (0, false, 0),
    }
}

impl RuntimeBehaviour for Button {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new()
            .state(name("running"))
            .value(PublishedValue::new(
                name("presses"),
                ValueKind::Presses,
                Value::Int(0),
            ))
            .control(true)
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::new([FallbackPiece::Element(FallbackElement::new(name("lamp")))])
    }

    fn init(&self, _: &Instance) -> StateBlob {
        StateBlob::from_bytes(&[0, 0, 0])
    }

    fn on_event(&self, fields: &Instance, state: &mut StateBlob, event: &Event) {
        let (mut presses, mut running, mut ticks) = read(state);
        match event {
            Event::Pointer {
                kind: PointerKind::Click,
                ..
            } => presses = presses.wrapping_add(1).wrapping_add(self.seed),
            Event::Triggered(_) => running = true,
            Event::Tick(_) => ticks += 1,
            Event::Key(_) if self.fault == Fault::Presses => presses = 0,
            Event::Key(_) if self.fault == Fault::Panic => panic!("a key"),
            _ => {}
        }
        let limit = match fields.field("limit") {
            Some(Value::Int(n)) => *n as u8,
            _ => 3,
        };
        if ticks >= limit {
            running = false;
        }
        state.set(&[presses, u8::from(running), ticks]);
    }

    fn tick_rate(&self, _: &Instance, state: &StateBlob) -> Option<Duration> {
        read(state).1.then_some(Duration::from_millis(250))
    }

    fn view(&self, _: &Instance, state: &StateBlob) -> View {
        let (presses, running, _) = read(state);
        let presses = if self.fault == Fault::Default {
            presses + 1
        } else {
            presses
        };
        let mut view = View::new().value(name("presses"), Value::Int(i64::from(presses)));
        if running {
            view = view.state(name("running"));
        }
        if self.fault == Fault::State {
            view = view.state(name("glowing"));
        }
        if self.fault == Fault::Value {
            view = view.value(name("colour"), Value::Int(1));
        }
        view
    }
}

struct Panel {
    button: Option<Button>,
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
        let mut button = ElementSchema::new(name("button"), ElementKind::Inline);
        button.fields = EcoVec::from([FieldDecl::required(name("limit"), FieldType::Int)]);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([button]);
        declarations.runtime = EcoVec::from([RuntimeDecl::new(name("button"))]);
        declarations.generators = EcoVec::from([GeneratorDecl::new(name("lamp")).to_scale()]);
        declarations
    }

    /// The button's lamp: a disc at the number of presses, and one round it
    /// while it runs.
    fn generate(&self, element: &str, _: &Instance, cx: &mut dyn GraphicCx) -> Option<Graphic> {
        if element != "lamp" {
            return None;
        }
        let fault = self.button.as_ref()?.fault;
        let presses = match cx.view().and_then(|v| v.get("presses")) {
            Some(Value::Int(n)) => *n as f64,
            _ => 0.0,
        };
        let running = cx.view().is_some_and(|v| !v.states.is_empty());
        let disc = |r: f64| {
            GraphicItem::new(Primitive::Shape {
                geometry: Geometry::Circle((presses, 0.0), r),
            })
        };
        let state = match fault {
            Fault::DrawnState => "glowing",
            _ => "running",
        };
        let mut graphic = Graphic::new();
        graphic.push(disc(1.0));
        graphic.push(disc(2.0).in_states([name(state)]));
        if running && fault == Fault::Items {
            graphic.push(disc(3.0));
        }
        Some(graphic)
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        match element {
            "button" => self.button.as_ref().map(|b| b as &dyn RuntimeBehaviour),
            _ => None,
        }
    }
}

fn check(fault: Fault) -> Report {
    static COPIES: AtomicU8 = AtomicU8::new(0);
    check_replay(
        move || {
            let seed = match fault {
                Fault::Copies => COPIES.fetch_add(1, Ordering::Relaxed),
                _ => 0,
            };
            Arc::new(Panel {
                button: Some(Button { fault, seed }),
            })
        },
        &[],
    )
}

fn messages(report: &Report) -> Vec<String> {
    report.of(Check::Replay).map(|f| f.to_string()).collect()
}

#[test]
fn a_well_behaved_behaviour_replays() {
    check(Fault::None).assert_passed();
}

#[test]
fn given_instances_are_replayed_too() {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("panel"), name("button")),
        Location::DETACHED,
    );
    instance.fields = EcoVec::from([(name("limit"), Value::Int(40))]);
    let report = check_replay(
        || {
            Arc::new(Panel {
                button: Some(Button {
                    fault: Fault::None,
                    seed: 0,
                }),
            })
        },
        &[instance],
    );
    report.assert_passed();
}

#[test]
fn each_fault_fails_with_its_rule() {
    let cases = [
        (
            Fault::Copies,
            "another copy of the component reaches another state",
        ),
        (
            Fault::State,
            "in state `glowing`, which its signature does not declare",
        ),
        (
            Fault::Value,
            "publishes `colour`, which its signature does not declare",
        ),
        (Fault::Default, "does not publish `presses` at its default"),
        (Fault::Presses, "press count `presses` goes down"),
        (Fault::Panic, "panics"),
        (Fault::Items, "the drawing of `lamp` has other items"),
        (
            Fault::DrawnState,
            "the drawing of `lamp` has an item in state `glowing`",
        ),
    ];
    for (fault, expected) in cases {
        let report = check(fault);
        let messages = messages(&report);
        assert!(
            messages.iter().any(|m| m.contains(expected)),
            "{fault:?}: expected `{expected}` in {messages:?}"
        );
        assert!(messages.iter().all(|m| m.starts_with("replay: `button`")));
    }
}

#[test]
fn a_declared_element_without_behaviour_fails() {
    let report = check_replay(|| Arc::new(Panel { button: None }), &[]);
    assert_eq!(
        messages(&report),
        ["replay: the component gives `button` no runtime behaviour"]
    );
}
