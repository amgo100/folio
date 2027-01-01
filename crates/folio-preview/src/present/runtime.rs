//! The dynamic elements of a presentation (SPEC §10.5, §10.6, #1303):
//! packages' elements, sliders and the other controls, run by the live runtime's
//! [`Session`] on a thread of their own and drawn in their reserved boxes.
//!
//! The thread owns the session and a handle on the world. It takes the
//! moves of the deck and the windows' input on the controls (pointer
//! input, keys, Tab, Escape and the presenter's start and pause keys),
//! moving the session clock to the time the presentation has run before
//! each, so that what a clock counts from is the moment the input
//! came, and while an element wants ticks, every frame. After each batch
//! it reads the views of the elements on the slide shown; where they
//! changed, it paints the step's page for them ([`Dynamics::paint`]),
//! which lays nothing out, and tells the windows: a `views` message with
//! where each element stands and the accessible mirror, and, where the
//! page differs from its layout, the page's display list.
//!
//! Each command comes with the window that sent it and the number it gave
//! its message, and each `views` message tells a window the number of its
//! last message the session had taken when it was made (`ack`, #137).
//! Commands that come while the thread paints are taken together and
//! painted once, so the views of a step a later command superseded, such
//! as each move of a drag, are never painted or sent.
//!
//! The animations of the slide shown are drawn by the windows themselves,
//! from tables a thread of their own samples once (`animate` module,
//! #1306): the `views` message says where each timeline stands only when
//! that changes, and the session's clock does not move for them.
//!
//! The live regions of the slide shown (SPEC §10.6) are rendered again
//! whenever what they read changes, through their sub-pipeline in a world
//! of the thread's own ([`Regions::renderer`]), each region's renderings
//! cached; the page is painted with each region's box replaced
//! ([`live::compose`]). A region renders again at most once a frame for a
//! change of its inputs, so that a drag is coalesced to the display frame
//! rate, and ten times a second for a change of bound values alone; the
//! thread wakes when a change it held back is due. A rendering taller than
//! the region's reserved box is clipped to it, and the `views` message
//! tells the presenter view, which warns of it.
//!
//! An update of what the slide shown holds has one frame, from the moment
//! the thread takes the input or the tick to the page painted
//! ([`Runner::publish`], SPEC §10.5). The `views` message counts the
//! updates that missed it, which the presenter view warns of. A late page
//! is shown all the same, as no other may follow it (D-2166-1).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ecow::EcoString;
use folio::live::{self, Animations, Dynamics, LiveSlide, Position, RegionRenderer, Regions};
use folio::{Name, World};
use folio_component::{Abs, Event, Fragment, Key, Point, PointerKind, SessionTime, Value, View};
use folio_render::DisplayList;
use folio_runtime::{
    ElementId, FRAME, Frames, LiveRegionSet, MirrorItem, RegionId, RenderKey, Session, TimelineRun,
};
use serde::Serialize;
use tokio::sync::broadcast;

use super::Note;
use super::animate::{self, Table, Tables};

/// How long after an animation's end the windows are told what it leaves to
/// pause.
const AFTER_END: Duration = Duration::from_millis(250);

/// The layout index that a runtime page's binary message carries: no
/// layout of the slide, but its step painted for its elements' views.
pub(crate) const PAINTED: u32 = u32::MAX;

/// What a window asks of the dynamic elements.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Command {
    /// The deck moved.
    Go(Position),
    /// Pointer input at a point of the slide shown, in points.
    Pointer(PointerKind, [f32; 2]),
    /// A key, for the focused element.
    Key(Key),
    /// Tab, or Shift+Tab.
    Tab(bool),
    /// Escape: the focus leaves the focused element.
    Blur,
    /// The presenter's start key.
    Start,
    /// The presenter's pause key.
    Pause,
    /// What became of an element's embed, in a word of its kind.
    Embed(ElementId, EcoString),
    /// The window that sent it closed: its number is forgotten.
    Forget,
    /// A message for the elements that asks nothing the session reads,
    /// acknowledged all the same.
    Taken,
}

/// The views of the slide shown, as the windows are told of them.
pub(crate) struct Shown {
    /// The `views` message, without the window's `ack`, serialised once.
    json: String,
    /// The number of each window's last message the session had taken,
    /// by window.
    acks: BTreeMap<u64, u64>,
    /// The painted page's binary message, where the page differs from its
    /// layout.
    pub(crate) page: Option<Arc<[u8]>>,
    /// When the session started, by which the message's `now` is the
    /// session's time when it is sent.
    started: Instant,
}

impl Shown {
    /// The `views` message for a window: the views, with the number of
    /// the window's last message the session had taken.
    pub(crate) fn json(&self, window: u64) -> String {
        let ack = self.acks.get(&window).copied().unwrap_or(0);
        // The message is a JSON object: the `ack` goes before its brace.
        match self.json.strip_suffix('}') {
            Some(open) => format!("{open},\"ack\":{ack}}}"),
            None => self.json.clone(),
        }
    }

