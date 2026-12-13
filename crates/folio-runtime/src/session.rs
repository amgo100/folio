//! Event delivery in a live session (SPEC §10.5): steps and slides, pointer
//! input with capture, keys to the focused element, focus by Tab and by a
//! click, ticks at each element's rate, and bound values.

use std::collections::BTreeMap;

use ecow::EcoVec;
use folio_component::{Event, Instance, Key, Name, Point, PointerKind, Rect, SessionTime, Value};

use crate::runtime::{Behaviour, ElementId, Runtime};

/// The most events one host input may set off through bound values: a
/// value that an element publishes in answer to another's, in a cycle,
/// stops there rather than running for ever.
pub const MAX_CASCADE: usize = 1024;

/// A slide of the session, as the runtime needs it: how many steps it has.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Slide {
    /// Its steps, at least one: a slide without `#pause` has one.
    pub steps: u32,
}

impl Slide {
    /// A slide of a number of steps, one at least.
    pub fn new(steps: u32) -> Self {
        Self {
            steps: steps.max(1),
        }
    }
}

/// Where a dynamic element stands: its slide and its reserved box, which
/// pointer input is hit-tested against.
///
/// It is `#[non_exhaustive]`: build one with [`Placement::new`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Placement {
    /// The slide, counted from 0.
    pub slide: usize,
    /// Its reserved box, in the slide's coordinates (SPEC §10.5).
    pub rect: Rect,
    /// The values it binds with `bind:`.
    pub bindings: EcoVec<Binding>,
}

impl Placement {
    /// An element on a slide in a box, binding nothing.
    pub fn new(slide: usize, rect: Rect) -> Self {
        Self {
            slide,
            rect,
            bindings: EcoVec::new(),
        }
    }

    /// The same, binding a value.
    pub fn bind(mut self, binding: Binding) -> Self {
        self.bindings.push(binding);
        self
    }
}

/// A value that a dynamic element binds with `bind:`: another element's
/// published value, which reaches it as [`Event::Input`] when it changes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Binding {
    /// The name the element binds it by, which [`Event::Input`] carries.
    pub name: Name,
    /// The element that publishes it.
    pub source: ElementId,
    /// Its name among the source's published values.
    pub value: Name,
}

impl Binding {
    /// A binding of `source`'s published `value` by `name`.
    pub fn new(name: Name, source: ElementId, value: Name) -> Self {
        Self {
            name,
            source,
            value,
        }
    }
}

/// An event that the session delivered to an element, as its log records
/// it.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    /// The element.
    pub element: ElementId,
    /// The event.
    pub event: Event,
}

/// A live session (SPEC §10.5): the slides, the dynamic elements on them,
/// where the presentation stands, and the rules by which host input
/// reaches the elements.
///
/// - Moving to another step of a slide sends `StepLeave` and `StepEnter`
///   to the elements of the slide; moving to another slide sends
///   `StepLeave` and `SlideLeave` to the elements of the slide left, then
///   `StepEnter` to those of the slide entered. Leaving a slide keeps every
///   element's state, and an element that wants ticks keeps getting them.
/// - Pointer input goes only to the element under the pointer, the last
///   placed on the current slide whose box holds the point, or, from
///   `Down` until `Up`, to the element that the `Down` was over, which has
///   captured the pointer, in the element's box coordinates.
/// - A click focuses the element under the pointer, or no element where
///   there is none; Tab moves the focus through the current slide's
///   elements in the order they were added. Keys go only to the focused
///   element.
/// - The session clock moves only forward; each time it moves, every
///   element whose tick is due gets one `Tick` with the clock's time, and
///   its next tick is due a tick rate later.
/// - When an element's published value changes, every element that binds
///   it gets `Input`.
///
/// Every delivery is recorded in order ([`Session::deliveries`]).
#[derive(Debug, Clone)]
pub struct Session {
    runtime: Runtime,
    slides: Vec<Slide>,
    placements: BTreeMap<ElementId, Placement>,
    order: Vec<ElementId>,
    current: Option<(usize, u32)>,
    focus: Option<ElementId>,
    capture: Option<ElementId>,
    ticks: BTreeMap<ElementId, SessionTime>,
    published: BTreeMap<ElementId, EcoVec<(Name, Value)>>,
    deliveries: Vec<Delivery>,
}

