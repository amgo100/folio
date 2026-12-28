//! Sharing a table's width among its columns (SPEC §11.5, D-2228-1): a table
//! may stand in a narrower place than it has in Folio's layout, such as beside
//! a picture, where its columns can't all give way alike.

use folio_component::{Abs, Location};
use folio_core::layout::{Grow, Piece};
use folio_ooxml::deck::Bullet;

use super::arrange::GAP;
use super::*;
use crate::office_shapes::{formula_wants, line_wants};
use crate::pptx::grid::TableCells;

/// The margin PowerPoint keeps at each side of a cell's text, and that above
/// and below it, where the cell sets none.
const SIDE: i64 = 91_440;
const HEAD: i64 = 45_720;

/// The words of the paragraphs of blocks in tables, without the markers that
/// hang before them.
pub(super) type Words = HashMap<Location, Vec<Vec<Piece>>>;

/// The words of the paragraphs of blocks `at` in a pass's `lines` of
/// `text`.
pub(super) fn words(
    cx: &Cx<'_>,
    at: &HashSet<Location>,
    (lines, text): (&folio_core::layout::Lines, &folio_core::text::Text),
) -> Words {
    let of = |at: &Location| {
        let children = cx.blocks.get(at)?.children.iter();
        let own = children.filter_map(|child| match child {
            TextFlow::Paragraph(index) => text.paragraphs.get(*index),
            TextFlow::Block(_) => None,
        });
        let own = own.map(|paragraph| {
            let fonts = cx.render.exporter.fonts;
            let mut input = folio_core::layout::input(paragraph, cx.props, fonts);
            input.objects = lines.maths.metrics(&paragraph.objects);
            let gutter = input.style.hang.map_or(0.0, |hang| hang.gutter.to_pt());
            let mut pieces = folio_core::layout::pieces(&input);
            if let Some(first) = pieces.first_mut() {
                first.width = (first.width - gutter).max(0.0);
            }
            pieces
        });
        Some((*at, own.collect()))
    };
    at.iter().filter_map(of).collect()
}

/// A table, and what its text needs of its columns.
#[derive(Clone)]
pub(super) struct Sized {
    pub shape: Shape,
    pub align: Align,
    /// Whether each of its columns is as wide as its content.
    fitted: Vec<bool>,
    cells: Vec<CellText>,
}

/// The text of a cell.
#[derive(Clone)]
struct CellText {
    row: usize,
    column: usize,
    span: usize,
    /// How many rows it spans.
    rows: usize,
    /// The margins beside it and those above and below it, together.
    sides: i64,
    heads: i64,
    paragraphs: Vec<ParagraphText>,
}

#[derive(Clone)]
struct ParagraphText {
    /// Its words as wide as PowerPoint sets them, in EMU.
    pieces: Vec<Piece>,
    /// Its widest word and its widest line, with the room that PowerPoint
    /// needs beside them.
    word: i64,
    line: i64,
    /// How far in it stands.
    indent: i64,
    /// How far apart its lines are, and the space above it.
    pitch: i64,
    space: i64,
}

impl CellText {
    /// The least width of its place that breaks no word, or with `whole` no
    /// line.
    fn least(&self, whole: bool) -> i64 {
        let of = |p: &ParagraphText| p.indent + if whole { p.line } else { p.word };
        match self.paragraphs.iter().map(of).max() {
            Some(text) => text + self.sides,
            None => 0,
        }
    }

    /// About how tall it is in a place `width` wide, its text at `scale`.
    fn height(&self, width: i64, scale: f64) -> i64 {
        let of = |p: &ParagraphText| {
            let room = (width - self.sides - p.indent).max(1) as f64;
            let lines = lines(&p.pieces, scale, room) as f64;
            (lines * p.pitch as f64 * scale) as i64 + p.space
        };
        self.heads + self.paragraphs.iter().map(of).sum::<i64>()
    }
}

/// The width of the widest line of a text, broken only where it must be.
fn widest(pieces: &[Piece]) -> f64 {
    let (mut most, mut at) = (0.0_f64, 0.0);
    for piece in pieces {
        most = most.max(at + piece.width);
        at = match piece.ends {
            true => 0.0,
            false => at + piece.width + piece.gap,
        };
    }
    most
}

