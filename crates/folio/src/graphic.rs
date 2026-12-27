//! Graphic editing in an editor (SPEC §9.6, §12.4, #156): a drawing read
//! as parts that a pointer selects and drags.
//!
//! [`graphic`] reads the `#draw` written around a byte of a content file,
//! as a build lays it out: where it stands on its page, how its own
//! coordinates map to the page (its origin and unit), the grid drags snap
//! to, and its **parts**: each primitive with its element, classes and
//! label, the bytes of its call, its outline on the page for hit-testing,
//! its label's box, the points its call writes (with their bytes, their
//! coordinates and where they stand on the page) and the rules of the
//! project's stylesheets that style it, as [`crate::explain`] finds them.
//!
//! An editor writes drags with `folio-edit`'s graphic operations: a point
//! or an arrow end dragged is [`folio_edit::graphic`]'s `graphic_set_point`
//! of new coordinates, a primitive dragged whole `graphic_move`. A label
//! dragged along its line is a `label-position` override
//! ([`label_position`]), written as [`crate::style_edit::format_element`]
//! writes one: on the call in local mode, as an id rule of the overrides
//! sheet in strict mode (SPEC §5.4, §5.5).
//!
//! The grid drags snap to is the snapping grid of the innermost
//! component element around the drawing whose editor affordances declare
//! one (SPEC §3.2, `SnapGrid`), in the drawing's units; elsewhere a tenth
//! of a unit (D-156-1).

use std::ops::Range;

use ecow::EcoString;
use folio_component::{Abs, Location, Point, Rect, Target};
use folio_core::eval::{Content, Element, Node, Value};
use folio_core::layout::resolved::{ResolvedDrawing, ResolvedGeometry, ResolvedKind};
use folio_core::style::Origin;
use folio_edit::graphic::{OwnPoints, PrimitiveSource, primitive};

use crate::style_edit::{StyleChange, StyleEditError, format_element};
use crate::{Failed, Name, World};

/// The grid drags snap to where no component declares one, in units of a
/// drawing: a tenth of a unit (D-156-1).
pub const DEFAULT_GRID: f64 = 0.1;

/// A drawing as an editor edits it (see the module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct Graphic {
    /// The drawing's location in the build.
    pub location: Location,
    /// The content file it is written in.
    pub path: EcoString,
    /// The bytes of its `#draw` call.
    pub call: Range<usize>,
    /// The page it stands on, from 0.
    pub page: usize,
    /// Its box on that page.
    pub frame: Rect,
    /// Where its point `(0, 0)` stands on the page.
    pub origin: Point,
    /// How long one of its units is along `x` and `y`, in points; `y`
    /// grows upwards, so a point `(x, y)` stands at `origin + (x · unit[0],
    /// −y · unit[1])`.
    pub unit: [f64; 2],
    /// The grid drags snap to, in its units, along `x` and `y`.
    pub grid: [f64; 2],
    /// Its primitives, in document order.
    pub parts: Vec<Part>,
    /// Whether it takes new parts: its call is written once, not in a
    /// function, loop or `#let` (`folio_edit::graphic::repeats`), whose
    /// every drawing would take them.
    pub extendable: bool,
    /// Its own centre (SPEC §7.1), or the middle of its box where its call
    /// gives none.
    pub center: OwnPoint,
    /// Its own baseline, at the left of its box, or its foot where its call
    /// gives none.
    pub baseline: OwnPoint,
}

/// A point of a drawing's own: its centre, or where its baseline starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OwnPoint {
    /// Its coordinates in the drawing's units.
    pub at: [f64; 2],
    /// Where it stands on the page.
    pub page: Point,
    /// Whether the drawing's call gives it.
    pub written: bool,
    /// Whether a drag can write it: the drawing's call makes it alone, and
    /// gives the point as a literal or not at all.
    pub draggable: bool,
}

impl Graphic {
    /// Where a point of the drawing's coordinates stands on the page.
    pub fn to_page(&self, [x, y]: [f64; 2]) -> Point {
        Point::new(
            self.origin.x + Abs::pt(x * self.unit[0]),
            self.origin.y - Abs::pt(y * self.unit[1]),
        )
    }

