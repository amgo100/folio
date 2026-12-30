//! Tables (SPEC §11.2, §7.4): `grid` elements as Word tables in named
//! table styles, their header rows repeated.
//!
//! A grid's columns are as wide as Folio's layout makes them, read for
//! measurement only from the last layout pass, and its cells stand where
//! layout places them, spanning columns and rows. Each cell's content is
//! written as the body's is, so a paragraph, an image, a formula or a
//! table in a cell is kept.
//! The spaces at the top and foot of a cell are dropped, as layout drops
//! them, and the rows of a grid with `grid-snap: rows` on a baseline grid
//! are at least as tall as layout makes them.
//!
//! How a grid looks is its table style's: the grid's borders the table's
//! outer borders, and the look most of its cells share (their borders,
//! padding and background) the lines between rows and columns, the cell
//! margins and the cells' fill; the grid's `header-rule` is the rule below
//! its first row. The style is named by the grid's `export-name`, else its
//! element's name, numbered where grids of one name look different. A
//! cell that looks otherwise says so itself, as direct formatting, which
//! the export report lists; so does the rule below the last of several
//! header rows. The base stylesheet's light rules (D-62-2) are the
//! document's default table style, which tables made in Word take.

use std::collections::HashMap;
use std::ops::Range;

use folio_component::{Abs, Location, Paint, Stroke, Value};
use folio_core::layout::{AlignContent, BlockBox, GridLayout, GridSnap, Lines, Place, Sides};
use folio_core::text::{CellSpec, MAX_TRACKS, SpaceKind, TableRole, TextBlock, TextFlow};
use folio_ooxml::docx::tables::{
    CellBorders, CellFormat, Line, LineStyle, Margins, TableBorders, TableStyle,
};
use folio_ooxml::docx::{
    Block, BuiltinStyle, Cell, CellAlign, Direct, Inline, LineHeight, ParagraphStyle, Row,
    RowMerge, Table,
};
use folio_ooxml::omml;
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::DirectReason;
use folio_ooxml::theme::Rgb;

use super::Cx;
use super::body::{Draft, Hang, Item};
use super::styles::{CellEdges, twips};
use crate::office_shapes::{ends_fitted, formula_wants, line_wants};

/// What the tables of a document keep track of while it is written.
#[derive(Default)]
pub(super) struct Tables {
    /// The space above each table right below another, by its mark's draft.
    pub(super) gaps: HashMap<usize, u32>,
    /// The rows of items that are formulas ([`formula_item`]).
    items: HashMap<usize, ItemRow>,
    /// The tables, in the order they start: a table's slot is taken when
    /// it starts and filled when its last cell is written.
    drafts: Vec<Option<TableDraft>>,
    /// In an easy-to-edit document, the ends of its tables and boxes
    /// ([`super::plain`]), which has no other drafts of them.
    pub(super) plain: Vec<usize>,
    /// The margins above and beside the text of each cell with content, a
    /// table's before those of the tables in it ([`share_leading`]).
    insets: Vec<Inset>,
    /// The grids as the last layout pass lays them out in bodies of each
    /// width, by instance, read when the first grid there is met.
    grids: Vec<(Abs, HashMap<Location, GridLayout>)>,
}

/// Where Word sets the text of a cell from the cell's edges, in twentieths
/// of a point.
#[derive(Debug)]
struct Inset {
    /// The cell's drafts.
    content: Range<usize>,
    /// The padding above it in Folio's layout.
    padding: u32,
    /// The top margin Word gives it.
    top: u32,
    /// Its left margin.
    left: u32,
}

impl Tables {
    /// The index of the draft after the last cell's of table `k`, by its
    /// index in the drafts.
    pub(super) fn end(&self, k: usize) -> Option<usize> {
        match self.drafts.get(k) {
            Some(draft) => draft.as_ref().map(|t| t.end),
            None => self.plain.get(k).copied(),
        }
    }

    /// How many tables have been started.
    pub(super) fn count(&self) -> usize {
        self.drafts.len()
    }

    /// How many of them are rows of items that are formulas, which take the
    /// `width` of a block around them ([`fit_item`]).
    pub(super) fn item_count(&self) -> usize {
        self.items.len()
    }
}

/// Where the row of an item that is a formula stands, in twentieths of a
/// point: from the start of its column, before the column's end, and the
/// column's width.
#[derive(Debug, Copy, Clone)]
pub(super) struct ItemRow {
    pub(super) indent: i32,
    pub(super) right: i32,
    column: i32,
    /// The drafts of its cells, from the first to before the last's end.
    cells: (usize, usize),
}

/// Whether the draft at `index` is in a cell of such a row.
pub(super) fn in_item(cx: &Cx<'_>, index: usize) -> bool {
    (cx.tables.items.values()).any(|row| (row.cells.0..row.cells.1).contains(&index))
}

/// Whether what was written last, what has left the flow aside, is such a
/// row, which is then kept with what is written next.
pub(super) fn ends_with_item(cx: &mut Cx<'_>) -> bool {
    let floats = &cx.render.floats.list;
    let left = |d: &usize| cx.notes.holds(*d) || floats.iter().any(|f| f.drafts.contains(d));
    let Some(end) = (0..cx.drafts.len()).rev().find(|d| !left(d)) else {
        return false;
    };
    let last = (cx.tables.items.iter()).find(|(_, row)| row.cells.1 == end + 1);
    let Some((&table, _)) = last else {
        return false;
    };
    if let Some(Some(draft)) = cx.tables.drafts.get_mut(table) {
        draft.keep_next = true;
    }
    true
}

/// The row of an item that is a formula that `draft` marks, by its table.
pub(super) fn item_row(cx: &Cx<'_>, draft: &Draft) -> Option<(usize, ItemRow)> {
    match draft.items.as_slice() {
        [Item::Table(table)] => Some((*table, *cx.tables.items.get(table)?)),
        _ => None,
    }
}

/// Sets such a row `indent` from the start of its column and `right`
/// before its end, in a block with a `width`: the formula's cell takes the
/// difference.
pub(super) fn fit_item(cx: &mut Cx<'_>, table: usize, indent: i32, right: i32) {
    let (Some(row), Some(Some(draft))) =
        (cx.tables.items.get(&table), cx.tables.drafts.get_mut(table))
    else {
        return;
    };
    draft.indent = indent.max(0) as u32;
    let first = draft.columns[0] as i32;
    let rest = (row.column - indent - right - first).max(20) as u32;
    draft.columns[1] = rest;
    draft.rows[0].cells[1].width = rest;
}

/// A table before its cells' blocks are made: each cell names the drafts
/// that hold its content.
struct TableDraft {
    /// The element it shows, and where it was met.
    element: (String, ProvenanceId),
    /// The name of its style.
    name: String,
    /// Its look, which its style gives.
    look: Look,
    /// How far from the start of its column it stands ([`indent`]).
    indent: u32,
    /// The width of each column, in twentieths of a point.
    columns: Vec<u32>,
    rows: Vec<RowDraft>,
    /// The index of the draft after its last cell's.
    end: usize,
    /// The first draft of the line that closes its template, which its last
    /// cell takes in after its own content ([`take_closing`]).
    closing: Option<usize>,
    /// How wide a grid's place is, and whether the padding of the blocks
    /// around it sets that in, where its last cell can take a line in
    /// ([`open_end`]).
    place: Option<(u32, bool)>,
    /// Whether it keeps with what follows it (`keep-with-next`), as Word
    /// keeps a table: every paragraph in its rows kept with the next, and
    /// its rows whole (#1116).
    keep_next: bool,
}

struct RowDraft {
    header: bool,
    cant_split: bool,
    /// Whether every paragraph in it is kept with the next, which keeps
    /// the row on the page of the row after it in Word: a framed table's
    /// header row, kept with its body as Folio's layout keeps them (#1241).
    keep_next: bool,
    /// The height Folio's layout gives it, with the padding of its cells and
    /// the lines below it (above the first row too), until [`fit_height`]
    /// makes it what Word is to be told.
    min_height: Option<u32>,
    cells: Vec<CellDraft>,
    /// What it is of a block whose background Word draws across pages
    /// ([`super::rounded::Flowing`]).
    flowing: Option<Flows>,
}

/// A row of such a block, for what it needs once its paragraphs are made.
enum Flows {
    /// Its template's header, where Enter gives another of its lines.
    Header,
    /// Its text.
    Text,
}

struct CellDraft {
    span: u32,
    merge: RowMerge,
    width: u32,
    format: CellFormat,
    /// The drafts of its content.
    content: Range<usize>,
    /// An empty cell beside a fitted tab, which holds a paragraph as low
    /// as Word sets one, so that the tab's row is as tall as the tab.
    low: bool,
    /// Where Word sets its first line, where that shares a baseline with
    /// the others of its row (D-2057-1).
    first: Option<First>,
    /// The rounded top or bottom of a block, anchored at that paragraph
    /// ([`super::rounded::Cap`]).
    cap: Option<Box<folio_ooxml::docx::drawing::Anchored>>,
}

impl CellDraft {
    /// A cell of one column and one row that holds the drafts `content`.
    fn new(width: u32, format: CellFormat, content: Range<usize>) -> Self {
        Self {
            span: 1,
            merge: RowMerge::None,
            width,
            format,
            content,
            low: false,
            first: None,
            cap: None,
        }
    }
}

/// A table style's look, without its id and name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Look {
    pub(super) borders: TableBorders,
    pub(super) margins: Margins,
    pub(super) fill: Option<Rgb>,
    pub(super) cell_fill: Option<Rgb>,
    pub(super) header_rule: Option<Line>,
}

/// The look of one cell, as its box gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct CellLook {
    pub(super) top: Option<Line>,
    pub(super) left: Option<Line>,
    pub(super) bottom: Option<Line>,
    pub(super) right: Option<Line>,
    pub(super) margins: Margins,
    pub(super) fill: Option<Rgb>,
}

impl CellLook {
    pub(super) fn of(boxed: &BlockBox) -> Self {
        let Sides {
            top,
            right,
            bottom,
            left,
        } = &boxed.border;
        let p = &boxed.padding;
        Self {
            top: top.as_ref().map(line),
            left: left.as_ref().map(line),
            bottom: bottom.as_ref().map(line),
            right: right.as_ref().map(line),
            margins: Margins {
                top: twips(p.top),
                left: twips(p.left),
                bottom: twips(p.bottom),
                right: twips(p.right),
            },
            fill: boxed.background.as_ref().map(paint),
        }
    }

    /// Takes the bands a backdrop draws along the box's edges (top, left,
    /// bottom, right) as its borders, and the margins within them.
    fn take_edges(&mut self, [top, left, bottom, right]: [super::backdrop::Edge; 4]) {
        let border = |edge: super::backdrop::Edge, margin: &mut u32| {
            edge.map(|(thickness, color)| {
                *margin = margin.saturating_sub(twips(thickness));
                Line::new(
                    (thickness.to_pt() * 8.0).round() as u32,
                    color,
                    LineStyle::Single,
                )
            })
        };
        self.top = border(top, &mut self.margins.top);
        self.left = border(left, &mut self.margins.left);
        self.bottom = border(bottom, &mut self.margins.bottom);
        self.right = border(right, &mut self.margins.right);
    }

    /// Leaves the borders and background of `boxed`, whose look it is, to
    /// shapes behind the text: the width of each border is a margin.
    fn drawn_behind(&mut self, boxed: &BlockBox) {
        let thick = |side: &Option<Stroke>| side.as_ref().map_or(0, |s| twips(s.thickness));
        let margins = Margins {
            top: self.margins.top + thick(&boxed.border.top),
            left: self.margins.left + thick(&boxed.border.left),
            bottom: self.margins.bottom + thick(&boxed.border.bottom),
            right: self.margins.right + thick(&boxed.border.right),
        };
        *self = Self {
            margins,
            ..Self::default()
        };
    }
}

/// Where Word sets the content of a cell or of a block written as one, for
/// its `align-content`.
pub(super) fn cell_align(cx: &Cx<'_>, block: &TextBlock) -> Option<CellAlign> {
    match AlignContent::of(&block.style, cx.props).unwrap_or_default() {
        AlignContent::Start => None,
        AlignContent::Center => Some(CellAlign::Center),
        AlignContent::End => Some(CellAlign::Bottom),
    }
}

/// The colour of a paint.
fn paint(paint: &Paint) -> Rgb {
    match paint {
        Paint::Solid(c) => Rgb(c.r, c.g, c.b),
    }
}

/// A border as Word draws it: its width in eighths of a point.
fn line(stroke: &Stroke) -> Line {
    let width = (stroke.thickness.to_pt() * 8.0).round().clamp(0.0, 96.0) as u32;
    Line::new(width, paint(&stroke.paint), line_style(stroke))
}

/// How thick a border is, in twentieths of a point.
fn thickness(line: Option<Line>) -> u32 {
    line.map_or(0, |line| line.width * 5 / 2)
}

/// A stroke's dashes or dots as Word's own (D-1761-1): its dashes are three
/// widths long and one apart, where Folio's are two apart, and its dots
/// square, one every two widths.
pub(super) fn line_style(stroke: &Stroke) -> LineStyle {
    match &stroke.dash {
        None => LineStyle::Single,
        Some(_) if stroke.cap == folio_component::LineCap::Round => LineStyle::Dotted,
        Some(_) => LineStyle::Dashed,
    }
}

/// A rule from its value, as layout reads a border: a thickness, a style
/// and a colour, each optional; `None` for no rule.
pub(super) fn rule(value: &Value) -> Option<Line> {
    let items: &[Value] = match value {
        Value::Array(items) => items,
        Value::None | Value::Auto => return None,
        single => std::slice::from_ref(single),
    };
    let mut thickness = Abs::pt(1.0);
    let mut color = Rgb(0, 0, 0);
    let mut style = LineStyle::Single;
    for item in items {
        let word = match item {
            Value::Keyword(k) => k.as_str(),
            Value::Str(s) => s.as_str(),
            _ => "",
        };
        match item {
            Value::Length(l) => thickness = *l,
            // A line that cannot be seen is none, as a border is.
            Value::Color(c) if c.a == 0 => return None,
            Value::Color(c) => color = Rgb(c.r, c.g, c.b),
            Value::None => return None,
            Value::Keyword(_) | Value::Str(_) => match word {
                "none" | "hidden" => return None,
                "dashed" => style = LineStyle::Dashed,
                "dotted" => style = LineStyle::Dotted,
                _ => style = LineStyle::Single,
            },
            _ => {}
        }
    }
    if thickness <= Abs::zero() {
        return None;
    }
    let width = (thickness.to_pt() * 8.0).round().clamp(0.0, 96.0) as u32;
    Some(Line::new(width, color, style))
}

/// Starts a table: takes its slot, which is filled once its cells are
/// written, and leaves a draft that marks where it stands.
fn start(cx: &mut Cx<'_>) -> usize {
    let index = cx.tables.drafts.len();
    cx.tables.drafts.push(None);
    let style = cx.table_mark();
    cx.drafts.push(Draft {
        style,
        format: Default::default(),
        items: vec![Item::Table(index)],
    });
    index
}

