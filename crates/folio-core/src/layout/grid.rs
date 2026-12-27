//! The grid primitive (SPEC §7.4): tables and layout grids.
//!
//! A `grid` element holds cells: each block of its body, a `cell` element
//! or any other block standing for a cell of its own. This module decides
//! where they stand and how wide their columns are; the flow sets each
//! row as a *band* (`super::flow`), and the page builder breaks between
//! bands and, with `row-breakable: true`, inside them (`super::page`).
//!
//! - **Tracks**: `column-tracks` and `row-tracks` take fixed lengths
//!   (`2cm`, `30%` of the grid's width), fractions (`1fr`), `auto`,
//!   `minmax(a, b)` and `repeat(n, track)`, as a list or one value; an
//!   integer `n` is `n` columns of `auto`. Without `column-tracks`, a grid
//!   has as many columns as its cells' explicit places and spans ask for,
//!   at least one. Cells placed past the tracks given add `auto` tracks.
//! - **Placement**: cells are placed in the order they are written, each
//!   at its `column` and `row` where it gives them, else by auto-flow:
//!   the first place, row by row, from after the cell placed before it,
//!   where it fits without covering a cell already placed. A cell spans
//!   `colspan` columns, at most as many as the grid has from its column,
//!   and `rowspan` rows.
//! - **Track sizing** ([`size_tracks`]): fixed tracks take their length;
//!   tracks whose least size is `auto` (`auto`, `minmax(auto, ..)`) start
//!   at the largest min-content of the cells that span only them, and a
//!   track with a least size of its own (`minmax(2cm, auto)`) starts at
//!   it, as in CSS, even where a cell of span one in it needs more; tracks
//!   that are
//!   not fractions share the width left, up to their limit (the largest
//!   max-content of their cells where it is `auto`), in proportion to how
//!   far each is below it; one more pass gives a spanning cell's missing
//!   min-content to the tracks it spans that grow to their content (an
//!   `auto` least size or limit), else to its fractions, the cells that
//!   span fewest tracks first; what is left goes to the `fr` tracks in
//!   proportion. When the fixed tracks and the min-contents need more than
//!   the grid's width, the `fr` tracks are empty and the grid is overfull.
//! - **Measures** ([`Measurer`]): a cell's min-content and max-content
//!   widths are those of its paragraphs ([`super::Cache::measures`]),
//!   displays and nested grids, with the padding and borders of the cell
//!   and of the blocks between them.
//! - **Rows**: rows joined by a cell that spans them are one band, so
//!   that a page break never falls through a cell; `header-rows: n` makes
//!   the bands of the first `n` rows header bands.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{
    Abs, ChildFlow, FlowPiece, FlowPosition, Fragment, IntrinsicSizes, LayoutCx, Location, Size,
    Value,
};
use folio_syntax::Span;

use super::cache::Cache;
use super::container::Containers;
use super::master::{BlockBox, BlockWidth, length};
use super::math::Maths;
use super::paragraph::Measures;
use super::paragraph::ObjectMetrics;
use crate::hash::Fx;
use crate::style::{ComputedStyle, Properties};
pub use crate::style::{Grow, Place, Track, parse_tracks, place};
use crate::text::{CellSpec, MAX_TRACKS, TableRole, TextBlock, TextFlow, TextParagraph};

/// Lengths closer than this, in points, are equal.
const EPSILON: f64 = 1e-6;

