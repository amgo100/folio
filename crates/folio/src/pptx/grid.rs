//! Grids as shapes (SPEC §11.3, #1639): a grid whose `pptx-grid` asks for
//! shapes, or that is `auto` and holds what a PowerPoint table cannot, is
//! written as Folio's layout sets it: each cell a text box at its laid-out
//! box, with its background, borders and corners, its text in the styles of
//! the master's body, and what a table drops (pictures, drawings, display
//! formulas, grids and elements grouped themselves) as shapes of their own
//! above it.
//!
//! The boxes are one group, which PowerPoint moves and sizes as one. A
//! grid that a step changes inside is not grouped, as PowerPoint plays no
//! effect on part of a group (#1402): each cell is then a group of its
//! own, and a cell a step changes inside has its text apart from its box,
//! so that each comes in by its own effect.

use std::collections::{HashMap, HashSet};

use folio_component::{Abs, ExportBlock, Location, Mapping, Value};
use folio_core::layout::BlockBox;
use folio_core::pipeline::slides::Slide;
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::{SpaceKind, TableRole, TextBlock, TextFlow};
use folio_ooxml::deck::{Color, Frame, Paragraph, Shape, Table, TableCell, TextBody};
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::EMU_PER_PT;
use super::boxed::{BoxedText, InnerBox, Laid, Step, block_id, divided};
use super::cx::Cx;
use super::extents::{Boxes, frame_of, nested_box};
use super::lines::{SINGLE, Whole};
use super::looks::{Backdrop, Look};
use super::measured::{Measured, space_points};
use super::place::{Free, FreeKind};
use super::seat::{hang_items, laid_within};
use super::steps::Shown;
use super::styles::ThemeFonts;
use crate::office_shapes::{emu, line_wants};

/// What a grid's cells draw together, or, where a step changes the grid,
/// what one of them does ([`FreeKind::Cells`]).
pub(super) struct Cells {
    /// What it is, which names its group.
    name: String,
    /// The grid, and where it is written.
    grid: Location,
    span: Span,
    /// The grid's own look, whose rounded corners its cells follow, and
    /// whether this draws it.
    look: Look,
    draws_grid: bool,
    /// The rule below its header rows, with the cells it stands below.
    rule: Option<(folio_ooxml::deck::Outline, Vec<Location>)>,
    /// How many rows and columns it has.
    tracks: (usize, usize),
    cells: Vec<Cell>,
    /// Whether its text is in the styles of the master's body.
    master_text: bool,
    /// Whether the text box of a cell that draws no box is as much wider as
    /// its line lacks to stay whole.
    pub(super) wider: bool,
}

/// The rounded corners of a grid that a cell stands in, whose inner edge
/// the cell follows there (SPEC §7.2).
pub(super) struct Corners {
    /// The grid, its look, and which of its corners the cell stands in.
    grid: Location,
    look: Look,
    stands: [bool; 4],
}

impl Corners {
    /// Those of a cell at `place` in a grid of `tracks` rows and columns.
    fn of(
        grid: Location,
        look: Look,
        place: &folio_core::layout::Place,
        tracks: (usize, usize),
    ) -> Self {
        Self {
            grid,
            look,
            stands: stands(place, tracks),
        }
    }

    /// Rounds the corners of a cell's own `radius` that follow the grid's.
    pub(super) fn follow(&self, boxes: &Boxes, radius: &mut [folio_core::layout::Radius; 4]) {
        // At Folio's size, as the backdrop is drawn before it is scaled.
        if let Some((_, _, grid)) = boxes.get(&self.grid) {
            let frame = Frame {
                x: 0,
                y: 0,
                width: emu(grid.size.width),
                height: emu(grid.size.height),
            };
            follow(&self.look, frame, self.stands, radius);
        }
    }
}

/// Which corners of its grid a cell at `place` stands in: top left, top
/// right, bottom right and bottom left.
fn stands(place: &folio_core::layout::Place, (rows, columns): (usize, usize)) -> [bool; 4] {
    let (top, left) = (place.row == 0, place.column == 0);
    let bottom = place.row + place.rowspan >= rows;
    let right = place.column + place.colspan >= columns;
    [top && left, top && right, bottom && right, bottom && left]
}

/// Rounds the corners of a cell, where it rounds none itself, in the
/// corners of its grid that it `stands` in: they follow the inner edge of
/// the grid, of `look` at `frame`.
fn follow(
    look: &Look,
    frame: Frame,
    stands: [bool; 4],
    radius: &mut [folio_core::layout::Radius; 4],
) {
    if !radius.iter().all(folio_core::layout::Radius::is_zero) {
        return;
    }
    let corners = look.radii(frame);
    let [l, t, r, b] = look.padding;
    let insets = [(l, t), (r, t), (r, b), (l, b)];
    for i in 0..4 {
        let inset = insets[i].0.max(insets[i].1) as f64 / EMU_PER_PT;
        if stands[i] && corners[i] > inset {
            radius[i].length = Abs::pt(corners[i] - inset);
        }
    }
}

/// Shares the box of a grid or a cell between its panel, of `look`, and
/// the `backdrop` over it. Where the backdrop has a grid
/// (`background-grid`), which lies between the box's colour and its
/// borders, it draws them all, whichever step is shown; else the panel
/// draws the box.
fn share_box(look: &mut Look, backdrop: &mut Backdrop) {
    let fill = look.fill.take();
    match backdrop.drawn.layers().0 {
        Some(_) => {
            look.borders = Default::default();
            backdrop.fill = match fill {
                Some(Color::Rgb(rgb)) => Some(rgb),
                _ => None,
            };
        }
        None => {
            look.fill = fill;
            backdrop.fill = None;
            backdrop.boxed.border = Default::default();
        }
    }
}

/// A cell of [`Cells`].
struct Cell {
    /// The cell, whose laid-out box it fills.
    at: Location,
    place: folio_core::layout::Place,
    look: Look,
    /// Whether this draws its box, or only its text.
    draws_box: bool,
    text: Option<CellText>,
}

/// The text of a cell.
struct CellText {
    body: TextBody,
    /// The block each of its paragraphs is the content of.
    owners: Vec<Location>,
    /// The blocks of the cell inside list items.
    listed: HashSet<Location>,
    /// Whether the boxes of inline elements stand on its lines.
    lined: bool,
    /// What stands in the cell but not in its text.
    elsewhere: Vec<Location>,
    /// How far below the top of the cell it starts, in EMU, once layout is
    /// known ([`settle`]).
    top: Option<i64>,
    /// How far below the top of the cell it ends, likewise.
    reach: i64,
    /// How far in from the cell's left and right its text stands, likewise.
    sides: Option<(i64, i64)>,
    /// The room that a line of it still lacks to stay whole, at its left
    /// and right, likewise.
    lacks: (i64, i64),
    /// The boxes that parts of a template draw in the cell, with its text
    /// in place of `body` and `owners` (#2061).
    boxed: Option<(Vec<InnerBox>, BoxedText)>,
}

