//! The replay check of the conformance suite ([`Check::Replay`]): each
//! dynamic element's runtime behaviour (SPEC §10.5) is driven through a
//! scripted event log, on two copies of the component and twice on one,
//! and must reach the same states and views each time; its views must keep
//! to its signature.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use ecow::{EcoString, eco_format};

use super::{Check, Report};
use crate::component::Component;
use crate::element::ElementSchema;
use crate::geom::{Abs, Point, Scalar, Size};
use crate::instance::Instance;
use crate::names::{Name, QualifiedName};
use crate::runtime::{
    Control, Event, Key, PointerKind, RuntimeBehaviour, RuntimeSignature, SessionTime, StateBlob,
    Trigger, ValueKind, View,
};
use crate::text::Location;
use crate::value::{FieldType, Value};

/// The most ticks the script delivers.
const TICKS: usize = 16;

/// What one step of a replay gave: the event (none for `init`), then the
/// state, the view and the tick rate after it.
#[derive(Debug, Clone, PartialEq)]
struct Step {
    event: Option<Event>,
    state: StateBlob,
    view: View,
    rate: Option<Duration>,
}

/// Runs the check on the components `make` makes, with the instances a
/// test gave and one made from each dynamic element's schema.
pub(super) fn check(
    make: &dyn Fn() -> Arc<dyn Component>,
    instances: &[Instance],
    report: &mut Report,
) {
    let (a, b) = (make(), make());
    let manifest = a.manifest();
    let declarations = a.declarations();
    let namespace = manifest.namespace();
    for decl in &declarations.runtime {
        let element = decl.element.as_str();
        let (Some(first), Some(second)) = (a.runtime(element), b.runtime(element)) else {
            report.fail(
                Check::Replay,
                None,
                eco_format!("the component gives `{element}` no runtime behaviour"),
            );
            continue;
        };
        let qualified = QualifiedName::qualified(namespace.clone(), decl.element.clone());
        let mut cases: Vec<Instance> = instances
            .iter()
            .filter(|i| i.name == qualified)
            .cloned()
            .collect();
        if let Some(schema) = declarations
            .elements
            .iter()
            .find(|e| e.name == decl.element)
            && let Some(instance) = instance(&namespace, schema)
        {
            cases.push(instance);
        }
        if cases.is_empty() {
            report.fail(
                Check::Replay,
                None,
                eco_format!(
                    "`{element}` has no instance to replay: give one with `Suite::instance`"
                ),
            );
        }
        for fields in &cases {
            check_instance(element, first, second, fields, report);
        }
    }
}

/// An instance of a dynamic element with each field at its default, and a
/// required field at a plain value of its type; `None` if a required field
/// has a type without one (a reference, an element, a function), for which
/// a test gives instances itself.
fn instance(namespace: &Name, schema: &ElementSchema) -> Option<Instance> {
    let mut instance = Instance::new(
        QualifiedName::qualified(namespace.clone(), schema.name.clone()),
        Location::DETACHED,
    );
    let mut fields = Vec::new();
    for field in &schema.fields {
        if matches!(field.ty, FieldType::Content) {
            continue;
        }
        fields.push((
            field.name.clone(),
            field.default.clone().or_else(|| plain(&field.ty))?,
        ));
    }
    instance.fields = fields.into_iter().collect();
    Some(instance)
}

/// A plain value of a field type, for a required field.
fn plain(ty: &FieldType) -> Option<Value> {
    Some(match ty {
        FieldType::Str => Value::Str("x".into()),
        FieldType::Int | FieldType::Any => Value::Int(1),
        FieldType::Number => Value::Number(Scalar::new(1.0)),
        FieldType::Bool => Value::Bool(false),
        FieldType::Duration => Value::Duration(Scalar::new(60.0)),
        FieldType::Length => Value::Length(Abs::pt(10.0)),
        FieldType::Choice(options) => Value::Str(options.first()?.clone()),
        FieldType::Array(inner) => Value::Array([plain(inner)?, plain(inner)?].into()),
        FieldType::Dict(inner) => Value::Dict([(Name::new("x")?, plain(inner)?)].into()),
        _ => return None,
    })
}

/// Replays the script on two copies of a behaviour and again on the first,
/// and checks the views of the first replay against the signature.
fn check_instance(
    element: &str,
    first: &dyn RuntimeBehaviour,
    second: &dyn RuntimeBehaviour,
    fields: &Instance,
    report: &mut Report,
) {
    let fail = |report: &mut Report, message: EcoString| {
        report.fail(Check::Replay, None, eco_format!("`{element}`: {message}"));
    };
    let run = |behaviour: &dyn RuntimeBehaviour| {
        catch_unwind(AssertUnwindSafe(|| replay(behaviour, fields)))
    };
    let (Ok(trace), Ok(other), Ok(again)) = (run(first), run(second), run(first)) else {
        fail(report, "a call of its runtime behaviour panics".into());
        return;
    };
    for (what, replayed) in [
        ("another copy of the component", &other),
        ("a second replay", &again),
    ] {
        if let Some(at) = trace.iter().zip(replayed.iter()).position(|(x, y)| x != y) {
            let after = match &trace[at].event {
                Some(event) => eco_format!("after {event:?}"),
                None => "after init".into(),
            };
            fail(
                report,
                eco_format!("{what} reaches another state or view {after}, from the same events"),
            );
        } else if trace.len() != replayed.len() {
            fail(report, eco_format!("{what} asks for ticks at another rate"));
        }
    }
    let signature = catch_unwind(AssertUnwindSafe(|| first.signature(fields)));
    let Ok(signature) = signature else {
        fail(report, "its signature panics".into());
        return;
    };
    check_views(&signature, &trace, &mut |m| fail(report, m));
}

