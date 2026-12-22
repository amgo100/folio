//! The outlines of shapes and paths (SPEC §9.1).

use kurbo::{BezPath, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathSeg, Point, Vec2};

use crate::{Frame, unit};

/// The geometry of a shape or path, in a drawing's coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    /// A rectangle between two opposite corners.
    Rect(Point, Point),
    /// A rectangle between two opposite corners, its corners rounded by a
    /// radius in units of `x`, half its shorter side at most.
    RoundedRect(Point, Point, f64),
    /// A circle: its centre and its radius in units of `x`.
    Circle(Point, f64),
    /// An ellipse: its centre and its radii along `x` and `y`.
    Ellipse(Point, f64, f64),
    /// A closed polygon through its corners.
    Polygon(Vec<Point>),
    /// An open line through its points.
    Polyline(Vec<Point>),
    /// A line through its points, closed or open, and smooth: a curve
    /// through every point.
    Path {
        /// The points.
        points: Vec<Point>,
        /// Whether it returns to its first point.
        closed: bool,
        /// Whether it is a smooth curve rather than straight pieces.
        smooth: bool,
    },
}

impl Geometry {
    /// Whether the outline is closed, so that it can be filled.
    pub fn is_closed(&self) -> bool {
        match self {
            Self::Rect(..)
            | Self::RoundedRect(..)
            | Self::Circle(..)
            | Self::Ellipse(..)
            | Self::Polygon(_) => true,
            Self::Polyline(_) => false,
            Self::Path { closed, .. } => *closed,
        }
    }

    /// The outline on the page.
    pub fn outline(&self, frame: &Frame) -> BezPath {
        let at = |p: &Point| frame.point(p.x, p.y);
        match self {
            Self::Rect(a, b) => {
                let (a, b) = (at(a), at(b));
                let rect = kurbo::Rect::from_points(a, b);
                kurbo::Shape::to_path(&rect, 0.1)
            }
            Self::RoundedRect(a, b, r) => {
                let rect = kurbo::Rect::from_points(at(a), at(b));
                let radius = (r * frame.unit_x)
                    .min(rect.width().min(rect.height()) / 2.0)
                    .max(0.0);
                let mut path = crate::rounded_rect(rect.width(), rect.height(), [radius; 4]);
                path.apply_affine(kurbo::Affine::translate(rect.origin().to_vec2()));
                path
            }
            Self::Circle(c, r) => ellipse(at(c), r * frame.unit_x, r * frame.unit_x),
            Self::Ellipse(c, rx, ry) => ellipse(at(c), rx * frame.unit_x, ry * frame.unit_y),
            Self::Polygon(points) => polyline(points.iter().map(at), true),
            Self::Polyline(points) => polyline(points.iter().map(at), false),
            Self::Path {
                points,
                closed,
                smooth: true,
            } => smooth(&points.iter().map(at).collect::<Vec<_>>(), *closed),
            Self::Path { points, closed, .. } => polyline(points.iter().map(at), *closed),
        }
    }
}

/// An ellipse centred at `c` with radii `rx` and `ry`, as four cubic
/// arcs starting at its right.
fn ellipse(c: Point, rx: f64, ry: f64) -> BezPath {
    // The control distance of a quarter circle by four cubics.
    const K: f64 = 0.552_284_749_830_793_4;
    let (kx, ky) = (rx * K, ry * K);
    let mut path = BezPath::new();
    path.move_to((c.x + rx, c.y));
    path.curve_to((c.x + rx, c.y + ky), (c.x + kx, c.y + ry), (c.x, c.y + ry));
    path.curve_to((c.x - kx, c.y + ry), (c.x - rx, c.y + ky), (c.x - rx, c.y));
    path.curve_to((c.x - rx, c.y - ky), (c.x - kx, c.y - ry), (c.x, c.y - ry));
    path.curve_to((c.x + kx, c.y - ry), (c.x + rx, c.y - ky), (c.x + rx, c.y));
    path.close_path();
    path
}