    /// The `views` message as it is sent to a window: [`Shown::json`],
    /// with the session's time as it is sent, which a window runs its
    /// animations' clocks from (#1306).
    pub(crate) fn sent(&self, window: u64) -> String {
        let now = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let json = self.json(window);
        match json.strip_suffix('}') {
            Some(open) => format!("{open},\"now\":{now}}}"),
            None => json,
        }
    }
}

/// A command and where it came from: the window, and the number it gave
/// its message.
type Sent = (u64, u64, Command);

/// The runtime of a presentation: its thread and what it last showed.
pub(crate) struct Runtime {
    commands: Mutex<mpsc::Sender<Option<Sent>>>,
    shown: Arc<Mutex<Option<Arc<Shown>>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// The tables of the slides' animations, as they are sampled.
    tables: Tables,
    /// The thread that samples them, and what tells it to stop.
    sampler: Mutex<Option<JoinHandle<()>>>,
    halt: Arc<AtomicBool>,
}

impl Runtime {
    /// Finds the dynamic elements and the animations of the presented deck
    /// and starts their session at the deck's first step; `None` for a
    /// deck without either, or whose elements cannot be found.
    pub(crate) fn start(
        world: &World,
        variant: Option<&Name>,
        notes: broadcast::Sender<Note>,
    ) -> Option<Self> {
        let world = world.clone();
        let slide = |i| Ok(live::slide(&world, variant, i)?.map(Arc::new));
        let dynamics = Dynamics::new(&world, variant, slide).ok()?;
        let animations = Animations::new(&world, variant, &dynamics, slide).unwrap_or_default();
        if dynamics.elements().is_empty() && animations.is_empty() {
            return None;
        }
        // The live regions, which read the dynamic elements: a deck
        // without any has no region that changes.
        let regions = Regions::new(&world, variant, &dynamics, |i| {
            Ok(live::slide(&world, variant, i)?.map(Arc::new))
        })
        .ok()
        .filter(|regions| !regions.regions().is_empty())
        .map(|regions| {
            let set = regions.set(&world);
            (regions, set)
        });
        let (tx, rx) = mpsc::channel();
        let shown = Arc::new(Mutex::new(None));
        // The animations sampled once, on a thread of their own, for the
        // windows to draw (#1306).
        let tables: Tables = Arc::default();
        let halt = Arc::new(AtomicBool::new(false));
        // The slide shown, whose animations are sampled first.
        let shown_slide = Arc::new(AtomicUsize::new(0));
        let sampler = if animations.items().iter().any(|a| !a.is_still()) {
            let world = world.clone();
            let variant = variant.cloned();
            let animations = animations.clone();
            let tables = tables.clone();
            let notes = notes.clone();
            let halt = halt.clone();
            let shown_slide = shown_slide.clone();
            thread::Builder::new()
                .name("folio-present-animate".into())
                .spawn(move || {
                    animate::sample(
                        &world,
                        variant.as_ref(),
                        &animations,
                        &tables,
                        &notes,
                        &shown_slide,
                        &halt,
                    );
                })
                .ok()
        } else {
            None
        };
        let thread = {
            let shown = shown.clone();
            let variant = variant.cloned();
            thread::Builder::new()
                .name("folio-present-runtime".into())
                .spawn(move || {
                    let mut runner =
                        Runner::new(world, variant, dynamics, animations, regions, shown_slide);
                    runner.run(&rx, &shown, &notes);
                })
                .ok()?
        };
        Some(Self {
            commands: Mutex::new(tx),
            shown,
            thread: Mutex::new(Some(thread)),
            tables,
            sampler: Mutex::new(sampler),
            halt,
        })
    }

    /// Hands a window's command to the runtime's thread, with the window
    /// and the number it gave its message.
    pub(crate) fn send(&self, window: u64, seq: u64, command: Command) {
        let _ = self
            .commands
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(Some((window, seq, command)));
    }

    /// What the elements of the slide shown look like now.
    pub(crate) fn shown(&self) -> Option<Arc<Shown>> {
        self.shown.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The tables of the animations sampled so far, by slide.
    pub(crate) fn tables(&self) -> Vec<(usize, Arc<Table>)> {
        self.tables
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(slide, table)| (*slide, table.clone()))
            .collect()
    }

