//! The track of a slider in a live presentation (SPEC §10.5, §13.5): a line
//! along the foot of the slider's box with a thumb where its value stands,
//! which [`super::paint`] draws under its caption (D-2027-1). The line is as
//! long as the box, along which a press sets the value: its left end is the
//! least value and its right end the greatest. Nothing is laid out for it:
//! it stands in the space between lines, smaller where that is narrow, and
//! [`live_area`] takes that space
//! into the box that presses reach.

use std::collections::HashSet;

use folio_component::{
    Abs, Color, Fragment, FragmentItem, LineCap, Location, Name, Paint, Path, Point, Rect, Role,
    RuntimeSignature, Shape, Size, SourceRef, Stroke, Value, View,
};

use super::sites::{Site, advance, area, own_glyphs};

/// How far below the caption's box the line runs, in font sizes.
const BELOW: f64 = 0.24;
/// The radius of the thumb, in font sizes.
const THUMB: f64 = 0.18;
/// The thickness of the line, in font sizes.
const LINE: f64 = 0.06;
/// How high the text of the next line stands above its baseline, in its font
/// size: the capitals.
const CAPITALS: f64 = 0.75;
/// The opacity of the line, out of 255: the thumb is as opaque as the text.
const FAINT: u8 = 110;

/// The value a slider's track shows.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Track {
    /// The published value.
    value: Name,
    /// The values at the track's left and right ends.
    ends: (f64, f64),
}

impl Track {
    /// The track of an input with a signature: one whose role is a slider's,
    /// which publishes a number in a range.
    pub(super) fn of(signature: &RuntimeSignature) -> Option<Self> {
        if signature.accessible_role() != Role::Slider {
            return None;
        }
        let value = signature.values.first()?;
        let ends = value.range?;
        (ends.0.is_finite() && ends.1.is_finite() && ends.0 < ends.1).then(|| Self {
            value: value.name.clone(),
            ends,
        })
    }

    /// Where a view's value stands along the track, from 0 to 1.
    fn at(&self, view: &View) -> Option<f64> {
        let (_, value) = view.values.iter().find(|(name, _)| *name == self.value)?;
        let value = match value {
            Value::Number(n) => n.get(),
            Value::Int(n) => *n as f64,
            _ => return None,
        };
        let (min, max) = self.ends;
        // Halves, which stay finite for any two ends.
        let at = (value / 2.0 - min / 2.0) / (max / 2.0 - min / 2.0);
        at.is_finite().then(|| at.clamp(0.0, 1.0))
    }
}

/// The size, the paint and the source of the first text an element shows on a
/// fragment.
fn first_text(
    fragment: &Fragment,
    held: &HashSet<Location>,
    around: Location,
) -> Option<(Abs, Paint, SourceRef)> {
    let around = match fragment.location() {
        Location::DETACHED => around,
        own => own,
    };
    fragment.items.iter().find_map(|(_, item)| match item {
        FragmentItem::Group(inner) => first_text(inner, held, around),
        FragmentItem::Text(run) => {
            let glyphs = own_glyphs(run, held, around)?;
            let source = run.glyphs[glyphs.start].source.0;
            Some((run.size, run.fill.clone(), source))
        }
        _ => None,
    })
}

/// The first text of a slider on a fragment; `None` for an element without a
/// track, such as one with a drawing of its own.
fn text(fragment: &Fragment, site: &Site) -> Option<(Abs, Paint, SourceRef)> {
    if site.track.is_none() || !site.drawings.is_empty() {
        return None;
    }
    let held = site.held.iter().copied().collect();
    first_text(fragment, &held, Location::DETACHED)
}

/// The box of a dynamic element in a live presentation, which pointer input
/// is found by: [`area`], with a slider's track at its foot, whose height
/// comes with it, 0 for an element without one.
pub fn live_area(fragment: &Fragment, site: &Site) -> Option<(Rect, Abs)> {
    let mut rect = area(fragment, site)?;
    let track = text(fragment, site)
        .and_then(|(size, ..)| scale(fragment, rect, size))
        .map_or(Abs::zero(), |scale| scale * (BELOW + THUMB));
    rect.size.height += track;
    Some((rect, track))
}