/// Writes a grid as a table: a draft that marks where it stands, then its
/// cells' content, row by row.
pub(super) fn grid<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    let index = start(cx);
    let grid = GridTable::of(cx, block);
    let look = grid.look();
    let name = super::styles::export_name(cx.props, &block.style)
        .unwrap_or_else(|| block.element.name.to_string());
    let mut columns = grid.columns(cx);
    if grid.keep_next {
        let id = cx.id(block.span, block.location);
        cx.report_direct("keep-with-next", block, DirectReason::NoStyleEquivalent, id);
    }
    let laid = super::grid::lines(cx);
    let lines = CellLines {
        laid,
        hangs: grid.hangs(cx),
        firsts: (grid.cells.iter())
            .map(|(flow, ..)| first_line(cx, laid.filter(|_| !grid.on_lines)?, flow, true))
            .collect(),
    };
    let mut rows: Vec<RowDraft> = (0..grid.rows)
        .map(|r| grid.row(cx, r, &columns, &lines))
        .collect();
    // The rule below the last of several header rows is the grid's,
    // formatted directly on that row's cells.
    if grid.rules_cells() {
        let id = cx.id(block.span, block.location);
        cx.report_direct("header-rule", block, DirectReason::NoStyleEquivalent, id);
    }
    if lines.hangs {
        widen_for_hung(cx, &mut columns.widths, &mut rows, look.margins);
    }
    if let Some(room) = columns.margin {
        widen_last(room, &mut columns.widths, &mut rows, look.margins);
    }
    let open = match grid.owner.last().and_then(|row| row.last()) {
        Some(Some(k)) => open_end(cx, laid, &grid.cells[*k], &grid.cells, &rows),
        _ => false,
    };
    let (at, beside) = columns.edge;
    cx.tables.drafts[index] = Some(TableDraft {
        element: (block.element.to_string(), cx.id(block.span, block.location)),
        name,
        look,
        indent: twips(at),
        columns: columns.widths,
        rows,
        end: cx.drafts.len(),
        closing: None,
        place: open.then(|| (twips(columns.inside), at + beside > Abs::zero())),
        keep_next: grid.keep_next,
    });
}

/// A child of a grid at its place, with the look of its cell.
type GridCell<'a> = (&'a TextFlow, Place, CellLook);

/// A grid and what of it holds for all its cells, which are written from it.
struct GridTable<'a> {
    block: &'a TextBlock,
    layout: GridLayout,
    rows: usize,
    columns: usize,
    header_rows: usize,
    cells: Vec<GridCell<'a>>,
    /// The cell at each place of each row.
    owner: Vec<Vec<Option<usize>>>,
    /// The look most cells share, which the table's style gives.
    common: CellLook,
    boxed: BlockBox,
    /// The look of the grid's own box.
    own: CellLook,
    header_rule: Option<Line>,
    /// Whether its rows are whole ruled lines of the space it lies over
    /// (SPEC §6.3).
    on_lines: bool,
    /// The heights of its rows with `grid-snap: rows` ([`snapped_rows`]).
    snapped: Option<Vec<Option<u32>>>,
    /// Whether a page can break its rows (`row-breakable`).
    breakable: bool,
    /// Whether it is kept with what follows it, and then whole with it in
    /// Word, as a table is: its rows unbroken and every paragraph in them
    /// kept with the next (#1116).
    keep_next: bool,
}

/// The columns of a grid's table.
struct Columns {
    /// How long each is, with what the last takes beside its track.
    lengths: Vec<Abs>,
    /// The same in twentieths of a point.
    widths: Vec<u32>,
    /// What the right margin of the last column's cells takes of the room
    /// beside the tracks, in twentieths of a point (D-1867-1).
    margin: Option<u32>,
    /// How wide the grid's content box is.
    inside: Abs,
    /// The room that lists around the grid leave at its start and end.
    edge: (Abs, Abs),
}

/// The lines of a grid's cells, as layout sets them.
struct CellLines<'a> {
    laid: Option<&'a Lines>,
    /// The first line of each cell that shares its row's baseline.
    firsts: Vec<Option<First>>,
    /// Whether trailers may hang past the last column.
    hangs: bool,
}

impl<'a> GridTable<'a> {
    fn of(cx: &mut Cx<'a>, block: &'a TextBlock) -> Self {
        let layout = layout(cx, block);
        let props = cx.props;
        let value = |name: &str| block.style.value(props, props.builtin(name));
        let on = |name: &str| matches!(value(name), Some(Value::Bool(true)));
        let rows = layout.rows.max(1);
        let columns = layout.columns.len().max(1);
        let (cells, owner) = place_cells(cx, block, &layout, (rows, columns));
        let boxed = BlockBox::for_office(&block.style, props, block.span);
        // With `grid-snap: rows` on a page with a baseline grid, each row is
        // whole grid lines tall in Folio's layout (SPEC §7.3, §7.4): in Word,
        // that height at least.
        let over_step = cx.over_step(block);
        let snapped = match boxed.grid_snap {
            GridSnap::Rows => {
                let step = match over_step {
                    // Or whole ruled lines of the space it lies over (§6.3).
                    Some(step) => Some(step),
                    None => super::grid::row_step(cx),
                };
                step.map(|step| snapped_rows(cx, &cells, rows, step))
            }
            _ => None,
        };
        Self {
            block,
            rows,
            columns,
            header_rows: layout.header_rows.min(rows),
            common: common_look(&cells),
            own: CellLook::of(&boxed),
            header_rule: value("header-rule").and_then(rule),
            on_lines: boxed.grid_snap == GridSnap::Rows && over_step.is_some(),
            snapped,
            breakable: on("row-breakable"),
            keep_next: on("keep-with-next"),
            layout,
            cells,
            owner,
            boxed,
        }
    }

    /// The look its table's style gives.
    fn look(&self) -> Look {
        let (own, common) = (&self.own, &self.common);
        Look {
            borders: TableBorders {
                top: own.top.or(common.top),
                left: own.left.or(common.left),
                bottom: own.bottom.or(common.bottom),
                right: own.right.or(common.right),
                inside_h: common.bottom.or(common.top),
                inside_v: common.right.or(common.left),
            },
            margins: common.margins,
            fill: own.fill,
            cell_fill: common.fill,
            // Below the first row in the style, which applies it only where
            // the first row is a header row; below the last of several header
            // rows, on its cells.
            header_rule: self.header_rule.filter(|_| self.header_rows <= 1),
        }
    }

    /// The sides of a cell at `place` where the grid has a line of its own.
    /// The PDF has both the grid's line and the cell's where they meet; Word
    /// draws one, and a cell's own would win over the table's.
    fn meets(&self, place: &Place) -> [bool; 4] {
        crate::office_shapes::meets(
            &self.boxed.border,
            self.header_rule.is_some(),
            self.header_rows,
            (self.rows, self.columns),
            place,
        )
    }

    /// The columns, as wide as their tracks and the last with the room
    /// beside them.
    fn columns(&self, cx: &Cx<'_>) -> Columns {
        let mut lengths: Vec<Abs> = (self.layout.columns.iter())
            .map(|w| (*w).max(Abs::pt(1.0)))
            .chain(std::iter::repeat(Abs::pt(1.0)))
            .take(self.columns)
            .collect();
        // Tracks narrower than the grid's box leave room at its end (#1867),
        // which its own lines and background reach over. Layout measures the
        // tracks of a grid in a column set in the body's width.
        let edge = cx.place.edge();
        let padding = &self.boxed.padding;
        let inside = cx.width - edge.0 - edge.1 - padding.left - padding.right;
        let tracks = total(&lengths);
        let mut room = twips(self.layout.width.min(inside) - tracks);
        // The lines of a track as wide as its content just fit, where Word,
        // which sets text a little wider, would break them ([`line_room`]).
        let content = ends_fitted(cx.props, &self.block.style, self.columns, inside);
        let slack = match (content, lengths.last()) {
            (true, Some(last)) => twips(line_wants(*last)).min(room),
            _ => 0,
        };
        let taken = super::styles::points(slack);
        room -= slack;
        // What the table's column in Word has beyond the grid's box, such as its
        // borders' width, too: the table is as wide as that column.
        let rest = (inside - tracks - taken).max(Abs::zero());
        let padded = room > 0 && self.goes_on();
        if padded {
            room = twips(rest);
        }
        if let Some(last) = lengths.last_mut() {
            *last += taken;
            if room == 0 {
                *last += rest;
            }
        }
        Columns {
            widths: lengths.iter().map(|w| twips(*w).max(20)).collect(),
            lengths,
            margin: padded.then_some(room),
            inside,
            edge,
        }
    }

    /// Whether the room beside the tracks is the right margin of the last
    /// column's cells, so that text breaks where the track ends and the
    /// grid's lines go on. Where nothing of the grid's own is drawn there, or
    /// lines or a fill of those cells would be drawn too far, the table ends
    /// with its tracks. A line above or below such a cell that gives way to
    /// the grid's is not drawn.
    fn goes_on(&self) -> bool {
        let reaches = |look: &CellLook| {
            look.top.is_some()
                || look.right.is_some()
                || look.bottom.is_some()
                || look.fill.is_some()
        };
        let too_far = |(r, row): (usize, &Vec<Option<usize>>)| {
            let (place, look) = match row[self.columns - 1] {
                Some(k) => (self.cells[k].1, &self.cells[k].2),
                None => (
                    Place {
                        row: r,
                        column: self.columns - 1,
                        rowspan: 1,
                        colspan: 1,
                    },
                    &self.common,
                ),
            };
            let [top, _, bottom, _] = self.meets(&place);
            reaches(&CellLook {
                top: look.top.filter(|_| !top),
                bottom: look.bottom.filter(|_| !bottom),
                ..look.clone()
            })
        };
        (reaches(&self.own) || (self.header_rows > 0 && self.header_rule.is_some()))
            && !self.owner.iter().enumerate().any(too_far)
    }

    /// Whether trailers may hang past the last column of a table that fills
    /// its place and draws nothing at its end, which would move with it: the
    /// column grows by as much as they reach (D-1343-1).
    fn hangs(&self, cx: &Cx<'_>) -> bool {
        let plain = |look: &CellLook| {
            let sides = [look.top, look.right, look.bottom];
            sides.iter().all(Option::is_none) && look.fill.is_none()
        };
        cx.hanging() != Hang::Never
            && (self.header_rows == 0 || self.header_rule.is_none())
            && plain(&self.own)
            && (self.cells.iter())
                .all(|(_, place, look)| place.column + place.colspan < self.columns || plain(look))
    }

    /// The least height of the row `r`: its track's, or as many whole lines
    /// as it takes.
    fn min_height(&self, r: usize) -> Option<u32> {
        // The grid's own lines stand outside its rows in Folio's layout.
        let top = self.own.top.filter(|_| r == 0);
        let bottom = self.own.bottom.filter(|_| r + 1 == self.rows);
        (self.layout.row_mins.get(r))
            .filter(|h| h.to_pt() > 0.0)
            .map(|h| twips(*h))
            .max(self.snapped.as_ref().and_then(|s| s[r]))
            .map(|h| h + thickness(top) + thickness(bottom))
    }

    /// The rule that runs below the cells that end above the row `below`:
    /// that of several header rows, below the last.
    fn rule_above(&self, below: usize) -> Option<Line> {
        self.header_rule
            .filter(|_| self.header_rows > 1 && below == self.header_rows)
    }

    /// Whether a cell or an empty place has that rule as direct formatting.
    fn rules_cells(&self) -> bool {
        let places = self.owner.iter().enumerate();
        places
            .flat_map(|(r, row)| row.iter().map(move |owner| (r, owner)))
            .any(|(r, owner)| match owner {
                None => self.rule_above(r + 1).is_some(),
                Some(k) => {
                    let (_, place, look) = &self.cells[*k];
                    let rule = self.rule_above(place.row + place.rowspan);
                    rule.is_some() && self.borders(place, look).bottom.flatten() != rule
                }
            })
    }

    /// The row `r`, its cells' content written.
    fn row(&self, cx: &mut Cx<'a>, r: usize, columns: &Columns, lines: &CellLines<'_>) -> RowDraft {
        let mut cells = Vec::new();
        let mut c = 0;
        while c < self.columns {
            let end = cx.drafts.len();
            let Some(k) = self.owner[r][c] else {
                // The rule below the last of several header rows runs below
                // an empty place too.
                let format = CellFormat {
                    borders: self.rule_above(r + 1).map(|rule| CellBorders {
                        bottom: Some(Some(rule)),
                        ..CellBorders::default()
                    }),
                    ..CellFormat::default()
                };
                cells.push(CellDraft::new(columns.widths[c], format, end..end));
                c += 1;
                continue;
            };
            let place = &self.cells[k].1;
            let across = c..(c + place.colspan).min(self.columns);
            let width = columns.widths[across.clone()].iter().sum();
            let length = total(&columns.lengths[across]);
            let shown = (place.row == r).then_some(lines.laid).flatten();
            let (format, direct) = self.cell_format(cx, k, length, shown);
            let cell = match place.row < r {
                // A cell spanning from a row above: it continues there.
                true => CellDraft {
                    merge: RowMerge::Continue,
                    ..CellDraft::new(width, format, end..end)
                },
                false => {
                    let hangs = lines.hangs && c + place.colspan >= self.columns;
                    let content = self.cell_content(cx, k, length, hangs, &direct);
                    CellDraft {
                        first: lines.firsts[k],
                        merge: match place.rowspan > 1 {
                            true => RowMerge::Restart,
                            false => RowMerge::None,
                        },
                        ..CellDraft::new(width, format, content)
                    }
                }
            };
            cells.push(CellDraft {
                span: place.colspan as u32,
                ..cell
            });
            c += place.colspan;
        }
        RowDraft {
            header: r < self.header_rows,
            cant_split: !self.breakable || self.keep_next,
            keep_next: false,
            min_height: self.min_height(r),
            cells,
            flowing: None,
        }
    }

    /// The borders of a cell of `look` at `place` that its style does not
    /// give it. Only the sides that differ from the look the style gives: the
    /// others keep the style's, the table's outer borders and the
    /// header rule among them, also where the cell has a line of its
    /// own beside the grid's.
    fn borders(&self, place: &Place, look: &CellLook) -> CellBorders {
        let side = |own: Option<Line>, shared: Option<Line>, meets: bool| {
            (own != shared && !meets).then_some(own)
        };
        let common = &self.common;
        let [top, left, bottom, right] = self.meets(place);
        CellBorders {
            top: side(look.top, common.top, top),
            left: side(look.left, common.left, left),
            bottom: side(look.bottom, common.bottom, bottom),
            right: side(look.right, common.right, right),
        }
    }

    /// How the cell `k`, `length` wide in Word, looks otherwise than its
    /// style says, and the properties that say so. `laid` has its lines, on
    /// the row it starts in.
    fn cell_format(
        &self,
        cx: &Cx<'_>,
        k: usize,
        length: Abs,
        laid: Option<&Lines>,
    ) -> (CellFormat, Vec<&'static str>) {
        let (child, place, look) = &self.cells[k];
        let mut format = CellFormat::default();
        let mut direct = Vec::new();
        let mut borders = self.borders(place, look);
        if borders != CellBorders::default() {
            direct.push("border");
        }
        // The rule below the last of several header rows.
        if let Some(rule) = self.rule_above(place.row + place.rowspan) {
            borders.bottom = Some(Some(rule));
        }
        if borders != CellBorders::default() {
            format.borders = Some(borders);
        }
        let sides = look.margins;
        if sides != self.common.margins {
            format.margins = Some(sides);
            direct.push("padding");
        }
        if self.on_lines {
            // Layout gives such a row no padding above and below its
            // text, which stands on the space's lines (SPEC §6.3).
            let margins = format.margins.get_or_insert(sides);
            margins.top = 0;
            margins.bottom = 0;
        }
        if look.fill != self.common.fill {
            format.shading = Some(look.fill);
            direct.push("background");
        }
        // A line that just fits, which Word sets a little wider than
        // Folio, takes the room it lacks from the cell's margins
        // (D-1883-1, D-1894-1).
        let tracks = &self.layout.columns;
        let track = total(&tracks[place.column..(place.column + place.colspan).min(tracks.len())]);
        let content = track - super::styles::points(sides.left + sides.right);
        if let Some((lacking, open)) = laid.and_then(|lines| cell_room(cx, lines, child, content)) {
            let given = format.margins.unwrap_or(sides);
            let mut margins = given;
            let lacking = lacking.saturating_sub(twips(length - track));
            take_padding(lacking, open, &mut margins.left, &mut margins.right);
            if margins != given {
                format.margins = Some(margins);
                if !direct.contains(&"padding") {
                    direct.push("padding");
                }
            }
        }
        // Its content in a row taller than it (SPEC §7.4, D-1634-2).
        if let TextFlow::Block(cell) = child {
            format.align = cell_align(cx, cell);
            if format.align.is_some() {
                direct.push("align-content");
            }
        }
        (format, direct)
    }

