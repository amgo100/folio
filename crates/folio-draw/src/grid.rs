//! Graph paper (SPEC §9.1: `grid-paper`, `background-grid`): the lines of
//! a grid of any number of levels.

use kurbo::{BezPath, Point};

/// The most lines one grid takes, so that a tiny spacing cannot make a
/// drawing of millions of paths: three levels from 0.5 mm on a page of the
/// largest size have fewer.
pub const MAX_LINES: usize = 50_000;

/// How near, as a part of a square, a length is to a whole number of
/// squares to count as one, so that rounding loses no line.
const NEAR: f64 = 1.0e-6;

/// A grid: the lines of each level lie on multiples of its spacing from
/// `from`, towards `to`.
#[derive(Debug, Clone, PartialEq)]
pub struct GridPaper {
    /// The corner its lines are counted from.
    pub from: Point,
    /// The corner across it.
    pub to: Point,
    /// How far apart each level's lines are, finest first.
    pub spacings: Vec<f64>,
    /// Whether it fills the box between its corners, its lines cut at the
    /// far sides wherever they fall in a square, as a background does;
    /// else it is whole squares of its finest level, as many as fit.
    pub fill: bool,
}

impl GridPaper {
    /// The lines of each level, finest first: down the grid, then across
    /// it. A line that several levels have is the coarsest's alone, so the
    /// far edges of whole squares are of the level that falls there. Empty
    /// where not one whole square fits, and `None` where the grid would
    /// take more than [`MAX_LINES`] lines.
    pub fn lines(&self) -> Option<Vec<BezPath>> {
        let mut out = vec![BezPath::new(); self.spacings.len()];
        let levels: Vec<(usize, f64)> = self
            .spacings
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, s)| s.is_finite() && *s > 0.0)
            .collect();
        let Some(square) = levels.iter().map(|(_, s)| *s).reduce(f64::min) else {
            return Some(out);
        };
        let d = self.to - self.from;
        if !d.x.is_finite() || !d.y.is_finite() {
            return None;
        }
        // How many squares of a level a length holds.
        let count = |length: f64, spacing: f64| libm::floor(length / spacing + NEAR);
        let (width, height) = if self.fill {
            (d.x.abs(), d.y.abs())
        } else {
            (
                count(d.x.abs(), square) * square,
                count(d.y.abs(), square) * square,
            )
        };
        if width <= 0.0 || height <= 0.0 {
            return Some(out);
        }
        let (sx, sy) = (1.0_f64.copysign(d.x), 1.0_f64.copysign(d.y));
        let total: f64 = levels
            .iter()
            .map(|(_, s)| count(width, *s) + count(height, *s) + 2.0)
            .sum();
        if total > MAX_LINES as f64 {
            return None;
        }
        for (n, &(level, spacing)) in levels.iter().enumerate() {
            // Whether a coarser level has a line there too.
            let taken = |at: f64| {
                levels[n + 1..].iter().any(|(_, s)| {
                    let n = at / s;
                    (n - libm::round(n)).abs() < NEAR
                })
            };
            let places = |length: f64| {
                (0..=count(length, spacing) as usize)
                    .map(|k| k as f64 * spacing)
                    .filter(|at| !taken(*at))
                    .collect::<Vec<_>>()
            };
            let path = &mut out[level];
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
            spacings: vec![2.0, 10.0, 20.0],
            fill: false,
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
    fn a_line_is_drawn_once_by_its_coarsest_level() {
        let lines = paper(30.0, 24.0).lines().unwrap();
        let [minor, medium, major] = lines.as_slice() else {
            panic!()
        };
        assert_eq!(places(major), (vec![0.0, 20.0], vec![0.0, 20.0]));
        // The far edges: a medium line at 30, a minor one at 24.
        assert_eq!(places(medium), (vec![10.0, 30.0], vec![10.0]));
        let (down, across) = places(minor);
        assert_eq!(down.len(), 16 - 4);
        assert_eq!(across.len(), 13 - 3);
        assert_eq!(across.last(), Some(&24.0));
    }

    #[test]
    fn only_whole_squares_are_drawn_from_the_first_corner() {
        let lines = paper(-21.5, 21.5).lines().unwrap();
        let (minor, major) = (&lines[0], &lines[2]);
        assert_eq!(places(major).0, [0.0, -20.0]);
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
    fn a_grid_that_fills_its_box_runs_to_its_sides() {
        let mut sheet = paper(23.0, 11.0);
        (sheet.spacings, sheet.fill) = (vec![5.0], true);
        let lines = sheet.lines().unwrap();
        assert_eq!(
            places(&lines[0]),
            (vec![0.0, 5.0, 10.0, 15.0, 20.0], vec![0.0, 5.0, 10.0])
        );
        let bounds = lines[0].bounding_box();
        assert_eq!((bounds.x1, bounds.y1), (23.0, 11.0));
    }

    #[test]
    fn a_sheet_of_too_many_lines_is_none() {
        let mut sheet = paper(20.0, 20.0);
        sheet.spacings[0] = 0.0005;
        assert_eq!(sheet.lines(), None);
        sheet.spacings.clear();
        assert!(sheet.lines().is_some());
        sheet.spacings = vec![1.0e-320];
        assert_eq!(sheet.lines(), None);
    }
}
