//! Arrow heads and tails (SPEC §9.2: `head`, `tail`, `head-size`).

use kurbo::{BezPath, ParamCurve, ParamCurveArclen, PathEl, PathSeg, Point, Vec2};

use crate::outline::direction;
use crate::{Cap, Join, Line, Mark};

/// The kind of an arrow's head or tail.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum HeadKind {
    /// A filled, swept-back point.
    Stealth,
    /// A filled triangle.
    Triangle,
    /// Two strokes meeting at the end.
    Open,
    /// A stroke across the end.
    Bar,
    /// A filled dot on the end.
    Dot,
}

impl HeadKind {
    /// The kind a stylesheet names.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "stealth" => Self::Stealth,
            "triangle" => Self::Triangle,
            "open" => Self::Open,
            "bar" => Self::Bar,
            "dot" => Self::Dot,
            _ => return None,
        })
    }

    /// The names of every kind, for messages.
    pub const NAMES: [&str; 5] = ["stealth", "triangle", "open", "bar", "dot"];
}

/// A head or tail: its kind and its length along the line, in points.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Head {
    /// The kind.
    pub kind: HeadKind,
    /// The length along the line (for a bar or dot, its width).
    pub size: f64,
}

impl Head {
    /// How far back from the end the line stops, so that it does not show
    /// through the head's point.
    fn setback(&self) -> f64 {
        match self.kind {
            HeadKind::Stealth => self.size * 0.6,
            HeadKind::Triangle => self.size * 0.9,
            HeadKind::Open | HeadKind::Bar | HeadKind::Dot => 0.0,
        }
    }

    /// The marks of the head with its point at `tip`, heading `d`, drawn
    /// in the line's colour and width.
    fn marks(&self, tip: Point, d: Vec2, line: &Line) -> Mark {
        let n = Vec2::new(-d.y, d.x);
        let s = self.size;
        let mut path = BezPath::new();
        let filled = |path| Mark {
            path,
            fill: Some(line.color),
            line: None,
        };
        let stroked = |path, cap| Mark {
            path,
            fill: None,
            line: Some(Line {
                dash: Vec::new(),
                cap,
                join: Join::Miter,
                ..line.clone()
            }),
        };
        match self.kind {
            HeadKind::Stealth => {
                path.move_to(tip);
                path.line_to(tip - d * s + n * (s * 0.4));
                path.line_to(tip - d * (s * 0.7));
                path.line_to(tip - d * s - n * (s * 0.4));
                path.close_path();
                filled(path)
            }
            HeadKind::Triangle => {
                path.move_to(tip);
                path.line_to(tip - d * s + n * (s * 0.35));
                path.line_to(tip - d * s - n * (s * 0.35));
                path.close_path();
                filled(path)
            }
            HeadKind::Open => {
                path.move_to(tip - d * s + n * (s * 0.45));
                path.line_to(tip);
                path.line_to(tip - d * s - n * (s * 0.45));
                stroked(path, Cap::Round)
            }
            HeadKind::Bar => {
                path.move_to(tip + n * (s / 2.0));
                path.line_to(tip - n * (s / 2.0));
                stroked(path, Cap::Butt)
            }
            HeadKind::Dot => {
                let circle = kurbo::Circle::new(tip, s / 2.0);
                filled(kurbo::Shape::to_path(&circle, 0.05))
            }
        }
    }
}

/// The heads of a line drawn as `line`: the line's path shortened where
/// a head covers its end, and the marks of its `head` (at its end) and
/// `tail` (at its start). A path of more than one subpath, or of none,
/// gets no heads.
pub fn arrow_heads(
    path: &BezPath,
    line: &Line,
    head: Option<Head>,
    tail: Option<Head>,
) -> (BezPath, Vec<Mark>) {
    let mut segs: Vec<PathSeg> = path.segments().collect();
    let moves = path
        .elements()
        .iter()
        .filter(|el| matches!(el, PathEl::MoveTo(_)))
        .count();
    let closed = path
        .elements()
        .iter()
        .any(|el| matches!(el, PathEl::ClosePath));
    if segs.is_empty() || moves != 1 || closed || (head.is_none() && tail.is_none()) {
        return (path.clone(), Vec::new());
    }
    let mut marks = Vec::new();
    if let Some(head) = head {
        let last = segs.len() - 1;
        let seg = segs[last];
        let d = direction(&seg, 1.0);
        marks.push(head.marks(seg.end(), d, line));
        segs[last] = shorten(seg, head.setback(), true);
    }
    if let Some(tail) = tail {
        let seg = segs[0];
        let d = direction(&seg, 0.0);
        marks.push(tail.marks(seg.start(), -d, line));
        segs[0] = shorten(seg, tail.setback(), false);
    }
    let mut out = BezPath::new();
    out.move_to(segs[0].start());
    for seg in segs {
        match seg {
            PathSeg::Line(l) => out.line_to(l.p1),
            PathSeg::Quad(q) => out.quad_to(q.p1, q.p2),
            PathSeg::Cubic(c) => out.curve_to(c.p1, c.p2, c.p3),
        }
    }
    (out, marks)
}

/// A segment with `by` points of length cut from its end (or its start),
/// keeping at least a little of it.
fn shorten(seg: PathSeg, by: f64, at_end: bool) -> PathSeg {
    if by <= 0.0 {
        return seg;
    }
    let len = seg.arclen(1e-3);
    if len <= 1e-9 {
        return seg;
    }
    let keep = (len - by).max(len * 0.1);
    if at_end {
        let u = seg.inv_arclen(keep, 1e-3);
        seg.subsegment(0.0..u)
    } else {
        let u = seg.inv_arclen(len - keep, 1e-3);
        seg.subsegment(u..1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rgba;
    use kurbo::ParamCurve;

    fn black() -> Line {
        Line::solid(
            Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            1.0,
        )
    }

    #[test]
    fn stealth_head_shortens_the_line() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((0.0, -20.0));
        let head = Head {
            kind: HeadKind::Stealth,
            size: 5.0,
        };
        let (line, marks) = arrow_heads(&path, &black(), Some(head), None);
        assert_eq!(marks.len(), 1);
        let end = line.segments().last().unwrap().end();
        assert!((end.y + 17.0).abs() < 1e-6, "{end:?}");
        let bounds = marks[0].bounds().unwrap();
        assert!((bounds.y0 + 20.0).abs() < 1e-6);
        assert!((bounds.y1 + 15.0).abs() < 1e-6);
        assert!((bounds.width() - 4.0).abs() < 1e-6);
    }

    #[test]
    fn closed_paths_take_no_heads() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((10.0, 0.0));
        path.close_path();
        let head = Head {
            kind: HeadKind::Open,
            size: 4.0,
        };
        let (_, marks) = arrow_heads(&path, &black(), Some(head), Some(head));
        assert!(marks.is_empty());
    }

    #[test]
    fn tails_point_backwards() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((10.0, 0.0));
        let tail = Head {
            kind: HeadKind::Triangle,
            size: 4.0,
        };
        let (line, marks) = arrow_heads(&path, &black(), None, Some(tail));
        let start = line.segments().next().unwrap().start();
        assert!((start.x - 3.6).abs() < 1e-6);
        let b = marks[0].bounds().unwrap();
        assert!(b.x0.abs() < 1e-9 && (b.x1 - 4.0).abs() < 1e-9);
    }
}