    /// Writes the content of the cell `k`, `length` wide in Word, and returns
    /// its drafts. The properties `direct` are reported of it; trailers in it
    /// may hang past its end where it `hangs`.
    fn cell_content(
        &self,
        cx: &mut Cx<'a>,
        k: usize,
        length: Abs,
        hangs: bool,
        direct: &[&str],
    ) -> Range<usize> {
        let (child, _, look) = &self.cells[k];
        let start = cx.drafts.len();
        let outer = (cx.width, cx.place);
        // Pictures in the cell are as wide as its content at most, and
        // its paragraphs are not a list's.
        let margins = look.margins;
        cx.width = (length - super::styles::points(margins.left + margins.right)).max(Abs::pt(1.0));
        cx.place = Default::default();
        // The blocks outside a cell give its paragraphs no spaces or
        // keeps.
        let around = cx.enter_cell(CellEdges::Dropped);
        if hangs {
            cx.hang = Hang::Cell(twips(cx.width));
        }
        match child {
            TextFlow::Block(cell) => {
                let id = cx.id(cell.span, cell.location);
                for property in direct {
                    cx.report_direct(property, cell, DirectReason::NoStyleEquivalent, id);
                }
                if matches!(cell.table, Some(TableRole::Cell(_))) {
                    cx.place = super::numbering::Place::cell(cx.props, cell);
                }
                let outer = cx.grid_cell.replace(cell);
                cx.block(cell);
                cx.grid_cell = outer;
            }
            TextFlow::Paragraph(p) => {
                cx.text(*p);
            }
        }
        cx.leave_cell(around);
        (cx.width, cx.place) = outer;
        start..cx.drafts.len()
    }
}

/// The cells of the grid `block` of `rows` by `columns`, each child of it at
/// its place, unless another is there already, which a Word table cannot
/// hold; and the cell at each place of each row.
fn place_cells<'a>(
    cx: &mut Cx<'a>,
    block: &'a TextBlock,
    layout: &GridLayout,
    (rows, columns): (usize, usize),
) -> (Vec<GridCell<'a>>, Vec<Vec<Option<usize>>>) {
    let mut owner: Vec<Vec<Option<usize>>> = vec![vec![None; columns]; rows];
    let mut cells: Vec<GridCell<'a>> = Vec::new();
    for (child, place) in block.children.iter().zip(&layout.places) {
        let rows_of = place.row..(place.row + place.rowspan).min(rows);
        let cols_of = place.column..(place.column + place.colspan).min(columns);
        if place.row >= rows || place.column >= columns {
            continue;
        }
        let taken = rows_of
            .clone()
            .any(|r| cols_of.clone().any(|c| owner[r][c].is_some()));
        if taken {
            let span = match child {
                TextFlow::Block(cell) => cell.span,
                TextFlow::Paragraph(p) => cx.collected.paragraphs[*p].span,
            };
            cx.warn_once(
                "docx-table-overlap",
                span,
                "this cell is placed over another, which a Word table cannot hold, so it is \
                 left out",
            );
            continue;
        }
        for r in rows_of {
            for c in cols_of.clone() {
                owner[r][c] = Some(cells.len());
            }
        }
        // A `cell`'s box is the cell's; another block of the grid keeps
        // its own look in its content.
        let look = match child {
            TextFlow::Block(cell) if matches!(cell.table, Some(TableRole::Cell(_))) => {
                CellLook::of(&BlockBox::for_office(&cell.style, cx.props, cell.span))
            }
            _ => CellLook::default(),
        };
        let place = Place {
            rowspan: place.rowspan.min(rows - place.row).max(1),
            colspan: place.colspan.min(columns - place.column).max(1),
            ..*place
        };
        cells.push((child, place, look));
    }
    (cells, owner)
}

