//! Steps (SPEC §10.1, §10.2): the steps the Sequence stage numbers on each
//! slide, and the style of each step that the Step styling stage gives.
//!
//! **Numbering.** The Sequence stage walks each slide in document order,
//! after styling, with Beamer's pause counter: it starts at 1, `#pause`
//! advances it, `+` in a step specification stands for its value and then
//! advances it, and `.` stands for the value the most recent `+` gave. Each
//! control is recorded on its slide as a [`StepControl`]:
//!
//! - `#pause` ([`ControlKind::Pause`]), and each element that comes after a
//!   pause on its slide, outermost first ([`ControlKind::Paused`]): visible
//!   from the step the pause starts, its space kept before it;
//! - `#only(on: ..)` ([`ControlKind::Only`]): present on its steps only, and
//!   taking no space on the others;
//! - `#uncover(on: ..)` ([`ControlKind::Uncover`]) and the `steps:` field of
//!   any element ([`ControlKind::Steps`]): visible on its steps, its space
//!   kept on the others;
//! - `#alert(on: ..)` ([`ControlKind::Alert`]): emphasised on its steps;
//! - each item of a list whose `reveal` is `true` ([`ControlKind::Reveal`]),
//!   as if it had `steps: "+-"`.
//!
//! A slide has as many steps as the highest step its controls name, and at
//! least one. A control applies to the element and all it holds;
//! [`Slide::state`](super::slides::Slide::state) gives what each step leaves
//! out, hides and emphasises. Content a variant does not show is on no
//! slide, so it never becomes a step. Steps never change numbering: they
//! are numbered after the counters a build resolves read the tree.
//!
//! **Styling.** The Step styling stage applies the `:step(..)` rules to the
//! elements of each slide they match, step by step, as a style delta
//! ([`StepStyles`]). A step whose delta sets only paint properties, and
//! that leaves out what the steps before leave out, keeps their layout; one
//! that sets a layout-affecting property, or that `#only` changes, is a
//! layout of its own ([`StepStyle::layout`]).

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Write as _};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Location, Name, Value};
use folio_syntax::Span;

use super::slides::{Slide, Slides};
use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::eval::Element;
use crate::style::{
    CellPlace, Child, ComputedStyle, Decl, Needs, NodeName, NodeView, Restyler, Role, StepRule,
    Styled, StyledNode, plain_view,
};

/// A set of steps: ranges of steps, each from its first step to its last,
/// or on from its first where it is open. Steps count from 1.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct StepSet {
    /// The ranges, in the order written: first and last step.
    pub ranges: EcoVec<(u32, Option<u32>)>,
}

impl StepSet {
    /// The steps of a `:step(..)` selector, whose ranges may be open at
    /// either end (`-3` is steps 1 to 3).
    pub fn of_selector(ranges: &[(Option<u64>, Option<u64>)]) -> Self {
        let clamp = |n: u64| u32::try_from(n).unwrap_or(u32::MAX).max(1);
        Self {
            ranges: ranges
                .iter()
                .map(|&(from, to)| (from.map_or(1, clamp), to.map(clamp)))
                .collect(),
        }
    }

    /// Whether it holds step `step`.
    pub fn contains(&self, step: u32) -> bool {
        self.ranges
            .iter()
            .any(|&(from, to)| step >= from && to.is_none_or(|to| step <= to))
    }

    /// The highest step it names: the last of a closed range, the first of
    /// an open one.
    pub fn highest(&self) -> u32 {
        self.ranges
            .iter()
            .map(|&(from, to)| to.unwrap_or(from).max(from))
            .max()
            .unwrap_or(1)
    }

    /// The lowest step it holds.
    pub fn lowest(&self) -> u32 {
        self.ranges.iter().map(|&(from, _)| from).min().unwrap_or(1)
    }
}

impl fmt::Display for StepSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (from, to)) in self.ranges.iter().enumerate() {
            if i > 0 {
                f.write_char(',')?;
            }
            match to {
                Some(to) if to == from => write!(f, "{from}")?,
                Some(to) => write!(f, "{from}-{to}")?,
                None => write!(f, "{from}-")?,
            }
        }
        Ok(())
    }
}

/// Beamer's pause counter on one slide (SPEC §10.1).
#[derive(Debug, Clone)]
pub(crate) struct Counter {
    /// Its value: the step `+` stands for next.
    value: u32,
    /// The value the most recent `+` stood for.
    last_plus: Option<u32>,
    /// The step from which what follows the last `#pause` is visible.
    pub(crate) paused: u32,
    /// The highest step named so far.
    pub(crate) highest: u32,
}

impl Counter {
    /// The counter at the start of a slide.
    pub(crate) fn new() -> Self {
        Self {
            value: 1,
            last_plus: None,
            paused: 1,
            highest: 1,
        }
    }