    /// Ends the runtime's thread and the sampling thread.
    pub(crate) fn stop(&self) {
        self.halt.store(true, Ordering::Relaxed);
        if let Some(thread) = self
            .sampler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = thread.join();
        }
        let _ = self
            .commands
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(None);
        if let Some(thread) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The binary message of a step's painted page, where the page differs from
/// its layout, and the page the step shows.
type Painted = (Option<Arc<[u8]>>, Fragment);

/// What the runtime's thread keeps.
struct Runner {
    /// The slide shown, which the sampling thread reads.
    shown_slide: Arc<AtomicUsize>,
    world: World,
    variant: Option<Name>,
    dynamics: Dynamics,
    animations: Animations,
    /// The live regions, with their renderings.
    regions: Option<(Regions, LiveRegionSet<RegionRenderer>)>,
    /// When a region's change that its rate held back is due.
    region_due: Option<SessionTime>,
    /// The regions shown whose rendering was clipped to their box, with
    /// how tall it was, which the presenter view warns of.
    clipped: Vec<(RegionId, f64)>,
    session: Session,
    started: Instant,
    /// The slides laid out for painting, by index.
    slides: BTreeMap<usize, Arc<LiveSlide>>,
    /// What was shown last: the place, the views and the mirror.
    last: Option<Seen>,
    seq: u64,
    /// The number of the last page painted.
    painted: u64,
    /// The number of each window's last message taken, by window.
    acks: BTreeMap<u64, u64>,
    /// The updates held to the one-frame budget; what they show is in
    /// `last`.
    frames: Frames<()>,
}

/// What the windows were last told of.
#[derive(PartialEq)]
struct Seen {
    place: Position,
    views: Vec<(ElementId, View)>,
    /// Where the timelines of the slide's animations stand.
    runs: Vec<(ElementId, TimelineRun)>,
    /// The animations painted here, with the time each was painted at
    /// ([`Runner::painted_animations`]).
    animated: Vec<(ElementId, Duration)>,
    /// What each live region shown was rendered at, and whether it was
    /// rendered: a rendering that failed and is tried again repaints
    /// once it renders.
    regions: Vec<(RegionId, RenderKey, bool)>,
    focus: Option<ElementId>,
    mirror: Vec<MirrorItem>,
    /// How many elements wait for the start key, and whether the slide
    /// is paused, which the presenter view's buttons show.
    waiting: usize,
    paused: bool,
    /// Whether the pause key does anything.
    pausable: bool,
    /// How many reports the session cut short ([`Session::cut_cascades`]).
    cut: u64,
    page: Option<Arc<[u8]>>,
    /// The page the step shows, painted or laid out, where the windows
    /// find the animations' drawings.
    shown: Option<Fragment>,
    /// The numbers of the windows' messages taken, so that a message that
    /// changes nothing is still acknowledged.
    acks: BTreeMap<u64, u64>,
}

impl Runner {
    fn new(
        world: World,
        variant: Option<Name>,
        dynamics: Dynamics,
        animations: Animations,
        regions: Option<(Regions, LiveRegionSet<RegionRenderer>)>,
        shown_slide: Arc<AtomicUsize>,
    ) -> Self {
        let mut session = dynamics.session();
        session.set_timelines(animations.timelines());
        Self {
            world,
            variant,
            session,
            dynamics,
            animations,
            regions,
            region_due: None,
            clipped: Vec::new(),
            started: Instant::now(),
            slides: BTreeMap::new(),
            last: None,
            seq: 0,
            painted: 0,
            acks: BTreeMap::new(),
            shown_slide,
            frames: Frames::new(FRAME),
        }
    }

    fn run(
        &mut self,
        commands: &mpsc::Receiver<Option<Sent>>,
        shown: &Mutex<Option<Arc<Shown>>>,
        notes: &broadcast::Sender<Note>,
    ) {
        self.session.start();
        // Where the windows start too ([`LiveSlide::first`]).
        if let Some(first) = self.laid(0).map(|laid| laid.first()) {
            self.session.go_to_part(first.slide, first.step, first.part);
        }
        self.publish(Instant::now(), shown, notes);
        // The regions' world laid out once, before the first input.
        if let Some((_, set)) = &mut self.regions {
            set.pipeline_mut().warm();
        }
        // When the next frame is due: frames keep their pace however long
        // drawing the last one took, and one that falls behind is skipped.
        let mut due = Instant::now();
        loop {
            let mut wait = if self.ticking() {
                // A frame more than one late is skipped: frames go on
                // from now.
                let now = Instant::now();
                if due + FRAME < now {
                    due = now;
                }
                due.saturating_duration_since(now)
            } else {
                Duration::from_secs(3600)
            };
            // A region's change held back until its time comes.
            if let Some(at) = self.region_due {
                wait = wait.min(at.since(self.now()));
            }
            // An animation's end, where the presenter view's pause button
            // may have nothing left to pause: a moment after it, so that
            // the windows draw the last frame by their own clocks first.
            let shown_slide = self.session.current().map(|(slide, _)| slide);
            if let Some(at) = shown_slide.and_then(|slide| self.session.next_end(slide)) {
                wait = wait.min(at.after(AFTER_END).since(self.now()));
            }
            let received = commands.recv_timeout(wait);
            let began = Instant::now();
            match received {
                Ok(Some(command)) => {
                    self.tick();
                    self.apply(command);
                    // Commands that came meanwhile, such as the moves of a
                    // drag, are taken together, and painted once.
                    loop {
                        match commands.try_recv() {
                            Ok(Some(command)) => self.apply(command),
                            Ok(None) | Err(mpsc::TryRecvError::Disconnected) => return,
                            Err(mpsc::TryRecvError::Empty) => break,
                        }
                    }
                }
                Ok(None) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    due += FRAME;
                    self.tick();
                }
            }
            self.publish(began, shown, notes);
        }
    }

