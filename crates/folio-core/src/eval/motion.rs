//! What of a continuous animation moves (SPEC §10.3): the primitives of
//! its drawings that only translate as its time runs, with where they are
//! at evenly spaced times, which PPTX writes as motion paths.
//!
//! The animation's function is called at [`INTERVALS`] + 1 times from
//! `from` to `to` ([`Vm::animation_state`]). Each state's drawings are
//! compared with the final state's, primitive by primitive in document
//! order: a primitive whose fields are the same but for its points (and a
//! label's `at`), and whose points all move by one offset, translates; any
//! other change makes it change. A drawing whose own fields, or whose
//! primitives' number or names, differ between two states has no motion
//! at all, and an animation whose function fails at a time has none.

use ecow::EcoVec;
use folio_component::{Name, Scalar};

use super::content::{Content, Element, Node, same_but_origins};
use super::error::{EvalResult, Stop};
use super::value::{Dict, Value};
use super::vm::Vm;
use super::{Mode, Scope};
use crate::db::{Db, Project};
use crate::project::ProjectPath;

/// How many intervals of equal time the motion is sampled at: the
/// function is called at `from`, at `to` and at the times between that
/// split `to − from` into this many. Smooth motion between samples is
/// interpolated by the writer; 120 keeps that well within a point for
/// any motion a slide shows.
pub const INTERVALS: usize = 120;

/// What [`sampled_motion`] keys on.
#[salsa::interned(debug)]
pub(crate) struct MotionKey<'db> {
    #[returns(copy)]
    project: Project,
    /// The file whose code the animation is in.
    #[returns(ref)]
    file: ProjectPath,
    /// The `animate` instance, with its fields as written.
    #[returns(ref)]
    instance: Element,
    /// The variant and version its function is called for, where it reads
    /// `variant` or `version`; `None` while it is called for every variant
    /// at once.
    #[returns(ref)]
    mode: Option<(Option<Name>, Option<Name>)>,
}

/// What of an animation moves.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) enum Sampled {
    /// The primitives that translate, grouped by how they move; empty where
    /// nothing does. With whether its drawings are a pure translation:
    /// every primitive of each moves by one offset or stays.
    Tracks(EcoVec<Track>, bool),
    /// The function reads `variant` or `version`: sampled again for the
    /// build's.
    NeedsVariant,
}

/// Primitives of one drawing that move together.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) struct Track {
    /// The drawing, by its place among the drawings of the animation's
    /// state in document order.
    pub(crate) drawing: usize,
    /// The primitives, by their places among the drawing's primitives in
    /// document order.
    pub(crate) primitives: EcoVec<usize>,
    /// Where they are at each of the [`INTERVALS`] + 1 times, from `from`
    /// to `to`, as offsets from where the final state has them, in the
    /// drawing's units (`y` up); the last is `(0, 0)`.
    pub(crate) offsets: EcoVec<[Scalar; 2]>,
}

/// Samples an animation's motion (see the module docs).
#[salsa::tracked(returns(ref))]
pub(crate) fn sampled_motion<'db>(db: &'db dyn Db, key: MotionKey<'db>) -> Sampled {
    let mode = match key.mode(db) {
        Some((variant, version)) => Mode::Variant(variant.clone(), version.clone()),
        None => Mode::Shared,
    };
    let mut vm = Vm::new(
        db,
        key.project(db),
        key.file(db).clone(),
        mode,
        0,
        Scope::default(),
    );
    let outcome = vm.tracks(key.instance(db));
    vm.forget_made();
    match outcome {
        Ok((tracks, pure)) => Sampled::Tracks(tracks, pure),
        Err(Stop::NeedsVariant) => Sampled::NeedsVariant,
        // Its errors are evaluation's to report, at `to`; a time where
        // the function fails gives it no motion.
        Err(Stop::Error(_) | Stop::Reported) => Sampled::Tracks(EcoVec::new(), false),
    }
}

