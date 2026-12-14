//! The step planner of SPEC §10.4: how PowerPoint shows a slide's steps.
//!
//! PowerPoint animates whole shapes or whole paragraphs, and shows and hides
//! them without reflow. For each change from one step of a slide to the
//! next, [`plan`] takes, in the order of §10.4:
//!
//! 1. a native effect on a whole shape or paragraph: an entrance where it
//!    comes into view, an exit where it leaves, an emphasis effect where
//!    only its emphasis changes ([`Action::Enter`], [`Action::Exit`],
//!    [`Action::Emphasis`]);
//! 2. for a paint change with no native effect, a swap between two copies
//!    of the shape, the old one leaving as the new one enters
//!    ([`Action::Swap`]);
//! 3. otherwise a split: the next step starts another PowerPoint slide,
//!    which looks like the same slide animated ([`Reason`]).
//!
//! A change that moves or resizes an object present before it, by the
//! geometric test of [`super::same_layout`], or that touches part of a
//! paragraph, splits. So does one the writer cannot yet write
//! ([`Supports`]), and one that changes nothing in view, since a click of
//! PowerPoint must play something. The planner is pure: it reads only the
//! steps the writer describes ([`Seen`]), so it is tested on synthetic
//! steps.

use super::{Frame, same_layout};
use std::collections::HashMap;
use std::hash::Hash;

/// What an object of a slide is, which decides what animates when it
/// changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Kind<K> {
    /// A shape PowerPoint animates whole: a placeholder, a text box, a
    /// picture or a table.
    Shape,
    /// A group of DrawingML shapes: a backdrop, a drawing written with
    /// `export-as: native`, an element written as grouped shapes. PowerPoint
    /// plays effects on a whole group as on a shape
    /// (`tests/office/pptx/group-effects.pptx`, #1402), where
    /// [`Supports::groups`] says the writer writes them.
    Group,
    /// A paragraph of the shape or group with this key, which PowerPoint
    /// animates on its own (`p:bldP`). A paint change of it with no native
    /// effect swaps the whole of that shape. A paragraph of a group is in
    /// one of the group's children, whose effects PowerPoint drops
    /// (`tests/office/pptx/group-children.pptx`, #1402): it has none of its
    /// own, and comes and goes only with its group: a change of its look
    /// swaps the group, and any other change of it alone splits.
    Paragraph(K),
}

/// An object of a slide that its steps show: a shape or a paragraph, in
/// the order [`plan`] lists its actions in, which should be the document
/// order.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Object<K> {
    /// The key that finds it in each [`Step`].
    pub key: K,
    /// What it is.
    pub kind: Kind<K>,
}

impl<K> Object<K> {
    /// A shape.
    pub fn shape(key: K) -> Self {
        Self {
            key,
            kind: Kind::Shape,
        }
    }

    /// A group of DrawingML shapes.
    pub fn group(key: K) -> Self {
        Self {
            key,
            kind: Kind::Group,
        }
    }

    /// A paragraph of the shape `of`.
    pub fn paragraph(key: K, of: K) -> Self {
        Self {
            key,
            kind: Kind::Paragraph(of),
        }
    }
}

/// How a step shows an object it has: one it leaves out is not in the step
/// at all.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Seen<L, E> {
    /// Its box on the slide: a shape's frame, a paragraph's lines.
    pub frame: Frame,
    /// Whether it is in view: `false` where the step hides it, its space
    /// kept.
    pub shown: bool,
    /// How it is painted on this step, without its emphasis: two equal
    /// looks draw alike. A shape's look leaves out what its paragraphs, as
    /// objects of their own, show.
    pub look: L,
    /// The native emphasis effect it is in, such as an alert's colour
    /// change, if any.
    pub emphasis: Option<E>,
    /// Whether what the step does to it (hides, emphasises, restyles)
    /// reaches only part of it, such as the text after a pause in its
    /// paragraph, or a word an alert emphasises. PowerPoint animates whole
    /// paragraphs only, so any change to or from such a state splits.
    pub partial: bool,
}

impl<L: PartialEq, E: PartialEq> Seen<L, E> {
    /// Whether two states draw the object alike, wherever it is.
    fn paints_as(&self, other: &Self) -> bool {
        self.shown == other.shown
            && self.look == other.look
            && self.emphasis == other.emphasis
            && self.partial == other.partial
    }
}

/// What one step of a slide shows of its objects, by key.
pub type Step<K, L, E> = HashMap<K, Seen<L, E>>;

