//! Continuous animation in a live presentation (SPEC §10.3): where each
//! `#animate` stands in a build of slides, its state at a time of its
//! timeline, and a slide's page drawn with that state.
//!
//! [`animations`] lists the animations a build's variant shows on its
//! slides, in document order, with what the runtime's timelines need:
//! their times, start condition and `retrigger`, and the drawings they
//! hold. [`frame`] calls an animation's function at a time and finds where
//! each primitive of its drawings stands then, and [`paint_frames`] draws
//! a laid-out page with its animations at those places.
//!
//! A frame changes where a drawing's primitives stand, nothing else: each
//! primitive keeps the style its final state was given, the drawing keeps
//! its units and its labels their text, and what the frame draws stays in
//! the box layout gave the final state, the drawing's own origin where it
//! is on the page. So a frame lays nothing out but the drawing, and needs
//! no stage before it: a function that changes more than where things
//! stand, such as one whose text, classes or elements change with the
//! time, is drawn in its final state.

use std::collections::HashMap;
use std::time::Duration;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, BODY, Fragment, FragmentItem, Location, Point, QualifiedName, Rect, View,
};

use super::sites::{Site, StartSite, collect, slide_of, start_site, state_styles_of, style_in};
use crate::db::{Build, Db, path_of};
use crate::diag::Diagnostic;
use crate::eval::{Content, Element, Node, Value};
use crate::text::{DrawKind, Placing};

/// The built-in element of an animation.
const ANIMATE: &str = "animate";

/// The built-in element the document model makes of a run of inline
/// content.
const PARAGRAPH: &str = "paragraph";

/// The built-in element of a drawing.
const DRAW: &str = "draw";

/// The fields that give a primitive's geometry: those a frame may change.
const GEOMETRY: [&str; 4] = ["points", "radius", "radii", "at"];

/// An `#animate` that a build's variant shows on one of its slides.
///
/// It is `#[non_exhaustive]`: [`animations`] makes it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Animation {
    /// The slide it stands on, counted from 0.
    pub slide: usize,
    /// The instance, with its final state as its body, as evaluation made
    /// it: before Select left out what the variant does not show, so that
    /// its function's state at a time compares with it.
    pub element: Element,
    /// The time its function is shown at before it starts.
    pub from: Duration,
    /// The time it is shown at once it has run: its final state.
    pub to: Duration,
    /// How long it runs.
    pub duration: Duration,
    /// Its start condition: `start:`, or `on-click` where it leaves it out.
    pub start: StartSite,
    /// Whether a repeated trigger is ignored (`retrigger: ignore`).
    pub ignore_retrigger: bool,
    /// The drawings of its final state, in document order: its `draw`
    /// elements and the instances graphic generators draw, such as plots.
    pub draws: EcoVec<Location>,
    /// Whether nothing in its function depends on the time, by the items
    /// evaluation found independent of it (`independent`): every state is
    /// the final one.
    pub still: bool,
    /// The instances among its drawings that a component draws, each as
    /// written in the document and as its generator drew it, which a frame
    /// draws again where the time changes them ([`redrawn`]).
    generated: EcoVec<(Element, crate::style::GeneratedDrawing)>,
}

impl Animation {
    /// The instances of its final state that a component draws, such as 3D
    /// drawings.
    pub fn generated(&self) -> impl Iterator<Item = Location> {
        self.generated.iter().map(|(written, _)| written.location)
    }
}