impl CellText {
    /// The blocks that hold its paragraphs.
    fn all_owners(&self) -> impl Iterator<Item = Location> + '_ {
        let boxed = self.boxed.iter().flat_map(|(_, text)| &text.owners);
        self.owners.iter().chain(boxed).copied()
    }
}

/// A cell of a grid written as a table, where it starts.
pub(super) struct TablePlace {
    pub(super) row: usize,
    pub(super) col: usize,
    /// Whether it reaches the end of the last column.
    pub(super) ends: bool,
    /// The borders and padding at its left and at its right, and those at
    /// its top and at its bottom.
    pub(super) insets: (Abs, Abs),
    pub(super) heads: (Abs, Abs),
    /// Its line that needs the most room to stay whole, once layout is
    /// known ([`settle`]).
    pub(super) whole: Option<Whole>,
    /// Where its text stands, likewise.
    pub(super) stands: Option<Stands>,
    /// The cell's instance.
    pub(super) at: Location,
    /// The block each of its paragraphs is the content of.
    pub(super) owners: Vec<Location>,
    /// The slide's pictures that stand over it.
    pub(super) over: Vec<Location>,
}

/// Where the text of a table's cell stands, in EMU on the slide.
#[derive(Debug, Clone, Copy)]
pub(super) struct Stands {
    /// How far below the top of its cell in layout it starts.
    top: i64,
    /// How tall PowerPoint sets it, and how much less of that it counts
    /// where it places the text in its row ([`super::lines::LineSet::cut`]).
    height: i64,
    cut: i64,
}

impl TablePlace {
    /// The boxes that place its text, clear of the pictures that stand over
    /// it.
    pub(super) fn measured(&self) -> impl Iterator<Item = Location> + '_ {
        let text = std::iter::once(&self.at).chain(&self.owners);
        text.chain(&self.over).copied()
    }
}

/// The cells of a grid written as a table, and how it ends at the right.
#[derive(Default)]
pub(super) struct TableCells {
    pub(super) places: Vec<TablePlace>,
    /// The grid's own border and padding at its right.
    pub(super) inset: Abs,
    /// Whether what the grid draws goes on past tracks that leave part of
    /// its width free, and no cell draws anything at the end of its last
    /// track, which would go on with it.
    pub(super) goes_on: bool,
    /// Whether the last track is as wide as its content.
    pub(super) fitted: bool,
}

/// Whether a box draws lines or a fill that reach its right edge.
pub(super) fn reaches(boxed: &BlockBox) -> bool {
    let b = &boxed.border;
    b.top.is_some() || b.right.is_some() || b.bottom.is_some() || boxed.background.is_some()
}

/// Sizes a table's columns and rows as layout set its cells: each track
/// from where the cells that start in it start, the last to where its cells
/// end; equal shares where layout has no box for a cell. Gives the cells
/// the margins that set their text where layout has it (D-1986-1), and the
/// table's width: `frame`'s, or less where the table ends with its tracks
/// (#1869). `scale` is that of the boxes' widths and heights.
pub(super) fn size_tracks(
    table: &mut Table,
    cells: &TableCells,
    frame: Frame,
    boxes: &Boxes,
    scale: (f64, f64),
) -> i64 {
    let columns = table.columns.len();
    let rows = table.rows.len();
    let mut xs: Vec<Option<i64>> = vec![None; columns];
    let mut ys: Vec<Option<i64>> = vec![None; rows];
    let mut end = None;
    for place in &cells.places {
        if let Some((origin, size, _)) = boxes.get(&place.at) {
            let (x, y) = (emu(origin.x) - frame.x, emu(origin.y) - frame.y);
            let (col, row) = (place.col, place.row);
            xs[col] = Some(xs[col].map_or(x, |old| old.min(x)));
            ys[row] = Some(ys[row].map_or(y, |old| old.min(y)));
            if place.ends {
                end = end.max(Some(x + emu(size.width)));
            }
        }
    }
    // The size of each track, and whether they are layout's.
    let tracks = |starts: &[Option<i64>], total: i64| -> (Vec<i64>, bool) {
        let n = starts.len().max(1) as i64;
        // Every track needs a cell that starts in it, in order; otherwise
        // the tracks take equal shares.
        let known: Vec<i64> = starts.iter().map(|s| s.unwrap_or(-1)).collect();
        let ordered =
            known.first().is_some_and(|f| *f >= 0) && known.windows(2).all(|w| w[1] > w[0]);
        if !ordered {
            return (vec![total / n; starts.len()], false);
        }
        let mut out = Vec::with_capacity(starts.len());
        for (i, start) in known.iter().enumerate() {
            // The first track from the frame's edge, so the tracks fill it.
            let start = if i == 0 { &0 } else { start };
            let end = known.get(i + 1).copied().unwrap_or(total);
            out.push((end - start).max(0));
        }
        (out, true)
    };
    let (heights, rows_laid) = tracks(&ys, frame.height);
    for (row, height) in table.rows.iter_mut().zip(heights) {
        row.0 = height;
    }

    // Tracks narrower than the grid's box leave room at its end, but for
    // what rounding makes.
    let own = |length: Abs| emu(length * scale.0);
    let end = end.unwrap_or(frame.width);
    let room = frame.width - own(cells.inset) - end;
    let (widths, columns_laid) = tracks(&xs, end);
    table.columns = widths;
    // The lines of a track as wide as its content just fit, where PowerPoint,
    // which sets text a little wider, would break them.
    let last = table.columns.last().copied().unwrap_or(0);
    let wants = match cells.fitted {
        true => emu(line_wants(Abs::pt(last as f64 / EMU_PER_PT))),
        false => 0,
    };
    // What the grid draws goes on over the room, which is in the right
    // margin of the last column's cells: their text is as wide as in layout.
    let (beside, width) = match room > wants + MIN_ROOM {
        true if cells.goes_on => (Some(frame.width - end - wants), frame.width),
        true => (None, end + wants),
        false => (None, frame.width),
    };
    if let Some(last) = table.columns.last_mut() {
        *last += width - end;
    }
    set_margins(
        table,
        cells,
        (frame.x, frame.y),
        boxes,
        (columns_laid, rows_laid),
        scale,
        (beside, wants),
    );
    keep_whole(table, cells, boxes, scale.0);
    width
}

