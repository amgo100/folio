//! Points in space, how the drawing is turned, and the plane geometry of
//! what is seen: convex outlines, cut and taken from each other.

/// A point or a vector in space. In a view, `x` points right, `y` up and
/// `z` towards the reader.
#[derive(Debug, Copy, Clone, PartialEq, Default)]
pub(crate) struct P3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl P3 {
    pub(crate) const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    pub(crate) fn dot(self, o: Self) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub(crate) fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    pub(crate) fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    /// The same direction, one long; zero for no direction.
    pub(crate) fn unit(self) -> Self {
        let length = self.length();
        if length > 1e-300 {
            self * (1.0 / length)
        } else {
            Self::default()
        }
    }

    /// The point `t` of the way to `o`.
    pub(crate) fn towards(self, o: Self, t: f64) -> Self {
        self + (o - self) * t
    }

    /// Where it stands on the page.
    pub(crate) fn flat(self) -> P2 {
        P2 {
            x: self.x,
            y: self.y,
        }
    }
}

impl std::ops::Add for P3 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl std::ops::Sub for P3 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl std::ops::Mul<f64> for P3 {
    type Output = Self;
    fn mul(self, k: f64) -> Self {
        Self::new(self.x * k, self.y * k, self.z * k)
    }
}

/// How a drawing is turned (SPEC §13.11): the reader looks at it from
/// `azimuth`, counted about the upright `z` axis from `x` towards `y`, and
/// from `elevation` above the `xy` plane, both in degrees.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(crate) struct Turn {
    pub azimuth: f64,
    pub elevation: f64,
}

/// A drawing's point as it is seen.
#[derive(Debug, Copy, Clone)]
pub(crate) struct Eye {
    right: P3,
    up: P3,
    near: P3,
    center: P3,
    /// Where the centre is seen.
    at: P2,
}

impl Eye {
    /// The eye of a drawing turned by `turn` about `center`, which stands
    /// where the drawing shows it as it starts, turned by `start`: so what
    /// does not turn stands where it is whatever the centre, which the time
    /// of an animation may move.
    pub(crate) fn new(turn: Turn, start: Turn, center: P3) -> Self {
        let origin = Self::about(start, P3::new(0.0, 0.0, 0.0));
        Self {
            at: origin.see(center).flat(),
            ..Self::about(turn, center)
        }
    }

    fn about(turn: Turn, center: P3) -> Self {
        let (sa, ca) = sin_cos(turn.azimuth);
        let (se, ce) = sin_cos(turn.elevation);
        Self {
            right: P3::new(-sa, ca, 0.0),
            up: P3::new(-se * ca, -se * sa, ce),
            near: P3::new(ce * ca, ce * sa, se),
            center,
            at: P2::default(),
        }
    }

    /// Where a point is seen, its `z` how near it is from the centre.
    pub(crate) fn see(&self, p: P3) -> P3 {
        let p = p - self.center;
        P3::new(
            self.at.x + p.dot(self.right),
            self.at.y + p.dot(self.up),
            p.dot(self.near),
        )
    }

    /// Where the centre is seen.
    pub(crate) fn middle(&self) -> P2 {
        self.at
    }
}

/// The sine and cosine of an angle in degrees, exact at right angles.
fn sin_cos(degrees: f64) -> (f64, f64) {
    let turn = libm::fmod(degrees, 360.0);
    let turn = if turn < 0.0 { turn + 360.0 } else { turn };
    if turn == 0.0 {
        (0.0, 1.0)
    } else if turn == 90.0 {
        (1.0, 0.0)
    } else if turn == 180.0 {
        (0.0, -1.0)
    } else if turn == 270.0 {
        (-1.0, 0.0)
    } else {
        let radians = turn.to_radians();
        (libm::sin(radians), libm::cos(radians))
    }
}

/// A point on the page.
#[derive(Debug, Copy, Clone, PartialEq, Default)]
pub(crate) struct P2 {
    pub x: f64,
    pub y: f64,
}

/// The side of the line from `a` to `b` that `p` is on: above 0 on its left.
pub(crate) fn side(a: P2, b: P2, p: P2) -> f64 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

