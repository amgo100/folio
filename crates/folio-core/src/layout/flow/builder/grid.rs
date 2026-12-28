//! Grids (SPEC §7.4): their bands, and the flows of their cells.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Location, Mark, Stroke, Value};

use super::super::band::{Band, BandCell, align_cell, dropped, share_baselines};
use super::super::boundary::{Constraint, Part};
use super::super::boxes::{grid_cell_radii, grid_corners, grid_radii, plain_box};
use super::super::breaks::{breaks_at_start, column_at_start};
use super::super::fill::Fill;
use super::super::heights::flow_height;
use super::super::leaf::Leaf;
use super::super::setting::SAME_WIDTH;
use super::super::slots::{GridRegions, SlotWalk};
use super::super::{CellOrigins, CellSource, Flow, KEEP, Origin};
use super::{Builder, Event};
use crate::hash::Fx;
use crate::layout::grid::{GridLayout, Place, bands, total};
use crate::layout::master::{BlockBox, GridSnap};
use crate::layout::overlay::Overlay;
use crate::text::{TextBlock, TextFlow};

/// A band of a grid laid out ([`Builder::bands_of`]), with where the leaves
/// of its cells come from and the running marks set in them.
struct LaidBand {
    band: Arc<Band>,
    sources: Vec<CellSource>,
    marks: Vec<Mark>,
}

/// The running marks set in `flow`, a cell's, in document order, with those
/// of the child flows of the layout containers in it: a row sets them all
/// where it starts (SPEC §7.8, #1207).
pub(super) fn marks_in(flow: &Flow) -> Vec<Mark> {
    let mut marks = Vec::new();
    let mut own = flow.marks.iter().peekable();
    for (i, item) in flow.items.iter().enumerate() {
        while let Some((_, mark)) = own.next_if(|(at, _)| *at <= i) {
            marks.push(mark.clone());
        }
        if let Leaf::Container(leaf) = &item.leaf {
            marks.extend(marks_in(&leaf.flow));
        }
    }
    marks.extend(own.map(|(_, mark)| mark.clone()));
    marks
}