/// The animations that a build's variant shows on its slides, in document
/// order (SPEC §10.3): what a live presentation runs as timelines. An
/// animation outside every slide is left out. Empty for a build without
/// slides, or that could not be styled.
pub fn animations(db: &dyn Db, build: Build<'_>) -> Vec<Animation> {
    let Some(sequenced) = crate::pipeline::sequence(db, build) else {
        return Vec::new();
    };
    let Some(slides) = sequenced.slides.as_ref() else {
        return Vec::new();
    };
    let Some(root) = crate::pipeline::selected_root(db, build) else {
        return Vec::new();
    };
    // Each instance as evaluation made it, which the states its function
    // makes at other times compare with.
    let mut evaluated = HashMap::new();
    if let Some(unselected) = crate::pipeline::unselected_root(db, build) {
        collect(unselected, None, &HashMap::new(), &mut |element, _| {
            if is_animate(element) {
                evaluated.insert(element.location, element);
            }
        });
    }
    let host = crate::db::component_host(db, build.project(db)).as_ref();
    let generates = |name: &QualifiedName| {
        name.namespace.is_some() && host.is_some_and(|host| host.generates(name))
    };
    let drawn: HashMap<Location, &crate::style::GeneratedDrawing> =
        crate::style::generated_drawings(db, build)
            .iter()
            .map(|site| (site.location, site))
            .collect();
    // The instances as written, which a frame compares the states at its
    // times with.
    let written = if drawn.is_empty() {
        None
    } else {
        crate::model::document(
            db,
            build.project(db),
            build.variant(db).clone(),
            build.version(db).clone(),
        )
        .as_ref()
    };
    let slide_of = slide_of(slides);
    let mut out = Vec::new();
    collect(root, None, &slide_of, &mut |element, slide| {
        if !is_animate(element) {
            return;
        }
        let Some(slide) = slide else {
            return;
        };
        let time = |name: &str| match element.field(name) {
            Some(Value::Duration(d)) => Some(micros(d.seconds())),
            _ => None,
        };
        let from = time("from").unwrap_or(Duration::ZERO);
        let to = time("to").unwrap_or(from).max(from);
        let mut draws = EcoVec::new();
        if let Some(Value::Content(body)) = element.field(BODY) {
            draws_in(body, &generates, &mut draws);
        }
        out.push(Animation {
            slide,
            element: evaluated
                .get(&element.location)
                .copied()
                .unwrap_or(element)
                .clone(),
            from,
            to,
            duration: time("duration").unwrap_or(to - from),
            start: match element.field("start") {
                Some(value) if !matches!(value, Value::None) => {
                    start_site(value).unwrap_or(StartSite::Click)
                }
                _ => StartSite::Click,
            },
            ignore_retrigger: matches!(
                element.field("retrigger"),
                Some(Value::Str(s)) if s.as_str() == "ignore"
            ),
            generated: draws
                .iter()
                .filter_map(|draw| {
                    let site = drawn.get(draw)?;
                    let written = element_at(&written?.root, *draw)?;
                    Some((written.clone(), (*site).clone()))
                })
                .collect(),
            draws,
            still: crate::eval::animation_is_still(element),
        });
    });
    out
}

/// Whether an element is an `#animate`.
fn is_animate(element: &Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == ANIMATE
}

/// A time in seconds, in whole microseconds, as the session clock counts.
fn micros(seconds: f64) -> Duration {
    let micros = libm::round(seconds.max(0.0) * 1_000_000.0);
    Duration::from_micros(if micros >= u64::MAX as f64 {
        u64::MAX
    } else {
        micros as u64
    })
}

/// The drawings of content, in document order: its `draw` elements and the
/// instances that `generates` says a component draws, in elements' fields,
/// the arrays and dictionaries they hold, and slots. What a generated
/// instance holds is its own drawing's.
fn draws_in(
    content: &Content,
    generates: &dyn Fn(&QualifiedName) -> bool,
    out: &mut EcoVec<Location>,
) {
    for node in content.nodes() {
        match node {
            Node::Element(element) if generates(&element.name) => out.push(element.location),
            Node::Element(element) => {
                if is_builtin(element, DRAW) {
                    out.push(element.location);
                }
                for (_, value) in element.fields.iter() {
                    draws_in_value(value, generates, out);
                }
            }
            Node::Slot(slot) => draws_in(&slot.body, generates, out),
            _ => {}
        }
    }
}

/// [`draws_in`] for a field's value.
fn draws_in_value(
    value: &Value,
    generates: &dyn Fn(&QualifiedName) -> bool,
    out: &mut EcoVec<Location>,
) {
    match value {
        Value::Content(content) => draws_in(content, generates, out),
        Value::Array(items) => {
            for item in items.as_slice() {
                draws_in_value(item, generates, out);
            }
        }
        Value::Dict(dict) => {
            for (_, item) in dict.iter() {
                draws_in_value(item, generates, out);
            }
        }
        _ => {}
    }
}