    /// `#pause`: what follows is visible from the next step.
    pub(crate) fn pause(&mut self) -> u32 {
        self.value += 1;
        self.paused = self.value;
        self.highest = self.highest.max(self.paused);
        self.paused
    }

    /// Resolves a step specification written in content: single steps
    /// (`3`), ranges (`2-4`), open ranges (`2-`, `-3`) and lists of them
    /// (`1,3-4`), where `+` and `.` stand for steps of the counter.
    pub(crate) fn resolve(&mut self, text: &str) -> Result<StepSet, EcoString> {
        // A specification that fails leaves the counter as it was.
        let mut counter = self.clone();
        let set = counter.resolve_on(text)?;
        *self = counter;
        Ok(set)
    }

    /// [`Self::resolve`], advancing the counter as it goes.
    fn resolve_on(&mut self, text: &str) -> Result<StepSet, EcoString> {
        let malformed = || {
            eco_format!(
                "`{text}` is not a step specification; write steps such as `\"3\"`, `\"2-4\"`, \
                 `\"2-\"`, `\"1,3-4\"` or `\"+-\"`"
            )
        };
        if text.trim().is_empty() {
            return Err(malformed());
        }
        let mut ranges = EcoVec::new();
        for item in text.split(',').map(str::trim) {
            let mut step = |s: &str| -> Result<u32, EcoString> {
                match s {
                    "+" => {
                        let value = self.value;
                        self.last_plus = Some(value);
                        self.value += 1;
                        Ok(value)
                    }
                    "." => self.last_plus.ok_or_else(|| {
                        EcoString::from(
                            "`.` stands for the step of a `+` before it on its slide, and there \
                             is none",
                        )
                    }),
                    _ if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
                        match s.parse::<u32>() {
                            Ok(n) if n >= 1 => Ok(n),
                            _ => Err(malformed()),
                        }
                    }
                    _ => Err(malformed()),
                }
            };
            let range = match item.split_once('-') {
                None => {
                    let n = step(item)?;
                    (n, Some(n))
                }
                Some(("", "")) => return Err(malformed()),
                Some((from, to)) => {
                    let from = if from.is_empty() { 1 } else { step(from)? };
                    let to = if to.is_empty() { None } else { Some(step(to)?) };
                    if to.is_some_and(|to| to < from) {
                        return Err(eco_format!("`{item}` in `{text}` ends before it starts"));
                    }
                    (from, to)
                }
            };
            ranges.push(range);
        }
        let set = StepSet { ranges };
        self.highest = self.highest.max(set.highest());
        Ok(set)
    }
}

/// What a step control is (SPEC §10.1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum ControlKind {
    /// `#pause`: its steps are those from the one it starts.
    Pause,
    /// An element after a `#pause`: visible from the step the pause starts,
    /// its space kept before.
    Paused,
    /// `#only`: present on its steps, taking no space on the others.
    Only,
    /// `#uncover`: visible on its steps, its space kept on the others.
    Uncover,
    /// The `steps:` field: as `#uncover`.
    Steps,
    /// `#alert`: emphasised on its steps.
    Alert,
    /// An item of a list with `reveal: true`: as `steps: "+-"`.
    Reveal,
}

impl ControlKind {
    /// The name of the kind, as the golden files of steps write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Paused => "paused",
            Self::Only => "only",
            Self::Uncover => "uncover",
            Self::Steps => "steps",
            Self::Alert => "alert",
            Self::Reveal => "reveal",
        }
    }
}

/// A step control on a slide: an element and the steps it applies on.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StepControl {
    /// What it is.
    pub kind: ControlKind,
    /// The element it applies to, with all it holds: the `#pause`, the
    /// `#only`, `#uncover` or `#alert`, the element with `steps:`, the
    /// element after a pause, or the revealed item.
    pub location: Location,
    /// The element in its source.
    pub span: Span,
    /// Its steps.
    pub steps: StepSet,
    /// How the element appears, leaves and is emphasised (SPEC §10.2): its
    /// computed `entrance`, `exit` and `emphasis-effect`.
    pub effects: Effects,
}

/// The effects of an element (SPEC §10.2): paint, which PDF does not show
/// and the PPTX writer and live renderer play.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Effects {
    /// How it appears: `entrance`.
    pub entrance: Option<Effect>,
    /// How it leaves: `exit`.
    pub exit: Option<Effect>,
    /// How it is emphasised: `emphasis-effect`.
    pub emphasis: Option<Effect>,
    /// How it changes state: `state-effect` (SPEC §3.2).
    pub state: Option<Effect>,
    /// How long its effects take where they give no duration: `duration`,
    /// in seconds.
    pub duration: Option<folio_component::Scalar>,
}

/// An effect (SPEC §10.2): `fade 250ms`, `wipe(from-left) 400ms`,
/// `color($accent)`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Effect {
    /// Its name: `fade`, `wipe`, `color`.
    pub name: Name,
    /// Its arguments: `from-left`, a colour.
    pub args: EcoVec<Value>,
    /// How long it takes, in seconds, if given.
    pub duration: Option<folio_component::Scalar>,
}