/// The look most cells share, the first of those that tie.
fn common_look(cells: &[GridCell<'_>]) -> CellLook {
    let mut counts: Vec<(&CellLook, usize)> = Vec::new();
    for (_, _, look) in cells {
        match counts.iter_mut().find(|(l, _)| *l == look) {
            Some((_, n)) => *n += 1,
            None => counts.push((look, 1)),
        }
    }
    counts
        .iter()
        .fold(None::<(&CellLook, usize)>, |best, &(l, n)| match best {
            Some((_, m)) if m >= n => best,
            _ => Some((l, n)),
        })
        .map(|(l, _)| l.clone())
        .unwrap_or_default()
}

/// The least shift of a cell's text to its row's baseline, in twentieths of
/// a point, that is worth a style of its own.
const LEAST_SHIFT: u32 = 20;

/// How far below its cell's margin Word sets the baseline of the first line
/// in a cell, in twentieths of a point.
#[derive(Debug, Clone, Copy)]
enum First {
    /// Of a line of text: in lines of a least or an exact height, and in a multiple of
    /// single spacing.
    Text(i32, i32),
    /// Of a display formula, as in layout, but for what Word leaves more
    /// above it.
    Display(i32),
    /// Of hidden content, below the cell's own padding, which it keeps.
    Hidden(i32),
}

impl First {
    /// The same `by` lower.
    fn lower(self, by: Abs) -> Self {
        let by = signed(by);
        match self {
            Self::Text(least, multiple) => Self::Text(least + by, multiple + by),
            Self::Display(at) => Self::Display(at + by),
            Self::Hidden(at) => Self::Hidden(at + by),
        }
    }
}

/// A length in twentieths of a point.
fn signed(length: Abs) -> i32 {
    (length.to_pt() * 20.0).round() as i32
}

/// The first line in `flow`, a cell of a grid where `own`, where its row
/// shares its baseline (SPEC §7.4, D-2057-1): one of text without a picture,
/// or of a display formula. A cell that `align-content` places and one whose
/// first line is in a box drawn inside it, or in a table, have none.
fn first_line(cx: &Cx<'_>, laid: &Lines, flow: &TextFlow, own: bool) -> Option<First> {
    let block = match flow {
        TextFlow::Paragraph(index) => return text_line(cx, laid, *index),
        TextFlow::Block(block) => block,
    };
    // Hidden content keeps its line's place, as the text of its block
    // would have it: Word sets text lower in its line than layout.
    if let Some(space) = cx.space_under(block)
        && space.kind == SpaceKind::Hidden
    {
        let text = super::styles::line_height(cx.props, &block.style, cx.faces);
        let lower =
            text.word_baseline(text.lines()) - f64::from(text.extra() / 2) - text.baseline();
        let first = signed(space.first?) + lower.round() as i32;
        // Its place counts from its own top edge, that of a cell too.
        return Some(First::Hidden(match own {
            true => {
                first
                    - signed(
                        BlockBox::for_office(&block.style, cx.props, block.span)
                            .inset()
                            .top,
                    )
            }
            false => first,
        }));
    }
    if super::sections::opens(cx, block).is_some() {
        return None;
    }
    let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
    let border = &boxed.border;
    let drawn = [&border.top, &border.right, &border.bottom, &border.left]
        .iter()
        .any(|side| side.is_some())
        || boxed.background.is_some()
        || block.backdrop.is_some();
    let placed = match own {
        true => cell_align(cx, block).is_some(),
        false => drawn || block.table.is_some(),
    };
    if placed || boxed.rules.is_some() || block.margin || block.float {
        return None;
    }
    let display = match block.part {
        None => cx.formulas.displays(block.location).next(),
        Some(_) => None,
    };
    let first = match display {
        Some((index, _)) => {
            First::Display(signed(*laid.maths.display(index)?.math.baselines.first()?))
        }
        None => first_line(cx, laid, block.children.first()?, false)?,
    };
    // The cell's own padding is its margin.
    Some(match own {
        true => first,
        false => first.lower(boxed.padding.top),
    })
}

/// The first line of paragraph `index`, where it holds no picture. One with a
/// fraction is as high in Word as that needs, with all below its baseline that
/// it reaches down, not as in layout.
fn text_line(cx: &Cx<'_>, laid: &Lines, index: usize) -> Option<First> {
    let line = laid.paragraphs.get(index)?.lines.first()?;
    let paragraph = &cx.collected.paragraphs[index];
    let mut on_it = paragraph
        .objects
        .iter()
        .filter(|o| line.range.contains(&o.at));
    if on_it.any(|o| o.image.is_some() || o.drawing.is_some()) {
        return None;
    }
    let height = |style| super::styles::line_height(cx.props, style, cx.faces);
    let mut own = height(&paragraph.style);
    if cx.grows(paragraph, Some(index)) {
        own = own.growing();
    }
    let mut text = own;
    for (segment, part) in paragraph.paragraph.segments.iter().zip(&paragraph.segments) {
        if matches!(segment.kind, folio_text::SegmentKind::Text { .. })
            && segment.range.start < line.range.end
            && segment.range.end > line.range.start
        {
            text = text.beside(height(&part.style));
        }
    }
    let mut reach = (line.ascent, line.descent);
    let boxes = laid.maths.metrics(&paragraph.objects);
    for (object, laid) in paragraph.objects.iter().zip(&boxes) {
        let math = (object.math.as_ref()).and_then(|m| cx.collected.maths.get(m.formula));
        let Some(math) = math.filter(|_| line.range.contains(&object.at)) else {
            continue;
        };
        // A sum with its limits beside it reaches as far (measured, #2057).
        if let Some((above, below)) = omml::past(&math.formula) {
            let size = math.settings.size;
            reach.0 = reach.0.max(laid.ascent + size * above);
            reach.1 = reach.1.max(laid.descent + size * below);
        }
    }
    let text = text.holding(reach.0, reach.1);
    let at = |line| text.word_baseline(line).round() as i32;
    let multiple = own.multiple().unwrap_or(own.lines());
    Some(First::Text(at(own.lines()), at(multiple)))
}

/// Whether a line set below a grid would stand in its last cell, `last` of
/// its `cells`, where it stands below the grid ([`take_closing`]): the cell
/// has no fill and no padding at its end or below its text, which starts at
/// its top, and it ends the last of `rows`, as no other cell there holds more
/// than a line.
fn open_end(
    cx: &Cx<'_>,
    laid: Option<&Lines>,
    last: &(&TextFlow, Place, CellLook),
    cells: &[(&TextFlow, Place, CellLook)],
    rows: &[RowDraft],
) -> bool {
    let (child, _, look) = last;
    let top = match child {
        TextFlow::Block(cell) => cell_align(cx, cell).is_none(),
        TextFlow::Paragraph(_) => true,
    };
    let (Some(laid), Some(row)) = (laid, rows.last()) else {
        return false;
    };
    let beside = row.cells.len().saturating_sub(1);
    let low = |cell: &CellDraft| {
        cell.merge == RowMerge::None
            && match &cx.drafts[cell.content.clone()] {
                [] => true,
                [draft] => {
                    !high_line(draft) && !draft.items.iter().any(|i| matches!(i, Item::Table(_)))
                }
                _ => false,
            }
    };
    let one_line = |flow: &TextFlow| line_count(laid, flow) <= 1;
    top && look.fill.is_none()
        && look.margins.right == 0
        && look.margins.bottom == 0
        && row.cells[..beside].iter().all(low)
        && (cells.iter())
            .filter(|(flow, place, _)| {
                place.row + place.rowspan >= rows.len() && !std::ptr::eq(*flow, *child)
            })
            .all(|(flow, ..)| one_line(flow))
}

/// How many lines layout sets the paragraphs of a grid's cell in.
fn line_count(laid: &Lines, flow: &TextFlow) -> usize {
    match flow {
        TextFlow::Paragraph(index) => (laid.paragraphs.get(*index)).map_or(0, |p| p.lines.len()),
        TextFlow::Block(block) => block.children.iter().map(|c| line_count(laid, c)).sum(),
    }
}

/// Makes the last column of a table as much wider as the trailers hung in
/// its cells reach past it (D-1343-1), and its cells' right margins with
/// it, so that nothing else in them moves. `common` is the table style's
/// margins.
fn widen_for_hung(cx: &Cx<'_>, widths: &mut [u32], rows: &mut [RowDraft], common: Margins) {
    let over = rows
        .iter()
        .filter_map(|row| row.cells.last())
        .flat_map(|cell| &cx.drafts[cell.content.clone()])
        .filter_map(|draft| draft.format.overhang)
        .max()
        .unwrap_or(0);
    if over > 0 {
        widen_last(over, widths, rows, common);
    }
}

/// Makes the last column of a table wider by `by`, and its cells' right
/// margins with it.
fn widen_last(by: u32, widths: &mut [u32], rows: &mut [RowDraft], common: Margins) {
    if let Some(last) = widths.last_mut() {
        *last += by;
    }
    for cell in rows.iter_mut().filter_map(|row| row.cells.last_mut()) {
        cell.width += by;
        cell.format.margins.get_or_insert(common).right += by;
    }
}

/// The height of each of a grid's `rows` with `grid-snap: rows`, in
/// twentieths of a point, as the last layout pass sets it: as many lines
/// of the grid of `step` as its tallest cell takes (SPEC §7.4). A row
/// whose cells all span others, or that layout does not show, has none.
fn snapped_rows(
    cx: &mut Cx<'_>,
    cells: &[(&TextFlow, Place, CellLook)],
    rows: usize,
    step: u32,
) -> Vec<Option<u32>> {
    let mut heights = vec![None; rows];
    let wanted: std::collections::HashSet<Location> = cells
        .iter()
        .filter(|(_, place, _)| place.rowspan == 1)
        .map(|(child, _, _)| location_of(cx, child))
        .collect();
    if wanted.is_empty() {
        return heights;
    }
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let Some(pages) = folio_core::layout::pages(cx.db, pass).as_ref() else {
        return heights;
    };
    let boxes = super::drawing::boxes(pages, &wanted);
    for (child, place, _) in cells {
        let Some(laid) = boxes
            .get(&location_of(cx, child))
            .filter(|_| place.rowspan == 1)
        else {
            continue;
        };
        let height = &mut heights[place.row];
        *height = Some(height.unwrap_or(0).max(whole_rows(laid.size.height, step)));
    }
    heights
}

/// `height` in whole lines of a grid of `step`, in twentieths of a point.
fn whole_rows(height: Abs, step: u32) -> u32 {
    let step = step.max(20);
    let lines = twips(height)
        // Whole lines may round up past as many rounded ones.
        .saturating_sub(step / 50)
        .div_ceil(step)
        .max(1);
    lines * step
}

/// How tall the last layout pass sets what is at `location`.
fn laid_height(cx: &Cx<'_>, location: Location) -> Option<Abs> {
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let pages = folio_core::layout::pages(cx.db, pass).as_ref()?;
    let boxes = super::drawing::boxes(pages, &[location].into());
    Some(boxes.get(&location)?.size.height)
}

/// The instance of a grid's child: a cell's block, or a paragraph.
fn location_of(cx: &Cx<'_>, child: &TextFlow) -> Location {
    match child {
        TextFlow::Block(cell) => cell.location,
        TextFlow::Paragraph(p) => cx.collected.paragraphs[*p].location,
    }
}

/// The sum of lengths.
fn total(lengths: &[Abs]) -> Abs {
    lengths.iter().fold(Abs::zero(), |sum, l| sum + *l)
}

/// The room, in twentieths of a point, that the lines of a grid's cell, its
/// content `width` wide, lack to stay whole in Word, which sets text a
/// little wider than Folio and formulas more (#1883, #1894), and the sides
/// of the cell its text can take it on without moving ([`room_sides`]).
/// `None` where they lack none, and for a cell whose margins cannot give way
/// unseen: one with a line that breaks at its width, with text on different
/// sides, or with a block that is as wide as the cell (a frame, a nested
/// table, ruled lines) or has a `width`, which finds its own room.
fn cell_room(
    cx: &Cx<'_>,
    lines: &Lines,
    cell: &TextFlow,
    width: Abs,
) -> Option<(u32, (bool, bool))> {
    /// Notes the room a line `width` wide lacks in its slot.
    struct Needs {
        lacking: u32,
        open: Option<(bool, bool)>,
    }
    impl Needs {
        /// `None` where its sides are not those of the lines before it.
        /// A display, which Word centres, has none of its own (`open`): it
        /// goes with the text beside it.
        fn line(&mut self, lacking: u32, open: Option<(bool, bool)>) -> Option<()> {
            self.lacking = self.lacking.max(lacking);
            open.is_none_or(|open| *self.open.get_or_insert(open) == open)
                .then_some(())
        }
    }
    /// What a line `width` wide that `wants` as much room beside it lacks
    /// in its slot.
    fn lacks(width: Abs, wants: Abs, slot: Abs) -> u32 {
        twips(wants + width - slot)
    }
    /// What the cell holds: its own block, or one inside it.
    fn walk(
        cx: &Cx<'_>,
        lines: &Lines,
        flow: &TextFlow,
        own: bool,
        width: Abs,
        needs: &mut Needs,
    ) -> Option<()> {
        let block = match flow {
            TextFlow::Paragraph(index) => return paragraph(cx, lines, *index, needs),
            TextFlow::Block(block) => block,
        };
        let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
        let border = &boxed.border;
        let framed = [&border.top, &border.right, &border.bottom, &border.left]
            .iter()
            .any(|side| side.is_some())
            || boxed.background.is_some()
            || block.table.is_some();
        let sized = !matches!(
            block.style.value(cx.props, cx.props.builtin("width")),
            None | Some(Value::Auto)
        );
        if (!own && framed)
            || sized
            || boxed.rules.is_some()
            || block.backdrop.is_some()
            || block.margin
            || block.float
        {
            return None;
        }
        let inner = match own {
            true => width,
            false => width - boxed.padding.left - boxed.padding.right,
        };
        if block.part.is_none()
            && let Some((index, _)) = cx.formulas.displays(block.location).next()
        {
            // Word centres it in the cell, beside its number.
            let display = lines.maths.display(index)?;
            if display.whole.is_some() || display.lines.iter().any(Option::is_some) {
                return None;
            }
            let width = display.math.width;
            needs.line(lacks(width, formula_wants(width), inner), None)?;
        }
        block
            .children
            .iter()
            .try_for_each(|child| walk(cx, lines, child, false, inner, needs))
    }
    fn paragraph(cx: &Cx<'_>, lines: &Lines, index: usize, needs: &mut Needs) -> Option<()> {
        let paragraph = &cx.collected.paragraphs[index];
        let (laid, slot) = (lines.paragraphs.get(index)?, lines.slots.get(index)?);
        // One that runs in to others, or whose trailer ends the line, has
        // text at both sides.
        if cx.run_ins.laid(index) != (index, 0) || paragraph.trailer.is_some() {
            return None;
        }
        let text = &paragraph.paragraph.text;
        let open = room_sides(super::styles::paragraph_format(cx.props, &paragraph.style).align);
        for (i, line) in laid.lines.iter().enumerate() {
            let ended =
                i + 1 == laid.lines.len() || text.get(line.range.clone())?.ends_with('\u{2028}');
            if !ended || line.overflow > Abs::zero() {
                return None;
            }
            let formula = (paragraph.objects.iter())
                .any(|object| object.math.is_some() && line.range.contains(&object.at));
            let wants = match formula {
                true => formula_wants(line.width),
                false => line_wants(line.width),
            };
            needs.line(lacks(line.width, wants, slot.width), Some(open))?;
        }
        Some(())
    }
    let mut needs = Needs {
        lacking: 0,
        open: None,
    };
    walk(cx, lines, cell, true, width, &mut needs)?;
    Some((needs.lacking, needs.open.unwrap_or((true, true)))).filter(|(lacking, _)| *lacking > 0)
}

/// The columns, cells' places, rows and header rows of a grid, as the
/// last layout pass lays it out in the body of the master it is on; where
/// layout has no grid, its places as
/// layout counts them and columns of equal widths.
pub(super) fn layout(cx: &mut Cx<'_>, block: &TextBlock) -> GridLayout {
    let body = super::sections::body_at(cx, cx.drafts.len());
    if !cx.tables.grids.iter().any(|(width, _)| *width == body) {
        let grids = super::grid::lines(cx)
            .map(|lines| {
                lines
                    .grids
                    .iter()
                    .map(|g| (g.location, g.clone()))
                    .collect()
            })
            .unwrap_or_default();
        cx.tables.grids.push((body, grids));
    }
    if let Some(layout) = cx
        .tables
        .grids
        .iter()
        .find(|(width, _)| *width == body)
        .and_then(|(_, grids)| grids.get(&block.location))
        .filter(|l| l.places.len() == block.children.len())
    {
        return layout.clone();
    }
    // As layout counts them (SPEC §7.4): as many columns as
    // `column-tracks` gives or the cells ask for, cells at their explicit
    // places, the others by auto-flow.
    let specs: Vec<CellSpec> = block
        .children
        .iter()
        .map(|child| match child {
            TextFlow::Block(TextBlock {
                table: Some(TableRole::Cell(spec)),
                ..
            }) => *spec,
            _ => CellSpec {
                colspan: 1,
                rowspan: 1,
                column: None,
                row: None,
            },
        })
        .collect();
    let props = cx.props;
    let value = |name: &str| block.style.value(props, props.builtin(name));
    let font_size = match value("font-size") {
        Some(Value::Length(size)) => *size,
        _ => Abs::pt(11.0),
    };
    let given = value("column-tracks")
        .and_then(|v| folio_core::layout::parse_tracks(v, font_size, Abs::pt(1000.0)))
        .map_or(0, |tracks| tracks.len());
    let asked = specs
        .iter()
        .map(|s| s.column.unwrap_or(1).saturating_sub(1) + s.colspan.min(MAX_TRACKS))
        .max()
        .unwrap_or(1);
    let columns = given.max(asked).clamp(1, MAX_TRACKS);
    let (places, rows) = folio_core::layout::place(&specs, columns);
    let boxed = BlockBox::for_office(&block.style, props, block.span);
    let (at, beside) = cx.place.edge();
    let inside = cx.width - at - beside - boxed.padding.left - boxed.padding.right;
    let inside = inside.max(Abs::pt(1.0));
    let each = inside / columns as f64;
    let header_rows = match &block.table {
        Some(TableRole::Grid { header_rows, .. }) => *header_rows,
        _ => 0,
    };
    GridLayout {
        location: block.location,
        span: block.span,
        width: inside,
        dx: Abs::zero(),
        narrowed: false,
        columns: std::iter::repeat_n(each, columns).collect(),
        offsets: (0..columns).map(|i| each * i as f64).collect(),
        places: places.into_iter().collect(),
        rows,
        row_mins: Default::default(),
        header_rows,
        overflow: Abs::zero(),
    }
}

/// The base stylesheet's look of a grid (`style/base.fsty`, D-62-2): a
/// rule of 0.8pt above and below it and one of 0.4pt under its header
/// rows, and cells padded by a quarter of the text's size above and below
/// and half of it at the sides.
pub(super) fn base_look(font_size: Abs) -> Look {
    let black = Rgb(0, 0, 0);
    let vertical = twips(font_size * 0.25);
    let horizontal = twips(font_size * 0.5);
    Look {
        borders: TableBorders {
            top: Some(Line::new(6, black, LineStyle::Single)),
            bottom: Some(Line::new(6, black, LineStyle::Single)),
            ..TableBorders::default()
        },
        margins: Margins {
            top: vertical,
            left: horizontal,
            bottom: vertical,
            right: horizontal,
        },
        fill: None,
        cell_fill: None,
        header_rule: Some(Line::new(3, black, LineStyle::Single)),
    }
}

/// The body from the blocks of each draft, with the table each draft
/// that marks one marks: the table in place of its mark, with the blocks
/// of its cells' drafts. Returns the body and the table styles the tables
/// name, the default first.
pub(super) fn assemble(
    cx: &mut Cx<'_>,
    made: Vec<(Option<usize>, Vec<Block>)>,
    paragraph_styles: &[ParagraphStyle],
) -> (Vec<Block>, Vec<TableStyle>) {
    let drafts = std::mem::take(&mut cx.tables.drafts);
    if drafts.is_empty() {
        let mut body = Vec::new();
        for (_, blocks) in made {
            cx.sections.block_of.push(body.len());
            body.extend(blocks);
        }
        return (body, Vec::new());
    }
    let looks: Vec<(&str, &Look)> = (drafts.iter().flatten())
        .map(|draft| (draft.name.as_str(), &draft.look))
        .collect();
    let (styles, ids) = table_styles(cx, &looks, paragraph_styles);
    let marks: HashMap<usize, usize> = made
        .iter()
        .enumerate()
        .filter_map(|(i, (mark, _))| mark.map(|k| (i, k)))
        .collect();
    let mut made: Vec<Option<Vec<Block>>> = made.into_iter().map(|(_, b)| Some(b)).collect();
    let mut tables = drafts;
    let mut block_of = vec![0; made.len()];
    let body = blocks(
        0..made.len(),
        &mut made,
        &mut tables,
        &ids,
        &marks,
        paragraph_styles,
        &mut Placed {
            block_of: &mut block_of,
            gaps: &cx.tables.gaps,
            table: None,
        },
    );
    cx.sections.block_of = block_of;
    (body, styles)
}

/// The table styles of tables with the names and looks `looks`, the default
/// first, and the id of each table's.
pub(super) fn table_styles(
    cx: &Cx<'_>,
    looks: &[(&str, &Look)],
    paragraph_styles: &[ParagraphStyle],
) -> (Vec<TableStyle>, Vec<String>) {
    // The styles: one per name and look, numbered where looks differ,
    // their ids and names clear of the paragraph styles' and Word's.
    let font_size = match cx
        .collected
        .root
        .style
        .value(cx.props, cx.props.builtin("font-size"))
    {
        Some(Value::Length(size)) => *size,
        _ => Abs::pt(11.0),
    };
    let mut styles = vec![style(
        "FolioTable",
        "Folio Table",
        true,
        &base_look(font_size),
    )];
    let mut made_for: Vec<(String, Look, String)> = Vec::new();
    let mut ids: Vec<String> = Vec::with_capacity(looks.len());
    for (own_name, own_look) in looks {
        if let Some((_, _, id)) = made_for
            .iter()
            .find(|(name, look, _)| name == own_name && look == *own_look)
        {
            ids.push(id.clone());
            continue;
        }
        let taken = |id: &str, name: &str, styles: &[TableStyle]| {
            styles.iter().any(|s| s.id == id || s.name == name)
                || paragraph_styles
                    .iter()
                    .any(|s| s.id == id || s.name == name)
                || BuiltinStyle::from_id(id).is_some()
        };
        // A name a paragraph style has, as a grid's export name gives the
        // paragraphs in it, is the table's with ` Table`.
        let mut wanted = (*own_name).to_owned();
        let paragraph = |id: &str, name: &str| {
            paragraph_styles
                .iter()
                .any(|s| s.id == id || s.name == name)
        };
        if paragraph(&folio_ooxml::docx::styles::style_id(&wanted), &wanted) {
            wanted = format!("{wanted} Table");
        }
        let base = folio_ooxml::docx::styles::style_id(&wanted);
        let (mut id, mut name) = (base.clone(), wanted.clone());
        let mut n = 2;
        while taken(&id, &name, &styles) {
            id = format!("{base}{n}");
            name = format!("{wanted} {n}");
            n += 1;
        }
        styles.push(style(&id, &name, false, own_look));
        made_for.push(((*own_name).to_owned(), (*own_look).clone(), id.clone()));
        ids.push(id);
    }
    (styles, ids)
}

pub(super) fn style(id: &str, name: &str, default: bool, look: &Look) -> TableStyle {
    TableStyle {
        id: id.to_owned(),
        name: name.to_owned(),
        default,
        borders: look.borders,
        margins: look.margins,
        fill: look.fill,
        cell_fill: look.cell_fill,
        header_rule: look.header_rule,
        header_bold: false,
        header_fill: None,
    }
}

/// Writes the display formula `math` of `block` that starts an item with a
/// marker, such as a list item that holds only an equation, as a table row
/// without borders (D-1750-1): the item's numbered paragraph in a cell as
/// wide as its gutter, and the formula in the next, where Word keeps it a
/// display. In the numbered paragraph itself, Word would set it inline.
/// `false`, with nothing written, for any other display, and where a table
/// cannot stand: over ruled lines, in notes and in the frame or fill Word
/// draws around paragraphs, which a table would break, or right to left.
pub(super) fn formula_item<'a>(
    cx: &mut Cx<'a>,
    math: &'a folio_core::text::TextMath,
    block: &'a TextBlock,
) -> bool {
    let Some(lead) = math.lead else {
        return false;
    };
    if cx.note_style
        || !cx.over.is_empty()
        // The line of its marks has the number already.
        || super::numbering::marked_already(cx)
        || cx.enclosing.iter().any(|b| super::notes::is_margin_note(b))
        || cx.framed_text(&block.style)
    {
        return false;
    }
    let paragraph = &cx.collected.paragraphs[lead];
    let Some(marker) = cx.marker_width(lead, paragraph.paragraph.text.len()) else {
        return false;
    };
    // The gutter its marker hangs in, a level of Word's lists where that is
    // a component's item's, or, in the line, the marker's width.
    let level = match super::numbering::waits(cx) {
        Some(item) if item.element.namespace.is_some() => cx.place.level(),
        _ => 0,
    };
    let gutter = match paragraph.hang {
        Some(hang) => twips(hang.gutter) as i32,
        None => level,
    };
    let index = cx.tables.drafts.len();
    cx.tables.drafts.push(None);
    // What it follows is padded to the grid by itself, as the row is.
    if let Some(before) = cx.drafts.len().checked_sub(1) {
        super::grid::end_parts(cx, before);
    }
    if cx.kept_with_more() {
        let draft = cx.drafts.len();
        cx.render.floats.kept.insert(draft, block.location);
    }
    let keep_next = cx.kept_with_next();
    // Whole lines of the baseline grid, as the formula's block is padded to
    // in Folio's layout.
    let step = super::grid::row_step(cx);
    let min_height = laid_height(cx, block.location).map(|height| match step {
        Some(step) => whole_rows(height, step),
        None => twips(height),
    });
    // Off the grid both paragraphs are single-spaced, so that the number is
    // level with the formula: at least as high as the text's lines, Word
    // would put what they have beyond their text above it, more for the
    // number than for a tall formula. Word leaves room above a formula,
    // which the number has as its space before beside one taller than a line
    // of text; beside a lower one it would stand low by half of it (measured).
    let line = super::styles::line_height(cx.props, &paragraph.style, cx.faces).solid();
    let tall = min_height.is_none_or(|height| height > line + 1);
    let single = step.is_none().then(|| {
        let size = block.style.value(cx.props, cx.props.builtin("font-size"));
        match size {
            Some(Value::Length(size)) if tall => twips(*size * super::styles::ABOVE_FORMULA),
            _ => 0,
        }
    });
    let style = cx.item_mark(block);
    cx.drafts.push(Draft {
        style,
        format: Default::default(),
        items: vec![Item::Table(index)],
    });
    let (outer, place) = (cx.width, cx.place);
    let (left, right) = place.text();
    let indent = (left - gutter).max(0);
    let width = (twips(outer) as i32 - indent - right).max(40);
    let first = gutter.max(marker).clamp(20, width - 20);
    let widths = [first as u32, (width - first) as u32];
    // A `width` around it is the row's, not its cells' paragraphs', and so is
    // a frame that shapes draw ([`super::framing`]).
    let cells_from = cx.drafts.len();
    let floor = std::mem::replace(&mut cx.frame_floor, cx.enclosing.len());

    let mut cells = Vec::with_capacity(2);
    let mut cell =
        |cx: &mut Cx<'a>, width: u32, margins: Margins, place, write: &dyn Fn(&mut Cx<'a>)| {
            let start = cx.drafts.len();
            cx.width = super::styles::points(width.saturating_sub(margins.right).max(20));
            cx.place = place;
            let around = cx.enter_cell(CellEdges::Dropped);
            write(cx);
            cx.leave_cell(around);
            cells.push(CellDraft {
                low: false,
                first: None,
                cap: None,
                span: 1,
                merge: RowMerge::None,
                width,
                format: CellFormat {
                    // Beside the formula's middle, as on the one line both
                    // share in Folio's layout; the first of several.
                    align: (math.formula.lines().len() < 2).then_some(CellAlign::Center),
                    margins: (margins != Margins::default()).then_some(margins),
                    ..CellFormat::default()
                },
                content: start..cx.drafts.len(),
            });
        };
    let number = super::numbering::Place::number_cell(level > 0);
    cell(cx, widths[0], Margins::default(), number, &|cx| {
        let from = cx.drafts.len();
        cx.text(lead);
        // The tab after a label that hangs in no gutter stops in the cell.
        if gutter == 0
            && let Some(draft) = cx.drafts.get_mut(from)
            && draft.format.numbering.is_some()
        {
            draft.format.text_tab = Some(first);
        }
        if let (Some(above), Some(draft)) = (single, cx.drafts.get_mut(from)) {
            draft.format.line = Some(LineHeight::Multiple(240));
            draft.format.space_before = Some(above);
        }
    });
    // Layout centres it in the item, a marker in its line and all.
    let centred = Margins {
        right: match gutter {
            0 => widths[0].min(widths[1] / 2),
            _ => 0,
        },
        ..Margins::default()
    };
    cell(cx, widths[1], centred, Default::default(), &|cx| {
        let from = cx.drafts.len();
        cx.display_math(math, block, true);
        for draft in &mut cx.drafts[from..] {
            draft.format.line = single.map(|_| LineHeight::Multiple(240));
        }
    });
    (cx.width, cx.place) = (outer, place);
    cx.frame_floor = floor;
    cx.unfitted.push(cells_from..cx.drafts.len());
    let row = ItemRow {
        indent,
        right,
        column: twips(outer) as i32,
        cells: (cells_from, cx.drafts.len()),
    };
    cx.tables.items.insert(index, row);
    cx.tables.drafts[index] = Some(TableDraft {
        element: (block.element.to_string(), cx.id(block.span, block.location)),
        name: "Formula Item".into(),
        look: Look {
            borders: TableBorders::default(),
            margins: Margins::default(),
            fill: None,
            cell_fill: None,
            header_rule: None,
        },
        indent: indent as u32,
        columns: widths.to_vec(),
        rows: vec![RowDraft {
            header: false,
            cant_split: true,
            keep_next: false,
            min_height,
            cells,
            flowing: None,
        }],
        end: cx.drafts.len(),
        closing: None,
        place: None,
        keep_next,
    });
    true
}

