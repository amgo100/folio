//! Boxes with rounded corners (`border-radius`, SPEC §7.2): the outline a
//! box's background fills and the lines its borders stroke.
//!
//! A box is `width` × `height` points with its top-left corner at the
//! origin and `y` growing downwards. Its corners are listed in CSS's order:
//! top-left, top-right, bottom-right, bottom-left; its sides in the order
//! top, right, bottom, left. A corner is a quarter of a circle, or of an
//! ellipse where a border inset makes it one, drawn as one cubic Bézier
//! curve.

use kurbo::{BezPath, CubicBez, ParamCurve, Point};

/// The radii of a box's corners, in points: top-left, top-right,
/// bottom-right, bottom-left.
pub type Radii = [f64; 4];

/// How far along its tangent a cubic Bézier curve that draws a quarter of
/// a circle puts its control points, as a share of the radius:
/// `4/3 · (√2 − 1)`.
const KAPPA: f64 = 0.552_284_749_830_793_4;

/// `radii` made to fit a box: each negative or non-finite radius made
/// zero, and every radius scaled down by one factor where two corners of a
/// side would together be longer than it, as CSS scales them, so that a
/// radius of half the shorter side makes a pill.
pub fn fit_radii(width: f64, height: f64, radii: Radii) -> Radii {
    let mut r = radii.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
    let (w, h) = (width.max(0.0), height.max(0.0));
    let mut factor: f64 = 1.0;
    for (side, a, b) in [(w, 0, 1), (h, 1, 2), (w, 2, 3), (h, 3, 0)] {
        let sum = r[a] + r[b];
        if sum > side {
            factor = factor.min(if sum > 0.0 { side / sum } else { 0.0 });
        }
    }
    if factor < 1.0 {
        r = r.map(|v| v * factor);
    }
    r
}

/// Whether every radius is zero: a box drawn with square corners.
pub fn is_square(radii: &Radii) -> bool {
    radii.iter().all(|&r| r <= 0.0)
}

/// The outline of a box `width` × `height` with its corners rounded by
/// `radii` (which [`fit_radii`] has fitted), clockwise from the top-left
/// corner's end on the top side, closed.
pub fn rounded_rect(width: f64, height: f64, radii: Radii) -> BezPath {
    let corners = corners((0.0, 0.0, width, height), radii.map(|r| (r, r)));
    let mut path = BezPath::new();
    path.move_to(corners[0].p3);
    for i in 0..4 {
        let next = &corners[(i + 1) % 4];
        path.line_to(next.p0);
        if !degenerate(next) {
            path.curve_to(next.p1, next.p2, next.p3);
        }
    }
    path.close_path();
    path
}

