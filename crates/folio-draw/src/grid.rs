//! Graph paper (SPEC §9.1: `grid-paper`): the lines of a grid of three
//! tiers, minor, medium and major, across whole squares of the smallest.

use kurbo::{BezPath, Point};

/// The most lines one sheet of graph paper takes, so that a tiny spacing
/// cannot make a drawing of millions of paths.
pub const MAX_LINES: usize = 2000;

/// How near, as a part of a square, a length is to a whole number of
/// squares to count as one, so that rounding loses no line.
const NEAR: f64 = 1.0e-6;

/// A sheet of graph paper: its lines lie on multiples of its tiers'
/// spacings from `from`, towards `to`.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct GridPaper {
    /// The corner its lines are counted from.
    pub from: Point,
    /// The corner across it, which it reaches as nearly as whole squares
    /// of its smallest tier do.
    pub to: Point,
    /// The spacing of each tier in points, lightest first; `None` for a
    /// tier it does not have.
    pub spacings: [Option<f64>; 3],
    /// Whether each tier is drawn. The lines of one that is not are drawn
    /// by the next lighter tier that has them.
    pub drawn: [bool; 3],
}

impl GridPaper {
    /// The lines of each tier, lightest first: down the sheet, then across
    /// it. A line that several tiers have is the heaviest's alone, so the
    /// far edges are of the tier that falls there. Empty where not one
    /// whole square fits, and `None` where the sheet would take more than
    /// [`MAX_LINES`] lines.
    pub fn lines(&self) -> Option<[BezPath; 3]> {
        let mut out = [BezPath::new(), BezPath::new(), BezPath::new()];
        let spacings = self
            .spacings
            .map(|s| s.filter(|s| s.is_finite() && *s > 0.0));
        let Some(square) = spacings.iter().flatten().copied().reduce(f64::min) else {
            return Some(out);
        };
        let d = self.to - self.from;
        let whole = |length: f64| libm::floor(length.abs() / square + NEAR);
        let (across, down) = (whole(d.x), whole(d.y));
        if !across.is_finite() || !down.is_finite() {
            return None;
        }
        if across < 1.0 || down < 1.0 {
            return Some(out);
        }
        let (width, height) = (across * square, down * square);
        let (sx, sy) = (1.0_f64.copysign(d.x), 1.0_f64.copysign(d.y));
        // How many squares of a tier a length holds.
        let count = |length: f64, spacing: f64| libm::floor(length / spacing + NEAR);
        let tiers = || {
            spacings
                .iter()
                .enumerate()
                .filter_map(|(i, s)| Some((i, (*s)?)))
                .filter(|(i, _)| self.drawn[*i])
        };
        let total: f64 = tiers()
            .map(|(_, s)| count(width, s) + count(height, s) + 2.0)
            .sum();
        if total > MAX_LINES as f64 {
            return None;
        }
        for (tier, spacing) in tiers() {
            // Whether a heavier tier has a line there too.
            let taken = |at: f64| {
                tiers().any(|(i, s)| {
                    let n = at / s;
                    i > tier && (n - libm::round(n)).abs() < NEAR
                })
            };
            let places = |length: f64| {
                (0..=count(length, spacing) as usize)
                    .map(|k| k as f64 * spacing)
                    .filter(|at| !taken(*at))
                    .collect::<Vec<_>>()
            };
            let path = &mut out[tier];
            for x in places(width) {
                let x = self.from.x + sx * x;
                path.move_to((x, self.from.y));
                path.line_to((x, self.from.y + sy * height));
            }
            for y in places(height) {
                let y = self.from.y + sy * y;
                path.move_to((self.from.x, y));
                path.line_to((self.from.x + sx * width, y));
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{PathEl, Shape};

    fn paper(w: f64, h: f64) -> GridPaper {
        GridPaper {
            from: Point::ZERO,
            to: Point::new(w, h),
            spacings: [Some(2.0), Some(10.0), Some(20.0)],
            drawn: [true; 3],
        }
    }

    /// The places of a path's lines down the sheet, and across it.
    fn places(path: &BezPath) -> (Vec<f64>, Vec<f64>) {
        let (mut down, mut across) = (Vec::new(), Vec::new());
        let mut last = Point::ZERO;
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) => last = p,
                PathEl::LineTo(p) if p.x == last.x => down.push(p.x),
                PathEl::LineTo(p) => across.push(p.y),
                _ => {}
            }
        }
        (down, across)
    }

    #[test]
    fn a_line_is_drawn_once_by_its_heaviest_tier() {
        let [minor, medium, major] = paper(30.0, 24.0).lines().unwrap();
        assert_eq!(places(&major), (vec![0.0, 20.0], vec![0.0, 20.0]));
        // The far edges: a medium line at 30, a minor one at 24.
        assert_eq!(places(&medium), (vec![10.0, 30.0], vec![10.0]));
        let (down, across) = places(&minor);
        assert_eq!(down.len(), 16 - 4);
        assert_eq!(across.len(), 13 - 3);
        assert_eq!(across.last(), Some(&24.0));
    }

    #[test]
    fn only_whole_squares_are_drawn_from_the_first_corner() {
        let [minor, _, major] = paper(-21.5, 21.5).lines().unwrap();
        assert_eq!(places(&major).0, [0.0, -20.0]);
        let bounds = minor.bounding_box();
        assert_eq!((bounds.x0, bounds.y1), (-20.0, 20.0));
        // Less than a square, nothing.
        assert!(
            paper(1.9, 30.0)
                .lines()
                .unwrap()
                .iter()
                .all(|p| p.elements().is_empty())
        );
    }

    #[test]
    fn a_tier_not_drawn_leaves_its_lines_to_a_lighter_one() {
        let mut sheet = paper(20.0, 20.0);
        sheet.drawn = [true, true, false];
        let [_, medium, major] = sheet.lines().unwrap();
        assert!(major.elements().is_empty());
        assert_eq!(places(&medium).0, [0.0, 10.0, 20.0]);
        // The squares are the smallest tier's, drawn or not.
        let mut sheet = paper(24.0, 24.0);
        sheet.drawn = [false, true, true];
        let [_, medium, _] = sheet.lines().unwrap();
        assert_eq!(medium.bounding_box().x1, 24.0);
    }

    #[test]
    fn a_sheet_of_too_many_lines_is_none() {
        let mut sheet = paper(20.0, 20.0);
        sheet.spacings[0] = Some(0.001);
        assert_eq!(sheet.lines(), None);
        sheet.spacings = [None; 3];
        assert!(sheet.lines().is_some());
        sheet.spacings = [Some(1.0e-320), None, None];
        assert_eq!(sheet.lines(), None);
    }
}