/// Where the drafts' blocks stand in the body: the index of each draft's
/// first block, or of the table it is in (SPEC §11.2's sections start at
/// blocks of the body).
struct Placed<'p> {
    block_of: &'p mut [usize],
    /// The space above each table right below another ([`Tables::gaps`]).
    gaps: &'p HashMap<usize, u32>,
    /// The index of the body's table the drafts being placed are in.
    table: Option<usize>,
}

/// The blocks of a range of drafts: tables in place of their marks, and
/// an empty paragraph between two tables, which Word would join.
fn blocks(
    range: Range<usize>,
    made: &mut [Option<Vec<Block>>],
    tables: &mut [Option<TableDraft>],
    ids: &[String],
    marks: &HashMap<usize, usize>,
    styles: &[ParagraphStyle],
    placed: &mut Placed<'_>,
) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut i = range.start;
    while i < range.end {
        let Some(draft) = marks.get(&i).and_then(|&k| Some((k, tables[k].take()?))) else {
            placed.block_of[i] = placed.table.unwrap_or(out.len());
            out.extend(made[i].take().unwrap_or_default());
            i += 1;
            continue;
        };
        // The paragraph that starts a page before the table, if any,
        // which also parts it from a table before it; else an empty one
        // that does, as low as Word sets one, so that it adds no line
        // Folio's layout does not have, with the rest of the space between
        // the two after it (#1807).
        // Only in the body: Word ignores a page break in a cell.
        let breaks = made[i]
            .take()
            .filter(|_| placed.table.is_none())
            .unwrap_or_default();
        if breaks.is_empty() && matches!(out.last(), Some(Block::Table(_))) {
            // The space Folio's layout has between them is its own.
            let mut parting = super::body::low(false);
            let line = parting.format.line_exact.unwrap_or(0);
            let gap = placed.gaps.get(&i).copied().unwrap_or(0);
            parting.format.space_before = Some(gap.saturating_sub(line));
            out.push(Block::Paragraph(parting));
        }
        let first = placed.table.unwrap_or(out.len());
        out.extend(breaks);
        let outer = placed.table;
        let at = outer.unwrap_or(out.len());
        placed.table = Some(at);
        for slot in &mut placed.block_of[i..draft.1.end.max(i + 1)] {
            *slot = at;
        }
        placed.block_of[i] = first;
        let (k, draft) = draft;
        let mut draft = draft;
        let kept: Vec<bool> = draft.rows.iter().map(|r| r.keep_next).collect();
        let flowing: Vec<Option<Flows>> =
            (draft.rows.iter_mut()).map(|r| r.flowing.take()).collect();
        let rows = draft
            .rows
            .into_iter()
            .map(|row| Row {
                header: row.header,
                cant_split: row.cant_split,
                min_height: row.min_height,
                cells: row
                    .cells
                    .into_iter()
                    .map(|cell| Cell {
                        span: cell.span,
                        merge: cell.merge,
                        width: cell.width,
                        format: cell.format,
                        content: if cell.low {
                            let mut low = super::body::low(false);
                            low.content.extend(cell.cap.map(Inline::Anchored));
                            vec![Block::Paragraph(low)]
                        } else {
                            blocks(cell.content, made, tables, ids, marks, styles, placed)
                        },
                    })
                    .collect(),
            })
            .collect();
        placed.table = outer;
        let mut rows: Vec<Row> = rows;
        let mut below = None;
        if let Some(first) = draft.closing
            && let Some(cell) = rows.last_mut().and_then(|row| row.cells.last_mut())
        {
            placed.table = Some(at);
            let closing = blocks(first..draft.end, made, tables, ids, marks, styles, placed);
            placed.table = outer;
            below = Some(close(&mut cell.content, closing, styles));
        }
        for (row, kept) in rows.iter_mut().zip(kept) {
            if draft.keep_next {
                for cell in &mut row.cells {
                    folio_ooxml::docx::paragraphs_mut(&mut cell.content, &mut |p, _| {
                        p.format.keep_next = Some(true);
                    });
                }
            } else if kept {
                // Not those of the text boxes anchored in it, whose keep
                // Word ignores.
                for cell in &mut row.cells {
                    folio_ooxml::docx::paragraphs_mut(&mut cell.content, &mut |p, boxed| {
                        if !boxed {
                            p.format.keep_next = Some(true);
                        }
                    });
                }
            }
        }
        let mut parted = Vec::with_capacity(rows.len() + 1);
        for (mut row, flows) in rows.into_iter().zip(flowing) {
            match flows {
                Some(Flows::Text) => part_flowing(&mut parted, row, styles),
                Some(Flows::Header) => {
                    for cell in &mut row.cells {
                        folio_ooxml::docx::paragraphs_mut(&mut cell.content, &mut |p, boxed| {
                            p.stays |= !boxed;
                        });
                    }
                    parted.push(row);
                }
                None => parted.push(row),
            }
        }
        let rows = parted;
        out.push(Block::Table(Table {
            style: ids[k].clone(),
            indent: draft.indent,
            columns: draft.columns,
            rows,
            width: folio_ooxml::docx::TableWidth::Columns,
            centered: false,
        }));
        if let Some((below, kept)) = below {
            let mut parting = super::body::low(false);
            parting.format.keep_next = Some(kept);
            let line = parting.format.line_exact.unwrap_or(0);
            parting.format.space_before = Some(below.saturating_sub(line));
            out.push(Block::Paragraph(parting));
        }
        i = draft.end.max(i + 1);
    }
    out
}

/// Puts the line that closes a table's template after the `content` of its
/// last cell, whose last paragraph, or the last row of a table there, is
/// kept with it, and returns the space below the line, which moves below
/// the table, as in the cell Word would want room for it on the page, and
/// whether the line keeps with what follows it.
fn close(
    content: &mut Vec<Block>,
    mut closing: Vec<Block>,
    styles: &[ParagraphStyle],
) -> (u32, bool) {
    match content.last_mut() {
        Some(Block::Paragraph(paragraph)) => paragraph.format.keep_next = Some(true),
        Some(Block::Table(table)) => {
            if let Some(row) = table.rows.last_mut() {
                row.cant_split = true;
                for cell in &mut row.cells {
                    folio_ooxml::docx::paragraphs_mut(&mut cell.content, &mut |p, boxed| {
                        if !boxed {
                            p.format.keep_next = Some(true);
                        }
                    });
                }
            }
        }
        _ => {}
    }
    let (mut below, mut kept) = (0, false);
    if let Some(Block::Paragraph(last)) = closing.last_mut() {
        kept = super::body::in_effect(last, styles, |f| f.keep_next) == Some(true);
        below = super::body::space_after(last, styles);
        last.format.space_after = Some(0);
    }
    content.extend(closing);
    (below, kept)
}

/// Settles the empty paragraph below a table that took its template's last
/// line in ([`take_closing`]) with what follows it. Its space and that above
/// the next paragraph are one, the greater of the two, as they were below the
/// line. At the end of a page the document ends itself, it takes no room:
/// where the table fills the page, Word would set it on a page of its own.
/// Before a block that starts a page, it starts the page in its place. `ends`
/// are the places in the body where a section on a new page starts, and its
/// end. In a table's cell and in a text box, which end no page, only the
/// spaces are settled.
pub(super) fn settle_partings(body: &mut [Block], ends: &[usize], styles: &[ParagraphStyle]) {
    for block in body.iter_mut() {
        match block {
            Block::Table(table) => (table.rows.iter_mut())
                .flat_map(|row| &mut row.cells)
                .for_each(|cell| settle_partings(&mut cell.content, &[], styles)),
            Block::Paragraph(paragraph) => {
                for inline in &mut paragraph.content {
                    if let Inline::Anchored(anchored) = inline
                        && let folio_ooxml::docx::drawing::Floated::TextBox(inner) =
                            &mut anchored.content
                    {
                        settle_partings(inner, &[], styles);
                    }
                }
            }
        }
    }
    let low = super::body::low(false).format.line_exact;
    let is_low = |p: &folio_ooxml::docx::Paragraph| {
        p.format.line_exact == low && p.format.page_break_before == Some(false)
    };
    for at in 1..body.len() {
        // Past the paragraphs that only anchor floats.
        let past = body[at + 1..].iter().take_while(|b| {
            matches!(b, Block::Paragraph(p) if is_low(p)
                && p.content.iter().all(|i| matches!(i, Inline::Anchored(_))))
        });
        let ends_page = ends.contains(&(at + 1 + past.count()));
        let (before, rest) = body.split_at_mut(at);
        let (Some(Block::Table(_)), [Block::Paragraph(parting), rest @ ..]) = (before.last(), rest)
        else {
            continue;
        };
        if !parting.content.is_empty() || !is_low(parting) {
            continue;
        }
        if ends_page {
            parting.format.space_before = Some(0);
        } else if let Some(Block::Paragraph(next)) = rest.first_mut() {
            let breaks = super::body::in_effect(next, styles, |f| f.page_break_before);
            if breaks == Some(true) {
                parting.format.space_before = Some(0);
                parting.format.page_break_before = Some(true);
                next.format.page_break_before = Some(false);
            } else if let Some(space) = &mut parting.format.space_before {
                let next = super::body::in_effect(next, styles, |f| f.space_before);
                *space = space.saturating_sub(next.unwrap_or(0));
            }
        }
    }
}

/// Moves half of what the lines of each cell's text have beyond it between
/// the cell's top and bottom margins, before the styles are made: Folio puts
/// half of it above a line's text and half below, Word all of it on one side
/// (D-1780-1).
///
/// Where the top margin has room for it, the lines stay at least as high as
/// Folio's, with it all above the text, and half goes from the top margin to
/// the bottom one. Else, as in the body of a box with a header, the lines are
/// a multiple of single spacing, with it all below, and half goes from the
/// bottom margin to the top one. A multiple would make a line with a
/// fraction or a picture higher than Folio's: text with one keeps its lines,
/// and what the top margin has no room for comes off the foot of the row
/// above, as far as that has it. A display formula that starts a cell takes
/// off the top margin what Word leaves above it (#1993).
pub(super) fn share_leading(cx: &mut Cx<'_>, drafts: &[Draft]) {
    let Cx {
        tables: Tables {
            drafts: tables,
            insets,
            ..
        },
        styles,
        notes,
        direct,
        ..
    } = cx;
    for table in tables.iter_mut().flatten() {
        let common = table.look.margins;
        let mut moved = false;
        let ruled = table.look.borders.inside_h.is_some() || table.look.header_rule.is_some();
        for at in 0..table.rows.len() {
            let (before, rest) = table.rows.split_at_mut(at);
            let row = &mut rest[0];
            // The one cell above a row of one, with nothing drawn between.
            let mut over = match (before.last_mut().map(|r| &mut r.cells[..]), &row.cells[..]) {
                (Some([over]), [cell])
                    if !ruled
                        && over.format.borders.is_none()
                        && cell.format.borders.is_none()
                        && over.format.shading == cell.format.shading =>
                {
                    Some(&mut over.format.margins)
                }
                _ => None,
            };
            // The top margin each cell needs, and the first paragraph that
            // can take the rest of one above its row's.
            let mut tops: Vec<Option<(u32, Option<&str>)>> = Vec::new();
            // The top margin of each cell with content, before, and what the
            // row above gave it.
            let mut paddings: Vec<(Range<usize>, u32)> = Vec::new();
            // Where each cell's first line then has its baseline, where it
            // shares its row's, and how low it is there for want of a margin.
            let mut firsts: Vec<Option<(i32, u32)>> = Vec::new();
            for cell in &mut row.cells {
                let content = (cell.content.clone())
                    .filter(|&at| !notes.holds(at))
                    .filter_map(|at| Some((at, drafts.get(at)?)));
                let mut high = Vec::new();
                let placed: Vec<_> = content
                    .map(|(_, draft)| {
                        let placed = styles.placed(&draft.style);
                        high.extend(placed.filter(|_| high_line(draft)));
                        (draft.style.as_str(), placed)
                    })
                    .collect();
                let (Some(&(first, start)), Some(&(_, end))) = (placed.first(), placed.last())
                else {
                    tops.push(None);
                    firsts.push(None);
                    continue;
                };
                // What stands in the cell itself, not in a table or a float
                // in it.
                let story = start.map(|p| p.story);
                // Whether the margins make up for all of it.
                let whole;
                let mut multiple = false;
                let half = |p: Option<super::styles::Placed>| {
                    p.filter(|p| Some(p.story) == story).map_or(0, |p| p.half)
                };
                let (above, below) = (half(start), half(end));
                let mut margins = cell.format.margins.unwrap_or(common);
                let (top, bottom) = (margins.top, margins.bottom);
                // What the row above gives.
                let mut given = 0;
                // Exact lines stay so too.
                let exact = placed.iter().filter_map(|(_, p)| p.filter(|p| !p.multiple));
                let mut keep = high.iter().copied().chain(exact);
                let keeps = keep.any(|p| Some(p.story) == story && p.half > 0);
                if keeps && let Some(over) = &mut over {
                    let mut foot = over.unwrap_or(common);
                    given = above.saturating_sub(top).min(foot.bottom);
                    if given > 0 {
                        foot.bottom -= given;
                        **over = Some(foot);
                    }
                }
                if keeps || top >= above || top >= bottom {
                    let up = above.min(top + given);
                    whole = up == above;
                    margins.top -= up - given;
                    margins.bottom += if up == above { below } else { below.min(up) };
                } else {
                    let down = below.min(bottom);
                    whole = down == below;
                    margins.bottom -= down;
                    margins.top += if down == below {
                        above
                    } else {
                        above.min(down)
                    };
                    for (id, _) in (placed.iter()).filter(|(_, p)| half(*p) > 0) {
                        styles.multiply(id);
                        multiple = true;
                    }
                }
                // Nor does Folio leave Word's room below a formula there
                // (#1941).
                let past = end.filter(|p| Some(p.story) == story);
                let past = past.map_or(0, |p| p.past);
                margins.bottom = margins.bottom.saturating_sub(past);
                // Nor above one that starts it (D-1993-1).
                let held = start.map_or(0, |p| p.over).min(margins.top);
                if held > 0 {
                    margins.top -= held;
                    styles.hold(first, held);
                }
                let own = |p: &Option<super::styles::Placed>| p.map(|p| p.story) == story;
                for (id, _) in (placed.iter()).filter(|(_, p)| whole && own(p)) {
                    styles.share(id);
                }
                if margins != cell.format.margins.unwrap_or(common) {
                    cell.format.margins = Some(margins);
                    moved = true;
                }
                let carrier = start.filter(|p| p.spaced).map(|_| first);
                let margin = margins.top as i32;
                let more = start.map_or(0, |p| p.over);
                let low = match cell.first {
                    Some(First::Display(_)) => more - held,
                    _ => 0,
                };
                let at = cell.first.map(|line| match line {
                    First::Text(_, at) if multiple => margin + at,
                    First::Text(at, _) => margin + at,
                    First::Display(at) => margin + at + more as i32,
                    First::Hidden(at) => top as i32 + at,
                });
                firsts.push(at.map(|at| (at, low)));
                tops.push(Some((margins.top, carrier)));
                paddings.push((cell.content.clone(), top + given));
            }
            // The first lines of a row share the lowest one's baseline
            // (D-2057-1), by more room above the others.
            let lowest = firsts.iter().flatten().map(|(at, _)| *at).max();
            for ((cell, need), at) in row.cells.iter_mut().zip(&mut tops).zip(&firsts) {
                let (Some((top, Some(_))), Some((at, _)), Some(lowest)) = (need, at, lowest) else {
                    continue;
                };
                let down = lowest.abs_diff(*at);
                if down >= LEAST_SHIFT {
                    *top += down;
                    let margins = cell.format.margins.unwrap_or(common);
                    cell.format.margins = Some(Margins {
                        top: *top,
                        ..margins
                    });
                    moved = true;
                }
            }
            // Word gives every cell of a row the largest of their top
            // margins, so all take the smallest that one needs, and the
            // others the rest as space before their text.
            let needs = || tops.iter().flatten();
            let Some(least) = needs().map(|(top, _)| *top).min() else {
                continue;
            };
            let fixed = needs().filter(|(_, carrier)| carrier.is_none());
            let top = fixed.map(|(top, _)| *top).fold(least, u32::max);
            for ((cell, need), at) in row.cells.iter_mut().zip(&tops).zip(&firsts) {
                let margins = cell.format.margins.unwrap_or(common);
                if margins.top > top {
                    cell.format.margins = Some(Margins { top, ..margins });
                    moved = true;
                    if let Some((own, Some(first))) = need {
                        // A formula's space gives up what its margin could not.
                        let low = at.map_or(0, |(_, low)| low);
                        styles.lower(first, own - top + low);
                    }
                }
            }
            for (content, padding) in paddings {
                let cell = row.cells.iter().find(|cell| cell.content == content);
                let margins = cell.and_then(|c| c.format.margins).unwrap_or(common);
                insets.push(Inset {
                    content,
                    padding,
                    top: margins.top.max(top),
                    left: margins.left,
                });
            }
        }
        for at in 0..table.rows.len() {
            fit_height(table, at);
        }
        // The table's style no longer gives those margins.
        let (element, at) = &table.element;
        let reported = |d: &Direct| d.property == "padding" && d.at == *at;
        if moved && !direct.iter().any(reported) {
            direct.push(Direct {
                property: "padding".to_owned(),
                element: element.clone(),
                reason: DirectReason::NoStyleEquivalent,
                at: *at,
            });
        }
    }
}