/// The sizes of a grid's tracks in a grid `width` wide, from the tracks and
/// the cells that span them, each with its first track, the number of
/// tracks it spans and its measures (see the module's documentation).
/// Returns the sizes and how far they need more than `width`, or zero.
///
/// Every size is at least zero and finite. A fixed track takes its length.
/// A track whose least size is `auto` is at least the min-content of every
/// cell of span one in it; a track with a least size of its own
/// (`minmax(0pt, auto)`) is at least that size, as in CSS, even where such
/// a cell needs more (#829). A cell of a greater span, which the last track
/// may cut to fewer tracks, gets its min-content from the tracks it spans
/// that grow to their content (an `auto` least size or limit), else from
/// its fractions. When the tracks need less than `width`, the sizes add up
/// to `width`, within 0.1pt, if a fraction is greater than zero; the
/// overflow is how far they pass it, or zero within 0.1pt of it.
pub fn size_tracks(
    tracks: &[Track],
    cells: &[(usize, usize, Measures)],
    width: Abs,
) -> (Vec<Abs>, Abs) {
    let n = tracks.len();
    let width = if width.is_finite() {
        width.max(Abs::zero())
    } else {
        Abs::zero()
    };
    // Tracks start at their least size: a fixed one's length, or, where it
    // is `auto`, the largest min-content of the cells of span one in them.
    let mut sizes: Vec<Abs> = tracks
        .iter()
        .map(|t| t.min.unwrap_or(Abs::zero()))
        .collect();
    let mut limits: Vec<Abs> = tracks
        .iter()
        .map(|t| match t.max {
            Grow::Fixed(max) => max,
            Grow::Auto | Grow::Fr(_) => Abs::zero(),
        })
        .collect();
    for &(first, span, m) in cells {
        if span != 1 || first >= n {
            continue;
        }
        let track = tracks[first];
        if track.min.is_none() {
            sizes[first] = sizes[first].max(m.min);
        }
        if track.max == Grow::Auto {
            limits[first] = limits[first].max(m.max);
        }
    }
    for (size, limit) in sizes.iter_mut().zip(&mut limits) {
        *limit = (*limit).max(*size);
    }

    // The width left goes to the tracks that grow to a limit, up to it,
    // in proportion to how far each is below it.
    let used: f64 = sizes.iter().map(|s| s.to_pt()).sum();
    let left = width.to_pt() - used;
    let grows = |t: &Track| t.fraction().is_none();
    let deficit: f64 = (0..n)
        .filter(|&i| grows(&tracks[i]))
        .map(|i| (limits[i] - sizes[i]).to_pt())
        .sum();
    if left > EPSILON && deficit > EPSILON {
        let share = (left / deficit).min(1.0);
        for i in (0..n).filter(|&i| grows(&tracks[i])) {
            let gap = (limits[i] - sizes[i]).to_pt();
            sizes[i] += Abs::pt(gap * share);
        }
    }

    // A spanning cell's missing min-content goes to the tracks it spans
    // that grow to their content (an `auto` least size or limit), the
    // cells that span fewest tracks first; where it spans none, to its
    // fractions.
    let mut spanning: Vec<&(usize, usize, Measures)> = cells
        .iter()
        .filter(|(first, span, _)| *span > 1 && *first < n)
        .collect();
    spanning.sort_by_key(|(_, span, _)| *span);
    for &&(first, span, m) in &spanning {
        let range = first..(first + span).min(n);
        let have: f64 = sizes[range.clone()].iter().map(|s| s.to_pt()).sum();
        let missing = m.min.to_pt() - have;
        if missing <= EPSILON {
            continue;
        }
        let mut targets: Vec<usize> = range.clone().filter(|&i| tracks[i].is_auto()).collect();
        if targets.is_empty() {
            targets = range.filter(|&i| tracks[i].fraction().is_some()).collect();
        }
        if targets.is_empty() {
            continue;
        }
        let each = missing / targets.len() as f64;
        for i in targets {
            sizes[i] += Abs::pt(each);
        }
    }

    // What is left goes to the fractions, in proportion.
    let used: f64 = sizes.iter().map(|s| s.to_pt()).sum();
    let left = width.to_pt() - used;
    let total: f64 = tracks.iter().filter_map(Track::fraction).sum();
    if left > EPSILON && total > EPSILON {
        for (size, track) in sizes.iter_mut().zip(tracks) {
            if let Some(f) = track.fraction() {
                *size += Abs::pt(left * f / total);
            }
        }
    }
    for size in &mut sizes {
        if !size.is_finite() || *size < Abs::zero() {
            *size = Abs::zero();
        }
    }
    let used: f64 = sizes.iter().map(|s| s.to_pt()).sum();
    (sizes, overflow(Abs::pt(used), width))
}

/// How far `columns` wide columns pass a grid's `width`, or zero within
/// 0.1pt of it.
pub(super) fn overflow(columns: Abs, width: Abs) -> Abs {
    let over = columns.to_pt() - width.to_pt();
    if over > 0.1 {
        Abs::pt(over)
    } else {
        Abs::zero()
    }
}

