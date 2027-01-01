//! Draws a scene as it is seen: its bodies from back to front, each without
//! what stands before it, its lines cut where something hides them, and its
//! labels.
//!
//! A drawing has the same primitives in the same places of the document
//! however it is turned, so that a live presentation can draw it again in the
//! room and the style of the one laid out ([`GraphicCx::view`]): a view
//! changes their geometry, which may be empty, their order and their tone.

use std::collections::{BTreeMap, BTreeSet};

use ecow::EcoVec;
use folio_component::{
    Graphic, GraphicCx, GraphicItem, Instance, LabelPiece, LabelText, Primitive, Value,
};

use crate::cover::{Cover, Front, Plane, ROUND, bounds, ring};
use crate::name;
use crate::scene::{Body, Form, Hidden, Line, Named, Scene, Text, point, scene};
use crate::space::{Eye, P2, P3, area, counterclockwise, hull, hull_of, middle, shared, without};
use crate::turn::{start, start_turn, turned, turns, views};

/// The bands of light on a sphere, and the strips of a round side.
const BANDS: usize = 18;
const STRIPS: usize = 72;

/// Where the layers of a drawing start in its order ([`GraphicItem::order`]):
/// bodies, the lines behind those that can be seen through, those bodies, the
/// lines in front, and the hidden parts of lines that are shown, with dots.
const BEHIND: f64 = 1e6;
const THROUGH: f64 = 2e6;
const LINES: f64 = 3e6;
const HIDDEN: f64 = 4e6;
const DOTS: f64 = 5e6;

/// The sine of the angle to the reader's line of sight, 6 degrees, within
/// which a line shows the sign for its direction.
const END_ON: f64 = 0.104_528_463_267_653_47;

/// Draws an instance of the drawing.
pub(crate) fn draw(instance: &Instance, cx: &mut dyn GraphicCx) -> Graphic {
    let mut out = Graphic::new();
    let scene = scene(instance, cx, &mut out);
    let reach = reach(&scene, cx);
    let center = match instance.field("center") {
        // The middle of the scene as it is laid out, at every time of an
        // animation, so that what stands still does as it is turned.
        None | Some(Value::None) => match cx.kept() {
            Some(&[x, y, z]) => P3::new(x, y, z),
            _ => reach.center,
        },
        Some(written) => point(written).unwrap_or_else(|| {
            out.problem(None, "`center` is a point in space, such as `(0, 0, 1)`");
            reach.center
        }),
    };
    if start(instance, "azimuth").is_none() {
        out.problem(None, "`azimuth` is an angle, such as `30deg`");
    }
    if start(instance, "elevation").is_none() {
        out.problem(None, "`elevation` is an angle from `-90deg` to `90deg`");
    }
    if let Err(problem) = views(instance, start_turn(instance)) {
        out.problem(None, problem);
    }
    let at_start = start_turn(instance);
    let turn = cx.view().and_then(turned).unwrap_or(at_start);
    let eye = Eye::new(turn, at_start, center);
    out.keep(&[center.x, center.y, center.z]);
    if turns(instance) {
        // The room it takes however it is turned, with a little for the
        // width of lines and the heads of arrows at its edge.
        let (mut across, mut up) = (0.0_f64, 0.0_f64);
        for (p, r) in &reach.points {
            let p = *p - center;
            across = across.max((p.x * p.x + p.y * p.y).sqrt() + r);
            up = up.max(p.length() + r);
        }
        let (across, up) = (across * 1.02, up * 1.02);
        let at = eye.middle();
        out.set_extent((at.x - across, at.y - up), (at.x + across, at.y + up));
    }
    let picture = Picture::new(&scene, eye, reach.size);
    picture.bodies(&mut out);
    let lines = picture.lines(&mut out);
    let dots = picture.dots(&mut out);
    picture.labels(&mut out, &lines, &dots);
    match instance.field("unit") {
        None | Some(Value::None) => {}
        Some(Value::Length(unit)) if unit.to_pt() > 0.0 => out.set_unit(*unit, *unit),
        _ => out.problem(None, "`unit` is a length above 0, such as `1cm`"),
    }
    out
}

/// How far a scene reaches.
struct Reach {
    points: Vec<(P3, f64)>,
    center: P3,
    /// The length across the box around it.
    size: f64,
}