/// Takes off the least height of row `at` what Word adds to it (#1806): the
/// largest top and the largest bottom margin of its cells, as they stand
/// now, and the lines below it, and above the first row.
fn fit_height(table: &mut TableDraft, at: usize) {
    let look = &table.look;
    let row = &table.rows[at];
    let Some(height) = row.min_height else {
        return;
    };
    let margins = |side: fn(&Margins) -> u32| {
        let cells = row.cells.iter();
        let of = cells.map(|cell| side(cell.format.margins.as_ref().unwrap_or(&look.margins)));
        of.max().unwrap_or(0)
    };
    // The thickest line on one side of a row's cells, each cell's own or
    // else the table's.
    let lines = |row: &RowDraft, side: fn(&CellBorders) -> Option<Option<Line>>, table| {
        let cells = row.cells.iter();
        let of = cells.map(|cell| cell.format.borders.as_ref().and_then(side).unwrap_or(table));
        of.map(thickness).max().unwrap_or(0)
    };
    let above = match at {
        0 => lines(row, |b| b.top, look.borders.top),
        _ => 0,
    };
    let below = match table.rows.get(at + 1) {
        Some(next) => lines(row, |b| b.bottom, look.borders.inside_h).max(lines(
            next,
            |b| b.top,
            look.borders.inside_h,
        )),
        None => lines(row, |b| b.bottom, look.borders.bottom),
    };
    // Word adds only part of a thick rule its style gives (measured: 1.1 pt
    // of 3 pt), so such a row is a little short.
    let rule = match at == 0 && row.header {
        true => thickness(look.header_rule),
        false => 0,
    };
    let added = margins(|m| m.top) + margins(|m| m.bottom) + above + below.max(rule);
    table.rows[at].min_height = Some(height.saturating_sub(added)).filter(|&h| h > 0);
}

/// Whether a paragraph has a line that a formula or a picture may make
/// higher than its text.
pub(super) fn high_line(draft: &Draft) -> bool {
    draft.items.iter().any(|item| match item {
        Item::Styled { math, .. } => (math.as_ref()).is_some_and(|m| omml::tall(&m.formula)),
        Item::Inline(inline) => match inline {
            Inline::Math(m) => omml::tall(&m.formula),
            Inline::Picture(_) | Inline::FormattedPicture(..) | Inline::Drawing(_) => true,
            _ => false,
        },
        Item::Laid { .. }
        | Item::Native(_)
        | Item::Missing(..)
        | Item::Dynamic(..)
        | Item::Slide { .. } => true,
        Item::Space { .. } | Item::Line(_) | Item::Table(_) => false,
    })
}

/// How far right and down of where an element's own padding sets its text
/// Word sets draft `draft`, the first of the element of drafts `range`, by
/// the margins of the cells it stands in: what [`share_leading`] moved in
/// the element's own one-cell table (`own`), and all of those of the tables
/// in the element. Word counts an anchor's place from above the space before
/// its paragraph.
pub(super) fn inset(cx: &Cx<'_>, range: &Range<usize>, own: bool, draft: usize) -> (Abs, Abs) {
    let points = |twips: i64| Abs::pt(twips as f64 / 20.0);
    let mut cells = (cx.tables.insets.iter()).filter(|i| {
        i.content.contains(&draft) && i.content.start > range.start && i.content.end <= range.end
    });
    let own = (own.then(|| cells.next()).flatten())
        .map_or(0, |i| i64::from(i.top) - i64::from(i.padding));
    let (right, down) = cells.fold((0, own), |(right, down), i| {
        (right + i64::from(i.left), down + i64::from(i.top))
    });
    (points(right), points(down))
}

/// The top margin of the cell in the last row of table `index`, an element's
/// body in its one-cell table, in twentieths of a point.
pub(super) fn body_top(cx: &Cx<'_>, index: usize) -> u32 {
    let Some(Some(draft)) = cx.tables.drafts.get(index) else {
        return 0;
    };
    let cell = draft.rows.last().and_then(|row| row.cells.first());
    cell.and_then(|cell| cell.format.margins)
        .unwrap_or(draft.look.margins)
        .top
}

/// Moves the padding above and below the body of table `index`, an
/// element's one-cell table whose body Folio breaks across pages, from its
/// cell's margins into low rows of their own (#1727). Word repeats a cell's
/// margins on each page the cell goes on to, where Folio's layout pads the
/// block once, so that it would set fewer lines on each page than the
/// shapes behind them are drawn for.
pub(super) fn part_padding(cx: &mut Cx<'_>, index: usize) {
    let Some(Some(draft)) = cx.tables.drafts.get_mut(index) else {
        return;
    };
    let Some(body) = draft.rows.last_mut() else {
        return;
    };
    let ([cell], false, None) = (body.cells.as_mut_slice(), body.cant_split, body.min_height)
    else {
        return;
    };
    let margins = cell.format.margins.unwrap_or(draft.look.margins);
    let sides = Margins {
        top: 0,
        bottom: 0,
        ..margins
    };
    cell.format.margins = Some(sides);
    let content = cell.content.clone();
    let format = cell.format.clone();
    let (span, width) = (cell.span, cell.width);
    let low = |height: u32, at: usize| RowDraft {
        header: false,
        cant_split: true,
        keep_next: false,
        min_height: Some(height),
        flowing: None,
        cells: vec![CellDraft {
            span,
            merge: RowMerge::None,
            width,
            format: format.clone(),
            content: at..at,
            low: true,
            first: None,
            cap: None,
        }],
    };
    if margins.bottom > 0 {
        draft.rows.push(low(margins.bottom, content.end));
    }
    if margins.top > 0 {
        let at = draft.rows.len() - 1 - usize::from(margins.bottom > 0);
        draft.rows.insert(
            at,
            RowDraft {
                keep_next: true,
                ..low(margins.top, content.start)
            },
        );
    }
}

/// What a box of one line of text needs to keep it on one line in Word.
pub(super) struct LineRoom {
    /// How wide Folio sets the line.
    pub(super) text: Abs,
    /// The room it wants beside it, in twentieths of a point.
    pub(super) wanted: u32,
}

/// The room Word needs beside the text of `boxed`, where it is one line, as
/// in a box as wide as its content (#1727): Word sets text without Folio's
/// kerning and at its own font's widths, so a line that just fits in Folio
/// breaks there. `None` for several lines and a box without text.
pub(super) fn line_room(boxed: &folio_component::Fragment) -> Option<LineRoom> {
    use folio_component::{Fragment, FragmentItem};
    /// The left and right ends of the text and the baselines of its first
    /// and last line, with the largest font size.
    #[derive(Default)]
    struct Text {
        ends: Option<(Abs, Abs)>,
        baselines: Option<(Abs, Abs)>,
        size: Abs,
    }
    fn walk(fragment: &Fragment, at: folio_component::Point, out: &mut Text) {
        for (offset, item) in &fragment.items {
            let here = at + *offset;
            let wide = match item {
                FragmentItem::Group(group) => {
                    if !group.artifact {
                        walk(group, here, out);
                    }
                    continue;
                }
                FragmentItem::Text(run) => {
                    let (top, foot) = out.baselines.unwrap_or((here.y, here.y));
                    out.baselines = Some((top.min(here.y), foot.max(here.y)));
                    out.size = out.size.max(run.size);
                    run.width()
                }
                FragmentItem::Object(object) => object.size.width,
                FragmentItem::Image(image) => image.size.width,
                _ => continue,
            };
            let (start, end) = out.ends.unwrap_or((here.x, here.x + wide));
            out.ends = Some((start.min(here.x), end.max(here.x + wide)));
        }
    }
    let mut text = Text::default();
    walk(boxed, folio_component::Point::zero(), &mut text);
    let ((start, end), (top, foot)) = (text.ends?, text.baselines?);
    // A superscript stands less than a line above its baseline.
    if foot - top > text.size * 0.8 {
        return None;
    }
    let text = end - start;
    let wanted = twips(line_wants(text));
    Some(LineRoom { text, wanted })
}

/// The sides, start and end, a line can take room on without moving: those
/// its text is not flush with.
pub(super) fn room_sides(align: Option<folio_ooxml::docx::Align>) -> (bool, bool) {
    match align {
        Some(folio_ooxml::docx::Align::End) => (true, false),
        Some(folio_ooxml::docx::Align::Center) => (true, true),
        _ => (false, true),
    }
}

/// Takes `lacking` from the padding at the `start` and `end` of a line on
/// the sides `open` to it ([`room_sides`]), from both alike for a centred
/// line, which stays where it is; returns what is still lacking.
pub(super) fn take_padding(
    lacking: u32,
    open: (bool, bool),
    start: &mut u32,
    end: &mut u32,
) -> u32 {
    match open {
        (true, true) => {
            let each = lacking.div_ceil(2).min(*start).min(*end);
            *start -= each;
            *end -= each;
            lacking.saturating_sub(2 * each)
        }
        (true, false) => {
            let given = lacking.min(*start);
            *start -= given;
            lacking - given
        }
        _ => {
            let given = lacking.min(*end);
            *end -= given;
            lacking - given
        }
    }
}

/// How much of `lacking` a box takes from the room beside it at its start
/// and end: half from each side for a centred line, else from the side
/// `open` to its text, the rest from the other.
pub(super) fn take_beside(lacking: u32, open: (bool, bool), start: u32, end: u32) -> (u32, u32) {
    let first = match open {
        (true, true) => lacking / 2,
        (true, false) => lacking,
        _ => 0,
    }
    .min(start);
    let last = (lacking - first).min(end);
    (first + (lacking - first - last).min(start - first), last)
}

/// Cuts the header row of each table whose header is a tab, narrower than
/// its element (D-1632-1), to the tab's box as layout sets it: the tab a
/// cell of its width, with its fill and borders, and the rest of the row
/// empty cells of the element's own look, so that the tab stands where
/// Folio draws it, at the start, the middle or the end of the box. The
/// body row spans the row's cells. The tab's cell keeps only its own
/// padding as margins, the element's being the cells before and after it.
pub(super) fn fit_tabs(cx: &mut Cx<'_>, pages: &folio_core::layout::Pages) {
    fn outermost(
        fragment: &folio_component::Fragment,
        location: Location,
    ) -> Option<&folio_component::Fragment> {
        for (_, item) in &fragment.items {
            if let folio_component::FragmentItem::Group(group) = item {
                if group.location() == location && !group.artifact {
                    return Some(group);
                }
                if let Some(found) = outermost(group, location) {
                    return Some(found);
                }
            }
        }
        None
    }
    for (element, header, index, align) in std::mem::take(&mut cx.tabs) {
        let Some(boxed) = pages
            .pages
            .iter()
            .find_map(|page| outermost(&page.fragment, element))
        else {
            continue;
        };
        let Some((at, tab, _)) = super::rounded::part_box(boxed, header) else {
            continue;
        };
        let Some(Some(draft)) = cx.tables.drafts.get_mut(index) else {
            continue;
        };
        let total = draft.columns.iter().sum::<u32>();
        let mut tab_width = twips(tab.size.width).clamp(20, total);
        let mut lead = twips(at.x).min(total - tab_width);
        let mut trail = total - tab_width - lead;
        if lead == 0 && trail == 0 {
            continue;
        }
        if draft.rows.len() > 2 {
            continue;
        }
        let Some(row) = draft.rows.first_mut().filter(|r| r.cells.len() == 1) else {
            continue;
        };
        let mut cell = row.cells.remove(0);
        // The element's margins at the sides are the empty cells' now.
        if let Some(margins) = cell.format.margins.as_mut() {
            let look = draft.look.margins;
            margins.left = margins.left.saturating_sub(look.left);
            margins.right = margins.right.saturating_sub(look.right);
        }
        // A label of one line keeps it in Word: its cell's margins give way
        // on the sides its text is not flush with, then the cells beside it.
        if let Some(room) = line_room(tab) {
            let mut inset = cell.format.margins.unwrap_or(draft.look.margins);
            let inner = tab_width.saturating_sub(inset.left + inset.right);
            let spare = twips(tab.size.width - room.text).saturating_sub(tab_width - inner);
            if spare < room.wanted {
                let open = room_sides(align);
                let lacking =
                    take_padding(room.wanted - spare, open, &mut inset.left, &mut inset.right);
                cell.format.margins = Some(inset);
                let (before, after) = take_beside(lacking, open, lead, trail);
                (lead, trail) = (lead - before, trail - after);
                tab_width += before + after;
            }
        }
        cell.width = tab_width;
        let empty = |width: u32, content: usize| CellDraft {
            span: 1,
            merge: RowMerge::None,
            width,
            format: CellFormat {
                margins: Some(Margins::default()),
                ..CellFormat::default()
            },
            content: content..content,
            low: true,
            first: None,
            cap: None,
        };
        let start = cell.content.start;
        let end = cell.content.end;
        let mut columns = Vec::new();
        if lead > 0 {
            row.cells.push(empty(lead, start));
            columns.push(lead);
        }
        row.cells.push(cell);
        columns.push(tab_width);
        if trail > 0 {
            row.cells.push(empty(trail, end));
            columns.push(trail);
        }
        let span = u32::try_from(columns.len()).unwrap_or(1);
        for body in draft.rows.iter_mut().skip(1) {
            for cell in &mut body.cells {
                cell.span = span;
                cell.width = total;
            }
        }
        draft.columns = columns;
    }
}

