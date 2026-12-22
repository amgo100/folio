//! The dynamic elements of packages in a live presentation (SPEC §10.5,
//! D-1641-1): the behaviour the runtime drives them by, which answers
//! events with the package's functions.
//!
//! A behaviour is called without a world, from whatever thread the session
//! runs on, so the package's functions are called in a world of their own
//! ([`World::detached`]) that nothing edits: a call never waits for the
//! host's edits, nor an edit for a call. A document that is edited gets
//! new behaviours, with the package as it then is, and keeps its elements'
//! states (`Session::recompile`).

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use folio_component::{
    Component, ComponentManifest, Declarations, Event, Instance, QualifiedName, RuntimeBehaviour,
    RuntimeSignature, StateBlob, StaticFallback, Target, View,
};

use crate::{Failed, World, stage};

/// The world the packages of a deck are called in, shared by its elements.
pub(super) type Calls = Arc<Mutex<World>>;

/// Works out in `calls` what an element's first event would else wait for.
pub(super) fn ready(
    calls: &Calls,
    element: &QualifiedName,
    fields: &Instance,
) -> Result<(), Failed> {
    let world = calls.lock().unwrap_or_else(PoisonError::into_inner);
    stage(&world, || {
        folio_core::runtime::ready(world.db(), world.project(), element, fields);
    })
}

/// The component of a package with one of its dynamic elements live.
pub(super) struct LivePackage {
    component: Arc<dyn Component>,
    element: LiveElement,
}

impl LivePackage {
    /// The element `element` of a package's component, answering events in
    /// `world`.
    pub(super) fn new(component: Arc<dyn Component>, element: QualifiedName, world: Calls) -> Self {
        Self {
            element: LiveElement {
                component: component.clone(),
                element,
                world,
            },
            component,
        }
    }
}

impl Component for LivePackage {
    fn manifest(&self) -> ComponentManifest {
        self.component.manifest()
    }

    fn declarations(&self) -> Declarations {
        self.component.declarations()
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        if element == self.element.element.name.as_str() {
            self.component.runtime(element)?;
            return Some(&self.element);
        }
        self.component.runtime(element)
    }
}

/// A dynamic element of a package, live.
struct LiveElement {
    component: Arc<dyn Component>,
    element: QualifiedName,
    world: Calls,
}

impl fmt::Debug for LiveElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveElement")
            .field("element", &self.element)
            .finish_non_exhaustive()
    }
}

impl LiveElement {
    /// Its behaviour without the package's functions, which answers every
    /// question about a state.
    fn still(&self) -> Option<&dyn RuntimeBehaviour> {
        self.component.runtime(self.element.name.as_str())
    }
}

impl RuntimeBehaviour for LiveElement {
    fn signature(&self, fields: &Instance) -> RuntimeSignature {
        self.still()
            .map_or_else(RuntimeSignature::new, |b| b.signature(fields))
    }

    fn fallback(&self, fields: &Instance, target: Target) -> StaticFallback {
        self.still()
            .map_or_else(StaticFallback::default, |b| b.fallback(fields, target))
    }

    fn init(&self, fields: &Instance) -> StateBlob {
        self.still().map_or_else(StateBlob::new, |b| b.init(fields))
    }

    fn on_event(&self, fields: &Instance, state: &mut StateBlob, event: &Event) {
        let world = self.world.lock().unwrap_or_else(PoisonError::into_inner);
        // A call that panics leaves the element as it was, as every
        // failure of a component does.
        if let Ok(next) = stage(&world, || {
            folio_core::runtime::respond(
                world.db(),
                world.project(),
                &self.element,
                fields,
                state,
                event,
            )
        }) {
            *state = next;
        }
    }

    fn settle(&self, fields: &Instance, state: &mut StateBlob) {
        if let Some(still) = self.still() {
            still.settle(fields, state);
        }
        let world = self.world.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ok(next) = stage(&world, || {
            folio_core::runtime::reworded(world.db(), world.project(), &self.element, fields, state)
        }) {
            *state = next;
        }
    }

    fn tick_rate(&self, fields: &Instance, state: &StateBlob) -> Option<Duration> {
        self.still()?.tick_rate(fields, state)
    }

    fn view(&self, fields: &Instance, state: &StateBlob) -> View {
        self.still()
            .map_or_else(View::new, |b| b.view(fields, state))
    }
}
