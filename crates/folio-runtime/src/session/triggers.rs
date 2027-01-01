//! Start conditions and presenter controls (SPEC §10.3, §10.5): the
//! session evaluates each element's start condition and delivers one
//! `Triggered(cause)` event when it is met, runs the `#animate` timelines
//! of the presentation, keeps which elements are waiting for the start key,
//! and answers the start and pause keys.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use ecow::EcoString;
use folio_component::{Control, Event, Name, Point, Rect, SessionTime, Trigger, Value};

use super::{HostInput, Session, Standing};
use crate::runtime::ElementId;

/// A start condition (SPEC §10.3), which the session evaluates for an
/// element or a timeline.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Start {
    /// `on-step(n)`: step `n` of the element's slide is entered moving
    /// forward, while the element is not running or paused.
    Step(u32),
    /// `on-click`: a click on the element itself.
    Click,
    /// `on(<label>)`: the press count that the labelled element publishes
    /// goes up. An element the build does not place, such as one that the
    /// variant hides, never presses, so the trigger never fires (§4.5).
    Label {
        /// The labelled element.
        source: ElementId,
        /// The label, which `Triggered` carries.
        label: EcoString,
    },
    /// `manual`: the presenter's start key or start button.
    Manual,
}

/// What a trigger does to an element that is running or paused already
/// (SPEC §10.3): `retrigger: restart | ignore`.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Retrigger {
    /// It is triggered again: a timeline starts again from its start, and
    /// a dynamic element receives `Triggered` again.
    #[default]
    Restart,
    /// The trigger is ignored.
    Ignore,
}

/// An `#animate` timeline of the presentation (SPEC §10.3), which the
/// session runs itself on the session clock: it waits for its start
/// condition, runs for its duration, from `from` to `to`, holds while the
/// presenter pauses its slide, and then stays at its end.
///
/// It is `#[non_exhaustive]`: build one with [`Timeline::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Timeline {
    /// The slide, counted from 0.
    pub slide: usize,
    /// Its box on the slide, which an `on-click` start is hit-tested
    /// against.
    pub rect: Rect,
    /// The page of its slide its box is on, step by step.
    pub standing: Standing,
    /// The time parameter at the start.
    pub from: Duration,
    /// The time parameter at the end, not before `from`.
    pub to: Duration,
    /// How long it runs, more than zero.
    pub duration: Duration,
    /// Its start condition: an `#animate` without one starts on a click,
    /// which the host passes as [`Start::Click`].
    pub start: Start,
    /// What a repeated trigger does.
    pub retrigger: Retrigger,
}

impl Timeline {
    /// A timeline on a slide in a box, running from `from` to `to` in
    /// `duration`, started by `start`, restarted by a repeated trigger.
    pub fn new(
        slide: usize,
        rect: Rect,
        from: Duration,
        to: Duration,
        duration: Duration,
        start: Start,
    ) -> Self {
        Self {
            slide,
            rect,
            standing: Standing::default(),
            from,
            to: to.max(from),
            duration,
            start,
            retrigger: Retrigger::Restart,
        }
    }

    /// The same, with what a repeated trigger does.
    pub fn retrigger(mut self, retrigger: Retrigger) -> Self {
        self.retrigger = retrigger;
        self
    }

    /// The same, on the pages of its slide that `standing` says.
    pub fn standing(mut self, standing: Standing) -> Self {
        self.standing = standing;
        self
    }

    /// The time parameter after running for `elapsed`: from `from` to `to`
    /// in proportion, in whole microseconds, and `to` from the end on.
    fn at(&self, elapsed: Duration) -> Duration {
        if elapsed >= self.duration || self.duration.as_micros() == 0 {
            return self.to;
        }
        let span = self.to.saturating_sub(self.from).as_micros();
        let part = span * elapsed.as_micros() / self.duration.as_micros();
        self.from + Duration::from_micros(u64::try_from(part).unwrap_or(u64::MAX))
    }
}

