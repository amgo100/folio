//! Dynamic elements and their state (SPEC §10.5).

use std::collections::BTreeMap;
use std::fmt::{self, Debug, Formatter};
use std::sync::Arc;
use std::time::Duration;

use folio_component::{
    Component, Event, Instance, Name, RuntimeBehaviour, RuntimeSignature, SessionTime, StateBlob,
    StaticFallback, Target, View,
};

use crate::clock::SessionClock;

/// A dynamic element of the presentation, as the host numbers them.
///
/// The host chooses the numbers; the core will derive them from node
/// identity, so that an element keeps its state across recompiles (SPEC
/// §10.5).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ElementId(pub u64);

/// The runtime behaviour of one of a component's elements: the component
/// and the element's name, from which [`Component::runtime`] gives it.
#[derive(Clone)]
pub struct Behaviour {
    component: Arc<dyn Component>,
    element: Name,
}

impl Behaviour {
    /// The behaviour of an element of a component; `None` if the component
    /// gives it none. The host checks that the component declares the
    /// element as dynamic (`RuntimeDecl`), as the registry does when it
    /// registers the component.
    pub fn new(component: Arc<dyn Component>, element: Name) -> Option<Self> {
        component.runtime(element.as_str())?;
        Some(Self { component, element })
    }

    /// The element's name.
    pub fn element(&self) -> &Name {
        &self.element
    }

    /// Whether it is the behaviour of the same element of the same
    /// component, so that a state it made means the same to the other.
    pub fn same_as(&self, other: &Self) -> bool {
        let (a, b) = (self.component.manifest(), other.component.manifest());
        self.element == other.element
            && a.name == b.name
            && a.version == b.version
            && a.interface == b.interface
    }

    /// The behaviour itself. Calls of a component are pure (SPEC §3.5), so
    /// it gives the behaviour it gave when this was made; one that stops
    /// giving it leaves the element still.
    pub fn get(&self) -> &dyn RuntimeBehaviour {
        self.component
            .runtime(self.element.as_str())
            .unwrap_or(&Still)
    }
}

impl Debug for Behaviour {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Behaviour")
            .field("component", &self.component.manifest().name)
            .field("element", &self.element)
            .finish()
    }
}

/// A behaviour that never changes and publishes nothing.
#[derive(Debug)]
struct Still;

impl RuntimeBehaviour for Still {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        RuntimeSignature::new()
    }

    fn fallback(&self, _: &Instance, _: Target) -> StaticFallback {
        StaticFallback::default()
    }
}

/// A dynamic element that the runtime runs.
#[derive(Debug, Clone)]
struct Element {
    behaviour: Behaviour,
    fields: Instance,
    state: StateBlob,
}

/// The live runtime: the dynamic elements of a presentation with their
/// state, and the session clock (SPEC §10.5).
///
/// It calls the live half of each element's behaviour: `init` when the
/// element is added, `on_event` for each event delivered to it, and `view`
/// and `tick_rate` when asked. It reads no clock and holds no threads, so
/// the same calls give the same states.
#[derive(Debug, Clone, Default)]
pub struct Runtime {
    clock: SessionClock,
    elements: BTreeMap<ElementId, Element>,
}

impl Runtime {
    /// A runtime with no elements, at the start of a session.
    pub fn new() -> Self {
        Self::default()
    }

    /// The session clock.
    pub fn clock(&self) -> &SessionClock {
        &self.clock
    }

    /// The time on the session clock.
    pub fn now(&self) -> SessionTime {
        self.clock.now()
    }

    /// Moves the session clock to a time, unless it is earlier than the
    /// clock's; returns the time the clock shows then.
    pub fn advance_to(&mut self, time: SessionTime) -> SessionTime {
        self.clock.advance_to(time)
    }

    /// Adds a dynamic element, an instance of an element with a behaviour,
    /// in the state its behaviour starts it in. An element added before
    /// under the number is replaced, state and all.
    pub fn insert(&mut self, id: ElementId, behaviour: Behaviour, fields: Instance) {
        let state = behaviour.get().init(&fields);
        self.elements.insert(
            id,
            Element {
                behaviour,
                fields,
                state,
            },
        );
    }

