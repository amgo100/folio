//! The steps of a slide as PowerPoint plays them (SPEC §10.4, #1291): the
//! slides the writer makes of a slide's steps, joined where the step
//! planner (`folio_ooxml::deck::plan`) finds that PowerPoint can show a
//! change on one slide, with a click build sequence of entrances and
//! exits.
//!
//! Each step's slide is described by its parts: the title, the body's
//! paragraphs by their place in it, the pictures in placeholders by their
//! order, and the other shapes by the element each shows. A paragraph's
//! place stands for its box: a step that leaves out a paragraph moves the
//! paragraphs after it to other places, and a step that changes a
//! paragraph's look in any way but whole visibility makes the planner swap
//! or split, so two steps whose paragraphs share their places set them
//! alike. Entrances, exits, emphasis effects (#1292) and swaps of shapes
//! that are not placeholders (#1293) are written native; swaps of a
//! placeholder, its paragraphs' included, split. A group of DrawingML shapes
//! (a drawing written as shapes, a grouped template element, a backdrop)
//! takes its effects whole, as PowerPoint plays them on a group (#1402):
//! an effect on part of one, which PowerPoint drops, is never written, so a
//! step that changes part of a group swaps the whole group. A backdrop or box
//! behind the placeholders splits where a step changes its paint, and has a
//! copy where a clock's moment does. A drawing whose flipbook runs as split slides
//! (`super::flipbook`) splits where it starts. A swapped shape has a copy for each swap, as
//! the step the copy enters on has it, above it: the shape in view fades
//! out as its copy fades in, as in the verified fixture, and the copy is
//! the shape for the clicks after.
//!
//! An `#alert` that holds a whole paragraph is an emphasis effect on it
//! (`color(..)` as Change Font Colour, `bold` as Bold Reveal, `grow` as
//! Grow/Shrink, `pulse` as Pulse), and one that holds a whole shape, where
//! it grows or pulses. A paragraph that an alert colours or bolds on some
//! step is described without that colour or weight, so that the alert is
//! its emphasis, not a change of its look; where the alert ends, its colour
//! goes back by another colour change, while nothing takes bolding or
//! growing away, so those split there.

use std::collections::{HashMap, HashSet};

use folio_component::Location;
use folio_core::pipeline::slides::Cause;
use folio_core::pipeline::steps::{ControlKind, Effect as Named, StepControl};
use folio_ooxml::deck::effects::{Animated, Animation, Class, Effect, Preset, Target};
use folio_ooxml::deck::plan::{self, Action, Kind, Object, Seen, Step, Supports};
use folio_ooxml::deck::timeline::Timed;
use folio_ooxml::deck::transition::Transition;
use folio_ooxml::deck::{
    AreaText, Color, DeckPicture, DeckSlide, Frame, Paragraph, Shape, TextBody,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::SplitReason;

/// The native animation the writer writes: entrances, exits, emphasis
/// effects and swaps on shapes, pictures, paragraphs and whole groups of
/// DrawingML shapes.
const SUPPORTS: Supports = Supports::ALL;

/// The element each shape a step's slide holds outside its placeholders
/// shows, by its index in [`DeckSlide::shapes`] and [`DeckSlide::behind`],
/// as the writer placed them.
#[derive(Debug, Default, Clone)]
pub(super) struct Placed {
    /// The element of each of the slide's shapes.
    pub shapes: Vec<Option<Location>>,
    /// The element of each shape behind its placeholders.
    pub behind: Vec<Option<Location>>,
    /// The element whose shapes are being placed.
    current: Option<Location>,
}

impl Placed {
    /// Takes the shapes placed since the last note as the current
    /// element's, and `next` as the element whose shapes come next.
    pub(super) fn note(&mut self, slide: &DeckSlide, next: Option<Location>) {
        self.shapes.resize(slide.shapes.len(), self.current);
        self.behind.resize(slide.behind.len(), self.current);
        self.current = next;
    }
}

/// A step's slide as the writer made it, with the elements its parts show.
pub(super) struct Made {
    /// The slide.
    pub slide: DeckSlide,
    /// The element that is its title, or whose part is.
    pub title: Option<Location>,
    /// The elements in its picture placeholders.
    pub pictures: Vec<Location>,
    /// The block each body paragraph is the content of.
    pub owners: Vec<Location>,
    /// The area of each of its [`DeckSlide::areas`], by its place among
    /// the slide's areas, with the block each of its paragraphs is the
    /// content of.
    pub areas: Vec<(usize, Vec<Location>)>,
    /// The elements of its shapes.
    pub placed: Placed,
    /// The alerts the step emphasises.
    pub alerted: Vec<Location>,
    /// The step of the Folio slide it shows, from 1.
    pub step: u32,
}

impl Made {
    /// The block paragraph `n` of an area is the content of.
    fn owner(&self, area: usize, n: usize) -> Option<Location> {
        let (_, owners) = self.areas.iter().find(|(key, _)| *key == area)?;
        owners.get(n).copied()
    }

    /// The element a part shows, where it shows one.
    fn element(&self, key: Key) -> Option<Location> {
        match key {
            Key::Title => self.title,
            Key::Paragraph(n) => self.owners.get(n).copied(),
            Key::AreaParagraph(area, n) => self.owner(area, n),
            Key::Shape(at, _) | Key::Behind(at, _) => at,
            Key::Picture(n) => self.pictures.get(n).copied(),
            Key::Body | Key::Area(_) => None,
        }
    }
}

/// What the effects of a slide's elements are: the controls that hide and
/// show them, with each element's parent.
pub(super) struct Controls<'a> {
    /// The slide's controls.
    pub controls: &'a [StepControl],
    /// Each element's parent.
    pub parents: &'a HashMap<Location, Location>,
    /// The colour of body text that sets none, where Folio knows it: the
    /// colour a colour change takes it back to.
    pub text: Option<Color>,
    /// The drawings written as shapes whose flipbook runs as split slides
    /// from its start (SPEC §10.3), which show their state at `from` before
    /// it: the change to the start's state splits, as those slides need,
    /// instead of swapping the group.
    pub flipbooks: &'a HashSet<Location>,
    /// The elements that the states of the slide's dynamic elements restyle
    /// at its moments (SPEC §10.5), whose text's one colour is an emphasis.
    pub restyled: &'a [Location],
    /// Whether a shape a step changes may have a copy that fades in over
    /// it: not in an easy-to-edit file (SPEC §11.5), where it is another
    /// slide.
    pub copies: bool,
}

/// The moments of a slide, whose slides follow those of its steps
/// ([`folio_core::pipeline::slides::Slide::moments`]).
pub(super) struct Moments<'a> {
    /// What brings each.
    pub causes: &'a [Cause],
    /// The dynamic elements that play, whose shapes `super::clock` plays.
    pub plays: &'a HashSet<Location>,
}

/// A click on an element, from 1, and the effects it plays.
pub(super) type Click = (u32, Vec<Animated>);

/// What [`join`] makes of a slide.
#[derive(Default)]
pub(super) struct Joined {
    /// The slides, each with the steps it shows, from 1: click `k` of a
    /// joined slide brings in the `k`-th step after its first.
    pub slides: Vec<(DeckSlide, std::ops::RangeInclusive<u32>)>,
    pub planned: Planned,
    /// What plays on the last of them at the slide's moments, in order.
    pub timed: Vec<Timed>,
    /// What clicks on each dynamic element play there, a group of effects
    /// for each click that has some, by its number from 1.
    pub clicked: Vec<(Location, Vec<Click>)>,
    /// The elements that a moment changes in a way PowerPoint cannot play,
    /// each of a part it changes; `None` for a part of no one element.
    pub unplayed: Vec<Option<Location>>,
}