impl Session {
    /// A session of slides, with no elements, not yet started.
    pub fn new(slides: impl IntoIterator<Item = Slide>) -> Self {
        Self {
            runtime: Runtime::new(),
            slides: slides.into_iter().collect(),
            placements: BTreeMap::new(),
            order: Vec::new(),
            current: None,
            focus: None,
            capture: None,
            ticks: BTreeMap::new(),
            published: BTreeMap::new(),
            deliveries: Vec::new(),
        }
    }

    /// Adds a dynamic element where it stands; one added before under the
    /// number is replaced. Elements are added in document order, which is
    /// the order of focus and of painting: a later element lies above an
    /// earlier one.
    pub fn add(
        &mut self,
        id: ElementId,
        behaviour: Behaviour,
        fields: Instance,
        placement: Placement,
    ) {
        self.runtime.insert(id, behaviour, fields);
        if self.placements.insert(id, placement).is_none() {
            self.order.push(id);
        }
        self.published.insert(id, self.values(id));
        self.ticks.remove(&id);
        self.schedule(id);
    }

    /// The runtime, with the elements' states and the clock.
    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// The slide and step the presentation stands at, `None` before it
    /// starts.
    pub fn current(&self) -> Option<(usize, u32)> {
        self.current
    }

    /// The focused element.
    pub fn focus(&self) -> Option<ElementId> {
        self.focus
    }

    /// The element that has captured the pointer.
    pub fn capture(&self) -> Option<ElementId> {
        self.capture
    }

    /// Every delivery so far, in order.
    pub fn deliveries(&self) -> &[Delivery] {
        &self.deliveries
    }

    /// The deliveries so far, which the log then forgets.
    pub fn take_deliveries(&mut self) -> Vec<Delivery> {
        std::mem::take(&mut self.deliveries)
    }

    /// Starts the presentation at the first step of the first slide.
    pub fn start(&mut self) {
        if self.current.is_none() && !self.slides.is_empty() {
            self.go_to(0, 1);
        }
    }

    /// Moves to a step of a slide, steps counted from 1; whether it moved.
    /// A slide or step that does not exist moves nowhere.
    pub fn go_to(&mut self, slide: usize, step: u32) -> bool {
        let Some(steps) = self.slides.get(slide).map(|s| s.steps) else {
            return false;
        };
        if step == 0 || step > steps || self.current == Some((slide, step)) {
            return false;
        }
        if let Some((old, old_step)) = self.current {
            let leaving = old != slide;
            for id in self.on_slide(old) {
                self.send(id, Event::StepLeave(old_step));
                if leaving {
                    self.send(id, Event::SlideLeave);
                }
            }
            if leaving {
                self.focus = None;
                self.capture = None;
            }
        }
        self.current = Some((slide, step));
        for id in self.on_slide(slide) {
            self.send(id, Event::StepEnter(step));
        }
        true
    }

    /// Moves to the next step, or to the first step of the next slide;
    /// whether it moved.
    pub fn forward(&mut self) -> bool {
        match self.current {
            None => {
                self.start();
                self.current.is_some()
            }
            Some((slide, step)) if step < self.slides[slide].steps => self.go_to(slide, step + 1),
            Some((slide, _)) => self.go_to(slide + 1, 1),
        }
    }

    /// Moves to the step before, or to the last step of the slide before;
    /// whether it moved.
    pub fn back(&mut self) -> bool {
        match self.current {
            Some((slide, step)) if step > 1 => self.go_to(slide, step - 1),
            Some((slide, _)) if slide > 0 => self.go_to(slide - 1, self.slides[slide - 1].steps),
            _ => false,
        }
    }

    /// Pointer input at a point of the current slide.
    pub fn pointer(&mut self, kind: PointerKind, pos: Point) {
        let hit = self.hit(pos);
        let target = match kind {
            PointerKind::Down => {
                self.capture = hit;
                hit
            }
            PointerKind::Move => self.capture.or(hit),
            PointerKind::Up => self.capture.take().or(hit),
            PointerKind::Click => {
                self.focus = hit;
                hit
            }
            _ => hit,
        };
        if let Some(id) = target {
            let origin = self.placements[&id].rect.origin;
            let pos = Point::new(pos.x - origin.x, pos.y - origin.y);
            self.send(id, Event::Pointer { kind, pos });
        }
    }