/// Where a timeline stands.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Run {
    /// Not started yet: it shows its start.
    Waiting,
    /// Running since a time of the session clock, having run for a time
    /// before that (before the presenter paused it).
    Running {
        since: SessionTime,
        before: Duration,
    },
    /// Held by the presenter's pause after running for a time.
    Held { elapsed: Duration },
}

/// Where a timeline stands, as a client that draws it itself reads it
/// (SPEC §10.3, #1306): it changes only on events (a trigger, the pause
/// key), not as the clock moves, so that a host tells its clients of it
/// once and they run the clock themselves.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum TimelineRun {
    /// Not started yet: it shows its `from`.
    Waiting,
    /// Running since a time of the session clock, having run for a time
    /// before that; once it has run its duration it shows its `to`.
    Running {
        /// The time of the session clock it has run since.
        since: SessionTime,
        /// How long it ran before that, before the presenter paused it.
        before: Duration,
    },
    /// Held by the presenter's pause after running for a time.
    Held {
        /// How long it had run.
        elapsed: Duration,
    },
}

/// The state in which a dynamic element reports that it is paused, which
/// the pause key reads (SPEC §10.5, #1363).
pub const PAUSED: &str = "paused";

/// What moves on a slide, as the pause key reads it.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Motion {
    /// A timeline runs, or an element runs.
    Moving,
    /// Nothing moves, and a timeline is held or an element is paused.
    Paused,
    /// Neither.
    Still,
}

/// The session's record of start conditions and presenter controls.
#[derive(Debug, Clone, Default)]
pub(super) struct Triggers {
    /// The elements and timelines that the session has triggered at least
    /// once: a `manual` one not among them is waiting.
    triggered: BTreeSet<ElementId>,
    /// The dynamic elements that the presenter's pause holds.
    held: BTreeSet<ElementId>,
    /// The slides the presenter paused.
    paused: BTreeSet<usize>,
    /// The timelines, by number, and their document order.
    timelines: BTreeMap<ElementId, (Timeline, Run)>,
    timeline_order: Vec<ElementId>,
    /// What starts on the step shown and stands on a page of it not shown
    /// yet: the element or timeline, and the step.
    late: Vec<(ElementId, u32)>,
}

impl Session {
    /// Sets the `#animate` timelines of the presentation, in document
    /// order, numbered by node identity as dynamic elements are, so that
    /// no timeline has the number of a dynamic element (one that does is
    /// left out): a timeline kept under its number with the same start
    /// condition keeps where it stands, at its new place and times; a new
    /// one, or one whose start condition changed, waits for it; one left
    /// out is dropped. The host sets them when it starts the session and after
    /// each [`Session::recompile`].
    pub fn set_timelines(&mut self, timelines: impl IntoIterator<Item = (ElementId, Timeline)>) {
        let timelines: Vec<(ElementId, Timeline)> = timelines.into_iter().collect();
        self.record(|| HostInput::Timelines(timelines.clone()));
        let mut old = std::mem::take(&mut self.triggers.timelines);
        self.triggers.timeline_order.clear();
        for (id, mut timeline) in timelines {
            timeline.to = timeline.to.max(timeline.from);
            if self.placements.contains_key(&id) {
                old.remove(&id);
                continue;
            }
            if self.triggers.timelines.contains_key(&id) {
                continue;
            }
            let run = match old.remove(&id) {
                Some((before, run)) if before.start == timeline.start => run,
                _ => {
                    self.triggers.triggered.remove(&id);
                    Run::Waiting
                }
            };
            self.triggers.timelines.insert(id, (timeline, run));
            self.triggers.timeline_order.push(id);
        }
        for id in old.into_keys() {
            self.triggers.triggered.remove(&id);
        }
        let shown = self.current.map(|(slide, _)| slide);
        self.repause(shown.filter(|&slide| self.is_paused(slide)));
        self.settle_pauses();
    }