    /// The drawing's coordinates of a point on the page.
    pub fn from_page(&self, point: Point) -> [f64; 2] {
        [
            (point.x - self.origin.x).to_pt() / self.unit[0],
            (self.origin.y - point.y).to_pt() / self.unit[1],
        ]
    }

    /// A point of the drawing's coordinates snapped to its grid, a point
    /// halfway to the line further from zero, and rounded to the four
    /// decimal places an edit writes.
    pub fn snap(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let snap = |v: f64, d: f64| {
            let v = if d > 0.0 { (v / d).round() * d } else { v };
            (v * 10_000.0).round() / 10_000.0
        };
        [snap(x, self.grid[0]), snap(y, self.grid[1])]
    }

    /// The part a pointer at `point` on the page selects: of the parts
    /// whose outline passes within `tolerance` points of it, or whose
    /// label's box or closed outline holds it, the last drawn.
    pub fn part_at(&self, point: Point, tolerance: f64) -> Option<usize> {
        self.parts
            .iter()
            .enumerate()
            .rev()
            .find(|(_, part)| part.hit(point, tolerance))
            .map(|(i, _)| i)
    }
}

/// A primitive of a drawing (see the module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its element: `arrow`, `shape`, ...
    pub element: EcoString,
    /// Its classes.
    pub classes: Vec<EcoString>,
    /// Its label, if it has one.
    pub label: Option<EcoString>,
    /// Its location in the build, which [`crate::explain`] and the
    /// inspector take.
    pub location: Location,
    /// The bytes of its call in [`Graphic::path`], where it is written
    /// there; `None` for a primitive made elsewhere (a function in another
    /// file).
    pub call: Option<Range<usize>>,
    /// For a shape, its geometry: `rect`, `circle`, ...
    pub geometry: Option<EcoString>,
    /// Its outline on the page: the points of its line or its shape's
    /// boundary.
    pub outline: Vec<Point>,
    /// Whether the outline closes.
    pub closed: bool,
    /// Its label's box on the page.
    pub label_box: Option<Rect>,
    /// The points its call writes, in the order it draws them.
    pub points: Vec<PartPoint>,
    /// Whether every point is a literal, so that it can be dragged whole,
    /// and no other instance shares its call (a loop's).
    pub movable: bool,
    /// Whether it can be deleted: `Transaction::graphic_delete` would take
    /// it away (`folio_edit::graphic::deleted_range`): its call is written
    /// once in the drawing's own body, and another part is written there.
    pub deletable: bool,
    /// The rules of the project's stylesheets that style it, as the
    /// cascade ranks them, highest first: the rule an inspector shows.
    pub rules: Vec<PartRule>,
}

impl Part {
    /// Whether a pointer at `point` selects it.
    fn hit(&self, point: Point, tolerance: f64) -> bool {
        let holds = |r: &Rect| {
            let (x, y) = (point.x.to_pt(), point.y.to_pt());
            let (left, top) = (r.origin.x.to_pt(), r.origin.y.to_pt());
            x >= left - tolerance
                && x <= left + r.size.width.to_pt() + tolerance
                && y >= top - tolerance
                && y <= top + r.size.height.to_pt() + tolerance
        };
        if self.label_box.as_ref().is_some_and(holds) {
            return true;
        }
        if self.outline.len() == 1 {
            return distance(point, self.outline[0], self.outline[0]) <= tolerance;
        }
        let near =
            segments(&self.outline, self.closed).any(|(a, b)| distance(point, a, b) <= tolerance);
        near || (self.closed && inside(point, &self.outline))
    }
}

/// A point a primitive's call writes.
#[derive(Debug, Clone, PartialEq)]
pub struct PartPoint {
    /// Its coordinates in the drawing's units.
    pub at: [f64; 2],
    /// Where it stands on the page.
    pub page: Point,
    /// Its bytes in [`Graphic::path`].
    pub range: Range<usize>,
    /// Whether a drag can write it: a literal of two numbers in a call
    /// that makes this instance alone.
    pub draggable: bool,
}