    /// A key, delivered to the focused element if there is one.
    pub fn key(&mut self, key: Key) {
        if let Some(id) = self.focus {
            self.send(id, Event::Key(key));
        }
    }

    /// Moves the focus to the next element of the current slide (Tab), or
    /// the one before (Shift+Tab), round from the last to the first.
    pub fn tab(&mut self, backwards: bool) {
        let Some((slide, _)) = self.current else {
            return;
        };
        let elements = self.on_slide(slide);
        if elements.is_empty() {
            return;
        }
        let at = self
            .focus
            .and_then(|focus| elements.iter().position(|&id| id == focus));
        let n = elements.len();
        let next = match (at, backwards) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        self.focus = Some(elements[next]);
    }

    /// Moves the session clock to a time, unless it is earlier than the
    /// clock's, and delivers the ticks that are due by then.
    pub fn advance_to(&mut self, time: SessionTime) {
        let now = self.runtime.advance_to(time);
        let due: Vec<ElementId> = self
            .ticks
            .iter()
            .filter(|&(_, &at)| at <= now)
            .map(|(&id, _)| id)
            .collect();
        for id in due {
            // A tick delivered earlier in this loop may have changed this
            // element's rate through a bound value.
            let Some(at) = self.ticks.remove(&id) else {
                continue;
            };
            if at > now {
                self.ticks.insert(id, at);
                continue;
            }
            self.send(id, Event::Tick(now));
            if let Some(rate) = self.runtime.tick_rate(id) {
                let next = at.after(rate);
                let next = if next > now { next } else { now.after(rate) };
                self.ticks.insert(id, next);
            }
        }
    }

    /// The elements on a slide, in the order they were added.
    fn on_slide(&self, slide: usize) -> Vec<ElementId> {
        self.order
            .iter()
            .copied()
            .filter(|id| self.placements[id].slide == slide)
            .collect()
    }

    /// The element under a point of the current slide: the last added
    /// whose box holds it.
    fn hit(&self, pos: Point) -> Option<ElementId> {
        let (slide, _) = self.current?;
        self.order.iter().rev().copied().find(|id| {
            let placement = &self.placements[id];
            let rect = placement.rect;
            placement.slide == slide
                && pos.x >= rect.origin.x
                && pos.y >= rect.origin.y
                && pos.x < rect.origin.x + rect.size.width
                && pos.y < rect.origin.y + rect.size.height
        })
    }

    /// The values an element publishes now.
    fn values(&self, id: ElementId) -> EcoVec<(Name, Value)> {
        self.runtime
            .view(id)
            .map(|view| view.values)
            .unwrap_or_default()
    }

    /// Starts or stops an element's ticks after its state changed: a rate
    /// it gains starts them a rate from now, and one it loses stops them.
    fn schedule(&mut self, id: ElementId) {
        match self.runtime.tick_rate(id) {
            Some(rate) => {
                let now = self.runtime.now();
                self.ticks.entry(id).or_insert_with(|| now.after(rate));
            }
            None => {
                self.ticks.remove(&id);
            }
        }
    }

    /// Delivers an event to an element and then, for each value it
    /// publishes anew, `Input` to the elements that bind it, and so on, up
    /// to [`MAX_CASCADE`] events.
    fn send(&mut self, id: ElementId, event: Event) {
        let mut queue = std::collections::VecDeque::from([(id, event)]);
        let mut sent = 0;
        while let Some((id, event)) = queue.pop_front() {
            if sent == MAX_CASCADE {
                break;
            }
            sent += 1;
            let changed = self.runtime.deliver(id, &event);
            self.deliveries.push(Delivery { element: id, event });
            if changed != Some(true) {
                continue;
            }
            self.schedule(id);
            let values = self.values(id);
            let before = self
                .published
                .insert(id, values.clone())
                .unwrap_or_default();
            for (name, value) in values.iter() {
                if before.iter().any(|(n, v)| n == name && v == value) {
                    continue;
                }
                for &target in &self.order {
                    for binding in self.placements[&target].bindings.iter() {
                        if binding.source == id && binding.value == *name {
                            queue.push_back((
                                target,
                                Event::Input {
                                    name: binding.name.clone(),
                                    value: value.clone(),
                                },
                            ));
                        }
                    }
                }
            }
        }
    }
}
