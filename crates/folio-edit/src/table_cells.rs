//! Merging and splitting the cells of a run of pipe rows (SPEC §7.4,
//! §12.4, "Editing objects": tables). A run is the pipe rows on
//! consecutive lines of a grid's body, which the evaluator places together:
//! each cell at the first place of its row that no cell above still
//! covers, a `#cell(colspan: .., rowspan: ..)[..]` written alone in a cell
//! taking the places it spans. Merging writes the top-left cell of a
//! rectangle of cells with the rectangle's spans and the others' text, and
//! takes the others out of their rows; splitting writes a spanning cell
//! without its spans and an empty cell in each place it took.
//!
//! Each is checked by placing the run's cells again: every other cell
//! keeps its place, or the transaction fails and the text stays as it was.

use ecow::{EcoString, eco_format};
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, SyntaxKind};

use crate::EditError;
use crate::patch::check_range;
use crate::table::{Row, callee, is_separator, repeated, row_at};
use crate::transaction::Transaction;

/// A cell of a run as the evaluator places it.
#[derive(Debug, Clone)]
struct Placed {
    /// Its row in the run and its column.
    row: usize,
    column: usize,
    /// The columns and rows it spans.
    width: usize,
    height: usize,
    /// The cell's markup between its pipes.
    cell: std::ops::Range<usize>,
    /// The end of the pipe before it.
    before: usize,
    /// The end of the pipe after it.
    after: usize,
    /// Its `#cell(..)` call, where the cell is one written alone.
    call: Option<std::ops::Range<usize>>,
}

/// The rows of a run with their cells placed.
struct Run {
    /// Each row's first pipe's end, and its cells in source order.
    rows: Vec<(usize, Vec<Placed>)>,
}

impl Run {
    fn cells(&self) -> impl Iterator<Item = &Placed> {
        self.rows.iter().flat_map(|(_, cells)| cells)
    }

    /// The cell whose markup or pipe after it holds byte `at`.
    fn at(&self, at: usize) -> Option<&Placed> {
        self.cells()
            .find(|c| c.cell.start <= at && at <= c.cell.end)
            .or_else(|| self.cells().find(|c| c.cell.start <= at && at < c.after))
    }

    /// The places the cells take, as `(row, column, width, height)`.
    fn places(&self) -> Vec<(usize, usize, usize, usize)> {
        let mut out: Vec<_> = self
            .cells()
            .map(|c| (c.row, c.column, c.width, c.height))
            .collect();
        out.sort_unstable();
        out
    }
}