/// A part of a slide, as the planner keys it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Title,
    Body,
    /// A body paragraph, by its place in the body.
    Paragraph(usize),
    /// The text of an area, by its place among the slide's areas.
    Area(usize),
    /// A paragraph of an area, by its area and its place in it.
    AreaParagraph(usize, usize),
    /// A picture in a placeholder, by its order.
    Picture(usize),
    /// A shape, by its element and the order of the element's shapes.
    Shape(Option<Location>, usize),
    /// A shape behind the placeholders, likewise.
    Behind(Option<Location>, usize),
}

/// How a part looks on a step, without where its content comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Look {
    Text(TextBody),
    Paragraph(Paragraph),
    Picture(DeckPicture),
    Shape(Shape),
}

/// The emphasis a part is in on a step, as the planner compares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Emph {
    /// Text that an alert colours on other steps, in its own colour, where
    /// it has one throughout.
    Colour(Option<Color>),
    /// An alert's effect, with the step its pulse started on, so that a
    /// pulse that ends changes nothing and the next is another.
    Effect { effect: Effect, since: u32 },
}

/// What an alert does to the paint of text that a step's slide shows, and
/// that its paragraph's look leaves out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mask {
    Colour,
    Bold,
}

/// A frame for a part whose box no step changes but through its parts.
const PLACED: Frame = Frame {
    x: 0,
    y: 0,
    width: 0,
    height: 0,
};

/// The slides of a slide's steps as PowerPoint shows them: where the
/// planner joins steps, one slide with a click for each change. What changes
/// at its `moments`, whose slides are the last of `made`, plays on the last
/// of them by time. A black step is a slide of its own (SPEC §11.3), and the
/// moments after one play nothing.
pub(super) fn join(made: Vec<Made>, moments: &Moments<'_>, controls: &Controls<'_>) -> Joined {
    if made.iter().all(|m| !m.slide.black) {
        return join_lit(made, moments, controls);
    }
    let steps = made.len().saturating_sub(moments.causes.len());
    let dark = steps.checked_sub(1).and_then(|last| made.get(last));
    let plays = dark.is_some_and(|m| !m.slide.black);
    let still = Moments {
        causes: &[],
        plays: moments.plays,
    };
    let mut left = made
        .into_iter()
        .take(if plays { usize::MAX } else { steps });
    let mut next = left.next();
    let mut out = Joined::default();
    let mut before = 0u32;
    while let Some(first) = next.take() {
        let black = first.slide.black;
        let mut run = vec![first];
        next = left.next();
        while let Some(own) = next.take_if(|own| !black && !own.slide.black) {
            run.push(own);
            next = left.next();
        }
        let count = u32::try_from(run.len()).unwrap_or(u32::MAX);
        let moments = match next.is_none() && plays {
            true => moments,
            false => &still,
        };
        let own = join_lit(run, moments, controls);
        if before > 0 {
            let split = (before + 1, SplitReason::Black, None);
            out.planned.splits.push(split);
        }
        let splits = own.planned.splits.into_iter();
        let splits = splits.map(|(step, reason, part)| (step + before, reason, part));
        out.planned.splits.extend(splits);
        out.planned.swaps += own.planned.swaps;
        let slides = own.slides.into_iter();
        let slides = slides.map(|(slide, on)| (slide, on.start() + before..=on.end() + before));
        out.slides.extend(slides);
        (out.timed, out.clicked, out.unplayed) = (own.timed, own.clicked, own.unplayed);
        before += count;
    }
    if !plays && !moments.causes.is_empty() {
        out.unplayed.push(None);
    }
    out
}

/// [`join`], where no step is black.
fn join_lit(made: Vec<Made>, moments: &Moments<'_>, controls: &Controls<'_>) -> Joined {
    let steps = made.len().saturating_sub(moments.causes.len());
    if made.len() < 2 {
        let slides = made.into_iter().map(|m| (m.slide, 1..=1)).collect();
        return Joined {
            slides,
            ..Joined::default()
        };
    }
    let mut objects: Vec<Object<Key>> = Vec::new();
    let mut seen: Vec<Step<Key, Look, Emph>> = made
        .iter()
        .map(|m| describe(m, &mut objects, controls))
        .collect();
    pulses(&mut seen);
    // A drawing whose flipbook runs as split slides keeps them: any change
    // of it splits, as it did before groups took effects.
    let writes = |action: &Action<Key, Emph>| {
        let key = key_of(action);
        let flipping = matches!(key, Key::Shape(Some(at), _) if controls.flipbooks.contains(at));
        let copies = controls.copies || !matches!(action, Action::Swap(_));
        !flipping && copies && writes(action)
    };
    // A clock's moment cannot start another slide, so a box behind its text
    // has a copy there too.
    let writes_timed = |action: &Action<Key, Emph>| {
        matches!(action, Action::Swap(Key::Behind(..))) || writes(action)
    };
    let planned = plan::plan_with(&objects, &seen[..steps], SUPPORTS, &writes);
    let mut out = Joined {
        planned: Planned::of(&planned),
        ..Joined::default()
    };
    let every: Vec<&Made> = made.iter().collect();
    for (n, slide) in planned.slides.iter().enumerate() {
        let range = (slide.first as usize - 1)..(slide.last() as usize);
        let shown = slide.first..=slide.last();
        if n + 1 == planned.slides.len() && !moments.causes.is_empty() {
            // The slide of the last step goes on through the moments.
            let first = range.start;
            let Run {
                at,
                clicks,
                unplayed,
            } = timed(
                &objects,
                &mut seen,
                (first, steps),
                &every,
                (moments, controls),
                &writes_timed,
            );
            out.unplayed = unplayed;
            if at.len() > range.len() {
                let on: Vec<&Made> = at.iter().map(|&at| every[at]).collect();
                let looks: Vec<_> = at.iter().map(|&at| seen[at].clone()).collect();
                let mut slide = joined(&on, &looks, &clicks, controls);
                let later = slide.animation.clicks.split_off(range.len() - 1);
                for (effects, &step) in later.into_iter().zip(&at[range.len()..]) {
                    let effects = effects.into_iter().map(at_once);
                    match moments.causes[step - steps] {
                        Cause::Time(at) => {
                            let at = super::clock::millis(at);
                            out.timed.extend(effects.map(|a| by_time(a, at)));
                        }
                        Cause::Click(on, click) => {
                            let click = (click, effects.collect());
                            match out.clicked.iter_mut().find(|(at, _)| *at == on) {
                                Some((_, clicks)) => clicks.push(click),
                                None => out.clicked.push((on, vec![click])),
                            }
                        }
                    }
                }
                out.slides.push((slide, shown));
                continue;
            }
        }
        if slide.clicks.is_empty() {
            out.slides.push((made[range.start].slide.clone(), shown));
            continue;
        }
        let slide = joined(&every[range.clone()], &seen[range], &slide.clicks, controls);
        out.slides.push((slide, shown));
    }
    out
}

/// An effect of a step as it plays at a moment. A change of colour or of
/// what is in view is there at once, as in a live presentation; a copy
/// fades in.
fn at_once(mut animated: Animated) -> Animated {
    let effect = &mut animated.effect;
    if matches!(effect.preset, Preset::FontColor(_) | Preset::Appear) {
        effect.duration = 1;
    }
    animated
}

/// An effect that plays at a time.
fn by_time(animated: Animated, at: u32) -> Timed {
    Timed {
        at,
        target: animated.target,
        paragraph: animated.paragraph,
        effect: animated.effect,
    }
}

/// The steps and moments of a slide's last PowerPoint slide ([`timed`]).
struct Run {
    /// Those that change something in view, by their place among all.
    at: Vec<usize>,
    /// A click for each after the first.
    clicks: Vec<Vec<Action<Key, Emph>>>,
    /// The element of each part that a moment changes in a way the writer
    /// cannot write, which stays as the last step has it.
    unplayed: Vec<Option<Location>>,
}