impl Builder<'_> {
    /// The bands of grid `block`, laid out as `layout` (SPEC §7.4): each
    /// cell a flow of its own, as wide as the tracks it spans; each band
    /// its rows, as tall as their tallest cells, the last row of a cell
    /// that spans rows growing until the cell fits. A break inside the
    /// header bands, or directly after them, costs [`KEEP`].
    ///
    /// Where the pages give its block other widths, each band holds itself
    /// laid out at those too ([`Band::others`], D-851-1).
    pub(super) fn grid(&mut self, block: &TextBlock, boxed: &BlockBox, layout: &GridLayout) {
        // Its box in the region it is set in, whose tracks `layout` sizes.
        let boxed = &BlockBox {
            x: boxed.x + layout.dx,
            width: boxed.width + (layout.width - boxed.content().1),
            ..boxed.clone()
        };
        // Over the lines of a space, rows of whole lines whose text stands
        // on them (`grid-snap: rows`).
        let over = match (self.reached(), &self.over) {
            (Some(top), Some(over)) if boxed.grid_snap == GridSnap::Rows => {
                Some([over.cell(Some(top)), over.cell(None)])
            }
            _ => None,
        };
        // First those at other widths: a space in a cell counts as last
        // built ([`Flow::new`]).
        let others: Vec<Vec<LaidBand>> = self
            .other_boxes(boxed)
            .iter()
            .map(|other| self.grid_at(block, other, over.as_ref()))
            .collect();
        let laid = self.bands_of(block, boxed, layout, over.as_ref(), &others);
        let first = self.items.len();
        let headers = laid.iter().filter(|l| l.band.header).count();
        for (n, laid) in laid.into_iter().enumerate() {
            let LaidBand {
                band,
                mut sources,
                marks,
            } = laid;
            let others = others.iter().filter_map(|bands| bands.get(n));
            sources.extend(others.flat_map(|other| other.sources.iter().cloned()));
            let at = self.items.len();
            self.cells.push((at, sources));
            self.marks.extend(marks.into_iter().map(|m| (at, m)));
            // A block at the start of a cell that asks for a page break
            // breaks before the row (#593): a cell's own flow keeps no
            // break before its first leaf.
            let mut breaks = None;
            for request in band.cells.iter().filter_map(|c| breaks_at_start(&c.flow)) {
                // A request for an odd or even page wins over a plain one.
                breaks = Some(breaks.flatten().or(request));
            }
            // So does one that asks for a column break, in a layout
            // container's child flow (SPEC §13.2, #1185).
            let column = self.columns && band.cells.iter().any(|c| column_at_start(&c.flow));
            self.leaf(Leaf::Band(band), Origin::Empty);
            if let Some(parity) = breaks
                && self.items.len() > 1
                && let Some(item) = self.items.last_mut()
            {
                item.before.forced = true;
                item.before.parity = item.before.parity.or(parity);
            }
            if column
                && self.items.len() > 1
                && let Some(item) = self.items.last_mut()
            {
                item.before.column = true;
            }
        }
        // A break between the header bands, or directly after them, costs
        // a keep.
        for k in 1..=headers {
            if let Some(item) = self.items.get_mut(first + k) {
                item.before.penalty += KEEP;
                item.before
                    .constraints
                    .push(Constraint::HeaderRows(block.span));
            }
        }
    }

    /// The boxes of the grid whose box is `boxed`, the innermost block
    /// open, on the pages that give it other widths.
    fn other_boxes(&self, boxed: &BlockBox) -> Vec<Arc<BlockBox>> {
        let same = |a: &BlockBox, b: &BlockBox| {
            (a.content().1 - b.content().1).to_pt().abs() <= SAME_WIDTH
        };
        let mut out: Vec<Arc<BlockBox>> = Vec::new();
        for setting in &self.settings {
            if let Some(placed) = setting.placed(&self.stack)
                && !same(&placed, boxed)
                && !out.iter().any(|b| same(&placed, b))
            {
                out.push(placed);
            }
        }
        out
    }

    /// The bands of grid `block` in `boxed`, a box other than the one the
    /// lines query sized its tracks and those of the grids in its cells in.
    fn grid_at(
        &self,
        block: &TextBlock,
        boxed: &Arc<BlockBox>,
        over: Option<&[Overlay; 2]>,
    ) -> Vec<LaidBand> {
        let grids = self.measurer(&|_| None, |measurer| {
            let mut walk = SlotWalk {
                props: self.cx.props,
                pictures: &self.cx.text.pictures,
                displays: HashMap::new(),
                slots: Vec::new(),
                widths: Vec::new(),
                measurer: Some(measurer),
                grids: Vec::new(),
                areas: None,
                text_area: None,
                width: self.body,
                containers: self.cx.containers,
                regions: GridRegions::Blocks,
                top: block,
            };
            let shown = self.with_measured(block);
            walk.walk(&shown, boxed, boxed.content(), false, None);
            walk.grids
        });
        let grids: HashMap<Location, GridLayout> =
            grids.into_iter().map(|g| (g.location, g)).collect();
        let Some(layout) = grids.get(&block.location) else {
            return Vec::new();
        };
        let mut builder = self.cell_builder();
        builder.cx.grids.here = &grids;
        builder.resized = true;
        builder.unextended = self.over_space();
        builder.bands_of(block, boxed, layout, over, &[])
    }

    /// The bands of grid `block`, whose box is `boxed` and whose tracks are
    /// `layout`'s, over the lines of a space where `over` gives its first
    /// row and the others; `others` holds its bands at other widths.
    fn bands_of(
        &self,
        block: &TextBlock,
        boxed: &BlockBox,
        layout: &GridLayout,
        over: Option<&[Overlay; 2]>,
        others: &[Vec<LaidBand>],
    ) -> Vec<LaidBand> {
        let (x, width) = boxed.content();
        let mut nested: Vec<CellOrigins> = Vec::new();
        let mut fills: Vec<Option<Fill>> = Vec::new();
        let cells: Vec<(Place, Flow)> = block
            .children
            .iter()
            .zip(layout.places.iter())
            .map(|(child, place)| {
                let (cell_x, cell_width) = layout.cell_box(place, x);
                let (flow, cells, fill) = self.cell_flow(
                    child,
                    cell_x,
                    cell_width,
                    block,
                    // Every row but the first starts on a line.
                    over.map(|over| over[place.row.min(1)].clone()),
                );
                nested.push(cells);
                fills.push(fill);
                (*place, flow)
            })
            .collect();
        // The cells' origins, kept out of their bands.
        let mut cells = cells;
        let origins: Vec<CellSource> = cells
            .iter_mut()
            .zip(nested)
            .map(|((_, flow), cells)| CellSource {
                origins: std::mem::take(&mut flow.origins),
                cells,
            })
            .collect();
        // The cells' marks, set at their bands' leaves.
        let mut cell_marks: Vec<Vec<Mark>> = cells
            .iter_mut()
            .map(|(_, flow)| {
                let marks = marks_in(flow);
                flow.marks.clear();
                marks
            })
            .collect();
        if over.is_none() {
            share_baselines(&mut cells);
        }
        for ((_, flow), fill) in cells.iter_mut().zip(&fills) {
            if let Some(fill) = fill {
                flow.fill(fill);
            }
        }
        let heights: Vec<Abs> = cells.iter().map(|(_, flow)| flow_height(flow)).collect();
        let breakable = matches!(
            block.style.value(
                self.cx.props,
                crate::layout::builtin(self.cx.props, "row-breakable")
            ),
            Some(Value::Bool(true))
        );
        let mut headers: EcoVec<Arc<Band>> = EcoVec::new();
        let mut out: Vec<LaidBand> = Vec::new();
        // Each band's rows and members: rows as tall as their cells, a
        // spanning cell's last row growing until the cell fits, fewest rows
        // first.
        let mut laid: Vec<(usize, usize, Vec<Abs>, Vec<usize>)> = bands(layout)
            .into_iter()
            .map(|(start, end)| {
                let rows = start..end + 1;
                let mut heights_of: Vec<Abs> = rows
                    .clone()
                    .map(|r| layout.row_mins.get(r).copied().unwrap_or_default())
                    .collect();
                let mut members: Vec<usize> = (0..cells.len())
                    .filter(|&i| rows.contains(&cells[i].0.row))
                    .collect();
                members.sort_by_key(|&i| cells[i].0.rowspan);
                for &i in &members {
                    let place = &cells[i].0;
                    let from = place.row - start;
                    let to = (place.row + place.rowspan - 1).min(end) - start;
                    let have = total(&heights_of[from..=to]);
                    if heights[i] > have {
                        heights_of[to] += heights[i] - have;
                    }
                }
                members.sort();
                (start, end, heights_of, members)
            })
            .collect();
        if let Some([start, line]) = over {
            // Each row ends on a line.
            let mut at = start;
            for height in laid.iter_mut().flat_map(|(_, _, heights, _)| heights) {
                *height = at.rows(*height);
                at = line;
            }
        }
        // The grid's rounded corners, for its cells' boxes, with a ratio of
        // its width, as where it breaks (D-1630-1).
        let broken = grid_radii(boxed, None);
        for (start, end, heights_of, members) in laid {
            let band_cells: EcoVec<BandCell> = members
                .iter()
                .map(|&i| {
                    let place = &cells[i].0;
                    let from = place.row - start;
                    let to = (place.row + place.rowspan - 1).min(end) - start;
                    let (top, bottom) = (total(&heights_of[..from]), total(&heights_of[..=to]));
                    let mut flow = cells[i].1.clone();
                    // A cell's content stands in its rows' height as its
                    // `align-content` says (SPEC §7.4, D-1634-1).
                    align_cell(&mut flow, heights[i], bottom - top);
                    BandCell {
                        flow,
                        top,
                        bottom,
                        last: to + start == end,
                        outer: grid_cell_radii(boxed, &broken, grid_corners(layout, place)),
                        corners: grid_corners(layout, place),
                    }
                })
                .collect();
            let header = start < layout.header_rows;
            let last_header = header && end + 1 >= layout.header_rows;
            let rule = if last_header {
                block
                    .style
                    .value(
                        self.cx.props,
                        crate::layout::builtin(self.cx.props, "header-rule"),
                    )
                    .and_then(|v| Stroke::from_border(v, None))
                    .map(|s| (s, x, width))
            } else {
                None
            };
            let mut band = Band {
                cells: band_cells,
                height: total(&heights_of),
                breakable,
                rows: boxed.grid_snap == GridSnap::Rows && over.is_none(),
                step: over.map(|[_, line]| line.step()),
                span: block.span,
                header,
                headers: if header {
                    EcoVec::new()
                } else {
                    headers.clone()
                },
                rule,
                dropped: EcoVec::new(),
                areas: None,
                x,
                width,
                overflow: layout.overflow,
                columns: Abs::pt(layout.columns.iter().map(|c| c.to_pt()).sum()),
                starts: out.is_empty(),
                others: (others.iter())
                    .filter_map(|bands| Some(bands.get(out.len())?.band.clone()))
                    .collect(),
                hash: 0,
            };
            for cell in &band.cells {
                dropped(&cell.flow, breakable, &mut band.dropped);
            }
            let mut hasher = Fx::default();
            band.hash(&mut hasher);
            band.hash = hasher.finish();
            let band = self.cx.shared.band(band, self.cx.now);
            if header {
                headers.push(band.clone());
            }
            out.push(LaidBand {
                band,
                sources: members.iter().map(|&i| origins[i].clone()).collect(),
                marks: (members.iter())
                    .flat_map(|&i| std::mem::take(&mut cell_marks[i]))
                    .collect(),
            });
        }
        out
    }

    /// The flow of a cell of a grid, whose box is `width` wide at `x` from
    /// the left of the body: a `cell`'s, or another block's standing for a
    /// cell; or a box without decoration around a paragraph. With it, where
    /// the leaves of the cells of the grids nested in it come from, and the
    /// `min-height` still to fill ([`Self::cell`]).
    fn cell_flow(
        &self,
        child: &TextFlow,
        x: Abs,
        width: Abs,
        grid: &TextBlock,
        over: Option<Overlay>,
    ) -> (Flow, CellOrigins, Option<Fill>) {
        let mut builder = self.cell_builder();
        builder.over = over;
        builder.unextended = self.over_space();
        match child {
            TextFlow::Block(b) => {
                let mut boxed = BlockBox::of(&b.style, self.cx.props, b.span, x, width);
                if builder.over.is_some() {
                    // Its text stands on the row's last line.
                    boxed.padding.top = Abs::zero();
                    boxed.padding.bottom = Abs::zero();
                }
                let boxed = Arc::new(boxed);
                let boxed = self.cx.shared.block(boxed, self.cx.now);
                builder.block(b, boxed);
            }
            TextFlow::Paragraph(i) => {
                let boxed = Arc::new(plain_box(grid.span, x, width));
                builder.stack.push((boxed.clone(), Location::DETACHED));
                builder
                    .pending
                    .push(Event::Open(boxed.clone(), Location::DETACHED));
                builder.paragraph(*i);
                if builder.items.is_empty() {
                    builder.leaf(Leaf::Empty, Origin::Empty);
                }
                builder.stack.pop();
                builder.pending.push(Event::Close(boxed));
            }
        }
        builder.cell()
    }

    /// A builder of the flow of a cell of a grid, or of an area of a slide,
    /// in this one.
    pub(super) fn cell_builder(&self) -> Self {
        Builder {
            outer: self.open_insets(),
            around: self.held_around(),
            in_note: self.in_note,
            in_cell: true,
            edged: true,
            // A cell of a grid in a layout container's child flow keeps its
            // column breaks, which its band passes to its row (#1185).
            columns: self.columns,
            sized: usize::from(self.resized),
            ..self.nested()
        }
    }

    /// The flow a cell's builder ([`Self::cell_builder`]) built, with where
    /// the leaves of the cells of the grids nested in it come from, and the
    /// `min-height` of its own box, for the caller to fill ([`Flow::fill`]).
    pub(super) fn cell(mut self) -> (Flow, CellOrigins, Option<Fill>) {
        let on_rows = self.over.is_some();
        let end = self.boundary(None);
        // Over the lines of a space, the band draws them, behind its cells;
        // a ruled space inside a cell draws its own.
        if self.over.is_some() {
            for item in &mut self.items {
                if !item
                    .stack
                    .iter()
                    .any(|(b, _)| b.overlay && b.lines().is_some())
                {
                    item.over = None;
                }
            }
        }
        let mut flow = Flow {
            items: self.items,
            end,
            origins: self.origins,
            cells: Vec::new(),
            spaces: EcoVec::new(),
            rooms: EcoVec::new(),
            marks: self.marks,
            floats: EcoVec::new(),
            beside: EcoVec::new(),
        };
        if on_rows {
            // A border below it lies on the last line of its row.
            let solid = |part: &&mut Part| matches!(part, Part::Solid(_));
            if let Some(foot) = flow.end.parts.make_mut().iter_mut().rfind(solid) {
                *foot = Part::Solid(Abs::zero());
            }
        }
        // Its own `min-height`, the last, waits for the text to move down to
        // its row's baseline.
        let own = self.fills.pop_if(|fill| fill.depth == 0);
        for fill in &self.fills {
            flow.fill(fill);
        }
        (flow, self.cells, own)
    }
}