fn is_builtin(element: &Element, name: &str) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == name
}

/// Where the primitives of an animation's drawings stand at a time of its
/// timeline ([`frame`]): the geometry of each that the time moves.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// Each primitive at the time, by its instance in the final state.
    moved: HashMap<Location, Moved>,
    /// The instances a component draws that the time changes in more than
    /// where primitives stand, which keep their final state.
    unmoved: Vec<Location>,
}

/// A primitive that a time moves.
#[derive(Debug, Clone, PartialEq)]
struct Moved {
    /// Its geometry at the time.
    kind: DrawKind,
    /// How it is placed among the others then, where a generator drew it.
    placing: Option<Placing>,
}

impl Frame {
    /// Whether the frame moves nothing: it is the final state's drawing.
    pub fn is_final(&self) -> bool {
        self.moved.is_empty()
    }

    /// The instances a component draws that could not be drawn at the time.
    pub fn unmoved(&self) -> &[Location] {
        &self.unmoved
    }
}

/// An animation at time `t` of its function (SPEC §10.3): its function
/// called at `t`, as evaluation calls it at `to` for its final state, and
/// where each primitive of its drawings stands then. `None` where the call
/// fails, or what it makes differs from the final state in more than where
/// primitives stand (its elements, classes, labels, text or any other
/// field), which the live renderer then draws in its final state. An
/// instance a component draws, such as a plot, is the exception: whatever
/// the time changes in its children, its generator draws it again at the
/// time and its primitives move as a drawing's do, and where that cannot
/// be (its own fields change, or what it draws differs from the final
/// state's drawing in more than where primitives stand) it alone keeps its
/// final state (SPEC §13.3). An animation that nothing in its
/// function moves ([`Animation::still`]) is not called. `view` gives the view
/// that an instance which is a dynamic element is in, such as a 3D drawing
/// that has been turned, where not the one it starts in: its generator draws
/// it for that view and the time.
pub fn frame(
    db: &dyn Db,
    build: Build<'_>,
    animation: &Animation,
    t: Duration,
    view: &dyn Fn(Location) -> Option<View>,
) -> Option<Frame> {
    if animation.still {
        return Some(Frame::default());
    }
    let Some(Value::Content(last)) = animation.element.field(BODY) else {
        return None;
    };
    // Animations of code outside the project, such as a package's, are drawn
    // in their final state.
    let file = path_of(db, build.project(db), animation.element.span)?;
    let mode = crate::eval::Mode::Variant(build.variant(db).clone(), build.version(db).clone());
    let now = crate::eval::animation_state_at(
        db,
        build.project(db),
        file,
        mode,
        &animation.element,
        t.as_secs_f64(),
    )?;
    let host = crate::db::component_host(db, build.project(db)).as_ref();
    let generates = |name: &QualifiedName| {
        name.namespace.is_some() && host.is_some_and(|host| host.generates(name))
    };
    let mut cx = Compare {
        moved: HashMap::new(),
        generated: Vec::new(),
        generates: &generates,
        within: false,
    };
    if !same_content(last, &now, &mut cx) {
        return None;
    }
    let Compare {
        mut moved,
        generated,
        ..
    } = cx;
    let mut unmoved = Vec::new();
    for (last, now) in generated {
        // A generated instance that cannot be drawn again at the time keeps
        // its final state, and the rest of the animation moves.
        let Some((written, site)) = animation
            .generated
            .iter()
            .find(|(written, _)| written.location == last.location)
        else {
            continue;
        };
        let view = view(last.location);
        match redrawn(db, build, written, site, last, now, view.as_ref()) {
            Some(more) => moved.extend(more),
            None => unmoved.push(last.location),
        }
    }
    Some(Frame { moved, unmoved })
}

/// How many times of an animation [`unplayed`] looks at.
const UNPLAYED_LOOKS: u32 = 4;