/// How many lines a text at `scale` takes in the `room`.
fn lines(pieces: &[Piece], scale: f64, room: f64) -> usize {
    let mut lines = 0;
    let mut at: Option<f64> = None;
    for piece in pieces {
        let end = at.map(|at| at + piece.width * scale);
        let end = end.filter(|end| *end <= room).unwrap_or_else(|| {
            lines += 1;
            piece.width * scale
        });
        at = (!piece.ends).then_some(end + piece.gap * scale);
    }
    lines.max(1)
}

/// The columns of a table in a width, and the scale of its text there.
pub(super) struct Shared {
    pub columns: Vec<i64>,
    pub scale: f64,
}

impl Sized {
    /// `cells` are those of the table `shape`, before its columns are sized.
    pub(super) fn new(cx: &Cx<'_>, shape: Shape, align: Align, at: Location) -> Self {
        let count = match &shape {
            Shape::Table { table, .. } => table.columns.len(),
            _ => 0,
        };
        let tracks = cx.blocks.get(&at).and_then(|block| {
            let tracks = block
                .style
                .value(cx.props, cx.props.builtin("column-tracks"));
            folio_core::layout::parse_tracks(tracks?, Abs::pt(11.0), Abs::pt(1000.0))
        });
        let tracks = tracks.unwrap_or_default();
        let fitted = |n: usize| (tracks.get(n)).is_none_or(|track| track.max == Grow::Auto);
        Self {
            shape,
            align,
            fitted: (0..count).map(fitted).collect(),
            cells: Vec::new(),
        }
    }

    /// Notes what the text of its cells needs, whose blocks `owners` gives
    /// by row and column.
    pub(super) fn measure(&mut self, cx: &Cx<'_>, owners: &Owners, words: &Words) {
        let Shape::Table { table, .. } = &self.shape else {
            return;
        };
        let mut cells = Vec::new();
        for (row, column, owners) in owners {
            let cell = table.rows.get(*row).and_then(|(_, r)| r.get(*column));
            let Some(TableCell::Cell {
                body,
                colspan,
                rowspan,
                top,
                bottom,
                left,
                right,
                ..
            }) = cell
            else {
                continue;
            };
            let heading = table.header && *row == 0;
            let paragraphs = body.paragraphs.iter().zip(owners).enumerate();
            let paragraphs = paragraphs.filter_map(|(n, (paragraph, owner))| {
                let all = words.get(owner)?;
                // The one of its block that it is, unless some are left out.
                let same = |owners: &[Location]| owners.iter().filter(|o| *o == owner).count();
                let own = all.get(same(&owners[..n]));
                let own = own.filter(|_| all.len() == same(owners));
                let most = || all.iter().max_by(|a, b| widest(a).total_cmp(&widest(b)));
                let own = own.or_else(most)?;
                let word = all.iter().flatten().map(|piece| piece.width);
                let word = word.fold(0.0, f64::max);
                // The table's style sets its header row bold.
                let wants = |text: Abs| match heading || !paragraph.math.is_empty() {
                    true => formula_wants(text),
                    false => line_wants(text),
                };
                let whole = |text: f64| emu(Abs::pt(text) + wants(Abs::pt(text)));
                // As much wider for each word, without the room of a line.
                let more = (wants(Abs::pt(100.0)) - wants(Abs::zero())).to_pt() / 100.0;
                let times = (1.0 + more) * EMU_PER_PT;
                let pieces = own.iter().map(|piece| Piece {
                    width: piece.width * times,
                    gap: piece.gap * times,
                    ends: piece.ends,
                });
                let marked = paragraph.bullet != Bullet::None;
                let indent = match (paragraph.hang, marked || paragraph.level > 0) {
                    (Some((start, _)), _) => start,
                    (None, true) => list_indent(paragraph.level.min(8)),
                    (None, false) => 0,
                };
                let pitch = cx.blocks.get(owner).map_or(0, |block| {
                    let size = run_style(cx.props, &block.style).size.unwrap_or(1_800);
                    let percent = f64::from(paragraph.line_percent.unwrap_or(SINGLE)) / 100_000.0;
                    (f64::from(size) / 100.0 * 1.2 * percent * EMU_PER_PT) as i64
                });
                Some(ParagraphText {
                    pieces: pieces.collect(),
                    word: whole(word),
                    line: whole(widest(own)),
                    indent: indent + paragraph.inset.0.max(0) + paragraph.inset.1.max(0),
                    pitch,
                    space: (f64::from(paragraph.own_space.unwrap_or(0)) / 100.0 * EMU_PER_PT)
                        as i64,
                })
            });
            cells.push(CellText {
                row: *row,
                column: *column,
                span: *colspan as usize,
                rows: *rowspan as usize,
                sides: left.unwrap_or(SIDE) + right.unwrap_or(SIDE),
                heads: top.unwrap_or(HEAD) + bottom.unwrap_or(HEAD),
                paragraphs: paragraphs.collect(),
            });
        }
        self.cells = cells;
    }