impl Transaction<'_> {
    /// Merges the cells of a run of pipe rows from the one that holds byte
    /// `start` to the one that holds byte `end`, in either order, into one: the smallest
    /// rectangle of places that holds both and cuts no cell. Its top-left
    /// cell is written as a `#cell` that spans the rectangle, followed by
    /// the text of the others, which leave their rows.
    ///
    /// Fails with [`EditError::NotInTable`] where an offset is in no pipe
    /// row of a grid, or in one a loop, a function or a binding writes, and
    /// with [`EditError::TableCells`] where the two are in different runs,
    /// are one cell, or a cell's span is not written as a number.
    pub fn merge_cells(&mut self, start: usize, end: usize) -> Result<(), EditError> {
        let (start, end) = (start.min(end), start.max(end));
        check_range(self.text(), &(start..end))?;
        let text = self.text();
        let root = LinkedNode::new(self.source().root());
        let (run, grid) = run_at(&root, start, text)?;
        let (_, grid_end) = run_at(&root, end, text)?;
        if grid.range() != grid_end.range() {
            return Err(EditError::TableCells(start));
        }
        let first = run.at(start).ok_or(EditError::TableCells(start))?;
        let last = run.at(end).ok_or(EditError::TableCells(end))?;
        // The rectangle, grown until it cuts no cell.
        let mut top = first.row.min(last.row);
        let mut left = first.column.min(last.column);
        let mut bottom = (first.row + first.height).max(last.row + last.height);
        let mut right = (first.column + first.width).max(last.column + last.width);
        loop {
            let mut grown = false;
            for c in run.cells() {
                let meets = c.row < bottom
                    && top < c.row + c.height
                    && c.column < right
                    && left < c.column + c.width;
                if !meets {
                    continue;
                }
                if c.row < top || c.column < left {
                    top = top.min(c.row);
                    left = left.min(c.column);
                    grown = true;
                }
                if c.row + c.height > bottom || c.column + c.width > right {
                    bottom = bottom.max(c.row + c.height);
                    right = right.max(c.column + c.width);
                    grown = true;
                }
            }
            if !grown {
                break;
            }
        }
        let inside: Vec<&Placed> = run
            .cells()
            .filter(|c| c.row >= top && c.row < bottom && c.column >= left && c.column < right)
            .collect();
        let Some(anchor) = inside
            .iter()
            .copied()
            .find(|c| c.row == top && c.column == left)
        else {
            return Err(EditError::TableCells(start));
        };
        if inside.len() < 2 {
            return Err(EditError::TableCells(start));
        }
        let (width, height) = (right - left, bottom - top);
        // The others' text, in source order, after the anchor's.
        let mut others = Vec::new();
        for c in &inside {
            if std::ptr::eq(*c, anchor) {
                continue;
            }
            let body = body_of(&root, c, text)?;
            if !body.is_empty() {
                others.push(body);
            }
        }
        let mut edits = Edits::new();
        match &anchor.call {
            Some(call) => {
                let call = node_at(&root, call).ok_or(EditError::TableCells(start))?;
                let args = call
                    .children()
                    .find(|c| c.kind() == SyntaxKind::Args)
                    .ok_or(EditError::TableCells(start))?;
                let mut items = Vec::new();
                let mut body = None;
                for item in args.children() {
                    match item.kind() {
                        SyntaxKind::ContentBlock => body = Some(item),
                        SyntaxKind::Named if span_name(&item).is_some() => {}
                        SyntaxKind::LeftParen
                        | SyntaxKind::RightParen
                        | SyntaxKind::Comma
                        | SyntaxKind::Space => {}
                        _ => items.push(EcoString::from(&text[item.range()])),
                    }
                }
                let mut written = spans(width, height);
                written.extend(items);
                let body = body.ok_or(EditError::TableCells(start))?;
                let inner = inner(&body);
                let mut content = EcoString::from(text[inner.clone()].trim());
                for other in &others {
                    if !content.is_empty() {
                        content.push(' ');
                    }
                    content.push_str(other);
                }
                edits.replace(args.range(), eco_format!("({})[{content}]", join(&written)));
            }
            None => {
                let mut content = EcoString::from(text[anchor.cell.clone()].trim());
                for other in &others {
                    if !content.is_empty() {
                        content.push(' ');
                    }
                    content.push_str(other);
                }
                let cell = eco_format!("#cell({})[{content}]", join(&spans(width, height)));
                edits.replace(anchor.cell.clone(), cell);
            }
        }
        for c in &inside {
            if std::ptr::eq(*c, anchor) {
                continue;
            }
            edits.delete(c.before..c.after);
        }
        let mut kept = Vec::new();
        for c in run.cells() {
            if !inside.iter().any(|i| std::ptr::eq(*i, c)) {
                kept.push((c.row, c.column, c.width, c.height));
            }
        }
        kept.push((top, left, width, height));
        kept.sort_unstable();
        let grid_start = grid.range().start;
        let rows = run.rows.len();
        self.edit_checked(edits)?;
        self.placed_as(grid_start, start, rows, &kept)?;
        self.align(grid_start)
    }

    /// Splits the cell of a run of pipe rows that holds byte `at`, which
    /// spans columns or rows, into a cell for each place it took: the cell
    /// keeps its text and its other fields in the top-left place, and the
    /// others are empty.
    ///
    /// Fails with [`EditError::NotInTable`] where the offset is in no pipe
    /// row of a grid, or in one a loop, a function or a binding writes, and
    /// with [`EditError::TableCells`] where its cell spans one place or its
    /// span is not written as a number.
    pub fn split_cell(&mut self, at: usize) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        let text = self.text();
        let root = LinkedNode::new(self.source().root());
        let (run, grid) = run_at(&root, at, text)?;
        let cell = run.at(at).ok_or(EditError::TableCells(at))?.clone();
        let Some(call) = &cell.call else {
            return Err(EditError::TableCells(at));
        };
        if cell.width * cell.height < 2 {
            return Err(EditError::TableCells(at));
        }
        let call = node_at(&root, call).ok_or(EditError::TableCells(at))?;
        let args = call
            .children()
            .find(|c| c.kind() == SyntaxKind::Args)
            .ok_or(EditError::TableCells(at))?;
        let mut items = Vec::new();
        let mut body = None;
        let mut positional = false;
        for item in args.children() {
            match item.kind() {
                SyntaxKind::ContentBlock => body = Some(item),
                SyntaxKind::Named if span_name(&item).is_some() => {}
                SyntaxKind::LeftParen
                | SyntaxKind::RightParen
                | SyntaxKind::Comma
                | SyntaxKind::Space => {}
                kind => {
                    positional |= kind != SyntaxKind::Named;
                    items.push(EcoString::from(&text[item.range()]));
                }
            }
        }
        let mut edits = Edits::new();
        match &body {
            // A cell with nothing else written is its text, on one line.
            Some(body) if items.is_empty() && !text[inner(body)].contains('\n') => {
                edits.replace(cell.cell.clone(), text[inner(body)].trim());
            }
            Some(body) => {
                let content = &text[body.range()];
                let written = if items.is_empty() {
                    eco_format!("{content}")
                } else {
                    eco_format!("({}){content}", join(&items))
                };
                edits.replace(args.range(), written);
            }
            None if !positional => return Err(EditError::TableCells(at)),
            None => edits.replace(args.range(), eco_format!("({})", join(&items))),
        }
        // The places the cell leaves, and the cells that take them.
        let taken = |row: usize, column: usize| {
            run.cells().any(|c| {
                !(c.row == cell.row && c.column == cell.column)
                    && c.row <= row
                    && row < c.row + c.height
                    && c.column <= column
                    && column < c.column + c.width
            })
        };
        let mut added = Vec::new();
        for row in cell.row..cell.row + cell.height {
            let (first_pipe, cells) = &run.rows[row];
            // The empty cells go after the row's last cell left of the
            // span, and fill the places free between it and the span too.
            let before = cells.iter().rev().find(|c| c.column < cell.column);
            let (at_pipe, from) = if row == cell.row {
                (cell.after, cell.column + 1)
            } else {
                before.map_or((*first_pipe, 0), |c| (c.after, c.column + c.width))
            };
            let until = cell.column + cell.width;
            let mut count = 0;
            for column in from..until {
                if !taken(row, column) {
                    count += 1;
                    if row != cell.row || column != cell.column {
                        added.push((row, column, 1, 1));
                    }
                }
            }
            if count > 0 {
                edits.insert(at_pipe, "  |".repeat(count));
            }
        }
        let mut kept: Vec<_> = run
            .cells()
            .filter(|c| !(c.row == cell.row && c.column == cell.column))
            .map(|c| (c.row, c.column, c.width, c.height))
            .collect();
        kept.push((cell.row, cell.column, 1, 1));
        kept.extend(added.iter().copied());
        kept.sort_unstable();
        let grid_start = grid.range().start;
        let rows = run.rows.len();
        self.edit_checked(edits)?;
        self.placed_as(grid_start, at, rows, &kept)?;
        self.align(grid_start)
    }

    /// Checks that the run around byte `at` (in the text as it was) of
    /// the grid at `grid_start` places its cells at `places`, after an
    /// edit: every cell where the edit meant it to be.
    fn placed_as(
        &self,
        grid_start: usize,
        at: usize,
        rows: usize,
        places: &[(usize, usize, usize, usize)],
    ) -> Result<(), EditError> {
        let text = self.text();
        let root = LinkedNode::new(self.source().root());
        // The run starts where it did: the grid and the rows before the
        // edited ones keep their bytes.
        let leaf = root
            .leaf_at(grid_start + 1, folio_syntax::Side::Before)
            .ok_or(EditError::TableCells(at))?;
        let grid = crate::transaction::ancestors(leaf)
            .find(|n| n.kind() == SyntaxKind::FuncCall)
            .ok_or(EditError::TableCells(at))?;
        let mut found = false;
        for row in crate::table::rows_of(&grid) {
            if is_separator(&row, text) {
                continue;
            }
            let Ok((run, _)) = run_at(&root, row.offset() + 1, text) else {
                continue;
            };
            if run.rows.len() == rows && run.places() == places {
                found = true;
                break;
            }
        }
        if found {
            Ok(())
        } else {
            Err(EditError::TableCells(at))
        }
    }
}