/// A grid laid out in a width: where its cells stand and how wide its
/// columns are.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct GridLayout {
    /// The grid element instance.
    pub location: Location,
    /// The grid's element.
    pub span: Span,
    /// The width of the grid's content box, which its tracks were sized in
    /// and may leave part of.
    pub width: Abs,
    /// How much further right the grid's content box starts than the flow
    /// of the body puts it: in a region narrower than its body, such as a
    /// column of a column set, where the blocks around the grid are placed
    /// again (D-1955-1); zero elsewhere.
    pub dx: Abs,
    /// Whether it is set in such a region.
    pub narrowed: bool,
    /// The width of each column.
    pub columns: EcoVec<Abs>,
    /// Where each column starts, from the left of the grid's content box.
    pub offsets: EcoVec<Abs>,
    /// Each cell's place, in the order of the grid's blocks.
    pub places: EcoVec<Place>,
    /// The number of rows.
    pub rows: usize,
    /// The least height of each row, from `row-tracks`.
    pub row_mins: EcoVec<Abs>,
    /// How many of the first rows are header rows: as many as
    /// `header-rows` asks for, and the rows that cells spanning from them
    /// join to them.
    pub header_rows: usize,
    /// How far the columns are wider than the grid's content box, or zero.
    pub overflow: Abs,
}

impl GridLayout {
    /// Where a cell's box starts, from the left of the body, and how wide
    /// it is, in a grid whose content box starts at `x`.
    pub fn cell_box(&self, place: &Place, x: Abs) -> (Abs, Abs) {
        let start = self.offsets.get(place.column).copied().unwrap_or_default();
        let end = place.column + place.colspan;
        let width =
            total(&self.columns[place.column.min(self.columns.len())..end.min(self.columns.len())]);
        (x + start, width.max(Abs::pt(1.0)))
    }
}

/// The spec of each cell of a grid, in order: a `cell` element's, or one
/// column and row for another block.
pub(super) fn cell_specs(grid: &TextBlock) -> Vec<CellSpec> {
    grid.children
        .iter()
        .map(|child| match child {
            TextFlow::Block(TextBlock {
                table: Some(TableRole::Cell(spec)),
                number: None,
                ..
            }) => *spec,
            _ => CellSpec {
                colspan: 1,
                rowspan: 1,
                column: None,
                row: None,
            },
        })
        .collect()
}

/// Measures the content of blocks (SPEC §7.4) and lays out the grids
/// among them.
pub(super) struct Measurer<'a> {
    /// The properties of the build.
    pub(super) props: &'a Properties,
    /// A paragraph's measures, by its index in the build's text.
    pub(super) paragraph: &'a dyn Fn(usize) -> Measures,
    /// The natural width of the display whose element is at a location,
    /// if it is one.
    pub(super) display: &'a dyn Fn(Location) -> Option<Abs>,
    /// The grids laid out, by location, as they are measured or laid
    /// out, so that each is laid out once per width.
    pub(super) grids: HashMap<(Location, Abs), GridLayout>,
    /// The grids earlier builds laid out, and the build's paragraphs,
    /// which key them (#831); `None` lays every grid out.
    pub(super) memo: Option<(&'a Cache, &'a [TextParagraph], &'a Maths)>,
    /// The layout containers of the components in use, which measure the
    /// content of the elements in cells that open them (SPEC §3.3, §7.4).
    pub(super) containers: &'a Containers,
    /// The measures of those elements, by location and width, so that a
    /// container measures each once per layout (#1122).
    pub(super) measured: HashMap<(Location, Abs), Measures>,
    /// What the blocks measured now that stand in the box around them all
    /// (`align-box: body`, D-1646-1) need of it, whatever the blocks
    /// between pad.
    pub(super) framed: Measures,
    /// The blocks whose `width` sizes the picture they show
    /// ([`crate::text::Text::pictures`]).
    pub(super) pictures: &'a [Location],
}

/// The widest measure, in points, a container may give: what the style
/// stage allows any length (`style::value::check_property`).
const MAX_MEASURE: f64 = 1_000_000.0;

/// The core's services to a layout container measuring an element in a
/// cell (SPEC §3.3, #1122): the core's measure of its content as one
/// column and the element's computed values. Nothing is laid out while
/// tracks are sized, so a region it asks for takes nothing.
pub(super) struct MeasureCx<'a> {
    core: IntrinsicSizes,
    containers: &'a Containers,
    index: usize,
    style: &'a ComputedStyle,
}