/// The effects `entrance` and `exit` name, and `transition` too: those
/// PowerPoint has natively (SPEC §10.2).
pub const ENTRANCE_EFFECTS: [&str; 5] = ["appear", "fade", "wipe", "fly-in", "zoom"];

/// The effects `emphasis-effect` names: a colour change, bolding, growing
/// and pulsing (SPEC §10.2).
pub const EMPHASIS_EFFECTS: [&str; 4] = ["color", "bold", "grow", "pulse"];

/// The effects a property of the animation group may name, or `None` for
/// one that names none (`duration`).
pub fn effects_of(property: &str) -> Option<Vec<&'static str>> {
    Some(match property {
        "entrance" | "exit" | "transition" => ENTRANCE_EFFECTS.to_vec(),
        "emphasis-effect" => EMPHASIS_EFFECTS.to_vec(),
        "state-effect" => ENTRANCE_EFFECTS
            .iter()
            .chain(EMPHASIS_EFFECTS.iter())
            .copied()
            .collect(),
        _ => return None,
    })
}

impl Effect {
    /// The effect a computed value of an effect property gives: `none`, or
    /// an effect's name or call, followed by a duration where given.
    /// `None` for `none` and for a value that is no effect.
    pub fn of(value: &Value) -> Option<Self> {
        let (head, duration) = match value {
            Value::Array(items) => match items.as_slice() {
                [head] => (head, None),
                [head, Value::Duration(d)] => (head, Some(*d)),
                _ => return None,
            },
            head => (head, None),
        };
        let (name, args) = match head {
            Value::Keyword(name) => (name.clone(), EcoVec::new()),
            Value::Call(name, args) => (name.clone(), args.clone()),
            _ => return None,
        };
        Some(Self {
            name,
            args,
            duration,
        })
    }

    /// Checks the value of the effect property `property`: `none`, or one
    /// of the effects it names, as a name or a call, followed by a duration
    /// where given. The message says what is wrong.
    pub fn check(property: &str, value: &Value) -> Result<(), EcoString> {
        let Some(names) = effects_of(property) else {
            return Ok(());
        };
        if matches!(value, Value::None) {
            return Ok(());
        }
        let list = names
            .iter()
            .map(|n| eco_format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ");
        match Self::of(value) {
            Some(effect) if names.contains(&effect.name.as_str()) => Ok(()),
            Some(effect) => Err(eco_format!(
                "`{}` is not an effect of `{property}`, which takes {list}, each followed by a \
                 duration where given",
                effect.name
            )),
            None => Err(eco_format!(
                "`{property}` takes `none` or an effect, {list}, followed by a duration where \
                 given, such as `fade 250ms`"
            )),
        }
    }
}

/// The steps of a slide after Step styling (SPEC §2.1, §10.2): for each
/// step, the elements the `:step` rules restyle and the layout it is part
/// of.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct SlideSteps {
    /// The steps, from the first.
    pub steps: EcoVec<StepStyle>,
}

/// One step of a slide after Step styling.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct StepStyle {
    /// The elements the `:step` rules restyle on this step, with their
    /// style on it, in document order; those that inherit what changed are
    /// among them.
    pub restyled: EcoVec<(Location, ComputedStyle)>,
    /// The parts of elements that they restyle, such as a caption or a
    /// marker, each by its element, its place below it ([`part_path`]) and
    /// its style on the step.
    pub parts: EcoVec<(Location, EcoString, ComputedStyle)>,
    /// The layout it is part of, counted from 0 in the order of the slide's
    /// steps: steps of one layout differ only in paint and in what
    /// `#uncover`, pauses, `steps:` and `reveal` hide, which keeps its
    /// space; a step whose `#only` or layout-affecting `:step` rules differ
    /// from those of an earlier step is a layout of its own.
    pub layout: u32,
}

/// The steps of every slide of a build after Step styling, in the order of
/// its slides.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct StepStyles {
    /// Each slide's steps.
    pub slides: EcoVec<SlideSteps>,
}