/// The steps from `first` on, with the moments after the `steps`.
fn timed(
    objects: &[Object<Key>],
    seen: &mut [Step<Key, Look, Emph>],
    (first, steps): (usize, usize),
    made: &[&Made],
    (moments, controls): (&Moments<'_>, &Controls<'_>),
    writes: &dyn Fn(&Action<Key, Emph>) -> bool,
) -> Run {
    let (before, after) = seen.split_at_mut(steps);
    let last = &before[steps - 1];
    let freeze = |after: &mut [Step<Key, Look, Emph>], key: Key| {
        for step in after {
            match last.get(&key) {
                Some(seen) => step.insert(key, seen.clone()),
                None => step.remove(&key),
            };
        }
    };
    let mut unplayed = Vec::new();
    // The elements that play are drawn as they start.
    for object in objects {
        if let Key::Shape(Some(at), _) | Key::Behind(Some(at), _) = object.key
            && moments.plays.contains(&at)
        {
            freeze(after, object.key);
        }
    }
    let mut still: HashSet<usize> = HashSet::new();
    // Each pass freezes a part or leaves out a moment, or is the last.
    loop {
        let mut at: Vec<usize> = (first..steps).collect();
        let mut shown = last;
        for (n, step) in after.iter().enumerate() {
            if step != shown && !still.contains(&n) {
                at.push(steps + n);
                shown = step;
            }
        }
        let of = |at: usize| match at.checked_sub(steps) {
            None => before[at].clone(),
            Some(n) => after[n].clone(),
        };
        let looks: Vec<_> = at.iter().map(|&at| of(at)).collect();
        let mut planned = plan::plan_with(objects, &looks, SUPPORTS, writes);
        let split = planned.slides.get(1).map(|s| (s.first, s.split.clone()));
        let Some((step, reason)) = split else {
            let clicks = planned.slides.pop().map(|s| s.clicks).unwrap_or_default();
            // Clicks on an element may come at any time, so what they change
            // nothing else changes.
            let hidden = |key| {
                let on = &made[first..steps];
                on.iter().any(|made| hidden_on(made, key, controls))
            };
            let shared = shared(&clicks, &at[1..], (steps, moments.causes), &hidden);
            if let Some(key) = shared {
                let on = made[steps - 1..].iter().rev();
                unplayed.push(on.clone().find_map(|made| made.element(key)));
                freeze(after, key);
                continue;
            }
            return Run {
                at,
                clicks,
                unplayed,
            };
        };
        match reason {
            Some(
                plan::Reason::Moved(key)
                | plan::Reason::Partial(key)
                | plan::Reason::Unsupported(key),
            ) => {
                let on = made[steps - 1..].iter().rev();
                unplayed.push(on.clone().find_map(|made| made.element(key)));
                freeze(after, key);
            }
            // Nothing in view changes at it.
            _ => {
                let place = at
                    .get(step as usize - 1)
                    .and_then(|at| at.checked_sub(steps));
                match place {
                    Some(n) => still.insert(n),
                    // The steps themselves join: they did without it.
                    None => {
                        return Run {
                            at: (first..steps).collect(),
                            clicks: Vec::new(),
                            unplayed: vec![None],
                        };
                    }
                };
            }
        }
    }
}

/// The part an action plays on.
fn key_of(action: &Action<Key, Emph>) -> &Key {
    match action {
        Action::Enter(key) | Action::Exit(key) | Action::Swap(key) => key,
        Action::Emphasis { key, .. } => key,
    }
}

/// A part that clicks on an element change and that something else changes
/// too: a step, a clock or clicks on another element. `at` says which step or
/// moment each of `clicks` leads to, from the `steps` on. `hidden` says
/// whether some step hides a part, which no action shows where the
/// element's first state hides it too.
fn shared(
    clicks: &[Vec<Action<Key, Emph>>],
    at: &[usize],
    (steps, causes): (usize, &[Cause]),
    hidden: &dyn Fn(Key) -> bool,
) -> Option<Key> {
    // The element whose clicks change a part; `None` for anything else.
    let mut by: HashMap<Key, Option<Location>> = HashMap::new();
    for (actions, &at) in clicks.iter().zip(at) {
        let cause = at.checked_sub(steps).and_then(|n| match causes.get(n) {
            Some(Cause::Click(on, _)) => Some(*on),
            _ => None,
        });
        for action in actions {
            let key = key_of(action);
            let shared = *by.entry(*key).or_insert(cause) != cause;
            if shared || cause.is_some() && hidden(*key) {
                return Some(*key);
            }
        }
    }
    None
}

/// What the step planner made of a slide's steps, for the PPTX build's
/// animation coverage (`super::coverage`, #127): where it split and why,
/// and how many swaps it plays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Planned {
    /// Each split: the step that starts a slide, why, and the part it
    /// split for, where the reason names one.
    pub splits: Vec<(u32, SplitReason, Option<Part>)>,
    /// How many swaps its clicks play.
    pub swaps: u32,
}

impl Planned {
    fn of(plan: &plan::Plan<Key, Emph>) -> Self {
        let mut out = Self::default();
        for slide in &plan.slides {
            out.swaps += slide
                .clicks
                .iter()
                .flatten()
                .filter(|a| matches!(a, Action::Swap(_)))
                .count() as u32;
            let Some(reason) = &slide.split else {
                continue;
            };
            let (reason, key) = match reason {
                plan::Reason::Moved(key) => (SplitReason::Moved, Some(key)),
                plan::Reason::Partial(key) => (SplitReason::Partial, Some(key)),
                plan::Reason::Unsupported(key) => (SplitReason::Unsupported, Some(key)),
                plan::Reason::Still => (SplitReason::Still, None),
            };
            out.splits
                .push((slide.first, reason, key.map(|&key| Part::of(key))));
        }
        out
    }
}

/// A part of a slide a split names ([`Planned::splits`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Part {
    /// The title.
    Title,
    /// The body.
    Body,
    /// A paragraph of the body, by its place, from 0.
    Paragraph(usize),
    /// The text of an area of the layout.
    Area,
    /// A paragraph of an area, by its place, from 0.
    AreaParagraph(usize),
    /// A picture in a placeholder, by its order, from 0.
    Picture(usize),
    /// A shape of an element, where the writer knows which.
    Shape(Option<Location>),
}

impl Part {
    fn of(key: Key) -> Self {
        match key {
            Key::Title => Self::Title,
            Key::Body => Self::Body,
            Key::Paragraph(n) => Self::Paragraph(n),
            Key::Area(_) => Self::Area,
            Key::AreaParagraph(_, n) => Self::AreaParagraph(n),
            Key::Picture(n) => Self::Picture(n),
            Key::Shape(at, _) | Key::Behind(at, _) => Self::Shape(at),
        }
    }
}

/// Holds each pulse on after its alert ends, so that its end changes
/// nothing, and numbers each by the step it starts on, so that the next is
/// another.
fn pulses(steps: &mut [Step<Key, Look, Emph>]) {
    let mut keys: Vec<Key> = Vec::new();
    for key in steps.iter().flat_map(|s| s.keys()) {
        if !keys.contains(key) {
            keys.push(*key);
        }
    }
    for key in keys {
        let mut held: Option<Emph> = None;
        let mut was_pulsing = false;
        for (n, step) in steps.iter_mut().enumerate() {
            let Some(seen) = step.get_mut(&key) else {
                continue;
            };
            let pulsing = matches!(
                seen.emphasis,
                Some(Emph::Effect { effect, .. }) if effect.preset == Preset::Pulse
            );
            if pulsing {
                if !was_pulsing {
                    held = seen.emphasis.map(|e| match e {
                        Emph::Effect { effect, .. } => Emph::Effect {
                            effect,
                            since: n as u32 + 1,
                        },
                        other => other,
                    });
                }
                seen.emphasis = held;
            } else if seen.emphasis.is_none() && held.is_some() {
                seen.emphasis = held;
            } else {
                held = None;
            }
            was_pulsing = pulsing;
        }
    }
}