/// The native animation the writer can write: an action it cannot write
/// splits ([`Reason::Unsupported`]), as every action does with
/// [`Supports::NONE`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Supports {
    /// Entrance and exit effects ([`Action::Enter`], [`Action::Exit`]).
    pub appear: bool,
    /// Emphasis effects ([`Action::Emphasis`]).
    pub emphasis: bool,
    /// Swaps between two copies of a shape ([`Action::Swap`]).
    pub swaps: bool,
    /// Any action on a whole group of DrawingML shapes ([`Kind::Group`]),
    /// and a swap of one for a paint change of its paragraphs. An effect
    /// on a paragraph of a group alone is never written: PowerPoint drops
    /// effects on a group's children.
    pub groups: bool,
}

impl Supports {
    /// No native animation: every step of a slide is a slide of its own.
    pub const NONE: Self = Self {
        appear: false,
        emphasis: false,
        swaps: false,
        groups: false,
    };

    /// Every native animation the planner knows.
    pub const ALL: Self = Self {
        appear: true,
        emphasis: true,
        swaps: true,
        groups: true,
    };
}

/// What one click of a PowerPoint slide does to an object.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Action<K, E> {
    /// It comes into view: its `entrance` effect.
    Enter(K),
    /// It leaves view: its `exit` effect.
    Exit(K),
    /// Only its emphasis changes, from one native emphasis effect, or none,
    /// to another, or none.
    Emphasis {
        /// The object.
        key: K,
        /// The emphasis it was in.
        from: Option<E>,
        /// The emphasis it is in after the click.
        to: Option<E>,
    },
    /// The shape with this key (the object's own, or the shape a paragraph
    /// is in) is swapped for a copy that shows each of its objects as the
    /// click's step does: the copy enters as the shape leaves, where it is
    /// in view. The copy's objects take no other action on that click.
    Swap(K),
}

/// Why a step starts a PowerPoint slide of its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Reason<K> {
    /// The object, present on an earlier step of the slide, has another
    /// box on this one: moved or resized, as a step that leaves out
    /// `#only` content moves what follows it.
    Moved(K),
    /// The change reaches part of the object only, such as the text after
    /// a pause in a paragraph.
    Partial(K),
    /// The change of this object needs an action the writer cannot write
    /// ([`Supports`]).
    Unsupported(K),
    /// Nothing in view changes, and a click must play something.
    Still,
}

/// A PowerPoint slide of a slide's steps: the first step it shows, then a
/// click for each step after it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlannedSlide<K, E> {
    /// The step it shows first, from 1.
    pub first: u32,
    /// Why the step before it did not go on with it, or `None` for the
    /// slide's first step.
    pub split: Option<Reason<K>>,
    /// Its clicks: the `n`th plays the change into step `first + n`, its
    /// actions in the order of the objects.
    pub clicks: Vec<Vec<Action<K, E>>>,
}

impl<K, E> PlannedSlide<K, E> {
    /// The last step it shows.
    pub fn last(&self) -> u32 {
        self.first + self.clicks.len() as u32
    }
}

/// How a slide's steps go into PowerPoint slides.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Plan<K, E> {
    /// The PowerPoint slides, in the order of their steps; each step on
    /// exactly one.
    pub slides: Vec<PlannedSlide<K, E>>,
}

impl<K, E> Plan<K, E> {
    /// The index in [`Plan::slides`], from 0, of the PowerPoint slide that
    /// shows a step, numbered from 1.
    pub fn slide_of(&self, step: u32) -> Option<usize> {
        self.slides
            .iter()
            .position(|slide| (slide.first..=slide.last()).contains(&step))
    }
}

/// The kind of each object [`plan`] is given, by key.
type Kinds<'a, K> = HashMap<&'a K, &'a Kind<K>>;

/// What the objects of the PowerPoint slide being planned stand as.
struct OnSlide<K, L, E> {
    /// Each object's box, from the first step of the slide that has it.
    frames: HashMap<K, Frame>,
    /// Each object's state as the slide stands.
    states: HashMap<K, State<L, E>>,
}

/// An object's state on the slide being planned.
struct State<L, E> {
    /// Whether it is in view.
    visible: bool,
    /// The look and emphasis its shape on the slide is written with: those
    /// of the first step that shows it, or of the copy it was last swapped
    /// into; `None` while no step has shown it.
    written: Option<(L, Option<E>)>,
    /// Whether the copy its shape was last swapped for leaves it out, as
    /// the step of the swap did: it comes back only in another copy.
    missing: bool,
}

impl<K: Eq + Hash + Clone, L: Clone, E: Clone> OnSlide<K, L, E> {
    /// A PowerPoint slide that starts on a step.
    fn start(step: &Step<K, L, E>, kinds: &Kinds<'_, K>) -> Self {
        Self {
            frames: frames(step, kinds),
            states: step
                .iter()
                .filter(|(key, _)| kinds.contains_key(key))
                .map(|(key, seen)| {
                    let state = State {
                        visible: seen.shown,
                        written: seen
                            .shown
                            .then(|| (seen.look.clone(), seen.emphasis.clone())),
                        missing: false,
                    };
                    (key.clone(), state)
                })
                .collect(),
        }
    }
}