impl<'a> MeasureCx<'a> {
    /// The services to container `index` that only answer the computed
    /// values of an element of `style` (`LayoutContainer::flow_width`).
    pub(super) fn values(
        containers: &'a Containers,
        index: usize,
        style: &'a ComputedStyle,
    ) -> Self {
        Self {
            core: IntrinsicSizes::default(),
            containers,
            index,
            style,
        }
    }
}

impl LayoutCx for MeasureCx<'_> {
    fn flow_into(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        size: Size,
        _force: bool,
    ) -> FlowPiece {
        FlowPiece::new(
            Fragment::new(Size::new(size.width, Abs::zero())),
            from.cloned(),
            true,
        )
    }

    fn measure(&mut self, _flow: &ChildFlow) -> IntrinsicSizes {
        self.core
    }

    fn value(&self, _flow: &ChildFlow, property: &str) -> Option<Value> {
        self.containers.value_of(self.index, self.style, property)
    }
}

/// What a grid's layout depends on (#831): the grid's block and width, the
/// paragraphs of its cells, the natural widths of its displays, and the
/// layout containers that measure its cells (#1122). The
/// stylesheet's values are in the blocks' and paragraphs' computed
/// styles, and the fonts in their shaped text.
#[derive(Clone, Eq, PartialEq)]
pub(super) struct GridKey {
    block: TextBlock,
    width: Abs,
    /// The paragraphs, each with the sizes of its inline formulas and
    /// images, which its measures read.
    paragraphs: Vec<(usize, TextParagraph, EcoVec<ObjectMetrics>)>,
    displays: Vec<(Location, Option<Abs>)>,
    /// How many layout containers measured its cells: none in the test
    /// hooks, which lay out without the components' containers.
    containers: usize,
}

impl GridKey {
    /// A cheap fingerprint: equal keys of the same shaped paragraphs have
    /// equal ones.
    pub(super) fn fingerprint(&self) -> u64 {
        let mut hasher = Fx::default();
        self.block.location.hash(&mut hasher);
        self.block.span.hash(&mut hasher);
        self.block.children.len().hash(&mut hasher);
        self.width.hash(&mut hasher);
        for (i, paragraph, _) in &self.paragraphs {
            i.hash(&mut hasher);
            (Arc::as_ptr(&paragraph.shaped) as usize).hash(&mut hasher);
            paragraph.location.hash(&mut hasher);
        }
        self.displays.hash(&mut hasher);
        self.containers.hash(&mut hasher);
        hasher.finish()
    }
}