    /// Works out which slides are paused after the elements or timelines
    /// changed: the slide `kept` (the slide shown, which keeps its flag),
    /// and every slide with something the pause holds.
    fn repause(&mut self, kept: Option<usize>) {
        let triggers = &mut self.triggers;
        triggers.paused.clear();
        triggers.paused.extend(kept);
        for id in &triggers.held {
            if let Some(placement) = self.placements.get(id) {
                triggers.paused.insert(placement.slide);
            }
        }
        for (timeline, run) in triggers.timelines.values() {
            if matches!(run, Run::Held { .. }) {
                triggers.paused.insert(timeline.slide);
            }
        }
    }

    /// The presenter's start key, or the presenter view's start button
    /// (SPEC §10.5): `Triggered(Presenter)` to every element and timeline
    /// of the current slide that is waiting, in document order, dynamic
    /// elements first, resuming the slide first if it is paused; when none
    /// is waiting, it acts as the pause key.
    pub fn start_key(&mut self) {
        self.record(|| HostInput::StartKey);
        let waiting = self.waiting();
        if waiting.is_empty() {
            self.toggle_pause();
            return;
        }
        // Starting is meant to set things moving: a slide the presenter
        // paused resumes first; what a click paused stays paused.
        if self.current.is_some_and(|(slide, _)| self.is_paused(slide)) {
            self.toggle_pause();
        }
        let mut events = VecDeque::new();
        for id in waiting {
            self.push_trigger(id, Trigger::Presenter, &mut events);
        }
        self.cascade(events);
    }

    /// The presenter's pause key, or the presenter view's pause button
    /// (SPEC §10.5): flips the current slide's paused flag, sends
    /// `Control(Pause)` or `Control(Resume)`, matching the flag, to every
    /// dynamic element of the slide whose signature accepts `Control`, in
    /// document order, and holds or resumes the slide's running timelines.
    pub fn pause_key(&mut self) {
        self.record(|| HostInput::PauseKey);
        self.toggle_pause();
    }

    fn toggle_pause(&mut self) {
        let Some((slide, _)) = self.current else {
            return;
        };
        // The key flips what the slide's elements and timelines do, as
        // they report it (#1363): it pauses a slide where something moves,
        // and resumes one where nothing moves and something is paused,
        // such as one a click paused; else it flips the flag.
        // Where nothing is left to pause or to start, it does nothing.
        if !self.is_pausable(slide) {
            return;
        }
        let pause = match self.motion(slide) {
            Motion::Moving => true,
            Motion::Paused => false,
            Motion::Still => !self.is_paused(slide),
        };
        if pause {
            self.triggers.paused.insert(slide);
        } else {
            self.triggers.paused.remove(&slide);
        }
        let control = if pause {
            Control::Pause
        } else {
            Control::Resume
        };
        let mut events: VecDeque<(ElementId, Event)> = self
            .on_slide(slide)
            .into_iter()
            .filter(|&id| self.runtime.signature(id).is_some_and(|sig| sig.control))
            .map(|id| (id, Event::Control(control)))
            .collect();
        for &id in &self.triggers.timeline_order {
            let (timeline, run) = &self.triggers.timelines[&id];
            let affected = match run {
                Run::Running { .. } => pause && self.timeline_active(id),
                Run::Held { .. } => !pause,
                Run::Waiting => false,
            };
            if timeline.slide == slide && affected {
                events.push_back((id, Event::Control(control)));
            }
        }
        self.cascade(events);
    }

    /// Whether something on a slide moves, as its elements report it: a
    /// running timeline, or an element that accepts `Control`, asks for
    /// ticks and is not in the state `paused`; else whether something is
    /// paused: a held timeline, or such an element in the state `paused`.
    fn motion(&self, slide: usize) -> Motion {
        let mut paused = false;
        for id in self.on_slide(slide) {
            if !self.runtime.signature(id).is_some_and(|sig| sig.control) {
                continue;
            }
            if self.runtime.view(id).is_some_and(|view| view.is(PAUSED)) {
                paused = true;
            } else if self.runtime.tick_rate(id).is_some() {
                return Motion::Moving;
            }
        }
        for (&id, (timeline, run)) in &self.triggers.timelines {
            if timeline.slide != slide {
                continue;
            }
            match run {
                Run::Held { .. } => paused = true,
                Run::Running { .. } if self.timeline_active(id) => return Motion::Moving,
                _ => {}
            }
        }
        if paused {
            Motion::Paused
        } else {
            Motion::Still
        }
    }