/// Gives the cells of a table whose tracks have their sizes the margins that
/// set their text where layout has it (D-1986-1), from the table's `origin`:
/// at the sides, their padding and what their track has beside them; above
/// and below, what puts the first line on layout's baseline. Tracks that are
/// not layout's (`laid`) leave the cells their padding. The last column has
/// the room `wants` that its lines need and, where what the grid draws goes on
/// past its tracks, the room `beside` them.
fn set_margins(
    table: &mut Table,
    cells: &TableCells,
    origin: (i64, i64),
    boxes: &Boxes,
    laid: (bool, bool),
    scale: (f64, f64),
    (beside, wants): (Option<i64>, i64),
) {
    use folio_ooxml::deck::{Align, Anchor};
    let ends = |sizes: &mut dyn Iterator<Item = i64>, first: usize, span: usize| {
        let (mut from, mut to) = (0, 0);
        for (i, size) in sizes.enumerate().take(first + span) {
            from += if i < first { size } else { 0 };
            to += size;
        }
        (from, to)
    };
    for place in &cells.places {
        let Some(TableCell::Cell {
            body,
            colspan,
            rowspan,
            ..
        }) = (table.rows.get(place.row)).and_then(|(_, cells)| cells.get(place.col))
        else {
            continue;
        };
        let (l, r) = (emu(place.insets.0 * scale.0), emu(place.insets.1 * scale.0));
        let (above, below) = (emu(place.heads.0 * scale.1), emu(place.heads.1 * scale.1));
        let boxed = boxes.get(&place.at).map(|(at, size, _)| {
            let (x, y) = (emu(at.x) - origin.0, emu(at.y) - origin.1);
            (x, y, x + emu(size.width))
        });
        // A track as wide as its content breaks no line, in whatever font
        // PowerPoint shows it, so the room beside it is only in the margin of
        // text that does not start at the left.
        let placed = |p: &Paragraph| matches!(p.align, Some(Align::Center | Align::End));
        let free = beside.is_some() && cells.fitted && !body.paragraphs.iter().any(placed);
        let mut sides = (l, r);
        if let Some((x, _, to)) = boxed.filter(|_| laid.0) {
            let columns = &mut table.columns.iter().copied();
            let (from, until) = ends(columns, place.col, *colspan as usize);
            sides.0 += (x - from).max(0);
            if !(place.ends && free) {
                let wants = if place.ends { wants } else { 0 };
                sides.1 = (sides.1 + until - to - wants).max(0);
            }
        } else if place.ends && !free {
            sides.1 += beside.unwrap_or(0);
        }
        let rows = &mut table.rows.iter().map(|(height, _)| *height);
        let (from, until) = ends(rows, place.row, *rowspan as usize);
        let mut heads = (above, below);
        if body.is_empty() {
            // Its row grows for no more than its empty line.
            let spare = (until - from - EMPTY_LINE).max(0);
            heads = (above.min(spare / 2), below.min(spare / 2));
        }
        if let Some(stands) = place.stands {
            let start = stands.top.max(0);
            heads = (start, above + below - start);
            if let Some((_, y, _)) = boxed.filter(|_| laid.1) {
                let start = (stands.top + (y - from).max(0)).max(0);
                let kept = stands.height - stands.cut;
                // What is left beside the text in its rows, and below it.
                let spare = (until - from - kept).max(0);
                heads = match body.anchor {
                    None | Some(Anchor::Top) => {
                        let left = until - from - start - stands.height;
                        (start, left.min(above + below - stands.top))
                    }
                    // Half of what is between the margins is above it.
                    Some(Anchor::Middle) => {
                        let apart = (2 * start - spare).clamp(-spare, spare);
                        let both = (above + below).clamp(apart.abs(), spare.max(apart.abs()));
                        ((both + apart) / 2, (both - apart) / 2)
                    }
                    Some(Anchor::Bottom) => (above.min(start), spare - start),
                };
            }
        }
        if let Some(TableCell::Cell {
            top,
            bottom,
            left,
            right,
            ..
        }) = (table.rows.get_mut(place.row)).and_then(|(_, cells)| cells.get_mut(place.col))
        {
            (*left, *right) = (Some(sides.0), Some(sides.1));
            (*top, *bottom) = (Some(heads.0.max(0)), Some(heads.1.max(0)));
        }
    }
}

/// How tall PowerPoint sets the line of a cell without text, in its own 18pt,
/// in EMU.
const EMPTY_LINE: i64 = 274_320;

/// Says of the text of a table's header row that is not bold that it is not:
/// PowerPoint's table style makes the row bold, where the stylesheet did not
/// and layout measured it so (D-1890-2).
pub(super) fn own_weight(table: &mut Table) {
    let head = table.rows.first_mut().filter(|_| table.header);
    for cell in head.into_iter().flat_map(|(_, cells)| cells) {
        let TableCell::Cell { body, .. } = cell else {
            continue;
        };
        for paragraph in &mut body.paragraphs {
            let runs = paragraph.runs.iter_mut().map(|r| &mut r.style);
            let math = paragraph.math.iter_mut().map(|m| &mut m.style);
            for style in runs.chain(math) {
                style.bold.get_or_insert(false);
            }
        }
    }
}

/// Gives the lines of a table's cells that just fit their columns in layout
/// the room PowerPoint needs to keep them whole, from the cells' margins
/// (D-1890-1): on the side that a line does not stand at, so that nothing
/// moves.
fn keep_whole(table: &mut Table, cells: &TableCells, boxes: &Boxes, scale: f64) {
    let own = |length: Abs| emu(length * scale);
    for place in &cells.places {
        let cell = table.rows.get_mut(place.row);
        let (
            Some(whole),
            Some((_, size, _)),
            Some(TableCell::Cell {
                body,
                colspan,
                left: Some(left),
                right: Some(right),
                ..
            }),
        ) = (
            place.whole,
            boxes.get(&place.at),
            cell.and_then(|(_, cells)| cells.get_mut(place.col)),
        )
        else {
            continue;
        };
        let columns = table.columns.iter().skip(place.col).take(*colspan as usize);
        // What stands beside the line in its cell in layout, such as the
        // indent of a list item.
        let laid = own(place.insets.0 + place.insets.1 + whole.slot);
        let beside = (emu(size.width) - laid).max(0);
        let room = columns.sum::<i64>() - *left - *right;
        // PowerPoint does not scale text with its slide.
        let lacking = emu(whole.text + whole.wants) + beside - room;
        if lacking > MIN_ROOM
            && let Some(open) = open_sides(body)
        {
            (*left, *right) = give(lacking, open, (*left, *right)).0;
        }
    }
}

/// The sides, left and right, of a text that none of its lines stands at,
/// where it can take room without moving; `None` where its paragraphs are
/// not aligned alike.
pub(super) fn open_sides(body: &TextBody) -> Option<(bool, bool)> {
    use folio_ooxml::deck::Align;
    let of = |p: &Paragraph| match p.align {
        Some(Align::Center) => (true, true),
        Some(Align::End) => (true, false),
        _ => (false, true),
    };
    let open = of(body.paragraphs.first()?);
    let alike = body.paragraphs.iter().all(|p| of(p) == open);
    // An item's indent is from the left, which has to stay.
    let hung = open.0 && body.paragraphs.iter().any(|p| p.hang.is_some());
    (alike && !hung).then_some(open)
}