/// Styles the steps of a build's slides (SPEC §2.1, §10.2): matches the
/// `:step` rules of its stylesheets and of the scoped rules in its content
/// against the elements of its slides, and gives each step of each slide
/// the styles its rules change. `root` is the build's document tree before
/// Select, the tree the cascade matches, so that a structural selector
/// counts the same siblings with `:step` as without it (#914).
pub(crate) fn style(
    db: &dyn Db,
    build: Build<'_>,
    styled: &Styled,
    slides: &Slides,
    root: &Element,
) -> StepStyles {
    let mut out = StepStyles {
        slides: slides
            .slides
            .iter()
            .map(|slide| SlideSteps {
                steps: (0..slide.steps).map(|_| StepStyle::default()).collect(),
            })
            .collect(),
    };

    let found = matched(db, build, styled, slides, root);
    let Matched {
        rules,
        matched,
        order,
        units,
        on_slide,
    } = &found;

    // A rule naming steps beyond the last of a slide it matches on.
    let mut warned = vec![false; rules.len()];
    for location in order {
        let (Some(&slide), Some(found)) = (on_slide.get(location), matched.get(location)) else {
            continue;
        };
        let last = slides.slides[slide].last_step();
        for &r in found {
            let steps = StepSet::of_selector(&rules[r].steps);
            if !warned[r] && steps.lowest() > last {
                warned[r] = true;
                diag::report(
                    db,
                    Diagnostic::warning(
                        rules[r].rule.selector_span,
                        eco_format!(
                            "this rule styles step {} of a slide that has {last} step{}, so it \
                             has no effect there",
                            steps.lowest(),
                            if last == 1 { "" } else { "s" }
                        ),
                    )
                    .with_hint("`:step` rules cannot add steps; a control such as `#pause` or `#uncover` does"),
                );
            }
        }
    }

    // Each step that a rule styles is the document styled with the rules
    // of that step, each slide's on its own elements, so that what the
    // rules change reaches all they hold through the cascade, relative
    // values included; it is compared with the style stage's tree.
    let Some(base) = crate::style::shown_styles(db, build) else {
        return out;
    };
    let mut before = StylesAt::default();
    before.collect(&base.root, "");
    let highest = slides.slides.iter().map(|s| s.steps).max().unwrap_or(1);
    let mut restyler = Restyler::new(db, styled);
    let mut layouts: Vec<Vec<LayoutKey>> = vec![Vec::new(); slides.slides.len()];
    for step in 1..=highest {
        let decls = decls(slides, &found, |slide| {
            (slide.steps >= step).then_some(step.min(slide.last_step()))
        });
        // The slides of which it is a moment, with what their dynamic
        // elements' states then give (SPEC §10.5).
        let moments = moments_at(db, build, slides, step);
        let restyled_root = if decls.is_empty() && moments.is_empty() {
            None
        } else {
            // The slides the step's rules reach, with what holds them.
            let mut targets = HashSet::new();
            for location in decls.keys() {
                if let Some(&s) = on_slide.get(location) {
                    targets.insert(slides.slides[s].start);
                    // Where it is written, which is not in what holds the
                    // slide when it is collected (§6.2).
                    targets.insert(*location);
                }
            }
            targets.extend(moments.iter().map(|(start, _)| *start));
            let mut affected = HashSet::new();
            holding(&base.root, &targets, &mut Vec::new(), &mut affected);
            // The static states' rules hold over every step's (SPEC §10.5),
            // and those of a slide's moment in their place.
            let mut decls = decls;
            let held = |at: &Location| {
                let slide = &slides.slides[*on_slide.get(at)?];
                let found = moments.iter().find(|(start, _)| *start == slide.start);
                found.map(|(_, held)| *held)
            };
            let fixed = crate::style::static_state::static_decls(db, build)
                .into_iter()
                .flatten()
                .filter(|(at, _)| held(at).is_none());
            // Of each moment's, those on its own slide: it has the elements
            // of the others as they start.
            let now = moments.iter().flat_map(|(start, held)| {
                held.iter().filter(move |(at, _)| {
                    on_slide
                        .get(*at)
                        .is_some_and(|&s| slides.slides[s].start == *start)
                })
            });
            for (at, fixed) in fixed.chain(now) {
                decls.entry(*at).or_default().extend(fixed.iter().cloned());
            }
            crate::style::styled_with_steps(db, build, decls, &base.root, affected)
        };
        let mut after = StylesAt::default();
        if let Some(root) = &restyled_root {
            after.collect(root, "");
        }
        for (s, slide) in slides.slides.iter().enumerate() {
            if slide.steps < step {
                continue;
            }
            let (mut restyled, mut parts) = (EcoVec::new(), EcoVec::new());
            let mut shape = Vec::new();
            if !after.elements.is_empty() {
                let mut walk = Diff {
                    props: &styled.properties,
                    before: &before,
                    after: &after,
                    restyler: &mut restyler,
                    restyled: &mut restyled,
                    parts: &mut parts,
                    shape: &mut shape,
                    seen: HashSet::new(),
                    seen_parts: HashSet::new(),
                };
                for &(unit, _) in &units[s] {
                    walk.visit(unit, "");
                }
            }
            // In document order, as the controls are.
            let absent = slide.state(step).absent;
            let key = (absent, shape);
            let layout = match layouts[s].iter().position(|k| *k == key) {
                Some(i) => i,
                None => {
                    layouts[s].push(key);
                    layouts[s].len() - 1
                }
            };
            out.slides.make_mut()[s].steps.make_mut()[step as usize - 1] = StepStyle {
                restyled,
                parts,
                layout: u32::try_from(layout).unwrap_or(u32::MAX),
            };
        }
    }
    restyler.finish();
    out
}