/// The run of pipe rows around byte `at`, with its cells placed, and its
/// grid.
fn run_at<'a>(
    root: &LinkedNode<'a>,
    at: usize,
    text: &str,
) -> Result<(Run, LinkedNode<'a>), EditError> {
    let Row { row, grid } = row_at(root, at)?;
    if repeated(&row, &grid) || is_separator(&row, text) {
        return Err(EditError::NotInTable(at));
    }
    let parent = row.parent().ok_or(EditError::NotInTable(at))?.clone();
    let siblings: Vec<_> = parent.children().collect();
    let index = siblings
        .iter()
        .position(|s| s.range() == row.range() && s.kind() == SyntaxKind::TableRow)
        .ok_or(EditError::NotInTable(at))?;
    let joins = |s: &LinkedNode<'_>| matches!(s.kind(), SyntaxKind::TableRow | SyntaxKind::Space);
    let mut first = index;
    while first > 0 && joins(&siblings[first - 1]) {
        first -= 1;
    }
    let mut last = index;
    while last + 1 < siblings.len() && joins(&siblings[last + 1]) {
        last += 1;
    }
    let rows: Vec<_> = siblings[first..=last]
        .iter()
        .filter(|s| s.kind() == SyntaxKind::TableRow && !is_separator(s, text))
        .cloned()
        .collect();
    place(&rows, at).map(|run| (run, grid))
}

