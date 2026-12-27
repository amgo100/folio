//! The inputs component of Folio (SPEC §13.5): the controls of a live
//! slide (§10.6), `slider`, `stepper`, `toggle`, `choice` and `button`,
//! and `#inputs[..]`, which groups controls in a scope of their own.
//!
//! Each control has a static half: its schema, its signature (the states
//! `focused` and `disabled`, and `dragging` for sliders and steppers; the
//! published `value`, and a button's `presses`) and its static fallback, a
//! caption such as *Launch angle: 45°*, which PDF, DOCX and PPTX show. A
//! lint checks that each control's value fits its range.
//!
//! Its live half runs in a live presentation (SPEC §10.5): the control
//! keeps its value, whether it has the focus and whether it is being
//! dragged in its state, changes them on pointer input and keys, and
//! publishes its value in its view. A slider is dragged along its reserved
//! box, along whose foot the core draws its track, and steps by keys; a stepper steps down when
//! its left half is clicked and up when its right half is, and by keys.
//! A control whose `disabled` field is true shows the state `disabled` and
//! ignores pointer input and keys.
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

mod live;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, Event, FallbackPiece, FallbackWord, FieldDecl, FieldType, Instance,
    InstanceTree, LintDiagnostic, Name, PublishedValue, Role, RuntimeBehaviour, RuntimeDecl,
    RuntimeSignature, StateBlob, StateDecl, StaticFallback, Target, Value, ValueKind, View,
    published_value,
};

pub mod affordances;

/// The component's name, which is also its namespace.
pub const NAME: &str = "inputs";
/// A slider: a number dragged along a track.
pub const SLIDER: &str = "slider";
/// A stepper: a number stepped up and down.
pub const STEPPER: &str = "stepper";
/// A toggle: on or off.
pub const TOGGLE: &str = "toggle";
/// A choice: one of a list of options.
pub const CHOICE: &str = "choice";
/// A button, which counts its presses.
pub const BUTTON: &str = "button";
/// The element that groups controls in a scope of their own.
pub const INPUTS: &str = "inputs";

/// The controls, each an input (SPEC §10.6).
pub const CONTROLS: [&str; 5] = [SLIDER, STEPPER, TOGGLE, CHOICE, BUTTON];

/// The default stylesheet.
const SHEET: &str = include_str!("inputs.fsty");

/// The inputs component.
#[derive(Debug, Default, Copy, Clone)]
pub struct Inputs;

impl Inputs {
    /// The inputs component.
    pub fn new() -> Self {
        Self
    }
}

impl Component for Inputs {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`inputs` is a component name"),
            version,
            // Static targets show the fallback lowered into each instance
            // (SPEC §10.5), so each is the component's own mapping.
            [Target::Pdf, Target::Pptx, Target::Docx],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.elements = schemas();
        declarations.stylesheet = Some(EcoString::from(SHEET));
        declarations.runtime = CONTROLS
            .iter()
            .map(|control| RuntimeDecl::input(name(control)))
            .collect();
        declarations.input_scopes = EcoVec::from([name(INPUTS)]);
        // How an editor's inspector shows the controls' fields (#154).
        declarations.affordances = affordances::declarations();
        declarations.insert_entries = affordances::insert_entries();
        declarations
            .locale_strings
            .extend(affordances::locale_strings());
        // The states of each control's signature, which stylesheets
        // address as pseudo-classes (`slider:dragging`, SPEC §3.2).
        declarations.states = CONTROLS
            .iter()
            .map(|control| StateDecl::new(name(control), states(control)))
            .collect();
        declarations
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        let control: &dyn RuntimeBehaviour = match element {
            SLIDER => &Control::Slider,
            STEPPER => &Control::Stepper,
            TOGGLE => &Control::Toggle,
            CHOICE => &Control::Choice,
            BUTTON => &Control::Button,
            _ => return None,
        };
        Some(control)
    }

    fn lint(&self, view: &InstanceTree) -> EcoVec<LintDiagnostic> {
        view.iter().flat_map(lint).collect()
    }
}