/// The warnings of the drawings a component draws in the animations of a live
/// build, such as 3D drawings, that do not play throughout: a state differs
/// from the last in more than where things stand, and so shows the last
/// ([`frame`]).
pub(super) fn unplayed(db: &dyn Db, build: Build<'_>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for animation in animations(db, build) {
        if animation.still || animation.generated.is_empty() || animation.from == animation.to {
            continue;
        }
        // At its start and a few times on the way, as the leak check looks.
        let long = animation.to - animation.from;
        let frames: Vec<Option<Frame>> = (0..UNPLAYED_LOOKS)
            .map(|n| animation.from + long * n / UNPLAYED_LOOKS)
            .map(|t| frame(db, build, &animation, t, &|_| None))
            .collect();
        for (drawing, _) in &animation.generated {
            let plays = |frame: &Option<Frame>| {
                let frame = frame.as_ref();
                frame.is_some_and(|f| !f.unmoved.contains(&drawing.location))
            };
            if frames.iter().all(plays) {
                continue;
            }
            let when = match frames.iter().any(plays) {
                true => "for part of the animation",
                false => "while the animation runs",
            };
            out.push(
                Diagnostic::warning(
                    drawing.span,
                    eco_format!(
                        "this `{}` does not play: it shows its last state {when}",
                        drawing.name
                    ),
                )
                .with_code(super::CODE)
                .with_hint(
                    "an animation moves what is in a drawing: keep the same elements, classes and \
                     text at every time, and the drawing's own fields as they are",
                ),
            );
        }
    }
    out
}

/// What [`same_content`] finds of a state at a time against the final
/// state.
struct Compare<'a> {
    /// Each primitive the time moves, by its instance in the final state.
    moved: HashMap<Location, Moved>,
    /// The instances a component draws whose fields or children the time
    /// changes, as in the final state and at the time: their generators
    /// draw them again ([`redrawn`]).
    generated: Vec<(&'a Element, Element)>,
    /// Whether a component draws an element.
    generates: &'a dyn Fn(&QualifiedName) -> bool,
    /// Whether the content compared is what a generator drew of an
    /// instance, whose own elements' fields it has read.
    within: bool,
}

/// A generated instance that an animation's state at a time may change:
/// `last` as the final state holds it, with what its generator drew, and
/// `now` as the function makes it at the time. Where `now` is the instance
/// as `written` in the document, nothing moves. Otherwise its generator
/// draws it again as the Style stage drew the final state (SPEC §10.3,
/// §13.3), with what the Style stage gave the generator then (`site`), and
/// the result is where each primitive of the final state's drawing stands
/// in the new one. `None` where the instance's own fields change, its
/// elements are not those written, the generator draws nothing, or the new
/// drawing differs from the final state's in more than where primitives
/// stand: the instance then keeps its final state. For a `view`, it is drawn
/// whether or not the time changes it.
fn redrawn(
    db: &dyn Db,
    build: Build<'_>,
    written: &Element,
    site: &crate::style::GeneratedDrawing,
    last: &Element,
    mut now: Element,
    view: Option<&View>,
) -> Option<HashMap<Location, Moved>> {
    let generates = |_: &QualifiedName| false;
    let mut own = Compare {
        moved: HashMap::new(),
        generated: Vec::new(),
        generates: &generates,
        within: false,
    };
    if written.fields.len() != now.fields.len() {
        return None;
    }
    let mut changed = false;
    for ((name, a), (other, b)) in written.fields.iter().zip(now.fields.iter()) {
        if name != other {
            return None;
        }
        if !same_value(a, b, &mut own) {
            // The instance's own fields, such as a plot's ranges, set its
            // box and its axes: only its children may change.
            if name.as_str() != BODY {
                return None;
            }
            changed = true;
        }
    }
    if !changed && view.is_none() {
        return Some(HashMap::new());
    }
    // At the time, the instance and its children stand where they stand as
    // written, as the generator was given them for the final state.
    relocate(&mut now, written).then_some(())?;
    let kept = match last.field(crate::eval::DRAWN_KEPT) {
        Some(Value::Array(numbers)) => {
            let numbers = numbers.as_slice().iter();
            numbers
                .map(crate::eval::graphic_number)
                .collect::<Option<Vec<f64>>>()
        }
        _ => None,
    };
    // For the build's variant and version, whether or not the final state
    // read them: the state at the time may, and the call is not memoised.
    let body = crate::eval::drawing_at_once(
        db,
        build.project(db),
        site.file.clone(),
        Some((build.variant(db).clone(), build.version(db).clone())),
        &now,
        &site.inputs,
        view,
        kept.as_deref(),
    )?;
    let Some(Value::Content(drawn)) = last.field(BODY) else {
        return None;
    };
    let mut cx = Compare {
        moved: HashMap::new(),
        generated: Vec::new(),
        generates: &generates,
        within: true,
    };
    same_content(drawn, &body, &mut cx).then_some(cx.moved)
}

