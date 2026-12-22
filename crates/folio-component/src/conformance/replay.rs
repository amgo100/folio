//! The replay check of the conformance suite ([`Check::Replay`]): each
//! dynamic element's runtime behaviour (SPEC §10.5) is driven through a
//! scripted event log, on two copies of the component and twice on one,
//! and must reach the same states and views each time; its views must keep
//! to its signature, and what a graphic generator draws for each of them
//! must be the same items.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use ecow::{EcoString, eco_format};

use super::{Check, Report};
use crate::component::Component;
use crate::element::ElementSchema;
use crate::geom::{Abs, Point, Scalar, Size};
use crate::graphic::{Geometry, GraphicCx, GraphicItem, Primitive};
use crate::instance::Instance;
use crate::names::{Name, QualifiedName, Target};
use crate::runtime::{
    Control, Event, FallbackElement, FallbackPiece, Key, PointerKind, RuntimeBehaviour,
    RuntimeSignature, SessionTime, StateBlob, Trigger, ValueKind, View,
};
use crate::text::Location;
use crate::value::{FieldType, Value};

/// The most ticks the script delivers at the rate the element asks for.
const TICKS: usize = 16;

/// The ticks it then delivers over the longest time the element publishes,
/// and those past its end.
const LONG_TICKS: usize = 12;
const PAST_TICKS: usize = 2;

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
            check_instance(a.as_ref(), element, (first, second), fields, report);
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
    component: &dyn Component,
    element: &str,
    (first, second): (&dyn RuntimeBehaviour, &dyn RuntimeBehaviour),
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
    match catch_unwind(AssertUnwindSafe(|| {
        check_schedule(first, &signature, fields)
    })) {
        Ok(found) => found.into_iter().for_each(|m| fail(report, m)),
        Err(_) => fail(report, "its schedule panics".into()),
    }
    let drawings = catch_unwind(AssertUnwindSafe(|| {
        let mut found = Vec::new();
        check_drawings(
            component, element, first, &signature, fields, &trace, &mut found,
        );
        found
    }));
    match drawings {
        Ok(found) => found.into_iter().for_each(|m| fail(report, m)),
        Err(_) => fail(report, "drawing one of its views panics".into()),
    }
}

/// The states an element says it passes through
/// ([`RuntimeBehaviour::schedule`]) are its signature's, each once and in
/// the order it enters them, and an element that is started and left alone
/// is in each once its time has come.
fn check_schedule(
    behaviour: &dyn RuntimeBehaviour,
    signature: &RuntimeSignature,
    fields: &Instance,
) -> Vec<EcoString> {
    let mut found = Vec::new();
    let schedule = behaviour.schedule(fields);
    if schedule != behaviour.schedule(fields) {
        found.push("its schedule differs from one call to the next".into());
    }
    for (i, moment) in schedule.iter().enumerate() {
        let states = &moment.view.states;
        if let Some(state) = states.iter().find(|s| !signature.states.contains(s)) {
            found.push(eco_format!(
                "its schedule names the state `{state}`, which its signature does not declare"
            ));
        }
        if schedule[..i].iter().any(|m| m.view.states == *states) {
            found.push(eco_format!(
                "its schedule gives the states {states:?} twice"
            ));
        }
        if let (Some(at), Some(before)) = (moment.at, i.checked_sub(1).map(|i| schedule[i].at))
            && before.is_none_or(|before| before > at)
        {
            found.push(eco_format!(
                "its schedule gives the states {states:?} out of the order it enters them in"
            ));
        }
    }
    // Started, then ticked at the times of the schedule, a little after
    // each, as its ticks may lag.
    let mut state = behaviour.init(fields);
    behaviour.on_event(fields, &mut state, &Event::Triggered(Trigger::Presenter));
    let mut now = SessionTime::ZERO;
    behaviour.on_event(fields, &mut state, &Event::Tick(now));
    for (i, moment) in schedule.iter().enumerate() {
        let Some(at) = moment.at else {
            break;
        };
        let lag = Duration::from_millis(1);
        // A state shorter than the lag is passed by.
        if schedule
            .get(i + 1)
            .and_then(|next| next.at)
            .is_some_and(|next| next <= at + lag)
        {
            continue;
        }
        now = SessionTime::from_micros((at + lag).as_micros() as u64);
        behaviour.on_event(fields, &mut state, &Event::Tick(now));
        // An element that counts its first tick from its start is as much
        // ahead of the clock, and may have entered the next state.
        let shown = behaviour.view(fields, &state).states;
        let next = schedule.get(i + 1).filter(|next| next.at.is_some());
        if shown != moment.view.states && next.is_none_or(|next| shown != next.view.states) {
            found.push(eco_format!(
                "its schedule has it in the states {:?} {at:?} after it starts, but it is in \
                 {shown:?}",
                moment.view.states
            ));
        }
    }
    found
}