/// The schemas of the component's elements.
pub fn schemas() -> EcoVec<ElementSchema> {
    let optional = |field: &str, ty| FieldDecl::with_default(name(field), ty, Value::None);
    let control = |element: &str, fields: Vec<FieldDecl>| {
        let mut schema = ElementSchema::new(name(element), ElementKind::Inline);
        let mut all = vec![
            FieldDecl::required(name("name"), FieldType::Str),
            optional("label", FieldType::Content),
            FieldDecl::with_default(name("disabled"), FieldType::Bool, Value::Bool(false)),
        ];
        all.extend(fields);
        schema.fields = all.into_iter().collect();
        schema.positional = EcoVec::from([name("name")]);
        // The static caption, which the core writes when it evaluates an
        // instance (SPEC §10.5).
        schema.body = Body::Content(ContentKind::Inline);
        schema
    };
    let number = |element: &str, step: Value| {
        control(
            element,
            vec![
                FieldDecl::required(name("min"), FieldType::Number),
                FieldDecl::required(name("max"), FieldType::Number),
                FieldDecl::with_default(name("step"), FieldType::Number, step),
                optional("value", FieldType::Number),
                optional("unit", FieldType::Str),
            ],
        )
    };
    let slider = number(SLIDER, Value::None);
    let stepper = number(STEPPER, Value::Int(1));
    let toggle = control(
        TOGGLE,
        vec![FieldDecl::with_default(
            name("value"),
            FieldType::Bool,
            Value::Bool(false),
        )],
    );
    let choice = control(
        CHOICE,
        vec![
            FieldDecl::required(name("options"), FieldType::Array(Box::new(FieldType::Str))),
            optional("value", FieldType::Str),
        ],
    );
    let button = control(BUTTON, vec![]);
    let mut inputs = ElementSchema::new(name(INPUTS), ElementKind::Block);
    inputs.body = Body::Content(ContentKind::Blocks);
    EcoVec::from([slider, stepper, toggle, choice, button, inputs])
}

/// A control's behaviour (SPEC §13.5).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Control {
    /// A slider.
    Slider,
    /// A stepper.
    Stepper,
    /// A toggle.
    Toggle,
    /// A choice.
    Choice,
    /// A button.
    Button,
}

/// A control's states: `focused` and `disabled`, and `dragging` for a
/// slider or a stepper.
fn states(control: &str) -> Vec<Name> {
    let mut states = vec![name("focused"), name("disabled")];
    if matches!(control, SLIDER | STEPPER) {
        states.push(name("dragging"));
    }
    states
}

impl RuntimeBehaviour for Control {
    fn signature(&self, fields: &Instance) -> RuntimeSignature {
        let element = match self {
            Self::Slider => SLIDER,
            Self::Stepper => STEPPER,
            Self::Toggle => TOGGLE,
            Self::Choice => CHOICE,
            Self::Button => BUTTON,
        };
        let mut signature = RuntimeSignature::new();
        for state in states(element) {
            signature = signature.state(state);
        }
        let value = match self {
            Self::Slider | Self::Stepper => {
                let (min, max) = bounds(fields);
                let mut value = PublishedValue::new(
                    name("value"),
                    ValueKind::Number,
                    Value::Number(start(fields).into()),
                )
                .range(min, max);
                if let Some(Value::Str(unit)) = fields.field("unit") {
                    value = value.unit(unit.clone());
                }
                value
            }
            Self::Toggle => PublishedValue::new(
                name("value"),
                ValueKind::Bool,
                Value::Bool(matches!(fields.field("value"), Some(Value::Bool(true)))),
            ),
            Self::Choice => {
                let options = options(fields);
                let default = chosen(fields).map_or(Value::None, Value::Str);
                PublishedValue::new(name("value"), ValueKind::Choice(options), default)
            }
            Self::Button => PublishedValue::new(name("presses"), ValueKind::Presses, Value::Int(0)),
        };
        // A stepper is a number stepped up and down, which the mirror
        // names a spin button; every other control has the role its
        // value's kind gives.
        if matches!(self, Self::Stepper) {
            signature = signature.role(Role::SpinButton);
        }
        signature.value(value)
    }

    fn fallback(&self, fields: &Instance, _: Target) -> StaticFallback {
        // The core sets the caption, *Launch angle: 45°*, where the
        // control has a label, which a view does not hold, and the value
        // alone where it has none. A button shows its label: a caption
        // with nothing after it, or its name where it has no label.
        let value = self
            .signature(fields)
            .get("value")
            .map(|v| v.default.clone());
        let pieces = value.map_or_else(Vec::new, |value| self.piece(fields, &value));
        StaticFallback::new(pieces).labelled(name("label"), true)
    }

    /// The control's value as it shows it; a button shows none.
    fn text(&self, fields: &Instance, values: &[(Name, Value)]) -> Option<EcoVec<FallbackPiece>> {
        let value = published_value(values, "value")?;
        Some(self.piece(fields, value).into_iter().collect())
    }

    fn init(&self, fields: &Instance) -> StateBlob {
        live::Live::start(*self, fields).encode()
    }