/// The boxes of a step's objects that [`plan`] is given.
fn frames<K: Eq + Hash + Clone, L, E>(
    step: &Step<K, L, E>,
    kinds: &Kinds<'_, K>,
) -> HashMap<K, Frame> {
    step.iter()
        .filter(|(key, _)| kinds.contains_key(key))
        .map(|(key, seen)| (key.clone(), seen.frame))
        .collect()
}

/// Plans a slide's steps (SPEC §10.4): which go on one PowerPoint slide as
/// clicks of native effects and swaps, and where it splits, with what the
/// writer `supports`. `objects` lists every object the steps hold, in the
/// order of the actions on a click; a key a step holds that `objects` does
/// not list is not planned. A slide of no steps gives no slides.
///
/// The writer writes each object of a PowerPoint slide as the first of its
/// steps that shows it has it, or, where none does, as its first step that
/// holds it; and a swap's copy as the step of its click has each of the
/// shape's objects, leaving out those the step leaves out.
pub fn plan<K, L, E>(
    objects: &[Object<K>],
    steps: &[Step<K, L, E>],
    supports: Supports,
) -> Plan<K, E>
where
    K: Eq + Hash + Clone,
    L: Eq + Clone,
    E: Eq + Clone,
{
    plan_with(objects, steps, supports, &|_| true)
}

/// Whether the writer can write an action of a kind [`Supports`] says it
/// writes. PowerPoint's emphasis effects are not all undone by another
/// (nothing takes bolding away), and a placeholder has no copy to swap it
/// for, so the writer may write some actions of a kind and not others.
pub type Writes<'a, K, E> = &'a dyn Fn(&Action<K, E>) -> bool;

/// [`plan`], where `writes` says which actions the writer can write, of the
/// kinds `supports` says it writes: one it cannot splits
/// ([`Reason::Unsupported`]).
pub fn plan_with<K, L, E>(
    objects: &[Object<K>],
    steps: &[Step<K, L, E>],
    supports: Supports,
    writes: Writes<'_, K, E>,
) -> Plan<K, E>
where
    K: Eq + Hash + Clone,
    L: Eq + Clone,
    E: Eq + Clone,
{
    let Some(first) = steps.first() else {
        return Plan { slides: Vec::new() };
    };
    let kinds: Kinds<'_, K> = objects.iter().map(|o| (&o.key, &o.kind)).collect();
    let mut slides = vec![PlannedSlide {
        first: 1,
        split: None,
        clicks: Vec::new(),
    }];
    let mut on = OnSlide::start(first, &kinds);
    for (index, pair) in steps.windows(2).enumerate() {
        let [before, now] = pair else { continue };
        match click(objects, &kinds, &on, (before, now), supports, writes) {
            Ok(actions) => {
                advance(objects, &kinds, &mut on, now, &actions);
                if let Some(slide) = slides.last_mut() {
                    slide.clicks.push(actions);
                }
            }
            Err(reason) => {
                slides.push(PlannedSlide {
                    first: index as u32 + 2,
                    split: Some(reason),
                    clicks: Vec::new(),
                });
                on = OnSlide::start(now, &kinds);
            }
        }
    }
    Plan { slides }
}

/// The holder of an object: the shape a swap of it copies.
fn holder<K>(object: &Object<K>) -> &K {
    match &object.kind {
        Kind::Paragraph(of) => of,
        Kind::Shape | Kind::Group => &object.key,
    }
}

/// Whether the writer can write an action on an object as far as groups
/// go: an action on a whole group, or a swap of the group a paragraph is
/// in, where it writes actions on groups; never an effect on a paragraph
/// of a group alone, which PowerPoint drops as it drops effects on a
/// group's children (#1402).
fn on_group<K: Eq + Hash, E>(
    object: &Object<K>,
    action: &Action<K, E>,
    kinds: &Kinds<'_, K>,
    supports: Supports,
) -> bool {
    match &object.kind {
        Kind::Group => supports.groups,
        Kind::Shape => true,
        Kind::Paragraph(of) => match kinds.get(of) {
            Some(Kind::Group) => supports.groups && matches!(action, Action::Swap(_)),
            _ => true,
        },
    }
}