/// Places the cells of a run's rows as the evaluator does.
fn place(rows: &[LinkedNode<'_>], at: usize) -> Result<Run, EditError> {
    let mut taken: Vec<Vec<bool>> = vec![Vec::new(); rows.len()];
    let mut out = Vec::with_capacity(rows.len());
    for (r, row) in rows.iter().enumerate() {
        let children: Vec<_> = row.children().collect();
        let first_pipe = children
            .iter()
            .find(|c| c.kind() == SyntaxKind::TablePipe)
            .map_or(row.offset(), |p| p.range().end);
        let mut cells = Vec::new();
        let mut c = 0;
        for (i, cell) in children.iter().enumerate() {
            if cell.kind() != SyntaxKind::Markup {
                continue;
            }
            let before = children[..i]
                .iter()
                .rev()
                .find(|p| p.kind() == SyntaxKind::TablePipe)
                .map_or(row.offset(), |p| p.range().end);
            let after = children[i + 1..]
                .iter()
                .find(|p| p.kind() == SyntaxKind::TablePipe)
                .map_or(row.range().end, |p| p.range().end);
            let call = lone_call(cell);
            let (mut width, mut height) = (1, 1);
            if let Some(call) = &call {
                for named in call
                    .children()
                    .filter(|a| a.kind() == SyntaxKind::Args)
                    .flat_map(|a| a.children().collect::<Vec<_>>())
                    .filter(|a| a.kind() == SyntaxKind::Named)
                {
                    let Some(name) = span_name(&named) else {
                        continue;
                    };
                    let value = named
                        .children()
                        .next_back()
                        .filter(|v| v.kind() == SyntaxKind::Int)
                        .and_then(|v| v.get().leaf_text().parse::<usize>().ok())
                        .filter(|&n| (1..=64).contains(&n))
                        .ok_or(EditError::TableCells(at))?;
                    if name == "colspan" {
                        width = value;
                    } else {
                        height = value;
                    }
                }
            }
            if r + height > rows.len() {
                return Err(EditError::TableCells(at));
            }
            while taken[r].get(c).copied().unwrap_or(false) {
                c += 1;
            }
            for row in &mut taken[r..r + height] {
                if row.len() < c + width {
                    row.resize(c + width, false);
                }
                for place in &mut row[c..c + width] {
                    *place = true;
                }
            }
            cells.push(Placed {
                row: r,
                column: c,
                width,
                height,
                cell: cell.range(),
                before,
                after,
                call: call.map(|n| n.range()),
            });
            c += width;
        }
        out.push((first_pipe, cells));
    }
    Ok(Run { rows: out })
}

/// The `#cell(..)` call written alone in a cell's markup.
fn lone_call<'a>(cell: &LinkedNode<'a>) -> Option<LinkedNode<'a>> {
    let items: Vec<_> = cell
        .children()
        .filter(|c| c.kind() != SyntaxKind::Space)
        .collect();
    match items.as_slice() {
        [hash, call]
            if hash.kind() == SyntaxKind::Hash
                && call.kind() == SyntaxKind::FuncCall
                && callee(call) == "cell" =>
        {
            Some(call.clone())
        }
        _ => None,
    }
}