/// Takes `lacking` from the margins at the left and right on the `open`
/// sides, from both alike for centred text: gives the margins, and what
/// they do not have.
pub(super) fn give(
    lacking: i64,
    open: (bool, bool),
    (left, right): (i64, i64),
) -> ((i64, i64), i64) {
    match open {
        (true, true) => {
            let each = ((lacking + 1) / 2).min(left).min(right).max(0);
            ((left - each, right - each), (lacking - 2 * each).max(0))
        }
        (true, false) => {
            let given = lacking.min(left).max(0);
            ((left - given, right), lacking - given)
        }
        _ => {
            let given = lacking.min(right).max(0);
            ((left, right - given), lacking - given)
        }
    }
}

/// The least room beside a table's tracks that is more than rounding, in
/// EMU: a tenth of a point.
const MIN_ROOM: i64 = 1_270;

/// Sets the text of a table's cells as that of a cell written as a shape, its
/// lines as far apart as layout has them (D-1986-1) and clear of the pictures
/// that stand over it (#1797), and notes where it stands and the line of each
/// cell that needs the most room.
fn settle_table(
    table: &mut Table,
    places: &mut [TablePlace],
    measured: Measured<'_>,
    scale: (f64, f64),
    pad: &dyn Fn(Location) -> [i64; 4],
) {
    let single = Measured {
        natural: true,
        ..measured
    };
    for place in places.iter_mut() {
        place.whole = measured.whole(&place.owners);
        let cell = table.rows.get_mut(place.row);
        let cell = cell.and_then(|(_, cells)| cells.get_mut(place.col));
        let Some(TableCell::Cell { body, .. }) = cell else {
            continue;
        };
        if place.owners.is_empty() || body.paragraphs.len() != place.owners.len() {
            continue;
        }
        let settled = |body: TextBody, measured: Measured<'_>| {
            let mut text = CellText {
                boxed: None,
                body,
                owners: place.owners.clone(),
                listed: HashSet::new(),
                lined: false,
                elsewhere: place.over.clone(),
                top: None,
                reach: 0,
                sides: None,
                lacks: (0, 0),
            };
            settle_text(&mut text, place.at, measured, scale, pad);
            text
        };
        let on_slide = |v: i64| (v as f64 * scale.1).round() as i64;
        let mut cut = 0;
        // Wrapped text with a tall formula, whose line the percentage would
        // widen as a whole, keeps PowerPoint's own spacing.
        let mut text = if let Some(rise) = measured.grows(&place.owners) {
            let mut text = settled(std::mem::take(body), single);
            text.top = text.top.map(|top| top - on_slide(rise));
            text
        } else {
            let one = measured.is_one_line(&place.owners).then(|| body.clone());
            let text = settled(std::mem::take(body), measured);
            // So does a line that would start above its cell, which has too
            // little padding.
            match one.filter(|_| text.top.is_some_and(|top| top < 0)) {
                Some(body) => settled(body, single),
                None => {
                    cut = place.owners.last().map_or(0, |last| measured.cut(*last));
                    text
                }
            }
        };
        place.stands = text.top.map(|top| Stands {
            top,
            height: text.reach - top,
            cut: on_slide(cut),
        });
        // Beside pictures its text is where layout aligns it.
        if text.top.is_some() && !place.over.is_empty() {
            text.body.anchor = None;
        }
        *body = text.body;
    }
}

impl Cells {
    /// The boxes it is placed at.
    pub(super) fn boxes(&self) -> impl Iterator<Item = Location> + '_ {
        let below = self.rule.iter().flat_map(|(_, cells)| cells);
        std::iter::once(self.grid)
            .chain(below.copied())
            .chain(self.cells.iter().map(|c| c.at))
    }

    /// The blocks that hold its paragraphs.
    pub(super) fn owners(&self) -> impl Iterator<Item = Location> + '_ {
        let texts = self.cells.iter().filter_map(|c| c.text.as_ref());
        texts.flat_map(CellText::all_owners)
    }

    /// Every box [`settle`] measures.
    pub(super) fn measured(&self) -> impl Iterator<Item = Location> + '_ {
        let texts = self.cells.iter().filter_map(|c| c.text.as_ref());
        self.boxes()
            .chain(texts.flat_map(|t| t.all_owners().chain(t.elsewhere.iter().copied())))
    }

    /// Each text of its cells, with the block each paragraph is of.
    pub(super) fn texts_mut(&mut self) -> impl Iterator<Item = (&mut TextBody, &[Location])> {
        let texts = self.cells.iter_mut().filter_map(|c| c.text.as_mut());
        texts.map(|text| match &mut text.boxed {
            Some((_, boxed)) => (&mut boxed.body, &boxed.owners[..]),
            None => (&mut text.body, &text.owners[..]),
        })
    }

    /// Its group of shapes, each box where `boxes` has it, else its share
    /// of `fallback`; `None` where it draws nothing.
    pub(super) fn placed(self, boxes: &Boxes, fallback: Frame) -> Option<Shape> {
        let frame_at = |at: &Location| boxes.get(at).map(|(o, s, _)| frame_of(*o, *s));
        let grid = frame_at(&self.grid).unwrap_or(fallback);
        let (rows, columns) = self.tracks;
        let mut panels = Vec::new();
        let mut lines = Vec::new();
        let drawn = |p: &folio_ooxml::deck::Panel| {
            p.fill.is_some() || p.outline.is_some() || !p.body.is_empty()
        };
        if self.draws_grid {
            let panel = self.look.panel(grid, None, TextBody::default(), &mut lines);
            panels.extend(drawn(&panel).then_some(panel));
        }
        for cell in self.cells {
            let place = &cell.place;
            let share = |from: i64, size: i64, first: usize, span: usize, of: usize| {
                let of = of.max(1) as i64;
                let at = size * first as i64 / of;
                (from + at, size * (first + span) as i64 / of - at)
            };
            let frame = frame_at(&cell.at).unwrap_or_else(|| {
                let (x, width) = share(grid.x, grid.width, place.column, place.colspan, columns);
                let (y, height) = share(grid.y, grid.height, place.row, place.rowspan, rows);
                Frame {
                    x,
                    y,
                    width,
                    height,
                }
            });
            let mut look = match cell.draws_box {
                true => cell.look,
                false => Look {
                    padding: cell.look.padding,
                    ..Look::default()
                },
            };
            if cell.draws_box {
                let stands = stands(place, self.tracks);
                follow(&self.look, grid, stands, &mut look.radius);
            }
            if let Some((left, right)) = cell.text.as_ref().and_then(|t| t.sides) {
                (look.padding[0], look.padding[2]) = (left, right);
            }
            let mut text = cell.text;
            let frame = match &text {
                Some(text) if self.wider && !look.draws() => {
                    let (left, right) = text.lacks;
                    Frame {
                        x: frame.x - left,
                        width: frame.width + left + right,
                        ..frame
                    }
                }
                _ => frame,
            };
            let boxed = text.as_mut().and_then(|text| text.boxed.take());
            let (body, top) = text.map(|t| (t.body, t.top)).unwrap_or_default();
            let has_text = !body.is_empty();
            let panel = folio_ooxml::deck::Panel {
                master_text: self.master_text && has_text,
                ..look.panel(frame, top, body, &mut lines)
            };
            panels.extend(drawn(&panel).then_some(panel));
            let Some((inner, text)) = boxed else {
                continue;
            };
            let found = |path: &[Step]| {
                let (_, whole, fragment) = boxes.get(&cell.at)?;
                let (at, size) = nested_box(fragment, path)?;
                // On a slide scaled to PowerPoint's sizes, as its cell is.
                let share = |to: Abs, from: Abs| to.to_pt() / from.to_pt().max(f64::MIN_POSITIVE);
                let across = share(whole.width, fragment.size.width);
                let down = share(whole.height, fragment.size.height);
                Some(Frame {
                    x: frame.x + emu(at.x * across),
                    y: frame.y + emu(at.y * down),
                    width: emu(size.width * across),
                    height: emu(size.height * down),
                })
            };
            let inside = Laid::new(inner, found);
            let own = (frame, look.bare());
            panels.extend(inside.boxes(&mut lines));
            let pieces = text.pieces(|block| inside.number(block));
            for panel in inside.texts(pieces, &own, &mut lines) {
                panels.push(folio_ooxml::deck::Panel {
                    master_text: self.master_text,
                    ..panel
                });
            }
        }
        if let Some((outline, header)) = self.rule {
            let foot = header
                .iter()
                .filter_map(frame_at)
                .map(|f| f.y + f.height)
                .max();
            if let Some(foot) = foot {
                let [l, _, r, _] = self.look.padding;
                // Its foot at the header's, as layout draws it.
                let y = foot - outline.width / 2;
                lines.push(folio_ooxml::deck::Line {
                    from: (grid.x + l, y),
                    to: (grid.x + (grid.width - r).max(l), y),
                    outline,
                    path: Vec::new(),
                });
            }
        }
        // The group's frame is everything in it.
        let edges = panels
            .iter()
            .map(|p| {
                let f = p.frame;
                (f.x, f.y, f.x + f.width, f.y + f.height)
            })
            .chain(lines.iter().map(|l| {
                let ((a, b), (c, d)) = (l.from, l.to);
                (a.min(c), b.min(d), a.max(c), b.max(d))
            }))
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))?;
        Some(Shape::Group {
            frame: Frame {
                x: edges.0,
                y: edges.1,
                width: edges.2 - edges.0,
                height: edges.3 - edges.1,
            },
            name: self.name,
            panels,
            lines,
            backdrop: None,
            ruled: None,
        })
    }
}