/// The length that a track's proportions are of, below a slider's box: the
/// font size, or less where the next line leaves less room. `None` where it
/// leaves none.
fn scale(fragment: &Fragment, rect: Rect, size: Abs) -> Option<Abs> {
    let mut top = None;
    next_top(fragment, rect, Point::default(), &mut top);
    let foot = rect.origin.y + rect.size.height;
    let room = top.map_or(size, |top: Abs| (top - foot) * (1.0 / (BELOW + THUMB)));
    let scale = room.min(size);
    (scale > Abs::zero()).then_some(scale)
}

/// The top of what stands first below a box, across its width.
fn next_top(fragment: &Fragment, rect: Rect, offset: Point, top: &mut Option<Abs>) {
    let (left, foot) = (rect.origin.x, rect.origin.y + rect.size.height);
    for (pos, item) in &fragment.items {
        let at = Point::new(offset.x + pos.x, offset.y + pos.y);
        // Where it stands on the page, its width and how high it rises.
        let (width, rise) = match item {
            FragmentItem::Group(inner) => {
                next_top(inner, rect, at, top);
                continue;
            }
            FragmentItem::Text(run) => (advance(run, 0..run.glyphs.len()), run.size * CAPITALS),
            FragmentItem::Image(image) => (image.size.width, Abs::zero()),
            _ => continue,
        };
        let across = at.x < left + rect.size.width && at.x + width > left;
        if across && at.y > foot {
            let this = at.y - rise;
            *top = Some(top.map_or(this, |top| top.min(this)));
        }
    }
}

/// A page with a slider's track drawn on it for a view. `laid_out` is the page
/// as laid out, whose boxes are those that presses reach, and `painted` what
/// is painted of it so far, whose text gives the track its colour. `None` for
/// an element without a track, or one the page does not show.
pub(super) fn draw(
    laid_out: &Fragment,
    painted: &Fragment,
    site: &Site,
    view: &View,
) -> Option<Fragment> {
    let at = site.track.as_ref()?.at(view)?;
    let rect = area(laid_out, site)?;
    let (size, ..) = text(laid_out, site)?;
    let size = scale(laid_out, rect, size)?;
    let (_, fill, source) = text(painted, site)?;
    let Paint::Solid(color) = &fill;
    // Rounded, for a colour that is not opaque itself.
    let alpha = (u16::from(color.a) * u16::from(FAINT) + 127) / 255;
    let faint = Color::rgba(color.r, color.g, color.b, alpha as u8);
    let (width, radius) = (rect.size.width, size * THUMB);

    let mut line = Path::new();
    line.move_to(Point::zero());
    line.line_to(Point::new(width, Abs::zero()));
    let mut stroke = Stroke::solid(faint, size * LINE);
    stroke.cap = LineCap::Round;

    let mut track =
        Fragment::new(Size::new(width, radius * 2.0)).with_location(site.element.location);
    let line = FragmentItem::shape(Shape::stroked(line, stroke), source);
    track.push(Point::new(Abs::zero(), radius), line);
    let thumb = FragmentItem::shape(Shape::filled(circle(radius), fill), source);
    track.push(Point::new(width * at, radius), thumb);

    let top = rect.origin.y + rect.size.height + size * BELOW - radius;
    let mut out = painted.clone();
    out.push_fragment(Point::new(rect.origin.x, top), track);
    Some(out)
}

/// A circle around the origin, as four cubic arcs.
fn circle(r: Abs) -> Path {
    // The control distance of a quarter circle by four cubics.
    let k = r * 0.552_284_749_830_793_4;
    let o = Abs::zero();
    let mut path = Path::new();
    path.move_to(Point::new(r, o));
    path.cubic_to(Point::new(r, k), Point::new(k, r), Point::new(o, r));
    path.cubic_to(Point::new(-k, r), Point::new(-r, k), Point::new(-r, o));
    path.cubic_to(Point::new(-r, -k), Point::new(-k, -r), Point::new(o, -r));
    path.cubic_to(Point::new(k, -r), Point::new(r, -k), Point::new(r, o));
    path.close_path();
    path
}