    /// Whether an element wants ticks, or an animation painted here runs.
    /// The other animations want none: the windows run their clocks (#1306).
    fn ticking(&self) -> bool {
        let runtime = self.session.runtime();
        runtime.ids().any(|id| runtime.tick_rate(id).is_some())
            || self.last.as_ref().is_some_and(|last| {
                last.animated.iter().any(|(id, time)| {
                    let run = last.runs.iter().find(|(run, _)| run == id);
                    let animated = self.animations.items().iter().find(|a| a.id == *id);
                    matches!(run, Some((_, TimelineRun::Running { .. })))
                        && animated.is_some_and(|a| *time != a.timeline.to)
                })
            })
    }

    /// The animations of a slide that hold a 3D drawing which has been
    /// turned, with the time each shows now: the windows' tables have it as
    /// it starts, so these are painted here (#2267).
    fn painted_animations(&self, slide: usize) -> Vec<(ElementId, Duration)> {
        let runtime = self.session.runtime();
        self.animations
            .viewed(&self.dynamics, slide, |id| runtime.view(id))
            .into_iter()
            .filter_map(|id| Some((id, self.session.timeline_time(id)?)))
            .collect()
    }

    /// The time the presentation has run.
    fn now(&self) -> SessionTime {
        SessionTime::from_duration(self.started.elapsed())
    }

    /// Moves the session clock to the time the presentation has run.
    fn tick(&mut self) {
        let now = self.now();
        self.session.advance_to(now);
    }

    fn apply(&mut self, (window, seq, command): Sent) {
        if command == Command::Forget {
            self.acks.remove(&window);
            return;
        }
        let ack = self.acks.entry(window).or_insert(0);
        *ack = (*ack).max(seq);
        match command {
            Command::Go(at) => {
                // Where the slide stops on the step, as its layout says.
                let at = self
                    .laid(at.slide)
                    .map_or(at, |laid| laid.settled(at.step, at.part));
                self.session.go_to_part(at.slide, at.step, at.part);
            }
            Command::Pointer(kind, [x, y]) => {
                let pos = Point::new(Abs::pt(f64::from(x)), Abs::pt(f64::from(y)));
                self.session.pointer(kind, pos);
            }
            Command::Key(key) => self.session.key(key),
            Command::Tab(backwards) => self.session.tab(backwards),
            Command::Blur => self.session.blur(),
            Command::Start => self.session.start_key(),
            Command::Pause => self.session.pause_key(),
            Command::Embed(id, word) => self.session.deliver(id, Event::Embed(word)),
            Command::Forget | Command::Taken => {}
        }
    }