/// Has the last cell of a template's grid take in the line the template
/// sets right below it, such as a question's total (D-1923-1). Word keeps no
/// line below a table on the page of the table's last lines where a row
/// breaks across pages: it can only keep the whole row with it. In the cell,
/// `keep-with-next` on the paragraph before it does.
///
/// `closing` is the block written from the draft `first` on, and `before`
/// the one before it. Only where the line stands in the cell where it stands
/// below the grid: set at the end, without a box or a width of its own, and
/// the grid without lines or a fill, as wide as its place, its last cell at
/// least half of that and open at its end ([`open_end`]). In a grid whose
/// rows have set heights, the line stays below.
pub(super) fn take_closing(cx: &mut Cx<'_>, before: &TextBlock, closing: &TextBlock, first: usize) {
    fn grid(block: &TextBlock) -> Option<&TextBlock> {
        if let Some(TableRole::Grid { .. }) = block.table {
            return Some(block);
        }
        match block.children.last()? {
            TextFlow::Block(last) if last.part.is_some() => grid(last),
            _ => None,
        }
    }
    // Pieces of one template.
    if before.part.is_none() || closing.part.is_none() || closing.span != before.span {
        return;
    }
    let Some(grid) = grid(before) else {
        return;
    };
    let props = cx.props;
    let is = |block: &TextBlock, name: &str, word: &str| match block
        .style
        .value(props, props.builtin(name))
    {
        Some(Value::Keyword(k)) => k.as_str() == word,
        _ => false,
    };
    let plain = |block: &TextBlock| {
        let look = CellLook::of(&BlockBox::for_office(&block.style, props, block.span));
        look == CellLook::default()
    };
    let text = matches!(closing.children.as_slice(), [TextFlow::Paragraph(_)]);
    // One narrower than its place is set by layout's box of it.
    let fitted = cx.fitted.iter().any(|f| f.drafts.contains(&first));
    if !text || fitted || !is(closing, "align", "end") || !plain(closing) || !plain(grid) {
        return;
    }
    let one = cx.drafts.len() == first + 1;
    // The first of the tables that end there: the others stand in its cell.
    let index = (cx.tables.drafts.iter()).position(|t| {
        t.as_ref()
            .is_some_and(|t| t.end == first && t.closing.is_none())
    });
    let Some(table) = index
        .filter(|_| one)
        .and_then(|k| cx.tables.drafts[k].as_mut())
    else {
        return;
    };
    let Some(row) = table.rows.last() else {
        return;
    };
    let breaks = !row.cant_split && row.min_height.is_none() && !table.keep_next;
    let open = row.cells.last().is_some_and(|cell| {
        cell.merge == RowMerge::None
            && cell.format.borders.is_none()
            && cell.format.shading.is_none()
    });
    if !breaks || !open || table.look.borders != TableBorders::default() {
        return;
    }
    let wide: u32 = table.columns.iter().sum();
    let last = row.cells.last().map_or(0, |cell| cell.width);
    let Some((place, inset)) = table.place else {
        return;
    };
    if wide + 2 < place || last * 2 < place {
        return;
    }
    table.closing = Some(first);
    table.end = first + 1;
    // The table stands inside the padding of the blocks around it already.
    if inset {
        cx.drafts[first].format.indent_start = Some(0);
        cx.drafts[first].format.indent_end = Some(0);
    }
    let id = cx.id(closing.span, closing.location);
    cx.report_direct(
        "keep-with-next",
        closing,
        DirectReason::NoStyleEquivalent,
        id,
    );
}

/// Where the drafts of the cells of table `index` end.
pub(super) fn end(cx: &Cx<'_>, index: usize) -> Option<usize> {
    Some(cx.tables.drafts.get(index)?.as_ref()?.end)
}

/// Sets a table `indent` twentieths of a point from the start of its column.
pub(super) fn indent(cx: &mut Cx<'_>, table: usize, indent: u32) {
    if let Some(Some(draft)) = cx.tables.drafts.get_mut(table) {
        draft.indent = indent;
    }
}

/// Keeps the paragraphs and tables of the drafts at `body` with what
/// follows them, what ends them only where a `rest` does.
pub(super) fn keep_with_next(cx: &mut Cx<'_>, body: &[usize], rest: bool) {
    let past = body.last().map_or(0, |last| last + 1);
    // Where the last table's cells end: they are kept by their rows.
    let mut inside = 0;
    for &i in body {
        if i < inside {
            continue;
        }
        let draft = &mut cx.drafts[i];
        let table = draft.items.iter().find_map(|item| match item {
            Item::Table(index) => Some(*index),
            _ => None,
        });
        let Some(table) = table else {
            if rest || i + 1 < past {
                draft.format.keep_next = Some(true);
            }
            continue;
        };
        if let Some(Some(table)) = cx.tables.drafts.get_mut(table) {
            inside = table.end;
            table.keep_next |= rest || table.end < past;
            let last = table.rows.len().saturating_sub(1);
            for (r, row) in table.rows.iter_mut().enumerate() {
                row.keep_next |= r < last;
                row.cant_split = true;
            }
        }
    }
}

/// Where what the drafts from `from` on end with starts: their last
/// paragraph, or a table.
pub(super) fn ending(cx: &Cx<'_>, from: usize) -> usize {
    let end = cx.drafts.len();
    let table = (from..end).find(|&i| {
        (cx.drafts[i].items.iter()).any(|item| match item {
            Item::Table(index) => (cx.tables.drafts.get(*index))
                .and_then(|draft| draft.as_ref())
                .is_some_and(|draft| draft.end >= end),
            _ => false,
        })
    });
    table.unwrap_or(end.saturating_sub(1))
}

/// Keeps the last line of the drafts from `from` to `end` with the trailer
/// written after them (`trailer-position: below`, D-2054-1): their last
/// paragraph, or the last row of a table there. A row that may break is
/// left as it is: Word would keep it only by moving it whole (#1923).
pub(super) fn keep_trailer(cx: &mut Cx<'_>, from: usize, end: usize) {
    let table = |cx: &Cx<'_>, i: usize| {
        cx.drafts[i].items.iter().find_map(|item| match item {
            Item::Table(index) => Some(*index),
            _ => None,
        })
    };
    let floats = &cx.render.floats.list;
    // In the flow, not in a note's or a float's box.
    let flows = |i: &usize| !cx.notes.holds(*i) && !floats.iter().any(|f| f.drafts.contains(i));
    let Some(end) = (from..end).rev().find(flows).map(|last| last + 1) else {
        return;
    };
    // The outermost table that ends them.
    let last = (from..end).filter(flows).find_map(|i| {
        let index = table(cx, i)?;
        (cx.tables.drafts.get(index)?.as_ref()?.end >= end).then_some(index)
    });
    if let Some(index) = last {
        if let Some(Some(draft)) = cx.tables.drafts.get_mut(index)
            && let Some(row) = draft.rows.last_mut()
            && row.cant_split
        {
            row.keep_next = true;
        }
        return;
    }
    cx.drafts[end - 1].format.keep_next = Some(true);
}

/// Writes an element shown with a render template of a header and a body
/// as a one-cell table (SPEC §5.3, #983): its header the first row, the
/// rest of what it holds the second ([`super::templates::body`]), unless
/// that is empty. The
/// table is framed as the element's box is: its borders the table's, its
/// padding the cell margins and its background the cells' fill, in a
/// table style named by the element's `export-name`, else its element's
/// name, as a grid's is. Each cell's margins say where the padding is in
/// Folio's layout: above the header and below the body, none between
/// them. The header's own borders, background and padding are its cell's,
/// formatted directly. The header row is not a repeated
/// header row, as layout sets the header once, and is kept with the body
/// row (`w:keepNext` on its paragraphs).
///
/// A rounded block whose corners are drawn behind its text
/// ([`super::rounded`]) is such a table too, with or without a header: one
/// without borders or fill, its border and padding its cells' margins, so
/// that its text stands where Folio's layout sets it inside the shapes
/// drawn behind it. One that Word breaks across pages itself (#1755) has its
/// background and side borders in the row of its text, half a border inside
/// its box, as Word centres a border on its cell's edge; the padding above
/// and below is low rows that hold its rounded top and bottom.
pub(super) fn framed<'a>(cx: &mut Cx<'a>, block: &'a TextBlock, header: Option<&'a TextBlock>) {
    let index = start(cx);
    let table = FramedTable::of(cx, block, header);
    let look = table.look(cx);
    let head_format = table.head_format(cx);
    let name = super::styles::export_name(cx.props, &block.style)
        .unwrap_or_else(|| block.element.name.to_string());
    let column = cx.width;
    let indent = table.place(cx);
    let width = twips(cx.width).max(20);
    let body_height = table.body_height(cx);
    table.note_tab(cx, index);
    let mut rows = table.rows(cx, head_format, width, body_height);
    cx.width = column;
    let columns = table.close_ends(cx, &mut rows, width, index + 1);
    // Which Word's table style cannot say, its margins being every
    // cell's: the padding split between the header and the body.
    let margins = &table.frame.margins;
    if rows.len() > 1 && (margins.top > 0 || margins.bottom > 0) {
        let id = cx.id(block.span, block.location);
        cx.report_direct("padding", block, DirectReason::NoStyleEquivalent, id);
    }
    cx.tables.drafts[index] = Some(TableDraft {
        element: (block.element.to_string(), cx.id(block.span, block.location)),
        name,
        look,
        indent,
        columns,
        rows,
        end: cx.drafts.len(),
        closing: None,
        place: None,
        keep_next: false,
    });
}

/// A block written as a one-column table ([`framed`]), and what its rows are
/// written from.
struct FramedTable<'a> {
    block: &'a TextBlock,
    header: Option<&'a TextBlock>,
    boxed: BlockBox,
    /// The look of its box, as its table's style gives it.
    frame: CellLook,
    /// The look of its header's cell, within the padding of the box.
    head: CellLook,
    /// Whether shapes behind its text draw its borders and background.
    behind: bool,
    /// Its parts, where Word breaks it across pages itself.
    flowing: Option<Box<super::rounded::Flowing>>,
    /// The background and side borders of the row of its text there.
    filled: CellFormat,
    /// How far inside its box that table stands, at its start and end.
    inside: (u32, u32),
    /// How far from the start of that box its text stands.
    text_at: u32,
}

impl<'a> FramedTable<'a> {
    fn of(cx: &mut Cx<'a>, block: &'a TextBlock, header: Option<&'a TextBlock>) -> Self {
        let props = cx.props;
        let boxed = BlockBox::for_office(&block.style, props, block.span);
        let mut frame = CellLook::of(&boxed);
        // A backdrop of rectangles along the box's edges is the table's
        // borders ([`super::backdrop::edges`]).
        if let Some(edges) = super::backdrop::edges(cx, block) {
            frame.take_edges(edges);
        }
        // Behind its text, its borders and background are shapes, its
        // border's width a margin of its cells.
        let behind = cx.behind.contains(&block.location);
        let flowing = cx.flowing.remove(&block.location);
        let mut filled = CellFormat::default();
        if behind {
            if flowing.is_some() {
                filled.shading = frame.fill.map(Some);
                if frame.left.is_some() || frame.right.is_some() {
                    filled.borders = Some(CellBorders {
                        left: frame.left.map(Some),
                        right: frame.right.map(Some),
                        ..CellBorders::default()
                    });
                }
            }
            frame.drawn_behind(&boxed);
        }
        let mut inside = (0, 0);
        let mut text_at = 0;
        if flowing.is_some() {
            let half = |side: &Option<Stroke>| side.as_ref().map_or(0, |s| twips(s.thickness) / 2);
            inside = (half(&boxed.border.left), half(&boxed.border.right));
            text_at = frame.margins.left;
            frame.margins.left -= inside.0;
            frame.margins.right -= inside.1;
            // Its padding above and below is rows of their own.
            frame.margins.top = 0;
            frame.margins.bottom = 0;
        }
        let mut head = CellLook::default();
        if let Some(header) = header {
            let boxed = BlockBox::for_office(&header.style, props, header.span);
            head = CellLook::of(&boxed);
            // A rounded header's background and border are shapes behind it
            // too, its border's width a margin of its cell.
            if behind && (flowing.is_some() || super::rounded::rounds(&boxed)) {
                head.drawn_behind(&boxed);
            }
        }
        Self {
            block,
            header,
            boxed,
            frame,
            head,
            behind,
            flowing,
            filled,
            inside,
            text_at,
        }
    }

    /// The look its table's style gives.
    fn look(&self, cx: &Cx<'_>) -> Look {
        let frame = &self.frame;
        Look {
            borders: TableBorders {
                top: frame.top,
                left: frame.left,
                bottom: frame.bottom,
                right: frame.right,
                inside_h: None,
                inside_v: None,
            },
            margins: frame.margins,
            fill: None,
            // With a backdrop Word anchors, the background is a shape at the
            // back of the backdrop's group, which Word would draw below the
            // cell's fill ([`super::backdrop`]).
            cell_fill: frame
                .fill
                .filter(|_| !cx.backgrounds.contains(&self.block.location)),
            header_rule: None,
        }
    }

    /// The format of the header's cell: its own borders, background and
    /// padding, which are reported.
    fn head_format(&self, cx: &mut Cx<'a>) -> CellFormat {
        let head = &self.head;
        let mut format = CellFormat::default();
        let mut direct = Vec::new();
        let sides = CellBorders {
            top: head.top.map(Some),
            left: head.left.map(Some),
            bottom: head.bottom.map(Some),
            right: head.right.map(Some),
        };
        if sides != CellBorders::default() {
            format.borders = Some(sides);
            direct.push("border");
        }
        if head.fill.is_some() {
            format.shading = Some(head.fill);
            direct.push("background");
        }
        if head.margins != Margins::default() {
            direct.push("padding");
        }
        if let Some(header) = self.header
            && !direct.is_empty()
        {
            let id = cx.id(header.span, header.location);
            for property in direct {
                cx.report_direct(property, header, DirectReason::NoStyleEquivalent, id);
            }
        }
        // The element's padding is the cells' margins only where it is in
        // Folio's layout: above the header and below the body, not between
        // them, where the style's margins would apply to both cells (#1241).
        // The header's own padding is inside its cell's.
        let (outer, own) = (&self.frame.margins, &head.margins);
        format.margins = Some(Margins {
            top: outer.top + own.top,
            left: outer.left + own.left,
            bottom: own.bottom,
            right: outer.right + own.right,
        });
        format
    }

    /// Makes `cx` as wide as the table, reports what the cells of one that
    /// Word breaks across pages say directly, and returns how far from the
    /// start of its column the table stands.
    fn place(&self, cx: &mut Cx<'a>) -> u32 {
        let (block, inside) = (self.block, self.inside);
        let Some(flowing) = &self.flowing else {
            let (at, beside) = cx.place.edge();
            cx.width = (cx.width - at - beside).max(Abs::pt(1.0));
            return twips(at);
        };
        cx.width = (flowing.width - super::styles::points(inside.0 + inside.1)).max(Abs::pt(1.0));
        let id = cx.id(block.span, block.location);
        for (property, given) in [
            ("border", self.filled.borders.is_some()),
            ("background", self.filled.shading.is_some()),
        ] {
            if given {
                cx.report_direct(property, block, DirectReason::NoStyleEquivalent, id);
            }
        }
        twips(flowing.indent) + inside.0
    }

