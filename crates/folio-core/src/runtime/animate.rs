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

use ecow::EcoVec;
use folio_component::{Abs, BODY, Fragment, FragmentItem, Location, Point, QualifiedName, Rect};

use super::sites::{StartSite, collect, slide_of, start_site};
use crate::db::{Build, Db};
use crate::eval::{Content, Element, Node, Value};
use crate::text::DrawKind;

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
    /// The `draw` elements of its final state, in document order.
    pub draws: EcoVec<Location>,
    /// Whether nothing in its function depends on the time, by the items
    /// evaluation found independent of it (`independent`): every state is
    /// the final one.
    pub still: bool,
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
            draws_in(body, &mut draws);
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

/// The `draw` elements of content, in document order: in elements'
/// fields, the arrays and dictionaries they hold, and slots.
fn draws_in(content: &Content, out: &mut EcoVec<Location>) {
    for node in content.nodes() {
        match node {
            Node::Element(element) => {
                if is_builtin(element, DRAW) {
                    out.push(element.location);
                }
                for (_, value) in element.fields.iter() {
                    draws_in_value(value, out);
                }
            }
            Node::Slot(slot) => draws_in(&slot.body, out),
            _ => {}
        }
    }
}

/// [`draws_in`] for a field's value.
fn draws_in_value(value: &Value, out: &mut EcoVec<Location>) {
    match value {
        Value::Content(content) => draws_in(content, out),
        Value::Array(items) => {
            for item in items.as_slice() {
                draws_in_value(item, out);
            }
        }
        Value::Dict(dict) => {
            for (_, item) in dict.iter() {
                draws_in_value(item, out);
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
    /// Each primitive's geometry at the time, by its instance in the final
    /// state.
    moved: HashMap<Location, DrawKind>,
}

impl Frame {
    /// Whether the frame moves nothing: it is the final state's drawing.
    pub fn is_final(&self) -> bool {
        self.moved.is_empty()
    }
}

/// An animation at time `t` of its function (SPEC §10.3): its function
/// called at `t`, as evaluation calls it at `to` for its final state, and
/// where each primitive of its drawings stands then. `None` where the call
/// fails, or what it makes differs from the final state in more than where
/// primitives stand (its elements, classes, labels, text or any other
/// field), which the live renderer then draws in its final state. An
/// animation that nothing in its function moves ([`Animation::still`]) is
/// not called.
pub fn frame(db: &dyn Db, build: Build<'_>, animation: &Animation, t: Duration) -> Option<Frame> {
    if animation.still {
        return Some(Frame::default());
    }
    let Some(Value::Content(last)) = animation.element.field(BODY) else {
        return None;
    };
    let file = file_of(db, build, &animation.element)?;
    let mode = crate::eval::Mode::Variant(build.variant(db).clone(), build.version(db).clone());
    let now = crate::eval::animation_state_at(
        db,
        build.project(db),
        file,
        mode,
        &animation.element,
        t.as_secs_f64(),
    )?;
    let mut frame = Frame::default();
    same_content(last, &now, &mut frame.moved).then_some(frame)
}

/// The project file whose code an element was made by; `None` for code
/// outside the project, such as a package's, whose animations are drawn in
/// their final state.
fn file_of(
    db: &dyn Db,
    build: Build<'_>,
    element: &Element,
) -> Option<crate::project::ProjectPath> {
    let project = build.project(db);
    let id = element.span.id()?;
    project
        .sources(db)
        .iter()
        .find(|(_, file)| file.source(db).id() == id)
        .map(|(path, _)| path.clone())
}

/// Whether `now`, an animation's state at a time, is its final state
/// `last` but for where primitives stand, node by node, leaving out the
/// spaces and paragraph breaks around blocks that the document model
/// drops and looking into the paragraphs it makes of inline content;
/// records in `moved` the geometry of each primitive of `last` by its
/// instance.
fn same_content(last: &Content, now: &Content, moved: &mut HashMap<Location, DrawKind>) -> bool {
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
            (Node::Element(a), Node::Element(b)) => same_element(a, b, moved),
            (Node::Text { text: a, .. }, Node::Text { text: b, .. }) => a == b,
            (Node::Slot(a), Node::Slot(b)) => {
                a.parent == b.parent && a.name == b.name && same_content(&a.body, &b.body, moved)
            }
            (Node::Rule(a), Node::Rule(b)) => a == b,
            (Node::Quote { double: a, .. }, Node::Quote { double: b, .. }) => a == b,
            (Node::Linebreak(_), Node::Linebreak(_)) => true,
            _ => false,
        })
}

/// [`same_content`] for an element.
fn same_element(last: &Element, now: &Element, moved: &mut HashMap<Location, DrawKind>) -> bool {
    if last.name != now.name || last.label != now.label || last.fields.len() != now.fields.len() {
        return false;
    }
    let primitive = is_primitive(&last.name);
    for ((name, a), (other, b)) in last.fields.iter().zip(now.fields.iter()) {
        if name != other {
            return false;
        }
        if primitive && GEOMETRY.contains(&name.as_str()) {
            continue;
        }
        if !same_value(a, b, moved) {
            return false;
        }
    }
    // Only a primitive whose geometry the time changes moves: a frame that
    // moves none is the final state's drawing.
    if primitive
        && let Some(kind) = crate::text::primitive_kind(now)
        && crate::text::primitive_kind(last).as_ref() != Some(&kind)
    {
        moved.insert(last.location, kind);
    }
    true
}

/// Whether a primitive's geometry is the fields [`GEOMETRY`] names.
fn is_primitive(name: &QualifiedName) -> bool {
    name.namespace.is_none() && matches!(name.name.as_str(), "shape" | "path" | "arrow" | "label")
}

/// [`same_content`] for a field's value.
fn same_value(a: &Value, b: &Value, moved: &mut HashMap<Location, DrawKind>) -> bool {
    match (a, b) {
        (Value::Content(a), Value::Content(b)) => same_content(a, b, moved),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len()
                && a.as_slice()
                    .iter()
                    .zip(b.as_slice())
                    .all(|(a, b)| same_value(a, b, moved))
        }
        (Value::Dict(a), Value::Dict(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|((ka, a), (kb, b))| ka == kb && same_value(a, b, moved))
        }
        (a, b) => a == b,
    }
}

/// A laid-out page of a step build `build` (`Build::with_step`) drawn with
/// animations at the frames given (SPEC §10.3): each of their drawings on
/// the page drawn where the frame puts its primitives, in place of its
/// final state, which layout drew; nothing else is laid out. `None` where
/// no drawing on the page changes.
pub fn paint_frames(
    db: &dyn Db,
    build: Build<'_>,
    page: &Fragment,
    frames: &[(&Animation, &Frame)],
) -> Option<Fragment> {
    if frames.iter().all(|(_, frame)| frame.is_final()) {
        return None;
    }
    let collected = crate::text::collect_text(db, build).as_ref()?;
    let lines = crate::layout::lines(db, build).as_ref()?;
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
            let Some(resolved) = lines.maths.drawing(draw) else {
                continue;
            };
            let items = crate::layout::redraw(drawing, resolved, &mut |item| {
                frame.moved.get(&item.location).cloned()
            });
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
fn replace(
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