    fn table(&self) -> Option<&Table> {
        match &self.shape {
            Shape::Table { table, .. } => Some(table),
            _ => None,
        }
    }

    /// The least width of each column that breaks no word, or, of the
    /// columns that `whole` tells, no line.
    fn least(&self, whole: impl Fn(usize) -> bool) -> Vec<i64> {
        let mut out = vec![0; self.fitted.len()];
        for cell in self.cells.iter().filter(|cell| cell.span == 1) {
            if let Some(own) = out.get_mut(cell.column) {
                *own = cell.least(whole(cell.column)).max(*own);
            }
        }
        // What cells over several columns lack beyond that is all of theirs.
        for cell in self.cells.iter().filter(|cell| cell.span > 1) {
            let end = (cell.column + cell.span).min(out.len());
            let lacks = cell.least(false) - out[cell.column.min(end)..end].iter().sum::<i64>();
            for own in &mut out[cell.column.min(end)..end] {
                *own += lacks.max(0) / cell.span as i64;
            }
        }
        out
    }

    /// How wide the table is where it has `room`: as in layout, or as much
    /// wider as its text needs in PowerPoint.
    pub(super) fn width(&self, room: i64) -> i64 {
        let needs: i64 = self.least(|n| self.fitted[n]).iter().sum();
        native::frame_of(&self.shape).width.max(needs).min(room)
    }

    /// Shares `width` among the columns, in layout's proportions but for
    /// what their text needs: a column as wide as its content keeps its lines
    /// whole, and none breaks a word while another has room to spare. Where
    /// the words alone need more, the text is smaller.
    pub(super) fn shared(&self, width: i64) -> Shared {
        let Some(table) = self.table() else {
            return Shared {
                columns: Vec::new(),
                scale: 1.0,
            };
        };
        let whole: i64 = table.columns.iter().sum();
        let across = width as f64 / whole.max(1) as f64;
        let laid = table.columns.iter().map(|own| *own as f64 * across);
        let laid: Vec<f64> = laid.collect();
        let words = self.least(|_| false);
        let lines = self.least(|_| true);
        let sum = |of: &[i64]| of.iter().sum::<i64>();
        if sum(&words) > width {
            let sides = |n: usize| {
                let own = self.cells.iter().filter(|c| c.column == n && c.span == 1);
                own.map(|c| c.sides).max().unwrap_or(0).min(words[n])
            };
            let sides: Vec<i64> = (0..words.len()).map(sides).collect();
            let text = (sum(&words) - sum(&sides)).max(1) as f64;
            let scale = (width - sum(&sides)) as f64 / text;
            let scale = scale.clamp(LEAST_TEXT, 1.0);
            let own = words.iter().zip(&sides);
            let own = own.map(|(w, s)| *s as f64 + (w - s) as f64 * scale);
            let own: Vec<f64> = own.collect();
            let times = width as f64 / own.iter().sum::<f64>().max(1.0);
            let own: Vec<f64> = own.into_iter().map(|w| w * times).collect();
            return Shared {
                columns: rounded(&own, width),
                scale,
            };
        }
        // Lines that just fit stay whole too.
        let keeps = |n: usize| self.fitted[n] || lines[n] as f64 <= laid[n] + GAP as f64;
        let least = |keeps: &dyn Fn(usize) -> bool| -> Option<Vec<i64>> {
            let own = |n: usize| match keeps(n) {
                true => lines[n].max(words[n]),
                false => words[n],
            };
            let own: Vec<i64> = (0..words.len()).map(own).collect();
            (sum(&own) <= width).then_some(own)
        };
        let least = least(&keeps).or_else(|| least(&|n| self.fitted[n]));
        let columns = if let Some(least) = least {
            at_least(&laid, &least, width)
        } else {
            // Each has its words, and a like part of what more it had.
            let most = |n: usize| (lines[n].min(table.columns[n])).max(words[n]);
            let more: Vec<i64> = (0..words.len()).map(|n| most(n) - words[n]).collect();
            let part = (width - sum(&words)) as f64 / sum(&more).max(1) as f64;
            let own = words.iter().zip(&more);
            own.map(|(w, more)| *w as f64 + *more as f64 * part)
                .collect()
        };
        Shared {
            columns: rounded(&columns, width),
            scale: 1.0,
        }
    }