/// `now` with the locations and origins of `written`, element by element
/// in document order, looking into the paragraphs the document model makes
/// of inline content (which `now`, as evaluation makes it, does not have),
/// where it holds the same elements in the same order; `false` where it
/// does not.
fn relocate(now: &mut Element, written: &Element) -> bool {
    fn flatten<'e>(element: &'e Element, out: &mut Vec<&'e Element>) {
        if !is_builtin(element, PARAGRAPH) {
            out.push(element);
        }
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for node in content.nodes() {
                    if let Node::Element(inner) = node {
                        flatten(inner, out);
                    }
                }
            }
        }
    }
    fn assign<'e>(now: &mut Element, theirs: &mut impl Iterator<Item = &'e Element>) -> bool {
        if !is_builtin(now, PARAGRAPH) {
            let Some(written) = theirs.next() else {
                return false;
            };
            if written.name != now.name {
                return false;
            }
            now.location = written.location;
            now.origin = written.origin;
        }
        let keys: Vec<EcoString> = now
            .fields
            .iter()
            .filter(|(_, value)| matches!(value, Value::Content(_)))
            .map(|(name, _)| name.clone())
            .collect();
        let mut same = true;
        for key in keys {
            now.fields.update(&key, false, |value| {
                if let Value::Content(inner) = value {
                    for element in inner.elements_mut() {
                        same = same && assign(element, theirs);
                    }
                }
            });
        }
        same
    }
    let mut theirs = Vec::new();
    flatten(written, &mut theirs);
    let mut theirs = theirs.into_iter();
    assign(now, &mut theirs) && theirs.next().is_none()
}

/// The element at `location` in `element` or the content its fields hold.
pub(super) fn element_at(element: &Element, location: Location) -> Option<&Element> {
    fn in_value(value: &Value, location: Location) -> Option<&Element> {
        match value {
            Value::Content(content) => in_content(content, location),
            Value::Array(items) => items.as_slice().iter().find_map(|v| in_value(v, location)),
            Value::Dict(dict) => dict.iter().find_map(|(_, v)| in_value(v, location)),
            _ => None,
        }
    }
    fn in_content(content: &Content, location: Location) -> Option<&Element> {
        content.nodes().iter().find_map(|node| match node {
            Node::Element(element) => element_at(element, location),
            Node::Slot(slot) => in_content(&slot.body, location),
            _ => None,
        })
    }
    if element.location == location {
        return Some(element);
    }
    element
        .fields
        .iter()
        .find_map(|(_, value)| in_value(value, location))
}

/// Whether `now`, an animation's state at a time, is its final state
/// `last` but for where primitives stand, node by node, leaving out the
/// spaces and paragraph breaks around blocks that the document model
/// drops and looking into the paragraphs it makes of inline content;
/// records in `cx` the geometry of each primitive of `last` by its
/// instance, and the generated instances that `now` changes.
fn same_content<'a>(last: &'a Content, now: &Content, cx: &mut Compare<'a>) -> bool {
    fn kept<'c>(content: &'c Content, out: &mut Vec<&'c Node>) {
        for node in content.nodes() {
            match node {
                Node::Space(_) | Node::Parbreak(_) => {}
                Node::Element(element) if is_builtin(element, PARAGRAPH) => {
                    if let Some(Value::Content(body)) = element.field(BODY) {
                        kept(body, out);
                    }
                }
                node => out.push(node),
            }
        }
    }
    let (mut a, mut b) = (Vec::new(), Vec::new());
    kept(last, &mut a);
    kept(now, &mut b);
    let (last, now) = (a, b);
    last.len() == now.len()
        && last.iter().zip(&now).all(|(a, b)| match (a, b) {
            (Node::Element(a), Node::Element(b)) => same_element(a, b, cx),
            (Node::Text { text: a, .. }, Node::Text { text: b, .. }) => a == b,
            (Node::Slot(a), Node::Slot(b)) => {
                a.parent == b.parent && a.name == b.name && same_content(&a.body, &b.body, cx)
            }
            (Node::Rule(a), Node::Rule(b)) => a == b,
            (Node::Quote { double: a, .. }, Node::Quote { double: b, .. }) => a == b,
            (Node::Linebreak(_), Node::Linebreak(_)) => true,
            _ => false,
        })
}