/// The lines that draw a box's borders with rounded corners, each with the
/// index of the side whose stroke draws it (0 top, 1 right, 2 bottom, 3
/// left).
///
/// `sides` gives each side's border as its width and its stroke, or
/// `None` where the side has no border; strokes compared equal join their
/// sides into one line around the corner between them, and four equal ones
/// make a closed line. Each line runs along the middle of its border, the
/// corner's radius less half the border's width on each axis, so that the
/// border's outer edge follows `radii` (fitted by [`fit_radii`]). Where
/// two sides of different strokes meet, each draws its half of the corner;
/// where a rounded side ends at a square corner, its line reaches the edge
/// of the box, as a square box's borders do.
pub fn border_paths<S: PartialEq>(
    width: f64,
    height: f64,
    radii: Radii,
    sides: [Option<(f64, &S)>; 4],
) -> Vec<(BezPath, usize)> {
    let half = |i: usize| sides[i].as_ref().map_or(0.0, |(w, _)| w.max(0.0) / 2.0);
    let (x0, y0, x1, y1) = (half(3), half(0), width - half(1), height - half(2));
    // A corner's radii on each axis, less the half-widths of the borders
    // beside it: the left or right one across, the top or bottom one down.
    let inset = |r: f64, across: f64, down: f64| ((r - across).max(0.0), (r - down).max(0.0));
    let corners = corners(
        (x0, y0, x1, y1),
        [
            inset(radii[0], half(3), half(0)),
            inset(radii[1], half(1), half(0)),
            inset(radii[2], half(1), half(2)),
            inset(radii[3], half(3), half(2)),
        ],
    );
    // Where a side's line starts and ends when it reaches the box's edge.
    let edges = [
        (Point::new(0.0, y0), Point::new(width, y0)),
        (Point::new(x1, 0.0), Point::new(x1, height)),
        (Point::new(width, y1), Point::new(0.0, y1)),
        (Point::new(x0, height), Point::new(x0, 0.0)),
    ];
    let joins = |a: usize, b: usize| match (&sides[a], &sides[b]) {
        (Some((wa, sa)), Some((wb, sb))) => wa == wb && sa == sb,
        _ => false,
    };
    // Each side's part of the line: from the middle of the corner before
    // it to the middle of the corner after it.
    let segment = |i: usize, path: &mut BezPath, first: bool, last: bool| {
        let (before, after) = (&corners[i], &corners[(i + 1) % 4]);
        let (_, tail) = before.subdivide();
        let (head, _) = after.subdivide();
        if first {
            path.move_to(if degenerate(before) {
                if joins((i + 3) % 4, i) {
                    before.p3
                } else {
                    edges[i].0
                }
            } else {
                tail.p0
            });
        }
        if !degenerate(before) {
            path.curve_to(tail.p1, tail.p2, tail.p3);
        }
        if degenerate(after) {
            path.line_to(if last && !joins(i, (i + 1) % 4) {
                edges[i].1
            } else {
                after.p0
            });
        } else {
            path.line_to(after.p0);
            path.curve_to(head.p1, head.p2, head.p3);
        }
    };
    let mut out = Vec::new();
    if (0..4).all(|i| joins(i, (i + 1) % 4)) {
        let mut path = BezPath::new();
        for i in 0..4 {
            segment(i, &mut path, i == 0, false);
        }
        path.close_path();
        out.push((path, 0));
        return out;
    }
    // Runs of sides joined to the next, each starting at a side not joined
    // to the one before it.
    for (start, side) in sides.iter().enumerate() {
        if side.is_none() || joins((start + 3) % 4, start) {
            continue;
        }
        let mut path = BezPath::new();
        let mut i = start;
        loop {
            let next = (i + 1) % 4;
            let more = joins(i, next);
            segment(i, &mut path, i == start, !more);
            if !more {
                break;
            }
            i = next;
        }
        out.push((path, start));
    }
    out
}

/// The corners of the box from `(x0, y0)` to `(x1, y1)` with the radii
/// `(across, down)` each, as curves in the clockwise direction: top-left,
/// top-right, bottom-right, bottom-left.
fn corners(rect: (f64, f64, f64, f64), radii: [(f64, f64); 4]) -> [CubicBez; 4] {
    let (x0, y0, x1, y1) = rect;
    let quarter = |from: Point, corner: Point, to: Point| {
        CubicBez::new(
            from,
            from + (corner - from) * KAPPA,
            to + (corner - to) * KAPPA,
            to,
        )
    };
    let [(a0, d0), (a1, d1), (a2, d2), (a3, d3)] = radii;
    [
        quarter(
            Point::new(x0, y0 + d0),
            Point::new(x0, y0),
            Point::new(x0 + a0, y0),
        ),
        quarter(
            Point::new(x1 - a1, y0),
            Point::new(x1, y0),
            Point::new(x1, y0 + d1),
        ),
        quarter(
            Point::new(x1, y1 - d2),
            Point::new(x1, y1),
            Point::new(x1 - a2, y1),
        ),
        quarter(
            Point::new(x0 + a3, y1),
            Point::new(x0, y1),
            Point::new(x0, y1 - d3),
        ),
    ]
}