/// Reads how far a scene reaches. What only some variants show does not move
/// its centre, unless they show all of it.
fn reach(scene: &Scene, cx: &dyn GraphicCx) -> Reach {
    let mut points: Vec<(usize, P3, f64)> = Vec::new();
    for body in &scene.bodies {
        points.extend(body.form.reach().iter().map(|(p, r)| (body.child, *p, *r)));
    }
    for line in &scene.lines {
        let rows = line.rows.iter().flatten();
        points.extend(rows.map(|p| (line.child, *p, 0.0)));
    }
    points.extend(scene.dots.iter().map(|dot| (dot.child, dot.at, 0.0)));
    let all = points.iter().all(|(child, ..)| cx.in_some_variants(*child));
    let (mut lo, mut hi) = (None::<P3>, None::<P3>);
    for (child, p, r) in &points {
        if all || !cx.in_some_variants(*child) {
            let least = |a: P3, b: P3| P3::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z));
            let most = |a: P3, b: P3| P3::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z));
            let r = P3::new(*r, *r, *r);
            lo = Some(lo.map_or(*p - r, |lo| least(lo, *p - r)));
            hi = Some(hi.map_or(*p + r, |hi| most(hi, *p + r)));
        }
    }
    let (lo, hi) = (lo.unwrap_or_default(), hi.unwrap_or_default());
    Reach {
        points: points.into_iter().map(|(_, p, r)| (p, r)).collect(),
        center: (lo + hi) * 0.5,
        size: (hi - lo).length().max(1e-300),
    }
}

/// A part of a body in one tone.
#[derive(Debug, Default, Clone)]
struct Part {
    pieces: Vec<Vec<P2>>,
    tone: f64,
}

/// A body as it is seen.
struct Seen<'a> {
    body: &'a Body,
    covers: Vec<Cover>,
    /// The points of the outlines of a flat one's covers.
    corners: Vec<Vec<P3>>,
    /// The plane of a flat one.
    plane: Option<Plane>,
    /// Its parts, always as many for one body, in the order they are drawn.
    parts: Vec<Part>,
    /// The lines of its outline where it is round.
    outline: Vec<Vec<P3>>,
    /// How near the reader its middle is.
    depth: f64,
    bounds: (P2, P2),
}

impl Seen<'_> {
    fn flat(&self) -> bool {
        matches!(self.body.form, Form::Flat { .. })
    }
}

/// Where the light comes from: over the reader's left shoulder.
fn light() -> P3 {
    P3::new(-0.45, 0.6, 0.75).unit()
}

/// The tone of a face with this normal, whichever side of it is seen.
fn tone(normal: P3, shading: f64) -> f64 {
    let normal = if normal.z < 0.0 {
        normal * -1.0
    } else {
        normal
    };
    let lit = normal.dot(light()) - light().z;
    shading * if lit > 0.0 { 1.6 * lit } else { lit }
}

