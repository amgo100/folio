//! Table column widths on the page (SPEC §7.4, §12.4, "Editing objects";
//! #150): the edges between a grid's columns where the page shows it,
//! which a page view drags, and the `column-tracks` a drag of one edge
//! gives, each column a share of the grid's width (a ratio, as `30%`), the
//! two columns beside the edge changed and the others kept as wide as they
//! are. The change is written as the project's mode says through
//! [`crate::style_edit::format_element_hint`]: `column-tracks` is a sizing
//! hint, written on the grid's call in either mode (§5.5).

use ecow::{EcoString, eco_format};
use folio_component::{Abs, Point, Rect};

use crate::handles::Handles;
use crate::layout::GridLayout;

/// The narrowest a dragged column becomes, in points.
pub const MIN_COLUMN: f64 = 6.0;

/// A grid's columns where a page shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Columns {
    /// The grid, an index among the handles' elements.
    pub element: usize,
    /// The page.
    pub page: usize,
    /// The grid's box on the page, its slices there together.
    pub rect: Rect,
    /// The edges of the columns from the page's left: one more than there
    /// are columns, the first the first column's left side.
    pub edges: Vec<Abs>,
    /// The width of the grid's content box, which shares of it are of:
    /// its box less the inset of its first column on both sides.
    pub content: Abs,
}

/// The columns of the innermost grid around a point of page `page`, from
/// the build's grids as layout set them (`Lines::grids`): `None` where no
/// grid of one column or more is there.
pub fn columns_at(
    handles: &Handles,
    grids: &[GridLayout],
    page: usize,
    point: Point,
) -> Option<Columns> {
    let block = handles.block_at(page, point)?;
    std::iter::once(block)
        .chain(handles.ancestors(block))
        .filter(|&e| handles.name(e) == "grid")
        .find_map(|e| columns_of(handles, grids, page, e))
        .filter(|c| {
            let r = c.rect;
            r.origin.y <= point.y && point.y <= r.origin.y + r.size.height
        })
}

/// How wide the content of the grid `element` is on page `page`, which is
/// other than in the build's lines in a block that takes in the page's
/// margin column or on a page whose body is of another width (SPEC §7.1):
/// its box there less the inset of its leftmost cell on both sides.
pub fn width_on(handles: &Handles, page: usize, element: usize) -> Option<Abs> {
    let on_page = |e: usize| handles.boxes(e).filter(|(p, _)| *p == page).map(|(_, r)| r);
    let rect = on_page(element).reduce(union)?;
    let start = (handles.children(element).iter())
        .flat_map(|&c| on_page(c).map(|r| r.origin.x))
        .reduce(Abs::min)?;
    let inset = (start - rect.origin.x).max(Abs::zero());
    Some(rect.size.width - inset - inset)
}

/// The columns of the grid `element` on page `page`.
pub fn columns_of(
    handles: &Handles,
    grids: &[GridLayout],
    page: usize,
    element: usize,
) -> Option<Columns> {
    let location = handles.location(element);
    let layout = grids.iter().find(|g| g.location == location)?;
    let n = layout.columns.len().min(layout.offsets.len());
    if n == 0 {
        return None;
    }
    let rect = handles
        .boxes(element)
        .filter(|(p, _)| *p == page)
        .map(|(_, r)| r)
        .reduce(union)?;
    // Where the columns start: the left of the grid's content box, as the
    // cells' boxes tell it. Each cell starts at a column, so the start
    // most of them agree on is the grid's.
    let starts: Vec<Abs> = handles
        .children(element)
        .iter()
        .flat_map(|&c| {
            handles
                .boxes(c)
                .filter(|(p, _)| *p == page)
                .map(|(_, r)| r.origin.x)
        })
        .collect();
    let close = |a: Abs, b: Abs| (a - b).to_pt().abs() < 0.5;
    let x0 = starts
        .iter()
        .flat_map(|&s| layout.offsets[..n].iter().map(move |&o| s - o))
        .max_by_key(|&candidate| {
            let agree = starts
                .iter()
                .filter(|&&s| layout.offsets[..n].iter().any(|&o| close(candidate + o, s)))
                .count();
            // Of two that agree as often, the leftmost.
            (agree, std::cmp::Reverse((candidate.to_pt() * 64.0) as i64))
        })
        .unwrap_or(rect.origin.x);
    let mut edges: Vec<Abs> = layout.offsets[..n].iter().map(|&o| x0 + o).collect();
    edges.push(x0 + layout.offsets[n - 1] + layout.columns[n - 1]);
    // Padding and borders inset the content box on both sides alike.
    let inset = (x0 - rect.origin.x).max(Abs::zero());
    let content = (rect.size.width - inset - inset).max(edges[n] - edges[0]);
    Some(Columns {
        element,
        page,
        rect,
        edges,
        content,
    })
}