/// Whether the writer writes an action: a swap of a shape that is not a
/// placeholder, which has a copy; and a change of a part's emphasis, where
/// an earlier one can be undone, as nothing takes bolding or growing away,
/// and back to a colour only where Folio knows it.
fn writes(action: &Action<Key, Emph>) -> bool {
    match action {
        Action::Swap(key) => matches!(key, Key::Shape(..)),
        Action::Emphasis { from, to, .. } => emphasises(from.as_ref(), to.as_ref()),
        Action::Enter(_) | Action::Exit(_) => true,
    }
}

/// Whether the writer writes a change of a part's emphasis.
fn emphasises(from: Option<&Emph>, to: Option<&Emph>) -> bool {
    let preset = |e: Option<&Emph>| match e {
        Some(Emph::Effect { effect, .. }) => Some(effect.preset),
        _ => None,
    };
    let undone = matches!(
        preset(from),
        None | Some(Preset::Pulse | Preset::FontColor(_))
    );
    // A colour an alert gave stays where another effect follows it.
    let coloured = matches!(preset(from), Some(Preset::FontColor(_)));
    match to {
        None => false,
        Some(Emph::Colour(colour)) => undone && colour.is_some(),
        Some(Emph::Effect { effect, .. }) => {
            undone && (!coloured || matches!(effect.preset, Preset::FontColor(_)))
        }
    }
}

/// A step's slide with the provenance of what it writes left out, so that
/// steps that show the same compare alike.
pub(super) fn plain(slide: &DeckSlide) -> DeckSlide {
    let mut slide = slide.clone();
    slide.provenances_mut(&mut |p| *p = ProvenanceId(0));
    slide.notes = None;
    slide
}

/// Whether a paragraph is in view, and whether only part of it is: the
/// writer hides what a step hides as text that shows nothing.
fn shown(paragraph: &Paragraph) -> (bool, bool) {
    let hidden = paragraph.runs.iter().filter(|r| r.style.hidden).count();
    if paragraph.runs.is_empty() {
        (!paragraph.hidden, false)
    } else if hidden == paragraph.runs.len() {
        (false, false)
    } else if hidden == 0 && !paragraph.hidden {
        (true, false)
    } else {
        (true, true)
    }
}

/// A paragraph wholly in view or wholly hidden as it shows in view.
fn in_view(paragraph: &Paragraph) -> Paragraph {
    let mut paragraph = paragraph.clone();
    paragraph.hidden = false;
    for run in &mut paragraph.runs {
        run.style.hidden = false;
    }
    paragraph
}

/// A step's parts, adding to `objects` those it is the first to hold.
fn describe(
    made: &Made,
    objects: &mut Vec<Object<Key>>,
    controls: &Controls<'_>,
) -> Step<Key, Look, Emph> {
    let slide = plain(&made.slide);
    let mut step = Step::new();
    let mut put = |key: Key,
                   kind: Kind<Key>,
                   frame: Frame,
                   (shown, partial): (bool, bool),
                   look,
                   emphasis: Option<Emph>| {
        if !objects.iter().any(|o| o.key == key) {
            objects.push(Object { key, kind });
        }
        step.insert(
            key,
            Seen {
                frame,
                shown,
                look,
                emphasis,
                partial,
            },
        );
    };
    if let Some(title) = &slide.title {
        put(
            Key::Title,
            Kind::Shape,
            PLACED,
            (true, false),
            Look::Text(title.clone()),
            None,
        );
    }
    // The body and the areas' texts, each with its paragraphs.
    let nowhere = Vec::new();
    let body = slide.body.as_ref().map(|body| {
        let frame = slide.body_frame.unwrap_or(PLACED);
        (None, body, frame, &made.owners)
    });
    let areas = slide.areas.iter().enumerate().map(|(n, area)| {
        let (key, owners) = made.areas.get(n).map_or((n, &nowhere), |(k, o)| (*k, o));
        (Some(key), &area.body, area.frame, owners)
    });
    for (area, body, frame, owners) in body.into_iter().chain(areas) {
        let whole = area.map_or(Key::Body, Key::Area);
        // The text's own settings are its look: a change of them is a
        // change of the whole placeholder.
        put(
            whole,
            Kind::Shape,
            frame,
            (true, false),
            Look::Text(settings_of(body)),
            None,
        );
        for (n, paragraph) in body.paragraphs.iter().enumerate() {
            let (shown, partial) = shown(paragraph);
            let mut look = if partial {
                paragraph.clone()
            } else {
                in_view(paragraph)
            };
            let frame = Frame {
                y: n as i64,
                ..PLACED
            };
            let (emphasis, mask) = match owners.get(n) {
                Some(owner) => emphasis_of(*owner, &look, made, controls),
                None => (None, None),
            };
            if let Some(mask) = mask {
                unpaint(&mut look, mask);
            }
            put(
                match area {
                    Some(area) => Key::AreaParagraph(area, n),
                    None => Key::Paragraph(n),
                },
                Kind::Paragraph(whole),
                frame,
                (shown, partial),
                Look::Paragraph(look),
                emphasis,
            );
        }
    }
    for (n, (picture, frame)) in slide.pictures.iter().enumerate() {
        put(
            Key::Picture(n),
            Kind::Shape,
            *frame,
            (true, false),
            Look::Picture(picture.clone()),
            None,
        );
    }
    for (key, shape) in keyed(&slide.behind, &made.placed.behind, true) {
        put(
            key,
            Kind::Group,
            frame_of(shape),
            (true, false),
            Look::Shape(shape.clone()),
            None,
        );
    }
    for (key, shape) in keyed(&slide.shapes, &made.placed.shapes, false) {
        let kind = match shape {
            Shape::Drawing { .. } | Shape::Group { .. } => Kind::Group,
            Shape::Callout { bars, .. } if !bars.is_empty() => Kind::Group,
            _ => Kind::Shape,
        };
        // A whole shape grows or pulses; a colour or weight an alert
        // gives its text is a change of its look.
        let emphasis = match key {
            Key::Shape(Some(owner), _) => alert_of(owner, made, controls)
                .filter(|e| matches!(e.preset, Preset::Grow | Preset::Pulse))
                .map(|effect| Emph::Effect { effect, since: 0 }),
            _ => None,
        };
        put(
            key,
            kind,
            frame_of(shape),
            (true, false),
            Look::Shape(shape.clone()),
            emphasis,
        );
    }
    step
}

/// The alert controls that hold an element, nearest first.
fn alerts_holding<'a>(element: Location, controls: &Controls<'a>) -> Vec<&'a StepControl> {
    let mut found = Vec::new();
    let mut at = Some(element);
    // A tree, so the walk ends at the root; bounded all the same.
    for _ in 0..=controls.parents.len() {
        let Some(here) = at else { break };
        found.extend(
            controls
                .controls
                .iter()
                .filter(|c| c.kind == ControlKind::Alert && same_element(c.location, here)),
        );
        at = controls.parents.get(&here).copied();
    }
    found
}

/// Whether a step hides the element a part shows, or what holds it.
fn hidden_on(made: &Made, key: Key, controls: &Controls<'_>) -> bool {
    let hides = |c: &&StepControl| {
        !matches!(c.kind, ControlKind::Alert | ControlKind::Pause) && !c.steps.contains(made.step)
    };
    let hiding: Vec<&StepControl> = controls.controls.iter().filter(hides).collect();
    let above = |at| {
        let parents = controls.parents;
        std::iter::successors(Some(at), |at| parents.get(at).copied()).take(parents.len() + 1)
    };
    made.element(key)
        .is_some_and(|at| above(at).any(|at| hiding.iter().any(|c| same_element(c.location, at))))
}

/// The emphasis effect of the nearest alert that the step emphasises an
/// element with, as the writer paints only that one, where it names one
/// PowerPoint has.
fn alert_of(element: Location, made: &Made, controls: &Controls<'_>) -> Option<Effect> {
    alerts_holding(element, controls)
        .into_iter()
        .find(|c| made.alerted.contains(&c.location))
        .and_then(effect_of)
}

