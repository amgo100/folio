//! The tables of an easy-to-edit document: a grid as a Word table whose
//! look is its style's, and a template's grid that only sets a number
//! beside its text as the numbered text it is.

use std::collections::HashSet;
use std::ops::Range;

use folio_component::{Abs, Value};
use folio_core::layout::{BlockBox, Place, parse_tracks};
use folio_core::text::{TableRole, TextBlock, TextFlow};
use folio_ooxml::docx::tables::{
    Cell, CellBorders, CellFormat, Margins, Row, RowMerge, Table, TableBorders, TableWidth,
};
use folio_ooxml::docx::{Block, ParagraphFormat};
use folio_ooxml::report::DirectReason;

use super::super::styles::{self, CellEdges, twips};
use super::super::tables::{self, CellLook, Look};
use super::super::{Cx, numbering};
use super::{Kind, close, leave_story, open, state, story, text};

/// A table, its cells' content the drafts after its mark.
#[derive(Debug)]
pub(super) struct Grid {
    /// The name of its style.
    pub(super) name: String,
    pub(super) look: Look,
    columns: Vec<u32>,
    width: TableWidth,
    centered: bool,
    indent: u32,
    /// Whether it is a piece of its element's template, which one of the
    /// next such element goes on.
    joins: bool,
    /// Whether a framing table's one row is kept on one page.
    pub(super) whole: bool,
    /// What of it is kept with what follows it.
    pub(super) kept: Kept,
    rows: Vec<GridRow>,
}

/// What of a table is kept with what follows it, by the paragraphs of its
/// rows, as Word keeps a row with the next where they are kept so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kept {
    Nothing,
    /// Its last row, of a table too long to keep on one page.
    End,
    All,
}

#[derive(Debug)]
struct GridRow {
    header: bool,
    cant_split: bool,
    cells: Vec<GridCell>,
}

#[derive(Debug)]
struct GridCell {
    span: u32,
    merge: RowMerge,
    width: u32,
    format: CellFormat,
    content: Range<usize>,
}

impl Grid {
    fn empty(name: String) -> Self {
        Self {
            name,
            look: Look {
                borders: TableBorders::default(),
                margins: Default::default(),
                fill: None,
                cell_fill: None,
                header_rule: None,
            },
            columns: Vec::new(),
            width: TableWidth::Auto,
            centered: false,
            indent: 0,
            joins: false,
            whole: false,
            kept: Kept::Nothing,
            rows: Vec::new(),
        }
    }

    /// The table of one cell that frames a block, as wide as its text.
    pub(super) fn callout(name: String, boxed: &BlockBox, width: u32, indent: u32) -> Self {
        let look = CellLook::of(boxed);
        Self {
            look: Look {
                borders: TableBorders {
                    top: look.top,
                    left: look.left,
                    bottom: look.bottom,
                    right: look.right,
                    ..TableBorders::default()
                },
                margins: look.margins,
                fill: None,
                cell_fill: look.fill,
                header_rule: None,
            },
            columns: vec![width.max(20)],
            width: match indent {
                0 => TableWidth::Full,
                _ => TableWidth::Columns,
            },
            indent,
            ..Self::empty(name)
        }
    }

    /// Whether it goes on from the table `above` it, in the style `style`.
    pub(super) fn continues(&self, above: &Table, style: &str) -> bool {
        above.style == style
            && above.indent == self.indent
            && above.width == self.width
            && above.centered == self.centered
            && above.columns == self.columns
            && self.joins
            && !self.rows.iter().any(|row| row.header)
    }

    /// Gives a framing table its one cell.
    pub(super) fn one_cell(&mut self, content: Range<usize>, title: Option<usize>) {
        let width = self.columns[0];
        let row = |content, format, cant_split| GridRow {
            header: false,
            cant_split,
            cells: vec![GridCell {
                span: 1,
                merge: RowMerge::None,
                width,
                format,
                content,
            }],
        };
        let title = title.filter(|end| content.start < *end && *end < content.end);
        self.rows = match title {
            None => vec![row(content, CellFormat::default(), self.whole)],
            Some(end) => {
                // The two are one box, with no padding between them.
                let (mut above, mut below) = (CellFormat::default(), CellFormat::default());
                above.margins = Some(Margins {
                    bottom: 0,
                    ..self.look.margins
                });
                below.margins = Some(Margins {
                    top: 0,
                    ..self.look.margins
                });
                vec![
                    row(content.start..end, above, true),
                    row(end..content.end, below, false),
                ]
            }
        };
    }