/// The signed area of a polygon: above 0 counterclockwise.
pub(crate) fn area(polygon: &[P2]) -> f64 {
    let Some(&o) = polygon.first() else {
        return 0.0;
    };
    polygon.windows(2).map(|w| side(o, w[0], w[1])).sum::<f64>() / 2.0
}

/// A polygon with its points counterclockwise.
pub(crate) fn counterclockwise(mut polygon: Vec<P2>) -> Vec<P2> {
    if area(&polygon) < 0.0 {
        polygon.reverse();
    }
    polygon
}

/// The middle of a convex polygon's points.
pub(crate) fn middle(polygon: &[P2]) -> P2 {
    let n = polygon.len().max(1) as f64;
    P2 {
        x: polygon.iter().map(|p| p.x).sum::<f64>() / n,
        y: polygon.iter().map(|p| p.y).sum::<f64>() / n,
    }
}

/// The part of a polygon where `at` is not below 0; `at` changes evenly
/// across the page.
pub(crate) fn clip(polygon: &[P2], at: impl Fn(P2) -> f64) -> Vec<P2> {
    let mut out = Vec::with_capacity(polygon.len() + 2);
    for (i, &p) in polygon.iter().enumerate() {
        let q = polygon[(i + 1) % polygon.len()];
        let (a, b) = (at(p), at(q));
        if a >= 0.0 {
            out.push(p);
        }
        if (a > 0.0 && b < 0.0) || (a < 0.0 && b > 0.0) {
            let t = a / (a - b);
            out.push(P2 {
                x: p.x + (q.x - p.x) * t,
                y: p.y + (q.y - p.y) * t,
            });
        }
    }
    out
}

/// What two polygons share, `by` convex and counterclockwise.
pub(crate) fn shared(polygon: &[P2], by: &[P2]) -> Vec<P2> {
    let mut out = polygon.to_vec();
    for i in 0..by.len() {
        if out.is_empty() {
            break;
        }
        let (a, b) = (by[i], by[(i + 1) % by.len()]);
        out = clip(&out, |p| side(a, b, p));
    }
    out
}

/// What is left of a polygon without `hole`, convex and counterclockwise:
/// pieces that touch along the hole's edges drawn on.
pub(crate) fn without(polygon: &[P2], hole: &[P2], least: f64) -> Vec<Vec<P2>> {
    let mut out = Vec::new();
    let mut rest = polygon.to_vec();
    for i in 0..hole.len() {
        let (a, b) = (hole[i], hole[(i + 1) % hole.len()]);
        let outside = clip(&rest, |p| -side(a, b, p));
        if area(&outside).abs() > least {
            out.push(outside);
        }
        rest = clip(&rest, |p| side(a, b, p));
        if area(&rest).abs() <= least {
            return out;
        }
    }
    out
}

/// The convex outline of some points, counterclockwise.
pub(crate) fn hull(points: &[P2]) -> Vec<P2> {
    hull_of(points).into_iter().map(|i| points[i]).collect()
}

/// The places of the points of the convex outline, counterclockwise.
pub(crate) fn hull_of(points: &[P2]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (points[a], points[b]);
        a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
    });
    order.dedup_by(|a, b| points[*a] == points[*b]);
    if order.len() < 3 {
        return order;
    }
    let half = |order: &mut dyn Iterator<Item = usize>| {
        let mut out: Vec<usize> = Vec::new();
        for i in order {
            while out.len() >= 2
                && side(
                    points[out[out.len() - 2]],
                    points[out[out.len() - 1]],
                    points[i],
                ) <= 0.0
            {
                out.pop();
            }
            out.push(i);
        }
        out.pop();
        out
    };
    let mut lower = half(&mut order.iter().copied());
    lower.extend(half(&mut order.iter().rev().copied()));
    lower
}