/// The slides of which a step is a moment ([`Slide::moments`]), by their
/// elements, with the declarations of their dynamic elements' states then.
#[allow(clippy::type_complexity)]
fn moments_at<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
    slides: &Slides,
    step: u32,
) -> Vec<(
    Location,
    &'db HashMap<Location, EcoVec<crate::style::StepDecl>>,
)> {
    if build.played(db).is_none() {
        return Vec::new();
    }
    let moments = crate::runtime::moments(db, build);
    slides
        .slides
        .iter()
        .filter(|slide| slide.steps >= step)
        .filter_map(|slide| {
            let n = step.checked_sub(slide.last_step() + 1)?;
            Some((slide.start, moments.decls(slide.start, n as usize)?))
        })
        .collect()
}

/// The `:step` rules of a build and what they match ([`matched`]).
struct Matched<'a> {
    rules: Vec<&'a StepRule>,
    /// Which rules match which elements.
    matched: HashMap<Location, Vec<usize>>,
    /// The elements matched, in document order.
    order: Vec<Location>,
    /// The `#slide` element of each slide, with its parent's style.
    units: Vec<Vec<(&'a StyledNode, &'a ComputedStyle)>>,
    /// The slide of every node a slide holds.
    on_slide: HashMap<Location, usize>,
}

/// Matches the `:step` rules of a build against `root`, the tree the
/// cascade matches, and finds the slides of `styled`.
fn matched<'a>(
    db: &'a dyn Db,
    build: Build<'a>,
    styled: &'a Styled,
    slides: &Slides,
    root: &Element,
) -> Matched<'a> {
    let cascade = crate::style::cascade(db, build);
    let rules: Vec<&StepRule> = cascade
        .step_rules
        .iter()
        .chain(styled.step_rules.iter())
        .collect();
    // Which rules match which elements, and the elements in document order.
    let mut matched: HashMap<Location, Vec<usize>> = HashMap::new();
    let mut order: Vec<Location> = Vec::new();
    if !rules.is_empty() {
        let mut needs = Needs::default();
        for rule in &rules {
            needs.add(&rule.rule.selector);
        }
        // The places of grids' cells, as the cascade places them, where a
        // rule tests one (`:nth-col(n)`).
        let cells: HashMap<Location, CellPlace> = if needs.any_cell() {
            crate::style::cell_places(db, build)
                .iter()
                .copied()
                .collect()
        } else {
            HashMap::new()
        };
        let siblings = [Child::Element(root)];
        let mut cx = MatchCx {
            rules: &rules,
            needs: &needs,
            cells: &cells,
            chain: Vec::new(),
            out: &mut matched,
            order: &mut order,
        };
        match_rules(&siblings, 0, &mut cx);
    }

    // The `#slide` element of each slide, with its parent's style, and the
    // slide of every node it holds.
    let mut units: Vec<Vec<(&StyledNode, &ComputedStyle)>> = vec![Vec::new(); slides.slides.len()];
    let mut on_slide: HashMap<Location, usize> = HashMap::new();
    let unit_of: HashMap<Location, usize> = slides
        .slides
        .iter()
        .enumerate()
        .map(|(i, slide)| (slide.start, i))
        .collect();
    collect_units(
        &styled.root,
        &styled.root.style,
        &unit_of,
        &mut units,
        &mut on_slide,
    );
    Matched {
        rules,
        matched,
        order,
        units,
        on_slide,
    }
}

/// The declarations of the step `at` gives for each slide, none where it
/// gives none: those of the `:step` rules on its elements, by priority, over
/// the look an `#alert`'s emphasis leaves it in.
fn decls(
    slides: &Slides,
    found: &Matched<'_>,
    at: impl Fn(&Slide) -> Option<u32>,
) -> HashMap<Location, EcoVec<crate::style::StepDecl>> {
    let mut decls: HashMap<Location, EcoVec<crate::style::StepDecl>> = HashMap::new();
    // An `#alert` on its steps shows the state its emphasis leaves it in
    // (SPEC §10.2, §10.4), below the `:step` rules.
    for slide in &slides.slides {
        let Some(step) = at(slide) else {
            continue;
        };
        for control in &slide.controls {
            if control.kind == ControlKind::Alert
                && control.steps.contains(step)
                && let Some(effect) = &control.effects.emphasis
            {
                let emphasis = emphasis_decls(effect, control.span);
                if !emphasis.is_empty() {
                    decls
                        .entry(control.location)
                        .or_default()
                        .extend(emphasis.into_iter().map(|d| (None, d)));
                }
            }
        }
    }
    for location in &found.order {
        let (Some(&s), Some(rules)) = (found.on_slide.get(location), found.matched.get(location))
        else {
            continue;
        };
        let Some(step) = at(&slides.slides[s]) else {
            continue;
        };
        let mut active: Vec<&StepRule> = rules
            .iter()
            .map(|&r| found.rules[r])
            .filter(|rule| StepSet::of_selector(&rule.steps).contains(step))
            .collect();
        if active.is_empty() {
            continue;
        }
        active.sort_by_key(|rule| rule.rule.priority);
        decls
            .entry(*location)
            .or_default()
            .extend(active.iter().flat_map(|rule| {
                let order = rule.rule.priority.order;
                rule.rule
                    .declarations
                    .iter()
                    .map(move |d| (Some(order), d.clone()))
            }));
    }
    decls
}