/// The `column-tracks` a drag of edge `edge` (between columns `edge - 1`
/// and `edge`) to `x` gives, as the grid's call writes them in a list
/// (`20%, 45%, 35%`): each column's width as a share of the grid's
/// content box, to
/// a tenth of a percent, the two beside the edge resized and the others
/// kept. `None` for the first or last edge, which no drag moves.
pub fn dragged_tracks(columns: &Columns, edge: usize, x: Abs) -> Option<EcoString> {
    let edges = &columns.edges;
    if edge == 0 || edge + 1 >= edges.len() {
        return None;
    }
    let base = columns.content.to_pt();
    if base <= 0.0 {
        return None;
    }
    let low = edges[edge - 1].to_pt() + MIN_COLUMN;
    let high = edges[edge + 1].to_pt() - MIN_COLUMN;
    if low > high {
        return None;
    }
    let x = x.to_pt().clamp(low, high);
    let mut moved: Vec<f64> = edges.iter().map(|e| e.to_pt()).collect();
    moved[edge] = x;
    let mut out = EcoString::new();
    for (i, pair) in moved.windows(2).enumerate() {
        let share = (pair[1] - pair[0]) / base * 100.0;
        let tenths = (share * 10.0).round().max(1.0);
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&percent(tenths));
    }
    Some(out)
}

/// A share in tenths of a percent, as `30%` or `33.3%`.
fn percent(tenths: f64) -> EcoString {
    let tenths = tenths as i64;
    if tenths % 10 == 0 {
        eco_format!("{}%", tenths / 10)
    } else {
        eco_format!("{}.{}%", tenths / 10, tenths % 10)
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let x = a.origin.x.min(b.origin.x);
    let y = a.origin.y.min(b.origin.y);
    let right = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let bottom = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    Rect::new(
        Point::new(x, y),
        folio_component::Size::new(right - x, bottom - y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(edges: &[f64], width: f64) -> Columns {
        Columns {
            element: 0,
            page: 0,
            rect: Rect::new(
                Point::new(Abs::pt(edges[0]), Abs::zero()),
                folio_component::Size::new(Abs::pt(width), Abs::pt(10.0)),
            ),
            edges: edges.iter().map(|&e| Abs::pt(e)).collect(),
            content: Abs::pt(width),
        }
    }

    #[test]
    fn a_drag_resizes_the_two_columns_beside_its_edge() {
        let c = columns(&[100.0, 200.0, 300.0, 400.0], 300.0);
        assert_eq!(
            dragged_tracks(&c, 1, Abs::pt(160.0)).unwrap(),
            "20%, 46.7%, 33.3%"
        );
        assert_eq!(
            dragged_tracks(&c, 2, Abs::pt(1000.0)).unwrap(),
            "33.3%, 64.7%, 2%"
        );
        assert_eq!(dragged_tracks(&c, 0, Abs::pt(50.0)), None);
        assert_eq!(dragged_tracks(&c, 3, Abs::pt(50.0)), None);
    }
}