/// A rule that styles a part.
#[derive(Debug, Clone, PartialEq)]
pub struct PartRule {
    /// Its selector as written: `arrow.force`.
    pub selector: EcoString,
    /// The stylesheet it is in, and the bytes of its selector there.
    pub place: Option<(EcoString, Range<usize>)>,
    /// The properties it sets on the part.
    pub properties: Vec<EcoString>,
}

/// The distance in points from `p` to the segment from `a` to `b`.
fn distance(p: Point, a: Point, b: Point) -> f64 {
    let (px, py) = (p.x.to_pt(), p.y.to_pt());
    let (ax, ay) = (a.x.to_pt(), a.y.to_pt());
    let (dx, dy) = (b.x.to_pt() - ax, b.y.to_pt() - ay);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (cx, cy) = (ax + t * dx - px, ay + t * dy - py);
    (cx * cx + cy * cy).sqrt()
}

/// The segments of an outline.
fn segments(outline: &[Point], closed: bool) -> impl Iterator<Item = (Point, Point)> + '_ {
    let close = (closed && outline.len() > 2).then(|| (outline[outline.len() - 1], outline[0]));
    outline.windows(2).map(|w| (w[0], w[1])).chain(close)
}

/// Whether a closed outline holds `p`, by the even-odd rule.
fn inside(p: Point, outline: &[Point]) -> bool {
    let (x, y) = (p.x.to_pt(), p.y.to_pt());
    let mut odd = false;
    for (a, b) in segments(outline, true) {
        let (ax, ay, bx, by) = (a.x.to_pt(), a.y.to_pt(), b.x.to_pt(), b.y.to_pt());
        if (ay > y) != (by > y) && x < ax + (y - ay) / (by - ay) * (bx - ax) {
            odd = !odd;
        }
    }
    odd
}

/// The points of an ellipse's outline, 32 around it.
fn ellipse(centre: Point, rx: Abs, ry: Abs) -> Vec<Point> {
    (0..32)
        .map(|i| {
            let angle = core::f64::consts::TAU * i as f64 / 32.0;
            Point::new(
                centre.x + rx * libm::cos(angle),
                centre.y + ry * libm::sin(angle),
            )
        })
        .collect()
}

/// A smooth path through `points` (`folio_draw::smooth`, as layout draws
/// it) flattened into a polyline of 16 points a segment: the line a label
/// is placed along.
fn curve(points: &[Point], closed: bool) -> Vec<Point> {
    use folio_draw::{PathEl, Point as P};
    let at = |p: P| Point::new(Abs::pt(p.x), Abs::pt(p.y));
    let path = folio_draw::smooth(
        &points
            .iter()
            .map(|p| P::new(p.x.to_pt(), p.y.to_pt()))
            .collect::<Vec<_>>(),
        closed,
    );
    let mut out: Vec<Point> = Vec::new();
    let mut last = P::ZERO;
    let mut start = P::ZERO;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                out.push(at(p));
                (last, start) = (p, p);
            }
            PathEl::LineTo(p) => {
                out.push(at(p));
                last = p;
            }
            PathEl::QuadTo(c, p) => {
                for i in 1..=16 {
                    let t = f64::from(i) / 16.0;
                    let u = 1.0 - t;
                    let q = P::new(
                        u * u * last.x + 2.0 * u * t * c.x + t * t * p.x,
                        u * u * last.y + 2.0 * u * t * c.y + t * t * p.y,
                    );
                    out.push(at(q));
                }
                last = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                for i in 1..=16 {
                    let t = f64::from(i) / 16.0;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    let q = P::new(
                        a * last.x + b * c1.x + c * c2.x + d * p.x,
                        a * last.y + b * c1.y + c * c2.y + d * p.y,
                    );
                    out.push(at(q));
                }
                last = p;
            }
            // The outline's own closing segment (`closed`) draws it.
            PathEl::ClosePath => last = start,
        }
    }
    out
}