/// The declarations of a step ([`decls`]) of a build styled as [`style`]
/// takes it, a slide with fewer steps at its last.
pub(crate) fn decls_at(
    db: &dyn Db,
    build: Build<'_>,
    styled: &Styled,
    slides: &Slides,
    root: &Element,
    step: u32,
) -> HashMap<Location, EcoVec<crate::style::StepDecl>> {
    let found = matched(db, build, styled, slides, root);
    decls(slides, &found, |slide| Some(step.min(slide.last_step())))
}

/// Styles by the element whose they are, and those of the parts of
/// elements by the element and their place below it ([`part_path`]).
#[derive(Default)]
struct StylesAt<'a> {
    elements: HashMap<Location, &'a ComputedStyle>,
    parts: HashMap<(Location, EcoString), &'a ComputedStyle>,
}

impl<'a> StylesAt<'a> {
    /// Adds the styles of `node` and what it holds, below the part `above`.
    fn collect(&mut self, node: &'a StyledNode, above: &str) {
        let path = part_path(node, above);
        if let Some(path) = &path {
            let key = (node.location, path.clone());
            self.parts.entry(key).or_insert(&node.style);
        } else if matches!(node.name, NodeName::Element(_)) {
            self.elements.entry(node.location).or_insert(&node.style);
        }
        for child in &node.children {
            self.collect(child, path.as_deref().unwrap_or_default());
        }
    }
}

/// The place of a part below its element: its name after those of the parts
/// it is in, `above`, as in `caption/marker`. `None` for an element.
pub fn part_path(node: &StyledNode, above: &str) -> Option<EcoString> {
    match &node.name {
        NodeName::Part(name) if above.is_empty() => Some(name.as_str().into()),
        NodeName::Part(name) => Some(eco_format!("{above}/{name}")),
        _ => None,
    }
}

/// Finds the elements of a styled tree that `targets` holds, and those
/// that hold them: what a step styles again.
fn holding(
    node: &StyledNode,
    targets: &HashSet<Location>,
    path: &mut Vec<Location>,
    out: &mut HashSet<Location>,
) {
    let element = matches!(node.name, NodeName::Element(_));
    if element && targets.contains(&node.location) {
        out.extend(path.iter().copied());
        mark_all(node, out);
        return;
    }
    if element {
        path.push(node.location);
    }
    for child in &node.children {
        holding(child, targets, path, out);
    }
    if element {
        path.pop();
    }
}

/// Records every element `node` holds, and itself.
fn mark_all(node: &StyledNode, out: &mut HashSet<Location>) {
    if matches!(node.name, NodeName::Element(_)) {
        out.insert(node.location);
    }
    for child in &node.children {
        mark_all(child, out);
    }
}

/// Records the elements of a slide, nodes of the sequenced tree, whose
/// style on a step (`after`) differs from the style stage's (`before`):
/// with their style on the step, keeping their slide's page master and
/// their float's place, and, where their layout-affecting values differ,
/// a hash of them. Each element is recorded once.
struct Diff<'a, 'r> {
    props: &'a crate::style::Properties,
    before: &'a StylesAt<'a>,
    after: &'a StylesAt<'a>,
    restyler: &'a mut Restyler<'r>,
    restyled: &'a mut EcoVec<(Location, ComputedStyle)>,
    parts: &'a mut EcoVec<(Location, EcoString, ComputedStyle)>,
    shape: &'a mut Vec<(Location, u64)>,
    seen: HashSet<Location>,
    seen_parts: HashSet<(Location, EcoString)>,
}

impl Diff<'_, '_> {
    /// `above` is the place of the part that holds `node`, below its
    /// element.
    fn visit(&mut self, node: &StyledNode, above: &str) {
        let path = part_path(node, above);
        if let Some(path) = &path {
            let key = (node.location, path.clone());
            if let (Some(&was), Some(&is)) =
                (self.before.parts.get(&key), self.after.parts.get(&key))
                && was != is
                && self.seen_parts.insert(key)
            {
                let style = self.restyler.sequenced(self.props, is, &node.style, was);
                self.parts.push((node.location, path.clone(), style));
                if is.layout_hash() != was.layout_hash() {
                    self.shape.push((node.location, is.layout_hash()));
                }
            }
        }
        if matches!(node.name, NodeName::Element(_))
            && let (Some(&was), Some(&is)) = (
                self.before.elements.get(&node.location),
                self.after.elements.get(&node.location),
            )
            && was != is
            && self.seen.insert(node.location)
        {
            let style = self.restyler.sequenced(self.props, is, &node.style, was);
            self.restyled.push((node.location, style));
            if is.layout_hash() != was.layout_hash() {
                self.shape.push((node.location, is.layout_hash()));
            }
        }
        for child in &node.children {
            self.visit(child, path.as_deref().unwrap_or_default());
        }
    }
}

