//! The dynamic elements of a deck that PowerPoint plays, by time or by
//! clicks on them, and what their states restyle outside them (SPEC §10.5, §11.3, D-1712-2).
//!
//! A dynamic element whose clock brings it from its start to an end enters
//! its states at times known when the deck is written
//! ([`super::schedule`]). Where rules on those states restyle other
//! elements of its slide, each such time is a moment of the slide: a step
//! after its last ([`crate::pipeline::slides::Slide::moments`]), styled by
//! the rules of the states its elements are then in, so that the writer sees
//! what a moment changes as it sees what a step changes. A dynamic element
//! that clicks on it bring to a last state ([`super::clicks`]) has a moment
//! for each click. Clicks on two elements may come in any order, so nothing
//! that clicks change is changed by anything else, and the moments of the
//! one can follow the last of the other. The writer tries
//! what a deck may play ([`playable`]) and asks again without what it could
//! not write as an effect, which is then in its elements' static states
//! ([`Played`]).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use ecow::EcoVec;
use folio_component::{ElementKind, Location, Name, Target, View};

use super::sites::{Site, StartSite, collect, sites, slide_of};
use crate::db::{Build, Db, Played};
use crate::pipeline::slides::{Cause, Moment, Slides};
use crate::style::static_state::{decls_where, holds_dynamic, is_in, named, read_states};
use crate::style::{Condition, StateStyles, StepDecl, StyledNode, state_styles, styles};

/// The declarations that states give elements.
type Decls = HashMap<Location, EcoVec<StepDecl>>;

/// The moments of a deck's slides, with what holds at each.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Moments {
    /// The declarations that hold before the first moment of each slide:
    /// those of the states the elements that play start in, and of the
    /// others' static states.
    pub start: Decls,
    /// The elements that `visibility: hidden` hides at some moments and not
    /// at others, or at the start.
    pub kept: HashSet<Location>,
    /// The moments of each slide that has some, by its element.
    slides: HashMap<Location, SlideMoments>,
}

/// A dynamic element with the views its clock brings it to.
type Clocked<'a> = (&'a Site, Vec<(Duration, View)>);

/// The dynamic elements of a slide that play.
#[derive(Default)]
struct Playing<'a> {
    clocked: Vec<Clocked<'a>>,
    /// Those that clicks change, with their views from the start on.
    clicked: Vec<(&'a Site, Vec<View>)>,
}

impl Playing<'_> {
    /// Its moments ([`crate::pipeline::slides::Slide::moments`]), with the
    /// states of its elements at each.
    fn moments(&self) -> Vec<(Cause, HashMap<Location, EcoVec<Name>>)> {
        let times: BTreeSet<Duration> = self
            .clocked
            .iter()
            .flat_map(|(_, moments)| moments.iter().map(|(at, _)| *at))
            .collect();
        let mut out = Vec::new();
        for time in times {
            let now = self.clocked.iter().filter_map(|(site, moments)| {
                let (_, view) = moments.iter().rfind(|(at, _)| *at <= time)?;
                Some((site.element.location, view.states.clone()))
            });
            out.push((Cause::Time(time), now.collect()));
        }
        // Each after the last of those before it: nothing that clicks on
        // one change is another's too.
        for (site, views) in &self.clicked {
            let mut now: HashMap<_, _> =
                out.last().map(|(_, now)| now).cloned().unwrap_or_default();
            for (n, view) in views.iter().enumerate().skip(1) {
                now.insert(site.element.location, view.states.clone());
                let click = u32::try_from(n).unwrap_or(u32::MAX);
                out.push((Cause::Click(site.element.location, click), now.clone()));
            }
        }
        out
    }

    fn locations(&self) -> impl Iterator<Item = Location> {
        let clocked = self.clocked.iter().map(|(site, _)| site.element.location);
        clocked.chain(self.clicked.iter().map(|(site, _)| site.element.location))
    }
}

/// The moments of a slide.
#[derive(Debug, Clone, Default, PartialEq)]
struct SlideMoments {
    start_hidden: EcoVec<Location>,
    moments: Vec<(Moment, Decls)>,
}

