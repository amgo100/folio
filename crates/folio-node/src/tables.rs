//! Table column widths on the page for an editor (SPEC §7.4, §12.4;
//! #150): the edges between a grid's columns where a page shows it
//! (`folio::table_columns`), and the change a drag of one edge makes, the
//! grid's `column-tracks` as shares of its width, written as a float's
//! width is ([`Host::format_float`]).

use folio::table_columns::{self, Columns};
use folio_component::{Abs, Point};
use serde_json::{Value, json};

use crate::host::{Host, HostError, HostResult};
use crate::pages::EditPages;

impl Host {
    /// The columns of the innermost grid around (`x`, `y`) points of page
    /// `page`: `{ element, span, x, y, width, height, edges }`, the grid's index
    /// among the pages' elements and its instance (`"node:instance"`), its box on the page and the edges of its
    /// columns from the page's left, one more than its columns. `None`
    /// where no grid is there, the pages are of an earlier revision or of
    /// a shuffled version.
    pub fn table_columns(&self, pages: &EditPages, page: usize, x: f64, y: f64) -> Option<Value> {
        let columns = self.columns(pages, page, |grids| {
            table_columns::columns_at(
                pages.handles(),
                grids,
                page,
                Point::new(Abs::pt(x), Abs::pt(y)),
            )
        })?;
        let r = columns.rect;
        let (node, instance) = pages.element(columns.element)?.span;
        Some(json!({
            "element": columns.element,
            "span": format!("{node}:{instance}"),
            "x": r.origin.x.to_pt(),
            "y": r.origin.y.to_pt(),
            "width": r.size.width.to_pt(),
            "height": r.size.height.to_pt(),
            "edges": columns.edges.iter().map(|e| e.to_pt()).collect::<Vec<_>>(),
        }))
    }

    /// The change that drags edge `edge` of the grid `element`'s columns on
    /// page `page` to `x` points: its `column-tracks`, each column a share
    /// of the grid's width, set as [`Host::format_float`] sets a float's
    /// properties. Throws where the element is not a grid on the page, the
    /// edge is its first or last, or the pages are of an earlier revision.
    pub fn resize_column(
        &self,
        pages: &EditPages,
        element: usize,
        page: usize,
        edge: usize,
        x: f64,
    ) -> HostResult<Value> {
        if pages.revision != self.revision() {
            return Err(HostError(
                "the pages are of an earlier revision: lay them out again".into(),
            ));
        }
        if !x.is_finite() {
            return Err(HostError("an edge's place is a number".into()));
        }
        if element >= pages.handles().len() {
            return Err(HostError("the pages have no such element".into()));
        }
        let columns = self
            .columns(pages, page, |grids| {
                table_columns::columns_of(pages.handles(), grids, page, element)
            })
            .ok_or_else(|| HostError("the element is not a grid on the page".into()))?;
        let tracks = table_columns::dragged_tracks(&columns, edge, Abs::pt(x))
            .ok_or_else(|| HostError("only an edge between two columns is dragged".into()))?;
        self.format_written(
            pages,
            element,
            &[("column-tracks".into(), Some(tracks.into()))],
        )
    }

    /// Finds columns among the grids of the build the pages show.
    fn columns(
        &self,
        pages: &EditPages,
        page: usize,
        find: impl Fn(&[folio::layout::GridLayout]) -> Option<Columns>,
    ) -> Option<Columns> {
        let key = pages.key();
        if pages.revision != self.revision()
            || key.version.is_some()
            || page >= pages.frames().len()
        {
            return None;
        }
        let variant = key.variant.as_ref();
        let lines = folio::lines(self.world(), key.target, variant).ok()??;
        let found = find(&lines.grids)?;
        // Where the page gives the grid another width than the body does,
        // its columns as they are at that width.
        let element = found.element;
        let location = pages.handles().location(element);
        let width = table_columns::width_on(pages.handles(), page, element)?;
        let off = |lines: &folio::Lines| {
            let grid = lines.grids.iter().find(|g| g.location == location)?;
            Some(width - grid.width).filter(|by| by.to_pt().abs() > 0.5)
        };
        if off(&lines).is_none() {
            return Some(found);
        }
        let mut region = lines.width;
        for _ in 0..2 {
            let lines = folio::lines_in(self.world(), key.target, variant, region).ok()??;
            let Some(by) = off(&lines) else {
                return find(&lines.grids);
            };
            region += by;
        }
        let lines = folio::lines_in(self.world(), key.target, variant, region).ok()??;
        match off(&lines) {
            None => find(&lines.grids),
            Some(_) => Some(found),
        }
    }
}