    /// The Word table, in the style `style`, with the blocks `write` gives
    /// for each cell's drafts.
    pub(super) fn table(
        self,
        style: String,
        mut write: impl FnMut(Range<usize>) -> Vec<Block>,
    ) -> Table {
        let cell = |cell: GridCell, write: &mut dyn FnMut(Range<usize>) -> Vec<Block>| Cell {
            span: cell.span,
            merge: cell.merge,
            width: cell.width,
            format: cell.format,
            content: write(cell.content),
        };
        let rows = (self.rows.into_iter())
            .map(|row| Row {
                header: row.header,
                cant_split: row.cant_split,
                min_height: None,
                cells: (row.cells.into_iter())
                    .map(|c| cell(c, &mut write))
                    .collect(),
            })
            .collect();
        Table {
            style,
            indent: self.indent,
            width: self.width,
            centered: self.centered,
            columns: self.columns,
            rows,
        }
    }
}

/// Gives a framing table its one cell.
pub(super) fn one_cell(cx: &mut Cx<'_>, index: usize, content: Range<usize>, title: Option<usize>) {
    if let Kind::Table(grid) = &mut state(cx).containers[index].kind {
        grid.one_cell(content, title);
    }
}

/// Writes the grid a template makes to set its element's number beside its
/// text as that text, numbered. `false` for any other grid.
pub(super) fn beside_number<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) -> bool {
    let layout = tables::layout(cx, block);
    let [TextFlow::Block(first), TextFlow::Block(rest)] = block.children.as_slice() else {
        return false;
    };
    if layout.rows > 1 || layout.columns.len() != 2 {
        return false;
    }
    // A look of the grid's or its cells' own takes a table.
    let drawn = |b: &TextBlock| {
        let boxed = BlockBox::for_office(&b.style, cx.props, b.span);
        boxed.background.is_some() || boxed.border != Default::default()
    };
    if drawn(block) || drawn(first) || drawn(rest) {
        return false;
    }
    // The number alone.
    let mut inner: &'a TextBlock = first;
    let index = loop {
        match inner.children.as_slice() {
            [TextFlow::Block(block)] => inner = block,
            [TextFlow::Paragraph(index)] => break *index,
            _ => return false,
        }
    };
    let paragraph = &cx.collected.paragraphs[index];
    let Some(shown) = folio_core::pipeline::resolution(cx.db, cx.build)
        .and_then(|r| r.number(folio_core::resolve::Target::element(paragraph.location)))
        .and_then(|n| n.number.clone())
    else {
        return false;
    };
    if paragraph.paragraph.text.as_str() != shown.as_str() {
        return false;
    }
    let owner = (cx.enclosing.iter().rev())
        .find(|b| b.part.is_none() && b.location == paragraph.location)
        .copied();
    let Some(of) = owner else {
        return false;
    };
    text::flush_number(cx);
    let gutter = twips(layout.columns[0]) as i32;
    let left = cx.place.text().0 + gutter;
    state(cx).indent = Some((left, gutter));
    let mut format = ParagraphFormat::default();
    let start = numbering::start(cx, paragraph, &mut format, false);
    state(cx).indent = None;
    let shown = match format.numbering.filter(|_| start.numbered) {
        Some(reference) => text::Shown::Item(reference),
        None => text::Shown::Text(shown.to_string()),
    };
    state(cx).number = Some(text::Number { of, shown, gutter });
    let place = cx.place;
    cx.place.shift(gutter);
    let width = cx.width;
    cx.width = (width - layout.columns[0]).max(Abs::pt(1.0));
    cx.enclosing.push(rest);
    super::content(cx, rest);
    cx.enclosing.pop();
    text::flush_number(cx);
    (cx.place, cx.width) = (place, width);
    true
}

/// Writes a layout grid that sets nothing side by side as its cells one
/// below another, each with a look of its own as any block with a frame
/// (D-2201-1). `false` for any other grid, and for one that is a box
/// around its cells.
pub(super) fn one_column<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) -> bool {
    if !matches!(block.table, Some(TableRole::Grid { layout: true, .. })) {
        return false;
    }
    let layout = tables::layout(cx, block);
    let mut rows = HashSet::new();
    let alone = layout.places.iter().all(|place| {
        let own = place.row..place.row + place.rowspan.max(1);
        own.into_iter().all(|row| rows.insert(row))
    });
    let own = BlockBox::for_office(&block.style, cx.props, block.span);
    let border = &own.border;
    if !alone || own.background.is_some() || border.left.is_some() || border.right.is_some() {
        return false;
    }
    if border.top.is_some() || border.bottom.is_some() {
        super::omit(cx, block, "border");
    }
    // In the order the rows stand, which cells placed by hand may not be
    // written in.
    let mut cells: Vec<_> = block.children.iter().zip(&layout.places).collect();
    cells.sort_by_key(|(_, place)| place.row);
    for (child, _) in cells {
        let cell = match child {
            TextFlow::Paragraph(index) => {
                text(cx, *index);
                continue;
            }
            TextFlow::Block(cell) => cell,
        };
        let look = super::drawn_box(cx, cell);
        if !matches!(cell.table, Some(TableRole::Cell(_)))
            || look.background.is_some()
            || look.border != Default::default()
        {
            state(cx).loose.insert(cell.location);
            super::block(cx, cell);
            continue;
        }
        // Without a frame its padding is no indent of the text.
        cx.enclosing.push(cell);
        super::content(cx, cell);
        cx.enclosing.pop();
    }
    true
}