impl Moments {
    /// Gives each slide its moments.
    pub(crate) fn add_to(&self, slides: &mut Slides) {
        for slide in slides.slides.make_mut() {
            let Some(found) = self.slides.get(&slide.start) else {
                continue;
            };
            slide.start_hidden = found.start_hidden.clone();
            slide.moments = found.moments.iter().map(|(m, _)| m.clone()).collect();
            slide.steps += u32::try_from(found.moments.len()).unwrap_or(0);
        }
    }

    /// The declarations of the states at the `n`th moment, from 0, of the
    /// slide of an element.
    pub(crate) fn decls(&self, slide: Location, n: usize) -> Option<&Decls> {
        let (_, decls) = self.slides.get(&slide)?.moments.get(n)?;
        Some(decls)
    }
}

/// A build with every dynamic element in its static state, whose slides are
/// those of the deck that plays some.
fn unplayed<'db>(db: &'db dyn Db, build: Build<'db>) -> Build<'db> {
    build.base(db).with_played(db, None)
}

/// The elements that each of the elements `of` holds, itself included, by
/// location, with the one that holds them.
fn held_by(db: &dyn Db, build: Build<'_>, of: &[Location]) -> HashMap<Location, Location> {
    let mut out: HashMap<Location, Location> = HashMap::new();
    if let Some(root) = crate::pipeline::matched_root(db, build) {
        super::walk(root, &mut |element, parent| {
            let at = element.location;
            let own = of.contains(&at).then_some(at);
            if let Some(holder) = own.or_else(|| out.get(&parent?.location).copied()) {
                out.entry(at).or_insert(holder);
            }
        });
    }
    out
}

/// The elements outside each of `plays` that the rules on its states
/// restyle, in document order. `own` is what each holds ([`held_by`]).
fn foreign(
    matched: &StateStyles,
    plays: &[Location],
    own: &HashMap<Location, Location>,
) -> Vec<(Location, Location)> {
    let mut out: Vec<(Location, Location)> = Vec::new();
    for element in matched.groups.iter().flat_map(|group| &group.elements) {
        let reads = element.rules.iter().flat_map(|rule| &rule.when).flatten();
        for (read, _) in reads {
            if plays.contains(read)
                && own.get(&element.location) != Some(read)
                && !out.contains(&(*read, element.location))
            {
                out.push((*read, element.location));
            }
        }
    }
    out
}

/// The elements that a package draws and that are in the state of their own
/// that the deck chose, first or static: a rule reads their states, or they
/// name a static state. One of them that a deck does not play
/// ([`Build::played`]) stands still.
pub fn follows(db: &dyn Db, build: Build<'_>) -> HashSet<Location> {
    let build = unplayed(db, build);
    let project = build.project(db);
    if !crate::eval::dynamic::any_drawn(db, project) {
        return HashSet::new();
    }
    let (Some(matched), Some(styled)) =
        (state_styles(db, build).as_ref(), styles(db, build).as_ref())
    else {
        return HashSet::new();
    };
    let sites = sites(db, build);
    let wanted: HashSet<Location> = sites.iter().map(|s| s.element.location).collect();
    let mut nodes = HashMap::new();
    crate::style::find_nodes(&styled.root, &wanted, &mut nodes);
    let names = |at: &Location| {
        let node = nodes.get(at);
        node.is_some_and(|n| named(&styled.properties, &n.style).is_some())
    };
    sites
        .iter()
        .filter(|site| {
            site.element.kind == ElementKind::Block
                && crate::eval::dynamic::is_drawn(db, project, &site.element)
        })
        .map(|site| site.element.location)
        .filter(|at| matched.groups.iter().any(|group| group.reads(*at)) || names(at))
        .collect()
}