fn see<'a>(body: &'a Body, eye: &Eye) -> Seen<'a> {
    let mut seen = Seen {
        body,
        covers: Vec::new(),
        corners: Vec::new(),
        plane: None,
        parts: Vec::new(),
        outline: Vec::new(),
        depth: 0.0,
        bounds: bounds(&[]),
    };
    // Light in bands only on what is seen as a surface: on one that is seen
    // through they would lie over each other.
    let shaded = body.opaque && body.shading > 0.0;
    match &body.form {
        Form::Flat {
            points,
            pieces,
            normal,
        } => {
            let points: Vec<P3> = points.iter().map(|p| eye.see(*p)).collect();
            let normal = eye.see(*normal) - eye.see(P3::default());
            let size = size(&points);
            seen.depth = depth(&points);
            seen.plane = Plane::new(points[0], normal);
            let mut part = Part {
                pieces: Vec::new(),
                tone: tone(normal, body.shading),
            };
            for piece in pieces {
                let mut corners: Vec<P3> = piece.iter().map(|i| points[*i]).collect();
                let across = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
                // A piece of a surface has a slope of its own.
                let own = if pieces.len() == 2 && points.len() == 4 {
                    across
                } else {
                    normal
                };
                if area(&flat(&corners)) < 0.0 {
                    corners.reverse();
                }
                let outline = flat(&corners);
                let Some(plane) = Plane::new(corners[0], own) else {
                    continue;
                };
                part.pieces.push(outline.clone());
                let front = Front::Planes(vec![plane]);
                seen.covers.push(Cover::new(outline, front, 1e-4 * size));
                seen.corners.push(corners);
            }
            seen.parts.push(part);
        }
        Form::Solid { faces } => {
            let faces: Vec<Vec<P3>> = faces
                .iter()
                .map(|face| face.iter().map(|p| eye.see(*p)).collect())
                .collect();
            let all = faces.concat();
            seen.depth = depth(&all);
            let mut planes = Vec::new();
            for face in &faces {
                let normal = (face[1] - face[0]).cross(face[2] - face[1]).unit();
                let mut part = Part {
                    pieces: Vec::new(),
                    tone: tone(normal, body.shading),
                };
                if normal.z > 0.0
                    && let Some(plane) = Plane::new(face[0], normal)
                {
                    planes.push(plane);
                    part.pieces.push(face.iter().map(|p| p.flat()).collect());
                }
                seen.parts.push(part);
            }
            let outline = hull(&flat(&all));
            let skin = 1e-4 * size(&all);
            seen.covers
                .push(Cover::new(outline, Front::Planes(planes), skin));
        }
        Form::Round {
            foot,
            top,
            axis,
            radius,
        } => round(&mut seen, eye, (foot, top), *axis, *radius, shaded),
        Form::Ball { center, radius } => {
            let center = eye.see(*center);
            let near = P3::new(0.0, 0.0, 1.0);
            let circle: Vec<P3> = ring(center, near, *radius, ROUND).collect();
            let outline = counterclockwise(flat(&circle));
            seen.depth = center.z;
            seen.parts.push(Part {
                pieces: vec![outline.clone()],
                tone: if shaded {
                    tone_at(90.0, body.shading)
                } else {
                    0.0
                },
            });
            for band in 1..=BANDS {
                // The part of the ball within this angle of the light, as
                // far as it is seen: a convex outline.
                let angle = 90.0 - 88.0 * band as f64 / BANDS as f64;
                let mut part = Part {
                    pieces: Vec::new(),
                    tone: tone_at(angle, body.shading),
                };
                if shaded {
                    let (sin, cos) = (libm::sin(angle.to_radians()), libm::cos(angle.to_radians()));
                    let cap = ring(
                        center + light() * (radius * cos),
                        light(),
                        radius * sin,
                        ROUND,
                    );
                    let mut points: Vec<P2> =
                        cap.filter(|p| p.z >= center.z).map(|p| p.flat()).collect();
                    let lit = |p: &&P3| (**p - center).dot(light()) >= radius * cos;
                    points.extend(circle.iter().filter(lit).map(|p| p.flat()));
                    part.pieces.push(hull(&points));
                }
                seen.parts.push(part);
            }
            let mut line = circle.clone();
            line.push(circle[0]);
            seen.outline.push(line);
            let front = Front::Ball(center, *radius);
            seen.covers.push(Cover::new(outline, front, 0.006 * radius));
        }
    }
    let corners: Vec<P2> = seen
        .covers
        .iter()
        .flat_map(|cover| [cover.bounds.0, cover.bounds.1])
        .collect();
    seen.bounds = bounds(&corners);
    seen
}

/// The tone of a ball where its surface is turned `angle` degrees from the
/// light.
fn tone_at(angle: f64, shading: f64) -> f64 {
    let lit = libm::cos(angle.to_radians()) - light().z;
    shading * if lit > 0.0 { 1.6 * lit } else { lit }
}

