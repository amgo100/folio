//! Grids as PowerPoint tables.

use std::collections::HashSet;

use folio_component::{Abs, Value};
use folio_core::db::Db;
use folio_core::diag::{self, Diagnostic};
use folio_core::layout::AlignContent;
use folio_core::text::{TableRole, TextBlock, TextFlow};
use folio_ooxml::deck::{Table, TableCell, TextBody, TextStyle};
use folio_syntax::Span;

use super::cx::Cx;
use super::grid;
use super::seat::anchor;
use super::styles::ThemeFonts;

/// Warns of a grid written as shapes that layout breaks across pages.
pub(super) fn grid_overflows(db: &dyn Db, span: Span) {
    diag::report(
        db,
        Diagnostic::warning(
            span,
            "this grid is taller than its slide, so its shapes on the PowerPoint \
             slide overlap where the PDF slide continues on another page",
        )
        .with_code("pptx-grid-overflow"),
    );
}

impl<'a> Cx<'a> {
    /// A grid's cells in order, where each stands, and how many columns and
    /// rows the grid has.
    #[allow(clippy::type_complexity)]
    pub(super) fn grid_cells(
        &self,
        block: &'a TextBlock,
    ) -> (
        Vec<&'a TextBlock>,
        Vec<folio_core::layout::Place>,
        usize,
        usize,
    ) {
        // Cells in order, placed row by row with their spans.
        let cells: Vec<&'a TextBlock> = block
            .children
            .iter()
            .filter_map(|c| match c {
                TextFlow::Block(b) if matches!(b.table, Some(TableRole::Cell(_))) => Some(b),
                _ => None,
            })
            .collect();
        // Columns and places as layout counts and places them (SPEC §7.4):
        // as many columns as `column-tracks` gives or the cells ask for,
        // cells at their explicit places, the others by auto-flow.
        use folio_core::text::{CellSpec, MAX_TRACKS};
        let specs: Vec<CellSpec> = cells
            .iter()
            .map(|c| match &c.table {
                Some(TableRole::Cell(spec)) => *spec,
                _ => CellSpec {
                    colspan: 1,
                    rowspan: 1,
                    column: None,
                    row: None,
                },
            })
            .collect();
        let font_size = match block
            .style
            .value(self.props, self.props.builtin("font-size"))
        {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        };
        let given = block
            .style
            .value(self.props, self.props.builtin("column-tracks"))
            .and_then(|v| folio_core::layout::parse_tracks(v, font_size, Abs::pt(1000.0)))
            .map_or(0, |tracks| tracks.len());
        let asked = specs
            .iter()
            .map(|s| s.column.unwrap_or(1).saturating_sub(1) + s.colspan.min(MAX_TRACKS))
            .max()
            .unwrap_or(1);
        let columns = given.max(asked).clamp(1, MAX_TRACKS);
        let (places, row_count) = folio_core::layout::place(&specs, columns);
        (cells, places, columns, row_count)
    }