    /// Tells the windows of the views of the slide shown, where they
    /// changed, for the input or the tick taken at `began`. An update of
    /// the place already shown is held to the one-frame budget from there;
    /// a move is not, as the windows show the new place at once and may
    /// wait for its layout.
    fn publish(
        &mut self,
        began: Instant,
        shown: &Mutex<Option<Arc<Shown>>>,
        notes: &broadcast::Sender<Note>,
    ) {
        let Some((slide, step)) = self.session.current() else {
            return;
        };
        let part = self.session.part();
        let place = Position { slide, step, part };
        self.shown_slide.store(slide, Ordering::Relaxed);
        let runtime = self.session.runtime();
        let views: Vec<(ElementId, View)> = self
            .dynamics
            .on_slide(slide)
            .filter_map(|d| Some((d.id, runtime.view(d.id)?)))
            .collect();
        let runs = animate::runs(&self.session, &self.animations, slide);
        let animated = self.painted_animations(slide);
        // The live regions shown, rendered at what they read now.
        let now = self.now();
        let rendered = match &mut self.regions {
            Some((_, set)) => {
                let shown = set.shown(&self.session, now);
                self.region_due = shown.next;
                shown.regions
            }
            None => Vec::new(),
        };
        let regions: Vec<(RegionId, RenderKey, bool)> = rendered
            .iter()
            .map(|(id, key, rendering)| (*id, key.clone(), rendering.is_some()))
            .collect();
        let focus = self.session.focus();
        let mirror = self.session.mirror();
        let waiting = self.session.waiting().len();
        let paused = self.session.is_held(slide);
        let pausable = self.session.is_pausable(slide);
        let cut = self.session.cut_cascades();
        if let Some(last) = &mut self.last
            && last.place == place
            && last.views == views
            && last.runs == runs
            && last.animated == animated
            && last.regions == regions
            && last.focus == focus
            && last.mirror == mirror
            && last.waiting == waiting
            && last.paused == paused
            && last.pausable == pausable
            && last.cut == cut
        {
            if last.acks == self.acks {
                return;
            }
            // Only windows' numbers moved: the same views, acknowledging
            // them, to those windows alone.
            let moved: Vec<u64> = self
                .acks
                .iter()
                .filter(|(window, ack)| last.acks.get(window) != Some(ack))
                .map(|(window, _)| *window)
                .collect();
            last.acks = self.acks.clone();
            let mut shown = shown.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(was) = shown.as_ref() {
                *shown = Some(Arc::new(Shown {
                    json: was.json.clone(),
                    acks: self.acks.clone(),
                    page: was.page.clone(),
                    started: self.started,
                }));
                for window in moved {
                    let _ = notes.send(Note::ViewsFor(window));
                }
            }
            return;
        }
        // The page is painted anew only where a view or a region changed.
        let (page, fragment) = match &self.last {
            Some(last)
                if last.place == place
                    && last.views == views
                    && last.animated == animated
                    && last.regions == regions =>
            {
                (last.page.clone(), last.shown.clone())
            }
            _ => {
                let mut renderings = Vec::new();
                for (id, key, rendering) in rendered {
                    let Some(rendering) = rendering else { continue };
                    // With the drawings in it as they have been turned.
                    let viewed = self.regions.as_mut().and_then(|(regions, set)| {
                        let view = |id| self.session.runtime().view(id);
                        regions.viewed(set, &self.dynamics, id, &key, view)
                    });
                    renderings.push((id, viewed.unwrap_or(rendering)));
                }
                self.clipped = renderings
                    .iter()
                    .filter(|(_, r)| r.warns())
                    .filter_map(|(id, r)| Some((*id, r.overflow?.to_pt())))
                    .collect();
                let here = self.last.as_ref().filter(|last| last.place == place);
                // Whether a region's rendering failed that had not already.
                let failed = here.is_some_and(|last| {
                    let mut regions = regions.iter();
                    regions.any(|region| !region.2 && !last.regions.contains(region))
                });
                let before = here.map(|last| (last.page.clone(), last.shown.clone()));
                let painted = self.paint(place, &views, &animated, &renderings);
                if before.is_some() {
                    let rendering = (painted.is_ok() && !failed).then_some(());
                    let at = self.session.runtime().now();
                    self.frames.offer(at, began.elapsed(), rendering);
                }
                match painted {
                    Ok(Some((page, fragment))) => {
                        self.painted += u64::from(page.is_some());
                        (page, Some(fragment))
                    }
                    Ok(None) => (None, None),
                    // The last good rendering stays (SPEC §10.5), or on a
                    // new place its layout.
                    Err(_) => before.unwrap_or_else(|| {
                        let laid = self.laid(slide);
                        let page = laid.as_ref().and_then(|l| l.at(step).pages.get(part));
                        (None, page.map(|page| page.fragment.clone()))
                    }),
                }
            }
        };
        self.seq += 1;
        let mut message = views_message(
            &self.dynamics,
            self.regions
                .as_ref()
                .map(|(regions, _)| (regions, self.clipped.as_slice())),
            &self.session,
            place,
            self.seq,
            page.is_some().then_some(self.painted),
        );
        let now = self.session.runtime().now();
        message.clock = now.as_micros();
        message.missed = self.frames.missed_count();
        message.animations =
            animate::run_messages(&self.animations, &runs, &animated, fragment.as_ref(), now);
        *shown.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(Shown {
            json: serde_json::to_string(&message).unwrap_or_default(),
            acks: self.acks.clone(),
            page: page.clone(),
            started: self.started,
        }));
        let _ = notes.send(Note::Views);
        self.last = Some(Seen {
            place,
            views,
            runs,
            animated,
            regions,
            focus,
            mirror,
            waiting,
            paused,
            pausable,
            cut,
            page,
            shown: fragment,
            acks: self.acks.clone(),
        });
    }

    /// A slide laid out for the live target; `None` where it cannot be.
    fn laid(&mut self, slide: usize) -> Option<Arc<LiveSlide>> {
        if let Some(laid) = self.slides.get(&slide) {
            return Some(laid.clone());
        }
        let laid = Arc::new(live::slide(&self.world, self.variant.as_ref(), slide).ok()??);
        // Only the slides around the one shown stay.
        self.slides.retain(|&i, _| i + 1 >= slide && i <= slide + 1);
        self.slides.insert(slide, laid.clone());
        Some(laid)
    }

    /// The binary message of a place's page painted for views, with the
    /// boxes of its live regions replaced by their renderings, where they
    /// change anything on it, and the page the step shows, painted or as
    /// laid out; `None` where the step has no page. Fails where the views
    /// could not be painted.
    fn paint(
        &mut self,
        Position { slide, step, part }: Position,
        views: &[(ElementId, View)],
        animated: &[(ElementId, Duration)],
        renderings: &[(RegionId, Arc<live::Rendering>)],
    ) -> Result<Option<Painted>, folio::Failed> {
        let Some(laid) = self.laid(slide) else {
            return Ok(None);
        };
        let Some(page) = laid.at(step).pages.get(part) else {
            return Ok(None);
        };
        let view = |id| {
            let mut views = views.iter();
            views.find(|(v, _)| *v == id).map(|(_, view)| view.clone())
        };
        let viewed = self.dynamics.paint(&self.world, page, slide, step, view)?;
        let composed = self.regions.as_ref().and_then(|(regions, _)| {
            let placed: Vec<_> = renderings
                .iter()
                .filter_map(|(id, rendering)| Some((regions.get(*id)?, &**rendering)))
                .collect();
            live::compose(viewed.as_ref().unwrap_or(page), part, &placed)
        });
        let composed = composed.or(viewed);
        // Over the regions, which an animation may stand in.
        let painted = match animated {
            [] => composed,
            _ => self
                .animations
                .paint_viewed(
                    &self.world,
                    &self.dynamics,
                    composed.as_ref().unwrap_or(page),
                    slide,
                    step,
                    |id| {
                        let mut animated = animated.iter();
                        animated.find(|(a, _)| *a == id).map(|(_, time)| *time)
                    },
                    view,
                )?
                .or(composed),
        };
        let Some(painted) = painted else {
            return Ok(Some((None, page.fragment.clone())));
        };
        let list = DisplayList::from_fragment(&painted.fragment);
        let mut message = Vec::new();
        for n in [u32::try_from(slide).unwrap_or(u32::MAX), PAINTED, step] {
            message.extend_from_slice(&n.to_le_bytes());
        }
        message.extend_from_slice(&folio_render::wire::encode(&list));
        Ok(Some((Some(Arc::from(message)), painted.fragment)))
    }
}

