//! What moves in a build's continuous animations (SPEC §10.3), for the
//! motion paths of PPTX: each `#animate` the build shows, with its times,
//! its start condition, and the primitives of its drawings that only
//! translate, with where they are over its time.
//!
//! The sampling and the comparison are evaluation's (`eval::motion`): the
//! animation's function is called at evenly spaced times from `from` to
//! `to`, and a primitive that only moves by one offset between them is a
//! [`Track`]'s. Here the tracks are named by the instances of the build's
//! document tree, which layout and the writers know them by.

use ecow::{EcoString, EcoVec};
use folio_component::{Location, Scalar};
use folio_syntax::Span;

use crate::db::{Build, Db};
use crate::eval::{
    Content, Element, MotionKey, Node, Sampled, Value, drawings, is_animation, sampled_motion,
};
use crate::project::ProjectPath;

pub use crate::eval::INTERVALS;

/// An animation the build shows, with what of it moves.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Animation {
    /// The `animate` instance.
    pub location: Location,
    /// Its time parameter at the start and at the end, in seconds.
    pub from: Scalar,
    /// See [`Self::from`].
    pub to: Scalar,
    /// How long it plays, in seconds: its `duration`, or `to − from`.
    pub duration: Scalar,
    /// What starts it.
    pub start: Start,
    /// The primitives of its drawings that move, grouped by how they move.
    pub tracks: EcoVec<Track>,
    /// Whether its drawings only translate: every primitive of each moves
    /// by one offset or stays, so that motion paths show it all. An
    /// animation that is not, and has sampled frames, plays them in PPTX
    /// as a flipbook (SPEC §10.3). A drawing that does not change at all
    /// translates by nothing.
    pub translates: bool,
    /// The `draw` instances of its final state, in document order; empty
    /// where it does not start on a step.
    pub drawings: EcoVec<Location>,
}

/// What starts an animation (SPEC §10.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Start {
    /// `on-step(n)`: step `n` of its slide.
    Step(u32),
    /// `on-click`, and no `start`: a click on the animation itself.
    Click,
    /// `on(<label>)`: a press of the labelled element.
    Label(EcoString),
    /// `manual`: the presenter's start key.
    Manual,
}

/// Primitives of one drawing of an animation that move together, by a
/// translation alone.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Track {
    /// The `draw` instance.
    pub drawing: Location,
    /// The primitives' instances, in document order.
    pub primitives: EcoVec<Location>,
    /// Where they are at each of [`INTERVALS`] + 1 times evenly spaced from
    /// `from` to `to`: offsets from where the final state, which the build
    /// lays out, has them, in the drawing's units (`x` right, `y` up). The
    /// last is `(0, 0)`.
    pub offsets: EcoVec<[Scalar; 2]>,
}

/// The animations of a build's document tree, in document order, each
/// with what moves in it; an animation where nothing translates, or that
/// does not start on a step, which alone PPTX's build sequence has a place
/// for, has no tracks and is not sampled.
#[salsa::tracked(returns(ref))]
pub fn animations<'db>(db: &'db dyn Db, build: Build<'db>) -> EcoVec<Animation> {
    let build = build.base(db);
    // The document tree before Select, whose drawings hold every
    // primitive the sampled states do, in the same order; Select may leave
    // some out, which the build then does not draw.
    let Some(document) = crate::model::document(
        db,
        build.project(db),
        build.variant(db).clone(),
        build.version(db).clone(),
    )
    .as_ref() else {
        return EcoVec::new();
    };
    let root = &document.root;
    let mut found = Vec::new();
    find(root, &mut found);
    found
        .into_iter()
        .filter_map(|element| animation(db, build, element))
        .collect()
}

