//! The scenes of a package's dynamic elements whose states follow a clock
//! (SPEC §10.5, D-1641-1), such as a slide's timer: what each looks like at
//! the moments its clock brings it to, for a writer that plays them by time, as
//! PowerPoint does ([`crate::runtime`] holds the checks, and
//! [`super::paint`] paints the same views on a live presentation's pages).
//!
//! A [`Scene`] keeps the structure of the element's drawings, their
//! primitives resolved for the view with the text of the labels that
//! change, beside its laid-out box repainted for the view's states, so that
//! a writer can tell what changes between two moments.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use ecow::EcoString;
use folio_component::{ElementKind, Fragment, Location, Point, View};

use super::sites::{Site, collect, drawn_for, state_style_of};
use crate::db::{Build, Db};
use crate::layout::resolved::ResolvedDrawing;

/// The block elements a build's variant shows that a package's function
/// draws (SPEC §10.5), such as a timer: Office files show their first state
/// as shapes.
pub fn drawn(db: &dyn Db, build: Build<'_>) -> HashSet<Location> {
    let mut out = HashSet::new();
    let project = build.project(db);
    // None in a project whose packages draw no dynamic element (#967).
    if !crate::eval::dynamic::any_drawn(db, project) {
        return out;
    }
    let Some(root) = crate::pipeline::selected_root(db, build) else {
        return out;
    };
    collect(root, None, &HashMap::new(), &mut |element, _| {
        if element.kind == ElementKind::Block
            && crate::eval::dynamic::is_drawn(db, project, element)
        {
            out.insert(element.location);
        }
    });
    out
}

/// When a dynamic element enters its states by itself.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Schedule {
    /// The states it enters by its clock, in order, each with how long
    /// after its start, and what it shows half way through it: what differs
    /// follows the clock. The last has no end.
    pub moments: Vec<(Duration, View, Option<View>)>,
    /// What it shows half way to the last of them, which tells what runs
    /// down with its time.
    pub half: View,
}

impl Schedule {
    /// A schedule of the moments and the view half way that its fields say.
    pub fn new(moments: Vec<(Duration, View, Option<View>)>, half: View) -> Self {
        Self { moments, half }
    }
}

/// The schedule of a dynamic element of a package, from the states a build
/// met as its clock ran; `None` for one that no clock brings to an end: it
/// has none, or goes round and round.
pub fn schedule(db: &dyn Db, build: Build<'_>, site: &Site) -> Option<Schedule> {
    let (moments, half) = crate::eval::dynamic::schedule(db, build.project(db), &site.element)?;
    Some(Schedule { moments, half })
}

/// What a dynamic element of a package shows after each click on it, from its start
/// (no click) to the last that changes it; `None` for one that clicks bring to no
/// end, or that something else changes too. A click that starts it is its first.
pub fn clicks(db: &dyn Db, build: Build<'_>, site: &Site) -> Option<Vec<View>> {
    match site.start {
        None | Some(super::StartSite::Click) => {
            crate::eval::dynamic::clicks(db, build.project(db), &site.element)
        }
        _ => None,
    }
}

/// What a dynamic element looks like in a view.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Scene {
    /// Its laid-out box repainted for the view's states. Its drawings are
    /// left as laid out: [`Self::drawings`] has them.
    pub fragment: Fragment,
    /// Its drawings, by location.
    pub drawings: HashMap<Location, SceneDrawing>,
    /// What of it `visibility: hidden` hides in the view's states, with all
    /// that holds, by location.
    pub hidden: HashSet<Location>,
}

/// What of the element `visibility: hidden` hides where `styled` is the
/// style its states give it.
fn hidden_in(
    db: &dyn Db,
    build: Build<'_>,
    site: &Site,
    styled: &[super::sites::StyledGroup<'_>],
) -> HashSet<Location> {
    let Some(tree) = crate::pipeline::step_styled(db, build) else {
        return HashSet::new();
    };
    let restyled: HashMap<Location, &crate::style::ComputedStyle> = styled
        .iter()
        .flat_map(|(_, style)| &style.restyled)
        .map(|(location, style)| (*location, style))
        .collect();
    let mut hidden = crate::style::invisible(&tree.properties, &tree.root, &restyled);
    hidden.retain(|at| site.held.contains(at));
    hidden
}

/// What the dynamic elements that a deck plays ([`Build::played`]) hide of
/// themselves as they start, by location.
pub fn hidden_at_start(db: &dyn Db, build: Build<'_>) -> HashSet<Location> {
    let base = build.base(db);
    let mut out = HashSet::new();
    if base.played(db).is_none() || super::moments(db, base).kept.is_empty() {
        return out;
    }
    for site in super::sites(db, base) {
        let plays = |played: &crate::db::Played| played.plays.contains(&site.element.location);
        if base.played(db).as_ref().is_some_and(plays)
            && let Some(view) = crate::eval::dynamic::first_view(&site.element)
        {
            let styled = state_style_of(db, base, 1, &site, &view);
            out.extend(hidden_in(db, base, &site, &styled));
        }
    }
    out
}

/// A drawing of a dynamic element in a view.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SceneDrawing {
    /// Its primitives, in the order of the drawing as laid out, those the
    /// view does not show hidden.
    pub drawing: ResolvedDrawing,
    /// Where its origin, the start of its baseline, stands from that of the
    /// drawing as laid out.
    pub shift: Point,
    /// The text of each label that differs from the text laid out, by its
    /// index among the drawing's labels.
    pub texts: HashMap<usize, EcoString>,
}

/// What the element looks like in a view, from its laid-out box `fragment`,
/// at a step of its slide (from 1). `None` where a drawing of it cannot be
/// drawn for the view.
pub fn scene(
    db: &dyn Db,
    build: Build<'_>,
    step: u32,
    fragment: &Fragment,
    site: &Site,
    view: &View,
) -> Option<Scene> {
    let stepped = build.base(db).with_step(db, step.max(1));
    let styled = state_style_of(db, build, step, site, view);
    let mut drawings = HashMap::new();
    for (written, generated) in &site.drawings {
        let mut again = drawn_for(db, stepped, written, generated, view, &styled, true)?;
        // Its labels' text in the paint of the view's states.
        for (matched, style) in &styled {
            for label in again.drawing.labels.make_mut() {
                let mut fragment = Fragment::new(label.size);
                fragment.items = label.items.clone();
                label.items = crate::style::repaint(&fragment, matched, Some(style))
                    .fragment
                    .items;
            }
        }
        let texts = again
            .drawing
            .labels
            .iter()
            .enumerate()
            .filter_map(|(i, label)| Some((i, again.texts.get(&label.paragraph)?.clone())))
            .collect();
        drawings.insert(
            generated.location,
            SceneDrawing {
                drawing: again.drawing,
                shift: again.shift,
                texts,
            },
        );
    }
    let mut fragment = fragment.clone();
    for (matched, style) in &styled {
        fragment = crate::style::repaint(&fragment, matched, Some(style)).fragment;
    }
    let hidden = hidden_in(db, build, site, &styled);
    Some(Scene {
        fragment,
        drawings,
        hidden,
    })
}