impl Vm<'_> {
    /// The tracks of the animation `element` (see the module docs), and
    /// whether it is a pure translation.
    fn tracks(&mut self, element: &Element) -> EvalResult<(EcoVec<Track>, bool)> {
        let none = (EcoVec::new(), false);
        let Some((from, to)) = super::animate::times(element) else {
            return Ok(none);
        };
        if to <= from {
            return Ok(none);
        }
        let Some(last) = self.animation_state(element, to)? else {
            return Ok(none);
        };
        let finals = drawings(&last);
        // Per drawing, whether it can move; per primitive, its offsets so
        // far, or `None` once it changes otherwise.
        let mut alive: Vec<bool> = vec![true; finals.len()];
        let mut offsets: Vec<Vec<Option<Vec<[f64; 2]>>>> = finals
            .iter()
            .map(|d| vec![Some(Vec::with_capacity(INTERVALS + 1)); d.primitives.len()])
            .collect();
        let mut pure = true;
        for k in 0..INTERVALS {
            let at = from + (to - from) * k as f64 / INTERVALS as f64;
            let Some(state) = self.animation_state(element, at)? else {
                return Ok(none);
            };
            let states = drawings(&state);
            if states.len() != finals.len() {
                return Ok(none);
            }
            for (d, (now, last)) in states.iter().zip(&finals).enumerate() {
                if !alive[d] {
                    continue;
                }
                if !same_drawing(now, last) {
                    alive[d] = false;
                    continue;
                }
                for (p, (a, b)) in now.primitives.iter().zip(&last.primitives).enumerate() {
                    let slot = &mut offsets[d][p];
                    if let Some(track) = slot {
                        match offset(a, b) {
                            Some(o) => track.push(o),
                            None => *slot = None,
                        }
                    }
                }
            }
        }
        pure &= alive.iter().all(|a| *a) && offsets.iter().flatten().all(Option::is_some);
        let mut out: Vec<Track> = Vec::new();
        for (d, primitives) in offsets.into_iter().enumerate() {
            if !alive[d] {
                continue;
            }
            for (p, track) in primitives.into_iter().enumerate() {
                let Some(mut track) = track else { continue };
                track.push([0.0, 0.0]);
                if track.iter().all(|o| o[0] == 0.0 && o[1] == 0.0) {
                    continue;
                }
                let track: EcoVec<[Scalar; 2]> = track
                    .into_iter()
                    .map(|[x, y]| [Scalar::new(x), Scalar::new(y)])
                    .collect();
                // Primitives that move alike move as one.
                match out
                    .iter_mut()
                    .find(|t| t.drawing == d && t.offsets == track)
                {
                    Some(same) => same.primitives.push(p),
                    None => out.push(Track {
                        drawing: d,
                        primitives: EcoVec::from([p]),
                        offsets: track,
                    }),
                }
            }
        }
        Ok((out.into_iter().collect(), pure))
    }
}

/// A drawing of an animation's state: the `draw` element and its
/// primitives in document order.
pub(crate) struct Drawing<'a> {
    /// The `draw` element.
    pub(crate) draw: &'a Element,
    /// Its primitives, those inside groups included, in document order.
    pub(crate) primitives: Vec<&'a Element>,
}

/// The drawings in content, in document order: the `draw` elements, each
/// with its primitives. A drawing inside another's label counts as one of
/// its own; one inside an animation in the content is that animation's,
/// not the content's.
pub(crate) fn drawings(content: &Content) -> Vec<Drawing<'_>> {
    let mut out = Vec::new();
    walk_content(content, &mut out);
    out
}

fn is_named(element: &Element, name: &str) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == name
}

fn walk_content<'a>(content: &'a Content, out: &mut Vec<Drawing<'a>>) {
    for node in content.nodes() {
        match node {
            Node::Element(element) => walk_element(element, out),
            Node::Slot(slot) => walk_content(&slot.body, out),
            _ => {}
        }
    }
}

fn walk_element<'a>(element: &'a Element, out: &mut Vec<Drawing<'a>>) {
    // An animation inside the state is an animation of its own.
    if super::animate::is_animation(element) {
        return;
    }
    if is_named(element, "draw") {
        let at = out.len();
        out.push(Drawing {
            draw: element,
            primitives: Vec::new(),
        });
        let mut primitives = Vec::new();
        for (_, value) in element.fields.iter() {
            collect_primitives(value, &mut primitives, out);
        }
        out[at].primitives = primitives;
        return;
    }
    for (_, value) in element.fields.iter() {
        walk_value(value, out);
    }
}

fn walk_value<'a>(value: &'a Value, out: &mut Vec<Drawing<'a>>) {
    match value {
        Value::Content(content) => walk_content(content, out),
        Value::Array(items) => items.as_slice().iter().for_each(|v| walk_value(v, out)),
        Value::Dict(dict) => dict.iter().for_each(|(_, v)| walk_value(v, out)),
        _ => {}
    }
}