/// The declarations of the state an emphasis effect leaves its element in
/// (SPEC §10.2): `color(c)` its colour, `bold` its weight. The others,
/// growing and pulsing, are motion that a still page does not show.
fn emphasis_decls(effect: &Effect, span: Span) -> EcoVec<Decl> {
    use crate::style::{DeclValue, Declared};
    let value = match (effect.name.as_str(), effect.args.as_slice()) {
        ("color", [Value::Color(color)]) => Some(("color", crate::eval::Value::Color(*color))),
        ("bold", _) => Some(("font-weight", crate::eval::Value::Int(700))),
        _ => None,
    };
    value
        .into_iter()
        .map(|(name, value)| Decl {
            prop: crate::style::builtin_id_of(name),
            value: DeclValue::Value(Declared::Value(value)),
            span,
        })
        .collect()
}

/// What decides a step's layout: the elements it leaves out, and those whose
/// layout-affecting properties its rules change, with a hash of them.
type LayoutKey = (Vec<Location>, Vec<(Location, u64)>);

/// The styled tree of a deck at step `step` (SPEC §10.4), or, for
/// [`HANDOUT`], at the last step of every slide as a handout shows it:
/// each slide at that step, or at its last where it has fewer, with what
/// `#only` leaves out of that step removed and the styles its `:step` rules
/// and alerts give. What the step hides keeps its space: the page builder
/// lays it out, and the deck's pages leave it out ([`hidden`]). A handout
/// keeps what `handout: keep` marks, and warns of what it leaves out.
///
/// [`HANDOUT`]: crate::db::HANDOUT
pub(crate) fn at_step(
    db: &dyn Db,
    styled: &Styled,
    slides: &Slides,
    styles: &StepStyles,
    root: &Element,
    step: u32,
) -> Styled {
    let handout = step == crate::db::HANDOUT;
    let mut kept = HashSet::new();
    if handout {
        let mut keep = HashSet::new();
        handout_keep(root, &mut HashSet::new(), &mut keep);
        let flat = slides.flattened(styled);
        for (slide, _) in slides.slides.iter().zip(&flat).filter(|(_, flat)| **flat) {
            for control in &slide.controls {
                if control.kind != ControlKind::Only || control.steps.contains(slide.steps) {
                    continue;
                }
                if keep.contains(&control.location) {
                    kept.insert(control.location);
                } else {
                    diag::report(
                        db,
                        Diagnostic::warning(
                            control.span,
                            eco_format!(
                                "this content shows on step {} of its slide only, and \
                                 the slide is flattened to its last step, which leaves it out",
                                control.steps
                            ),
                        )
                        .with_hint("write `handout: \"keep\"` on it to keep it on the handout"),
                    );
                }
            }
        }
    }
    let mut absent = HashSet::new();
    let mut restyled = StylesAt::default();
    for (s, slide) in slides.slides.iter().enumerate() {
        let at = if handout {
            slide.steps
        } else {
            step.min(slide.steps)
        };
        absent.extend(
            slide
                .state(at)
                .absent
                .into_iter()
                .filter(|location| !kept.contains(location)),
        );
        if let Some(on) = styles
            .slides
            .get(s)
            .and_then(|steps| steps.steps.get((at as usize).checked_sub(1)?))
        {
            let elements = on.restyled.iter().map(|(l, style)| (*l, style));
            restyled.elements.extend(elements);
            let parts = on.parts.iter();
            restyled
                .parts
                .extend(parts.map(|(l, path, style)| ((*l, path.clone()), style)));
        }
    }
    Styled {
        root: restyle(&styled.root, "", &absent, &restyled),
        ..styled.clone()
    }
}

/// The elements of a document tree whose `handout` field is `keep`.
fn handout_keep(
    element: &Element,
    seen: &mut HashSet<(usize, usize)>,
    out: &mut HashSet<Location>,
) {
    if matches!(element.field("handout"), Some(crate::eval::Value::Str(word)) if word == "keep") {
        out.insert(element.location);
    }
    for (_, value) in element.fields.iter() {
        keep_in(value, seen, out);
    }
}

/// [`handout_keep`] for the elements a field's value holds, in content,
/// arrays and dictionaries, as the slides walk them: each shared list and
/// dictionary once, by its storage (#491, #928).
fn keep_in(
    value: &crate::eval::Value,
    seen: &mut HashSet<(usize, usize)>,
    out: &mut HashSet<Location>,
) {
    match value {
        crate::eval::Value::Content(content) => {
            for child in crate::style::content_elements(content) {
                handout_keep(child, seen, out);
            }
        }
        crate::eval::Value::Array(items) | crate::eval::Value::Call(_, items)
            if seen.insert((items.storage(), items.len())) =>
        {
            for item in items.iter() {
                keep_in(item, seen, out);
            }
        }
        crate::eval::Value::Dict(dict) if seen.insert((dict.storage(), dict.len())) => {
            for (_, item) in dict.iter() {
                keep_in(item, seen, out);
            }
        }
        _ => {}
    }
}