/// The emphasis effect of an alert, where PowerPoint has it: a colour
/// change to an opaque colour, bolding, growing or pulsing.
fn effect_of(control: &StepControl) -> Option<Effect> {
    let named = control.effects.emphasis.as_ref()?;
    let preset = match (named.name.as_str(), named.args.as_slice()) {
        ("color", [folio_component::Value::Color(c)]) if c.a == u8::MAX => {
            Preset::FontColor(Color::Rgb(folio_ooxml::theme::Rgb(c.r, c.g, c.b)))
        }
        ("bold", _) => Preset::Bold,
        ("grow", _) => Preset::Grow,
        ("pulse", _) => Preset::Pulse,
        _ => return None,
    };
    Some(Effect {
        class: Class::Emphasis,
        preset,
        duration: millis(named.duration.or(control.effects.duration)),
    })
}

/// What an alert does to its text's paint where it emphasises it.
fn paints(control: &StepControl) -> Option<Mask> {
    match control.effects.emphasis.as_ref()?.name.as_str() {
        "color" => Some(Mask::Colour),
        "bold" => Some(Mask::Bold),
        _ => None,
    }
}

/// What the alerts that hold an element do to its text's paint on the
/// steps they emphasise it: colour it, or bold it, but not both.
fn mask_of(element: Location, controls: &Controls<'_>) -> Option<Mask> {
    let mut masks = alerts_holding(element, controls)
        .into_iter()
        .filter_map(paints);
    let first = masks.next()?;
    masks.all(|m| m == first).then_some(first)
}

/// The emphasis of a body paragraph whose block is `owner` on a step, as
/// the step's slide shows it (`look`), and what to leave out of its look:
/// the paint of its alerts, where the step paints it with one, or where
/// the step paints none and its text is in one colour, or wholly not bold.
/// Anything else is a change of its look, which the planner swaps or
/// splits: a paragraph's text in several colours, which a colour change
/// would make one, or painted by an alert that the nearest one, which the
/// writer paints, is not.
fn emphasis_of(
    owner: Location,
    look: &Paragraph,
    made: &Made,
    controls: &Controls<'_>,
) -> (Option<Emph>, Option<Mask>) {
    let mask = mask_of(owner, controls);
    let active: Vec<&StepControl> = alerts_holding(owner, controls)
        .into_iter()
        .filter(|c| made.alerted.contains(&c.location))
        .collect();
    let nearest = active.first().copied();
    let effect = nearest.and_then(effect_of);
    let painted = mask.is_some_and(|m| active.iter().any(|c| paints(c) == Some(m)));
    match (effect, mask) {
        (Some(effect), Some(mask))
            if matches!(
                (effect.preset, mask),
                (Preset::FontColor(_), Mask::Colour) | (Preset::Bold, Mask::Bold)
            ) =>
        {
            // Its colour where the paragraph's text is in one, as a colour
            // change makes it.
            let one = match mask {
                Mask::Colour => colour_of(look, controls.text).is_some(),
                Mask::Bold => true,
            };
            match one {
                true => (Some(Emph::Effect { effect, since: 0 }), Some(mask)),
                false => (None, None),
            }
        }
        (_, Some(_)) if painted || nearest.is_some_and(|c| paints(c).is_some()) => (None, None),
        (Some(effect), Some(_)) => (Some(Emph::Effect { effect, since: 0 }), None),
        (Some(effect), None) => match effect.preset {
            Preset::Grow | Preset::Pulse => (Some(Emph::Effect { effect, since: 0 }), None),
            _ => (None, None),
        },
        (None, Some(Mask::Colour)) => match colour_of(look, controls.text) {
            Some(colour) => (Some(Emph::Colour(Some(colour))), Some(Mask::Colour)),
            None => (None, None),
        },
        (None, Some(Mask::Bold)) => {
            let plain = look.runs.iter().all(|r| r.style.bold != Some(true));
            (None, plain.then_some(Mask::Bold))
        }
        // One that a moment restyles: its colour is what changes.
        (None, None) if is_restyled(owner, controls) => match colour_of(look, controls.text) {
            Some(colour) => (Some(Emph::Colour(Some(colour))), Some(Mask::Colour)),
            None => (None, None),
        },
        (None, None) => (None, None),
    }
}

/// Whether a moment restyles an element or one that holds it.
fn is_restyled(element: Location, controls: &Controls<'_>) -> bool {
    if controls.restyled.is_empty() {
        return false;
    }
    let mut at = Some(element);
    // A tree, so the walk ends at the root; bounded all the same.
    for _ in 0..=controls.parents.len() {
        let Some(here) = at else { break };
        if controls.restyled.iter().any(|r| same_element(*r, here)) {
            return true;
        }
        at = controls.parents.get(&here).copied();
    }
    false
}

/// A paragraph's look without what its alerts paint.
fn unpaint(look: &mut Paragraph, mask: Mask) {
    for run in &mut look.runs {
        match mask {
            Mask::Colour => run.style.color = None,
            Mask::Bold => run.style.bold = None,
        }
    }
    // PowerPoint's effect bolds text and leaves equations light (measured,
    // #2056), so one that turns bold is a change of the look.
    if mask == Mask::Colour {
        for math in &mut look.math {
            math.style.color = None;
        }
    }
}

/// The one colour of a paragraph's text, or `None` where its runs differ
/// or one is in a colour Folio does not know.
fn colour_of(paragraph: &Paragraph, text: Option<Color>) -> Option<Color> {
    let mut colours = paragraph
        .runs
        .iter()
        .filter(|r| !r.text.trim().is_empty())
        .map(|r| r.style.color.or(text))
        .chain(paragraph.math.iter().map(|m| m.style.color.or(text)));
    let first = colours.next()??;
    colours.all(|c| c == Some(first)).then_some(first)
}

/// A step's shapes keyed by their elements: each the `n`th shape of its
/// element, behind the placeholders or above them.
fn keyed<'a>(
    shapes: &'a [Shape],
    owners: &[Option<Location>],
    behind: bool,
) -> Vec<(Key, &'a Shape)> {
    let mut seen: HashMap<Option<Location>, usize> = HashMap::new();
    shapes
        .iter()
        .enumerate()
        .map(|(n, shape)| {
            let owner = owners.get(n).copied().flatten();
            let count = seen.entry(owner).or_insert(0);
            *count += 1;
            let key = match behind {
                true => Key::Behind(owner, *count - 1),
                false => Key::Shape(owner, *count - 1),
            };
            (key, shape)
        })
        .collect()
}

/// A body's settings without its paragraphs.
fn settings_of(body: &TextBody) -> TextBody {
    let mut settings = body.clone();
    settings.paragraphs.clear();
    settings
}

/// Where a shape is on its slide.
pub(super) fn frame_of(shape: &Shape) -> Frame {
    match shape {
        Shape::Math { frame, .. }
        | Shape::Text { frame, .. }
        | Shape::Picture { frame, .. }
        | Shape::Table { frame, .. }
        | Shape::Drawing { frame, .. }
        | Shape::Lone { frame, .. }
        | Shape::Callout { frame, .. }
        | Shape::Group { frame, .. } => *frame,
    }
}

/// Sets where a shape is.
pub(super) fn set_frame(shape: &mut Shape, at: Frame) {
    match shape {
        Shape::Math { frame, .. }
        | Shape::Text { frame, .. }
        | Shape::Picture { frame, .. }
        | Shape::Table { frame, .. }
        | Shape::Drawing { frame, .. }
        | Shape::Lone { frame, .. }
        | Shape::Group { frame, .. } => *frame = at,
        Shape::Callout { frame, panel, .. } => {
            *frame = at;
            panel.frame = at;
        }
    }
}