/// Writes a grid as a table.
pub(super) fn grid<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    let layout = tables::layout(cx, block);
    let props = cx.props;
    let value = |name: &str| block.style.value(props, props.builtin(name));
    let rows = layout.rows.max(1);
    let columns = layout.columns.len().max(1);

    // The cells: each child of the grid at its place, unless another is
    // there already, which a Word table cannot hold.
    let mut owner: Vec<Vec<Option<usize>>> = vec![vec![None; columns]; rows];
    let mut cells: Vec<(&'a TextFlow, Place, CellLook)> = Vec::new();
    for (child, place) in block.children.iter().zip(&layout.places) {
        if place.row >= rows || place.column >= columns {
            continue;
        }
        let place = Place {
            rowspan: place.rowspan.min(rows - place.row).max(1),
            colspan: place.colspan.min(columns - place.column).max(1),
            ..*place
        };
        let slots = || {
            (place.row..place.row + place.rowspan).flat_map(move |r| {
                (place.column..place.column + place.colspan).map(move |c| (r, c))
            })
        };
        if slots().any(|(r, c)| owner[r][c].is_some()) {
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
        for (r, c) in slots() {
            owner[r][c] = Some(cells.len());
        }
        let look = match child {
            TextFlow::Block(cell) if matches!(cell.table, Some(TableRole::Cell(_))) => {
                CellLook::of(&BlockBox::for_office(&cell.style, props, cell.span))
            }
            _ => CellLook::default(),
        };
        cells.push((child, place, look));
    }

    // The look most cells share is the style's.
    let mut counts: Vec<(&CellLook, usize)> = Vec::new();
    for (_, _, look) in &cells {
        match counts.iter_mut().find(|(l, _)| *l == look) {
            Some((_, n)) => *n += 1,
            None => counts.push((look, 1)),
        }
    }
    let most = counts.iter().map(|(_, n)| *n).max().unwrap_or(0);
    let common = (counts.iter().find(|(_, n)| *n == most))
        .map(|(look, _)| (*look).clone())
        .unwrap_or_default();
    let outer = CellLook::of(&BlockBox::for_office(&block.style, props, block.span));
    let header_rows = layout.header_rows.min(rows);
    let header_rule = value("header-rule").and_then(tables::rule);
    let look = Look {
        borders: TableBorders {
            top: outer.top.or(common.top),
            left: outer.left.or(common.left),
            bottom: outer.bottom.or(common.bottom),
            right: outer.right.or(common.right),
            inside_h: common.bottom.or(common.top),
            inside_v: common.right.or(common.left),
        },
        margins: common.margins,
        fill: outer.fill,
        cell_fill: common.fill,
        header_rule: header_rule.filter(|_| header_rows <= 1),
    };
    let core = block.element.namespace.is_none() && block.element.name.as_str() == "grid";
    let name = styles::export_name(props, &block.style).unwrap_or_else(|| match core {
        true => "Table".into(),
        false => text::title(&block.element),
    });

    let declared = value("column-tracks")
        .filter(|v| !matches!(v, Value::Auto))
        .and_then(|v| parse_tracks(v, Abs::pt(11.0), Abs::pt(1000.0)))
        .is_some_and(|_| any_width(value("column-tracks")));
    let (at, _) = cx.place.edge();
    let mut lengths: Vec<Abs> = (layout.columns.iter())
        .map(|w| (*w).max(Abs::pt(1.0)))
        .collect();
    lengths.resize(columns, Abs::pt(1.0));
    let widths: Vec<u32> = lengths.iter().map(|w| twips(*w).max(20)).collect();
    let centered = layout.dx > Abs::pt(1.0);
    let breakable = matches!(value("row-breakable"), Some(Value::Bool(true)));

    let base = state(cx).base.min(cx.enclosing.len());
    let last = text::edge(block, true);
    let kept = match text::keeps(cx, &cx.enclosing[base..], last) && super::in_body(cx) {
        false => Kept::Nothing,
        true => match super::page_share(cx, block.location) {
            Some(share) if share > super::MOST_WHOLE => Kept::End,
            _ => Kept::All,
        },
    };
    let empty = Grid::empty(name.clone());
    let (index, _) = open(cx, block, Kind::Table(empty), (Abs::zero(), Abs::zero()));
    let mut rows_out = Vec::with_capacity(rows);
    for (r, owners) in owner.iter().enumerate() {
        let mut row = GridRow {
            header: r < header_rows,
            cant_split: !breakable,
            cells: Vec::new(),
        };
        // The rule below the last of several header rows.
        let ruled = header_rule.filter(|_| header_rows > 1 && r + 1 == header_rows);
        let rule = |format: &mut CellFormat| {
            if let Some(rule) = ruled {
                let borders = format.borders.get_or_insert_default();
                borders.bottom = Some(Some(rule));
            }
        };
        let mut c = 0;
        while c < columns {
            let here = cx.drafts.len()..cx.drafts.len();
            let Some(k) = owners[c] else {
                let mut format = CellFormat::default();
                rule(&mut format);
                row.cells.push(GridCell {
                    span: 1,
                    merge: RowMerge::None,
                    width: widths[c],
                    format,
                    content: here,
                });
                c += 1;
                continue;
            };
            let (child, place, look) = &cells[k];
            let (child, span) = (*child, place.colspan);
            let mut format = CellFormat::default();
            let own = |own, shared| (own != shared).then_some(own);
            let borders = CellBorders {
                top: own(look.top, common.top),
                left: own(look.left, common.left),
                bottom: own(look.bottom, common.bottom),
                right: own(look.right, common.right),
            };
            let mut direct = Vec::new();
            if borders != CellBorders::default() {
                format.borders = Some(borders);
                direct.push("border");
            }
            if look.fill != common.fill {
                format.shading = Some(look.fill);
                direct.push("background");
            }
            if look.margins != common.margins {
                format.margins = Some(look.margins);
                direct.push("padding");
            }
            rule(&mut format);
            if let TextFlow::Block(cell) = child {
                format.align = tables::cell_align(cx, cell);
            }
            let merge = match (place.row < r, place.rowspan > 1) {
                (true, _) => RowMerge::Continue,
                (false, true) => RowMerge::Restart,
                (false, false) => RowMerge::None,
            };
            let width: u32 = widths[c..c + span].iter().sum();
            let content = match merge {
                RowMerge::Continue => here,
                _ => {
                    let sides = look.margins.left + look.margins.right;
                    let length: Abs = (lengths[c..c + span].iter())
                        .fold(Abs::zero(), |sum, length| sum + *length);
                    let inside = (length - styles::points(sides)).max(Abs::pt(1.0));
                    if let TextFlow::Block(cell) = child {
                        let id = cx.id(cell.span, cell.location);
                        for property in direct {
                            cx.report_direct(property, cell, DirectReason::NoStyleEquivalent, id);
                        }
                    }
                    cell(cx, child, inside, r < header_rows)
                }
            };
            row.cells.push(GridCell {
                span: span as u32,
                merge,
                width,
                format,
                content,
            });
            c += span;
        }
        rows_out.push(row);
    }
    close(cx, index);
    state(cx).containers[index].kind = Kind::Table(Grid {
        name,
        look,
        columns: widths,
        width: match declared {
            true => TableWidth::Columns,
            false => TableWidth::Auto,
        },
        centered,
        indent: if centered { 0 } else { twips(at) },
        joins: block.part.is_some(),
        whole: false,
        kept,
        rows: rows_out,
    });
}

/// Whether `column-tracks` gives any track a width of its own.
fn any_width(tracks: Option<&Value>) -> bool {
    match tracks {
        Some(Value::Array(tracks)) => tracks.iter().any(|t| any_width(Some(t))),
        None | Some(Value::Auto | Value::Int(_) | Value::None) => false,
        Some(Value::Keyword(word)) => word.as_str() != "auto",
        Some(_) => true,
    }
}

/// Writes the content of a cell, `width` wide.
fn cell<'a>(cx: &mut Cx<'a>, child: &'a TextFlow, width: Abs, header: bool) -> Range<usize> {
    let story = story(cx, Some(header));
    let start = cx.drafts.len();
    let outer = std::mem::replace(&mut cx.width, width);
    let place = std::mem::take(&mut cx.place);
    let around = cx.enter_cell(CellEdges::Dropped);
    match child {
        TextFlow::Block(cell) => {
            if matches!(cell.table, Some(TableRole::Cell(_))) {
                cx.place = numbering::Place::cell(cx.props, cell);
            }
            cx.block(cell);
        }
        TextFlow::Paragraph(index) => cx.text(*index),
    }
    text::flush_number(cx);
    cx.leave_cell(around);
    (cx.place, cx.width) = (place, outer);
    leave_story(cx, story);
    start..cx.drafts.len()
}