/// `node` without the elements of `absent` and with the styles of
/// `restyled`.
fn restyle(
    node: &StyledNode,
    above: &str,
    absent: &HashSet<Location>,
    restyled: &StylesAt<'_>,
) -> StyledNode {
    let path = part_path(node, above);
    let style = match &path {
        None if matches!(node.name, NodeName::Element(_)) => restyled.elements.get(&node.location),
        Some(path) if !restyled.parts.is_empty() => {
            restyled.parts.get(&(node.location, path.clone()))
        }
        _ => None,
    };
    let style = style.map_or_else(|| node.style.clone(), |style| (*style).clone());
    StyledNode {
        style,
        children: node
            .children
            .iter()
            .filter(|child| {
                !(matches!(child.name, NodeName::Element(_)) && absent.contains(&child.location))
            })
            .map(|child| restyle(child, path.as_deref().unwrap_or_default(), absent, restyled))
            .collect(),
        ..node.clone()
    }
}

/// What step `step` of a slide hides with its space kept (SPEC §10.1):
/// every element of the slide's hidden elements, with all they hold, by
/// location. `tree` is the styled tree of the step.
pub fn hidden(slide: &Slide, step: u32, tree: &StyledNode) -> HashSet<Location> {
    let roots: HashSet<Location> = slide.state(step).hidden.into_iter().collect();
    let mut out = HashSet::new();
    if roots.is_empty() {
        return out;
    }
    fn walk(
        node: &StyledNode,
        roots: &HashSet<Location>,
        inside: bool,
        out: &mut HashSet<Location>,
    ) {
        let element = matches!(node.name, NodeName::Element(_));
        let inside = inside || (element && roots.contains(&node.location));
        if inside && element {
            out.insert(node.location);
        }
        for child in &node.children {
            walk(child, roots, inside, out);
        }
    }
    walk(tree, &roots, false, &mut out);
    out
}

/// Matches the `:step` rules against child `i` of `siblings` and what it
/// holds, below the context views `chain` of its ancestors, outermost
/// first.
/// What [`match_rules`] reads and writes as it walks the tree.
struct MatchCx<'a, 'r> {
    rules: &'a [&'r StepRule],
    needs: &'a Needs,
    /// The place of each grid cell, by location (`:nth-col(n)`).
    cells: &'a HashMap<Location, CellPlace>,
    chain: Vec<NodeView>,
    out: &'a mut HashMap<Location, Vec<usize>>,
    order: &'a mut Vec<Location>,
}

fn match_rules(siblings: &[Child<'_>], i: usize, cx: &mut MatchCx<'_, '_>) {
    let child = siblings[i];
    let view = |role| plain_view(siblings, i, role, cx.needs, cx.cells);
    if let Child::Element(element) = child {
        let subject = view(Role::Subject);
        let views: Vec<&NodeView> = std::iter::once(&subject)
            .chain(cx.chain.iter().rev())
            .collect();
        for (r, rule) in cx.rules.iter().enumerate() {
            if rule.rule.selector.matches(&views) {
                let found = cx.out.entry(element.location).or_default();
                if found.is_empty() {
                    cx.order.push(element.location);
                }
                found.push(r);
            }
        }
    }
    let children = child.nodes();
    if children.is_empty() {
        return;
    }
    let context = view(Role::Context);
    cx.chain.push(context);
    for j in 0..children.len() {
        match_rules(&children, j, cx);
    }
    cx.chain.pop();
}

/// Finds the blocks of each slide in a styled tree, with their parents'
/// styles, and the slide of every element they hold.
fn collect_units<'a>(
    node: &'a StyledNode,
    parent: &'a ComputedStyle,
    unit_of: &HashMap<Location, usize>,
    units: &mut Vec<Vec<(&'a StyledNode, &'a ComputedStyle)>>,
    on_slide: &mut HashMap<Location, usize>,
) {
    if matches!(node.name, NodeName::Element(_))
        && let Some(&slide) = unit_of.get(&node.location)
    {
        units[slide].push((node, parent));
        mark(node, slide, on_slide);
        return;
    }
    for child in &node.children {
        collect_units(child, &node.style, unit_of, units, on_slide);
    }
}

/// Records every element `node` holds as on slide `slide`.
fn mark(node: &StyledNode, slide: usize, on_slide: &mut HashMap<Location, usize>) {
    on_slide.insert(node.location, slide);
    for child in &node.children {
        mark(child, slide, on_slide);
    }
}
