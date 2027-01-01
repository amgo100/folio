//! The graphic primitives of Folio (SPEC §9): the geometry of drawings in
//! page coordinates, arrow heads, hatching, symbols, axis ticks, graph
//! paper and the placement of labels, and the outlines of boxes with rounded corners.
//!
//! This crate knows nothing of styles, fonts or fragments. The core reads
//! a drawing's primitives and their computed styles, asks this crate for
//! the [`Mark`]s that draw them and for the places of their labels, and
//! lowers the result to fragments. Every coordinate here is in points,
//! with `y` growing downwards as on a page; a drawing's own coordinates,
//! with `y` growing upwards, reach page coordinates through a [`Frame`].
//!
//! Floating-point maths goes through `libm` and the patched `kurbo`
//! (SPEC §2.4), so a drawing gives the same marks on every platform.

#![forbid(unsafe_code)]

mod cut;
mod grid;
mod hatch;
mod head;
mod label;
mod outline;
mod rounded;
mod symbol;

pub use self::cut::{clip_band, stroke_outline};
pub use self::grid::{GridPaper, MAX_LINES as MAX_GRID_LINES};
pub use self::hatch::{MAX_LINES as MAX_HATCH_LINES, hatch};
pub use self::head::{Head, HeadKind, arrow_heads};
pub use self::label::{LabelRequest, Placed, Side, crossings, place_labels};
pub use self::outline::{Geometry, point_at, smooth};
pub use self::rounded::{Radii, border_paths, fit_radii, is_square, rounded_rect};
pub use self::symbol::{SymbolKind, sign, symbol};

pub use kurbo::{BezPath, PathEl, Point, Rect, Size, Vec2};

/// How a drawing's coordinates map to the page: a unit of `x` is
/// `unit_x` points to the right, a unit of `y` `unit_y` points up.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Frame {
    /// Points per unit of `x`.
    pub unit_x: f64,
    /// Points per unit of `y`.
    pub unit_y: f64,
}

impl Frame {
    /// A frame with the same unit on both axes.
    pub fn uniform(unit: f64) -> Self {
        Self {
            unit_x: unit,
            unit_y: unit,
        }
    }

    /// A point of the drawing on the page.
    pub fn point(&self, x: f64, y: f64) -> Point {
        Point::new(x * self.unit_x, -y * self.unit_y)
    }
}

/// An sRGB colour with straight alpha.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Rgba {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Opacity: 0 is transparent, 255 opaque.
    pub a: u8,
}

/// The shape at the open ends of a stroked path.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum Cap {
    /// Square, ending at the end point.
    #[default]
    Butt,
    /// Rounded.
    Round,
    /// Square, extending past the end point by half the width.
    Square,
}

/// The shape at the corners of a stroked path.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum Join {
    /// Pointed.
    #[default]
    Miter,
    /// Rounded.
    Round,
    /// Cut off.
    Bevel,
}

/// How a path's outline is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Its colour.
    pub color: Rgba,
    /// Its width, in points.
    pub width: f64,
    /// Dash and gap lengths, alternating; empty for a solid line.
    pub dash: Vec<f64>,
    /// The shape of open ends.
    pub cap: Cap,
    /// The shape of corners.
    pub join: Join,
}

impl Line {
    /// A solid line with butt caps and miter joins.
    pub fn solid(color: Rgba, width: f64) -> Self {
        Self {
            color,
            width,
            dash: Vec::new(),
            cap: Cap::Butt,
            join: Join::Miter,
        }
    }
}

/// A path drawn with a fill, an outline or both: what a primitive becomes.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    /// The geometry, in page coordinates.
    pub path: BezPath,
    /// The fill, if any.
    pub fill: Option<Rgba>,
    /// The outline, if any.
    pub line: Option<Line>,
}

impl Mark {
    /// The area the mark covers: its path's bounds, grown by half its
    /// line's width. `None` for an empty path.
    pub fn bounds(&self) -> Option<Rect> {
        if self.path.elements().is_empty() {
            return None;
        }
        let rect = kurbo::Shape::bounding_box(&self.path);
        let grow = self.line.as_ref().map_or(0.0, |l| l.width / 2.0);
        Some(rect.inflate(grow, grow))
    }

    /// The straight pieces of its outline, each with the clearance a label
    /// keeps from it (half the line's width), for label placement. A mark
    /// without an outline has none: labels may sit on fills.
    pub fn obstacles(&self) -> Vec<(Point, Point, f64)> {
        let Some(line) = &self.line else {
            return Vec::new();
        };
        segments(&self.path)
            .into_iter()
            .map(|(a, b)| (a, b, line.width / 2.0))
            .collect()
    }
}

/// The straight pieces of a path, its curves flattened.
pub(crate) fn segments(path: &BezPath) -> Vec<(Point, Point)> {
    let mut out = Vec::new();
    let mut start = Point::ZERO;
    let mut last = Point::ZERO;
    kurbo::flatten(path.elements().iter().copied(), 0.1, |el| match el {
        PathEl::MoveTo(p) => {
            start = p;
            last = p;
        }
        PathEl::LineTo(p) => {
            out.push((last, p));
            last = p;
        }
        PathEl::ClosePath => {
            if last != start {
                out.push((last, start));
            }
            last = start;
        }
        // `flatten` gives only lines.
        _ => {}
    });
    out
}

/// The length of a vector, without the platform's maths library.
pub(crate) fn length(v: Vec2) -> f64 {
    (v.x * v.x + v.y * v.y).sqrt()
}

/// A vector of length one in the direction of `v`, or `fallback` for a
/// vector of no length.
pub(crate) fn unit(v: Vec2, fallback: Vec2) -> Vec2 {
    let len = length(v);
    if len > 1e-9 { v / len } else { fallback }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_flips_y() {
        let frame = Frame::uniform(10.0);
        assert_eq!(frame.point(1.0, 2.0), Point::new(10.0, -20.0));
    }

    #[test]
    fn bounds_grow_by_half_the_line() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((10.0, 0.0));
        let mark = Mark {
            path,
            fill: None,
            line: Some(Line::solid(
                Rgba {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 255,
                },
                2.0,
            )),
        };
        assert_eq!(mark.bounds(), Some(Rect::new(-1.0, -1.0, 11.0, 1.0)));
        assert_eq!(mark.obstacles().len(), 1);
    }
}