/// What PowerPoint may play of a deck's dynamic elements, for a deck to
/// try: each that its package draws and whose clock, or clicks on it, bring
/// it to an end, where a rule reads its states or it has a static state of its own.
/// `None` where there is none, whose deck is the build's own. `barred` are
/// those a deck was tried with and could not play.
pub fn playable(db: &dyn Db, build: Build<'_>, barred: &[Location]) -> Option<Played> {
    let build = unplayed(db, build);
    if build.target(db) != Target::Pptx || !holds_dynamic(db, build) {
        return None;
    }
    let project = build.project(db);
    if !crate::eval::dynamic::any_drawn(db, project) {
        return None;
    }
    let matched = state_styles(db, build).as_ref()?;
    let sites = sites(db, build);
    let follows = follows(db, build);
    let mut slides: HashMap<Location, usize> = HashMap::new();
    let mut clicked: HashSet<Location> = HashSet::new();
    let mut plays: EcoVec<Location> = sites
        .iter()
        .filter(|site| {
            // PowerPoint has no start for one that a label or the presenter
            // starts.
            follows.contains(&site.element.location)
                && !barred.contains(&site.element.location)
                && !matches!(site.start, Some(StartSite::On(_) | StartSite::Manual))
                && (super::schedule(db, build, site).is_some()
                    || super::clicks(db, build, site).is_some()
                        && clicked.insert(site.element.location))
        })
        .map(|site| {
            slides.insert(site.element.location, site.slide);
            site.element.location
        })
        .collect();
    if plays.is_empty() {
        return None;
    }
    let mut parents: HashMap<Location, Location> = HashMap::new();
    if let Some(root) = crate::pipeline::matched_root(db, build) {
        super::walk(root, &mut |element, parent| {
            if let Some(parent) = parent {
                parents.entry(element.location).or_insert(parent.location);
            }
        });
    }
    let above = |at: Location| {
        std::iter::successors(Some(at), |at| parents.get(at).copied()).take(parents.len() + 1)
    };
    // One that clicks change and that another's states change too, itself,
    // what holds it or what it holds, does not play: they may come in any
    // order.
    if !clicked.is_empty() {
        let within = |at: Location, holder: Location| above(at).any(|at| at == holder);
        let restyled = foreign(matched, &plays, &held_by(db, build, &plays));
        plays.retain(|play| {
            let changes = |(by, target): &(Location, Location)| {
                by != play && (within(*play, *target) || within(*target, *play))
            };
            !clicked.contains(play) || !restyled.iter().any(changes)
        });
        if plays.is_empty() {
            return None;
        }
    }
    // What they restyle on other slides, which PowerPoint cannot change.
    let own = held_by(db, build, &plays);
    // The elements that a clock changes, each with what it holds: their
    // drawings follow their own states alone.
    let clocked: Vec<Location> = sites
        .iter()
        .filter(|site| {
            crate::eval::dynamic::is_drawn(db, project, &site.element)
                && super::schedule(db, build, site).is_some()
        })
        .map(|site| site.element.location)
        .collect();
    let clocked = held_by(db, build, &clocked);
    let mut on: HashMap<Location, usize> = HashMap::new();
    if let Some(root) = crate::pipeline::matched_root(db, build)
        && let Some(all) = crate::pipeline::sequence(db, build)
            .as_ref()
            .and_then(|s| s.slides.as_ref())
    {
        collect(root, None, &slide_of(all), &mut |element, slide| {
            if let Some(slide) = slide {
                on.insert(element.location, slide);
            }
        });
    }
    let restyled = foreign(matched, &plays, &own);
    let unwritten = unwritten(db, build, matched, &restyled);
    // What clicks on one element change and another's states change too, or
    // something that holds it or that it holds.
    let mut shared: HashSet<Location> = HashSet::new();
    for (play, target) in &restyled {
        for (other, outer) in &restyled {
            if play != other
                && (clicked.contains(play) || clicked.contains(other))
                && above(*target).any(|at| at == *outer)
            {
                shared.extend([*target, *outer]);
            }
        }
    }
    // Another slide's, another's that a clock changes, or one that effects
    // cannot change.
    let stays = |play: &Location, target: &Location| {
        on.get(target) != slides.get(play)
            || clocked.contains_key(target)
            || unwritten.contains(target)
            || shared.contains(target)
    };
    // A slide's moments count from one start, that of the last to start of
    // those whose states restyle something, as a later click ends what
    // plays: another that starts apart from it does not play.
    let start = |at: &Location| {
        let site = sites.iter().find(|s| s.element.location == *at);
        match site.and_then(|s| s.start.clone()) {
            None => StartSite::Step(1),
            Some(start) => start,
        }
    };
    // A click on an element is after every step's but one that starts with
    // the last, which that click would end.
    let last = |slide: usize| {
        let all = crate::pipeline::sequence(db, build).as_ref();
        let slides = all.and_then(|s| s.slides.as_ref());
        slides
            .and_then(|s| s.slides.get(slide))
            .map_or(1, |s| s.last_step())
    };
    let rank = |slide: usize, start: &StartSite| match start {
        StartSite::Step(n) if *n == last(slide) => u32::MAX,
        StartSite::Step(n) => n.saturating_sub(1),
        _ => u32::MAX - 1,
    };
    let mut starts: HashMap<usize, StartSite> = HashMap::new();
    let restylers = || {
        let restyles = |play: &&Location| {
            let mut all = restyled.iter();
            all.any(|(at, target)| at == *play && !stays(at, target))
        };
        // A click on one needs no start in common.
        plays
            .iter()
            .filter(|play| !clicked.contains(play))
            .filter(restyles)
    };
    for play in restylers() {
        if let Some(&slide) = slides.get(play) {
            let start = start(play);
            let best = starts.entry(slide).or_insert_with(|| start.clone());
            if rank(slide, &start) > rank(slide, best) {
                *best = start;
            }
        }
    }
    let apart: HashSet<Location> = restylers()
        .filter(|play| slides.get(play).and_then(|s| starts.get(s)) != Some(&start(play)))
        .copied()
        .collect();
    let plays: EcoVec<Location> = plays.into_iter().filter(|p| !apart.contains(p)).collect();
    let mut still = EcoVec::new();
    for (play, target) in restyled.into_iter().filter(|(p, _)| !apart.contains(p)) {
        if stays(&play, &target) && !still.contains(&target) {
            still.push(target);
        }
    }
    let mut played = Played { plays, still };
    // What a state brings into view is counted in no other format, so where
    // it would give something else another number it stays out (SPEC §6.1).
    loop {
        let trial = build.with_played(db, Some(played.clone()));
        let before = played.still.len();
        for at in renumbering(db, build, trial) {
            if !played.still.contains(&at) {
                played.still.push(at);
            }
        }
        if played.still.len() == before {
            return Some(played);
        }
    }
}