    /// Whether a slide is held, as the presenter view shows it: the
    /// presenter paused it, or nothing on it moves and something on it is
    /// paused, such as one a click paused (#1363). The pause key
    /// resumes a held slide.
    pub fn is_held(&self, slide: usize) -> bool {
        match self.motion(slide) {
            Motion::Moving => false,
            Motion::Paused => true,
            Motion::Still => self.is_paused(slide),
        }
    }

    /// Whether the pause key does anything on a slide, which a presenter
    /// view offers its pause button by (D-2027-2): something on it moves or
    /// is held, or something on it has not started yet, which a slide paused
    /// ahead starts held. Once a slide's countdowns and animations have
    /// ended, or where it has none, there is nothing to pause.
    pub fn is_pausable(&self, slide: usize) -> bool {
        if self.motion(slide) != Motion::Still {
            return true;
        }
        let unstarted = |id: &ElementId| !self.triggers.triggered.contains(id);
        let elements = self.on_slide(slide).into_iter().any(|id| {
            self.runtime.signature(id).is_some_and(|sig| sig.control)
                && (self.triggers.held.contains(&id)
                    || self.placements[&id].start.is_some() && unstarted(&id))
        });
        let mut timelines = self.triggers.timelines.iter();
        elements || timelines.any(|(id, (timeline, _))| timeline.slide == slide && unstarted(id))
    }

    /// Takes the pause from the slides that have nothing left to pause, such
    /// as one whose countdown a click let go on after the pause key and that
    /// has ended: what starts there next runs.
    pub(super) fn settle_pauses(&mut self) {
        let ended: Vec<usize> = self
            .triggers
            .paused
            .iter()
            .copied()
            .filter(|&slide| !self.is_pausable(slide))
            .collect();
        for slide in ended {
            self.triggers.paused.remove(&slide);
        }
    }

    /// Notes that an element runs again by itself after the pause held it, as
    /// a countdown clicked does: the pause holds it no more.
    pub(super) fn note_running(&mut self, id: ElementId) {
        if self.runtime.tick_rate(id).is_some() {
            self.triggers.held.remove(&id);
        }
    }

    /// The elements and timelines of the current slide that are waiting
    /// for the start key, but those on another page of it than the one
    /// shown: their start is `manual` and the session has not triggered them
    /// yet, dynamic elements first, each in document order.
    pub fn waiting(&self) -> Vec<ElementId> {
        let Some((slide, step)) = self.current else {
            return Vec::new();
        };
        let mut waiting: Vec<ElementId> = self
            .on_slide(slide)
            .into_iter()
            .filter(|id| self.placements[id].start == Some(Start::Manual))
            .filter(|&id| !self.is_elsewhere(id, step, self.part))
            .filter(|id| !self.triggers.triggered.contains(id))
            .collect();
        waiting.extend(self.triggers.timeline_order.iter().copied().filter(|id| {
            let (timeline, _) = &self.triggers.timelines[id];
            timeline.slide == slide
                && timeline.start == Start::Manual
                && !self.is_elsewhere(*id, step, self.part)
                && !self.triggers.triggered.contains(id)
        }));
        waiting
    }

    /// Whether the presenter has paused a slide.
    pub fn is_paused(&self, slide: usize) -> bool {
        self.triggers.paused.contains(&slide)
    }