/// `colspan` or `rowspan`, where a named argument is one.
fn span_name(named: &LinkedNode<'_>) -> Option<&'static str> {
    let name = named.children().next()?;
    match name.get().leaf_text().as_str() {
        "colspan" => Some("colspan"),
        "rowspan" => Some("rowspan"),
        _ => None,
    }
}

/// A cell's text: its markup, or the body of its `#cell` call.
fn body_of(root: &LinkedNode<'_>, cell: &Placed, text: &str) -> Result<EcoString, EditError> {
    let Some(call) = &cell.call else {
        return Ok(text[cell.cell.clone()].trim().into());
    };
    let call = node_at(root, call).ok_or(EditError::TableCells(cell.cell.start))?;
    let body = call
        .children()
        .filter(|a| a.kind() == SyntaxKind::Args)
        .flat_map(|a| a.children().collect::<Vec<_>>())
        .find(|a| a.kind() == SyntaxKind::ContentBlock);
    match body {
        Some(body) => Ok(text[inner(&body)].trim().into()),
        None => Err(EditError::TableCells(cell.cell.start)),
    }
}

/// The bytes inside a content block's brackets.
fn inner(block: &LinkedNode<'_>) -> std::ops::Range<usize> {
    let range = block.range();
    range.start + 1..range.end.saturating_sub(1).max(range.start + 1)
}

/// The node of a kind that covers exactly a range.
fn node_at<'a>(root: &LinkedNode<'a>, range: &std::ops::Range<usize>) -> Option<LinkedNode<'a>> {
    let leaf = root.leaf_at(range.start + 1, folio_syntax::Side::Before)?;
    crate::transaction::ancestors(leaf)
        .find(|n| n.range() == *range && n.kind() == SyntaxKind::FuncCall)
}

/// The spans a cell is written with, where they are not one.
fn spans(width: usize, height: usize) -> Vec<EcoString> {
    let mut out = Vec::new();
    if width > 1 {
        out.push(eco_format!("colspan: {width}"));
    }
    if height > 1 {
        out.push(eco_format!("rowspan: {height}"));
    }
    out
}

fn join(items: &[EcoString]) -> EcoString {
    let mut out = EcoString::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(item);
    }
    out
}