/// The animation of an `animate` instance of the build's document tree.
fn animation(db: &dyn Db, build: Build<'_>, element: &Element) -> Option<Animation> {
    let (from, to) = crate::eval::times(element)?;
    let duration = match element.field("duration") {
        Some(Value::Duration(d)) if d.seconds() > 0.0 => d.seconds(),
        _ => to - from,
    };
    let start = match element.field("start") {
        Some(Value::Dict(dict)) => match dict.get(crate::eval::TRIGGER) {
            Some(Value::Str(kind)) => match kind.as_str() {
                "on-step" => match dict.get("step") {
                    Some(Value::Int(n)) => Start::Step(u32::try_from(*n).ok()?),
                    _ => return None,
                },
                "on" => match dict.get("target") {
                    Some(Value::Label(label)) => Start::Label(label.clone()),
                    _ => Start::Label(EcoString::new()),
                },
                "manual" => Start::Manual,
                _ => Start::Click,
            },
            _ => Start::Click,
        },
        _ => Start::Click,
    };
    if !matches!(start, Start::Step(_)) {
        return Some(Animation {
            location: element.location,
            from: Scalar::new(from),
            to: Scalar::new(to),
            duration: Scalar::new(duration),
            start,
            tracks: EcoVec::new(),
            translates: false,
            drawings: EcoVec::new(),
        });
    }
    let project = build.project(db);
    let file = file_of(db, build, element.span);
    let key = MotionKey::new(db, project, file.clone(), element.clone(), None);
    let sampled = match sampled_motion(db, key) {
        Sampled::NeedsVariant => {
            let mode = Some((build.variant(db).clone(), build.version(db).clone()));
            sampled_motion(db, MotionKey::new(db, project, file, element.clone(), mode))
        }
        sampled => sampled,
    };
    let (tracks, translates) = match sampled {
        Sampled::Tracks(tracks, pure) => (tracks, *pure),
        Sampled::NeedsVariant => return None,
    };
    // The instances of the tree's final state, by the places the sampled
    // states name them by.
    let body = match element.field(folio_component::BODY) {
        Some(Value::Content(body)) => body,
        _ => return None,
    };
    let located = drawings(body);
    let tracks: EcoVec<Track> = tracks
        .iter()
        .filter_map(|track| {
            let drawing = located.get(track.drawing)?;
            let primitives = track
                .primitives
                .iter()
                .map(|&p| drawing.primitives.get(p).map(|e| e.location))
                .collect::<Option<EcoVec<Location>>>()?;
            Some(Track {
                drawing: drawing.draw.location,
                primitives,
                offsets: track.offsets.clone(),
            })
        })
        .collect();
    Some(Animation {
        location: element.location,
        from: Scalar::new(from),
        to: Scalar::new(to),
        duration: Scalar::new(duration),
        start,
        translates,
        tracks,
        drawings: located.iter().map(|d| d.draw.location).collect(),
    })
}

/// The `animate` instances of a tree, in document order; one inside
/// another's state is its own.
fn find<'a>(element: &'a Element, out: &mut Vec<&'a Element>) {
    if is_animation(element) {
        out.push(element);
    }
    for (_, value) in element.fields.iter() {
        find_in(value, out);
    }
}

fn find_in<'a>(value: &'a Value, out: &mut Vec<&'a Element>) {
    match value {
        Value::Content(content) => find_in_content(content, out),
        Value::Array(items) => items.as_slice().iter().for_each(|v| find_in(v, out)),
        Value::Dict(dict) => dict.iter().for_each(|(_, v)| find_in(v, out)),
        _ => {}
    }
}

fn find_in_content<'a>(content: &'a Content, out: &mut Vec<&'a Element>) {
    for node in content.nodes() {
        match node {
            Node::Element(element) => find(element, out),
            Node::Slot(slot) => find_in_content(&slot.body, out),
            _ => {}
        }
    }
}

/// The project file whose code made the node at `span`.
fn file_of(db: &dyn Db, build: Build<'_>, span: Span) -> ProjectPath {
    let project = build.project(db);
    span.id()
        .and_then(|id| {
            project
                .sources(db)
                .iter()
                .find(|(_, file)| file.source(db).id() == id)
                .map(|(path, _)| path.clone())
        })
        .unwrap_or_else(|| project.manifest(db).project.entry.v.clone())
}