    /// Whether an element or timeline is running or paused, as the session
    /// counts it for start conditions: a timeline from its trigger until
    /// it reaches its end, and a dynamic element from its trigger while it
    /// asks for ticks or the presenter's pause holds it.
    pub fn is_active(&self, id: ElementId) -> bool {
        if self.triggers.timelines.contains_key(&id) {
            return self.timeline_active(id);
        }
        self.triggers.triggered.contains(&id)
            && (self.triggers.held.contains(&id) || self.runtime.tick_rate(id).is_some())
    }

    /// The time parameter of a timeline at the session clock's time, which
    /// the live renderer draws it at: its `from` while it waits, its `to`
    /// once it has run its duration; `None` for no timeline.
    pub fn timeline_time(&self, id: ElementId) -> Option<Duration> {
        let (timeline, run) = self.triggers.timelines.get(&id)?;
        Some(match *run {
            Run::Waiting => timeline.from,
            Run::Running { since, before } => {
                timeline.at(before.saturating_add(self.runtime.now().since(since)))
            }
            Run::Held { elapsed } => timeline.at(elapsed),
        })
    }

    /// Where a timeline stands, which changes only on events; `None` for
    /// no timeline. [`Session::timeline_time`] is its time parameter at
    /// the session clock's time.
    pub fn timeline_run(&self, id: ElementId) -> Option<TimelineRun> {
        let (_, run) = self.triggers.timelines.get(&id)?;
        Some(match *run {
            Run::Waiting => TimelineRun::Waiting,
            Run::Running { since, before } => TimelineRun::Running { since, before },
            Run::Held { elapsed } => TimelineRun::Held { elapsed },
        })
    }

    /// When the next running timeline of a slide reaches its end, by the
    /// session clock; `None` where none runs. A host that ticks no faster
    /// than its elements ask ticks then too, so that its presenter view
    /// learns that nothing is left to pause ([`Session::is_pausable`]).
    pub fn next_end(&self, slide: usize) -> Option<SessionTime> {
        let timelines = self.triggers.timelines.iter();
        timelines
            .filter(|&(&id, (timeline, _))| timeline.slide == slide && self.timeline_active(id))
            .filter_map(|(_, (timeline, run))| match *run {
                Run::Running { since, before } => {
                    Some(since.after(timeline.duration.saturating_sub(before)))
                }
                _ => None,
            })
            .min()
    }

    fn timeline_active(&self, id: ElementId) -> bool {
        match self.triggers.timelines.get(&id) {
            Some((timeline, Run::Running { since, before })) => {
                before.saturating_add(self.runtime.now().since(*since)) < timeline.duration
            }
            Some((_, Run::Held { .. })) => true,
            _ => false,
        }
    }

    /// Whether a trigger reaches an element or timeline by its `retrigger`:
    /// always when it is not running or paused, else only to restart.
    fn retriggers(&self, id: ElementId) -> bool {
        let retrigger = match self.triggers.timelines.get(&id) {
            Some((timeline, _)) => timeline.retrigger,
            None => match self.placements.get(&id) {
                Some(placement) => placement.retrigger,
                None => return false,
            },
        };
        retrigger == Retrigger::Restart || !self.is_active(id)
    }

    /// The `on-step` starts of the elements and timelines of a slide whose
    /// steps were entered moving forward: the step moved to, and those a
    /// jump forward passed. What stands on another page of the step moved
    /// to than the one shown waits for its page
    /// ([`Session::late_triggers`]).
    pub(super) fn step_triggers(
        &mut self,
        slide: usize,
        steps: std::ops::RangeInclusive<u32>,
        events: &mut VecDeque<(ElementId, Event)>,
    ) {
        let on = |start: Option<&Start>| match start {
            Some(&Start::Step(n)) if steps.contains(&n) => Some(n),
            _ => None,
        };
        let elements = self
            .on_slide(slide)
            .into_iter()
            .filter_map(|id| Some((id, on(self.placements[&id].start.as_ref())?)));
        let timelines = self.triggers.timeline_order.iter().filter_map(|&id| {
            let (timeline, _) = &self.triggers.timelines[&id];
            (timeline.slide == slide).then_some(())?;
            Some((id, on(Some(&timeline.start))?))
        });
        let found: Vec<(ElementId, u32)> = elements.chain(timelines).collect();
        for (id, n) in found {
            if n == *steps.end() && self.is_elsewhere(id, n, self.part) {
                self.triggers.late.push((id, n));
            } else if !self.is_active(id) {
                // Not while running or paused, whatever `retrigger` says.
                self.push_trigger(id, Trigger::Step(n), events);
            }
        }
    }