/// The targets of `restyled` that PowerPoint's effects cannot show changed: a
/// slide whose background a state sets, as each slide has one; what holds a
/// continuous animation or is in one, whose pictures move by effects of
/// their own; and what is in an alert, whose emphasis is over it.
fn unwritten(
    db: &dyn Db,
    build: Build<'_>,
    matched: &StateStyles,
    restyled: &[(Location, Location)],
) -> HashSet<Location> {
    let targets: HashSet<Location> = restyled.iter().map(|(_, target)| *target).collect();
    let mut out = declaring(matched, crate::style::builtin_id!("slide-background"));
    out.retain(|at| targets.contains(at));
    let Some(root) = crate::pipeline::matched_root(db, build) else {
        return out;
    };
    let mut parents: HashMap<Location, Location> = HashMap::new();
    let mut animated: Vec<Location> = Vec::new();
    let mut found: HashSet<Location> = HashSet::new();
    super::walk(root, &mut |element, parent| {
        if let Some(parent) = parent {
            parents.entry(element.location).or_insert(parent.location);
        }
        if element.name.namespace.is_none() {
            match element.name.name.as_str() {
                "animate" => {
                    animated.push(element.location);
                    found.insert(element.location);
                }
                "alert" => {
                    found.insert(element.location);
                }
                _ => {}
            }
        }
    });
    let above = |at: Location| {
        std::iter::successors(Some(at), |at| parents.get(at).copied()).take(parents.len() + 1)
    };
    for at in animated {
        out.extend(above(at).filter(|at| targets.contains(at)));
    }
    let within = |target: &&Location| above(**target).any(|at| found.contains(&at));
    out.extend(targets.iter().filter(within).copied());
    out
}

/// The elements for which a state rule declares a property.
fn declaring(matched: &StateStyles, property: crate::style::PropId) -> HashSet<Location> {
    let elements = matched.groups.iter().flat_map(|group| &group.elements);
    elements
        .filter(|element| {
            let mut all = element.rules.iter().flat_map(|r| &r.rule.rule.declarations);
            all.any(|decl| decl.prop == property)
        })
        .map(|element| element.location)
        .collect()
}