/// The actions of the click from `before` into `now`, or why `now` starts
/// a PowerPoint slide of its own.
fn click<K, L, E>(
    objects: &[Object<K>],
    kinds: &Kinds<'_, K>,
    on: &OnSlide<K, L, E>,
    (before, now): (&Step<K, L, E>, &Step<K, L, E>),
    supports: Supports,
    writes: Writes<'_, K, E>,
) -> Result<Vec<Action<K, E>>, Reason<K>>
where
    K: Eq + Hash + Clone,
    L: Eq + Clone,
    E: Eq + Clone,
{
    // The geometric test first: a box that moves cannot animate. Both maps
    // hold listed objects only, so a failed test names one.
    if !same_layout(&on.frames, &frames(now, kinds))
        && let Some(moved) = objects.iter().find(|object| {
            let (Some(was), Some(is)) = (on.frames.get(&object.key), now.get(&object.key)) else {
                return false;
            };
            *was != is.frame
        })
    {
        return Err(Reason::Moved(moved.key.clone()));
    }
    // Each action with the object it is for, so that a swap can take the
    // place of the actions of the objects in its copy, and whether the
    // writer can write it.
    let mut actions: Vec<(&Object<K>, Action<K, E>, bool)> = Vec::new();
    let mut swapped: Vec<&K> = Vec::new();
    for object in objects {
        let key = &object.key;
        let was = before.get(key).filter(|s| s.shown);
        let is = now.get(key).filter(|s| s.shown);
        // PowerPoint shows, hides and emphasises whole paragraphs: coming
        // into view in part, or changing in view where part of it is in
        // another state, splits. Leaving view whole does not.
        if let Some(seen) = is
            && (seen.partial || was.is_some_and(|s| s.partial))
            && !was.is_some_and(|s| s.paints_as(seen))
        {
            return Err(Reason::Partial(key.clone()));
        }
        let state = on.states.get(key);
        let visible = state.is_some_and(|s| s.visible);
        let group = |action: &Action<K, E>| on_group(object, action, kinds, supports);
        let Some(seen) = is else {
            if visible {
                let action = Action::Exit(key.clone());
                let writable = supports.appear && group(&action) && writes(&action);
                actions.push((object, action, writable));
            }
            continue;
        };
        let written = state.and_then(|s| s.written.as_ref());
        let missing = state.is_some_and(|s| s.missing);
        if missing || written.is_some_and(|(look, _)| *look != seen.look) {
            let shape = holder(object);
            if !swapped.contains(&shape) {
                let action = Action::Swap(shape.clone());
                let writable = supports.swaps && group(&action) && writes(&action);
                actions.push((object, action, writable));
                swapped.push(shape);
            }
            continue;
        }
        if !visible {
            let action = Action::Enter(key.clone());
            let writable = supports.appear && group(&action) && writes(&action);
            actions.push((object, action, writable));
        }
        if let Some((_, emphasis)) = written
            && *emphasis != seen.emphasis
        {
            let action = Action::Emphasis {
                key: key.clone(),
                from: emphasis.clone(),
                to: seen.emphasis.clone(),
            };
            let writable = supports.emphasis && group(&action) && writes(&action);
            actions.push((object, action, writable));
        }
    }
    // A copy shows each of its objects as the step does, so they take no
    // other action; and a paragraph comes and goes with its shape.
    let whole: Vec<(&K, bool)> = actions
        .iter()
        .filter_map(|(object, action, _)| match action {
            Action::Enter(key) if !matches!(object.kind, Kind::Paragraph(_)) => Some((key, true)),
            Action::Exit(key) if !matches!(object.kind, Kind::Paragraph(_)) => Some((key, false)),
            _ => None,
        })
        .collect();
    let mut kept = Vec::new();
    for (object, action, allowed) in &actions {
        let shape = holder(object);
        let paragraph = shape != &object.key;
        let covered = match action {
            Action::Swap(_) => false,
            Action::Enter(_) if paragraph => {
                swapped.contains(&shape) || whole.contains(&(shape, true))
            }
            Action::Exit(_) if paragraph => {
                swapped.contains(&shape) || whole.contains(&(shape, false))
            }
            _ => swapped.contains(&shape),
        };
        if covered {
            continue;
        }
        if !allowed {
            return Err(Reason::Unsupported(object.key.clone()));
        }
        kept.push(action.clone());
    }
    if kept.is_empty() {
        return Err(Reason::Still);
    }
    Ok(kept)
}