    /// The `on-step` starts of the step shown that waited for page `part`
    /// of it to be shown, or for any page. One that an edit gave another
    /// start since, or moved to another slide, no longer starts so.
    pub(super) fn late_triggers(
        &mut self,
        part: Option<usize>,
        events: &mut VecDeque<(ElementId, Event)>,
    ) {
        let (due, late): (Vec<_>, Vec<_>) = std::mem::take(&mut self.triggers.late)
            .into_iter()
            .partition(|&(id, n)| part.is_none_or(|part| !self.is_elsewhere(id, n, part)));
        self.triggers.late = late;
        for (id, n) in due {
            let start = match (self.placements.get(&id), self.triggers.timelines.get(&id)) {
                (Some(placement), _) => placement.start.as_ref().zip(Some(placement.slide)),
                (None, Some((timeline, _))) => Some((&timeline.start, timeline.slide)),
                (None, None) => None,
            };
            let shown = self.current.map(|(slide, _)| slide);
            if start.is_some_and(|(start, on)| *start == Start::Step(n) && shown == Some(on))
                && !self.is_active(id)
            {
                self.push_trigger(id, Trigger::Step(n), events);
            }
        }
    }

    /// Lets the `on-step` starts that wait for their page go.
    pub(super) fn forget_late_triggers(&mut self) {
        self.triggers.late.clear();
    }

    /// Whether an element or timeline stands on other pages of a step of its
    /// slide than page `part`. What the step does not show is nowhere, and
    /// waits for no page.
    fn is_elsewhere(&self, id: ElementId, step: u32, part: usize) -> bool {
        let (standing, rect) = match (self.placements.get(&id), self.triggers.timelines.get(&id)) {
            (Some(placement), _) if placement.is_hidden_on(step) => return false,
            (Some(placement), _) => (&placement.standing, placement.rect),
            (None, Some((timeline, _))) => (&timeline.standing, timeline.rect),
            (None, None) => return false,
        };
        standing.at(step, rect).is_some() && standing.on(step, part, rect).is_none()
    }

    /// The `on-click` start of the element under a click, and, where no
    /// dynamic element that takes it is under it, of the last timeline of the current
    /// slide that starts `on-click` and whose box holds the point.
    pub(super) fn click_triggers(
        &self,
        hit: Option<ElementId>,
        pos: Point,
        dragged: bool,
        events: &mut VecDeque<(ElementId, Event)>,
    ) {
        let Some((slide, step)) = self.current else {
            return;
        };
        // A dynamic element over a timeline takes the click, but for one
        // that only a drag is for.
        let passes = |id| {
            let signature = self.runtime.signature(id);
            !dragged && signature.is_some_and(|signature| signature.passes_clicks)
        };
        let timeline = hit
            .is_none_or(passes)
            .then(|| {
                self.triggers
                    .timeline_order
                    .iter()
                    .rev()
                    .copied()
                    .find(|id| {
                        let (timeline, _) = &self.triggers.timelines[id];
                        let rect = timeline.standing.on(step, self.part, timeline.rect);
                        timeline.slide == slide
                            && timeline.start == Start::Click
                            && rect.is_some_and(|rect| contains(rect, pos))
                    })
            })
            .flatten();
        let element = hit.filter(|id| self.placements[id].start == Some(Start::Click));
        for id in element.into_iter().chain(timeline) {
            if self.retriggers(id) {
                self.push_trigger(id, Trigger::Click, events);
            }
        }
    }