/// Sets the text of the grids in `free` where layout has it in their
/// cells: each cell's from where its first block starts, each later
/// block's from where its own does, below what stands between them, as
/// the slide's body keeps room for it (D-1432-1). Gives the grids that
/// layout broke across pages, with no room on their slide. Text with
/// shapes on its lines has them on layout's baselines.
pub(super) fn settle(
    free: &mut [Free],
    measured: Measured<'_>,
    scale: (f64, f64),
    pad: &dyn Fn(Location) -> [i64; 4],
) -> Vec<Span> {
    let mut broken = Vec::new();
    for item in free {
        let cells = match &mut item.kind {
            FreeKind::Cells(cells) => cells,
            FreeKind::Table(table, cells) => {
                settle_table(table, &mut cells.places, measured, scale, pad);
                continue;
            }
            _ => continue,
        };
        let boxes = |l: &Location| measured.extents.get(l).map_or(&[][..], |e| e.as_slice());
        if boxes(&cells.grid).windows(2).any(|w| w[0].0 != w[1].0) {
            broken.push(cells.span);
        }
        // The parts of a template in several cells are one block's.
        let mut seen = HashSet::new();
        for cell in &mut cells.cells {
            let Some(text) = &mut cell.text else {
                continue;
            };
            if let Some((_, text)) = &mut text.boxed {
                let page = boxes(&cell.at).first().map(|(page, _)| *page);
                text.settle(&mut [], measured, page, scale, &mut seen);
            } else {
                seen.extend(text.owners.iter().copied());
                settle_text(text, cell.at, measured, scale, pad);
            }
        }
    }
    broken
}

/// Sets the text of the cell `at` where layout has it ([`settle`]).
fn settle_text(
    text: &mut CellText,
    at: Location,
    measured: Measured<'_>,
    scale: (f64, f64),
    pad: &dyn Fn(Location) -> [i64; 4],
) {
    let boxes = |l: &Location| measured.extents.get(l).map_or(&[][..], |e| e.as_slice());
    let Some((page, whole)) = boxes(&at).first().copied() else {
        return;
    };
    let laid: Vec<_> = measured
        .laid(&text.owners, &text.elsewhere)
        .into_iter()
        .filter(|(_, p, _)| *p == page)
        .collect();
    // Each block's first paragraph, where its text starts and its
    // box ends, or where the text itself does (`true`).
    let mut blocks: Vec<(usize, Location, i64, i64, bool)> = Vec::new();
    // The sides of the text, but for lists, which PowerPoint
    // indents itself.
    let mut sides: Option<(i64, i64)> = None;
    for (i, owner) in text.owners.iter().enumerate() {
        if text.owners[..i].contains(owner) {
            continue;
        }
        if let Some((_, f)) = boxes(owner).iter().find(|(p, _)| *p == page) {
            let [left, top, right, _] = pad(*owner);
            let inside = Frame { y: f.y + top, ..*f };
            if !text.listed.contains(owner) {
                let (l, r) = (f.x + left, f.x + f.width - right);
                sides = Some(sides.map_or((l, r), |(a, b)| (a.min(l), b.max(r))));
            }
            let on_lines = measured
                .on_lines(*owner)
                .filter(|(p, ..)| text.lined && *p == page);
            let exact = text
                .body
                .paragraphs
                .get(i)
                .is_some_and(|p| p.math.is_empty())
                && !text.owners[i + 1..].contains(owner);
            let alone = !text.owners[i + 1..].contains(owner);
            let line = measured
                .on_first_line(*owner)
                .or_else(|| measured.on_lone(*owner))
                .filter(|(p, ..)| !text.lined && *p == page);
            let opens = measured.text_top(&text.owners, *owner, page, inside, &laid);
            let (top, foot, fits) = match (on_lines.filter(|_| exact), line) {
                (Some((_, top, foot)), _) => (top, foot, true),
                (None, Some((_, top, foot))) if alone => (top, foot, true),
                (None, Some((_, top, _))) => (top, f.y + f.height, false),
                (None, None) => (opens, f.y + f.height, false),
            };
            // Clear of what opens its block, such as an image on its
            // line.
            let lower = match opens > inside.y {
                true => (opens - top - measured.blank(*owner)).max(0),
                false => 0,
            };
            let (top, foot) = (top + lower, foot + lower);
            blocks.push((i, *owner, top, foot, fits));
        }
    }
    for (paragraph, owner) in text.body.paragraphs.iter_mut().zip(&text.owners) {
        paragraph.line_percent = measured.line_percent(*owner).filter(|p| *p != SINGLE);
    }
    if text.lined {
        // Not where a formula may make a line taller.
        for (paragraph, owner) in text.body.paragraphs.iter_mut().zip(&text.owners) {
            if paragraph.math.is_empty() {
                paragraph.line_spacing = measured.line_spacing(*owner);
            }
        }
    }
    text.sides = sides.map(|(left, right)| {
        let x = |v: i64| (v.max(0) as f64 * scale.0).round() as i64;
        (x(left - whole.x), x(whole.x + whole.width - right))
    });
    if text.lined {
        let own = pad(at);
        let (left, right) = text.sides.unwrap_or((own[0], own[2]));
        let x = |v: i64| (v as f64 * scale.0).round() as i64;
        let across = (x(whole.x) + left, x(whole.width) - left - right);
        hang_items(&mut text.body, &text.owners, across, measured, scale);
    }
    // A line that just fits its cell takes the room it lacks in PowerPoint
    // from the cell's padding (D-1890-1).
    if let Some(whole) = measured.whole(&text.owners)
        && text.body.columns.is_none()
        && let Some(open) = open_sides(&text.body)
    {
        let own = pad(at);
        // PowerPoint does not scale text with its slide.
        let lacking = emu(whole.text + whole.wants) - emu(whole.slot * scale.0);
        if lacking > 0 {
            let sides = text.sides.unwrap_or((own[0], own[2]));
            let (sides, left) = give(lacking, open, sides);
            text.sides = Some(sides);
            text.lacks = match open {
                (true, true) => ((left + 1) / 2, (left + 1) / 2),
                (true, false) => (left, 0),
                _ => (0, left),
            };
        }
    }
    let mut reached = None;
    for (k, (i, owner, top, bottom, fits)) in blocks.iter().enumerate() {
        match reached {
            None => {
                // Its first line may start above its box.
                let down = (top - whole.y).max(-measured.blank(text.owners[*i]));
                text.top = Some((down as f64 * scale.1).round() as i64);
            }
            Some(reached) if *top > reached => {
                text.body.paragraphs[*i].space_before = Some(space_points(top - reached, scale));
            }
            Some(_) => {}
        }
        // How tall PowerPoint sets it, less what is laid in it.
        let end = blocks
            .get(k + 1)
            .map_or(*bottom, |next| (*bottom).min(next.2));
        let within = laid_within(&laid, page, *top, end);
        let height = (end - top - within).max(0) as f64;
        let tighter = match text.lined || *fits {
            true => 1.0,
            false => measured.tighter(*owner),
        };
        let height = height * tighter;
        reached = Some(reached.map_or(*top, |r: i64| r.max(*top)) + height as i64);
    }
    if let Some(reached) = reached {
        text.reach = ((reached - whole.y) as f64 * scale.1).round() as i64;
    }
}

