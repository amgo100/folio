//! The bands of grids (SPEC §7.4): rows with their cells side by side, and
//! how the cells are placed in them.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Location, Stroke};
use folio_syntax::Span;

use super::Flow;
use super::boundary::{Part, Walk, content_top};
use super::breaks::{column_block, forcing_block};
use super::leaf::{Item, Leaf};
use super::notes::{Note, take_notes};
use super::paragraph::plain_line;
use super::setting::SAME_WIDTH;
use crate::layout::grid::Place;
use crate::layout::master::{AlignContent, BlockBox, Radius};
use crate::pipeline::slides::SlideAreas;

/// A band of a grid (SPEC §7.4): one row, or the rows that cells spanning
/// rows join, with its cells side by side, each a flow of its own. It is
/// one leaf of the flow; the page builder breaks inside it only where its
/// grid has `row-breakable: true`, or where it fits on no page.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Band {
    /// The cells that start in it, in the order of the grid's blocks.
    pub cells: EcoVec<BandCell>,
    /// How tall it is, unbroken: its rows' heights added up.
    pub height: Abs,
    /// Whether a page break may fall inside it at no extra cost.
    pub breakable: bool,
    /// Whether its grid asks for rows of whole grid lines (`grid-snap:
    /// rows`, SPEC §7.4), which the page builder makes them where the page
    /// has a baseline grid.
    pub rows: bool,
    /// For such rows over the lines of a space (`display: overlay`, SPEC
    /// §6.3), how far apart those are: its rows end on them.
    pub step: Option<Abs>,
    /// The grid's element.
    pub span: Span,
    /// Whether it is a header band, set again on every page that
    /// continues its grid.
    pub header: bool,
    /// For a band after a grid's header bands, the header bands, which the
    /// page builder sets again at the top of a page that starts with it.
    pub headers: EcoVec<Arc<Band>>,
    /// For a grid's last header band, its `header-rule`, with where the
    /// grid's content starts from the left of the body and how wide it is:
    /// the rule drawn at the band's foot.
    pub rule: Option<(Stroke, Abs, Abs)>,
    /// The blocks inside its cells, through the grids nested in them, that
    /// ask for a page break where none is made because a row may not break
    /// there (#593), or for a column break in a layout container's child
    /// flow (`true`, #1185): reported on the page that starts the band.
    pub dropped: EcoVec<(Span, bool)>,
    /// For the band of a slide's areas (SPEC §11.3, D-1640-1), the slide and
    /// its areas: each cell is an area's, its box from the top of the page's
    /// body. The band takes no room in the flow.
    pub areas: Option<(Location, Arc<SlideAreas>)>,
    /// Where its grid's content starts from the left of the body and how
    /// wide it is: the width its cells are laid out at.
    pub x: Abs,
    pub width: Abs,
    /// How much wider its grid's columns are than that width.
    pub overflow: Abs,
    /// How wide its grid's columns are together.
    pub columns: Abs,
    /// Whether it is its grid's first band.
    pub starts: bool,
    /// The band at the other widths that the pages give its grid's block,
    /// which takes in a margin column on some (`extend`, SPEC §7.1,
    /// D-851-1): each with the header bands of its grid at that width.
    pub others: EcoVec<Arc<Band>>,
    /// A hash of the rest, for the page cache's lookups.
    pub hash: u64,
}

/// A cell of a band: its flow, and where its box lies in the band.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct BandCell {
    /// Its blocks flattened, its own box the outermost.
    pub flow: Flow,
    /// The top of its box, from the top of the band: the top of its first
    /// row.
    pub top: Abs,
    /// The bottom of its box: the bottom of its last row.
    pub bottom: Abs,
    /// Whether its last row is the band's last, so that its box reaches
    /// the foot of the band wherever the band is broken.
    pub last: bool,
    /// The radii its box takes at the grid's rounded corners, where it
    /// stands in one (`border-radius`, SPEC §7.2): the grid's, less the
    /// grid's border and padding, so that its background stays inside the
    /// grid's rounded box. Zero at its other corners. A ratio is of the
    /// grid's width, as a broken grid's slices take it (D-1630-1).
    pub outer: [Radius; 4],
    /// Which of the grid's corners its box stands in, top left first,
    /// clockwise: where the grid stands whole on one page, the page builder
    /// gives them the grid's radii with a ratio of the shorter side of the
    /// grid's box as laid out there, as the grid's own box takes it
    /// ([`grid_cell_radii`](super::boxes::grid_cell_radii)).
    pub corners: [bool; 4],
}

impl BandCell {
    /// Whether it ends in a row above the first of `cell`.
    pub(in crate::layout) fn above(&self, cell: &Self) -> bool {
        // Rows of no height stand at one place, as a cell and itself do.
        self.top < cell.top && self.bottom.to_pt() <= cell.top.to_pt() + 1e-6
    }
}

impl Band {
    /// The band to set where its grid's block has `width` for it: the one
    /// laid out at that width, or else the widest that fits, or the
    /// narrowest.
    pub(in crate::layout) fn at_width(self: &Arc<Self>, width: Abs) -> &Arc<Self> {
        if self.others.is_empty() {
            return self;
        }
        let fits = |band: &Self| band.width.to_pt() <= width.to_pt() + SAME_WIDTH;
        let mut best = self;
        for band in &self.others {
            let better = match (fits(band), fits(best)) {
                (true, true) => band.width > best.width,
                (false, false) => band.width < best.width,
                (fits, _) => fits,
            };
            if better {
                best = band;
            }
        }
        best
    }