/// [`same_content`] for an element. A generated instance whose fields or
/// children differ is recorded to be drawn again; in what a generator drew,
/// the fields of its component's elements are what it read, so only their
/// classes and content are compared.
fn same_element<'a>(last: &'a Element, now: &Element, cx: &mut Compare<'a>) -> bool {
    if last.name != now.name || last.label != now.label {
        return false;
    }
    if (cx.generates)(&last.name) {
        // The final state holds what the generator drew: [`redrawn`]
        // compares the state at the time with the instance as written.
        cx.generated.push((last, now.clone()));
        return true;
    }
    let read = cx.within && last.name.namespace.is_some();
    let primitive = is_primitive(&last.name);
    // How a generator places a primitive among the others may change as
    // where it stands does.
    let placed = cx.within && primitive;
    let (theirs, ours) = (compared(last, placed), compared(now, placed));
    if theirs.len() != ours.len() {
        return false;
    }
    for ((name, a), (other, b)) in theirs.into_iter().zip(ours) {
        if name != other {
            return false;
        }
        if primitive && GEOMETRY.contains(&name.as_str()) {
            continue;
        }
        if read && !holds_content(a) && name.as_str() != "class" {
            continue;
        }
        if !same_value(a, b, cx) {
            return false;
        }
    }
    // Only a primitive whose geometry the time changes moves: a frame that
    // moves none is the final state's drawing.
    if primitive && let Some(kind) = crate::text::primitive_kind(now) {
        let placing = placed.then(|| Placing::of(now));
        if crate::text::primitive_kind(last).as_ref() != Some(&kind)
            || placing != placed.then(|| Placing::of(last))
        {
            cx.moved.insert(last.location, Moved { kind, placing });
        }
    }
    true
}

/// The fields of an element that [`same_element`] compares: all, but for how a
/// generator placed it where it is such a primitive (`placed`).
fn compared(element: &Element, placed: bool) -> Vec<(&EcoString, &Value)> {
    let fields = element.fields.iter();
    fields
        .filter(|(name, _)| !(placed && crate::eval::is_placing(name)))
        .collect()
}

/// Whether a value is content or holds some, in its arrays and
/// dictionaries.
fn holds_content(value: &Value) -> bool {
    match value {
        Value::Content(_) => true,
        Value::Array(items) => items.as_slice().iter().any(holds_content),
        Value::Dict(dict) => dict.iter().any(|(_, value)| holds_content(value)),
        _ => false,
    }
}

/// Whether a primitive's geometry is the fields [`GEOMETRY`] names.
fn is_primitive(name: &QualifiedName) -> bool {
    name.namespace.is_none() && matches!(name.name.as_str(), "shape" | "path" | "arrow" | "label")
}

/// [`same_content`] for a field's value.
fn same_value<'a>(a: &'a Value, b: &Value, cx: &mut Compare<'a>) -> bool {
    match (a, b) {
        (Value::Content(a), Value::Content(b)) => same_content(a, b, cx),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len()
                && a.as_slice()
                    .iter()
                    .zip(b.as_slice())
                    .all(|(a, b)| same_value(a, b, cx))
        }
        (Value::Dict(a), Value::Dict(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|((ka, a), (kb, b))| ka == kb && same_value(a, b, cx))
        }
        (a, b) => a == b,
    }
}