    /// The heights of its rows with `shared` columns: at least layout's.
    pub(super) fn heights(&self, shared: &Shared) -> Vec<i64> {
        let rows = self.table().into_iter().flat_map(|table| &table.rows);
        let mut out: Vec<i64> = rows.map(|(height, _)| *height).collect();
        let mut cells: Vec<&CellText> = self.cells.iter().collect();
        cells.sort_by_key(|cell| cell.rows);
        for cell in cells {
            let columns = shared.columns.iter().skip(cell.column).take(cell.span);
            let need = cell.height(columns.sum(), shared.scale);
            let mut own = out.iter_mut().skip(cell.row).take(cell.rows);
            // What the rows it spans lack is their last one's.
            let mut last = own.next();
            let mut have = last.as_ref().map_or(0, |row| **row);
            for row in own {
                have += *row;
                last = Some(row);
            }
            if let Some(last) = last {
                *last += (need - have).max(0);
            }
        }
        out
    }
}

/// The blocks of the paragraphs of a table's cells, by row and column.
pub(super) type Owners = Vec<(usize, usize, Vec<Location>)>;

/// Those of `cells`.
pub(super) fn owners(cells: &TableCells) -> Owners {
    let own = cells.places.iter();
    own.map(|place| (place.row, place.col, place.owners.clone()))
        .collect()
}

/// `width` in the proportions `of`, none less than its `least`, which
/// together are no more than that.
fn at_least(of: &[f64], least: &[i64], width: i64) -> Vec<f64> {
    let mut held = vec![false; of.len()];
    loop {
        let own = |of: &dyn Fn(usize) -> f64, held: &[bool], which: bool| -> f64 {
            let own = (0..held.len()).filter(|n| held[*n] == which);
            own.map(of).sum()
        };
        let room = width as f64 - own(&|n| least[n] as f64, &held, true);
        let times = room / own(&|n| of[n], &held, false).max(1.0);
        let short = |n: &usize| !held[*n] && of[*n] * times < least[*n] as f64;
        let more: Vec<usize> = (0..of.len()).filter(short).collect();
        if more.is_empty() {
            let share = |n: usize| match held[n] {
                true => least[n] as f64,
                false => of[n] * times,
            };
            return (0..of.len()).map(share).collect();
        }
        for n in more {
            held[n] = true;
        }
    }
}

/// Widths in whole EMU that together are `width`.
fn rounded(widths: &[f64], width: i64) -> Vec<i64> {
    let mut at = 0.0;
    let mut from = 0;
    let mut out: Vec<i64> = Vec::with_capacity(widths.len());
    for own in widths {
        at += own;
        let to = at.round() as i64;
        out.push((to - from).max(1));
        from = to;
    }
    if let Some(last) = out.last_mut() {
        *last = (*last + width - from).max(1);
    }
    out
}

/// Sets the text of a table at `scale` of its size, in whole points.
pub(super) fn smaller(table: &mut Table, scale: f64) {
    if scale >= 1.0 {
        return;
    }
    for (_, cells) in &mut table.rows {
        for cell in cells {
            let TableCell::Cell { body, .. } = cell else {
                continue;
            };
            for paragraph in &mut body.paragraphs {
                let runs = paragraph.runs.iter_mut().map(|r| &mut r.style.size);
                let math = paragraph.math.iter_mut().map(|m| &mut m.style.size);
                for size in runs.chain(math) {
                    let own = f64::from(size.unwrap_or(1_800)) * scale / 100.0;
                    *size = Some(own.floor().max(1.0) as u32 * 100);
                }
            }
        }
    }
}