/// An element of the slide shown, as the `views` message gives it.
#[derive(Serialize)]
struct ElementMessage {
    /// Its number, as a string: numbers past 2^53 do not survive
    /// JavaScript's.
    id: String,
    /// Its reserved box on the slide, in points: x, y, width, height.
    rect: [f64; 4],
    /// Whether the step shown hides it, or it stands on another page of
    /// the step than the one shown.
    hidden: bool,
    /// Whether it has the focus.
    focused: bool,
    /// The states it is in.
    states: Vec<String>,
    /// Why its package could not answer the last event, which the
    /// presenter view shows: the element is as it was before (SPEC §10.5).
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
    /// What a window shows in its box, for an element that is more than
    /// drawn (`folio::live::Dynamic::embed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    embed: Option<serde_json::Value>,
}

/// A live region of the slide shown, as the `views` message gives it.
#[derive(Serialize)]
struct RegionMessage {
    /// Its number, as a string.
    id: String,
    /// Its box on the slide, in points: x, y, width, height.
    rect: [f64; 4],
    /// Where its rendering was taller than its box, which the overflow
    /// check missed, and was clipped to it, how tall it was, in points.
    overflow: Option<f64>,
}

/// An item of the accessible mirror.
#[derive(Serialize)]
struct MirrorMessage {
    id: String,
    role: &'static str,
    label: Option<String>,
    /// The value as text, with its unit.
    text: Option<String>,
    /// A number's or a duration's value, for `aria-valuenow`.
    now: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
    /// A toggle's state, for `aria-checked`.
    checked: Option<bool>,
    options: Vec<String>,
    states: Vec<String>,
    focused: bool,
}

/// The `views` message.
#[derive(Serialize)]
struct ViewsMessage {
    r#type: &'static str,
    slide: usize,
    step: u32,
    /// The page of the step shown, from 0.
    part: usize,
    seq: u64,
    /// Whether the step shows a painted page, which follows as a binary
    /// message unless the window has it.
    page: bool,
    /// The painted page's number, the same while the page is.
    painted: u64,
    elements: Vec<ElementMessage>,
    /// The live regions the step shows, which the runtime repaints as
    /// what they read changes.
    regions: Vec<RegionMessage>,
    mirror: Vec<MirrorMessage>,
    waiting: usize,
    paused: bool,
    pausable: bool,
    /// How many updates have missed the one-frame budget, or gave no
    /// rendering, since the presentation started (SPEC §10.5).
    missed: u64,
    /// How many reports the session cut short, as elements that bind each
    /// other's values set each other off without an end.
    cut: u64,
    /// The session's time when the message was made, in microseconds,
    /// from which `elapsed` counts.
    clock: u64,
    /// Where the timelines of the slide's animations that move stand
    /// (#1306).
    animations: Vec<animate::RunMessage>,
}