/// A cylinder or a cone as it is seen.
fn round(
    seen: &mut Seen<'_>,
    eye: &Eye,
    (foot, top): (&[P3], &[P3]),
    axis: P3,
    radius: f64,
    shaded: bool,
) {
    let shading = seen.body.shading;
    let place = |points: &[P3]| points.iter().map(|p| eye.see(*p)).collect::<Vec<P3>>();
    let (foot, top) = (place(foot), place(top));
    let axis = eye.see(axis) - eye.see(P3::default());
    let n = foot.len();
    let over = |i: usize| if top.len() == 1 { top[0] } else { top[i % n] };
    let mut planes = Vec::new();
    let mut cap = |ring: &[P3], normal: P3| {
        let mut part = Part {
            pieces: Vec::new(),
            tone: tone(normal, shading),
        };
        if normal.z > 0.0
            && ring.len() > 1
            && let Some(plane) = Plane::new(ring[0], normal)
        {
            planes.push(plane);
            part.pieces.push(counterclockwise(flat(ring)));
        }
        part
    };
    let caps = [cap(&foot, axis * -1.0), cap(&top, axis)];
    let normal = |i: usize| (foot[(i + 1) % n] - foot[i % n]).cross(over(i) - foot[i % n]);
    for (i, at) in foot.iter().enumerate() {
        let normal = normal(i);
        if normal.z > 0.0
            && let Some(plane) = Plane::new(*at, normal)
        {
            planes.push(plane);
        }
    }
    let all = [foot.as_slice(), top.as_slice()].concat();
    let places = hull_of(&flat(&all));
    let outline: Vec<P2> = places.iter().map(|&i| all[i].flat()).collect();
    // Its side in strips, darker away from the light. Each reaches under the
    // next, which is drawn over it, so that no gap shows between them; the
    // first is one with none before it.
    let wide = n / STRIPS;
    let strip = |s: usize| {
        let from = (s % STRIPS) * wide;
        let facing: Vec<usize> = (from..from + wide).filter(|&i| normal(i).z > 0.0).collect();
        let (first, last) = (*facing.first()?, *facing.last()?);
        Some((first, last + 1))
    };
    let first = (0..STRIPS)
        .find(|&s| strip(s).is_some() && strip(s + STRIPS - 1).is_none())
        .unwrap_or(0);
    if !shaded {
        seen.parts.push(Part {
            pieces: vec![outline.clone()],
            tone: 0.0,
        });
    }
    for s in (first..first + STRIPS).take(if shaded { STRIPS } else { 0 }) {
        let mut part = Part::default();
        if let Some((from, to)) = strip(s) {
            let middle = (0..wide).map(|i| normal((s % STRIPS) * wide + i).unit());
            part.tone = tone(middle.fold(P3::default(), |a, b| a + b).unit(), shading);
            let to = match strip(s + 1) {
                Some((_, next)) if s + 1 < first + STRIPS => {
                    if next < to {
                        next + n
                    } else {
                        next
                    }
                }
                _ => to,
            };
            let mut points: Vec<P2> = (from..=to).map(|i| foot[i % n].flat()).collect();
            points.extend((from..=to).map(|i| over(i).flat()));
            part.pieces.push(hull(&points));
        }
        seen.parts.push(part);
    }
    if shaded {
        seen.parts.extend(caps);
    }
    // The lines along its side where it turns away.
    for (k, &a) in places.iter().enumerate() {
        let b = places[(k + 1) % places.len()];
        if (a < n) != (b < n) {
            seen.outline.push(vec![all[a], all[b]]);
        }
    }
    seen.depth = depth(&all);
    seen.covers
        .push(Cover::new(outline, Front::Planes(planes), 0.006 * radius));
}

fn flat(points: &[P3]) -> Vec<P2> {
    points.iter().map(|p| p.flat()).collect()
}

fn size(points: &[P3]) -> f64 {
    let far = points.iter().map(|p| (*p - points[0]).length());
    far.fold(0.0, f64::max)
}

fn depth(points: &[P3]) -> f64 {
    points.iter().map(|p| p.z).sum::<f64>() / points.len().max(1) as f64
}

/// Finds the sides that two flat pieces share ([`Cover::seams`]): pieces of
/// one child, or of two that both hide what is behind them.
fn seams(seen: &mut [Seen<'_>]) {
    type Side = (Option<usize>, [[u64; 3]; 2]);
    let side = |seen: &Seen<'_>, corners: &[P3], i: usize| -> Side {
        // The bits of a point, 0 and -0 alike.
        let bits = |p: P3| [p.x, p.y, p.z].map(|v| (v + 0.0).to_bits());
        let (a, b) = (bits(corners[i]), bits(corners[(i + 1) % corners.len()]));
        let of = (!seen.body.hides).then_some(seen.body.child);
        (of, [a.min(b), a.max(b)])
    };
    let mut count: BTreeMap<Side, usize> = BTreeMap::new();
    for seen in seen.iter() {
        for corners in &seen.corners {
            for i in 0..corners.len() {
                *count.entry(side(seen, corners, i)).or_default() += 1;
            }
        }
    }
    for seen in seen {
        for n in 0..seen.corners.len() {
            let corners = &seen.corners[n];
            let shared = |i: usize| count.get(&side(seen, corners, i)).is_some_and(|n| *n > 1);
            seen.covers[n].seams = (0..corners.len()).map(shared).collect();
        }
    }
}

/// A scene as it is seen.
struct Picture<'a> {
    scene: &'a Scene,
    eye: Eye,
    seen: Vec<Seen<'a>>,
    /// The size of the scene, which its smallest lengths are parts of.
    size: f64,
}