/// The primitives in a drawing's field, in document order; a drawing
/// nested in one of them is one of `drawings`.
fn collect_primitives<'a>(
    value: &'a Value,
    primitives: &mut Vec<&'a Element>,
    drawings: &mut Vec<Drawing<'a>>,
) {
    let in_content = |content: &'a Content,
                      primitives: &mut Vec<&'a Element>,
                      drawings: &mut Vec<Drawing<'a>>| {
        for node in content.nodes() {
            if let Node::Element(element) = node {
                if super::graphic::is_primitive(&element.name) {
                    primitives.push(element);
                    for (_, value) in element.fields.iter() {
                        collect_primitives(value, primitives, drawings);
                    }
                } else {
                    walk_element(element, drawings);
                }
            }
        }
    };
    match value {
        Value::Content(content) => in_content(content, primitives, drawings),
        Value::Array(items) => items
            .as_slice()
            .iter()
            .for_each(|v| collect_primitives(v, primitives, drawings)),
        Value::Dict(dict) => dict
            .iter()
            .for_each(|(_, v)| collect_primitives(v, primitives, drawings)),
        _ => {}
    }
}

/// The fields that place a primitive, which move it when they change.
const PLACING: [&str; 2] = ["points", "at"];

/// Whether two states of a drawing are the same drawing: the same fields
/// but for its primitives and its description (`alt`, which the final
/// state's gives), and as many primitives of the same names.
fn same_drawing(a: &Drawing<'_>, b: &Drawing<'_>) -> bool {
    a.primitives.len() == b.primitives.len()
        && a.primitives
            .iter()
            .zip(&b.primitives)
            .all(|(a, b)| a.name == b.name && a.kind == b.kind)
        && same_but(a.draw, b.draw, &[folio_component::BODY, "alt"])
}

/// Whether two elements are the same but for the fields `except`.
fn same_but(a: &Element, b: &Element, except: &[&str]) -> bool {
    let strip = |fields: &Dict| {
        let mut fields = fields.clone();
        for key in except {
            fields.remove(key);
        }
        Value::Dict(fields)
    };
    a.name == b.name && a.label == b.label && same_but_origins(&strip(&a.fields), &strip(&b.fields))
}

/// How far the primitive `now` is from `last`, where it is `last` moved
/// by one offset, in the drawing's units; `None` where it differs
/// otherwise. A group's primitives are compared one by one, so its own
/// body is not compared.
fn offset(now: &Element, last: &Element) -> Option<[f64; 2]> {
    let group = is_named(last, "group");
    let mut except: Vec<&str> = PLACING.to_vec();
    if group {
        except.push(folio_component::BODY);
    }
    if !same_but(now, last, &except) {
        return None;
    }
    let mut points: Vec<([f64; 2], [f64; 2])> = Vec::new();
    for key in PLACING {
        match (now.field(key), last.field(key)) {
            (None, None) => {}
            (Some(a), Some(b)) => points.extend(pairs(a, b)?),
            _ => return None,
        }
    }
    let Some(((a, b), rest)) = points.split_first() else {
        return Some([0.0, 0.0]);
    };
    let d = [a[0] - b[0], a[1] - b[1]];
    // Points computed apart may round apart: one offset within a
    // millionth of a unit of the coordinates' size.
    let close = |x: f64, y: f64, scale: f64| (x - y).abs() <= 1e-9 * scale.max(1.0);
    rest.iter()
        .all(|(a, b)| {
            let scale = a[0].abs().max(a[1].abs()).max(b[0].abs()).max(b[1].abs());
            close(a[0] - b[0], d[0], scale) && close(a[1] - b[1], d[1], scale)
        })
        .then_some(d)
}

/// The points of two values of a placing field, paired: a point, or an
/// array of points of the same length.
fn pairs(a: &Value, b: &Value) -> Option<Vec<([f64; 2], [f64; 2])>> {
    if let (Some(a), Some(b)) = (point(a), point(b)) {
        return Some(vec![(a, b)]);
    }
    let (Value::Array(a), Value::Array(b)) = (a, b) else {
        return None;
    };
    if a.as_slice().len() != b.as_slice().len() {
        return None;
    }
    a.as_slice()
        .iter()
        .zip(b.as_slice())
        .map(|(a, b)| Some((point(a)?, point(b)?)))
        .collect()
}

fn point(value: &Value) -> Option<[f64; 2]> {
    let Value::Array(xy) = value else { return None };
    match xy.as_slice() {
        [x, y] => Some([super::graphic::number(x)?, super::graphic::number(y)?]),
        _ => None,
    }
}