fn views_message(
    dynamics: &Dynamics,
    // The live regions, with how tall each clipped rendering shown was.
    regions: Option<(&Regions, &[(RegionId, f64)])>,
    session: &Session,
    Position { slide, step, part }: Position,
    seq: u64,
    painted: Option<u64>,
) -> ViewsMessage {
    let runtime = session.runtime();
    let elements = dynamics
        .on_slide(slide)
        .map(|d| {
            let on = d.placement.on_page(step, part);
            let rect = on.unwrap_or_else(|| {
                d.placement
                    .on_step(step)
                    .map_or(d.placement.rect, |(_, rect)| rect)
            });
            ElementMessage {
                id: d.id.0.to_string(),
                rect: [
                    rect.origin.x.to_pt(),
                    rect.origin.y.to_pt(),
                    rect.size.width.to_pt(),
                    rect.size.height.to_pt(),
                ],
                hidden: on.is_none(),
                focused: session.focus() == Some(d.id),
                states: runtime
                    .view(d.id)
                    .map(|v| v.states.iter().map(|s| s.to_string()).collect())
                    .unwrap_or_default(),
                problem: runtime
                    .view(d.id)
                    .and_then(|v| v.problem.as_ref().map(ToString::to_string)),
                embed: d.embed(),
            }
        })
        .collect();
    let regions = regions
        .into_iter()
        .flat_map(|(regions, clipped)| regions.on_slide(slide).map(move |r| (r, clipped)))
        .filter_map(|(r, clipped)| {
            let (_, rect) = r.rects_on(step).find(|(on, _)| *on == part)?;
            Some((r, clipped, rect))
        })
        .map(|(r, clipped, rect)| RegionMessage {
            overflow: clipped
                .iter()
                .find(|(id, _)| *id == r.id())
                .map(|(_, h)| *h),
            id: r.id().0.to_string(),
            rect: [
                rect.origin.x.to_pt(),
                rect.origin.y.to_pt(),
                rect.size.width.to_pt(),
                rect.size.height.to_pt(),
            ],
        })
        .collect();
    let mirror = session
        .mirror()
        .into_iter()
        .map(|item| {
            let number = |value: &Value| match value {
                Value::Number(n) => Some(n.get()),
                Value::Duration(s) => Some(s.get()),
                Value::Int(n) => Some(*n as f64),
                _ => None,
            };
            let value = item.value.as_ref().map(|value| {
                let shown = match value {
                    Value::Number(n) => format_number(n.get()),
                    Value::Duration(s) => format!("{} s", format_number(s.get())),
                    Value::Int(n) => n.to_string(),
                    Value::Bool(true) => "on".into(),
                    Value::Bool(false) => "off".into(),
                    Value::Str(s) => s.to_string(),
                    _ => String::new(),
                };
                match &item.unit {
                    Some(unit) if !unit.is_empty() => format!("{shown} {unit}"),
                    _ => shown,
                }
            });
            let text = item.words.as_ref().map(ToString::to_string).or(value);
            MirrorMessage {
                id: item.element.0.to_string(),
                role: item.role.aria(),
                label: item.label.as_ref().map(|l| l.to_string()),
                text,
                now: item.value.as_ref().and_then(number),
                min: item.range.map(|r| r.0),
                max: item.range.map(|r| r.1),
                checked: match item.value {
                    Some(Value::Bool(b)) => Some(b),
                    _ => None,
                },
                options: item.options.iter().map(|o| o.to_string()).collect(),
                states: item.states.iter().map(|s| s.to_string()).collect(),
                focused: item.focused,
            }
        })
        .collect();
    ViewsMessage {
        r#type: "views",
        slide,
        step,
        part,
        seq,
        page: painted.is_some(),
        painted: painted.unwrap_or(0),
        elements,
        regions,
        mirror,
        waiting: session.waiting().len(),
        paused: session.is_held(slide),
        pausable: session.is_pausable(slide),
        missed: 0,
        cut: session.cut_cascades(),
        clock: 0,
        animations: Vec::new(),
    }
}