impl<'a> Picture<'a> {
    fn new(scene: &'a Scene, eye: Eye, size: f64) -> Self {
        let mut seen: Vec<Seen<'a>> = scene.bodies.iter().map(|body| see(body, &eye)).collect();
        seams(&mut seen);
        Self {
            scene,
            eye,
            seen,
            size,
        }
    }

    /// Whether the boxes around two bodies meet on the page.
    fn meet(&self, a: usize, b: usize) -> bool {
        let ((al, ah), (bl, bh)) = (self.seen[a].bounds, self.seen[b].bounds);
        al.x < bh.x && bl.x < ah.x && al.y < bh.y && bl.y < ah.y
    }

    /// How much nearer the reader `a` is than `b`, in the middle of the
    /// largest part of the page they share; `None` where they share none.
    fn nearer(&self, a: usize, b: usize) -> Option<f64> {
        let mut most = (1e-9 * self.size * self.size, None);
        for x in &self.seen[a].covers {
            for y in &self.seen[b].covers {
                let both = shared(&x.outline, &y.outline);
                let large = area(&both);
                if large > most.0 {
                    let at = middle(&both);
                    most = (large, Some(x.near(at) - y.near(at)));
                }
            }
        }
        most.1
    }

    /// The bodies that `of` takes, from back to front.
    fn order(&self, of: impl Fn(&Body) -> bool) -> Vec<usize> {
        let mut bodies: Vec<usize> = (0..self.seen.len())
            .filter(|&i| of(self.seen[i].body))
            .collect();
        bodies.sort_by(|&a, &b| self.seen[a].depth.total_cmp(&self.seen[b].depth));
        let n = bodies.len();
        // Which are before each, and how many each still waits for.
        let mut before: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut waits = vec![0usize; n];
        for i in 0..n {
            for j in i + 1..n {
                if !self.meet(bodies[i], bodies[j]) {
                    continue;
                }
                match self.nearer(bodies[i], bodies[j]) {
                    Some(by) if by > 1e-9 * self.size => {
                        before[j].push(i);
                        waits[i] += 1;
                    }
                    Some(by) if by < -1e-9 * self.size => {
                        before[i].push(j);
                        waits[j] += 1;
                    }
                    _ => {}
                }
            }
        }
        let mut left: BTreeSet<usize> = (0..n).collect();
        let mut ready: BTreeSet<usize> = (0..n).filter(|&i| waits[i] == 0).collect();
        let mut out = Vec::with_capacity(n);
        while let Some(&farthest) = left.first() {
            // Each before the next in a ring: the farthest first, and what is
            // hidden of the others is taken from them.
            let next = ready.pop_first().unwrap_or(farthest);
            left.remove(&next);
            out.push(bodies[next]);
            for &i in &before[next] {
                waits[i] = waits[i].saturating_sub(1);
                if waits[i] == 0 && left.contains(&i) {
                    ready.insert(i);
                }
            }
        }
        out
    }

    /// The part of a body that `by` leaves to be seen, `by` one that is drawn
    /// before it and hides what is behind it.
    fn take(&self, pieces: Vec<Vec<P2>>, of: usize, by: usize) -> Vec<Vec<P2>> {
        let least = 1e-10 * self.size * self.size;
        let slack = 1e-6 * self.size;
        let (body, over) = (&self.seen[of], &self.seen[by]);
        let mut pieces = pieces;
        for cover in &over.covers {
            if let Some(plane) = &body.plane {
                let hole = cover.hidden_of(plane, -slack);
                if area(&hole) > least {
                    pieces = pieces
                        .iter()
                        .flat_map(|piece| without(piece, &hole, least))
                        .collect();
                }
            } else if let (true, Front::Planes(planes)) = (over.flat(), &cover.front) {
                // The part of the flat one that is before this body's front.
                let own = &body.covers[0];
                let behind = shared(&own.hidden_of(&planes[0], slack), &cover.outline);
                let covered = area(&shared(&cover.outline, &own.outline));
                if covered - area(&behind) <= least {
                    continue;
                }
                pieces = pieces
                    .iter()
                    .flat_map(|piece| {
                        let mut out = without(piece, &cover.outline, least);
                        if area(&behind) > least {
                            let still = shared(piece, &behind);
                            if area(&still) > least {
                                out.push(still);
                            }
                        }
                        out
                    })
                    .collect();
            } else if self.nearer(by, of).is_some_and(|by| by > slack) {
                pieces = pieces
                    .iter()
                    .flat_map(|piece| without(piece, &cover.outline, least))
                    .collect();
            }
        }
        pieces
    }