/// A part's outline in the drawing's box, and whether it closes.
fn outline(kind: &ResolvedKind) -> (Vec<Point>, bool) {
    match kind {
        ResolvedKind::Shape { geometry } => match geometry {
            ResolvedGeometry::Rect(a, b) => (
                vec![*a, Point::new(b.x, a.y), *b, Point::new(a.x, b.y)],
                true,
            ),
            ResolvedGeometry::Circle(c, r) => (ellipse(*c, *r, *r), true),
            ResolvedGeometry::Ellipse(c, rx, ry) => (ellipse(*c, *rx, *ry), true),
            ResolvedGeometry::Polygon(points) => (points.to_vec(), true),
            ResolvedGeometry::Polyline(points) => (points.to_vec(), false),
        },
        ResolvedKind::Path {
            points,
            closed,
            smooth: true,
        } => (curve(points, *closed), *closed),
        ResolvedKind::Path { points, closed, .. } => (points.to_vec(), *closed),
        ResolvedKind::Arrow { points } => (points.to_vec(), false),
        ResolvedKind::Label { at } => (vec![*at], false),
        ResolvedKind::Axis { from, to, .. } => (vec![*from, *to], false),
        ResolvedKind::GridPaper { from: a, to: b } => (
            vec![*a, Point::new(b.x, a.y), *b, Point::new(a.x, b.y)],
            true,
        ),
    }
}

/// An element with the elements around it, outermost first.
struct Found<'a> {
    element: &'a Element,
    around: Vec<&'a Element>,
}

/// Every `draw` element of a document tree, with the elements around it.
fn drawings<'a>(element: &'a Element, around: &mut Vec<&'a Element>, out: &mut Vec<Found<'a>>) {
    if element.name.namespace.is_none() && element.name.name.as_str() == "draw" {
        out.push(Found {
            element,
            around: around.clone(),
        });
    }
    around.push(element);
    for (_, value) in element.fields.iter() {
        in_value(value, around, out);
    }
    around.pop();
}

fn in_value<'a>(value: &'a Value, around: &mut Vec<&'a Element>, out: &mut Vec<Found<'a>>) {
    fn in_content<'a>(
        content: &'a Content,
        around: &mut Vec<&'a Element>,
        out: &mut Vec<Found<'a>>,
    ) {
        for node in content.nodes() {
            match node {
                Node::Element(child) => drawings(child, around, out),
                Node::Slot(slot) => in_content(&slot.body, around, out),
                _ => {}
            }
        }
    }
    match value {
        Value::Content(content) => in_content(content, around, out),
        Value::Array(items) => items.iter().for_each(|v| in_value(v, around, out)),
        Value::Dict(dict) => dict.iter().for_each(|(_, v)| in_value(v, around, out)),
        _ => {}
    }
}

/// The classes an element's `class` field holds.
fn classes(element: &Element) -> Vec<EcoString> {
    match element.fields.get("class") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        Some(Value::Str(s)) => s.split_whitespace().map(Into::into).collect(),
        _ => Vec::new(),
    }
}

