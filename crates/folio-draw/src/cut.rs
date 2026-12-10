//! Cutting outlines at horizontal lines (SPEC §5.3): a backdrop drawn on a
//! slice of a block broken across pages keeps only what falls between the
//! slice's breaks, cut at the break lines and nowhere else.
//!
//! A fill is clipped exactly, its curves split where they cross a line; a
//! stroke is first expanded into the outline it paints, with its caps,
//! joins and dashes, and that outline is clipped as a fill. So a cut shape
//! paints what the uncut shape paints within the band, whatever its stroke,
//! and what it paints outside the band is gone.

use kurbo::{BezPath, CubicBez, Line, ParamCurve, PathEl, PathSeg, Point, QuadBez};

use crate::{Cap, Join};

/// How close to a segment's end a crossing counts as at the end.
const EPS: f64 = 1e-9;

/// The tolerance of an expanded stroke, in points: far below what a page
/// shows.
const TOLERANCE: f64 = 0.01;

/// The length given to a dash of no length, in points, whose caps alone
/// show: far below what a page shows.
const DOT: f64 = 0.001;

/// The part of the region `path` fills (its subpaths closed) that lies
/// between `top` and `bottom`, with `y` downwards: at or below `top` where
/// it is given and at or above `bottom` where it is given. The cut edges
/// run along the lines; subpaths that fall outside are left out, and the
/// fill rule of the original applies to the result.
pub fn clip_band(path: &BezPath, top: Option<f64>, bottom: Option<f64>) -> BezPath {
    let mut out = path.clone();
    if let Some(top) = top {
        out = clip_half(&out, top, true);
    }
    if let Some(bottom) = bottom {
        out = clip_half(&out, bottom, false);
    }
    out
}

/// The outline a stroke of `width` with `cap`, `join`, `miter_limit` and
/// the dash pattern `dash` (lengths and offset, empty for a solid line)
/// paints along `path`: a region to fill with the non-zero rule.
pub fn stroke_outline(
    path: &BezPath,
    width: f64,
    cap: Cap,
    join: Join,
    miter_limit: f64,
    dash: (&[f64], f64),
) -> BezPath {
    let cap = match cap {
        Cap::Butt => kurbo::Cap::Butt,
        Cap::Round => kurbo::Cap::Round,
        Cap::Square => kurbo::Cap::Square,
    };
    let join = match join {
        Join::Miter => kurbo::Join::Miter,
        Join::Round => kurbo::Join::Round,
        Join::Bevel => kurbo::Join::Bevel,
    };
    let mut style = kurbo::Stroke::new(width)
        .with_caps(cap)
        .with_join(join)
        .with_miter_limit(miter_limit);
    let (pattern, offset) = dash;
    if !pattern.is_empty() && pattern.iter().any(|d| *d > 0.0) {
        // A dash of no length paints only its caps, the dots of a dotted
        // line, but the stroker leaves such a dash out: it gets a length
        // too small to show, taken from the gap after it.
        let mut pattern: Vec<f64> = pattern.to_vec();
        if pattern.len() % 2 == 1 {
            let again = pattern.clone();
            pattern.extend(again);
        }
        for i in (0..pattern.len()).step_by(2) {
            if pattern[i] <= 0.0 {
                let take = DOT.min(pattern[i + 1] / 2.0);
                pattern[i] = take;
                pattern[i + 1] -= take;
            }
        }
        style = style.with_dashes(offset, pattern);
    }
    kurbo::stroke(
        path.elements().iter().copied(),
        &style,
        &kurbo::StrokeOpts::default(),
        TOLERANCE,
    )
}