    /// The filled parts of the bodies.
    fn bodies(&self, out: &mut Graphic) {
        let solid = self.order(|body| body.hides);
        let through = self.order(|body| body.filled && !body.hides);
        let mut order = vec![None; self.seen.len()];
        let mut drawn: Vec<Option<Vec<Part>>> = vec![None; self.seen.len()];
        for (list, at) in [(&solid, 1.0), (&through, THROUGH)] {
            for (n, &i) in list.iter().enumerate() {
                order[i] = Some(at + n as f64);
                let before = if at == THROUGH { solid.len() } else { n };
                let mut parts = self.seen[i].parts.clone();
                for &by in &solid[..before] {
                    let one = self.seen[i].body.child == self.seen[by].body.child;
                    if one || !self.meet(i, by) {
                        continue;
                    }
                    for part in &mut parts {
                        if !part.pieces.is_empty() {
                            part.pieces = self.take(std::mem::take(&mut part.pieces), i, by);
                        }
                    }
                }
                drawn[i] = Some(parts);
            }
        }
        for (i, seen) in self.seen.iter().enumerate() {
            let (Some(at), Some(parts)) = (order[i], &drawn[i]) else {
                continue;
            };
            let count = parts.len() as f64;
            for (n, part) in parts.iter().enumerate() {
                let contours: EcoVec<EcoVec<(f64, f64)>> = part
                    .pieces
                    .iter()
                    .filter(|piece| piece.len() > 2)
                    .map(|piece| piece.iter().map(|p| (p.x, p.y)).collect())
                    .collect();
                out.push(
                    GraphicItem::new(Primitive::Contours {
                        contours,
                        closed: true,
                        ends: (false, false),
                    })
                    .within(seen.body.child)
                    .order(at + n as f64 / count)
                    .tone(part.tone),
                );
            }
        }
    }

    /// Whether a body that hides what is behind it covers a point.
    fn covered(&self, at: P3) -> bool {
        self.seen
            .iter()
            .filter(|seen| seen.body.hides)
            .flat_map(|seen| &seen.covers)
            .any(|cover| cover.hides_point(at))
    }

    /// The end a line starts from where it shows the sign for its direction,
    /// being seen nearly end on, and whether it points at the reader.
    fn end_on(&self, line: &Line) -> Option<(P3, bool)> {
        let [row] = line.rows.as_slice() else {
            return None;
        };
        let (from, to) = (self.eye.see(*row.first()?), self.eye.see(*row.last()?));
        // One of no length points nowhere.
        if to == from {
            return None;
        }
        let way = (to - from).unit();
        let aside = (way.x * way.x + way.y * way.y).sqrt();
        (line.sign && aside < END_ON).then_some((from, way.z > 0.0))
    }