/// The elements a slide's steps change, for the grids that hold them.
#[derive(Default)]
pub(super) struct Changed {
    /// What a control shows, hides or emphasises, or a `:step` rule
    /// restyles.
    at: HashSet<Location>,
    /// What holds one of them.
    around: HashSet<Location>,
}

impl Changed {
    pub(super) fn new(
        slide: &Slide,
        styles: Option<&folio_core::pipeline::steps::SlideSteps>,
        parents: &HashMap<Location, Location>,
    ) -> Self {
        let restyled = styles.iter().flat_map(|s| &s.steps);
        let at: HashSet<Location> = slide
            .controls
            .iter()
            .map(|c| c.location)
            .chain(restyled.flat_map(|s| s.restyled.iter().map(|(l, _)| *l)))
            .collect();
        let mut around = HashSet::new();
        for location in &at {
            let mut up = parents.get(location);
            while let Some(here) = up {
                if !around.insert(*here) {
                    break;
                }
                up = parents.get(here);
            }
        }
        Self { at, around }
    }

    /// Whether a step changes something inside `block`, through its
    /// template's own blocks too.
    fn inside(&self, block: &TextBlock) -> bool {
        if self.at.is_empty() {
            return false;
        }
        self.around.contains(&block.location)
            || block.children.iter().any(|child| match child {
                TextFlow::Block(b) => self.at.contains(&b.location) || self.inside(b),
                TextFlow::Paragraph(_) => false,
            })
    }
}

impl<'a> Cx<'a> {
    /// Whether a grid is written as shapes (`pptx-grid`), and what in it a
    /// table cannot hold, which makes `auto` shapes.
    pub(super) fn as_shapes(&self, block: &'a TextBlock) -> Option<Option<String>> {
        let value = block
            .style
            .value(self.props, self.props.builtin("pptx-grid"));
        match value {
            Some(Value::Keyword(k)) if k.as_str() == "table" => None,
            Some(Value::Keyword(k)) if k.as_str() == "shapes" => Some(None),
            _ => block
                .children
                .iter()
                .find_map(|child| match child {
                    TextFlow::Block(cell) => self.beyond_text(cell),
                    TextFlow::Paragraph(_) => None,
                })
                .map(Some),
        }
    }

    /// The first element in a block of a grid that a table's cell, which
    /// holds text only, would leave out, whichever step is shown.
    fn beyond_text(&self, block: &'a TextBlock) -> Option<String> {
        let name = |block: &TextBlock| Some(block.element.name.to_string());
        if matches!(block.table, Some(TableRole::Grid { .. }))
            || (block.part.is_none() && block.backdrop.is_some())
            || self.ruled_ever(block)
        {
            return name(block);
        }
        let own = block.part.is_none();
        // A box its template draws around text in the cell (#2061).
        if !own && block.table.is_none() && self.boxed_in_style(block, &block.style).is_some() {
            return Some(format!("{} {}", block.element, block.part.as_ref()?));
        }
        if own && let Some(blocks) = self.doc.exports.and_then(|e| e.get(&block.location)) {
            fn beyond(blocks: &[ExportBlock]) -> bool {
                blocks.iter().any(|b| match b {
                    ExportBlock::Table { .. } | ExportBlock::Image { .. } => true,
                    ExportBlock::List { items, .. } => items.iter().any(|i| beyond(i)),
                    _ => false,
                })
            }
            if beyond(blocks) {
                return name(block);
            }
        }
        match self.mapping(&block.location) {
            Some(Mapping::Picture) if own => return name(block),
            Some(Mapping::Placeholder) if own => return None,
            None | Some(Mapping::Template(_)) if own && self.grouped_as(block).is_some() => {
                return name(block);
            }
            _ => {}
        }
        if own && self.doc.formulas.display(block.location).is_some() {
            return name(block);
        }
        block.children.iter().find_map(|child| match child {
            TextFlow::Paragraph(index) => {
                let paragraph = &self.collected.paragraphs[*index];
                let placed = paragraph
                    .objects
                    .iter()
                    .find(|o| o.image.is_some() || o.drawing.is_some())
                    .map(|o| o.element.name.to_string());
                // An inline element's box with a border is a shape.
                placed.or_else(|| {
                    let boxed = paragraph.boxes.iter().find(|b| {
                        let style = &b.style;
                        let look = Look::styled(self.props, style, b.span, self.slide.under);
                        look.borders.iter().any(Option::is_some)
                    });
                    boxed.map(|b| b.element.name.to_string())
                })
            }
            TextFlow::Block(b) => self.beyond_text(b),
        })
    }