    /// Whether a page can break its body.
    fn breakable(&self, cx: &Cx<'_>) -> bool {
        let property = cx.props.builtin("breakable");
        !matches!(
            self.block.style.value(cx.props, property),
            Some(Value::Bool(false))
        ) && (!self.boxed.overlay
            || match &self.boxed.rules {
                Some(rules) => rules.breakable || cx.space_breakable(self.block),
                None => cx.space_breakable(self.block),
            })
    }

    /// The height of the body's row in a box taller than its content, which
    /// its `align-content` places (SPEC §7.2, D-1634-2): as tall as the box
    /// below its header.
    fn body_height(&self, cx: &mut Cx<'a>) -> Option<u32> {
        let block = self.block;
        cell_align(cx, block)?;
        let (laid, _) = cx.aligned_box(block)?;
        let header = self
            .header
            .and_then(|_| super::rounded::part_box(laid, block.location))
            .map_or(Abs::zero(), |(at, header, _)| at.y + header.size.height);
        // The rows of its padding are none of its body's.
        let caps = self.flowing.as_deref().map_or(Abs::zero(), |f| {
            // With the lowest one the bottom is anchored in.
            let bottom = match &f.bottom {
                Some(cap) => cap.row + Abs::pt(1.0),
                None => Abs::zero(),
            };
            let top = f.top.as_ref().map_or(Abs::zero(), |cap| cap.row);
            match &f.header {
                Some(head) => head.below - header + bottom,
                None => top + bottom,
            }
        });
        let id = cx.id(block.span, block.location);
        cx.report_direct("align-content", block, DirectReason::NoStyleEquivalent, id);
        Some(twips(laid.size.height - header - caps))
    }

    /// Notes a header that `width` makes narrower than its element: a tab,
    /// whose row in the table at `index` is cut to its width once layout has
    /// set it ([`fit_tabs`]).
    fn note_tab(&self, cx: &mut Cx<'a>, index: usize) {
        let Some(header) = self.header.filter(|_| !self.behind) else {
            return;
        };
        let props = cx.props;
        if matches!(
            header.style.value(props, props.builtin("width")),
            None | Some(Value::Auto)
        ) {
            return;
        }
        let align = super::styles::paragraph_format(props, &header.style).align;
        cx.tabs
            .push((self.block.location, header.location, index, align));
    }

    /// The rows of its header, in a cell of `head_format`, and its body, with
    /// their content written.
    fn rows(
        &self,
        cx: &mut Cx<'a>,
        head_format: CellFormat,
        width: u32,
        body_height: Option<u32>,
    ) -> Vec<RowDraft> {
        let margins = self.frame.margins;
        let breakable = self.breakable(cx);
        let row = |cant_split, min_height, flowing, cell| RowDraft {
            header: false,
            cant_split,
            keep_next: false,
            min_height,
            flowing: self.flowing.is_some().then_some(flowing),
            cells: vec![cell],
        };
        let mut rows = Vec::with_capacity(2);
        let mut edges = CellEdges::Kept;
        if let Some(header) = self.header {
            let sides = head_format.margins.unwrap_or(margins);
            let (content, cell) = self.content(cx, Some(header), sides, edges, body_height);
            // A header's own padding or border below it parts what is inside
            // it from the body.
            if self.head.margins.bottom == 0 && self.head.bottom.is_none() {
                edges = CellEdges::Body(cell);
            }
            let cell = CellDraft::new(width, head_format, content);
            rows.push(row(true, None, Flows::Header, cell));
        }
        // Without a header, its one row is the body, with every margin.
        let sides = Margins {
            top: match self.header {
                Some(_) => 0,
                None => margins.top,
            },
            ..margins
        };
        let (mut content, _) = self.content(cx, None, sides, edges, body_height);
        // A body that hiding left empty is no row: the padding below it is
        // the header's.
        if content.is_empty()
            && let Some(head) = rows.first_mut()
        {
            if let Some(margins) = (head.cells.first_mut()).and_then(|c| c.format.margins.as_mut())
            {
                margins.bottom += self.frame.margins.bottom;
            }
            return rows;
        }
        // Without a header, an empty body is an empty paragraph: a table
        // has a row.
        if content.is_empty() {
            let style = cx.paragraph_style(&self.block.style);
            cx.drafts.push(Draft {
                style,
                format: Default::default(),
                items: Vec::new(),
            });
            content.end = cx.drafts.len();
        }
        let format = CellFormat {
            margins: Some(sides),
            borders: self.filled.borders,
            shading: self.filled.shading,
            align: body_height.and_then(|_| cell_align(cx, self.block)),
        };
        let cell = CellDraft::new(width, format, content);
        rows.push(row(!breakable, body_height, Flows::Text, cell));
        // The header row kept with the body row: Word keeps the header row
        // whole (`cantSplit`) and, with every paragraph in it kept with the
        // next, on the page of the body's first line, so that a page Word
        // fills differently from Folio's layout does not end with a header
        // whose body, and the backdrop slices cut for it, start on the next
        // (#1241).
        if let [head, _] = rows.as_mut_slice() {
            head.keep_next = true;
        }
        rows
    }

    /// Writes the content of the cell of `header`, or else of the body,
    /// inside `margins`, and returns its drafts and the cell's number.
    /// `edges` says what the spaces at its top and foot are.
    fn content(
        &self,
        cx: &mut Cx<'a>,
        header: Option<&'a TextBlock>,
        margins: Margins,
        edges: CellEdges,
        body_height: Option<u32>,
    ) -> (Range<usize>, usize) {
        let block = self.block;
        let start = cx.drafts.len();
        let outer = (cx.width, cx.place);
        cx.width =
            (cx.width - super::styles::points(margins.left + margins.right)).max(Abs::pt(1.0));
        cx.place = Default::default();
        // Nor do the element's and those around it its cells'.
        let around = cx.enter_cell(edges);
        let number = cx.cell.1;
        match header {
            Some(header) => {
                cx.place = super::numbering::Place::cell(cx.props, header);
                cx.block(header);
            }
            None => {
                super::templates::body(cx, block);
                // What content laid over a space leaves of it.
                if self.boxed.overlay && (body_height.is_none() || self.boxed.rules.is_some()) {
                    cx.sized(block, start, true);
                }
            }
        }
        if body_height.is_some() {
            // Layout places the body in all the height below the header, the
            // space after the header's text in it.
            cx.drop_edges(start, header.is_none(), true);
        } else if self.flowing.as_ref().is_some_and(|f| f.header.is_some()) {
            // The low row between the header and the body holds that space.
            cx.drop_edges(start, true, header.is_some());
        }
        cx.leave_cell(around);
        (cx.width, cx.place) = outer;
        (start..cx.drafts.len(), number)
    }

    /// Adds to `rows` of a table `width` wide the low rows that hold the
    /// rounded ends of a block Word breaks across pages, and sets its header
    /// between what its box has beside it ([`strip`]). Its first cell's
    /// content starts at the draft `first`. Returns the table's columns.
    fn close_ends(
        &self,
        cx: &mut Cx<'a>,
        rows: &mut Vec<RowDraft>,
        width: u32,
        first: usize,
    ) -> Vec<u32> {
        let mut columns = vec![width];
        let Some(flowing) = &self.flowing else {
            return columns;
        };
        if let Some(cap) = &flowing.bottom {
            let end = cx.drafts.len();
            // Anchored in a lowest row that goes on with the text's, so that
            // it is on the page of the text's end where the room kept for it
            // is not: it hangs into the page's margin there.
            let mut edge = self.low_row(cap, self.cap(cx, cap), false, width, end);
            edge.min_height = None;
            edge.cells[0].format.borders = self.filled.borders;
            edge.cells[0].format.shading = self.filled.shading;
            rows.push(edge);
            rows.push(self.low_row(cap, None, false, width, end));
        }
        if let Some(head) = &flowing.header {
            if let Some(cap) = &head.lower
                && rows.len() > 1
            {
                let at = rows[0].cells[0].content.end;
                rows.insert(1, self.low_row(cap, self.cap(cx, cap), true, width, at));
            }
            columns = strip(
                &mut rows[0],
                head,
                &self.filled,
                self.header.map(|h| (cx.props, h)),
                (self.inside.0, width),
            );
        }
        if let Some(cap) = &flowing.top {
            rows.insert(0, self.low_row(cap, self.cap(cx, cap), true, width, first));
        }
        let span = u32::try_from(columns.len()).unwrap_or(1);
        for row in rows {
            if let [cell] = row.cells.as_mut_slice() {
                cell.span = span;
            }
        }
        columns
    }

    /// The shapes of an end of its box, anchored in a low row.
    fn cap(
        &self,
        cx: &mut Cx<'a>,
        cap: &super::rounded::Cap,
    ) -> Option<Box<folio_ooxml::docx::drawing::Anchored>> {
        let inset = i64::from(self.text_at) * (folio_ooxml::content::EMU_PER_PT / 20);
        let drawn = super::rounded::cap(cx, self.block, cap, inset);
        if drawn.is_none() {
            cx.warn_once(
                "backdrop-skipped",
                self.block.span,
                "the rounded edge of this element cannot be written to the Word file, so it \
                 is left out",
            );
        }
        drawn.map(Box::new)
    }

    /// The low row of an end of its box, without content, before the draft
    /// `at`.
    fn low_row(
        &self,
        cap: &super::rounded::Cap,
        drawn: Option<Box<folio_ooxml::docx::drawing::Anchored>>,
        keep_next: bool,
        width: u32,
        at: usize,
    ) -> RowDraft {
        let format = CellFormat {
            margins: Some(Margins {
                top: 0,
                bottom: 0,
                ..self.frame.margins
            }),
            ..CellFormat::default()
        };
        RowDraft {
            header: false,
            cant_split: true,
            keep_next,
            min_height: Some(twips(cap.row)),
            flowing: None,
            cells: vec![CellDraft {
                low: true,
                cap: drawn,
                ..CellDraft::new(width, format, at..at)
            }],
        }
    }
}

/// Makes the row of a [`super::rounded::Flowing`] block's header three
/// cells: the header's, with its own background and side borders, between
/// what the block's box, `filled` so, has beside it. A side the header
/// leaves no room at is none, and the block's border the header's cell's.
/// The table is `width` wide and starts `inside` the block's box. Returns
/// its columns.
fn strip(
    row: &mut RowDraft,
    head: &super::rounded::Head,
    filled: &CellFormat,
    header: Option<(&folio_core::style::Properties, &TextBlock)>,
    (inside, width): (u32, u32),
) -> Vec<u32> {
    let Some(mut cell) = row.cells.pop() else {
        return vec![width];
    };
    let look = header.map_or_else(CellLook::default, |(props, header)| {
        CellLook::of(&BlockBox::for_office(&header.style, props, header.span))
    });
    let block = filled.borders.unwrap_or_default();
    // Word centres a border on its cell's edge.
    let half = |line: &Option<Line>| line.as_ref().map_or(0, |l| l.width * 5 / 4);
    let thick = |line: &Option<Line>| line.as_ref().map_or(0, |l| l.width * 5 / 2);
    // No room beside the header but the block's own border.
    let least = |line: Option<Option<Line>>| half(&line.flatten()) + 5;
    let mut start = twips(head.left).saturating_sub(inside) + half(&look.left);
    let mut end = (twips(head.left + head.width).saturating_sub(inside))
        .saturating_sub(half(&look.right))
        .min(width);
    let mut borders = CellBorders {
        left: look.left.map(Some),
        right: look.right.map(Some),
        ..CellBorders::default()
    };
    let mut margins = cell.format.margins.unwrap_or_default();
    margins.top = twips(head.margins.0);
    margins.bottom = twips(head.margins.1);
    // From the cell's edge to the text: the header's border and padding.
    margins.left = look.margins.left + thick(&look.left) - half(&look.left);
    margins.right = look.margins.right + thick(&look.right) - half(&look.right);
    if start <= least(block.left) {
        margins.left += start;
        start = 0;
        borders.left = block.left.flatten().map(Some).or(borders.left);
    }
    if width - end <= least(block.right) {
        margins.right += width - end;
        end = width;
        borders.right = block.right.flatten().map(Some).or(borders.right);
    }
    cell.width = end.saturating_sub(start).max(20);
    cell.format.margins = Some(margins);
    cell.format.borders = (borders != CellBorders::default()).then_some(borders);
    cell.format.shading = look.fill.map(Some).or(filled.shading);
    let beside = |width: u32, borders: CellBorders, at: usize| CellDraft {
        span: 1,
        merge: RowMerge::None,
        width,
        format: CellFormat {
            borders: (borders != CellBorders::default()).then_some(borders),
            shading: filled.shading,
            margins: Some(Margins::default()),
            ..CellFormat::default()
        },
        content: at..at,
        low: true,
        first: None,
        cap: None,
    };
    let (first, last) = (cell.content.start, cell.content.end);
    if start > 0 {
        let borders = CellBorders {
            left: block.left,
            ..CellBorders::default()
        };
        row.cells.push(beside(start, borders, first));
    }
    row.cells.push(cell);
    if end < width {
        // The header's border as well: Word starts the background of a cell
        // at the middle of a border only its neighbour names, and ends it as
        // much before its own right border.
        let borders = CellBorders {
            left: look.right.map(Some),
            right: block.right,
            ..CellBorders::default()
        };
        row.cells.push(beside(width - end, borders, last));
    }
    row.cells.iter().map(|cell| cell.width).collect()
}

/// The most paragraphs a text starts with that are kept with the next in a
/// row of their own: a heading or two and a line below them.
const MOST_KEPT: usize = 3;

/// Parts the row of a text whose background Word draws across pages: the
/// paragraphs it starts with that are kept with the next, such as a heading,
/// are a row of their own. Word keeps a row whose first paragraph is kept
/// with the next whole on the page of the row after it, which a text of
/// several pages cannot be.
fn part_flowing(rows: &mut Vec<Row>, mut row: Row, styles: &[ParagraphStyle]) {
    use super::body::in_effect;
    // A row kept whole is kept as it is.
    let ([cell], false) = (row.cells.as_mut_slice(), row.cant_split) else {
        rows.push(row);
        return;
    };
    let kept = |block: &Block| match block {
        Block::Paragraph(p) => in_effect(p, styles, |f| f.keep_next) == Some(true),
        _ => false,
    };
    let content = &mut cell.content;
    let first = content.iter().take_while(|block| kept(block)).count();
    // A long run, or a text that is kept with what follows it as a whole, is
    // no heading: Word breaks it where the page ends.
    let runs_in = first
        .checked_sub(1)
        .is_some_and(|last| matches!(&content[last], Block::Paragraph(p) if p.run_in));
    if first == content.len() || first > MOST_KEPT || runs_in {
        if let Some(Block::Paragraph(first)) = content.first_mut() {
            first.format.keep_next = Some(false);
        }
        rows.push(row);
        return;
    }
    let rest = content.split_off(first);
    let mut lead = std::mem::replace(content, rest);
    // The spaces where they part: Word sets the larger of the two between
    // paragraphs, but both between cells.
    if let (Some(Block::Paragraph(above)), Some(Block::Paragraph(below))) =
        (lead.last_mut(), content.first_mut())
    {
        let after = in_effect(above, styles, |f| f.space_after).unwrap_or(0);
        let before = in_effect(below, styles, |f| f.space_before).unwrap_or(0);
        above.format.space_after = Some(after.max(before));
        below.format.space_before = Some(0);
    }
    if !lead.is_empty() {
        rows.push(Row {
            header: false,
            cant_split: true,
            min_height: None,
            cells: vec![Cell {
                content: lead,
                ..cell.clone()
            }],
        });
    }
    rows.push(row);
}