impl Measurer<'_> {
    /// The grid of block `grid`, whose box is `boxed`, laid out at its
    /// content width.
    pub(super) fn grid(&mut self, grid: &TextBlock, boxed: &BlockBox) -> GridLayout {
        let (_, width) = boxed.content();
        if let Some(layout) = self.grids.get(&(grid.location, width)) {
            return layout.clone();
        }
        let key = self.memo.map(|(cache, paragraphs, maths)| {
            let mut key = GridKey {
                block: grid.clone(),
                width,
                paragraphs: Vec::new(),
                displays: Vec::new(),
                containers: self.containers.len(),
            };
            self.reads(grid, paragraphs, maths, &mut key);
            (cache, key)
        });
        if let Some((cache, key)) = &key
            && let Some(layout) = cache.grid(key)
        {
            self.grids.insert((grid.location, width), layout.clone());
            return layout;
        }
        let layout = self.lay_out(grid, width);
        self.grids.insert((grid.location, width), layout.clone());
        if let Some((cache, key)) = key {
            cache.keep_grid(key, layout.clone());
        }
        layout
    }

    /// Collects the paragraphs and displays `block` reads into `key`
    /// (#831).
    fn reads(
        &self,
        block: &TextBlock,
        paragraphs: &[TextParagraph],
        maths: &Maths,
        key: &mut GridKey,
    ) {
        key.displays
            .push((block.location, (self.display)(block.location)));
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) => {
                    if let Some(paragraph) = paragraphs.get(*i) {
                        let objects = maths.metrics(&paragraph.objects);
                        key.paragraphs.push((*i, paragraph.clone(), objects));
                    }
                }
                TextFlow::Block(b) => self.reads(b, paragraphs, maths, key),
            }
        }
    }

    fn lay_out(&mut self, grid: &TextBlock, width: Abs) -> GridLayout {
        let props = self.props;
        let font_size = length(&grid.style, props, "font-size");
        let value = |name: &str| {
            grid.style
                .value(props, super::builtin(props, name))
                .cloned()
        };
        let given = value("column-tracks")
            .and_then(|v| parse_tracks(&v, font_size, width))
            .unwrap_or_default();
        let specs = cell_specs(grid);
        // As many columns as the tracks give, or the cells ask for.
        let asked = specs
            .iter()
            .map(|s| s.column.unwrap_or(1).saturating_sub(1) + s.colspan.min(MAX_TRACKS))
            .max()
            .unwrap_or(1);
        let count = given.len().max(asked).clamp(1, MAX_TRACKS);
        let mut tracks = given;
        tracks.resize(count, Track::AUTO);
        let (places, rows) = place(&specs, count);
        let measures: Vec<(usize, usize, Measures)> = grid
            .children
            .iter()
            .zip(&places)
            .map(|(child, place)| {
                (
                    place.column,
                    place.colspan,
                    self.cell_measures(child, width),
                )
            })
            .collect();
        let (columns, overflow) = size_tracks(&tracks, &measures, width);
        let mut offsets = EcoVec::with_capacity(columns.len());
        let mut x = Abs::zero();
        for c in &columns {
            offsets.push(x);
            x += *c;
        }
        let header_rows = match grid.table {
            Some(TableRole::Grid { header_rows, .. }) => header_rows,
            _ => 0,
        };
        let row_tracks = value("row-tracks")
            .and_then(|v| parse_tracks(&v, font_size, width))
            .unwrap_or_default();
        let row_mins = (0..rows)
            .map(|r| row_tracks.get(r).and_then(|t| t.min).unwrap_or_default())
            .collect();
        let mut layout = GridLayout {
            location: grid.location,
            span: grid.span,
            width,
            dx: Abs::zero(),
            narrowed: false,
            columns: columns.into_iter().collect(),
            offsets,
            places: places.into_iter().collect(),
            rows,
            row_mins,
            header_rows: header_rows.min(rows),
            overflow,
        };
        // A cell that spans from the header rows into the rows after them
        // makes those header rows too, as they are set again with them.
        if layout.header_rows > 0 {
            layout.header_rows = bands(&layout)
                .into_iter()
                .filter(|&(start, _)| start < layout.header_rows)
                .map(|(_, end)| end + 1)
                .max()
                .unwrap_or(layout.header_rows);
        }
        layout
    }

    /// The measures of a cell of a grid `width` wide, with those of the
    /// blocks that stand in the cell's box, whatever the blocks between pad
    /// (D-1646-1).
    fn cell_measures(&mut self, cell: &TextFlow, width: Abs) -> Measures {
        let around = std::mem::take(&mut self.framed);
        let mut out = self.flow_measures(cell, width);
        let framed = std::mem::replace(&mut self.framed, around);
        if let TextFlow::Block(block) = cell {
            out.grow(framed.with(self.inset(block, width)));
        }
        out
    }

    /// The padding and borders of a block at its start and end.
    fn inset(&self, block: &TextBlock, width: Abs) -> Abs {
        let boxed = BlockBox::of(&block.style, self.props, block.span, Abs::zero(), width);
        let inset = boxed.inset();
        inset.left + inset.right
    }

    /// The measures of what a block holds, with the padding and borders of
    /// the block, in a grid `width` wide, which the ratios of nested grids'
    /// tracks are of.
    fn flow_measures(&mut self, child: &TextFlow, width: Abs) -> Measures {
        match child {
            TextFlow::Paragraph(i) => (self.paragraph)(*i),
            TextFlow::Block(block) => self.block_measures(block, width),
        }
    }

    /// The measures container `index`, opened by `trigger`, gives the
    /// content of `block` in a grid `width` wide, from `core`, the core's
    /// measures of it as one column: memoised for the layout.
    fn container_measures(
        &mut self,
        block: &TextBlock,
        width: Abs,
        index: usize,
        trigger: Value,
        core: Measures,
    ) -> Measures {
        if let Some(m) = self.measured.get(&(block.location, width)) {
            return *m;
        }
        let Some(container) = self.containers.get(index) else {
            return core;
        };
        let mut cx = MeasureCx {
            core: IntrinsicSizes::new(core.min, core.max),
            containers: self.containers,
            index,
            style: &block.style,
        };
        let flow = ChildFlow::new(block.location, trigger, 0);
        let sizes = container.measure(&flow, &mut cx);
        // Widths no page could hold are a faulty container's: the core's
        // own measures stand in for them (SPEC §3.5).
        let sane = |w: Abs| w.to_pt().is_finite() && w.to_pt().abs() <= MAX_MEASURE;
        let m = if sane(sizes.min) && sane(sizes.max) {
            let min = sizes.min.max(Abs::zero());
            Measures {
                min,
                max: sizes.max.max(min),
            }
        } else {
            core
        };
        self.measured.insert((block.location, width), m);
        m
    }

    pub(super) fn block_measures(&mut self, block: &TextBlock, width: Abs) -> Measures {
        // A block whose `width` is a length is that wide, whatever it
        // holds (SPEC §7.2, D-1632-1).
        if let Some(BlockWidth::Length(length)) =
            super::flow::asked_width(block, self.props, self.pictures)
        {
            // What it holds that stands in the box around both still asks
            // for its width there (D-1646-1).
            if self.holds_in_body(block) {
                self.content_measures(block, width);
            }
            return Measures {
                min: length,
                max: length,
            };
        }
        self.content_measures(block, width)
    }

    /// Whether a block inside `block` stands in the body's box.
    fn holds_in_body(&self, block: &TextBlock) -> bool {
        block.children.iter().any(|child| match child {
            TextFlow::Block(b) => super::flow::in_body(b, self.props) || self.holds_in_body(b),
            TextFlow::Paragraph(_) => false,
        })
    }

    /// The measures of `block` by what it holds, whatever its `width`.
    fn content_measures(&mut self, block: &TextBlock, width: Abs) -> Measures {
        let boxed = BlockBox::of(&block.style, self.props, block.span, Abs::zero(), width);
        let extra = self.inset(block, width);
        let mut out = Measures::default();
        if matches!(block.table, Some(TableRole::Grid { .. })) {
            // A nested grid at the width it would have alone: its tracks'
            // least sizes, and its sizes with every cell at max-content.
            let inner = boxed.content().1;
            let layout = self.grid(block, &boxed);
            let font_size = length(&block.style, self.props, "font-size");
            let tracks = block
                .style
                .value(self.props, super::builtin(self.props, "column-tracks"))
                // A ratio of the cell's width needs no width of its own.
                .and_then(|v| parse_tracks(v, font_size, Abs::zero()))
                .unwrap_or_default();
            let mut min = vec![Abs::zero(); layout.columns.len()];
            let mut max = vec![Abs::zero(); layout.columns.len()];
            for (child, place) in block.children.iter().zip(&layout.places) {
                let m = self.cell_measures(child, inner);
                if place.colspan == 1 && place.column < min.len() {
                    min[place.column] = min[place.column].max(m.min);
                    max[place.column] = max[place.column].max(m.max);
                }
            }
            for (c, track) in tracks.iter().enumerate().take(min.len()) {
                if let Some(fixed) = track.min {
                    min[c] = min[c].max(fixed);
                    max[c] = max[c].max(fixed);
                }
            }
            out.grow(Measures {
                min: total(&min),
                max: total(&max),
            });
        } else {
            if let Some(natural) = (self.display)(block.location).filter(|_| block.part.is_none()) {
                out.grow(Measures {
                    min: natural,
                    max: natural,
                });
            }
            let framing = super::flow::frames(block, self.props, self.containers);
            let around = framing.then(|| std::mem::take(&mut self.framed));
            for child in &block.children {
                // A block in the margin takes no width in it (SPEC §7.6).
                if matches!(child, TextFlow::Block(b) if b.margin) {
                    continue;
                }
                let m = self.flow_measures(child, width);
                match child {
                    TextFlow::Block(b) if super::flow::in_body(b, self.props) => {
                        self.framed.grow(m);
                    }
                    _ => out.grow(m),
                }
            }
            if let Some(around) = around {
                out.grow(std::mem::replace(&mut self.framed, around));
            }
            // An element that opens a layout container is as wide as its
            // container measures it, from the core's measure of its content
            // as one column (SPEC §3.3, #1122).
            if !block.children.is_empty()
                && let Some((index, trigger)) = self.containers.find(&block.style, self.props)
            {
                out = self.container_measures(block, width, index, trigger, out);
            }
        }
        out.with(extra)
    }
}