/// What a graphic generator draws for the dynamic element, itself or an
/// element its fallback makes ([`FallbackPiece::Element`]), is the same
/// items in every view of a replay, but for where their points stand and
/// the text of label primitives, and names only states of its signature
/// (SPEC §10.5): the core lays the drawing out once.
fn check_drawings(
    component: &dyn Component,
    element: &str,
    behaviour: &dyn RuntimeBehaviour,
    signature: &RuntimeSignature,
    fields: &Instance,
    trace: &[Step],
    found: &mut Vec<EcoString>,
) {
    let generated: Vec<Name> = component
        .declarations()
        .generators
        .iter()
        .map(|g| g.element.clone())
        .collect();
    let mut drawn = Vec::new();
    if generated.iter().any(|g| g.as_str() == element) {
        drawn.push(fields.clone());
    }
    for piece in &behaviour.fallback(fields, Target::Live).pieces {
        made(piece, fields, &mut |instance| {
            if generated.contains(&instance.name.name) {
                drawn.push(instance);
            }
        });
    }
    for instance in &drawn {
        let name = instance.name.name.as_str();
        let draw = |view: Option<&View>| -> Option<Vec<Look>> {
            let graphic = component.generate(name, instance, &mut Shown(view))?;
            Some(graphic.items.iter().map(look).collect())
        };
        // As the build lays it out, before anything happens.
        let laid = draw(None);
        for look in laid.iter().flatten() {
            for state in look.states() {
                if !signature.states.contains(state) {
                    found.push(eco_format!(
                        "the drawing of `{name}` has an item in state `{state}`, which its \
                         signature does not declare"
                    ));
                }
            }
        }
        if let Some(step) = trace.iter().find(|step| draw(Some(&step.view)) != laid) {
            found.push(eco_format!(
                "the drawing of `{name}` has other items in the view {:?} than as laid out",
                step.view
            ));
        }
    }
}

/// Calls `f` with each element a fallback's piece makes, as a generator
/// sees it, its text fields holding a word each.
fn made(piece: &FallbackPiece, owner: &Instance, f: &mut dyn FnMut(Instance)) {
    let FallbackPiece::Element(FallbackElement {
        element,
        fields,
        texts,
        body,
    }) = piece
    else {
        return;
    };
    let mut instance = Instance::new(
        QualifiedName {
            namespace: owner.name.namespace.clone(),
            name: element.clone(),
        },
        owner.location,
    );
    instance.fields = fields
        .iter()
        .cloned()
        .chain(
            texts
                .iter()
                .map(|(name, _)| (name.clone(), Value::Str("x".into()))),
        )
        .collect();
    f(instance);
    for piece in body {
        made(piece, owner, f);
    }
}

/// What a generator is offered here: the view, and no functions or fonts.
struct Shown<'a>(Option<&'a View>);

impl GraphicCx for Shown<'_> {
    fn sample(&mut self, _: usize, _: &str, _: f64) -> Option<f64> {
        None
    }

    fn measure(&mut self, _: &str, _: Abs) -> Option<Size> {
        None
    }

    fn view(&self) -> Option<&View> {
        self.0
    }
}

/// What of an item every view must draw alike.
#[derive(Debug, PartialEq)]
struct Look {
    kind: &'static str,
    /// Its place, its element, its classes, its label and its states.
    item: GraphicItem,
    items: Vec<Look>,
}

impl Look {
    /// The states it and the items it holds name.
    fn states(&self) -> Vec<&Name> {
        self.item
            .states
            .iter()
            .chain(self.items.iter().flat_map(Look::states))
            .collect()
    }
}

fn look(item: &GraphicItem) -> Look {
    let (kind, items) = match &item.primitive {
        Primitive::Path { closed: true, .. } => ("closed path", Vec::new()),
        Primitive::Path { .. } => ("path", Vec::new()),
        Primitive::Axis { .. } => ("axis", Vec::new()),
        Primitive::GridPaper { .. } => ("graph paper", Vec::new()),
        Primitive::Label { .. } => ("label", Vec::new()),
        Primitive::Shape { geometry } => (
            match geometry {
                Geometry::Rect(..) => "rectangle",
                Geometry::Circle(..) => "circle",
                Geometry::Ellipse(..) => "ellipse",
                Geometry::Polygon(_) => "polygon",
                Geometry::Polyline(_) => "polyline",
            },
            Vec::new(),
        ),
        Primitive::Arrow { .. } => ("arrow", Vec::new()),
        Primitive::Text { .. } => ("text", Vec::new()),
        Primitive::Group { items } => ("group", items.iter().map(look).collect()),
    };
    Look {
        kind,
        item: GraphicItem {
            primitive: Primitive::Group {
                items: Default::default(),
            },
            ..item.clone()
        },
        items,
    }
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
    // Then to the end of the longest time it publishes, such as a
    // countdown's, so that the states of its last part are reached too.
    let longest = signature
        .values
        .iter()
        .filter(|v| matches!(v.kind, ValueKind::Duration))
        .filter_map(|v| v.range)
        .map(|(_, max)| max)
        .fold(0.0, f64::max);
    if longest.is_finite() && longest > 0.0 {
        let long = Duration::from_micros((longest * 1e6 / LONG_TICKS as f64) as u64 + 1);
        for _ in 0..LONG_TICKS + PAST_TICKS {
            if behaviour.tick_rate(fields, &state).is_none() {
                break;
            }
            now = now.after(long);
            deliver(Event::Tick(now), &mut state, &mut trace);
        }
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
/// pointer, the focus and keys while focused, each kind of trigger, each
/// published value as a bound input at its default and its range's ends,
/// and the presenter's controls where the signature accepts them.
fn script(signature: &RuntimeSignature) -> Vec<Event> {
    let at = |x: f64, y: f64| Point::new(Abs::pt(x), Abs::pt(y));
    let mut events = vec![
        Event::Resize(Size::new(Abs::pt(120.0), Abs::pt(24.0))),
        Event::StepEnter(1),
        Event::Triggered(Trigger::Step(1)),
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
        // A click focuses the element first, as the session does.
        Event::Focus(true),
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
    events
}