    /// The `on(<label>)` starts that an element's press count sets off,
    /// when it publishes a count higher than before.
    pub(super) fn press_triggers(
        &self,
        source: ElementId,
        before: &[(Name, Value)],
        values: &[(Name, Value)],
        queue: &mut VecDeque<(ElementId, Event)>,
    ) {
        let Some(presses) = self
            .runtime
            .signature(source)
            .and_then(|sig| sig.presses().map(|v| v.name.clone()))
        else {
            return;
        };
        let get = |values: &[(Name, Value)]| {
            values
                .iter()
                .find(|(n, _)| *n == presses)
                .and_then(|(_, v)| count(v))
        };
        let (Some(now), old) = (get(values), get(before)) else {
            return;
        };
        if old.is_some_and(|old| now <= old) || (old.is_none() && now <= 0.0) {
            return;
        }
        let watching =
            |start: &Start| matches!(start, Start::Label { source: s, .. } if *s == source);
        let elements = self.order.iter().copied().filter_map(|id| {
            let start = self.placements[&id].start.as_ref()?;
            watching(start).then(|| (id, start.clone()))
        });
        let timelines = self
            .triggers
            .timeline_order
            .iter()
            .copied()
            .filter_map(|id| {
                let start = &self.triggers.timelines[&id].0.start;
                watching(start).then(|| (id, start.clone()))
            });
        let fired: Vec<(ElementId, Start)> = elements.chain(timelines).collect();
        for (id, start) in fired {
            if let Start::Label { label, .. } = start
                && self.retriggers(id)
            {
                self.push_trigger(id, Trigger::Label(label), queue);
            }
        }
    }

    /// Queues `Triggered` for an element or timeline. On a slide the
    /// presenter has paused, what starts starts held, as everything on it
    /// is: a timeline at its start, and a dynamic element that accepts
    /// `Control` gets `Control(Pause)` after the trigger, so that the
    /// pause key sets everything moving at once. A click on an element that
    /// the pause holds lets that one go on (D-2249-1).
    fn push_trigger(
        &self,
        id: ElementId,
        trigger: Trigger,
        queue: &mut VecDeque<(ElementId, Event)>,
    ) {
        let released = trigger == Trigger::Click && self.triggers.held.contains(&id);
        queue.push_back((id, Event::Triggered(trigger)));
        if released {
            return;
        }
        let Some(placement) = self.placements.get(&id) else {
            return;
        };
        if self.is_paused(placement.slide)
            && self.runtime.signature(id).is_some_and(|sig| sig.control)
        {
            queue.push_back((id, Event::Control(Control::Pause)));
        }
    }

    /// Forgets that an element was triggered or held, when it is replaced,
    /// and a timeline under its number.
    pub(super) fn forget_triggers(&mut self, id: ElementId) {
        self.triggers.triggered.remove(&id);
        self.triggers.held.remove(&id);
        if self.triggers.timelines.remove(&id).is_some() {
            self.triggers.timeline_order.retain(|&t| t != id);
        }
        let shown = self.current.map(|(slide, _)| slide);
        self.repause(shown.filter(|&slide| self.is_paused(slide)));
    }

    /// The start condition of each dynamic element.
    pub(super) fn starts(&self) -> BTreeMap<ElementId, Option<Start>> {
        self.placements
            .iter()
            .map(|(&id, placement)| (id, placement.start.clone()))
            .collect()
    }