    /// The boxes that a template's own parts draw inside `block` of a cell,
    /// as those of a grouped element ([`Self::inner_looks`]): the elements
    /// in the cell have shapes of their own.
    fn cell_boxes(
        &self,
        block: &TextBlock,
        under: Rgb,
        path: &mut Vec<Step>,
        out: &mut Vec<InnerBox>,
    ) {
        for (i, child) in block.children.iter().enumerate() {
            let TextFlow::Block(b) = child else {
                continue;
            };
            let space = self.space_of(b);
            if b.part.is_none()
                || b.table.is_some()
                || b.run_in.is_some()
                || space == Some(SpaceKind::Measure)
            {
                continue;
            }
            let look = self.look_of(b, under);
            path.push(self.step(block, i, b));
            if look.draws() || look.padding.iter().any(|p| *p != 0) {
                out.push(InnerBox {
                    path: path.clone(),
                    look: match self.walk.hiding > 0 || space == Some(SpaceKind::Hidden) {
                        true => look.bare(),
                        false => look.clone(),
                    },
                    block: block_id(b),
                    divides: true,
                });
            }
            let under = match look.fill {
                Some(Color::Rgb(rgb)) => rgb,
                _ => under,
            };
            self.cell_boxes(b, under, path, out);
            path.pop();
        }
    }