/// The elements that the states of `trial`, a deck that plays some of its
/// elements, or the static states of `build` bring into view and that count:
/// where that gives an element
/// another number than `build` has, which plays none, or where the variants
/// of a numbering group share the counter.
fn renumbering(db: &dyn Db, build: Build<'_>, trial: Build<'_>) -> Vec<Location> {
    let numbers = |build| crate::pipeline::resolution(db, build).map(|r| &r.numbers);
    let (Some(plain), Some(played)) = (numbers(build), numbers(trial)) else {
        return Vec::new();
    };
    let Some(matched) = state_styles(db, build).as_ref() else {
        return Vec::new();
    };
    let shows = declaring(matched, crate::style::builtin_id!("visibility"));
    let hidden: Vec<Location> = restyled_by(db, trial)
        .into_iter()
        .map(|(_, target)| target)
        .filter(|target| shows.contains(target))
        .collect();
    if hidden.is_empty() {
        return Vec::new();
    }
    let mut moved: HashSet<String> = HashSet::new();
    if let Some(variant) = build.variant(db)
        && let Some(group) = build
            .project(db)
            .manifest(db)
            .numbering_group(variant.as_str())
    {
        moved.extend(group.shared_counters.iter().map(|c| c.v.to_string()));
    }
    let counted: HashMap<_, _> = plain
        .iter()
        .map(|n| ((n.target, &n.counter), &n.values))
        .collect();
    for number in played {
        let was = counted.get(&(number.target, &number.counter));
        if was.is_some_and(|values| **values != number.values) {
            moved.insert(number.counter.to_string());
        }
    }
    if moved.is_empty() {
        return Vec::new();
    }
    let holders = held_by(db, trial, &hidden);
    plain
        .iter()
        .chain(played)
        .filter(|n| {
            // A shared counter may be written without its namespace.
            let name = n.counter.rsplit('.').next().unwrap_or(&n.counter);
            moved.contains(n.counter.as_str()) || moved.contains(name)
        })
        .filter_map(|n| holders.get(&n.target.location).copied())
        .collect()
}

/// What the states of the elements a deck plays restyle outside them, each
/// element with that restyled, but for what is left in its static state.
pub fn restyled_by(db: &dyn Db, build: Build<'_>) -> Vec<(Location, Location)> {
    restyles(db, build, false)
}

/// What the states of the elements a deck plays restyle that is left in its
/// static state, each element with that ([`Played::still`]).
pub fn left_still(db: &dyn Db, build: Build<'_>) -> Vec<(Location, Location)> {
    restyles(db, build, true)
}

fn restyles(db: &dyn Db, build: Build<'_>, still: bool) -> Vec<(Location, Location)> {
    let build = build.base(db);
    let (Some(played), Some(matched)) = (build.played(db), state_styles(db, build).as_ref()) else {
        return Vec::new();
    };
    let own = held_by(db, build, &played.plays);
    let mut out = foreign(matched, &played.plays, &own);
    out.retain(|(_, target)| played.still.contains(target) == still);
    out
}

/// The moments of a deck that plays some of its dynamic elements
/// ([`Build::played`]).
#[salsa::tracked(returns(ref))]
pub(crate) fn moments(db: &dyn Db, build: Build<'_>) -> Moments {
    moments_of(db, build).unwrap_or_default()
}