/// One slide of the steps `made`, each object as the first of them that
/// shows it has it, with a click for each step after the first.
fn joined(
    made: &[&Made],
    steps: &[Step<Key, Look, Emph>],
    clicks: &[Vec<Action<Key, Emph>>],
    controls: &Controls<'_>,
) -> DeckSlide {
    // The step whose part an object takes: the first that shows it, else
    // the first that holds it.
    let source = |key: Key| {
        steps
            .iter()
            .position(|s| s.get(&key).is_some_and(|seen| seen.shown))
            .or_else(|| steps.iter().position(|s| s.contains_key(&key)))
    };
    let first = &made[0].slide;
    let mut slide = first.clone();
    // The title and its place from the step that shows it first (#2007).
    if let Some(step) = source(Key::Title) {
        slide.title = made[step].slide.title.clone();
        slide.title_frame = made[step].slide.title_frame;
    }
    // The body: its settings from the first step that has one, each place
    // its paragraph from the step that shows it first, in view.
    let text_of = |texts: &[Option<&TextBody>], key: &dyn Fn(usize) -> Key| {
        let places = texts.iter().flatten().map(|b| b.paragraphs.len()).max()?;
        let mut body = (*texts.iter().flatten().next()?).clone();
        body.paragraphs = (0..places)
            .filter_map(|n| {
                let at = source(key(n))?;
                let paragraph = texts[at]?.paragraphs.get(n)?;
                let shown = steps[at].get(&key(n)).is_some_and(|s| s.shown);
                Some(if shown {
                    in_view(paragraph)
                } else {
                    paragraph.clone()
                })
            })
            .collect();
        Some(body)
    };
    let bodies: Vec<_> = made.iter().map(|m| m.slide.body.as_ref()).collect();
    slide.body = text_of(&bodies, &Key::Paragraph);
    if let Some(step) = bodies.iter().position(Option::is_some) {
        slide.body_frame = made[step].slide.body_frame;
    }
    // The areas' texts likewise, in the order of the areas.
    let mut areas: Vec<usize> = made
        .iter()
        .flat_map(|m| m.areas.iter().map(|(key, _)| *key))
        .collect();
    areas.sort_unstable();
    areas.dedup();
    slide.areas.clear();
    // Each area's index in the slide's texts.
    let mut area_at: HashMap<usize, usize> = HashMap::new();
    for key in areas {
        let texts: Vec<_> = made
            .iter()
            .map(|m| {
                let n = m.areas.iter().position(|(k, _)| *k == key)?;
                m.slide.areas.get(n)
            })
            .collect();
        let bodies: Vec<_> = texts.iter().map(|t| t.map(|t| &t.body)).collect();
        let body = text_of(&bodies, &|n| Key::AreaParagraph(key, n));
        if let (Some(body), Some(area)) = (body, texts.iter().flatten().next()) {
            area_at.insert(key, slide.areas.len());
            slide.areas.push(AreaText {
                body,
                ..(*area).clone()
            });
        }
    }
    let pictures = made
        .iter()
        .map(|m| m.slide.pictures.len())
        .max()
        .unwrap_or(0);
    slide.pictures = (0..pictures)
        .filter_map(|n| {
            let at = source(Key::Picture(n))?;
            made[at].slide.pictures.get(n).cloned()
        })
        .collect();
    // The shapes, back to front: each that a step is the first to hold just
    // above what is below it on that step's slide.
    let mut order: Vec<Key> = Vec::new();
    for (step, made) in steps.iter().zip(made) {
        // Back to front, as the step's slide has them.
        let behind = keyed(&made.slide.behind, &made.placed.behind, true);
        let shapes = keyed(&made.slide.shapes, &made.placed.shapes, false);
        let keys = behind.into_iter().chain(shapes).map(|(key, _)| key);
        let mut above = 0;
        for key in keys.filter(|key| step.contains_key(key)) {
            above = match order.iter().position(|k| *k == key) {
                Some(at) => at + 1,
                None => {
                    order.insert(above, key);
                    above + 1
                }
            };
        }
    }
    // A shape as one step has it.
    let shape_at = |key: Key, at: usize| {
        let (list, owners) = match key {
            Key::Behind(..) => (&made[at].slide.behind, &made[at].placed.behind),
            _ => (&made[at].slide.shapes, &made[at].placed.shapes),
        };
        let (owner, nth) = match key {
            Key::Shape(o, n) | Key::Behind(o, n) => (o, n),
            _ => return None,
        };
        list.iter()
            .zip(owners.iter().chain(std::iter::repeat(&None)))
            .filter(|(_, o)| **o == owner)
            .nth(nth)
            .map(|(s, _)| s.clone())
    };
    // Each shape the planner swaps has a copy for each swap, as the step
    // the copy enters on has it, just above the shape it takes the place
    // of, which leaves as it enters (#1293).
    let swaps: Vec<(usize, Key)> = clicks
        .iter()
        .enumerate()
        .flat_map(|(n, actions)| {
            actions.iter().filter_map(move |a| match a {
                Action::Swap(key) => Some((n, *key)),
                _ => None,
            })
        })
        .collect();
    // The index of each shape and copy in the slide's shapes, or in those
    // behind its placeholders.
    let mut first: HashMap<Key, usize> = HashMap::new();
    let mut copies: HashMap<(usize, Key), usize> = HashMap::new();
    slide.shapes.clear();
    slide.behind.clear();
    for key in order {
        let Some(item) = source(key).and_then(|at| shape_at(key, at)) else {
            continue;
        };
        let list = match key {
            Key::Behind(..) => &mut slide.behind,
            _ => &mut slide.shapes,
        };
        first.insert(key, list.len());
        list.push(item);
        for &(n, _) in swaps.iter().filter(|(_, k)| *k == key) {
            if let Some(copy) = shape_at(key, n + 1) {
                copies.insert((n, key), list.len());
                list.push(copy);
            }
        }
    }
    // Which of a shape's copies the slide shows, as the clicks go.
    let mut current = first;
    // The clicks: each change's entrances, exits, emphasis effects and
    // swaps on their targets.
    let target_of = |key: Key, current: &HashMap<Key, usize>| {
        Some(match key {
            Key::Title => (Target::Title, None),
            Key::Body => (Target::Body, None),
            Key::Paragraph(p) => (Target::Body, Some(p as u32)),
            Key::Area(area) => (Target::Area(*area_at.get(&area)?), None),
            Key::AreaParagraph(area, p) => (Target::Area(*area_at.get(&area)?), Some(p as u32)),
            Key::Picture(p) => (Target::Picture(p), None),
            Key::Shape(..) => (Target::Shape(*current.get(&key)?), None),
            Key::Behind(..) => (Target::Behind(*current.get(&key)?), None),
        })
    };
    slide.animation = Animation {
        clicks: clicks
            .iter()
            .enumerate()
            .map(|(n, actions)| {
                let mut animated = Vec::new();
                for action in actions {
                    if let Action::Swap(key) = action {
                        let Some(&copy) = copies.get(&(n, *key)) else {
                            continue;
                        };
                        let owner = match *key {
                            Key::Shape(owner, _) | Key::Behind(owner, _) => owner,
                            _ => None,
                        };
                        let target = |at| match key {
                            Key::Behind(..) => Target::Behind(at),
                            _ => Target::Shape(at),
                        };
                        // The shape in view fades out as its copy fades in;
                        // a copy of a shape out of view enters as the shape
                        // would.
                        let before = steps[n].get(key).filter(|s| s.shown);
                        let fade = |class| Effect {
                            class,
                            preset: Preset::Fade,
                            duration: SWAP,
                        };
                        let entrance = match (before, current.get(key)) {
                            (Some(_), Some(&old)) => {
                                animated.push(Animated {
                                    target: target(old),
                                    paragraph: None,
                                    effect: fade(Class::Exit),
                                });
                                fade(Class::Entrance)
                            }
                            _ => effect(
                                owner,
                                Class::Entrance,
                                (made[n].step, made[n + 1].step),
                                controls,
                            ),
                        };
                        animated.push(Animated {
                            target: target(copy),
                            paragraph: None,
                            effect: entrance,
                        });
                        // A copy is drawn as it stands, not grown: it
                        // grows as the step has it, and pulses where the
                        // step starts a pulse.
                        let was = before.and_then(|s| s.emphasis);
                        if let Some(Emph::Effect { effect, .. }) =
                            steps[n + 1].get(key).and_then(|s| s.emphasis)
                            && (effect.preset == Preset::Grow
                                || (effect.preset == Preset::Pulse
                                    && steps[n + 1].get(key).and_then(|s| s.emphasis) != was))
                        {
                            animated.push(Animated {
                                target: target(copy),
                                paragraph: None,
                                effect,
                            });
                        }
                        current.insert(*key, copy);
                        continue;
                    }
                    let (key, effect) = match action {
                        Action::Enter(key) | Action::Exit(key) => {
                            let (class, at) = match action {
                                Action::Enter(_) => (Class::Entrance, n + 1),
                                _ => (Class::Exit, n),
                            };
                            let element = match *key {
                                Key::Paragraph(p) => made[at].owners.get(p).copied(),
                                Key::AreaParagraph(area, p) => made[at].owner(area, p),
                                Key::Shape(owner, _) | Key::Behind(owner, _) => owner,
                                _ => None,
                            };
                            let steps = (made[n].step, made[n + 1].step);
                            (*key, effect(element, class, steps, controls))
                        }
                        Action::Emphasis { key, from, to } => {
                            let Some(effect) = emphasis(*from, *to) else {
                                continue;
                            };
                            (*key, effect)
                        }
                        Action::Swap(_) => continue,
                    };
                    let Some((target, paragraph)) = target_of(key, &current) else {
                        continue;
                    };
                    animated.push(Animated {
                        target,
                        paragraph,
                        effect,
                    });
                    // What comes into view in an alert that grows or pulses
                    // it does so as it comes, as no still slide shows it,
                    // unless the click plays that emphasis already.
                    let element = match key {
                        Key::Paragraph(p) => made[n + 1].owners.get(p).copied(),
                        Key::AreaParagraph(area, p) => made[n + 1].owner(area, p),
                        Key::Shape(owner, _) | Key::Behind(owner, _) => owner,
                        _ => None,
                    };
                    let emphasised = actions
                        .iter()
                        .any(|a| matches!(a, Action::Emphasis { key: k, .. } if *k == key));
                    if let Action::Enter(_) = action
                        && !emphasised
                        && let Some(effect) =
                            element.and_then(|e| alert_of(e, made[n + 1], controls))
                        && matches!(effect.preset, Preset::Grow | Preset::Pulse)
                    {
                        animated.push(Animated {
                            target,
                            paragraph,
                            effect,
                        });
                    }
                }
                animated
            })
            .collect(),
    };
    slide
}