/// The part of the region `path` fills on one side of the line `y = at`:
/// below it (`y >= at`) where `below`, else above it.
fn clip_half(path: &BezPath, at: f64, below: bool) -> BezPath {
    let inside = |y: f64| if below { y >= at } else { y <= at };
    let mut all = BezPath::new();
    for subpath in subpaths(path) {
        // The subpath's segments, split where they cross the line.
        let mut out = BezPath::new();
        let mut started = false;
        let mut pen: Option<Point> = None;
        for seg in &subpath {
            for piece in split(*seg, at) {
                if !inside(piece.eval(0.5).y) {
                    continue;
                }
                let start = piece.start();
                match pen {
                    None => {
                        out.move_to(start);
                        started = true;
                    }
                    // From where the subpath left the side to where it
                    // comes back: along the line.
                    Some(p) if p != start => out.line_to(start),
                    Some(_) => {}
                }
                push(&mut out, piece);
                pen = Some(piece.end());
            }
        }
        // What only runs along the line fills nothing.
        let on_line = out.elements().iter().all(|el| match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => (p.y - at).abs() < EPS,
            PathEl::QuadTo(c, p) => (c.y - at).abs() < EPS && (p.y - at).abs() < EPS,
            PathEl::CurveTo(c1, c2, p) => {
                (c1.y - at).abs() < EPS && (c2.y - at).abs() < EPS && (p.y - at).abs() < EPS
            }
            PathEl::ClosePath => true,
        });
        if started && !on_line {
            out.close_path();
            all.extend(out);
        }
    }
    all
}

/// The segments of each subpath of `path`, each closed with a line back to
/// its start where it does not end there.
fn subpaths(path: &BezPath) -> Vec<Vec<PathSeg>> {
    let mut out: Vec<Vec<PathSeg>> = Vec::new();
    let mut current: Vec<PathSeg> = Vec::new();
    let mut start = Point::ZERO;
    let mut last = Point::ZERO;
    let mut finish = |current: &mut Vec<PathSeg>, start: Point, last: Point| {
        if current.is_empty() {
            return;
        }
        if last != start {
            current.push(PathSeg::Line(Line::new(last, start)));
        }
        out.push(std::mem::take(current));
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                finish(&mut current, start, last);
                start = p;
                last = p;
            }
            PathEl::LineTo(p) => {
                current.push(PathSeg::Line(Line::new(last, p)));
                last = p;
            }
            PathEl::QuadTo(c, p) => {
                current.push(PathSeg::Quad(QuadBez::new(last, c, p)));
                last = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                current.push(PathSeg::Cubic(CubicBez::new(last, c1, c2, p)));
                last = p;
            }
            PathEl::ClosePath => {
                finish(&mut current, start, last);
                last = start;
            }
        }
    }
    finish(&mut current, start, last);
    out
}

/// `seg` split at every parameter where it crosses `y = at`, each crossing
/// set exactly on the line.
fn split(seg: PathSeg, at: f64) -> Vec<PathSeg> {
    let mut ts: Vec<f64> = crossings(seg, at)
        .into_iter()
        .filter(|t| *t > EPS && *t < 1.0 - EPS)
        .collect();
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|a, b| (*a - *b).abs() < EPS);
    let mut pieces = Vec::with_capacity(ts.len() + 1);
    let mut from = 0.0;
    for &t in ts.iter().chain(std::iter::once(&1.0)) {
        let mut piece = seg.subsegment(from..t);
        if from > 0.0 {
            piece = with_start_y(piece, at);
        }
        if t < 1.0 {
            piece = with_end_y(piece, at);
        }
        pieces.push(piece);
        from = t;
    }
    pieces
}

/// The parameters at which `seg` meets `y = at`.
fn crossings(seg: PathSeg, at: f64) -> Vec<f64> {
    match seg {
        PathSeg::Line(l) => {
            let dy = l.p1.y - l.p0.y;
            if dy == 0.0 {
                Vec::new()
            } else {
                vec![(at - l.p0.y) / dy]
            }
        }
        PathSeg::Quad(q) => {
            // y(t) = a t² + b t + c.
            let (y0, y1, y2) = (q.p0.y, q.p1.y, q.p2.y);
            let a = y0 - 2.0 * y1 + y2;
            let b = 2.0 * (y1 - y0);
            let c = y0 - at;
            kurbo::common::solve_quadratic(c, b, a).to_vec()
        }
        PathSeg::Cubic(c) => {
            // y(t) = a t³ + b t² + c t + d.
            let (y0, y1, y2, y3) = (c.p0.y, c.p1.y, c.p2.y, c.p3.y);
            let a = -y0 + 3.0 * y1 - 3.0 * y2 + y3;
            let b = 3.0 * y0 - 6.0 * y1 + 3.0 * y2;
            let cc = 3.0 * (y1 - y0);
            let d = y0 - at;
            kurbo::common::solve_cubic(d, cc, b, a).to_vec()
        }
    }
}