    /// Gives an element new fields and keeps its state, as a recompile
    /// that keeps the element's identity does (SPEC §10.5); whether there
    /// is an element of the number.
    pub fn set_fields(&mut self, id: ElementId, fields: Instance) -> bool {
        match self.elements.get_mut(&id) {
            Some(element) => {
                element.fields = fields;
                true
            }
            None => false,
        }
    }

    /// Gives an element a behaviour that is [`Behaviour::same_as`] its own,
    /// such as the same component registered again by a recompile, and new
    /// fields, and keeps its state; whether there is an element of the
    /// number.
    pub fn update(&mut self, id: ElementId, behaviour: Behaviour, fields: Instance) -> bool {
        match self.elements.get_mut(&id) {
            Some(element) => {
                element.behaviour = behaviour;
                element.fields = fields;
                true
            }
            None => false,
        }
    }

    /// Brings an element's state within its fields after a recompile gave
    /// it new ones ([`RuntimeBehaviour::settle`]): whether that changed its
    /// state, or `None` if there is no element of the number.
    pub fn settle(&mut self, id: ElementId) -> Option<bool> {
        let element = self.elements.get_mut(&id)?;
        let before = element.state.clone();
        element
            .behaviour
            .get()
            .settle(&element.fields, &mut element.state);
        Some(element.state != before)
    }

    /// Removes a dynamic element; whether there was one.
    pub fn remove(&mut self, id: ElementId) -> bool {
        self.elements.remove(&id).is_some()
    }

    /// Whether the runtime has an element of the number.
    pub fn contains(&self, id: ElementId) -> bool {
        self.elements.contains_key(&id)
    }

    /// The numbers of its elements, in order.
    pub fn ids(&self) -> impl Iterator<Item = ElementId> + '_ {
        self.elements.keys().copied()
    }

    /// Delivers an event to an element: whether the event changed its
    /// state, or `None` if there is no element of the number.
    ///
    /// A tick carries the session clock's time, whatever time the event
    /// was made with, so that ticks never go back. `Control` reaches only
    /// an element whose signature accepts it; another ignores it.
    pub fn deliver(&mut self, id: ElementId, event: &Event) -> Option<bool> {
        let now = self.clock.now();
        let element = self.elements.get_mut(&id)?;
        let behaviour = element.behaviour.get();
        if matches!(event, Event::Control(_)) && !behaviour.signature(&element.fields).control {
            return Some(false);
        }
        let tick;
        let event = match event {
            Event::Tick(time) if *time != now => {
                tick = Event::Tick(now);
                &tick
            }
            _ => event,
        };
        let before = element.state.clone();
        behaviour.on_event(&element.fields, &mut element.state, event);
        Some(element.state != before)
    }

    /// Delivers a tick at the session clock's time to an element.
    pub fn tick(&mut self, id: ElementId) -> Option<bool> {
        self.deliver(id, &Event::Tick(self.clock.now()))
    }

    /// What an element publishes in its current state.
    pub fn view(&self, id: ElementId) -> Option<View> {
        let element = self.elements.get(&id)?;
        Some(
            element
                .behaviour
                .get()
                .view(&element.fields, &element.state),
        )
    }

    /// How often an element wants ticks in its current state; `None` if it
    /// wants none, asks for a rate of zero, or there is no element of the
    /// number.
    pub fn tick_rate(&self, id: ElementId) -> Option<Duration> {
        let element = self.elements.get(&id)?;
        element
            .behaviour
            .get()
            .tick_rate(&element.fields, &element.state)
            .filter(|rate| !rate.is_zero())
    }

    /// An element's signature.
    pub fn signature(&self, id: ElementId) -> Option<RuntimeSignature> {
        let element = self.elements.get(&id)?;
        Some(element.behaviour.get().signature(&element.fields))
    }

    /// An element's behaviour.
    pub fn behaviour(&self, id: ElementId) -> Option<&Behaviour> {
        Some(&self.elements.get(&id)?.behaviour)
    }

    /// An element's current state.
    pub fn state(&self, id: ElementId) -> Option<&StateBlob> {
        Some(&self.elements.get(&id)?.state)
    }

    /// An element's fields, as it was added with them.
    pub fn fields(&self, id: ElementId) -> Option<&Instance> {
        Some(&self.elements.get(&id)?.fields)
    }
}