    /// A grid as shapes: `holds` what it holds that made it so, where
    /// `pptx-grid` did not ask.
    pub(super) fn grid_shapes(
        &mut self,
        block: &'a TextBlock,
        header_rows: usize,
        holds: Option<String>,
        fonts: &ThemeFonts,
        free: &mut Vec<Free>,
    ) {
        // Its own, below its last row.
        self.rules_left_out(block);
        let (blocks, places, columns, rows) = self.grid_cells(block);
        let apart = self.slide.changed.inside(block);
        if self.report.grids_seen.insert(block.location) {
            let at = self.id(block.span, block.location);
            self.report.grids.push(folio_ooxml::deck::GridShapes {
                at,
                holds,
                ungrouped: apart,
            });
        }
        let mut look = Look::styled(
            self.props,
            self.step_style(block.location, &block.style),
            block.span,
            self.slide.under,
        );
        let slide_under = self.slide.under;
        let filled = |look: &Look, under: Rgb| match look.fill {
            Some(Color::Rgb(rgb)) => rgb,
            _ => under,
        };
        let grid_under = filled(&look, slide_under);
        // The rule below the header rows, those that cells spanning from
        // them join to them included.
        let rule = Look::outline(
            &block
                .style
                .value(self.props, self.props.builtin("header-rule"))
                .and_then(|v| folio_component::Stroke::from_border(v, None)),
            grid_under,
        )
        .filter(|_| header_rows > 0)
        .map(|outline| {
            let headers = folio_core::style::headers(&places, header_rows);
            let above = blocks.iter().zip(&places).filter(|(_, p)| p.row < headers);
            (outline, above.map(|(c, _)| c.location).collect())
        });
        // The grid's backdrop over its box, below its cells.
        let mut own = match block.part {
            None => self.backdrop(block),
            Some(_) => None,
        };
        if let Some(backdrop) = &mut own {
            share_box(&mut look, backdrop);
        }
        let master_text = self.slide.cell_base.is_some();
        let base = self.slide.cell_base.clone().unwrap_or_default();
        let grid_look = look.clone();
        let group = |name: &str, cells: Vec<Cell>| Cells {
            name: name.to_owned(),
            grid: block.location,
            span: block.span,
            look: grid_look.clone(),
            draws_grid: false,
            rule: None,
            tracks: (rows, columns),
            cells,
            master_text,
            wider: false,
        };
        let name = block.element.name.as_str();
        let put = |cells: Cells, location: Location| Free {
            location,
            kind: FreeKind::Cells(Box::new(cells)),
        };
        let split_grid = apart || own.is_some();
        if split_grid {
            let mut cells = group(name, Vec::new());
            cells.draws_grid = true;
            free.push(put(cells, block.location));
        }
        free.extend(own.map(|backdrop| Free {
            location: block.location,
            kind: FreeKind::Over(Box::new(backdrop)),
        }));

        // A cell's paragraphs are its own, not the slide body's, and a
        // list item's marker waits for a paragraph of the body.
        let pending = self.walk.pending.take();
        let owners = self.gathered.owners.take();
        let owner_columns = std::mem::take(&mut self.gathered.owner_columns);
        let set_span = self.gathered.set_span.take();
        let set_columns = self.walk.columns.take();
        let grouping = std::mem::replace(&mut self.grouping.on, false);
        let in_cell = std::mem::replace(&mut self.walk.in_cell, true);
        let mut together = Vec::new();
        let mut backdrops = Vec::new();
        let mut contents = Vec::new();
        for (cell, place) in blocks.into_iter().zip(places) {
            if cell.part.is_none() && !matches!(self.shown(cell.location), Shown::Visible(_)) {
                self.gathered.away.push(cell.location);
                continue;
            }
            let mut look = Look::styled(
                self.props,
                self.step_style(cell.location, &cell.style),
                cell.span,
                grid_under,
            );
            self.slide.under = filled(&look, grid_under);
            let own_fill = look.fill.is_some() || grid_look.fill.is_some();
            let ink = self.plain_ink(own_fill);
            self.gathered.owners = Some(Vec::new());
            let away = self.gathered.away.len();
            let mut body = TextBody::default();
            let mut inside = Vec::new();
            // The lines of a template's cell, which is no element that
            // draws its own.
            if cell.part.is_some() && self.walk.hiding == 0 {
                let ruled = self.ruled(cell);
                if !ruled.is_empty() {
                    self.draws_lines(&ruled);
                    inside.push(Free {
                        location: cell.location,
                        kind: FreeKind::Backdrop(Box::new(self.lines_of(cell, ruled))),
                    });
                }
            }
            let (spacers, behind) = (self.matched.spacers, self.matched.behind);
            // The boxes of the cell's own parts, behind their text.
            let mut inner = Vec::new();
            self.cell_boxes(cell, self.slide.under, &mut Vec::new(), &mut inner);
            divided(&mut inner);
            let drawn = inner.iter().map(|inner| inner.block).collect();
            let drawn = std::mem::replace(&mut self.grouping.inner_drawn, drawn);
            let marks = (!inner.is_empty()).then(Vec::new);
            let marks = std::mem::replace(&mut self.grouping.marks_in, marks);
            self.block(cell, &base, fonts, 0, &mut body, &mut inside, true);
            self.grouping.inner_drawn = drawn;
            self.plain_ink_back(ink);
            let marks = std::mem::replace(&mut self.grouping.marks_in, marks).unwrap_or_default();
            // Icons among the cell's words keep their room in its lines,
            // which are then set where layout sets them, as the cell's own
            // and not the slide body's (D-1642-3).
            let in_text = self.matched.spacers != spacers;
            self.matched.spacers = spacers;
            self.matched.behind = behind;
            body.columns = self.body_columns();
            let owners = self.gathered.owners.take().unwrap_or_default();
            for (paragraph, owner) in body.paragraphs.iter_mut().zip(&owners) {
                let style = self.blocks.get(owner).map_or(&cell.style, |b| &b.style);
                if paragraph.align.is_none() {
                    paragraph.align = alignment(self.props, style);
                }
            }
            // The backdrops of the cell and of what it holds, and the boxes
            // of inline elements, stand below its text.
            let lined = in_text || inside.iter().any(|f| matches!(f.kind, FreeKind::Inline(_)));
            let (below, inside): (Vec<Free>, Vec<Free>) = inside
                .into_iter()
                .partition(|f| matches!(f.kind, FreeKind::Backdrop(_) | FreeKind::Inline(_)));
            let below: Vec<Free> = below
                .into_iter()
                .map(|f| Free {
                    location: f.location,
                    kind: match f.kind {
                        FreeKind::Backdrop(mut b) => {
                            if f.location == cell.location {
                                share_box(&mut look, &mut b);
                                let grid = grid_look.clone();
                                let tracks = (rows, columns);
                                b.corners = Some(Corners::of(block.location, grid, &place, tracks));
                            }
                            FreeKind::Over(b)
                        }
                        FreeKind::Inline(b) => FreeKind::OverInline(b),
                        kind => kind,
                    },
                })
                .collect();
            // Text a step hides whole is a shape that is not there yet.
            let hidden = body.paragraphs.iter().all(|p| p.hidden);
            let mut owners = owners;
            let boxed = (!inner.is_empty()).then(|| {
                let text = BoxedText {
                    body: std::mem::take(&mut body),
                    marks,
                    owners: std::mem::take(&mut owners),
                    ..BoxedText::default()
                };
                (inner, text)
            });
            let text = (!hidden || boxed.is_some()).then(|| CellText {
                boxed,
                body,
                lined,
                listed: {
                    let mut listed = HashSet::new();
                    in_lists(self.props, cell, false, &mut listed);
                    listed
                },
                elsewhere: inside
                    .iter()
                    .map(|f| f.location)
                    .filter(|location| !self.matched.in_text.contains(location))
                    .chain(self.gathered.away[away..].iter().copied())
                    .collect(),
                owners,
                top: None,
                reach: 0,
                sides: None,
                lacks: (0, 0),
            });
            let made = |draws_box: bool, text: Option<CellText>| Cell {
                at: cell.location,
                place: folio_core::layout::Place { ..place },
                look: look.clone(),
                draws_box,
                text,
            };
            if !apart {
                together.push(made(true, text));
                backdrops.extend(below);
                contents.extend(inside);
                continue;
            }
            let name = cell.element.name.as_str();
            if below.is_empty() && !self.slide.changed.inside(cell) {
                free.push(put(group(name, vec![made(true, text)]), cell.location));
            } else {
                free.push(put(group(name, vec![made(true, None)]), cell.location));
                free.extend(below);
                // Its text comes in as its first block does.
                let at = self.first_text(cell).unwrap_or(cell.location);
                free.extend(text.map(|t| put(group(name, vec![made(false, Some(t))]), at)));
            }
            free.extend(inside);
        }
        self.walk.pending = pending;
        self.gathered.owners = owners;
        self.gathered.owner_columns = owner_columns;
        self.gathered.set_span = set_span;
        self.walk.columns = set_columns;
        self.grouping.on = grouping;
        self.walk.in_cell = in_cell;
        self.slide.under = slide_under;
        if apart {
            if rule.is_some() {
                let mut cells = group(name, Vec::new());
                cells.rule = rule;
                free.push(put(cells, block.location));
            }
            return;
        }
        // The boxes and their text together, unless a backdrop stands
        // between them.
        let texts: Vec<Cell> = match backdrops.is_empty() {
            true => Vec::new(),
            false => together
                .iter_mut()
                .filter_map(|cell| {
                    let text = cell.text.take()?;
                    Some(Cell {
                        at: cell.at,
                        place: folio_core::layout::Place { ..cell.place },
                        look: cell.look.clone(),
                        draws_box: false,
                        text: Some(text),
                    })
                })
                .collect(),
        };
        // What stands over backdrops goes by its first and last cells, not
        // by the grid: the planner counts the shapes of an element, and the
        // grid's boxes are a shape only on steps that give them something
        // to draw.
        let ends = together.first().zip(together.last());
        let (first, last) = ends.map_or((block.location, block.location), |(a, b)| (a.at, b.at));
        let mut cells = group(name, together);
        cells.draws_grid = !split_grid;
        // The rule below the headers lies over what their backdrops fill.
        let mut over = group(name, Vec::new());
        match backdrops.is_empty() {
            true => cells.rule = rule,
            false => over.rule = rule,
        }
        free.push(put(cells, block.location));
        free.extend(backdrops);
        if over.rule.is_some() {
            free.push(put(over, first));
        }
        if !texts.is_empty() {
            free.push(put(group(name, texts), last));
        }
        free.extend(contents);
    }

    /// The first block in a cell that holds a paragraph, whose control, if
    /// any, brings the cell's text in.
    fn first_text(&self, block: &TextBlock) -> Option<Location> {
        block.children.iter().find_map(|child| match child {
            TextFlow::Paragraph(_) => Some(block.location),
            TextFlow::Block(b) => self.first_text(b),
        })
    }
}

/// How a block's paragraphs are aligned, where not at their start.
pub(super) fn alignment(
    props: &Properties,
    style: &ComputedStyle,
) -> Option<folio_ooxml::deck::Align> {
    align_of(style.value(props, props.builtin("align"))?)
}

/// The same of a value of `align`.
pub(super) fn align_of(value: &Value) -> Option<folio_ooxml::deck::Align> {
    match value {
        Value::Keyword(k) => match k.as_str() {
            "center" => Some(folio_ooxml::deck::Align::Center),
            "end" => Some(folio_ooxml::deck::Align::End),
            _ => None,
        },
        _ => None,
    }
}

/// Collects the blocks in a block that are, or stand in, list items or
/// elements whose markers hang (SPEC §4.5): their paragraphs' own indents
/// set them in.
fn in_lists(props: &Properties, block: &TextBlock, listed: bool, out: &mut HashSet<Location>) {
    let item = matches!(
        block.element.name.as_str(),
        "list-item" | "enum-item" | "term-item"
    ) || folio_core::layout::hanging(&block.style, props).is_some();
    let listed = listed || item;
    if listed {
        out.insert(block.location);
    }
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            in_lists(props, child, listed, out);
        }
    }
}