/// The views of a replay keep to the signature: `init`'s publishes each
/// value's default, every view is only in declared states and publishes
/// only declared values, and a press count never goes down.
fn check_views(signature: &RuntimeSignature, trace: &[Step], fail: &mut dyn FnMut(EcoString)) {
    if let Some(init) = trace.first() {
        for value in &signature.values {
            if init.view.get(value.name.as_str()) != Some(&value.default) {
                fail(eco_format!(
                    "its view after init does not publish `{}` at its default",
                    value.name
                ));
            }
        }
    }
    for step in trace {
        for state in &step.view.states {
            if !signature.states.contains(state) {
                fail(eco_format!(
                    "its view is in state `{state}`, which its signature does not declare"
                ));
            }
        }
        for (name, _) in &step.view.values {
            if signature.get(name.as_str()).is_none() {
                fail(eco_format!(
                    "its view publishes `{name}`, which its signature does not declare"
                ));
            }
        }
    }
    for value in signature
        .values
        .iter()
        .filter(|v| matches!(v.kind, ValueKind::Presses))
    {
        let counts = trace
            .iter()
            .filter_map(|s| match s.view.get(value.name.as_str()) {
                Some(Value::Int(n)) => Some(*n),
                _ => None,
            });
        let mut last = i64::MIN;
        for n in counts {
            if n < last {
                fail(eco_format!("its press count `{}` goes down", value.name));
                break;
            }
            last = n;
        }
    }
}

/// Drives a behaviour through the script: init, then each event, with the
/// state, view and tick rate after each.
fn replay(behaviour: &dyn RuntimeBehaviour, fields: &Instance) -> Vec<Step> {
    let signature = behaviour.signature(fields);
    let mut state = behaviour.init(fields);
    let mut trace = vec![step(behaviour, fields, None, &state)];
    let deliver = |event: Event, state: &mut StateBlob, trace: &mut Vec<Step>| {
        behaviour.on_event(fields, state, &event);
        trace.push(step(behaviour, fields, Some(event), state));
    };
    for event in script(&signature) {
        deliver(event, &mut state, &mut trace);
    }
    // Ticks at the rate the element asks for, while it asks.
    let mut now = SessionTime::ZERO;
    for _ in 0..TICKS {
        let Some(rate) = behaviour.tick_rate(fields, &state).filter(|r| !r.is_zero()) else {
            break;
        };
        now = now.after(rate);
        deliver(Event::Tick(now), &mut state, &mut trace);
    }
    for event in [Event::StepLeave(1), Event::SlideLeave, Event::StepEnter(1)] {
        deliver(event, &mut state, &mut trace);
    }
    trace
}

fn step(
    behaviour: &dyn RuntimeBehaviour,
    fields: &Instance,
    event: Option<Event>,
    state: &StateBlob,
) -> Step {
    Step {
        event,
        state: state.clone(),
        view: behaviour.view(fields, state),
        rate: behaviour.tick_rate(fields, state),
    }
}

/// The events of the script before the ticks: the box's size, a step, the
/// focus, the pointer and keys while focused, each kind of trigger, each
/// published value as a bound input at its default and its range's ends,
/// and the presenter's controls where the signature accepts them.
fn script(signature: &RuntimeSignature) -> Vec<Event> {
    let at = |x: f64, y: f64| Point::new(Abs::pt(x), Abs::pt(y));
    let mut events = vec![
        Event::Resize(Size::new(Abs::pt(120.0), Abs::pt(24.0))),
        Event::StepEnter(1),
        Event::Triggered(Trigger::Step(1)),
        // A press focuses the element first, as the session does.
        Event::Focus(true),
        Event::Pointer {
            kind: PointerKind::Down,
            pos: at(2.0, 2.0),
        },
        Event::Pointer {
            kind: PointerKind::Move,
            pos: at(12.0, 3.0),
        },
        Event::Pointer {
            kind: PointerKind::Up,
            pos: at(12.0, 3.0),
        },
        Event::Pointer {
            kind: PointerKind::Click,
            pos: at(12.0, 3.0),
        },
    ];
    events.extend(
        [
            Key::Up,
            Key::Right,
            Key::Down,
            Key::Left,
            Key::Home,
            Key::End,
            Key::Enter,
            Key::Char(' '),
        ]
        .map(Event::Key),
    );
    events.push(Event::Focus(false));
    events.extend(
        [
            Trigger::Click,
            Trigger::Label("start".into()),
            Trigger::Presenter,
        ]
        .map(Event::Triggered),
    );
    for value in &signature.values {
        let mut values = vec![value.default.clone()];
        if let Some((min, max)) = value.range {
            let of = |x: f64| match value.kind {
                ValueKind::Duration => Value::Duration(Scalar::new(x)),
                _ => Value::Number(Scalar::new(x)),
            };
            values.push(of(min));
            values.push(of(max));
        }
        events.extend(values.into_iter().map(|v| Event::Input {
            name: value.name.clone(),
            value: v,
        }));
    }
    if signature.control {
        events.push(Event::Control(Control::Pause));
        events.push(Event::Control(Control::Resume));
    }
    // A word of no embed, which an element ignores as it does any event it
    // does not know.
    events.push(Event::Embed("".into()));
    events
}