    /// The lines, each in three primitives: what is seen of it, what is seen
    /// through a body, and what a body hides, dashed where it is drawn; and
    /// in two more where it may show the sign for its direction. What of
    /// each is drawn.
    fn lines(&self, out: &mut Graphic) -> Vec<Shown> {
        let mut drawn = Vec::with_capacity(self.scene.lines.len());
        for line in &self.scene.lines {
            let end_on = self.end_on(line);
            let mut cut = Cut::default();
            for row in line.rows.iter().filter(|_| end_on.is_none()) {
                let row: Vec<P3> = row.iter().map(|p| self.eye.see(*p)).collect();
                self.cut(line, &row, true, &mut cut);
            }
            if let Some(of) = line.of {
                for row in &self.seen[of].outline {
                    self.cut(line, row, false, &mut cut);
                }
            }
            let [seen, behind, hidden] = cut.rows;
            // How long some rows of points are on the page.
            let long = |rows: &mut dyn Iterator<Item = &[P2]>| -> f64 {
                rows.flat_map(|row| row.windows(2))
                    .map(|w| {
                        let (x, y) = (w[1].x - w[0].x, w[1].y - w[0].y);
                        (x * x + y * y).sqrt()
                    })
                    .sum()
            };
            let whole: Vec<Vec<P2>> = line
                .rows
                .iter()
                .map(|row| row.iter().map(|p| self.eye.see(*p).flat()).collect())
                .collect();
            let whole = long(&mut whole.iter().map(Vec::as_slice));
            let pieces = [&seen, &behind, &hidden].into_iter().flatten();
            let shown = long(&mut pieces.map(|row| row.points.as_slice()));
            // One seen end on is a point, with no way for a head; and one that
            // goes into a body shows a trace where it does ([`Cover::skin`]).
            let point = whole <= 1e-6 * self.size;
            drawn.push(match end_on {
                None => Shown::Line(!point && shown > 0.02 * whole),
                Some((from, towards)) => {
                    // As much of it as is seen is its nearer end.
                    let row = &line.rows[0];
                    let near = self.eye.see(if towards { row[1] } else { row[0] });
                    let seen = line.hidden == Hidden::Dashed || !self.covered(near);
                    Shown::Sign(seen.then_some((from, towards)))
                }
            });
            let headed = line.ends && !point;
            for (rows, order, class) in [
                (behind, BEHIND, None),
                (seen, LINES, None),
                (hidden, HIDDEN, Some("hidden")),
            ] {
                // Its own ends, where these are the pieces that hold them.
                let ends = (
                    headed && rows.first().is_some_and(|row| row.starts),
                    headed && rows.last().is_some_and(|row| row.ends),
                );
                let mut item = GraphicItem::new(Primitive::Contours {
                    contours: rows
                        .iter()
                        .map(|row| row.points.iter().map(|p| (p.x, p.y)).collect())
                        .collect(),
                    closed: false,
                    ends,
                })
                .within(line.child)
                .order(order);
                if let Some(class) = class.or(line.class) {
                    item = item.class(class);
                }
                out.push(item);
            }
            if line.sign {
                let sign = match drawn.last() {
                    Some(Shown::Sign(sign)) => *sign,
                    _ => None,
                };
                for (class, way) in [("towards", true), ("away", false)] {
                    let at = sign.filter(|(_, towards)| *towards == way);
                    let row = at.map(|(at, _)| EcoVec::from([(at.x, at.y)]));
                    out.push(
                        GraphicItem::new(Primitive::Contours {
                            contours: row.into_iter().collect(),
                            closed: false,
                            ends: (false, false),
                        })
                        .within(line.child)
                        .class(class)
                        .order(DOTS),
                    );
                }
            }
        }
        drawn
    }

    /// Cuts a row of points where what hides it changes. `own` says that the
    /// body whose line it is may hide it, as it does its edges at the back.
    fn cut(&self, line: &Line, row: &[P3], own: bool, out: &mut Cut) {
        // What each body does to the line.
        const HIDES: u8 = 1;
        const OWN: u8 = 2;
        const THROUGH: u8 = 4;
        let what = |i: usize| {
            let body = self.seen[i].body;
            let of = line.of == Some(i);
            if of && !own {
                0
            } else if body.hides || (of && body.opaque) {
                HIDES
            } else if of && !self.seen[i].flat() {
                OWN
            } else if body.filled {
                THROUGH
            } else {
                0
            }
        };
        let bodies: Vec<(usize, u8)> = (0..self.seen.len())
            .map(|i| (i, what(i)))
            .filter(|(_, what)| *what != 0)
            .collect();
        let last = row.len().saturating_sub(2);
        for (n, w) in row.windows(2).enumerate() {
            let (p, q) = (w[0], w[1]);
            let mut spans: Vec<(f64, f64, u8)> = Vec::new();
            for &(i, what) in &bodies {
                let covers = self.seen[i].covers.iter();
                spans.extend(
                    covers
                        .filter_map(|cover| cover.hides(p, q))
                        .map(|(a, b)| (a, b, what)),
                );
            }
            let mut at = vec![0.0, 1.0];
            at.extend(spans.iter().flat_map(|(a, b, _)| [*a, *b]));
            at.sort_by(f64::total_cmp);
            at.dedup_by(|b, a| *b - *a < 1e-7);
            for part in at.windows(2) {
                let middle = (part[0] + part[1]) / 2.0;
                let what = spans
                    .iter()
                    .filter(|(a, b, _)| *a <= middle && middle <= *b)
                    .fold(0, |sum, (.., what)| sum | what);
                let to = if what & HIDES != 0 {
                    (line.hidden == Hidden::Dashed).then_some(2)
                } else if what & OWN != 0 {
                    (line.hidden != Hidden::None).then_some(2)
                } else if what & THROUGH != 0 {
                    Some(1)
                } else {
                    Some(0)
                };
                let starts = n == 0 && part[0] == 0.0;
                let ends = n == last && part[1] >= 1.0 - 1e-7;
                let from = p.towards(q, part[0]);
                let until = if part[1] >= 1.0 - 1e-7 {
                    q
                } else {
                    p.towards(q, part[1])
                };
                if starts {
                    out.last = None;
                }
                out.push(to, from.flat(), until.flat(), starts, ends);
            }
        }
    }

