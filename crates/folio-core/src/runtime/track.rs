//! The tracks of sliders in a live presentation (SPEC §10.6, §13.5,
//! D-2027-1): under its caption, each input that moves along a range shows
//! a rail as wide as its reserved box, which is what the pointer drags it
//! along, filled up to a thumb at its value.
//!
//! A track is drawn after layout, on the finished page, in the colour and
//! size of the caption: it moves nothing on the slide, and static targets,
//! which show the caption alone, know nothing of it. It is a group of the
//! element's own location at the end of the page's items, so that
//! [`super::area`] counts it as part of the element, steps bring it in with
//! the element, and painting the slide for new values draws it again.

use folio_component::{
    Abs, Color, Fragment, FragmentItem, GlyphRun, Location, Paint, Path, Point, QualifiedName,
    Rect, Role, RuntimeSignature, Shape, Size, SourceRef, Value, ValueKind, View, published_value,
};

use super::sites::{Site, area, own_run};
use crate::db::{Build, Db, component_host};

/// How far below the box of the caption the rail's middle is, the rail's
/// thickness, the thumb's radius and the height the track adds to the
/// element's box, in the caption's font size.
const MIDDLE: f64 = 0.2;
const RAIL: f64 = 0.1;
const THUMB: f64 = 0.2;
const HEIGHT: f64 = 0.42;

/// The opacity of the rail beyond the thumb, of 255.
const REST: u32 = 77;

/// The value that an input shows on a track.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tracked {
    /// The name it is published by.
    name: folio_component::Name,
    /// The least and greatest values, at the rail's ends.
    range: (f64, f64),
    /// The value it starts at.
    default: f64,
}

impl Tracked {
    /// What an input's signature shows on a track: the number of one whose
    /// role is a slider's. A stepper is stepped, not dragged, so it has none.
    pub(super) fn of(signature: &RuntimeSignature) -> Option<Self> {
        let value = signature.values.first()?;
        let (min, max) = value.range?;
        let drawn = signature.accessible_role() == Role::Slider
            && matches!(value.kind, ValueKind::Number)
            && min < max
            && min.is_finite()
            && max.is_finite();
        drawn.then(|| Self {
            name: value.name.clone(),
            range: (min, max),
            default: number(&value.default).unwrap_or(min),
        })
    }

    /// Where along the rail a value is, from 0 to 1. Each end is divided by
    /// itself, so that a range wider than the floats stays finite.
    fn along(&self, value: f64) -> f64 {
        let (min, max) = self.range;
        let (value, half) = (value.clamp(min, max) / 2.0, max / 2.0 - min / 2.0);
        ((value - min / 2.0) / half).clamp(0.0, 1.0)
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(i) => Some(*i as f64),
        Value::Number(n) => Some(n.get()),
        _ => None,
    }
}

/// The sliders on a slide of a build, whose tracks [`draw_tracks`] draws.
/// `slide` counts from 0. Found without a walk of the document where it has
/// no inputs.
pub fn track_sites(db: &dyn Db, build: Build<'_>, slide: usize) -> Vec<Site> {
    if holds_inputs(db, build) != Some(true) {
        return Vec::new();
    }
    let mut sites = super::sites(db, build);
    sites.retain(|site| site.slide == slide && site.track.is_some());
    sites
}

fn holds_inputs(db: &dyn Db, build: Build<'_>) -> Option<bool> {
    let project = build.project(db);
    let (variant, version) = (build.variant(db).clone(), build.version(db).clone());
    let uses = crate::model::uses(db, project, variant, version).as_ref()?;
    let host = component_host(db, project).as_ref()?;
    let is_input = |name: &QualifiedName| {
        host.components()
            .find(|c| Some(&c.manifest.namespace()) == name.namespace.as_ref())
            .and_then(|c| c.runtime_decl(name.name.as_str()))
            .is_some_and(|decl| decl.input)
    };
    Some(uses.names.iter().any(is_input))
}

/// Draws the tracks of sliders on a page of a step of their slide, at the
/// values they start with.
pub fn draw_tracks(sites: &[Site], page: &mut Fragment) {
    for site in sites {
        let laid = area(page, site);
        draw(page, site, laid, None);
    }
}

