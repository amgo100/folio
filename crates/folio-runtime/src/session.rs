//! Event delivery in a live session (SPEC §10.5): steps and slides, pointer
//! input with capture, keys to the focused element, focus by Tab and by a
//! click, ticks at each element's rate, and bound values.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use ecow::{EcoString, EcoVec};
use folio_component::{
    Abs, Event, Instance, Key, Name, Point, PointerKind, Rect, SessionTime, Value, View,
    published_value,
};

use crate::runtime::{Behaviour, ElementId, Runtime};

mod links;
mod mirror;
mod triggers;

pub use self::links::Link;
pub use self::mirror::MirrorItem;
use self::triggers::Triggers;
pub use self::triggers::{PAUSED, Retrigger, Start, Timeline, TimelineRun};

/// How far the pointer moves between its press and its click, in points,
/// before the press is a drag.
const DRAG: f64 = 3.0;

/// The most events one report of the host (a move, pointer input, a key,
/// the clock moving on, an element added) may deliver, those it sets off
/// through bound values included: a value that an element publishes in
/// answer to another's, in a cycle, stops there rather than running for
/// ever, and [`Session::cut_cascades`] counts it.
pub const MAX_CASCADE: usize = 1024;

/// A slide of the session, as the runtime needs it: how many steps it has.
///
/// It is `#[non_exhaustive]`: build one with [`Slide::new`].
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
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

/// Where something stands on the pages of its slide: a slide longer than
/// its page takes several at a step, shown one after the other (SPEC
/// §11.4, D-2044-1).
///
/// The default stands on the first page, where its box says, on every step.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Standing {
    /// Each step, counted from 1, that it stands elsewhere on than on the
    /// first page at its own box, with the pages of the step, counted from
    /// 0, and its box on each: more than one where it breaks across pages,
    /// none on a step that does not show it.
    steps: EcoVec<(u32, EcoVec<(usize, Rect)>)>,
}

impl Standing {
    /// Where it stands on the steps listed, counted from 1: its box on each
    /// page of the step it is on, the pages counted from 0; no page on a
    /// step that does not show it. On any other step it stands on the first
    /// page at its own box.
    pub fn new(
        steps: impl IntoIterator<Item = (u32, impl IntoIterator<Item = (usize, Rect)>)>,
    ) -> Self {
        Self {
            steps: steps
                .into_iter()
                .map(|(step, pages)| (step, pages.into_iter().collect()))
                .collect(),
        }
    }

    /// The first page it stands on at a step, counted from 0, and its box
    /// there, for a box that is `rect` where nothing says otherwise; `None`
    /// on a step that does not show it.
    pub fn at(&self, step: u32, rect: Rect) -> Option<(usize, Rect)> {
        match self.steps.iter().find(|(s, _)| *s == step) {
            Some((_, pages)) => pages.first().copied(),
            None => Some((0, rect)),
        }
    }