    fn on_event(&self, fields: &Instance, state: &mut StateBlob, event: &Event) {
        let mut live = live::Live::decode(*self, fields, state);
        live.on_event(*self, fields, event);
        // The state as decoded is settled within the fields now, and is
        // kept so, so that a value clamped by an edit does not come back
        // when the fields change again.
        *state = live.encode();
    }

    fn settle(&self, fields: &Instance, state: &mut StateBlob) {
        // Decoding settles the state within the fields; keeping it so
        // means a later edit starts from what the control shows now.
        *state = live::Live::decode(*self, fields, state).encode();
    }

    fn view(&self, fields: &Instance, state: &StateBlob) -> View {
        live::Live::decode(*self, fields, state).view(*self, fields)
    }
}

impl Control {
    /// The pieces that show a value of the control: a slider's number with
    /// its unit, a toggle's *on* or *off*, a choice's option.
    fn piece(&self, fields: &Instance, value: &Value) -> Vec<FallbackPiece> {
        match self {
            Self::Slider | Self::Stepper => {
                let unit = match fields.field("unit") {
                    Some(Value::Str(unit)) if !unit.is_empty() => Some(unit.clone()),
                    _ => None,
                };
                vec![FallbackPiece::Quantity {
                    value: number(value).unwrap_or_else(|| start(fields)),
                    unit,
                }]
            }
            Self::Toggle => vec![FallbackPiece::Word(if matches!(value, Value::Bool(true)) {
                FallbackWord::On
            } else {
                FallbackWord::Off
            })],
            Self::Choice => match value {
                Value::Str(option) => vec![FallbackPiece::Text(option.clone())],
                _ => vec![],
            },
            Self::Button => vec![],
        }
    }
}

/// A slider's or stepper's least and greatest values.
fn bounds(fields: &Instance) -> (f64, f64) {
    let get = |field: &str| fields.field(field).and_then(number);
    let min = get("min").unwrap_or(0.0);
    let max = get("max").unwrap_or(min);
    (min, max)
}

/// The value a slider or stepper starts at: its `value`, or else its
/// least value.
fn start(fields: &Instance) -> f64 {
    fields
        .field("value")
        .and_then(number)
        .unwrap_or_else(|| bounds(fields).0)
}

/// A choice's options.
fn options(fields: &Instance) -> EcoVec<EcoString> {
    match fields.field("options") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => EcoVec::new(),
    }
}

/// The option a choice starts at: its `value`, or else its first option.
fn chosen(fields: &Instance) -> Option<EcoString> {
    match fields.field("value") {
        Some(Value::Str(value)) => Some(value.clone()),
        _ => options(fields).first().cloned(),
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(i) => Some(*i as f64),
        Value::Number(n) => Some(n.get()),
        _ => None,
    }
}

/// The lint `inputs.range`: a control whose value its range cannot hold.
fn lint(instance: &Instance) -> Vec<LintDiagnostic> {
    let code = name("range");
    let at = instance.location;
    let error = |field: &str, message: EcoString| {
        LintDiagnostic::error(code.clone(), at, message).with_field(name(field))
    };
    let mut out = Vec::new();
    match instance.name.name.as_str() {
        SLIDER | STEPPER => {
            let (min, max) = bounds(instance);
            if min >= max {
                out.push(error(
                    "max",
                    eco_format!("`max` must be greater than `min`, which is {}", show(min)),
                ));
            } else if let Some(value) = instance.field("value").and_then(number)
                && !(min..=max).contains(&value)
            {
                out.push(error(
                    "value",
                    eco_format!(
                        "`value` {} is outside the range from {} to {}",
                        show(value),
                        show(min),
                        show(max)
                    ),
                ));
            }
            if let Some(step) = instance.field("step").and_then(number)
                && step <= 0.0
            {
                out.push(error("step", "`step` must be greater than 0".into()));
            }
        }
        CHOICE => {
            let options = options(instance);
            if options.is_empty() {
                out.push(error("options", "a choice needs one option or more".into()));
            } else if let Some(Value::Str(value)) = instance.field("value")
                && !options.contains(value)
            {
                out.push(error(
                    "value",
                    eco_format!("`value` {value:?} is not one of the options"),
                ));
            }
        }
        _ => {}
    }
    out
}

/// A number as a message shows it.
fn show(value: f64) -> EcoString {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        eco_format!("{}", value as i64)
    } else {
        eco_format!("{value}")
    }
}

fn name(text: &str) -> Name {
    Name::new(text).expect("the inputs component's names are identifiers")
}