/// A laid-out page of a step build `build` (`Build::with_step`) drawn with
/// animations at the frames given (SPEC §10.3): each of their drawings on
/// the page drawn where the frame puts its primitives, in place of its
/// final state, which layout drew; nothing else is laid out. `None` where
/// no drawing on the page changes. What the step hides
/// stays hidden, and the primitives have the looks that the states of the
/// page's elements give them, which are in `views`.
pub fn paint_frames(
    db: &dyn Db,
    build: Build<'_>,
    page: &Fragment,
    frames: &[(&Animation, &Frame)],
    views: &[(&Site, &View)],
) -> Option<Fragment> {
    if frames.iter().all(|(_, frame)| frame.is_final()) {
        return None;
    }
    let collected = crate::text::collect_text(db, build).as_ref()?;
    let styled = crate::pipeline::step_styled(db, build)?;
    let step = build.step(db).unwrap_or(1);
    let states = state_styles_of(db, build.base(db), step, views);
    let mut out: Option<Fragment> = None;
    for (animation, frame) in frames {
        if frame.is_final() {
            continue;
        }
        for &draw in &animation.draws {
            let Some(drawing) = collected
                .paragraphs
                .iter()
                .flat_map(|p| p.objects.iter())
                .find(|o| o.location == draw)
                .and_then(|o| o.drawing.as_deref())
            else {
                continue;
            };
            let Some(resolved) = crate::layout::placed_drawing(db, build, draw) else {
                continue;
            };
            let items = crate::layout::redraw(
                drawing,
                resolved,
                &mut |item| {
                    if let Some(moved) = frame.moved.get(&item.location) {
                        item.kind = moved.kind.clone();
                        if let Some(placing) = moved.placing {
                            item.place(placing);
                        }
                    }
                    if let Some(style) = style_in(&states, item.location) {
                        item.look =
                            crate::text::look(&styled.properties, style, item.nth, &mut |_| {});
                    }
                },
                &HashMap::new(),
            );
            // Drawn whole, so without what the step hides once more.
            let items = match crate::layout::StepHides::of(db, build, animation.slide, step) {
                Some(hides) => hides.leave_out(draw, items),
                None => items,
            };
            let base = out.as_ref().unwrap_or(page);
            if let Some(drawn) = replace(base, draw, &items) {
                out = Some(drawn);
            }
        }
    }
    out
}

/// `fragment` with the box of a drawing's object, the innermost group of
/// its instance, drawing `items` (placed from the start of its baseline,
/// its bottom edge) in place of what it drew; `None` where no group is
/// the drawing's.
pub(super) fn replace(
    fragment: &Fragment,
    location: Location,
    items: &EcoVec<(Point, FragmentItem)>,
) -> Option<Fragment> {
    for (i, (_, item)) in fragment.items.iter().enumerate() {
        let FragmentItem::Group(inner) = item else {
            continue;
        };
        let drawn = match replace(inner, location, items) {
            Some(drawn) => drawn,
            None if inner.location() == location => {
                let mut drawn = inner.clone();
                let height = inner.size.height;
                drawn.items = items
                    .iter()
                    .map(|(at, item)| (Point::new(at.x, height + at.y), item.clone()))
                    .collect();
                drawn
            }
            None => continue,
        };
        let mut out = fragment.clone();
        out.items.make_mut()[i].1 = FragmentItem::Group(drawn);
        return Some(out);
    }
    None
}

/// The box an animation's drawings take on a laid-out page, in the page's
/// coordinates: the union of their objects' boxes; `None` where the page
/// shows none of them.
pub fn frame_area(fragment: &Fragment, animation: &Animation) -> Option<Rect> {
    let mut area: Option<Rect> = None;
    area_in(fragment, &animation.draws, Point::zero(), &mut area);
    area
}

fn area_in(fragment: &Fragment, draws: &[Location], offset: Point, area: &mut Option<Rect>) {
    for (pos, item) in fragment.items.iter() {
        let FragmentItem::Group(inner) = item else {
            continue;
        };
        let at = Point::new(offset.x + pos.x, offset.y + pos.y);
        if draws.contains(&inner.location()) {
            let rect = Rect::new(at, inner.size);
            *area = Some(match *area {
                None => rect,
                Some(seen) => union(seen, rect),
            });
        } else {
            area_in(inner, draws, at, area);
        }
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let x0 = a.origin.x.min(b.origin.x);
    let y0 = a.origin.y.min(b.origin.y);
    let x1 = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    Rect::new(
        Point::new(x0, y0),
        folio_component::Size::new((x1 - x0).max(Abs::zero()), (y1 - y0).max(Abs::zero())),
    )
}