/// A number as the mirror reads it: without a fraction where it has none,
/// else to three places at most.
fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A runner of a deck of `text`, which shows its first slide.
    fn runner_of(text: &str) -> Runner {
        let mut world = World::new(&format!(
            "[components]\ninputs = {{}}\ndraw3d = {{}}\n\n[project]\nentry = \"main.fol\"\n\
             edition = \"2027\"\ncompiler = \"{}\"\nlang = \"en-GB\"\n",
            folio::VERSION
        ))
        .unwrap();
        world.set_source("main.fol", text).unwrap();
        let slide = |i| Ok(live::slide(&world, None, i)?.map(Arc::new));
        let dynamics = Dynamics::new(&world, None, slide).unwrap();
        assert_eq!(dynamics.elements().len(), 1);
        let animations = Animations::new(&world, None, &dynamics, slide).unwrap();
        let regions = Regions::new(&world, None, &dynamics, slide).unwrap();
        let set = regions.set(&world);
        let mut runner = Runner::new(
            world,
            None,
            dynamics,
            animations,
            Some((regions, set)),
            Arc::default(),
        );
        runner.session.start();
        runner
    }

    /// A runner of a deck with a slider and a live region that reads it,
    /// then an empty slide, which shows the first slide.
    fn runner() -> Runner {
        let runner = runner_of(
            "#slide[\n  #slider(\"n\", label: [N], min: 1, max: 9, step: 1, value: 5)\n\n  \
             #live((n) => [Now #n.])\n]\n\n#slide[Next.]\n",
        );
        let regions = runner.regions.as_ref().map(|(regions, _)| regions);
        assert_eq!(regions.unwrap().regions().len(), 1);
        runner
    }

    /// Publishes what a runner shows now, for input taken at `began`; the
    /// `views` message.
    fn publish(runner: &mut Runner, began: Instant) -> serde_json::Value {
        let shown = Mutex::new(None);
        runner.publish(began, &shown, &broadcast::channel(8).0);
        let shown = shown.into_inner().unwrap().expect("a change to show");
        serde_json::from_str(&shown.json(0)).unwrap()
    }

    #[test]
    fn late_updates_are_shown_and_counted() {
        let mut runner = runner();
        // However long this machine takes, only what the test says is late
        // is late.
        runner.frames = Frames::new(Duration::from_secs(3600));
        let late = || Instant::now().checked_sub(Duration::from_secs(7200));
        let Some(began) = late() else {
            eprintln!("skipped: this machine started too recently");
            return;
        };
        // The first view of a slide is no update of it.
        let first = publish(&mut runner, began);
        assert_eq!((&first["missed"], &first["cut"]), (&0.into(), &0.into()));
        runner.session.tab(false);
        runner.session.key(Key::Right);
        let in_time = publish(&mut runner, Instant::now());
        assert_eq!(in_time["missed"], 0);
        runner.session.key(Key::Right);
        let missed = publish(&mut runner, late().unwrap());
        assert_eq!(missed["missed"], 1);
        // It is shown all the same.
        assert_eq!(missed["mirror"][0]["now"], 7.0);
        assert_eq!(missed["painted"], in_time["painted"].as_u64().unwrap() + 1);
        // A move is no update.
        runner.session.go_to(1, 1);
        assert_eq!(publish(&mut runner, late().unwrap())["missed"], 1);
        // Nothing of it all is kept.
        assert!(runner.session.deliveries().is_empty());
        assert!(runner.session.log().inputs.is_empty());
    }

    #[test]
    fn an_animation_with_a_turned_drawing_is_painted_here_while_it_runs() {
        let mut runner = runner_of(
            "#slide[#animate(from: 0s, to: 2s, duration: 2s, start: manual, t => [
              #draw3d(rotate: true, alt: \"A\")[#spot((t / 1s, 0, 0)) #spot((2, 2, 2))]])]\n",
        );
        let advance = |runner: &mut Runner, millis| {
            runner.session.advance_to(SessionTime::from_millis(millis));
        };
        let first = publish(&mut runner, Instant::now());
        assert!(first["animations"][0]["places"][0].is_array());
        runner.session.start_key();
        // The windows draw it by themselves, until it is turned.
        let running = publish(&mut runner, Instant::now());
        assert_eq!(running["animations"][0]["run"], "running");
        assert!(!runner.ticking());
        runner.session.tab(false);
        runner.session.key(Key::Right);
        let turned = publish(&mut runner, Instant::now());
        assert!(turned["animations"][0]["places"][0].is_null());
        assert!(runner.ticking());
        advance(&mut runner, 1000);
        let later = publish(&mut runner, Instant::now());
        assert_eq!(later["painted"], turned["painted"].as_u64().unwrap() + 1);
        // It rests once it has ended, as it was turned.
        advance(&mut runner, 2500);
        let ended = publish(&mut runner, Instant::now());
        assert_eq!(ended["painted"], later["painted"].as_u64().unwrap() + 1);
        assert!(!runner.ticking());
    }

    #[test]
    fn mirror_numbers_drop_needless_places() {
        assert_eq!(format_number(45.0), "45");
        assert_eq!(format_number(12.5), "12.5");
        assert_eq!(format_number(1.0 / 3.0), "0.333");
    }
}
