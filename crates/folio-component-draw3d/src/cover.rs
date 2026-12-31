//! What hides what: a flat piece or a convex solid as it is seen, and the
//! parts of lines and of faces that stand behind it.
//!
//! What a convex body hides, itself with all that is behind it, is convex
//! too. So the part of a straight line it hides is one stretch, and the part
//! of a plane one convex outline, both found exactly.

use crate::space::{P2, P3, clip, hull, shared, side};

/// A plane that is not seen edge on, as its height towards the reader:
/// `z = a x + b y + c`.
#[derive(Debug, Copy, Clone)]
pub(crate) struct Plane {
    a: f64,
    b: f64,
    c: f64,
}

impl Plane {
    /// The plane through `p` that `normal` stands on; `None` where it is
    /// seen edge on.
    pub(crate) fn new(p: P3, normal: P3) -> Option<Self> {
        let n = normal.unit();
        (n.z.abs() > 1e-6).then(|| {
            let (a, b) = (-n.x / n.z, -n.y / n.z);
            Self {
                a,
                b,
                c: p.z - a * p.x - b * p.y,
            }
        })
    }

    pub(crate) fn at(&self, p: P2) -> f64 {
        self.a * p.x + self.b * p.y + self.c
    }

    /// The plane moved `by` away from the reader, measured across it.
    fn sunk(self, by: f64) -> Self {
        Self {
            c: self.c - by * (1.0 + self.a * self.a + self.b * self.b).sqrt(),
            ..self
        }
    }
}

/// The side of a body that is seen.
#[derive(Debug, Clone)]
pub(crate) enum Front {
    /// The nearest of some planes at each point is behind the others: the
    /// front of a convex body with flat faces.
    Planes(Vec<Plane>),
    /// The front of a sphere.
    Ball(P3, f64),
}

/// A convex body as it is seen.
#[derive(Debug, Clone)]
pub(crate) struct Cover {
    /// Its outline, counterclockwise.
    pub outline: Vec<P2>,
    pub front: Front,
    /// How far under its surface something must be to be hidden by it, so
    /// that what is drawn on it is not.
    pub skin: f64,
    /// Which sides of its outline another body goes on from, each from the
    /// point of its place to the next: nothing is seen between the two.
    /// Empty for none.
    pub seams: Vec<bool>,
    /// The corners of the box around its outline.
    pub bounds: (P2, P2),
}

impl Cover {
    pub(crate) fn new(outline: Vec<P2>, front: Front, skin: f64) -> Self {
        let bounds = bounds(&outline);
        Self {
            outline,
            front,
            skin,
            seams: Vec::new(),
            bounds,
        }
    }

    /// How near the reader its front is at a point of its outline.
    pub(crate) fn near(&self, p: P2) -> f64 {
        match &self.front {
            Front::Planes(planes) => planes
                .iter()
                .map(|plane| plane.at(p))
                .fold(f64::INFINITY, f64::min),
            Front::Ball(c, r) => {
                let (dx, dy) = (p.x - c.x, p.y - c.y);
                c.z + (r * r - dx * dx - dy * dy).max(0.0).sqrt()
            }
        }
    }

    /// The stretch of the line from `p` to `q` that it hides, as parts of the
    /// line's length.
    pub(crate) fn hides(&self, p: P3, q: P3) -> Option<(f64, f64)> {
        let (lo, hi) = self.bounds;
        if p.x.max(q.x) < lo.x || p.x.min(q.x) > hi.x || p.y.max(q.y) < lo.y || p.y.min(q.y) > hi.y
        {
            return None;
        }
        let found = match &self.front {
            Front::Planes(planes) => {
                let mut span = (0.0, 1.0);
                let n = self.outline.len();
                for i in 0..n {
                    let (a, b) = (self.outline[i], self.outline[(i + 1) % n]);
                    let long = ((b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y)).sqrt();
                    // At a seam a little over it, so that a line along it is
                    // hidden too.
                    let inset = match self.seams.get(i) {
                        Some(true) => -1e-3 * self.skin,
                        _ => self.skin,
                    };
                    let inside = |s: P3| side(a, b, s.flat()) - inset * long;
                    span = narrowed(span, inside(p), inside(q))?;
                }
                for plane in planes {
                    let plane = plane.sunk(self.skin);
                    let under = |s: P3| plane.at(s.flat()) - s.z;
                    span = narrowed(span, under(p), under(q))?;
                }
                span
            }
            Front::Ball(c, r) => {
                let r = (r - self.skin).max(0.0);
                let (d, o) = (q - p, p - *c);
                // Where it crosses the outline, and there where it is behind
                // the middle; and where it is inside.
                let over = roots(
                    d.x * d.x + d.y * d.y,
                    o.x * d.x + o.y * d.y,
                    o.x * o.x + o.y * o.y - r * r,
                )?;
                let behind = {
                    let (starts, ends) = (o.z + d.z * over.0 < 0.0, o.z + d.z * over.1 < 0.0);
                    let level = -o.z / d.z;
                    match (starts, ends) {
                        (true, true) => Some(over),
                        (true, false) => Some((over.0, level)),
                        (false, true) => Some((level, over.1)),
                        (false, false) => None,
                    }
                };
                let inside = roots(d.dot(d), o.dot(d), o.dot(o) - r * r);
                let (a, b) = match (behind, inside) {
                    (Some(a), Some(b)) => (a.0.min(b.0), a.1.max(b.1)),
                    (a, b) => a.or(b)?,
                };
                (a.max(0.0), b.min(1.0))
            }
        };
        (found.1 - found.0 > 1e-9).then_some(found)
    }