/// Draws the tracks of the sliders among `views` again on a page painted
/// for the views, at their values. `laid` is the page as layout set it,
/// where their boxes are read: a value narrower than the one laid out does
/// not make the track shorter.
pub(super) fn redraw(page: &mut Fragment, laid: &Fragment, views: &[(&Site, &View)]) {
    for (site, view) in views.iter().filter(|(site, _)| site.track.is_some()) {
        let mut plain = laid.clone();
        remove(&mut plain, site.element.location);
        remove(page, site.element.location);
        draw(page, site, area(&plain, site), Some(view));
    }
}

/// Takes a slider's track off a page.
fn remove(page: &mut Fragment, location: Location) {
    page.items.retain(|(_, item)| {
        let FragmentItem::Group(group) = item else {
            return true;
        };
        let shape = |(_, item): &(Point, FragmentItem)| matches!(item, FragmentItem::Shape { .. });
        group.location() != location || group.items.is_empty() || !group.items.iter().all(shape)
    });
}

/// Draws a slider's track under its box `laid`, at a view's value or its
/// default, where the page shows its caption.
fn draw(page: &mut Fragment, site: &Site, laid: Option<Rect>, view: Option<&View>) {
    let (Some(track), Some(laid)) = (&site.track, laid) else {
        return;
    };
    let Some(run) = own_run(page, site) else {
        return;
    };
    let value = view
        .and_then(|view| published_value(&view.values, track.name.as_str()))
        .and_then(number)
        .unwrap_or(track.default);
    let group =
        drawn(run, laid.size.width, track.along(value)).with_location(site.element.location);
    let at = Point::new(laid.origin.x, laid.origin.y + laid.size.height);
    page.push_fragment(at, group);
}

/// A track `width` wide with its thumb at `along`, in the look of the
/// caption's text. The thumb's middle is where the pointer put it, so at an
/// end half of it stands past the rail.
fn drawn(run: &GlyphRun, width: Abs, along: f64) -> Fragment {
    let em = run.size;
    let (rail, thumb, middle) = (em * RAIL, em * THUMB, em * MIDDLE);
    let Paint::Solid(color) = run.fill;
    let alpha = u8::try_from(u32::from(color.a) * REST / 255).unwrap_or(u8::MAX);
    let rest = Color::rgba(color.r, color.g, color.b, alpha);
    let to = width * along;
    let mut group = Fragment::new(Size::new(width, em * HEIGHT));
    let mut push = |x: Abs, y: Abs, path: Path, color: Color| {
        let shape = Shape::filled(path, color);
        let item = FragmentItem::shape(shape, SourceRef::DETACHED);
        group.push(Point::new(x, y), item);
    };
    let top = middle - rail / 2.0;
    push(Abs::zero(), top, bar(width, rail), rest);
    push(Abs::zero(), top, bar(to, rail), color);
    let thumb = thumb * 2.0;
    push(
        to - thumb / 2.0,
        middle - thumb / 2.0,
        bar(thumb, thumb),
        color,
    );
    group
}

/// A rectangle whose ends are half circles; a circle where it is a square.
fn bar(width: Abs, height: Abs) -> Path {
    /// The handle of a cubic segment of a quarter circle, of its radius.
    const KAPPA: f64 = 0.552_284_749_830_793_4;
    let r = (height / 2.0).min(width / 2.0);
    let k = r * (1.0 - KAPPA);
    let zero = Abs::zero();
    let p = Point::new;
    let mut path = Path::new();
    path.move_to(p(r, zero));
    path.line_to(p(width - r, zero));
    path.cubic_to(p(width - k, zero), p(width, k), p(width, r));
    path.line_to(p(width, height - r));
    path.cubic_to(
        p(width, height - k),
        p(width - k, height),
        p(width - r, height),
    );
    path.line_to(p(r, height));
    path.cubic_to(p(k, height), p(zero, height - k), p(zero, height - r));
    path.line_to(p(zero, r));
    path.cubic_to(p(zero, k), p(k, zero), p(r, zero));
    path.close_path();
    path
}