/// `seg` with its start moved onto `y = at`.
fn with_start_y(seg: PathSeg, at: f64) -> PathSeg {
    match seg {
        PathSeg::Line(mut l) => {
            l.p0.y = at;
            PathSeg::Line(l)
        }
        PathSeg::Quad(mut q) => {
            q.p0.y = at;
            PathSeg::Quad(q)
        }
        PathSeg::Cubic(mut c) => {
            c.p0.y = at;
            PathSeg::Cubic(c)
        }
    }
}

/// `seg` with its end moved onto `y = at`.
fn with_end_y(seg: PathSeg, at: f64) -> PathSeg {
    match seg {
        PathSeg::Line(mut l) => {
            l.p1.y = at;
            PathSeg::Line(l)
        }
        PathSeg::Quad(mut q) => {
            q.p2.y = at;
            PathSeg::Quad(q)
        }
        PathSeg::Cubic(mut c) => {
            c.p3.y = at;
            PathSeg::Cubic(c)
        }
    }
}

/// Appends `seg` to `out`, whose pen stands at its start.
fn push(out: &mut BezPath, seg: PathSeg) {
    match seg {
        PathSeg::Line(l) => out.line_to(l.p1),
        PathSeg::Quad(q) => out.quad_to(q.p1, q.p2),
        PathSeg::Cubic(c) => out.curve_to(c.p1, c.p2, c.p3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> BezPath {
        kurbo::Rect::new(x0, y0, x1, y1).to_path(0.1)
    }

    #[test]
    fn a_rectangle_is_cut_to_the_band() {
        let cut = clip_band(&rect(0.0, 0.0, 10.0, 100.0), Some(30.0), Some(60.0));
        let bounds = cut.bounding_box();
        assert_eq!(
            (bounds.x0, bounds.y0, bounds.x1, bounds.y1),
            (0.0, 30.0, 10.0, 60.0)
        );
        assert!((cut.area().abs() - 300.0).abs() < 1e-9);
    }

    #[test]
    fn an_open_side_keeps_what_lies_beyond_the_box() {
        // A tab above the box: only a band with no top keeps it.
        let tab = rect(0.0, -12.0, 20.0, 0.0);
        assert!(clip_band(&tab, None, Some(50.0)).area().abs() > 239.0);
        assert!(clip_band(&tab, Some(0.0), Some(50.0)).elements().is_empty());
    }

    #[test]
    fn a_circle_is_cut_through_its_curves() {
        let circle = kurbo::Circle::new((0.0, 0.0), 10.0).to_path(1e-6);
        let half = clip_band(&circle, Some(0.0), None);
        let area = std::f64::consts::PI * 100.0 / 2.0;
        assert!((half.area().abs() - area).abs() < 0.01, "{}", half.area());
        let b = half.bounding_box();
        assert!(b.y0.abs() < 1e-9 && (b.y1 - 10.0).abs() < 1e-6);
    }

    #[test]
    fn a_dotted_line_keeps_its_dots() {
        // Dots: dashes of no length with round caps, as a dotted style
        // draws them.
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((0.0, 40.0));
        let dots = stroke_outline(&line, 2.0, Cap::Round, Join::Round, 4.0, (&[0.0, 4.0], 0.0));
        let cut = clip_band(&dots, Some(10.0), None);
        // Seven or eight dots of 2pt across below the line.
        let area = cut.area().abs();
        assert!(area > 6.0 * std::f64::consts::PI * 0.9, "{area}");
    }

    #[test]
    fn a_stroked_frame_is_open_at_the_break() {
        // A frame's outline, 1pt wide: cut below its top, it keeps its two
        // sides and its foot, and nothing above the line.
        let frame = rect(0.0, 0.0, 50.0, 80.0);
        let outline = stroke_outline(&frame, 1.0, Cap::Butt, Join::Miter, 4.0, (&[], 0.0));
        let cut = clip_band(&outline, Some(40.0), None);
        let b = cut.bounding_box();
        assert!((b.y0 - 40.0).abs() < 1e-9, "{b:?}");
        assert!((b.y1 - 80.5).abs() < 0.02, "{b:?}");
        // Two sides of 40pt and a foot of 51pt, 1pt wide; the expanded
        // outline overlaps itself at the corners, which its signed area
        // counts twice.
        assert!((129.0..132.0).contains(&cut.area().abs()), "{}", cut.area());
    }
}