    /// Notes an event on its way to an element or timeline: a trigger
    /// ends its waiting, and a control holds or releases it. A timeline's
    /// event is applied here; whether it was one.
    pub(super) fn note_delivery(&mut self, id: ElementId, event: &Event) -> bool {
        let now = self.runtime.now();
        let element = self.placements.contains_key(&id);
        if element && !self.runtime.contains(id) {
            return false;
        }
        match event {
            Event::Triggered(_) => {
                self.triggers.triggered.insert(id);
                if element {
                    self.triggers.held.remove(&id);
                }
            }
            Event::Control(Control::Pause)
                if !element || self.runtime.signature(id).is_some_and(|sig| sig.control) =>
            {
                // An element that neither runs nor is paused, such as one
                // that has ended, has nothing to hold.
                let paused = || self.runtime.view(id).is_some_and(|view| view.is(PAUSED));
                if !element || self.runtime.tick_rate(id).is_some() || paused() {
                    self.triggers.held.insert(id);
                }
            }
            Event::Control(Control::Resume) => {
                self.triggers.held.remove(&id);
            }
            _ => {}
        }
        if element {
            return false;
        }
        let Some((timeline, run)) = self.triggers.timelines.get_mut(&id) else {
            return false;
        };
        let paused = self.triggers.paused.contains(&timeline.slide);
        let elapsed = |run: &Run| match *run {
            Run::Waiting => Duration::ZERO,
            Run::Running { since, before } => before.saturating_add(now.since(since)),
            Run::Held { elapsed } => elapsed,
        };
        *run = match (event, *run) {
            (Event::Triggered(_), _) if paused => Run::Held {
                elapsed: Duration::ZERO,
            },
            (Event::Triggered(_), _) => Run::Running {
                since: now,
                before: Duration::ZERO,
            },
            (Event::Control(Control::Pause), Run::Running { .. }) => Run::Held {
                elapsed: elapsed(run).min(timeline.duration),
            },
            (Event::Control(Control::Resume), Run::Held { elapsed }) => Run::Running {
                since: now,
                before: elapsed,
            },
            (_, run) => run,
        };
        true
    }

    /// Carries the start conditions and controls across a recompile: a
    /// new element, or one whose behaviour or start condition changed,
    /// waits again; a removed
    /// one is forgotten; the slide shown keeps its paused flag, and every
    /// slide with an element or timeline that the pause holds is paused.
    pub(super) fn recompile_triggers(
        &mut self,
        was_shown: Option<(usize, u32)>,
        followed: Option<usize>,
        fresh: &[ElementId],
        starts: &BTreeMap<ElementId, Option<Start>>,
    ) {
        let restarted: Vec<ElementId> = self
            .placements
            .iter()
            .filter(|(id, placement)| {
                fresh.contains(id) || starts.get(id).is_some_and(|s| *s != placement.start)
            })
            .map(|(&id, _)| id)
            .collect();
        let reset = fresh;
        let fresh = restarted.as_slice();
        // A timeline whose number an element now has is the element.
        let placements = &self.placements;
        let triggers = &mut self.triggers;
        triggers
            .timelines
            .retain(|id, _| !placements.contains_key(id));
        triggers
            .timeline_order
            .retain(|id| !placements.contains_key(id));
        let present =
            |id: &ElementId| placements.contains_key(id) || triggers.timelines.contains_key(id);
        triggers
            .triggered
            .retain(|id| present(id) && !fresh.contains(id));
        triggers.late.retain(|(id, _)| present(id));
        triggers
            .held
            .retain(|id| placements.contains_key(id) && !reset.contains(id));
        // The slide shown keeps its flag where the host followed it; held
        // timelines count once the host has set them again, at their new
        // slides.
        let kept = was_shown
            .filter(|(slide, _)| triggers.paused.contains(slide))
            .and(followed.filter(|&slide| slide < self.slides.len()));
        let timelines = std::mem::take(&mut self.triggers.timelines);
        self.repause(kept);
        self.triggers.timelines = timelines;
    }
}

/// A press count as a number.
fn count(value: &Value) -> Option<f64> {
    match value {
        Value::Int(i) => Some(*i as f64),
        Value::Number(n) => Some(n.get()),
        _ => None,
    }
}

/// Whether a box holds a point.
fn contains(rect: Rect, pos: Point) -> bool {
    pos.x >= rect.origin.x
        && pos.y >= rect.origin.y
        && pos.x < rect.origin.x + rect.size.width
        && pos.y < rect.origin.y + rect.size.height
}