    /// Whether it hides a point.
    pub(crate) fn hides_point(&self, p: P3) -> bool {
        // A stretch through the point, along the page.
        let step = P3::new(self.skin.max(1e-12) * 1e-3, 0.0, 0.0);
        self.hides(p - step, p + step)
            .is_some_and(|(a, b)| a <= 0.5 && b >= 0.5)
    }

    /// The part of `plane` that it hides: that stands no nearer than `slack`
    /// over its front.
    pub(crate) fn hidden_of(&self, plane: &Plane, slack: f64) -> Vec<P2> {
        match &self.front {
            Front::Planes(planes) => {
                let mut out = self.outline.clone();
                for front in planes {
                    if out.is_empty() {
                        break;
                    }
                    out = clip(&out, |p| front.at(p) + slack - plane.at(p));
                }
                out
            }
            Front::Ball(c, r) => {
                let mut points = clip(&self.outline, |p| c.z + slack - plane.at(p));
                // And the circle where the plane cuts it.
                let normal = P3::new(-plane.a, -plane.b, 1.0).unit();
                let off = (plane.at(c.flat()) - slack - c.z) * normal.z;
                let across = r * r - off * off;
                if across > 0.0 {
                    let middle = *c + normal * off;
                    points.extend(ring(middle, normal, across.sqrt(), ROUND).map(P3::flat));
                }
                shared(&hull(&points), &self.outline)
            }
        }
    }
}

/// How many straight pieces a circle is drawn in.
pub(crate) const ROUND: usize = 72;

/// The points of a circle about `axis`, a direction one long.
pub(crate) fn ring(
    center: P3,
    axis: P3,
    radius: f64,
    count: usize,
) -> impl Iterator<Item = P3> + Clone {
    let (u, v) = across(axis);
    (0..count).map(move |i| {
        let angle = std::f64::consts::TAU * i as f64 / count as f64;
        center + u * (radius * libm::cos(angle)) + v * (radius * libm::sin(angle))
    })
}

/// Two directions across `axis` and each other, so that they and it are
/// right-handed.
fn across(axis: P3) -> (P3, P3) {
    let other = if axis.z.abs() < 0.9 {
        P3::new(0.0, 0.0, 1.0)
    } else {
        P3::new(1.0, 0.0, 0.0)
    };
    let u = other.cross(axis).unit();
    (u, axis.cross(u))
}

/// A stretch narrowed to where a value that changes evenly along the whole
/// line, `a` at its start and `b` at its end, is above 0.
fn narrowed((from, to): (f64, f64), a: f64, b: f64) -> Option<(f64, f64)> {
    match (a > 0.0, b > 0.0) {
        (true, true) => Some((from, to)),
        (false, false) => None,
        (starts, _) => {
            let t = a / (a - b);
            let (from, to) = if starts {
                (from, to.min(t))
            } else {
                (from.max(t), to)
            };
            (from < to).then_some((from, to))
        }
    }
}

/// Where `a t² + 2 b t + c` is below 0.
fn roots(a: f64, b: f64, c: f64) -> Option<(f64, f64)> {
    if a <= 1e-300 {
        return (c < 0.0).then_some((0.0, 1.0));
    }
    let d = b * b - a * c;
    (d > 0.0).then(|| {
        let d = d.sqrt();
        ((-b - d) / a, (-b + d) / a)
    })
}

/// The corners of the box around some points.
pub(crate) fn bounds(points: &[P2]) -> (P2, P2) {
    let (mut lo, mut hi) = (
        P2 {
            x: f64::INFINITY,
            y: f64::INFINITY,
        },
        P2 {
            x: f64::NEG_INFINITY,
            y: f64::NEG_INFINITY,
        },
    );
    for p in points {
        lo = P2 {
            x: lo.x.min(p.x),
            y: lo.y.min(p.y),
        };
        hi = P2 {
            x: hi.x.max(p.x),
            y: hi.y.max(p.y),
        };
    }
    (lo, hi)
}