/// How long a swap's fades take, in milliseconds: those of the verified
/// fixture of simultaneous swaps.
const SWAP: u32 = 300;

/// The emphasis effect that changes a part's emphasis, as
/// [`writes`] lets the planner plan it: into an alert's effect, or back to
/// the part's own colour, as long as the effect it was in takes.
fn emphasis(from: Option<Emph>, to: Option<Emph>) -> Option<Effect> {
    match to? {
        Emph::Effect { effect, .. } => Some(effect),
        Emph::Colour(colour) => {
            let duration = match from {
                Some(Emph::Effect { effect, .. }) => effect.duration,
                _ => Effect::DURATION,
            };
            Some(Effect {
                class: Class::Emphasis,
                preset: Preset::FontColor(colour?),
                duration,
            })
        }
    }
}

/// The effect an element comes in or goes out with on the click from
/// step `steps.0` to step `steps.1`: that of the nearest control that
/// holds it and shows or hides it on that click, as the live renderer
/// plays it (SPEC §11.4), else Appear, PowerPoint's own default being a
/// slide's split.
fn effect(
    element: Option<Location>,
    class: Class,
    steps: (u32, u32),
    controls: &Controls<'_>,
) -> Effect {
    let (from, to) = steps;
    let changes = |c: &StepControl| {
        let showing = matches!(
            c.kind,
            ControlKind::Pause
                | ControlKind::Paused
                | ControlKind::Only
                | ControlKind::Uncover
                | ControlKind::Steps
                | ControlKind::Reveal
        );
        let (was, is) = (c.steps.contains(from), c.steps.contains(to));
        showing
            && match class {
                Class::Entrance => !was && is,
                Class::Exit => was && !is,
                Class::Emphasis => false,
            }
    };
    let mut at = element;
    let mut found = None;
    for _ in 0..=controls.parents.len() {
        let Some(here) = at else { break };
        // An element's own controls are nearer than those of what was made
        // of it: an `#uncover` that holds a whole paragraph after a
        // `#pause` comes in as the uncover has it, not as the pause on its
        // paragraph (#1405).
        if let Some(control) = controls
            .controls
            .iter()
            .filter(|c| same_element(c.location, here) && changes(c))
            .min_by_key(|c| made(c.location))
        {
            found = Some(control);
            break;
        }
        at = controls.parents.get(&here).copied();
    }
    let named = found.and_then(|c| {
        let named = match class {
            Class::Entrance => c.effects.entrance.as_ref(),
            Class::Exit => c.effects.exit.as_ref(),
            Class::Emphasis => None,
        };
        named.map(|n| (n, c.effects.duration))
    });
    let Some((named, duration)) = named else {
        return Effect {
            class,
            preset: Preset::Appear,
            duration: Effect::DURATION,
        };
    };
    Effect {
        class,
        preset: preset(named).unwrap_or(Preset::Appear),
        duration: millis(named.duration.or(duration)),
    }
}

/// A duration in seconds in whole milliseconds, from 1 ms to an hour, or
/// PowerPoint's default where none is given.
fn millis(seconds: Option<folio_component::Scalar>) -> u32 {
    seconds.map_or(Effect::DURATION, |s| {
        let ms = s.get() * 1000.0;
        if ms.is_finite() {
            ms.round().clamp(1.0, 3_600_000.0) as u32
        } else {
            Effect::DURATION
        }
    })
}

/// Whether a location is that of what was made of an element, such as the
/// paragraph of its text.
fn made(at: Location) -> bool {
    const MADE: u64 = 0b11 << 62;
    at.instance & MADE != 0
}

/// Whether a location is an element's, or that of what was made of it,
/// such as the paragraph of its text: what made it is in the instance's
/// top two bits (`folio_core::locate`).
pub(super) fn same_element(element: Location, at: Location) -> bool {
    const MADE: u64 = 0b11 << 62;
    element.source == at.source && element.instance & !MADE == at.instance & !MADE
}

/// A slide's `transition` as PowerPoint's (SPEC §10.2, §11.3): the
/// preset of the entrance of its name, with its duration, or `None` for an
/// effect with arguments it does not take.
pub(super) fn transition(named: &Named) -> Option<Transition> {
    Some(Transition {
        preset: preset(named)?,
        duration: named.duration.and_then(|s| {
            let ms = s.get() * 1000.0;
            ms.is_finite()
                .then(|| ms.round().clamp(1.0, 3_600_000.0) as u32)
        }),
    })
}