/// Every element under `element`, itself included, through the same
/// values the walk of drawings reads.
fn primitives(element: &Element) -> Vec<&Element> {
    fn walk<'a>(element: &'a Element, out: &mut Vec<&'a Element>) {
        out.push(element);
        for (_, value) in element.fields.iter() {
            visit(value, out);
        }
    }
    fn in_content<'a>(content: &'a Content, out: &mut Vec<&'a Element>) {
        for node in content.nodes() {
            match node {
                Node::Element(child) => walk(child, out),
                Node::Slot(slot) => in_content(&slot.body, out),
                _ => {}
            }
        }
    }
    fn visit<'a>(value: &'a Value, out: &mut Vec<&'a Element>) {
        match value {
            Value::Content(c) => in_content(c, out),
            Value::Array(items) => items.iter().for_each(|v| visit(v, out)),
            Value::Dict(dict) => dict.iter().for_each(|(_, v)| visit(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(element, &mut out);
    out
}

/// The grid of the innermost component element around a drawing that
/// declares one, in points.
fn component_grid(world: &World, around: &[&Element]) -> Option<(f64, f64)> {
    let host = folio_core::db::component_host(world.db(), world.project()).as_ref()?;
    around.iter().rev().find_map(|element| {
        let namespace = element.name.namespace.as_ref()?;
        let component = host
            .components()
            .find(|c| c.manifest.namespace() == *namespace)?;
        let grid = component.affordances(element.name.name.as_str())?.grid?;
        grid.is_valid().then(|| (grid.x.to_pt(), grid.y.to_pt()))
    })
}

/// The box a drawing at `location` is drawn in on a page, and its
/// baseline from its top: the innermost group of that location (its block
/// is a group of it too, as wide as its line), or an object box.
fn object_box(
    fragment: &folio_component::Fragment,
    at: Point,
    location: Location,
) -> Option<(Rect, Abs)> {
    use folio_component::FragmentItem;
    for (pos, item) in &fragment.items {
        let origin = at + *pos;
        match item {
            FragmentItem::Object(object) if object.location == location => {
                return Some((Rect::new(origin, object.size), object.baseline));
            }
            FragmentItem::Group(group) => {
                if let Some(found) = object_box(group, origin, location) {
                    return Some(found);
                }
                let own = Location {
                    source: group.source,
                    instance: group.instance,
                };
                if own == location {
                    // What a drawing draws stands above its baseline, the
                    // bottom of its box.
                    return Some((Rect::new(origin, group.size), group.size.height));
                }
            }
            _ => {}
        }
    }
    None
}

/// The rules of the project's own stylesheets that set properties of the
/// element at `location`, as the cascade ranks them, highest first: by
/// origin, specificity, then the later in its sheet (SPEC §5.1).
fn part_rules(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
    location: Location,
) -> Result<Vec<PartRule>, Failed> {
    let Some(explanation) =
        crate::explain::explain_versioned(world, target, variant, version, location)?
    else {
        return Ok(Vec::new());
    };
    let own = |origin: Origin| {
        !matches!(
            origin,
            Origin::Default | Origin::Base | Origin::ComponentDefault
        )
    };
    let snapshot = world.snapshot();
    let packaged = crate::style_edit::package_sheets(world);
    // Each rule once, with the properties it sets that apply.
    let mut rules: Vec<(
        Origin,
        folio_core::style::Specificity,
        folio_syntax::Span,
        PartRule,
    )> = Vec::new();
    // Each property's declarations as the cascade ranks them, highest
    // first, by rule.
    let mut ranked: Vec<Vec<usize>> = Vec::new();
    for entry in &explanation.entries {
        let mut order: Vec<usize> = Vec::new();
        let name: EcoString = explanation
            .properties
            .get(entry.property)
            .name
            .to_string()
            .into();
        for decl in entry.declaration.iter().chain(&entry.overridden) {
            let (Some(selector), Some(specificity)) = (decl.selector, decl.specificity) else {
                continue;
            };
            if !own(decl.origin) || !decl.fits {
                continue;
            }
            if let Some(at) = rules.iter().position(|(.., span, _)| *span == selector) {
                let rule = &mut rules[at].3;
                if !rule.properties.contains(&name) {
                    rule.properties.push(name.clone());
                }
                if !order.contains(&at) {
                    order.push(at);
                }
                continue;
            }
            let place = crate::diag::locate(&snapshot, selector.into())
                .map(|l| (EcoString::from(l.path.as_str()), l.bytes));
            // An optional stylesheet of a package, which the project
            // cannot change.
            if let Some((path, _)) = &place
                && packaged.iter().any(|(sheet, _)| sheet == path)
            {
                continue;
            }
            let text = place.as_ref().and_then(|(path, bytes)| {
                world
                    .source(path)
                    .and_then(|s| s.text().get(bytes.clone()).map(EcoString::from))
            });
            let selector_text = decl.selector_text.clone().or(text).unwrap_or_default();
            rules.push((
                decl.origin,
                specificity,
                selector,
                PartRule {
                    selector: selector_text,
                    place,
                    properties: vec![name.clone()],
                },
            ));
            order.push(rules.len() - 1);
        }
        ranked.push(order);
    }
    // A rule comes before every rule a property ranks below it; between
    // rules no property ranks against each other, by origin, specificity
    // and place in their file. Files have no order of their own, so the
    // cascade's ranks decide where they can.
    let below: Vec<Vec<usize>> = (0..rules.len())
        .map(|i| {
            let mut below = Vec::new();
            for order in &ranked {
                if let Some(at) = order.iter().position(|&r| r == i) {
                    below.extend(order[at + 1..].iter().copied().filter(|r| *r != i));
                }
            }
            below
        })
        .collect();
    let start = |r: &PartRule| r.place.as_ref().map(|(_, bytes)| bytes.start);
    let key = |i: usize| (rules[i].0, rules[i].1, start(&rules[i].3));
    let mut placed = vec![false; rules.len()];
    let mut out = Vec::with_capacity(rules.len());
    while out.len() < rules.len() {
        let free = |i: usize| {
            !placed[i] && !(0..rules.len()).any(|j| !placed[j] && j != i && below[j].contains(&i))
        };
        // Ranks that contradict each other cannot happen in one cascade;
        // should they, the best by the fallback order goes first.
        let next = (0..rules.len())
            .filter(|&i| free(i))
            .max_by(|&a, &b| key(a).cmp(&key(b)))
            .or_else(|| {
                (0..rules.len())
                    .filter(|&i| !placed[i])
                    .max_by(|&a, &b| key(a).cmp(&key(b)))
            })
            .expect("a rule is left");
        placed[next] = true;
        out.push(next);
    }
    let mut rules: Vec<Option<PartRule>> = rules.into_iter().map(|(.., r)| Some(r)).collect();
    Ok(out.into_iter().filter_map(|i| rules[i].take()).collect())
}

/// The drawing written around byte `byte` of the content file at `path`,
/// as the build of `target` and `variant` lays it out (see the module
/// docs). `None` where no drawing of the build is written there, or it
/// stands on no page. Fails when an edit to the world cancels it, or a
/// query panics in a long-lived world ([`Failed`]).
pub fn graphic(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    byte: usize,
) -> Result<Option<Graphic>, Failed> {
    graphic_versioned(world, target, variant, None, path, byte)
}

/// The drawing written around byte `byte` of `path`, as [`graphic`] reads
/// it, in a shuffled version (SPEC §6.2): placed on that
/// version's pages, where shuffling may have moved it, its parts' rules
/// read in that version's build. Without a version it is [`graphic`].
pub fn graphic_versioned(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
    path: &str,
    byte: usize,
) -> Result<Option<Graphic>, Failed> {
    let Some(source) = world.source(path) else {
        return Ok(None);
    };
    let Some(document) = crate::document_versioned(world, variant, version)? else {
        return Ok(None);
    };
    let mut found = Vec::new();
    drawings(&document.root, &mut Vec::new(), &mut found);
    let range_of = |span: folio_syntax::Span| {
        (span.id() == Some(source.id()))
            .then(|| source.find(span).map(|n| n.range()))
            .flatten()
    };
    let Some((found, call)) = found
        .into_iter()
        .filter_map(|f| {
            let range = range_of(f.element.span)?;
            (range.start <= byte && byte <= range.end).then_some((f, range))
        })
        .min_by_key(|(_, range)| range.len())
    else {
        return Ok(None);
    };
    let location = found.element.location;
    let Some((resolved, pages)) = crate::stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        let resolved = folio_core::layout::placed_drawing(db, build, location).cloned()?;
        let pages = folio_core::layout::pages(db, build).clone()?;
        Some((resolved, pages))
    })?
    else {
        return Ok(None);
    };
    let Some((page, frame, baseline)) = pages.pages.iter().enumerate().find_map(|(i, p)| {
        object_box(&p.fragment, Point::zero(), location).map(|(r, b)| (i, r, b))
    }) else {
        return Ok(None);
    };
    let ResolvedDrawing { offset, unit, .. } = &*resolved;
    // The drawing's geometry is measured from the start of its baseline.
    let base = Point::new(frame.origin.x, frame.origin.y + baseline);
    let origin = base + *offset;
    let unit = [unit[0].get(), unit[1].get()];
    let grid = match component_grid(world, &found.around) {
        Some((x, y)) => [x / unit[0], y / unit[1]],
        None => [DEFAULT_GRID, DEFAULT_GRID],
    };
    let extendable = !folio_edit::graphic::repeats(source.root(), call.clone());
    // Set below, once the drawing's coordinates are known.
    let unset = OwnPoint {
        at: [0.0; 2],
        page: origin,
        written: false,
        draggable: false,
    };
    let mut graphic = Graphic {
        location,
        path: path.into(),
        call,
        page,
        frame,
        origin,
        unit,
        grid,
        parts: Vec::new(),
        extendable,
        center: unset,
        baseline: unset,
    };
    let elements = primitives(found.element);
    // A call that makes more than one element (in a loop, or a function
    // called twice, in this drawing or another) cannot take a drag of one.
    let everything = primitives(&document.root);
    let shared = |span: folio_syntax::Span| {
        everything
            .iter()
            .filter(|e| e.span == span)
            .nth(1)
            .is_some()
    };
    // Nor does a drawing whose call makes another drawing too (a file
    // included twice): a new part would show in both.
    graphic.extendable &= !shared(found.element.span);
    let written =
        folio_edit::graphic::own_points(source.root(), source.text(), graphic.call.clone());
    own_points(&mut graphic, found.element, written);
    for item in &resolved.items {
        if item.hidden {
            continue;
        }
        let element = elements
            .iter()
            .find(|e| e.location == item.provenance.location);
        let (outline, closed) = outline(&item.kind);
        let outline = outline.into_iter().map(|p| base + p).collect();
        // Its own label, not an axis's tick numbers.
        let label_box = item
            .label
            .and_then(|l| resolved.labels.get(l))
            .map(|l| Rect::new(base + l.origin, l.size));
        let written: Option<PrimitiveSource> =
            range_of(item.provenance.span).and_then(|range| primitive(source.root(), range));
        let alone = !shared(item.provenance.span);
        let points = written
            .as_ref()
            .map(|w| {
                w.points
                    .iter()
                    .filter_map(|p| {
                        let at = p.value?;
                        Some(PartPoint {
                            at,
                            page: graphic.to_page(at),
                            range: p.range.clone(),
                            draggable: alone,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let rules = part_rules(world, target, variant, version, item.provenance.location)?;
        graphic.parts.push(Part {
            element: item.provenance.element.to_string().into(),
            classes: element
                .map(|e| classes(e))
                .unwrap_or_else(|| item.provenance.classes.iter().cloned().collect()),
            label: element.and_then(|e| e.label.clone()),
            location: item.provenance.location,
            call: written.as_ref().map(|w| w.call.clone()),
            geometry: written.as_ref().and_then(|w| w.geometry.clone()),
            outline,
            closed,
            label_box,
            movable: alone && written.as_ref().is_some_and(PrimitiveSource::movable),
            deletable: alone
                && written.as_ref().is_some_and(|w| {
                    folio_edit::graphic::deleted_range(source.root(), source.text(), w.call.clone())
                        .is_ok()
                }),
            points,
            rules,
        });
    }
    // The core's rule for the last part reads the source (a call or a
    // variable shown in the body); a drawing that draws one part only,
    // whatever its source shows, offers no deletion either.
    if graphic.parts.len() < 2 {
        for part in &mut graphic.parts {
            part.deletable = false;
        }
    }
    Ok(Some(graphic))
}

/// Sets the own centre and baseline of `graphic`, as its `element` gives
/// them and its call writes them.
fn own_points(graphic: &mut Graphic, element: &Element, written: OwnPoints) {
    let number = |v: &Value| match v {
        Value::Int(n) => Some(*n as f64),
        Value::Float(n) => Some(n.get()),
        _ => None,
    };
    let given = match element.field("center") {
        Some(Value::Array(xy)) => match xy.as_slice() {
            [x, y] => number(x).zip(number(y)),
            _ => None,
        },
        _ => None,
    };
    let frame = graphic.frame;
    let own = |at: [f64; 2], given: bool, literal: Option<bool>| OwnPoint {
        at,
        page: graphic.to_page(at),
        written: given,
        // One the drawing has and its call does not write comes from
        // elsewhere (`draw.with(..)`): a second would be an error.
        draggable: graphic.extendable && literal.unwrap_or(!given),
    };
    let middle = graphic.from_page(Point::new(
        frame.origin.x + frame.size.width / 2.0,
        frame.origin.y + frame.size.height / 2.0,
    ));
    let center = own(
        given.map_or(middle, |(x, y)| [x, y]),
        given.is_some(),
        written.center,
    );
    let [left, foot] = graphic.from_page(Point::new(
        frame.origin.x,
        frame.origin.y + frame.size.height,
    ));
    let given = element.field("baseline").and_then(number);
    let baseline = own(
        [left, given.unwrap_or(foot)],
        given.is_some(),
        written.baseline,
    );
    graphic.center = center;
    graphic.baseline = baseline;
}

/// Where a label dragged to `point` on the page stands along its part's
/// line, as `label-position` writes it: `start`, `middle` or `end` within
/// 3% of them, else a whole percentage of the line's length. `None` for a
/// part with no line (a shape's label stands beside its bounds; a free
/// label's point is dragged instead).
pub fn label_value(part: &Part, point: Point) -> Option<EcoString> {
    if !matches!(part.element.as_str(), "arrow" | "path" | "axis") || part.outline.len() < 2 {
        return None;
    }
    let lengths: Vec<f64> = segments(&part.outline, part.closed)
        .map(|(a, b)| distance(a, b, b))
        .collect();
    let total: f64 = lengths.iter().sum();
    if total <= 0.0 {
        return None;
    }
    // The nearest point of the line, and how far along it it lies.
    let mut best = (f64::INFINITY, 0.0);
    let mut walked = 0.0;
    for ((a, b), len) in segments(&part.outline, part.closed).zip(&lengths) {
        let d = distance(point, a, b);
        if d < best.0 {
            let along = project(point, a, b) * len;
            best = (d, walked + along);
        }
        walked += len;
    }
    let ratio = (best.1 / total).clamp(0.0, 1.0);
    Some(match ratio {
        r if r <= 0.03 => "start".into(),
        r if r >= 0.97 => "end".into(),
        r if (r - 0.5).abs() <= 0.03 => "middle".into(),
        r => ecow::eco_format!("{}%", (r * 100.0).round()),
    })
}

/// How far along the segment from `a` to `b` the nearest point to `p`
/// lies, from 0 to 1.
fn project(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = ((b.x - a.x).to_pt(), (b.y - a.y).to_pt());
    let len = dx * dx + dy * dy;
    if len <= 0.0 {
        return 0.0;
    }
    ((((p.x - a.x).to_pt()) * dx + ((p.y - a.y).to_pt()) * dy) / len).clamp(0.0, 1.0)
}

/// The change that sets the `label-position` of a graphic's part `part`
/// to where its label was dragged, `point` on the page ([`label_value`]),
/// as [`format_element`] makes it: a local override in local mode, an id
/// rule of the overrides sheet in strict mode. Refused for a part with no
/// line or no call in the drawing's file.
pub fn label_position(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    graphic: &Graphic,
    part: usize,
    point: Point,
) -> Result<StyleChange, StyleEditError> {
    let part = graphic.parts.get(part).ok_or(StyleEditError::NoElement)?;
    let call = part.call.clone().ok_or(StyleEditError::NoElement)?;
    let value = label_value(part, point).ok_or(StyleEditError::NoElement)?;
    format_element(
        world,
        target,
        variant,
        &graphic.path,
        call,
        "label-position",
        Some(&value),
    )
}