/// The bands of a grid: the rows each joins, from the first to the last,
/// in order. Rows joined by a cell that spans them are one band.
pub(super) fn bands(layout: &GridLayout) -> Vec<(usize, usize)> {
    let mut reach: Vec<usize> = (0..layout.rows).collect();
    for place in &layout.places {
        let last = place.row + place.rowspan - 1;
        if let Some(r) = reach.get_mut(place.row) {
            *r = (*r).max(last.min(layout.rows.saturating_sub(1)));
        }
    }
    let mut out = Vec::new();
    let mut row = 0;
    while row < layout.rows {
        let mut end = reach[row];
        let mut r = row;
        while r <= end {
            end = end.max(reach[r]);
            r += 1;
        }
        out.push((row, end));
        row = end + 1;
    }
    out
}

/// The sum of lengths.
pub(super) fn total(lengths: &[Abs]) -> Abs {
    lengths.iter().fold(Abs::zero(), |sum, l| sum + *l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn pt(v: f64) -> Abs {
        Abs::pt(v)
    }

    fn m(min: f64, max: f64) -> Measures {
        Measures {
            min: pt(min),
            max: pt(max),
        }
    }

    #[test]
    fn a_spanning_cell_a_little_too_wide_is_no_overflow() {
        // #453: a cell spanning a fixed and a fractional track needs
        // 0.08pt more than the width, under the 0.1pt an overflow is
        // reported from: the tracks take what the cell needs, and none of
        // the width is left unfilled.
        let tracks = [
            Track {
                min: Some(pt(0.6848285424988378)),
                max: Grow::Fixed(pt(5.6179747182624045)),
            },
            Track {
                min: Some(pt(0.0)),
                max: Grow::Fr(4.936978301147857),
            },
        ];
        let cells = [(0, 2, m(27.682682991903516, 27.682682991903516))];
        let (sizes, overflow) = size_tracks(&tracks, &cells, pt(27.603047595729336));
        assert_eq!(overflow, Abs::zero());
        let total: f64 = sizes.iter().map(|s| s.to_pt()).sum();
        assert!((total - 27.682682991903516).abs() < 1e-6, "{total}");
    }

    #[test]
    fn fixed_auto_and_fractions() {
        let tracks = [
            Track::fixed(pt(50.0)),
            Track::AUTO,
            Track::fr(1.0),
            Track::fr(3.0),
        ];
        let cells = [(1, 1, m(20.0, 60.0))];
        let (sizes, over) = size_tracks(&tracks, &cells, pt(300.0));
        assert_eq!(over, Abs::zero());
        assert_eq!(sizes[0], pt(50.0));
        // The `auto` track reaches its max-content, and the fractions
        // share the rest, 190pt, one to three.
        assert!((sizes[1] - pt(60.0)).to_pt().abs() < 1e-6);
        assert!((sizes[2] - pt(47.5)).to_pt().abs() < 1e-6);
        assert!((sizes[3] - pt(142.5)).to_pt().abs() < 1e-6);
    }

    #[test]
    fn auto_tracks_share_in_proportion_to_their_deficit() {
        let tracks = [Track::AUTO, Track::AUTO];
        let cells = [(0, 1, m(10.0, 110.0)), (1, 1, m(10.0, 210.0))];
        let (sizes, _) = size_tracks(&tracks, &cells, pt(170.0));
        // 150pt left, deficits 100 and 200.
        assert!((sizes[0] - pt(60.0)).to_pt().abs() < 1e-6);
        assert!((sizes[1] - pt(110.0)).to_pt().abs() < 1e-6);
    }

    #[test]
    fn spanning_cells_grow_auto_tracks() {
        let tracks = [Track::fixed(pt(20.0)), Track::AUTO, Track::AUTO];
        let cells = [(0, 3, m(100.0, 100.0))];
        let (sizes, over) = size_tracks(&tracks, &cells, pt(50.0));
        assert_eq!(sizes[0], pt(20.0));
        assert!((sizes[1] - pt(40.0)).to_pt().abs() < 1e-6);
        assert!((sizes[2] - pt(40.0)).to_pt().abs() < 1e-6);
        assert!((over - pt(50.0)).to_pt().abs() < 1e-6);
    }

    #[test]
    fn overfull_grids_have_empty_fractions() {
        let tracks = [Track::fixed(pt(80.0)), Track::fr(1.0)];
        let (sizes, over) = size_tracks(&tracks, &[], pt(50.0));
        assert_eq!(sizes, [pt(80.0), Abs::zero()]);
        assert!((over - pt(30.0)).to_pt().abs() < 1e-6);
    }

    fn arb_track() -> impl Strategy<Value = Track> {
        prop_oneof![
            (0.0..200.0f64).prop_map(|v| Track::fixed(pt(v))),
            Just(Track::AUTO),
            (0.1..5.0f64).prop_map(Track::fr),
            ((0.0..100.0f64), (0.0..200.0f64)).prop_map(|(a, b)| Track {
                min: Some(pt(a)),
                max: Grow::Fixed(pt(a.max(b))),
            }),
            (0.0..100.0f64).prop_map(|a| Track {
                min: Some(pt(a)),
                max: Grow::Auto,
            }),
        ]
    }

    fn arb_case() -> impl Strategy<Value = (Vec<Track>, Vec<(usize, usize, Measures)>, f64)> {
        prop::collection::vec(arb_track(), 1..7).prop_flat_map(|tracks| {
            let n = tracks.len();
            let cell = (0..n, 1..=3usize, 0.0..150.0f64, 0.0..300.0f64).prop_map(
                move |(first, span, min, extra)| (first, span.min(n - first), m(min, min + extra)),
            );
            (
                Just(tracks),
                prop::collection::vec(cell, 0..10),
                0.0..800.0f64,
            )
        })
    }

    proptest! {
        /// Track sizing (SPEC §7.4, §14.2): sizes are finite and never
        /// negative; fixed tracks take their length; `auto` tracks hold
        /// the min-content of the cells that span only them; spanning
        /// cells get their min-content where they span an `auto` track;
        /// the overflow is what the sizes need beyond the width; and with
        /// a fraction, the sizes leave none of the width unfilled.
        #[test]
        fn track_sizing((tracks, cells, width) in arb_case()) {
            let width = pt(width);
            let (sizes, overflow) = size_tracks(&tracks, &cells, width);
            prop_assert_eq!(sizes.len(), tracks.len());
            for s in &sizes {
                prop_assert!(s.is_finite() && *s >= Abs::zero());
            }
            for (track, size) in tracks.iter().zip(&sizes) {
                if let (Some(min), Grow::Fixed(max)) = (track.min, track.max)
                    && min == max
                {
                    prop_assert!((*size - min).to_pt().abs() < 1e-6);
                }
                if let Some(min) = track.min {
                    prop_assert!(size.to_pt() >= min.to_pt() - 1e-6);
                }
            }
            for &(first, span, m) in &cells {
                if span == 1 && tracks[first].min.is_none() {
                    prop_assert!(sizes[first].to_pt() >= m.min.to_pt() - 1e-6);
                }
                let range = first..first + span;
                if span > 1 && range.clone().any(|i| tracks[i].is_auto()) {
                    let have: f64 = sizes[range].iter().map(|s| s.to_pt()).sum();
                    prop_assert!(have >= m.min.to_pt() - 1e-6);
                }
            }
            let total: f64 = sizes.iter().map(|s| s.to_pt()).sum();
            let over = total - width.to_pt();
            if over > 0.1 {
                prop_assert!((overflow.to_pt() - over).abs() < 1e-6);
            } else {
                prop_assert_eq!(overflow, Abs::zero());
            }
            // Fractions leave no room unfilled. The sizes may still need
            // more than the width, by less than the 0.1pt an overflow is
            // reported from (#453).
            let fractions = tracks.iter().any(|t| t.fraction().is_some_and(|f| f > 0.0));
            if fractions {
                prop_assert!(over > -1e-6, "{total} in {}", width.to_pt());
            }
        }
    }
}