    /// The dots, which keep their place in the drawing where they are hidden.
    /// Whether each is drawn.
    fn dots(&self, out: &mut Graphic) -> Vec<bool> {
        let mut drawn = Vec::with_capacity(self.scene.dots.len());
        for dot in &self.scene.dots {
            let at = self.eye.see(dot.at);
            let shown = dot.hidden == Hidden::Dashed || !self.covered(at);
            drawn.push(shown);
            let row = EcoVec::from([(at.x, at.y)]);
            out.push(
                GraphicItem::new(Primitive::Contours {
                    contours: shown.then_some(row).into_iter().collect(),
                    closed: false,
                    ends: (false, false),
                })
                .within(dot.child)
                .order(DOTS),
            );
        }
        drawn
    }

    /// The labels, each held back where nothing of what it names is drawn.
    fn labels(&self, out: &mut Graphic, lines: &[Shown], dots: &[bool]) {
        for label in &self.scene.labels {
            let line = match label.of {
                Named::Line(i) => lines.get(i).copied(),
                Named::Dot(_) => None,
            };
            // Beside the sign of a line that shows one.
            let sign = match line {
                Some(Shown::Sign(sign)) => sign.map(|(at, _)| at),
                _ => None,
            };
            let at = sign.unwrap_or_else(|| self.eye.see(label.at));
            let along = label
                .along
                .filter(|_| sign.is_none())
                .map(|along| self.eye.see(label.at + along) - at)
                .map(|along| (along.x, along.y))
                .filter(|(x, y)| x * x + y * y > 1e-12 * self.size * self.size);
            let shown = match (line, label.of) {
                (Some(Shown::Line(shown)), _) => shown,
                (Some(Shown::Sign(sign)), _) => sign.is_some(),
                (None, Named::Dot(i)) => dots.get(i).copied().unwrap_or(true),
                (None, Named::Line(_)) => true,
            };
            let way = match along {
                // Beside a line, on its upper side.
                Some((x, y)) if label.beside => {
                    if x > 0.0 || (x == 0.0 && y < 0.0) {
                        (-y, x)
                    } else {
                        (y, -x)
                    }
                }
                Some(along) => along,
                None => (1.0, 1.0),
            };
            let text = match &label.text {
                Text::Own => LabelText::new().piece(LabelPiece::Field {
                    child: label.child,
                    field: name("label"),
                }),
                // A letter is a symbol, and a word is a word.
                Text::Symbol(name) => {
                    let mut letters = name.chars();
                    let word = letters.next().is_some_and(char::is_alphabetic)
                        && letters.next().is_some_and(char::is_alphabetic);
                    if word {
                        LabelText::new().text(name.clone())
                    } else {
                        LabelText::new().math(name.clone())
                    }
                }
            };
            out.push(
                GraphicItem::new(Primitive::Text {
                    at: (at.x, at.y),
                    text,
                })
                .within(label.child)
                .towards(way)
                .marked(sign.is_some())
                .held_back(!shown)
                .on_top(),
            );
        }
    }
}

/// What is drawn of a line.
#[derive(Debug, Copy, Clone)]
enum Shown {
    /// Its parts that are seen: whether there is enough of them to name.
    Line(bool),
    /// The sign for its direction, where it is seen: the place, and whether
    /// the line points at the reader.
    Sign(Option<(P3, bool)>),
}

/// A line's pieces: those seen, those seen through a body, and those hidden.
#[derive(Default)]
struct Cut {
    rows: [Vec<Row>; 3],
    /// Which of them the last piece went to.
    last: Option<usize>,
}

/// A piece of a line, and whether it starts and ends where the line does.
struct Row {
    points: Vec<P2>,
    starts: bool,
    ends: bool,
}

impl Cut {
    fn push(&mut self, to: Option<usize>, from: P2, until: P2, starts: bool, ends: bool) {
        let goes_on = to.is_some() && to == self.last;
        self.last = to;
        let Some(to) = to else {
            return;
        };
        let rows = &mut self.rows[to];
        match rows.last_mut() {
            Some(row) if goes_on => {
                row.points.push(until);
                row.ends = ends;
            }
            _ => rows.push(Row {
                points: vec![from, until],
                starts,
                ends,
            }),
        }
    }
}