/// Whether a corner is square: its curve a point.
fn degenerate(corner: &CubicBez) -> bool {
    corner.p0 == corner.p3
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{PathEl, Shape};

    #[test]
    fn radii_scale_down_together() {
        // Two corners of 30pt on a side of 40pt: everything scales by 2/3.
        let r = fit_radii(40.0, 100.0, [30.0, 30.0, 0.0, 6.0]);
        let f = 40.0 / 60.0;
        assert_eq!(r, [30.0 * f, 30.0 * f, 0.0, 6.0 * f]);
        assert_eq!(
            fit_radii(10.0, 10.0, [-1.0, f64::NAN, 2.0, 2.0]),
            [0.0, 0.0, 2.0, 2.0]
        );
        assert_eq!(fit_radii(0.0, 0.0, [1.0; 4]), [0.0; 4]);
    }

    #[test]
    fn outline_is_closed_and_bounded() {
        let path = rounded_rect(100.0, 40.0, [10.0, 0.0, 20.0, 5.0]);
        let b = path.bounding_box();
        assert!((b.x0 - 0.0).abs() < 1e-9 && (b.x1 - 100.0).abs() < 1e-9);
        assert!((b.y0 - 0.0).abs() < 1e-9 && (b.y1 - 40.0).abs() < 1e-9);
        assert_eq!(path.elements().last(), Some(&PathEl::ClosePath));
        // Three curved corners and four sides.
        let curves = path
            .elements()
            .iter()
            .filter(|e| matches!(e, PathEl::CurveTo(..)))
            .count();
        assert_eq!(curves, 3);
        // A quarter circle of 10pt: the area lost at a corner is
        // r²(1 − π/4).
        let square = rounded_rect(10.0, 10.0, [10.0, 0.0, 0.0, 0.0]);
        let lost = 100.0 - square.area().abs();
        let want = 100.0 * (1.0 - std::f64::consts::FRAC_PI_4);
        assert!((lost - want).abs() < 0.1, "{lost} against {want}");
    }

    #[test]
    fn equal_borders_make_one_closed_line() {
        let s = 1u8;
        let paths = border_paths(100.0, 50.0, [8.0; 4], [Some((2.0, &s)); 4]);
        assert_eq!(paths.len(), 1);
        let (path, side) = &paths[0];
        assert_eq!(*side, 0);
        assert_eq!(path.elements().last(), Some(&PathEl::ClosePath));
        // The line runs along the middle of the border.
        let b = path.bounding_box();
        assert!((b.x0 - 1.0).abs() < 1e-9 && (b.y1 - 49.0).abs() < 1e-9);
    }

    #[test]
    fn a_slice_without_its_top_is_an_open_line() {
        // A slice continued from the page before: no top border, square
        // top corners, rounded bottom ones.
        let s = 1u8;
        let paths = border_paths(
            100.0,
            50.0,
            [0.0, 0.0, 8.0, 8.0],
            [None, Some((2.0, &s)), Some((2.0, &s)), Some((2.0, &s))],
        );
        assert_eq!(paths.len(), 1);
        let (path, side) = &paths[0];
        assert_eq!(*side, 1);
        let els = path.elements();
        assert_eq!(els.first(), Some(&PathEl::MoveTo(Point::new(99.0, 0.0))));
        assert!(matches!(els.last(), Some(PathEl::LineTo(p)) if *p == Point::new(1.0, 0.0)));
    }

    #[test]
    fn different_strokes_split_at_the_corners() {
        let (a, b) = (1u8, 2u8);
        let paths = border_paths(
            100.0,
            50.0,
            [8.0; 4],
            [Some((2.0, &a)), Some((2.0, &b)), Some((2.0, &a)), None],
        );
        let sides: Vec<usize> = paths.iter().map(|(_, s)| *s).collect();
        assert_eq!(sides, vec![0, 1, 2]);
    }
}