/// A polygon cut into triangles, each given by its points' places; the
/// polygon itself where it is convex.
pub(crate) fn convex_pieces(polygon: &[P2]) -> Vec<Vec<usize>> {
    let n = polygon.len();
    if n < 3 {
        return Vec::new();
    }
    let sign = if area(polygon) < 0.0 { -1.0 } else { 1.0 };
    let turns = |a: usize, b: usize, c: usize| sign * side(polygon[a], polygon[b], polygon[c]);
    let slack = -1e-9 * area(polygon).abs();
    if (0..n).all(|i| turns(i, (i + 1) % n, (i + 2) % n) >= slack) && winds_once(polygon) {
        return vec![(0..n).collect()];
    }
    let mut left: Vec<usize> = (0..n).collect();
    let mut out = Vec::new();
    while left.len() > 3 {
        let m = left.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (left[(i + m - 1) % m], left[i], left[(i + 1) % m]);
            turns(a, b, c) > 0.0
                && left.iter().all(|&p| {
                    p == a
                        || p == b
                        || p == c
                        || !(turns(a, b, p) >= 0.0
                            && turns(b, c, p) >= 0.0
                            && turns(c, a, p) >= 0.0)
                })
        });
        // An outline that crosses itself has no ear left: cut one anyway.
        let i = ear.unwrap_or(0);
        out.push(vec![left[(i + m - 1) % m], left[i], left[(i + 1) % m]]);
        left.remove(i);
    }
    out.push(left);
    out
}

/// Whether an outline that turns one way goes round only once, as a
/// pentagram does not.
fn winds_once(polygon: &[P2]) -> bool {
    let n = polygon.len();
    let up = |i: usize| {
        let (a, b) = (polygon[i % n], polygon[(i + 1) % n]);
        (b.y, b.x) > (a.y, a.x)
    };
    (0..n).filter(|&i| up(i) != up(i + 1)).count() <= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> P2 {
        P2 { x, y }
    }

    fn square(x: f64, y: f64, w: f64) -> Vec<P2> {
        vec![p(x, y), p(x + w, y), p(x + w, y + w), p(x, y + w)]
    }

    #[test]
    fn a_hole_leaves_the_rest() {
        let left = without(&square(0.0, 0.0, 3.0), &square(1.0, 1.0, 1.0), 1e-12);
        let sum: f64 = left.iter().map(|piece| area(piece)).sum();
        assert!((sum - 8.0).abs() < 1e-12);
        let apart = without(&square(0.0, 0.0, 1.0), &square(5.0, 5.0, 1.0), 1e-12);
        assert!((apart.iter().map(|piece| area(piece)).sum::<f64>() - 1.0).abs() < 1e-12);
        assert!(without(&square(1.0, 1.0, 1.0), &square(0.0, 0.0, 3.0), 1e-12).is_empty());
    }

    #[test]
    fn the_hull_leaves_out_what_is_inside() {
        let mut points = square(0.0, 0.0, 2.0);
        points.extend([p(1.0, 1.0), p(1.0, 0.0), p(0.0, 0.0)]);
        assert_eq!(hull(&points), square(0.0, 0.0, 2.0));
    }

    #[test]
    fn a_hollow_outline_is_cut_into_triangles() {
        assert_eq!(convex_pieces(&square(0.0, 0.0, 1.0)).len(), 1);
        let arrow = [p(0.0, 0.0), p(2.0, 0.0), p(2.0, 2.0), p(1.0, 0.5)];
        let pieces = convex_pieces(&arrow);
        assert_eq!(pieces.len(), 2);
        let sum: f64 = pieces
            .iter()
            .map(|t| area(&[arrow[t[0]], arrow[t[1]], arrow[t[2]]]))
            .sum();
        assert!((sum - area(&arrow)).abs() < 1e-12);
    }

    #[test]
    fn it_is_seen_from_its_azimuth_and_elevation() {
        let front = Eye::about(
            Turn {
                azimuth: 0.0,
                elevation: 0.0,
            },
            P3::default(),
        );
        // From along `x`: `y` to the right, `z` up, `x` towards the reader.
        assert_eq!(front.see(P3::new(1.0, 2.0, 3.0)), P3::new(2.0, 3.0, 1.0));
        let above = Eye::about(
            Turn {
                azimuth: -90.0,
                elevation: 90.0,
            },
            P3::default(),
        );
        // From above, as on a map: `x` to the right, `y` up.
        assert_eq!(above.see(P3::new(1.0, 2.0, 3.0)), P3::new(1.0, 2.0, 3.0));
    }
}
