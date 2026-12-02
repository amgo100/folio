//! Hatching (SPEC §9.2: `hatch`): parallel lines across a closed outline.

use kurbo::{BezPath, Point, Vec2};

use crate::segments;

/// The most hatch lines one outline takes, so that a tiny spacing cannot
/// make a drawing of millions of paths.
pub const MAX_LINES: usize = 2000;

/// Lines `spacing` points apart at `angle` radians (anticlockwise from
/// the right, as on the page) across the inside of `outline`, by the
/// even-odd rule. The lines lie on multiples of `spacing` from the
/// page's origin along their normal, so neighbouring shapes hatch in
/// step. Empty for a spacing that is not positive.
pub fn hatch(outline: &BezPath, angle: f64, spacing: f64) -> BezPath {
    let mut out = BezPath::new();
    if spacing.is_nan() || spacing <= 0.0 || !spacing.is_finite() {
        return out;
    }
    // Page `y` grows downwards, so an angle anticlockwise on the page is
    // a negative one in its coordinates.
    let (sin, cos) = (libm::sin(-angle), libm::cos(-angle));
    let dir = Vec2::new(cos, sin);
    let normal = Vec2::new(-sin, cos);
    let edges = segments(outline);
    if edges.is_empty() {
        return out;
    }
    // In the rotated frame, `u` runs along the lines and `v` across them.
    let to_uv = |p: Point| (p.to_vec2().dot(dir), p.to_vec2().dot(normal));
    let edges: Vec<((f64, f64), (f64, f64))> = edges
        .into_iter()
        .map(|(a, b)| (to_uv(a), to_uv(b)))
        .collect();
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for ((_, va), (_, vb)) in &edges {
        lo = lo.min(va.min(*vb));
        hi = hi.max(va.max(*vb));
    }
    let first = libm::ceil(lo / spacing);
    let last = libm::floor(hi / spacing);
    if !(first.is_finite() && last.is_finite()) || last - first > MAX_LINES as f64 {
        return out;
    }
    let mut k = first;
    while k <= last {
        let v = k * spacing;
        let mut us: Vec<f64> = edges
            .iter()
            .filter_map(|((ua, va), (ub, vb))| {
                // Half-open, so a line through a corner counts it once.
                let crosses = (*va <= v && v < *vb) || (*vb <= v && v < *va);
                crosses.then(|| ua + (v - va) / (vb - va) * (ub - ua))
            })
            .collect();
        us.sort_by(f64::total_cmp);
        for pair in us.chunks_exact(2) {
            if pair[1] - pair[0] > 1e-9 {
                out.move_to((dir * pair[0] + normal * v).to_point());
                out.line_to((dir * pair[1] + normal * v).to_point());
            }
        }
        k += 1.0;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::ParamCurve;

    fn square() -> BezPath {
        kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, 10.0, 10.0), 0.1)
    }

    #[test]
    fn horizontal_hatch_of_a_square() {
        let lines = hatch(&square(), 0.0, 2.0);
        // Lines at v = 0, 2, 4, 6, 8 (10 is the closing edge, half-open).
        let count = lines.segments().count();
        assert_eq!(count, 5);
        for seg in lines.segments() {
            assert!((seg.start().x - 0.0).abs() < 1e-9);
            assert!((seg.end().x - 10.0).abs() < 1e-9);
        }
    }

    #[test]
    fn diagonal_hatch_stays_inside() {
        let lines = hatch(&square(), std::f64::consts::FRAC_PI_4, 1.5);
        assert!(lines.segments().count() > 5);
        for seg in lines.segments() {
            for p in [seg.start(), seg.end()] {
                assert!(p.x > -1e-6 && p.x < 10.0 + 1e-6 && p.y > -1e-6 && p.y < 10.0 + 1e-6);
            }
        }
    }

    #[test]
    fn no_spacing_no_lines() {
        assert!(hatch(&square(), 0.0, 0.0).elements().is_empty());
        assert!(hatch(&square(), 0.0, 1e-9).elements().is_empty());
    }
}