fn polyline(points: impl Iterator<Item = Point>, closed: bool) -> BezPath {
    let mut path = BezPath::new();
    for (i, p) in points.enumerate() {
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    if closed && !path.elements().is_empty() {
        path.close_path();
    }
    path
}

/// A smooth curve through `points` (a Catmull–Rom spline as cubic
/// pieces), closed or open.
pub fn smooth(points: &[Point], closed: bool) -> BezPath {
    let n = points.len();
    if n < 3 {
        return polyline(points.iter().copied(), closed);
    }
    let get = |i: isize| -> Point {
        if closed {
            points[i.rem_euclid(n as isize) as usize]
        } else {
            points[i.clamp(0, n as isize - 1) as usize]
        }
    };
    let mut path = BezPath::new();
    path.move_to(points[0]);
    let pieces = if closed { n } else { n - 1 };
    for i in 0..pieces as isize {
        let (p0, p1, p2, p3) = (get(i - 1), get(i), get(i + 1), get(i + 2));
        let c1 = p1 + (p2 - p0) / 6.0;
        let c2 = p2 - (p3 - p1) / 6.0;
        path.curve_to(c1, c2, p2);
    }
    if closed {
        path.close_path();
    }
    path
}

/// The point a fraction `t` (from 0 to 1) of the way along a path, by its
/// length, and the direction of the path there. A path without length is
/// its first point, heading right.
pub fn point_at(path: &BezPath, t: f64) -> (Point, Vec2) {
    let segs: Vec<PathSeg> = path.segments().collect();
    let lengths: Vec<f64> = segs.iter().map(|s| s.arclen(1e-3)).collect();
    let total: f64 = lengths.iter().sum();
    let first = match path.elements().first() {
        Some(kurbo::PathEl::MoveTo(p)) => *p,
        _ => Point::ZERO,
    };
    if segs.is_empty() || total <= 1e-9 {
        return (first, Vec2::new(1.0, 0.0));
    }
    let mut left = t.clamp(0.0, 1.0) * total;
    for (seg, len) in segs.iter().zip(&lengths) {
        if left <= *len || std::ptr::eq(seg, segs.last().expect("not empty")) {
            let u = if *len > 1e-9 {
                seg.inv_arclen(left.min(*len), 1e-3)
            } else {
                0.0
            };
            return (seg.eval(u), direction(seg, u));
        }
        left -= len;
    }
    (first, Vec2::new(1.0, 0.0))
}

/// The direction of a segment at parameter `u`.
pub(crate) fn direction(seg: &PathSeg, u: f64) -> Vec2 {
    let chord = seg.end() - seg.start();
    let d = match seg {
        PathSeg::Line(line) => line.p1 - line.p0,
        PathSeg::Quad(quad) => quad.deriv().eval(u).to_vec2(),
        PathSeg::Cubic(cubic) => cubic.deriv().eval(u).to_vec2(),
    };
    unit(d, unit(chord, Vec2::new(1.0, 0.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::ParamCurve;

    #[test]
    fn rect_is_closed_and_flipped() {
        let geometry = Geometry::Rect(Point::new(0.0, 0.0), Point::new(3.0, 1.5));
        assert!(geometry.is_closed());
        let path = geometry.outline(&Frame::uniform(10.0));
        let bounds = kurbo::Shape::bounding_box(&path);
        assert_eq!(bounds, kurbo::Rect::new(0.0, -15.0, 30.0, 0.0));
    }

    #[test]
    fn circle_bounds() {
        let path = Geometry::Circle(Point::new(1.0, 1.0), 1.0).outline(&Frame::uniform(1.0));
        let b = kurbo::Shape::bounding_box(&path);
        assert!((b.x0 - 0.0).abs() < 1e-9 && (b.y1 - 0.0).abs() < 1e-9);
        assert!((b.x1 - 2.0).abs() < 1e-9 && (b.y0 + 2.0).abs() < 1e-9);
    }

    #[test]
    fn point_along_a_line() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((10.0, 0.0));
        path.line_to((10.0, 10.0));
        let (p, d) = point_at(&path, 0.75);
        assert!((p.x - 10.0).abs() < 1e-6 && (p.y - 5.0).abs() < 1e-6);
        assert!((d.y - 1.0).abs() < 1e-9);
        let (end, _) = point_at(&path, 1.0);
        assert!((end.y - 10.0).abs() < 1e-6);
    }

    #[test]
    fn smooth_passes_through_its_points() {
        let points = [
            Point::new(0.0, 0.0),
            Point::new(1.0, 1.0),
            Point::new(2.0, 0.0),
        ];
        let path = smooth(&points, false);
        assert_eq!(path.segments().count(), 2);
        assert_eq!(path.segments().last().unwrap().end(), points[2]);
    }
}