    /// The band with the notes anchored in its cells given to `out`, where
    /// they hold any: those of its first width, as the others hold the same.
    pub(super) fn without_notes(&self, out: &mut EcoVec<Arc<Note>>) -> Option<Self> {
        let mut cells = self.cells.clone();
        let before = out.len();
        for cell in cells.make_mut() {
            take_notes(&mut cell.flow, out);
        }
        (out.len() != before).then(|| {
            let mut again = EcoVec::new();
            let others = self.others.iter().map(|band| {
                let taken = band.without_notes(&mut again);
                taken.map_or_else(|| band.clone(), Arc::new)
            });
            Self {
                others: others.collect(),
                cells,
                ..self.clone()
            }
        })
    }

    /// Which of the band's widths `band` is it at: zero for its own, then
    /// those of `others`.
    pub(in crate::layout) fn index_of(&self, band: &Arc<Self>) -> usize {
        let at = self.others.iter().position(|b| Arc::ptr_eq(b, band));
        at.map_or(0, |i| i + 1)
    }

    /// The band at width `index`, as [`Self::index_of`] counts them.
    pub(in crate::layout) fn variant(&self, index: usize) -> &Self {
        index
            .checked_sub(1)
            .and_then(|i| self.others.get(i))
            .map_or(self, |band| band)
    }

    /// The header bands of its grid, set again above it, at the width that
    /// `header`, one of them, is at.
    pub(in crate::layout) fn headers_with(&self, header: &Arc<Self>) -> &EcoVec<Arc<Self>> {
        let holds = |band: &&Self| band.headers.iter().any(|h| Arc::ptr_eq(h, header));
        let mut others = self.others.iter().map(|band| &**band);
        others.find(holds).map_or(&self.headers, |b| &b.headers)
    }
}

/// Adds to `out` the blocks of `flow`, a cell's, that ask for a page break
/// no row breaks for: where `breakable` is false, every forced break after
/// the cell's start, and the breaks the grids nested in it drop.
pub(super) fn dropped(flow: &Flow, breakable: bool, out: &mut EcoVec<(Span, bool)>) {
    for (i, item) in flow.items.iter().enumerate() {
        if i > 0 && item.before.forced && !breakable {
            out.push((forcing_block(item), false));
        } else if i > 0 && item.before.column && !breakable {
            out.push((column_block(item), true));
        }
        if let Leaf::Band(band) = &item.leaf {
            out.extend(band.dropped.iter().copied());
            // A breakable nested grid passes its cells' breaks on to the
            // row around it.
            if band.breakable && !breakable {
                for cell in &band.cells {
                    dropped(&cell.flow, false, out);
                }
            }
        }
    }
}

/// Places the content of a cell, a flow `height` tall unbroken, in rows
/// `rows` tall as the cell's `align-content` says.
pub(super) fn align_cell(flow: &mut Flow, height: Abs, rows: Abs) {
    let Some(item) = flow.items.first_mut() else {
        return;
    };
    let align = match item.stack.first() {
        Some((block, _)) => block.align_content,
        None => return,
    };
    let above = align.above(rows - height);
    if above.to_pt() <= 1e-6 {
        return;
    }
    if let Some(top) = content_top(&item.before, 0) {
        item.before.parts.insert(top, Part::Solid(above));
    }
}

/// Sets the first lines of the cells that start in one row on one baseline
/// (SPEC §7.4, D-2057-1): each cell's content moves down to that of the
/// cell whose first baseline is lowest.
pub(super) fn share_baselines(cells: &mut [(Place, Flow)]) {
    let mut lowest: HashMap<usize, Abs> = HashMap::new();
    let firsts: Vec<Option<Abs>> = cells.iter().map(|(_, flow)| row_baseline(flow)).collect();
    for ((place, _), first) in cells.iter().zip(&firsts) {
        if let Some(first) = *first {
            let row = lowest.entry(place.row).or_insert(first);
            *row = (*row).max(first);
        }
    }
    for ((place, flow), first) in cells.iter_mut().zip(firsts) {
        let Some(down) = first.map(|first| lowest[&place.row] - first) else {
            continue;
        };
        if down.to_pt() > 1e-6
            && let Some(item) = flow.items.first_mut()
            && let Some(top) = content_top(&item.before, 0)
        {
            item.before.parts.insert(top, Part::Solid(down));
        }
    }
}

/// The first baseline of a cell, from the top of its box, where its row
/// shares it: that of a line of text or of a display that starts it. A cell
/// that `align-content` places, one that starts with a picture, a table or
/// a layout container, and one whose first line is in a box drawn inside
/// it, which stays level with the box beside it, have none.
pub(super) fn row_baseline(flow: &Flow) -> Option<Abs> {
    let item = flow.items.first()?;
    if item.stack.first()?.0.align_content != AlignContent::Start {
        return None;
    }
    Some(item.before.walk(Walk::Start, |_, _| {}) + first_baseline(item, 1)?)
}

/// The first baseline of the leaf of `item`, from its top, where a row of a
/// grid shares it ([`row_baseline`]): the blocks around it but for the
/// `around` outermost draw no box.
pub(super) fn first_baseline(item: &Item, around: usize) -> Option<Abs> {
    let drawn = |b: &BlockBox| {
        let sides = [
            &b.border.top,
            &b.border.right,
            &b.border.bottom,
            &b.border.left,
        ];
        b.background.is_some() || b.backdrop.is_some() || sides.iter().any(|s| s.is_some())
    };
    if item.stack.iter().skip(around).any(|(b, _)| drawn(b)) {
        return None;
    }
    match &item.leaf {
        Leaf::Paragraph(info) if plain_line(&item.leaf, false) => {
            Some(info.layout.lines.first()?.baseline)
        }
        Leaf::Box(object) => object
            .first
            .or_else(|| object.baselines.map(|(first, _)| first)),
        _ => None,
    }
}