/// The slide's state after a click into `now`.
fn advance<K, L, E>(
    objects: &[Object<K>],
    kinds: &Kinds<'_, K>,
    on: &mut OnSlide<K, L, E>,
    now: &Step<K, L, E>,
    actions: &[Action<K, E>],
) where
    K: Eq + Hash + Clone,
    L: Clone,
    E: Clone,
{
    for (key, frame) in frames(now, kinds) {
        on.frames.entry(key).or_insert(frame);
    }
    for object in objects {
        let key = &object.key;
        let is = now.get(key);
        let copied = actions
            .iter()
            .any(|action| matches!(action, Action::Swap(shape) if shape == holder(object)));
        let state = on.states.entry(key.clone()).or_insert(State {
            visible: false,
            written: None,
            missing: false,
        });
        state.visible = is.is_some_and(|s| s.shown);
        match is {
            // What is in view is written as it now looks, by an entrance,
            // an emphasis or a copy.
            Some(seen) if seen.shown => {
                state.written = Some((seen.look.clone(), seen.emphasis.clone()));
                state.missing = false;
            }
            // A copy holds what the step hides as the step has it, and
            // leaves out what the step leaves out.
            Some(seen) if copied => {
                state.written = Some((seen.look.clone(), seen.emphasis.clone()));
                state.missing = false;
            }
            None if copied => {
                state.written = None;
                state.missing = true;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(y: i64) -> Frame {
        Frame {
            x: 0,
            y,
            width: 100,
            height: 10,
        }
    }

    /// A step's state of an object: in view or not, its look and emphasis.
    fn seen(
        y: i64,
        shown: bool,
        look: u8,
        emphasis: Option<&'static str>,
    ) -> Seen<u8, &'static str> {
        Seen {
            frame: at(y),
            shown,
            look,
            emphasis,
            partial: false,
        }
    }

    fn step(
        items: &[(&'static str, Seen<u8, &'static str>)],
    ) -> Step<&'static str, u8, &'static str> {
        items.iter().cloned().collect()
    }

    type Act = Action<&'static str, &'static str>;
    type Objects = Vec<Object<&'static str>>;
    type Steps = Vec<Step<&'static str, u8, &'static str>>;
    type Slides = Vec<(u32, Option<Reason<&'static str>>, Vec<Vec<Act>>)>;

    /// The plan as (first step, split reason, clicks) per PowerPoint slide.
    fn slides(planned: &Plan<&'static str, &'static str>) -> Slides {
        planned
            .slides
            .iter()
            .map(|s| (s.first, s.split.clone(), s.clicks.clone()))
            .collect()
    }

    /// A list of three items revealed one per step, as paragraphs of one
    /// placeholder.
    fn reveal() -> (Objects, Steps) {
        let objects = vec![
            Object::shape("body"),
            Object::paragraph("a", "body"),
            Object::paragraph("b", "body"),
            Object::paragraph("c", "body"),
        ];
        let steps = (1..=3)
            .map(|n| {
                step(&[
                    ("body", seen(0, true, 0, None)),
                    ("a", seen(0, true, 0, None)),
                    ("b", seen(10, n >= 2, 0, None)),
                    ("c", seen(20, n >= 3, 0, None)),
                ])
            })
            .collect();
        (objects, steps)
    }

    #[test]
    fn entrances_on_one_slide() {
        let (objects, steps) = reveal();
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(
                1,
                None,
                vec![vec![Action::Enter("b")], vec![Action::Enter("c")]]
            )]
        );
        assert_eq!(planned.slides[0].last(), 3);
        assert_eq!(planned.slide_of(3), Some(0));
        assert_eq!(planned.slide_of(4), None);
    }

    #[test]
    fn nothing_native_splits_every_step() {
        let (objects, steps) = reveal();
        let planned = plan(&objects, &steps, Supports::NONE);
        assert_eq!(
            slides(&planned),
            vec![
                (1, None, vec![]),
                (2, Some(Reason::Unsupported("b")), vec![]),
                (3, Some(Reason::Unsupported("c")), vec![]),
            ]
        );
        assert_eq!(planned.slide_of(2), Some(1));
    }

    #[test]
    fn exit_of_what_leaves_without_moving_anything() {
        // `#only("1")` on a figure set beside the text: it leaves, nothing
        // moves.
        let objects = vec![Object::shape("text"), Object::shape("figure")];
        let steps = vec![
            step(&[
                ("text", seen(0, true, 0, None)),
                ("figure", seen(50, true, 0, None)),
            ]),
            step(&[("text", seen(0, true, 0, None))]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![vec![Action::Exit("figure")]])]
        );
    }

    #[test]
    fn content_left_out_on_an_earlier_step_enters_later() {
        let objects = vec![Object::shape("figure")];
        let steps = vec![step(&[]), step(&[("figure", seen(50, true, 0, None))])];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![vec![Action::Enter("figure")]])]
        );
    }

    #[test]
    fn a_move_splits() {
        // `#only("1")` before a paragraph: on step 2 the paragraph moves up.
        let objects = vec![
            Object::shape("body"),
            Object::paragraph("only", "body"),
            Object::paragraph("after", "body"),
        ];
        let steps = vec![
            step(&[
                ("body", seen(0, true, 0, None)),
                ("only", seen(0, true, 0, None)),
                ("after", seen(10, true, 0, None)),
            ]),
            step(&[
                ("body", seen(0, true, 0, None)),
                ("after", seen(0, true, 0, None)),
            ]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![]), (2, Some(Reason::Moved("after")), vec![])]
        );
    }

    #[test]
    fn a_resize_splits() {
        let objects = vec![Object::shape("picture")];
        let mut grown = seen(0, true, 0, None);
        grown.frame.height = 20;
        let steps = vec![
            step(&[("picture", seen(0, true, 0, None))]),
            step(&[("picture", grown)]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(planned.slides[1].split, Some(Reason::Moved("picture")));
    }

    #[test]
    fn a_box_back_in_another_place_splits() {
        // In view at one place on step 1, left out on step 2, back at
        // another place on step 3: one shape cannot be both.
        let objects = vec![Object::shape("note")];
        let steps = vec![
            step(&[("note", seen(0, true, 0, None))]),
            step(&[]),
            step(&[("note", seen(40, true, 0, None))]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![
                (1, None, vec![vec![Action::Exit("note")]]),
                (3, Some(Reason::Moved("note")), vec![]),
            ]
        );
    }

    #[test]
    fn part_of_a_paragraph_splits() {
        // A pause in the middle of a paragraph: step 1 shows its first
        // half.
        let objects = vec![Object::shape("body"), Object::paragraph("p", "body")];
        let mut half = seen(0, true, 1, None);
        half.partial = true;
        let steps = vec![
            step(&[("body", seen(0, true, 0, None)), ("p", half.clone())]),
            step(&[
                ("body", seen(0, true, 0, None)),
                ("p", seen(0, true, 0, None)),
            ]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(planned.slides[1].split, Some(Reason::Partial("p")));
        // Unchanged in part, it does not split.
        let steps = vec![
            step(&[("body", seen(0, true, 0, None)), ("p", half.clone())]),
            step(&[
                ("body", seen(0, true, 0, None)),
                ("p", half),
                ("q", seen(10, true, 0, None)),
            ]),
        ];
        let objects = vec![
            Object::shape("body"),
            Object::paragraph("p", "body"),
            Object::paragraph("q", "body"),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![vec![Action::Enter("q")]])]
        );
    }

    #[test]
    fn emphasis_on_and_off() {
        // `#alert("2")` with `emphasis-effect: color(..)`.
        let objects = vec![Object::shape("box")];
        let steps = vec![
            step(&[("box", seen(0, true, 0, None))]),
            step(&[("box", seen(0, true, 0, Some("red")))]),
            step(&[("box", seen(0, true, 0, None))]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(
                1,
                None,
                vec![
                    vec![Action::Emphasis {
                        key: "box",
                        from: None,
                        to: Some("red")
                    }],
                    vec![Action::Emphasis {
                        key: "box",
                        from: Some("red"),
                        to: None
                    }],
                ]
            )]
        );
        let planned = plan(
            &objects,
            &steps,
            Supports {
                emphasis: false,
                ..Supports::ALL
            },
        );
        assert_eq!(planned.slides[1].split, Some(Reason::Unsupported("box")));
    }

    #[test]
    fn an_emphasis_the_writer_cannot_undo_splits() {
        // `emphasis-effect: bold` on and off: nothing takes bolding away.
        let objects = vec![Object::shape("box")];
        let steps = vec![
            step(&[("box", seen(0, true, 0, None))]),
            step(&[("box", seen(0, true, 0, Some("bold")))]),
            step(&[("box", seen(0, true, 0, None))]),
        ];
        let writes = |action: &Act| {
            matches!(
                action,
                Action::Emphasis {
                    from: None,
                    to: Some(_),
                    ..
                }
            )
        };
        let planned = plan_with(&objects, &steps, Supports::ALL, &writes);
        assert_eq!(
            slides(&planned),
            vec![
                (
                    1,
                    None,
                    vec![vec![Action::Emphasis {
                        key: "box",
                        from: None,
                        to: Some("bold")
                    }]]
                ),
                (3, Some(Reason::Unsupported("box")), vec![]),
            ]
        );
    }

    #[test]
    fn entering_in_emphasis_is_written_so() {
        // Hidden on step 1, in view and emphasised on step 2: it enters as
        // the first step that shows it has it, with no emphasis effect.
        let objects = vec![Object::shape("box")];
        let steps = vec![
            step(&[("box", seen(0, false, 0, None))]),
            step(&[("box", seen(0, true, 0, Some("red")))]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![vec![Action::Enter("box")]])]
        );
    }

    #[test]
    fn a_paint_change_with_no_native_effect_swaps() {
        // `arrow:step(2) { stroke-width: 2pt; }` on a drawing's picture.
        let objects = vec![Object::shape("drawing")];
        let steps = vec![
            step(&[("drawing", seen(0, true, 0, None))]),
            step(&[("drawing", seen(0, true, 1, None))]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![vec![Action::Swap("drawing")]])]
        );
        let planned = plan(
            &objects,
            &steps,
            Supports {
                swaps: false,
                ..Supports::ALL
            },
        );
        assert_eq!(
            planned.slides[1].split,
            Some(Reason::Unsupported("drawing"))
        );
    }

    #[test]
    fn a_paragraph_restyled_swaps_its_shape_once() {
        // Two paragraphs restyled and a third entering on the same step:
        // the copy shows them all as step 2 does.
        let objects = vec![
            Object::shape("box"),
            Object::paragraph("a", "box"),
            Object::paragraph("b", "box"),
            Object::paragraph("c", "box"),
            Object::shape("other"),
        ];
        let steps = vec![
            step(&[
                ("box", seen(0, true, 0, None)),
                ("a", seen(0, true, 0, None)),
                ("b", seen(10, true, 0, None)),
                ("c", seen(20, false, 0, None)),
                ("other", seen(50, false, 0, None)),
            ]),
            step(&[
                ("box", seen(0, true, 0, None)),
                ("a", seen(0, true, 1, None)),
                ("b", seen(10, true, 1, None)),
                ("c", seen(20, true, 0, None)),
                ("other", seen(50, true, 0, None)),
            ]),
            step(&[
                ("box", seen(0, true, 0, None)),
                ("a", seen(0, true, 1, None)),
                ("b", seen(10, true, 1, None)),
                ("c", seen(20, false, 0, None)),
                ("other", seen(50, true, 0, None)),
            ]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(
                1,
                None,
                vec![
                    vec![Action::Swap("box"), Action::Enter("other")],
                    vec![Action::Exit("c")],
                ]
            )]
        );
    }

    #[test]
    fn coming_back_restyled_swaps() {
        let objects = vec![Object::shape("box")];
        let steps = vec![
            step(&[("box", seen(0, true, 0, None))]),
            step(&[("box", seen(0, false, 0, None))]),
            step(&[("box", seen(0, true, 1, None))]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(
                1,
                None,
                vec![vec![Action::Exit("box")], vec![Action::Swap("box")]]
            )]
        );
    }

    #[test]
    fn groups_wait_for_their_support() {
        let objects = vec![
            Object::group("decorated"),
            Object::paragraph("text", "decorated"),
        ];
        let steps = vec![
            step(&[
                ("decorated", seen(0, true, 0, None)),
                ("text", seen(0, false, 0, None)),
            ]),
            step(&[
                ("decorated", seen(0, true, 0, None)),
                ("text", seen(0, true, 0, None)),
            ]),
        ];
        let planned = plan(
            &objects,
            &steps,
            Supports {
                groups: false,
                ..Supports::ALL
            },
        );
        assert_eq!(planned.slides[1].split, Some(Reason::Unsupported("text")));
        // PowerPoint drops effects on a group's children (#1402): a
        // paragraph of a group does not come into view on its own.
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(planned.slides[1].split, Some(Reason::Unsupported("text")));
    }

    #[test]
    fn whole_groups_animate_as_shapes() {
        // A group comes and goes with its paragraphs, and a paint change
        // of a paragraph of it swaps the whole group (#1402).
        let objects = vec![
            Object::group("drawing"),
            Object::paragraph("label", "drawing"),
        ];
        let steps = vec![
            step(&[]),
            step(&[
                ("drawing", seen(0, true, 0, None)),
                ("label", seen(0, true, 0, None)),
            ]),
            step(&[
                ("drawing", seen(0, true, 0, None)),
                ("label", seen(0, true, 1, None)),
            ]),
            step(&[]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(
                1,
                None,
                vec![
                    vec![Action::Enter("drawing")],
                    vec![Action::Swap("drawing")],
                    vec![Action::Exit("drawing")],
                ]
            )]
        );
        let planned = plan(
            &objects,
            &steps,
            Supports {
                groups: false,
                ..Supports::ALL
            },
        );
        assert_eq!(planned.slides.len(), 4);
    }

    #[test]
    fn a_step_that_changes_nothing_in_view_splits() {
        // An alert with no emphasis effect, or a step that hides what was
        // never in view.
        let objects = vec![Object::shape("box"), Object::shape("hidden")];
        let steps = vec![
            step(&[
                ("box", seen(0, true, 0, None)),
                ("hidden", seen(10, false, 0, None)),
            ]),
            step(&[("box", seen(0, true, 0, None))]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![]), (2, Some(Reason::Still), vec![])]
        );
    }

    #[test]
    fn after_a_split_the_next_slide_plans_from_its_own_first_step() {
        // Step 2 moves the text; step 3 then reveals a figure on that new
        // slide.
        let objects = vec![Object::shape("text"), Object::shape("figure")];
        let steps = vec![
            step(&[
                ("text", seen(0, true, 0, None)),
                ("figure", seen(50, false, 0, None)),
            ]),
            step(&[
                ("text", seen(5, true, 0, None)),
                ("figure", seen(50, false, 0, None)),
            ]),
            step(&[
                ("text", seen(5, true, 0, None)),
                ("figure", seen(50, true, 0, None)),
            ]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![
                (1, None, vec![]),
                (
                    2,
                    Some(Reason::Moved("text")),
                    vec![vec![Action::Enter("figure")]]
                ),
            ]
        );
        assert_eq!(planned.slide_of(1), Some(0));
        assert_eq!(planned.slide_of(3), Some(1));
    }

    #[test]
    fn one_step_and_none() {
        let objects = vec![Object::shape("box")];
        let planned = plan(
            &objects,
            &[step(&[("box", seen(0, true, 0, None))])],
            Supports::ALL,
        );
        assert_eq!(slides(&planned), vec![(1, None, vec![])]);
        let planned = plan::<&str, u8, &str>(&objects, &[], Supports::ALL);
        assert!(planned.slides.is_empty());
    }

    #[test]
    fn actions_follow_the_objects_order() {
        let objects = vec![Object::shape("z"), Object::shape("a")];
        let steps = vec![
            step(&[
                ("z", seen(0, false, 0, None)),
                ("a", seen(10, true, 0, None)),
            ]),
            step(&[
                ("z", seen(0, true, 0, None)),
                ("a", seen(10, false, 0, None)),
            ]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            planned.slides[0].clicks,
            vec![vec![Action::Enter("z"), Action::Exit("a")]]
        );
    }

    #[test]
    fn what_a_copy_leaves_out_comes_back_in_another() {
        // Step 2 restyles `a` and leaves `b` out, so the copy has no `b`;
        // on step 3 `b` is back, which needs another copy.
        let objects = vec![
            Object::shape("box"),
            Object::paragraph("a", "box"),
            Object::paragraph("b", "box"),
        ];
        let steps = vec![
            step(&[
                ("box", seen(0, true, 0, None)),
                ("a", seen(0, true, 0, None)),
                ("b", seen(10, true, 0, None)),
            ]),
            step(&[
                ("box", seen(0, true, 0, None)),
                ("a", seen(0, true, 1, None)),
            ]),
            step(&[
                ("box", seen(0, true, 0, None)),
                ("a", seen(0, true, 1, None)),
                ("b", seen(10, true, 0, None)),
            ]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(
                1,
                None,
                vec![vec![Action::Swap("box")], vec![Action::Swap("box")]]
            )]
        );
    }

    #[test]
    fn objects_not_listed_are_not_planned() {
        let objects = vec![Object::shape("figure")];
        let steps = vec![
            step(&[
                ("other", seen(0, true, 0, None)),
                ("figure", seen(50, false, 0, None)),
            ]),
            step(&[
                ("other", seen(5, true, 0, None)),
                ("figure", seen(50, true, 0, None)),
            ]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![vec![Action::Enter("figure")]])]
        );
    }

    #[test]
    fn a_swap_covers_what_the_writer_cannot_write_in_its_copy() {
        // The shape's emphasis changes and its paragraph is restyled: the
        // copy shows both, so no emphasis effect is needed.
        let objects = vec![Object::shape("box"), Object::paragraph("a", "box")];
        let steps = vec![
            step(&[
                ("box", seen(0, true, 0, None)),
                ("a", seen(0, true, 0, None)),
            ]),
            step(&[
                ("box", seen(0, true, 0, Some("red"))),
                ("a", seen(0, true, 1, None)),
            ]),
        ];
        let supports = Supports {
            emphasis: false,
            ..Supports::ALL
        };
        let planned = plan(&objects, &steps, supports);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![vec![Action::Swap("box")]])]
        );
    }

    #[test]
    fn a_paragraph_in_part_leaves_whole() {
        // A pause in a paragraph that `#only("1")` holds: on step 2 the
        // whole paragraph leaves, which an exit plays.
        let objects = vec![Object::shape("body"), Object::paragraph("p", "body")];
        let mut half = seen(0, true, 1, None);
        half.partial = true;
        let steps = vec![
            step(&[("body", seen(0, true, 0, None)), ("p", half)]),
            step(&[("body", seen(0, true, 0, None))]),
        ];
        let planned = plan(&objects, &steps, Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(1, None, vec![vec![Action::Exit("p")]])]
        );
    }

    #[test]
    fn paragraphs_come_and_go_with_their_shape() {
        let objects = vec![
            Object::shape("box"),
            Object::paragraph("a", "box"),
            Object::paragraph("b", "box"),
        ];
        let hidden = step(&[
            ("box", seen(0, false, 0, None)),
            ("a", seen(0, false, 0, None)),
            ("b", seen(10, false, 0, None)),
        ]);
        let shown = step(&[
            ("box", seen(0, true, 0, None)),
            ("a", seen(0, true, 0, None)),
            ("b", seen(10, true, 0, None)),
        ]);
        let planned = plan(&objects, &[hidden.clone(), shown, hidden], Supports::ALL);
        assert_eq!(
            slides(&planned),
            vec![(
                1,
                None,
                vec![vec![Action::Enter("box")], vec![Action::Exit("box")]]
            )]
        );
    }
}
