//! The baseline grid of a page as a preview shows it (SPEC §7.3): the
//! grid's lines, and the body's lines that are off it.

use crate::Page;

/// How far a baseline may be from a grid line and still stand on it, in
/// points: what rounding leaves.
const TOLERANCE: f32 = 0.01;

/// A page's baseline grid as an overlay draws it ([`grid_overlay`]), in
/// points from the page's top-left corner.
#[derive(Debug, Clone, PartialEq)]
pub struct GridOverlay {
    /// The distance between two lines of the grid.
    pub step: f32,
    /// Where its first line stands, from the page's top: the body's top
    /// and the grid's offset (`grid-offset`).
    pub first: f32,
    /// The area its lines cross, `[x, y, width, height]`: the body, and
    /// the margin column, which shares the grid.
    pub rect: [f32; 4],
    /// The baselines of the body's lines of text that are not on a grid
    /// line, from the page's top, in order ([`Page::baselines`]).
    pub off: Vec<f32>,
}

/// The baseline grid of a page and the body's lines off it, or `None` for
/// a page whose master has no grid (SPEC §7.3).
pub fn grid_overlay(page: &Page) -> Option<GridOverlay> {
    let master = &page.master;
    let grid = master.grid?;
    let step = grid.step.to_pt() as f32;
    let body = master.body;
    let first = (body.origin.y + grid.offset).to_pt() as f32;
    let mut left = body.origin.x.to_pt() as f32;
    let mut right = (body.origin.x + body.size.width).to_pt() as f32;
    if let Some(column) = master.margin_column() {
        left = left.min(column.origin.x.to_pt() as f32);
        right = right.max((column.origin.x + column.size.width).to_pt() as f32);
    }
    let rect = [
        left,
        body.origin.y.to_pt() as f32,
        right - left,
        body.size.height.to_pt() as f32,
    ];
    let off = page
        .baselines
        .iter()
        .map(|b| b.to_pt() as f32)
        .filter(|&b| !on_grid(b, first, step))
        .collect();
    Some(GridOverlay {
        step,
        first,
        rect,
        off,
    })
}

/// Whether `y` stands on a line of the grid whose first line is at
/// `first`, every `step` below it.
fn on_grid(y: f32, first: f32, step: f32) -> bool {
    if y < first - TOLERANCE {
        return false;
    }
    let lines = ((y - first) / step).round();
    (y - (first + lines * step)).abs() <= TOLERANCE
}

#[cfg(test)]
mod tests {
    use super::on_grid;

    #[test]
    fn lines_on_and_off_the_grid() {
        assert!(on_grid(50.0, 50.0, 14.0));
        assert!(on_grid(50.0 + 14.0 * 7.0, 50.0, 14.0));
        assert!(on_grid(50.0 + 14.0 * 3.0 + 0.005, 50.0, 14.0));
        assert!(!on_grid(50.0 + 14.0 * 3.0 + 0.5, 50.0, 14.0));
        assert!(!on_grid(50.0 + 6.9, 50.0, 14.0));
        // Above the first line is off the grid, even a step above it.
        assert!(!on_grid(36.0, 50.0, 14.0));
    }
}