    /// Its box on page `part` of a step, as [`Standing::at`]; `None` where
    /// it does not stand on that page.
    pub fn on(&self, step: u32, part: usize, rect: Rect) -> Option<Rect> {
        match self.steps.iter().find(|(s, _)| *s == step) {
            Some((_, pages)) => {
                let mut pages = pages.iter();
                pages.find(|(on, _)| *on == part).map(|(_, rect)| *rect)
            }
            None => (part == 0).then_some(rect),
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
    /// How much of the box's foot is a track drawn below what the element
    /// shows, as a slider's is: a press there is on this element, although
    /// the box of the next line reaches up into it (D-2027-1).
    pub track: Abs,
    /// The values it binds with `bind:`.
    pub bindings: EcoVec<Binding>,
    /// The values of its own that are linked with another element's.
    pub links: EcoVec<Link>,
    /// Its start condition, which the session evaluates (SPEC §10.3);
    /// `None` for an element that the core never triggers.
    pub start: Option<Start>,
    /// What a repeated trigger does.
    pub retrigger: Retrigger,
    /// The steps of its slide on which it is hidden (SPEC §10.6, "Hidden
    /// inputs"), counted from 1: there it takes no pointer input and no
    /// focus, and the elements that bind its values, and live regions,
    /// see their defaults while it keeps its own. An element the variant
    /// hides is not placed at all.
    pub hidden: EcoVec<u32>,
    /// The page of its slide it stands on, step by step. On another page
    /// of the step shown it takes no pointer input and no focus, but keeps
    /// its values for the elements and live regions that read them, as it
    /// is only out of sight (D-2044-1).
    pub standing: Standing,
    /// Its name in the accessible mirror (SPEC §10.6), such as the plain
    /// text of an input's `label`, or its `name` without one; `None` for
    /// none.
    pub label: Option<EcoString>,
}

impl Placement {
    /// An element on a slide in a box, binding nothing.
    pub fn new(slide: usize, rect: Rect) -> Self {
        Self {
            slide,
            rect,
            track: Abs::zero(),
            bindings: EcoVec::new(),
            links: EcoVec::new(),
            start: None,
            retrigger: Retrigger::Restart,
            hidden: EcoVec::new(),
            standing: Standing::default(),
            label: None,
        }
    }

    /// The same, hidden on some steps of its slide.
    pub fn hidden_on(mut self, steps: impl IntoIterator<Item = u32>) -> Self {
        for step in steps {
            if !self.hidden.contains(&step) {
                self.hidden.push(step);
            }
        }
        self
    }

    /// The same, with a track of a height at the foot of its box.
    pub fn track(mut self, height: Abs) -> Self {
        self.track = height;
        self
    }

    /// The same, with its name in the accessible mirror.
    pub fn labelled(mut self, label: impl Into<EcoString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The same, on the pages of its slide that `standing` says.
    pub fn standing(mut self, standing: Standing) -> Self {
        self.standing = standing;
        self
    }

    /// The first page of its slide it stands on at a step, counted from 0,
    /// and its box there; `None` on a step that hides it.
    pub fn on_step(&self, step: u32) -> Option<(usize, Rect)> {
        let at = self.standing.at(step, self.rect)?;
        (!self.is_hidden_on(step)).then_some(at)
    }

    /// Its box on page `part` of a step, counted from 0; `None` where it
    /// does not stand on that page, or the step hides it.
    pub fn on_page(&self, step: u32, part: usize) -> Option<Rect> {
        let rect = self.standing.on(step, part, self.rect)?;
        (!self.is_hidden_on(step)).then_some(rect)
    }

    /// Whether it is hidden on a step of its slide.
    pub fn is_hidden_on(&self, step: u32) -> bool {
        self.hidden.contains(&step)
    }

    /// The same, started by a start condition.
    pub fn start(mut self, start: Start) -> Self {
        self.start = Some(start);
        self
    }

    /// The same, with what a repeated trigger does.
    pub fn retrigger(mut self, retrigger: Retrigger) -> Self {
        self.retrigger = retrigger;
        self
    }

    /// The same, binding a value.
    pub fn bind(mut self, binding: Binding) -> Self {
        self.bindings.push(binding);
        self
    }

    /// The same, with a value of its own linked with another element's.
    pub fn link(mut self, link: Link) -> Self {
        self.links.push(link);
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
///   `Down` until `Up`, a move to another step, or the element's
///   replacement, removal or hiding (by `add` or a recompile), to the
///   element that the `Down` was over, which has captured the pointer, in
///   the element's box coordinates. An `Up` after such a release goes to
///   the element under the pointer, which may not have seen the `Down`.
/// - A `Down` focuses the element it is over, which keeps the focus
///   wherever the pointer is let go; Tab moves the focus through the
///   current slide's elements in the order they were added. Keys go only
///   to the focused element. When the focus moves, the element that loses
///   it gets `Focus(false)` and then the one that gains it `Focus(true)`,
///   before the pointer input; leaving a slide takes the focus away the
///   same way, before `StepLeave`.
/// - A click belongs to the press that began it: it reaches the element
///   under the pointer only where the last `Down` was over that element
///   too, as a browser also sends a click where a captured drag ends. One
///   whose `Down` was beside every element takes the focus away. A click
///   without a `Down` since the last one focuses the element under it, or
///   none, and reaches it.
/// - An element gets the size of its reserved box as `Resize` when it is
///   added, before any other event.
/// - The session clock moves only forward; each time it moves, every
///   element whose tick is due gets one `Tick` with the clock's time, and
///   its next tick is due a tick rate later. A rate that changes takes
///   effect from the change.
/// - When an element's published value changes, every element that binds
///   it gets `Input`, after the events the host's report sent. An element
///   added binding a value that is not at its default gets it the same
///   way.
/// - Start conditions (SPEC §10.3): entering step `n` moving forward
///   triggers the elements and timelines of the slide that start
///   `on-step(n)` and are not running or paused; a click triggers the
///   element and the timeline under it that start `on-click`; a press
///   count that goes up triggers those that start `on(<label>)` of its
///   element; the start key triggers the current slide's waiting `manual`
///   ones, or, with none waiting, acts as the pause key, which pauses or
///   resumes the slide. `retrigger` decides whether a trigger reaches one
///   that is running or paused.
///
/// - An element hidden on the step shown ([`Placement::hidden`], SPEC
///   §10.6) takes no pointer input and no focus: Tab passes it, and a
///   step that hides the focused element takes the focus away, before
///   `StepLeave`. It keeps its own state, but the elements that bind its
///   values see their defaults ([`Session::seen_value`]), and get `Input`
///   with them when the step hides it and with its own once a step shows
///   it again, after the move's events.
/// - Any move to another step or slide releases the pointer, so a drag
///   ends with the step: the captured element gets `StepLeave` and no
///   `Move` after it.
/// - Moving to another page of the step shown ([`Session::go_to_part`],
///   SPEC §11.4) is no step change and sends no step events; it releases
///   the pointer, and takes the focus away from an element that is not on
///   the page. An `on-step(n)` start of something that stands on another
///   page of step `n` than the one shown first waits until its page is
///   shown, or until the presentation moves on to a later step.
///
/// Every delivery is recorded in order ([`Session::deliveries`]), and so is
/// what the host reports ([`Session::log`]), so that the session can be
/// replayed exactly. Both records grow with every tick, so a host that
/// replays nothing makes its session with [`Session::unrecorded`], and one
/// that records a long session takes them from time to time
/// ([`Session::take_deliveries`], [`Session::take_log`]).
#[derive(Debug, Clone)]
pub struct Session {
    runtime: Runtime,
    slides: Vec<Slide>,
    placements: BTreeMap<ElementId, Placement>,
    order: Vec<ElementId>,
    current: Option<(usize, u32)>,
    /// The page of the step shown, counted from 0.
    part: usize,
    focus: Option<ElementId>,
    capture: Option<ElementId>,
    /// What the last `Down` was over, an element or none, until the click
    /// that ends the press; `None` where no press waits for its click.
    pressed: Option<Option<ElementId>>,
    /// Where the last `Down` was, and whether the pointer was dragged since.
    dragged: Option<(Point, bool)>,
    ticks: BTreeMap<ElementId, (SessionTime, Duration)>,
    published: BTreeMap<ElementId, EcoVec<(Name, Value)>>,
    seen: BTreeMap<ElementId, EcoVec<(Name, Value)>>,
    deliveries: Vec<Delivery>,
    cut: u64,
    triggers: Triggers,
    log: EventLog,
    /// Whether the deliveries and the host's reports are recorded.
    recorded: bool,
}

impl Session {
    /// A session of slides, with no elements, not yet started, that
    /// records its deliveries and what the host reports, for a replay.
    pub fn new(slides: impl IntoIterator<Item = Slide>) -> Self {
        let slides: Vec<Slide> = slides.into_iter().collect();
        Self {
            runtime: Runtime::new(),
            log: EventLog {
                slides: slides.clone(),
                inputs: Vec::new(),
            },
            slides,
            placements: BTreeMap::new(),
            order: Vec::new(),
            current: None,
            part: 0,
            focus: None,
            capture: None,
            pressed: None,
            dragged: None,
            ticks: BTreeMap::new(),
            published: BTreeMap::new(),
            seen: BTreeMap::new(),
            deliveries: Vec::new(),
            cut: 0,
            triggers: Triggers::default(),
            recorded: true,
        }
    }

    /// The same session, that records nothing: its memory does not grow
    /// with its length, and [`Session::deliveries`] and [`Session::log`]
    /// stay empty.
    pub fn unrecorded(slides: impl IntoIterator<Item = Slide>) -> Self {
        Self {
            recorded: false,
            ..Self::new(slides)
        }
    }

    /// Records what the host reported, where the session is recorded.
    fn record(&mut self, input: impl FnOnce() -> HostInput) {
        if self.recorded {
            self.log.inputs.push(input());
        }
    }

    /// Records a delivery, where the session is recorded.
    fn log_delivery(&mut self, element: ElementId, event: Event) {
        if self.recorded {
            self.deliveries.push(Delivery { element, event });
        }
    }

    /// Adds a dynamic element where it stands; one added before under the
    /// number is replaced, state and all. Elements are added in document
    /// order, which is the order of focus and of painting: a later element
    /// lies above an earlier one.
    ///
    /// An element gets `Resize` with its box's size first. One that
    /// replaces the element that captured the pointer releases it, as its
    /// state never saw the `Down`. One added on the current slide gets
    /// `Focus(true)` if it replaces the focused element, and `StepEnter`
    /// for the step shown; one that binds a value not at its default gets
    /// `Input` with it; and the elements that bind a value the element
    /// publishes differently from the one it replaced get `Input`.
    pub fn add(
        &mut self,
        id: ElementId,
        behaviour: Behaviour,
        fields: Instance,
        placement: Placement,
    ) {
        self.record(|| HostInput::Add {
            id,
            behaviour: behaviour.clone(),
            fields: fields.clone(),
            placement: Box::new(placement.clone()),
        });
        self.runtime.insert(id, behaviour, fields);
        self.forget_triggers(id);
        let slide = placement.slide;
        if self.placements.insert(id, placement).is_none() {
            self.order.push(id);
        }
        self.ticks.remove(&id);
        self.schedule(id);
        // The state is new, so the element learns its box first, and keeps
        // the focus only where it stays on the current slide.
        let mut events = vec![(id, Event::Resize(self.placements[&id].rect.size))];
        // A new state never saw the `Down` of a drag.
        if self.capture == Some(id) {
            self.capture = None;
        }
        match self.current {
            Some((current, step)) if current == slide => {
                if self.focus == Some(id) {
                    if !self.is_on_page(id, step) {
                        self.focus = None;
                    } else {
                        events.push((id, Event::Focus(true)));
                    }
                }
                events.push((id, Event::StepEnter(step)));
            }
            _ => {
                if self.focus == Some(id) {
                    self.focus = None;
                }
            }
        }
        events.extend(self.bound_inputs(id));
        // Binders of a new element hold its defaults already.
        let before = self
            .published
            .remove(&id)
            .unwrap_or_else(|| self.defaults(id));
        let mut queue = VecDeque::from(events);
        self.set_given(id, &mut queue);
        self.publish(id, &before, &mut queue);
        self.cascade(queue);
    }

    /// Takes in a recompiled presentation (SPEC §10.5, "Persistence"): its
    /// slides, its dynamic elements in document order, numbered by node
    /// identity so that an element the edit kept has the number it had,
    /// and the new number of the slide shown, which the host follows by
    /// the slide's identity (`None` for a slide the edit removed).
    ///
    /// An element kept with the behaviour of the same element of the same
    /// component, at the same version, keeps its state, its ticks and its
    /// focus, with its new fields and place, its state brought within the
    /// new fields by its behaviour's `settle` before any event the
    /// recompile sends it, so that a value an edit clamped stays clamped
    /// after a later edit: editing a slide during a lesson does not reset
    /// a running timer. A new element, or one whose
    /// behaviour changed, starts in its behaviour's initial state; an
    /// element the edit removed is dropped. The presentation stays on its
    /// slide, at its step or the last that still exists; where its slide
    /// went, it stands at the first step of the slide now at its old
    /// number, or the last slide. An element that comes onto the slide
    /// shown gets `StepEnter`, one that leaves it `StepLeave` and
    /// `SlideLeave`, and one that stays on it while the step changes
    /// `StepLeave` and `StepEnter`; elements that bind a value that
    /// changed, or that bind a value anew, get `Input`, as when elements
    /// are added. Before those events, an element in its initial state, or
    /// whose box changed size, gets `Resize`; the focused element gets
    /// `Focus(false)` if it leaves the slide shown or a step that hides it,
    /// and `Focus(true)` if it stays there in its initial state. The
    /// captured element keeps the pointer only where it stays, kept and
    /// shown, at the step it was hearing: one that starts afresh, moves to
    /// another step, leaves the slide shown or stays at a step that hides
    /// it releases it.
    pub fn recompile(
        &mut self,
        slides: impl IntoIterator<Item = Slide>,
        elements: impl IntoIterator<Item = Entry>,
        shown: Option<usize>,
    ) {
        let slides: Vec<Slide> = slides.into_iter().collect();
        let elements: Vec<Entry> = elements.into_iter().collect();
        self.record(|| HostInput::Recompile {
            slides: slides.clone(),
            elements: elements.clone(),
            shown,
        });
        // The step each element was hearing, if it was on the slide shown.
        let heard: BTreeMap<ElementId, u32> = match self.current {
            Some((slide, step)) => self
                .placements
                .iter()
                .filter(|(_, p)| p.slide == slide)
                .map(|(&id, _)| (id, step))
                .collect(),
            None => BTreeMap::new(),
        };
        self.slides = slides;
        let was_shown = self.current;
        let starts = self.starts();
        self.current = match self.current {
            _ if self.slides.is_empty() => None,
            None => None,
            Some((old, step)) => Some(match shown.filter(|&s| s < self.slides.len()) {
                Some(slide) => (slide, step.min(self.slides[slide].steps)),
                None => (old.min(self.slides.len() - 1), 1),
            }),
        };
        // At the page it was on, which the host then settles by the layout
        // of the recompiled slide ([`Session::go_to_part`]).
        let stays = match (was_shown, self.current) {
            (Some((_, a)), Some((_, b))) => {
                a == b && shown.is_some_and(|slide| slide < self.slides.len())
            }
            _ => false,
        };
        if !stays {
            self.part = 0;
            self.forget_late_triggers();
        }

        // Each number once, at its first entry.
        let mut seen = BTreeMap::new();
        let elements: Vec<Entry> = elements
            .into_iter()
            .filter(|e| seen.insert(e.id, ()).is_none())
            .collect();
        for id in self.order.clone() {
            if !seen.contains_key(&id) {
                self.runtime.remove(id);
                self.placements.remove(&id);
                self.ticks.remove(&id);
                self.published.remove(&id);
                self.seen.remove(&id);
            }
        }
        self.order = elements.iter().map(|e| e.id).collect();

        let mut fresh = Vec::new();
        let mut resized = Vec::new();
        let mut rebound = Vec::new();
        for entry in elements {
            let Entry {
                id,
                behaviour,
                fields,
                placement,
            } = entry;
            let same = self
                .runtime
                .behaviour(id)
                .is_some_and(|b| b.same_as(&behaviour));
            if same {
                self.runtime.update(id, behaviour, fields);
                // The kept state, brought within the new fields before
                // any event of the recompile reaches it.
                self.runtime.settle(id);
            } else {
                self.runtime.insert(id, behaviour, fields);
                self.ticks.remove(&id);
                fresh.push(id);
            }
            let size_before = self.placements.get(&id).map(|p| p.rect.size);
            if !same || size_before != Some(placement.rect.size) {
                resized.push(id);
            }
            let bindings_before = self.placements.get(&id).map(|p| p.bindings.clone());
            if !same || bindings_before.as_ref() != Some(&placement.bindings) {
                rebound.push(id);
            }
            self.placements.insert(id, placement);
            self.schedule(id);
        }

        let mut events = Vec::new();
        for &id in &self.order {
            let before = if fresh.contains(&id) {
                None
            } else {
                heard.get(&id).copied()
            };
            let after = self
                .current
                .filter(|&(slide, _)| self.placements[&id].slide == slide)
                .map(|(_, step)| step);
            if resized.contains(&id) {
                events.push((id, Event::Resize(self.placements[&id].rect.size)));
            }
            // A new state never saw the `Down` of the drag.
            if fresh.contains(&id) && self.capture == Some(id) {
                self.capture = None;
            }
            let focused = self.focus == Some(id);
            // Where it stands on the slide shown, but hidden on its step,
            // it gives up the focus as if it had left.
            let visible = after.filter(|&step| self.is_on_page(id, step));
            if focused && visible.is_none() && !fresh.contains(&id) {
                events.push((id, Event::Focus(false)));
            } else if focused && visible.is_some() && fresh.contains(&id) {
                events.push((id, Event::Focus(true)));
            }
            match (before, after) {
                (Some(a), Some(b)) if a != b => {
                    events.push((id, Event::StepLeave(a)));
                    events.push((id, Event::StepEnter(b)));
                    // Another step releases the pointer, as a move does.
                    if self.capture == Some(id) {
                        self.capture = None;
                    }
                }
                (Some(a), None) => {
                    events.push((id, Event::StepLeave(a)));
                    events.push((id, Event::SlideLeave));
                }
                (None, Some(b)) => events.push((id, Event::StepEnter(b))),
                _ => {}
            }
            if visible.is_none() {
                if self.focus == Some(id) {
                    self.focus = None;
                }
                if self.capture == Some(id) {
                    self.capture = None;
                }
            }
        }
        if self
            .focus
            .is_some_and(|id| !self.placements.contains_key(&id))
        {
            self.focus = None;
        }
        if self
            .capture
            .is_some_and(|id| !self.placements.contains_key(&id))
        {
            self.capture = None;
        }
        for &id in &rebound {
            events.extend(self.bound_inputs(id));
        }
        self.recompile_triggers(was_shown, shown, &fresh, &starts);
        let mut queue = VecDeque::from(events);
        for id in self.order.clone() {
            self.set_given(id, &mut queue);
        }
        for id in self.order.clone() {
            // A replaced element's binders hold what it published last; a
            // new one's, its defaults.
            let before = self
                .published
                .remove(&id)
                .unwrap_or_else(|| self.defaults(id));
            self.publish(id, &before, &mut queue);
        }
        // The pauses settle once the timelines stand at their new places
        // ([`Session::set_timelines`]).
        self.deliver_all(queue);
    }

    /// The values an element publishes before anything happens, which the
    /// elements that bind them hold when it is new.
    fn defaults(&self, id: ElementId) -> EcoVec<(Name, Value)> {
        self.runtime
            .signature(id)
            .map(|sig| View::defaults(&sig).values)
            .unwrap_or_default()
    }

    /// `Input` for each value a new element binds that is not at its
    /// default.
    fn bound_inputs(&self, id: ElementId) -> Vec<(ElementId, Event)> {
        let mut events = Vec::new();
        for binding in self.placements[&id].bindings.iter() {
            let Some(value) = self.seen_value(binding.source, binding.value.as_str()) else {
                continue;
            };
            let value = &value;
            let default = self
                .runtime
                .signature(binding.source)
                .and_then(|sig| sig.get(binding.value.as_str()).map(|v| v.default.clone()));
            if default.as_ref() != Some(value) {
                events.push((
                    id,
                    Event::Input {
                        name: binding.name.clone(),
                        value: value.clone(),
                    },
                ));
            }
        }
        events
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

    /// The page of the step shown, counted from 0 ([`Session::go_to_part`]).
    pub fn part(&self) -> usize {
        self.part
    }

    /// The focused element.
    pub fn focus(&self) -> Option<ElementId> {
        self.focus
    }

    /// The element that has captured the pointer.
    pub fn capture(&self) -> Option<ElementId> {
        self.capture
    }

    /// Every delivery so far, in order; none in a session that is not
    /// recorded.
    pub fn deliveries(&self) -> &[Delivery] {
        &self.deliveries
    }

    /// The deliveries so far, which the log then forgets.
    pub fn take_deliveries(&mut self) -> Vec<Delivery> {
        std::mem::take(&mut self.deliveries)
    }

    /// How many reports of the host stopped at [`MAX_CASCADE`] events,
    /// leaving events undelivered; the presenter view warns of them.
    pub fn cut_cascades(&self) -> u64 {
        self.cut
    }

    /// The log of everything the host reported to the session since it
    /// was made or the log was last taken, from which [`EventLog::replay`]
    /// makes the same session again. It is empty in a session that is not
    /// recorded ([`Session::unrecorded`]).
    pub fn log(&self) -> &EventLog {
        &self.log
    }

    /// The log so far, which the session then forgets: a long session
    /// hands its log on in parts this way, as the clock and the pointer add
    /// to it many times a second. Every part carries the slides the session
    /// started with, so only the parts joined in order from the first
    /// ([`EventLog::append`]) replay the session; a later part alone does
    /// not.
    pub fn take_log(&mut self) -> EventLog {
        EventLog {
            slides: self.log.slides.clone(),
            inputs: std::mem::take(&mut self.log.inputs),
        }
    }

    /// Starts the presentation at the first step of the first slide.
    pub fn start(&mut self) {
        self.record(|| HostInput::Start);
        self.start_here();
    }

    fn start_here(&mut self) {
        if self.current.is_none() && !self.slides.is_empty() {
            self.move_to(0, 1, 0);
        }
    }

    /// Moves to the first page of a step of a slide, steps counted from 1;
    /// whether it moved. A slide or step that does not exist moves nowhere.
    pub fn go_to(&mut self, slide: usize, step: u32) -> bool {
        self.go_to_part(slide, step, 0)
    }

    /// Moves to a page of a step of a slide (SPEC §11.4, D-2044-1), steps
    /// counted from 1 and the pages of a step from 0; whether it moved. The
    /// host knows how many pages a step has, and the session takes the page
    /// as it is given. A slide or step that does not exist moves nowhere.
    pub fn go_to_part(&mut self, slide: usize, step: u32, part: usize) -> bool {
        self.record(|| HostInput::GoTo { slide, step, part });
        self.move_to(slide, step, part)
    }

    /// Shows another page of the step shown: no element leaves the step.
    fn turn_to(&mut self, step: u32, part: usize) -> bool {
        let turns = self.part != part;
        self.part = part;
        // What waits for this page starts, also where a recompile brought
        // it onto the page already shown.
        if !turns {
            let mut events = VecDeque::new();
            self.late_triggers(Some(part), &mut events);
            self.cascade(events);
            return false;
        }
        self.capture = None;
        let mut events = VecDeque::new();
        if self.focus.is_some_and(|id| !self.is_on_page(id, step)) {
            self.move_focus(None, &mut events);
        }
        self.late_triggers(Some(part), &mut events);
        self.cascade(events);
        true
    }

    fn move_to(&mut self, slide: usize, step: u32, part: usize) -> bool {
        let Some(steps) = self.slides.get(slide).map(|s| s.steps) else {
            return false;
        };
        if step == 0 || step > steps {
            return false;
        }
        if self.current == Some((slide, step)) {
            return self.turn_to(step, part);
        }
        // The steps entered moving forward, those a jump passes included.
        let entered = match self.current {
            Some((old, old_step)) if old == slide => (step > old_step).then_some(old_step + 1),
            Some(old) => ((slide, step) > old).then_some(1),
            None => Some(1),
        };
        self.part = part;
        let mut events = VecDeque::new();
        // What was still to start on another page of the step left starts
        // as a step passed does, or not at all where the slide is left or
        // gone back in.
        let passed = self
            .current
            .is_some_and(|(old, old_step)| old == slide && step > old_step);
        if passed {
            self.late_triggers(None, &mut events);
        } else {
            self.forget_late_triggers();
        }
        let mut revealed = Vec::new();
        if let Some((old, old_step)) = self.current {
            let leaving = old != slide;
            // The focus leaves an element that the step entered hides, or
            // that stands on another page of it, as it leaves a slide; any
            // move releases the pointer, ending a drag.
            let unfocus = self.focus.is_some_and(|id| !self.is_on_page(id, step));
            if leaving || unfocus {
                self.move_focus(None, &mut events);
            }
            self.capture = None;
            if leaving {
                revealed = self.on_slide(old);
            }
            let elements = self.on_slide(old);
            events.extend(elements.iter().map(|&id| (id, Event::StepLeave(old_step))));
            if leaving {
                events.extend(elements.iter().map(|&id| (id, Event::SlideLeave)));
            }
        }
        self.current = Some((slide, step));
        events.extend(
            self.on_slide(slide)
                .into_iter()
                .map(|id| (id, Event::StepEnter(step))),
        );
        if let Some(first) = entered {
            self.step_triggers(slide, first..=step, &mut events);
        }
        // What the binders of an element that the step hid or showed see
        // changes, after the move's own events.
        revealed.extend(self.on_slide(slide));
        for id in revealed {
            self.publish_seen(id, &mut events);
        }
        // So do those linked with it, which the region shows at the same.
        for id in self.on_slide(slide) {
            self.set_given(id, &mut events);
        }
        self.cascade(events);
        true
    }

    /// Moves to the first page of the next step, or of the first step of the
    /// next slide; whether it moved. A host whose slides may take several
    /// pages works out the next one itself and moves with
    /// [`Session::go_to_part`].
    pub fn forward(&mut self) -> bool {
        self.record(|| HostInput::Forward);
        match self.current {
            None => {
                self.start_here();
                self.current.is_some()
            }
            Some((slide, step)) if step < self.slides[slide].steps => {
                self.move_to(slide, step + 1, 0)
            }
            Some((slide, _)) => self.move_to(slide + 1, 1, 0),
        }
    }

    /// Moves to the first page of the step before, or of the last step of the
    /// slide before; whether it moved.
    pub fn back(&mut self) -> bool {
        self.record(|| HostInput::Back);
        match self.current {
            Some((slide, step)) if step > 1 => self.move_to(slide, step - 1, 0),
            Some((slide, _)) if slide > 0 => {
                self.move_to(slide - 1, self.slides[slide - 1].steps, 0)
            }
            _ => false,
        }
    }

    /// Pointer input at a point of the current slide.
    pub fn pointer(&mut self, kind: PointerKind, pos: Point) {
        self.record(|| HostInput::Pointer { kind, pos });
        let hit = self.hit(pos);
        let mut events = VecDeque::new();
        // Whether a click is one of what is under it: a drag that ends
        // elsewhere than it began clicks nothing.
        let mut clicks = kind == PointerKind::Click;
        let target = match kind {
            PointerKind::Down => {
                self.capture = hit;
                self.pressed = Some(hit);
                self.dragged = Some((pos, false));
                if hit.is_some() {
                    self.move_focus(self.pressable(hit), &mut events);
                }
                hit
            }
            PointerKind::Move => {
                if let Some((from, dragged)) = &mut self.dragged {
                    let (x, y) = ((pos.x - from.x).to_pt(), (pos.y - from.y).to_pt());
                    *dragged |= x.abs().max(y.abs()) > DRAG;
                }
                self.capture.or(hit)
            }
            PointerKind::Up => self.capture.take().or(hit),
            PointerKind::Click => {
                let pressed = self.pressed.take().unwrap_or(hit);
                clicks = pressed == hit;
                if clicks || pressed.is_none() {
                    self.move_focus(self.pressable(pressed), &mut events);
                }
                hit.filter(|_| clicks)
            }
            _ => hit,
        };
        if let Some(id) = target {
            let placement = &self.placements[&id];
            let step = self.current.map_or(1, |(_, step)| step);
            let shown = placement.on_page(step, self.part);
            let origin = shown.unwrap_or(placement.rect).origin;
            let local = Point::new(pos.x - origin.x, pos.y - origin.y);
            events.push_back((id, Event::Pointer { kind, pos: local }));
        }
        if clicks {
            let dragged = self.dragged.take().is_some_and(|(_, dragged)| dragged);
            self.click_triggers(hit, pos, dragged, &mut events);
        }
        self.cascade(events);
    }

    /// A key, delivered to the focused element if there is one.
    pub fn key(&mut self, key: Key) {
        self.record(|| HostInput::Key(key));
        if let Some(id) = self.focus {
            self.cascade(VecDeque::from([(id, Event::Key(key))]));
        }
    }

    /// Moves the focus to the next element of the current slide (Tab), or
    /// the one before (Shift+Tab), round from the last to the first.
    pub fn tab(&mut self, backwards: bool) {
        self.record(|| HostInput::Tab { backwards });
        let Some((slide, step)) = self.current else {
            return;
        };
        let elements: Vec<ElementId> = self
            .on_slide(slide)
            .into_iter()
            .filter(|&id| self.is_on_page(id, step))
            .collect();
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
        let mut events = VecDeque::new();
        self.move_focus(Some(elements[next]), &mut events);
        self.cascade(events);
    }

    /// Takes the focus away from the focused element, which gets
    /// `Focus(false)`, as Escape does in `folio present`; nothing where no
    /// element has it.
    pub fn blur(&mut self) {
        self.record(|| HostInput::Blur);
        let mut events = VecDeque::new();
        self.move_focus(None, &mut events);
        self.cascade(events);
    }

    /// The element a press on `hit` focuses: none on one that only Tab
    /// gives the focus.
    fn pressable(&self, hit: Option<ElementId>) -> Option<ElementId> {
        hit.filter(|&id| {
            !self
                .runtime
                .signature(id)
                .is_some_and(|signature| signature.focus_by_tab)
        })
    }

    /// Moves the focus to an element, or to none, and queues `Focus(false)`
    /// for the element that loses it and `Focus(true)` for the one that
    /// gains it; nothing if it stays where it is.
    fn move_focus(&mut self, to: Option<ElementId>, queue: &mut VecDeque<(ElementId, Event)>) {
        if self.focus == to {
            return;
        }
        if let Some(old) = self.focus {
            queue.push_back((old, Event::Focus(false)));
        }
        if let Some(new) = to {
            queue.push_back((new, Event::Focus(true)));
        }
        self.focus = to;
    }

    /// Moves the session clock to a time, unless it is earlier than the
    /// clock's, and delivers the ticks that are due by then.
    pub fn advance_to(&mut self, time: SessionTime) {
        self.record(|| HostInput::AdvanceTo(time));
        let now = self.runtime.advance_to(time);
        let due: Vec<(ElementId, SessionTime, Duration)> = self
            .ticks
            .iter()
            .filter(|&(_, &(at, _))| at <= now)
            .map(|(&id, &(at, rate))| (id, at, rate))
            .collect();
        for &(id, ..) in &due {
            self.ticks.remove(&id);
        }
        self.cascade(due.iter().map(|&(id, ..)| (id, Event::Tick(now))).collect());
        for (id, at, rate) in due {
            match self.runtime.tick_rate(id) {
                // The same rate keeps its cadence.
                Some(new) if new == rate => {
                    let next = at.after(rate);
                    let next = if next > now { next } else { now.after(rate) };
                    self.ticks.insert(id, (next, rate));
                }
                Some(new) => {
                    self.ticks.insert(id, (now.after(new), new));
                }
                None => {
                    self.ticks.remove(&id);
                }
            }
        }
    }

    /// Delivers an event that the core works out to an element, such as
    /// `Triggered` when a start condition is met or `Control` from the
    /// presenter (SPEC §10.5), with the `Input` it sets off. `Focus` and
    /// `Resize` are the session's own, which it sends as the focus moves
    /// and boxes change, so it does not deliver them for the host. The
    /// session works out start conditions and the presenter's keys itself
    /// ([`Session::start_key`], [`Session::pause_key`]); a `Control` sent
    /// here holds or releases the element but leaves its slide's paused
    /// flag as it is. An `Embed` reaches only an element on the page shown.
    pub fn deliver(&mut self, id: ElementId, event: Event) {
        self.record(|| HostInput::Deliver {
            id,
            event: event.clone(),
        });
        if matches!(event, Event::Focus(_) | Event::Resize(_)) {
            return;
        }
        // A window's report of an embed that has left the screen since.
        let shown = |(slide, step): (usize, u32)| {
            let placement = self.placements.get(&id);
            placement.is_some_and(|p| p.slide == slide) && self.is_on_page(id, step)
        };
        if matches!(event, Event::Embed(_)) && !self.current.is_some_and(shown) {
            return;
        }
        if self.runtime.contains(id) {
            self.cascade(VecDeque::from([(id, event)]));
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

    /// Whether an element of the slide shown stands on the page shown, were
    /// the step shown `step`.
    fn is_on_page(&self, id: ElementId, step: u32) -> bool {
        self.placements[&id].on_page(step, self.part).is_some()
    }

    /// The element under a point of the current slide: the last added
    /// whose box holds it.
    fn hit(&self, pos: Point) -> Option<ElementId> {
        let (slide, step) = self.current?;
        // The elements there, the last drawn first, each with whether the
        // point is on its track.
        let mut there = self.order.iter().rev().filter_map(|&id| {
            let placement = &self.placements[&id];
            let rect = placement.on_page(step, self.part)?;
            let foot = rect.origin.y + rect.size.height;
            let inside = placement.slide == slide
                && pos.x >= rect.origin.x
                && pos.y >= rect.origin.y
                && pos.x < rect.origin.x + rect.size.width
                && pos.y < foot;
            inside.then(|| (id, pos.y >= foot - placement.track))
        });
        let (first, on_track) = there.next()?;
        if on_track {
            return Some(first);
        }
        let track = there.find(|&(_, on_track)| on_track);
        Some(track.map_or(first, |(id, _)| id))
    }

    /// The values an element publishes now.
    fn values(&self, id: ElementId) -> EcoVec<(Name, Value)> {
        self.runtime
            .view(id)
            .map(|view| view.values)
            .unwrap_or_default()
    }

    /// Starts, moves or stops an element's ticks after its state changed:
    /// a rate it gains, or one that changes, sets its next tick a rate from
    /// now, and one it loses stops them.
    fn schedule(&mut self, id: ElementId) {
        match self.runtime.tick_rate(id) {
            Some(rate) => {
                if self.ticks.get(&id).map(|&(_, r)| r) != Some(rate) {
                    let now = self.runtime.now();
                    self.ticks.insert(id, (now.after(rate), rate));
                }
            }
            None => {
                self.ticks.remove(&id);
            }
        }
    }

    /// Records the values an element publishes now and queues `Input` for
    /// the elements that bind those that differ from `before`.
    fn publish(
        &mut self,
        id: ElementId,
        before: &[(Name, Value)],
        queue: &mut VecDeque<(ElementId, Event)>,
    ) {
        let values = self.values(id);
        self.publish_seen(id, queue);
        self.press_triggers(id, before, &values, queue);
        self.published.insert(id, values);
        self.follow_links(id, before, queue);
    }

    /// Records the values an element's binders see now
    /// ([`Session::seen_value`]) and queues `Input` for the binders of
    /// those that differ from what they saw: the element's defaults where
    /// they saw nothing of it yet.
    fn publish_seen(&mut self, id: ElementId, queue: &mut VecDeque<(ElementId, Event)>) {
        let seen = self.seen_values(id);
        let before = self
            .seen
            .get(&id)
            .cloned()
            .unwrap_or_else(|| self.defaults(id));
        for (name, value) in seen.iter() {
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
        self.seen.insert(id, seen);
    }

    /// Whether an element is hidden where the presentation stands: on a
    /// step of its slide, the slide shown, that hides it.
    pub fn is_hidden(&self, id: ElementId) -> bool {
        match (self.current, self.placements.get(&id)) {
            (Some((slide, step)), Some(placement)) => {
                placement.slide == slide && placement.is_hidden_on(step)
            }
            _ => false,
        }
    }

    /// The values the binders of an element see now: its defaults while
    /// it is hidden, and what it publishes otherwise.
    fn seen_values(&self, id: ElementId) -> EcoVec<(Name, Value)> {
        if self.is_hidden(id) {
            self.defaults(id)
        } else {
            self.values(id)
        }
    }

    /// A published value of an element as the elements that bind it and
    /// the live regions that read it see it now (SPEC §10.6, "Hidden
    /// inputs"): its default while the element is hidden on the step
    /// shown, though the element keeps its own value, which applies again
    /// once it is shown; `None` for an element or a value that the session
    /// does not have, such as an input the variant hides, which regions
    /// see at its default.
    pub fn seen_value(&self, id: ElementId, value: &str) -> Option<Value> {
        if !self.runtime.contains(id) {
            return None;
        }
        let seen = self.seen_values(id);
        published_value(&seen, value).cloned()
    }

    /// Delivers events and what follows from them ([`Session::deliver_all`]),
    /// and lets go of the pauses that have nothing left to hold.
    fn cascade(&mut self, queue: VecDeque<(ElementId, Event)>) {
        self.deliver_all(queue);
        self.settle_pauses();
    }

    /// Delivers events in order and, for each value an element publishes
    /// anew, `Input` to the elements that bind it, after them, up to
    /// [`MAX_CASCADE`] events in all.
    fn deliver_all(&mut self, mut queue: VecDeque<(ElementId, Event)>) {
        let mut sent = 0;
        while let Some((id, event)) = queue.pop_front() {
            if sent == MAX_CASCADE {
                self.cut += 1;
                break;
            }
            sent += 1;
            if self.note_delivery(id, &event) {
                // A timeline, which the session runs itself.
                self.log_delivery(id, event);
                continue;
            }
            let changed = self.runtime.deliver(id, &event);
            self.note_running(id);
            self.log_delivery(id, event);
            if changed != Some(true) {
                continue;
            }
            self.schedule(id);
            let before = self.published.get(&id).cloned().unwrap_or_default();
            self.publish(id, &before, &mut queue);
        }
    }
}

/// A dynamic element of a recompiled presentation ([`Session::recompile`]).
///
/// It is `#[non_exhaustive]`: build one with [`Entry::new`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Entry {
    /// Its number, from its node identity.
    pub id: ElementId,
    /// Its behaviour.
    pub behaviour: Behaviour,
    /// Its fields.
    pub fields: Instance,
    /// Where it stands.
    pub placement: Placement,
}

impl Entry {
    /// An element of a recompiled presentation.
    pub fn new(
        id: ElementId,
        behaviour: Behaviour,
        fields: Instance,
        placement: Placement,
    ) -> Self {
        Self {
            id,
            behaviour,
            fields,
            placement,
        }
    }
}

/// What the host reported to a session, as its [`EventLog`] records it:
/// one entry per call of the session's methods that the host made.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum HostInput {
    /// [`Session::add`].
    Add {
        /// The element's number.
        id: ElementId,
        /// Its behaviour.
        behaviour: Behaviour,
        /// Its fields.
        fields: Instance,
        /// Where it stands.
        placement: Box<Placement>,
    },
    /// [`Session::recompile`].
    Recompile {
        /// The recompiled slides.
        slides: Vec<Slide>,
        /// The recompiled elements.
        elements: Vec<Entry>,
        /// The new number of the slide shown.
        shown: Option<usize>,
    },
    /// [`Session::start`].
    Start,
    /// [`Session::go_to`] and [`Session::go_to_part`].
    GoTo {
        /// The slide.
        slide: usize,
        /// The step.
        step: u32,
        /// The page of the step.
        part: usize,
    },
    /// [`Session::forward`].
    Forward,
    /// [`Session::back`].
    Back,
    /// [`Session::pointer`].
    Pointer {
        /// What the pointer did.
        kind: PointerKind,
        /// Where, on the slide.
        pos: Point,
    },
    /// [`Session::key`].
    Key(Key),
    /// [`Session::tab`].
    Tab {
        /// Whether backwards (Shift+Tab).
        backwards: bool,
    },
    /// [`Session::blur`].
    Blur,
    /// [`Session::advance_to`].
    AdvanceTo(SessionTime),
    /// [`Session::deliver`].
    Deliver {
        /// The element.
        id: ElementId,
        /// The event.
        event: Event,
    },
    /// [`Session::set_timelines`].
    Timelines(Vec<(ElementId, Timeline)>),
    /// [`Session::start_key`].
    StartKey,
    /// [`Session::pause_key`].
    PauseKey,
}

/// The log of a session (SPEC §10.5, "Reproducible"): the slides it started
/// with and every
/// report of the host, in order: the elements added, moves, pointer input,
/// keys, Tab, the clock moving on and the events the core delivered. Every
/// event an element receives follows from these by the session's rules,
/// and behaviours read no clock, so replaying the log makes the same
/// session: the same deliveries, states and views, and so the same
/// renderings.
#[derive(Debug, Clone, Default)]
pub struct EventLog {
    /// The slides of the session.
    pub slides: Vec<Slide>,
    /// What the host reported, in order.
    pub inputs: Vec<HostInput>,
}

impl EventLog {
    /// Joins a later part of the same session's log to this one.
    pub fn append(&mut self, later: EventLog) {
        self.inputs.extend(later.inputs);
    }

    /// A fresh session that has received the log's reports: its
    /// deliveries are all those the reports made, including any the host
    /// has taken from the session since.
    pub fn replay(&self) -> Session {
        let mut session = Session::new(self.slides.iter().copied());
        for input in &self.inputs {
            session.apply(input);
        }
        session
    }

    /// Replays the log, calling `frame` with the session after each report
    /// (a renderer of the session's views, say), and returns what it gave.
    pub fn replay_with<R>(&self, mut frame: impl FnMut(&Session) -> R) -> Vec<R> {
        let mut session = Session::new(self.slides.iter().copied());
        self.inputs
            .iter()
            .map(|input| {
                session.apply(input);
                frame(&session)
            })
            .collect()
    }
}

impl Session {
    /// Applies one report of a log, recording it again.
    fn apply(&mut self, input: &HostInput) {
        match input.clone() {
            HostInput::Add {
                id,
                behaviour,
                fields,
                placement,
            } => self.add(id, behaviour, fields, *placement),
            HostInput::Recompile {
                slides,
                elements,
                shown,
            } => self.recompile(slides, elements, shown),
            HostInput::Start => self.start(),
            HostInput::GoTo { slide, step, part } => {
                self.go_to_part(slide, step, part);
            }
            HostInput::Forward => {
                self.forward();
            }
            HostInput::Back => {
                self.back();
            }
            HostInput::Pointer { kind, pos } => self.pointer(kind, pos),
            HostInput::Key(key) => self.key(key),
            HostInput::Tab { backwards } => self.tab(backwards),
            HostInput::Blur => self.blur(),
            HostInput::AdvanceTo(time) => self.advance_to(time),
            HostInput::Deliver { id, event } => self.deliver(id, event),
            HostInput::Timelines(timelines) => self.set_timelines(timelines),
            HostInput::StartKey => self.start_key(),
            HostInput::PauseKey => self.pause_key(),
        }
    }
}