fn moments_of(db: &dyn Db, build: Build<'_>) -> Option<Moments> {
    let build = build.base(db);
    let played = build.played(db).as_ref()?;
    let matched = state_styles(db, build).as_ref()?;
    let shown = read_states(db, build, matched, true)?;
    let first = read_states(db, build, matched, false)?;
    let own = held_by(db, build, &played.plays);
    // Whether a way to match an element holds, where the elements that play
    // are in the states `now` gives them, or as they start. `whole` counts
    // what they restyle of themselves, which their own drawing shows
    // ([`super::scene`]).
    let holds =
        |now: &HashMap<Location, EcoVec<Name>>, whole: bool, at: Location, when: &Condition| {
            let still = played.still.contains(&at);
            let plays = |read: &Location| played.plays.contains(read);
            if !whole
                && let Some(holder) = own.get(&at)
                && when.iter().all(|(read, _)| read == holder)
            {
                return false;
            }
            when.iter().all(|(read, names)| {
                let states = match plays(read) && !still {
                    true => now.get(read).or_else(|| first.get(read)),
                    false => shown.get(read),
                };
                is_in(states, names)
            })
        };
    let start = HashMap::new();
    let decls = |now: &HashMap<Location, EcoVec<Name>>, whole| {
        decls_where(matched, &|at, when| holds(now, whole, at, when))
    };
    let mut out = Moments {
        start: decls(&start, false),
        ..Moments::default()
    };
    // The moments of each slide, and the states of its elements at each.
    let plain = unplayed(db, build);
    let sites = sites(db, plain);
    let starts: Vec<Location> = crate::pipeline::sequence(db, plain)
        .as_ref()?
        .slides
        .as_ref()?
        .slides
        .iter()
        .map(|slide| slide.start)
        .collect();
    let restyles: HashSet<Location> = foreign(matched, &played.plays, &own)
        .into_iter()
        .filter(|(_, target)| !played.still.contains(target))
        .map(|(play, _)| play)
        .collect();
    let mut by_slide: HashMap<usize, Playing<'_>> = HashMap::new();
    for site in &sites {
        if !played.plays.contains(&site.element.location) {
            continue;
        }
        let on = by_slide.entry(site.slide).or_default();
        if let Some(schedule) = super::schedule(db, plain, site) {
            let moments = schedule.moments.into_iter().map(|(at, view, _)| (at, view));
            on.clocked.push((site, moments.collect()));
        } else if let Some(views) = super::clicks(db, plain, site) {
            on.clicked.push((site, views));
        }
    }
    let visibility = crate::style::builtin_id!("visibility");
    let hides = matched
        .groups
        .iter()
        .flat_map(|group| &group.elements)
        .flat_map(|element| &element.rules)
        .flat_map(|rule| &rule.rule.rule.declarations)
        .any(|decl| decl.prop == visibility);
    let invisible = |now: &HashMap<Location, EcoVec<Name>>| -> Vec<Location> {
        match hides {
            true => hidden_with(db, build, &decls(now, true)),
            false => Vec::new(),
        }
    };
    let before = invisible(&start);
    for (slide, playing) in by_slide {
        let states = playing.moments();
        let hidden: Vec<Vec<Location>> = states.iter().map(|(_, now)| invisible(now)).collect();
        // Hidden at some of them, or at the start, and not at others.
        let all = || std::iter::once(&before).chain(&hidden);
        let varying: HashSet<Location> = all()
            .flatten()
            .copied()
            .filter(|at| !all().all(|hidden| hidden.contains(at)))
            .collect();
        // What an element that plays hides of itself is its drawing's.
        let of = |hidden: &[Location]| -> EcoVec<Location> {
            let holder = |at: &Location| own.contains_key(at);
            let hidden = hidden.iter().filter(|at| varying.contains(at));
            hidden.filter(|at| !holder(at)).copied().collect()
        };
        if playing.locations().any(|at| restyles.contains(&at))
            && let Some(start) = starts.get(slide)
        {
            let found = SlideMoments {
                start_hidden: of(&before),
                moments: states
                    .iter()
                    .zip(&hidden)
                    .map(|((cause, now), hidden)| {
                        let moment = Moment {
                            cause: *cause,
                            hidden: of(hidden),
                        };
                        (moment, decls(now, false))
                    })
                    .collect(),
            };
            out.slides.insert(*start, found);
        }
        out.kept.extend(varying);
    }
    Some(out)
}

/// The elements that `visibility: hidden` hides in a build with the
/// declarations of some states, with all they hold, in document order.
fn hidden_with(db: &dyn Db, build: Build<'_>, decls: &Decls) -> Vec<Location> {
    let Some(styled) = styles(db, build).as_ref() else {
        return Vec::new();
    };
    let restyled = match decls.is_empty() {
        true => None,
        false => crate::style::static_state::styled_with(db, build, decls),
    };
    let root = restyled.as_ref().unwrap_or(&styled.root);
    let hidden = crate::style::invisible(&styled.properties, root, &HashMap::new());
    fn ordered(node: &StyledNode, hidden: &HashSet<Location>, out: &mut Vec<Location>) {
        if hidden.contains(&node.location) && out.last() != Some(&node.location) {
            out.push(node.location);
        }
        for child in &node.children {
            ordered(child, hidden, out);
        }
    }
    let mut out = Vec::new();
    ordered(root, &hidden, &mut out);
    out
}