/// The preset of an effect Folio names.
fn preset(named: &Named) -> Option<Preset> {
    let args: Vec<&str> = named
        .args
        .iter()
        .map(|a| match a {
            folio_component::Value::Keyword(k) => Some(k.as_str()),
            folio_component::Value::Str(s) => Some(s.as_str()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    Preset::named(named.name.as_str(), &args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_ooxml::theme::Rgb;

    fn effect(preset: Preset) -> Emph {
        Emph::Effect {
            effect: Effect {
                class: Class::Emphasis,
                preset,
                duration: Effect::DURATION,
            },
            since: 0,
        }
    }

    fn seen(emphasis: Option<Emph>) -> Seen<Look, Emph> {
        Seen {
            frame: PLACED,
            shown: true,
            look: Look::Text(TextBody::default()),
            emphasis,
            partial: false,
        }
    }

    const BLACK: Color = Color::Rgb(Rgb(0, 0, 0));
    const RED: Preset = Preset::FontColor(Color::Rgb(Rgb(0xC0, 0x39, 0x2B)));

    #[test]
    fn what_the_writer_writes() {
        let change = |from: Option<Emph>, to: Option<Emph>| {
            writes(&Action::Emphasis {
                key: Key::Body,
                from,
                to,
            })
        };
        let plain = Some(Emph::Colour(Some(BLACK)));
        // Into a colour and back.
        assert!(change(plain, Some(effect(RED))));
        assert!(change(Some(effect(RED)), plain));
        // Not back to a colour Folio does not know.
        assert!(!change(Some(effect(RED)), Some(Emph::Colour(None))));
        // Bolding and growing stay.
        assert!(change(None, Some(effect(Preset::Bold))));
        assert!(!change(Some(effect(Preset::Bold)), None));
        assert!(!change(
            Some(effect(Preset::Grow)),
            Some(effect(Preset::Pulse))
        ));
        // A colour an alert gave stays under another effect.
        assert!(!change(Some(effect(RED)), Some(effect(Preset::Grow))));
        // A pulse is over by the next click.
        assert!(change(
            Some(effect(Preset::Pulse)),
            Some(effect(Preset::Grow))
        ));
        // A shape swaps for its copy; a placeholder has none.
        assert!(writes(&Action::Swap(Key::Shape(None, 0))));
        assert!(!writes(&Action::Swap(Key::Body)));
        assert!(!writes(&Action::Swap(Key::Picture(0))));
    }

    #[test]
    fn an_outer_alert_painted_under_a_nearer_one_is_a_change_of_look() {
        use folio_component::{Name, SourceRef, Value};
        use folio_core::pipeline::steps::{Effects, StepSet};
        let at = |n| Location {
            source: SourceRef(n),
            instance: 0,
        };
        let alert = |location, name: &str, args: Vec<Value>| StepControl {
            kind: ControlKind::Alert,
            location,
            span: folio_syntax::Span::detached(),
            steps: StepSet::default(),
            effects: Effects {
                emphasis: Some(Named {
                    name: Name::new(name).unwrap(),
                    args: args.into_iter().collect(),
                    duration: None,
                }),
                ..Effects::default()
            },
        };
        let red = Value::Color(folio_component::Color {
            r: 0xC0,
            g: 0x39,
            b: 0x2B,
            a: 0xFF,
        });
        // The paragraph is the inner alert's, inside the outer.
        let (outer, inner) = (at(1), at(2));
        let parents = HashMap::from([(inner, outer)]);
        let controls = [
            alert(outer, "color", vec![red]),
            alert(inner, "pulse", vec![]),
        ];
        let controls = Controls {
            copies: true,
            controls: &controls,
            parents: &parents,
            text: Some(BLACK),
            flipbooks: &HashSet::new(),
            restyled: &[],
        };
        let made = |alerted: Vec<Location>| Made {
            slide: DeckSlide::new(0),
            title: None,
            pictures: Vec::new(),
            owners: vec![inner],
            areas: Vec::new(),
            placed: Placed::default(),
            alerted,
            step: 1,
        };
        let look = Paragraph::new(vec![folio_ooxml::deck::DeckRun {
            text: "Text.".into(),
            style: folio_ooxml::deck::TextStyle::default(),
            provenance: ProvenanceId(0),
        }]);
        // Both: the writer paints the pulse only, the PDF the colour too.
        let (emphasis, mask) = emphasis_of(inner, &look, &made(vec![outer, inner]), &controls);
        assert_eq!((emphasis, mask), (None, None));
        // The colour alone is a colour change.
        let (emphasis, mask) = emphasis_of(inner, &look, &made(vec![outer]), &controls);
        assert!(
            matches!(emphasis, Some(Emph::Effect { .. })),
            "{emphasis:?}"
        );
        assert_eq!(mask, Some(Mask::Colour));
        // Neither: its own colour.
        let (emphasis, mask) = emphasis_of(inner, &look, &made(vec![]), &controls);
        assert_eq!(emphasis, Some(Emph::Colour(Some(BLACK))));
        assert_eq!(mask, Some(Mask::Colour));
    }

    #[test]
    fn a_pulse_is_held_until_the_next() {
        let pulse = effect(Preset::Pulse);
        let mut steps: Vec<Step<Key, Look, Emph>> =
            [None, Some(pulse), None, Some(pulse), Some(pulse)]
                .into_iter()
                .map(|e| [(Key::Body, seen(e))].into_iter().collect())
                .collect();
        pulses(&mut steps);
        let since: Vec<Option<u32>> = steps
            .iter()
            .map(|s| match s[&Key::Body].emphasis {
                Some(Emph::Effect { since, .. }) => Some(since),
                _ => None,
            })
            .collect();
        assert_eq!(since, [None, Some(2), Some(2), Some(4), Some(4)]);
    }

    #[test]
    fn an_element_plays_the_effect_of_the_control_its_click_changes() {
        use folio_component::{Name, SourceRef};
        use folio_core::pipeline::steps::{Effects, StepSet};
        let at = |n| Location {
            source: SourceRef(n),
            instance: 0,
        };
        let named = |name: &str| Named {
            name: Name::new(name).unwrap(),
            args: Default::default(),
            duration: None,
        };
        let control = |kind, location, steps: StepSet, entrance: Option<Named>| StepControl {
            kind,
            location,
            span: folio_syntax::Span::detached(),
            steps,
            effects: Effects {
                entrance,
                ..Effects::default()
            },
        };
        // `#uncover("2-")[#alert("3")[x]]`, the uncover fading in.
        let (uncover, alert) = (at(1), at(2));
        let parents = HashMap::from([(alert, uncover)]);
        let controls = [
            control(
                ControlKind::Uncover,
                uncover,
                StepSet {
                    ranges: [(2, None)].into_iter().collect(),
                },
                Some(named("fade")),
            ),
            control(
                ControlKind::Alert,
                alert,
                StepSet {
                    ranges: [(3, Some(3))].into_iter().collect(),
                },
                None,
            ),
        ];
        let controls = Controls {
            copies: true,
            controls: &controls,
            parents: &parents,
            text: Some(BLACK),
            flipbooks: &HashSet::new(),
            restyled: &[],
        };
        // The alert holds it nearest, but the uncover brings it in.
        let entrance = super::effect(Some(alert), Class::Entrance, (1, 2), &controls);
        assert_eq!(entrance.preset, Preset::Fade);
        // On a click that changes no control holding it, it appears.
        let none = super::effect(Some(alert), Class::Entrance, (2, 3), &controls);
        assert_eq!(none.preset, Preset::Appear);
        // `#uncover("-2")` with an exit: it fades out on the click from 2
        // to 3, and nothing goes on the click before.
        let gone = at(3);
        let leaving = [StepControl {
            effects: Effects {
                exit: Some(named("fade")),
                ..Effects::default()
            },
            ..control(
                ControlKind::Uncover,
                gone,
                StepSet {
                    ranges: [(1, Some(2))].into_iter().collect(),
                },
                None,
            )
        }];
        let controls = Controls {
            copies: true,
            controls: &leaving,
            parents: &parents,
            text: Some(BLACK),
            flipbooks: &HashSet::new(),
            restyled: &[],
        };
        let exit = super::effect(Some(gone), Class::Exit, (2, 3), &controls);
        assert_eq!(exit.preset, Preset::Fade);
        let early = super::effect(Some(gone), Class::Exit, (1, 2), &controls);
        assert_eq!(early.preset, Preset::Appear);
    }
}