    /// A grid as a table.
    pub(super) fn table(
        &mut self,
        block: &'a TextBlock,
        header_rows: usize,
        fonts: &ThemeFonts,
    ) -> (Table, grid::TableCells) {
        let (cells, places, columns, row_count) = self.grid_cells(block);
        let mut grid: Vec<Vec<Option<TableCell>>> = vec![vec![None; columns]; row_count];
        let mut placed = Vec::with_capacity(cells.len());
        let outer = folio_core::layout::BlockBox::for_office(&block.style, self.props, block.span);
        let ruled = header_rows > 0
            && block
                .style
                .value(self.props, self.props.builtin("header-rule"))
                .and_then(|v| folio_component::Stroke::from_border(v, None))
                .is_some();
        let headers = folio_core::style::headers(&places, header_rows).min(row_count);
        // Whether a cell of the last column draws lines or a fill there.
        let mut covered = false;
        let base = TextStyle::default();
        // A list item's marker waits for a paragraph, not a cell.
        let pending = self.walk.pending.take();
        for (cell, place) in cells.iter().zip(&places) {
            let (row, col) = (place.row, place.column);
            // A cell placed where another already is cannot be merged in
            // PowerPoint's table: it is left out, with a warning.
            let taken = grid
                .iter()
                .skip(row)
                .take(place.rowspan)
                .any(|r| r.iter().skip(col).take(place.colspan).any(Option::is_some));
            if taken {
                diag::report(
                    self.db,
                    Diagnostic::warning(
                        cell.span,
                        "this cell is placed over another, which a PowerPoint table cannot \
                         hold, so it is left out",
                    )
                    .with_code("pptx-table-overlap"),
                );
                continue;
            }
            let mut body = TextBody {
                anchor: anchor(AlignContent::of(&cell.style, self.props).unwrap_or_default()),
                ..TextBody::default()
            };
            let mut free = Vec::new();
            // A cell's paragraphs are not the slide body's.
            let owners = self.gathered.owners.take();
            let grouped = self.grouping.owners.replace(Vec::new());
            let grids = self.report.grids.len();
            let lines = self.grouping.lines.take();
            self.block(cell, &base, fonts, 0, &mut body, &mut free, true);
            self.grouping.lines = lines;
            self.gathered.owners = owners;
            let texts = std::mem::replace(&mut self.grouping.owners, grouped).unwrap_or_default();
            if !free.is_empty() {
                // With the grids among what is left out.
                self.report.grids.truncate(grids);
                self.warn_once(
                    "table-cell-content",
                    cell.span,
                    "PowerPoint tables hold text only, so a table, picture or display \
                     formula in a table cell is left out; `pptx-grid: auto` or `shapes` \
                     writes the grid as shapes, which keep it"
                        .into(),
                );
            }
            for (r, places) in grid.iter_mut().enumerate().skip(row).take(place.rowspan) {
                for (c, slot) in places.iter_mut().enumerate().skip(col).take(place.colspan) {
                    *slot = Some(TableCell::Covered {
                        horizontal: c > col,
                        vertical: r > row,
                    });
                }
            }
            if let Some(slot) = grid.get_mut(row).and_then(|r| r.get_mut(col)) {
                *slot = Some(TableCell::Cell {
                    body,
                    colspan: place.colspan as u32,
                    rowspan: place.rowspan as u32,
                    top: None,
                    bottom: None,
                    left: None,
                    right: None,
                    fill: None,
                });
            }
            // The slide's pictures that stand over it (#1797).
            let mut images = HashSet::new();
            self.cell_images(cell, true, &mut images);
            let over = images.intersection(&self.matched.over).copied().collect();
            let boxed =
                folio_core::layout::BlockBox::for_office(&cell.style, self.props, cell.span);
            let ends = col + place.colspan >= columns;
            // A line above or below it that gives way to the grid's own goes
            // on as that one does (D-1926-1).
            let tracks = (row_count, columns);
            let [top, _, bottom, _] =
                crate::office_shapes::meets(&outer.border, ruled, headers, tracks, place);
            let mut drawn = boxed.clone();
            drawn.border.top.take_if(|_| top);
            drawn.border.bottom.take_if(|_| bottom);
            covered |= ends && grid::reaches(&drawn);
            let border = |side: &Option<folio_component::Stroke>| {
                side.as_ref().map_or(Abs::zero(), |s| s.thickness)
            };
            placed.push(grid::TablePlace {
                row,
                col,
                ends,
                insets: (
                    boxed.padding.left + border(&boxed.border.left),
                    boxed.padding.right + border(&boxed.border.right),
                ),
                heads: (
                    boxed.padding.top + border(&boxed.border.top),
                    boxed.padding.bottom + border(&boxed.border.bottom),
                ),
                whole: None,
                stands: None,
                at: cell.location,
                owners: texts,
                over,
            });
        }
        self.walk.pending = pending;
        let cells = grid::TableCells {
            places: placed,
            inset: outer.padding.right
                + (outer.border.right.as_ref()).map_or(Abs::zero(), |s| s.thickness),
            goes_on: !covered && (grid::reaches(&outer) || ruled),
            fitted: crate::office_shapes::ends_fitted(
                self.props,
                &block.style,
                columns,
                Abs::pt(1000.0),
            ),
        };
        let rows = grid
            .into_iter()
            .map(|cells| {
                (
                    370_840,
                    cells
                        .into_iter()
                        .map(|c| {
                            c.unwrap_or(TableCell::Cell {
                                body: TextBody::default(),
                                colspan: 1,
                                rowspan: 1,
                                top: None,
                                bottom: None,
                                left: None,
                                right: None,
                                fill: None,
                            })
                        })
                        .collect(),
                )
            })
            .collect();
        let mut table = Table {
            columns: vec![0; columns],
            rows,
            header: header_rows > 0,
            ruled: false,
        };
        grid::own_weight(&mut table);
        (table, cells)
    }
}

/// Whether an element's template places a grid, not a row, which makes the
/// template's class a grid's. Only what the template places counts: the
/// element's own parts, not the elements in its slots.
pub(super) fn holds_grid(block: &TextBlock) -> bool {
    block.children.iter().any(|c| match c {
        TextFlow::Block(b) if b.location == block.location && b.part.is_some() => {
            (matches!(b.table, Some(TableRole::Grid { .. })) && !is_row(b)) || holds_grid(b)
        }
        _ => false,
    })
}

/// Whether a block is a template's `row`, which the text stage sets as a
/// grid of one row.
pub(super) fn is_row(block: &TextBlock) -> bool {
    matches!(block.table, Some(TableRole::Grid { .. }))
        && block.part.as_ref().is_some_and(|p| p.as_str() == "row")
}
