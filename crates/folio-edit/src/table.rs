//! Operations on the pipe rows of a grid (SPEC §7.4, §12.4, "Editing
//! objects": tables), which the page view's table commands make: a row
//! inserted above or below the row at an offset or deleted, and a column
//! inserted left or right of the cell at an offset or deleted, in every
//! pipe row of its grid, its `|---|` line included, with the grid's
//! `column-tracks` kept to as many columns where it writes them as a
//! number or an array.
//!
//! Each writes the rows as the formatter does, their pipes aligned, and
//! leaves the text as it was where the file would have more syntax errors.

use ecow::{EcoString, eco_format};
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, Side, SyntaxKind};

use crate::EditError;
use crate::patch::check_range;
use crate::transaction::{Transaction, ancestors};

/// A table row and the grid it is a row of.
pub(crate) struct Row<'a> {
    pub(crate) row: LinkedNode<'a>,
    pub(crate) grid: LinkedNode<'a>,
}

impl Transaction<'_> {
    /// Inserts an empty row above (or, with `below`, below) the pipe row
    /// that holds byte `at`, with as many cells as that row's columns, at
    /// its indentation.
    ///
    /// Fails with [`EditError::NotInTable`] where the offset is in no pipe
    /// row of a grid, or in one a loop, a function or a binding writes,
    /// which would write the new row once for each time it runs.
    pub fn insert_row(&mut self, at: usize, below: bool) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        let root = LinkedNode::new(self.source().root());
        let Row { row, grid } = row_at(&root, at)?;
        if repeated(&row, &grid) {
            return Err(EditError::NotInTable(at));
        }
        let text = self.text();
        let width = columns(&row)?;
        let start = line_start(text, row.offset());
        let indent = &text[start..row.offset()];
        let line = eco_format!("{indent}|{}", "  |".repeat(width));
        let mut edits = Edits::new();
        if below {
            edits.insert(row.range().end, eco_format!("\n{line}"));
        } else {
            edits.insert(start, eco_format!("{line}\n"));
        }
        let grid = grid.range();
        self.edit_checked(edits)?;
        self.align(grid.start)
    }

    /// Deletes the pipe row that holds byte `at`, with its line.
    ///
    /// Fails with [`EditError::NotInTable`] where the offset is in no pipe
    /// row of a grid, in one a loop, a function or a binding writes, or in
    /// its `|---|` line.
    pub fn delete_row(&mut self, at: usize) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        let root = LinkedNode::new(self.source().root());
        let Row { row, grid } = row_at(&root, at)?;
        if repeated(&row, &grid) || is_separator(&row, self.text()) {
            return Err(EditError::NotInTable(at));
        }
        let text = self.text();
        let start = line_start(text, row.offset());
        let end = text[row.range().end..]
            .find('\n')
            .map_or(text.len(), |i| row.range().end + i + 1);
        // The last line of the file keeps the line break before it.
        let start = if end == text.len() && !text[..end].ends_with('\n') && start > 0 {
            start - 1
        } else {
            start
        };
        let mut edits = Edits::new();
        edits.delete(start..end);
        let grid = grid.range();
        self.edit_checked(edits)?;
        self.align(grid.start)
    }

    /// Inserts an empty column left (or, with `right`, right) of the cell
    /// of a pipe row that holds byte `at`: a cell in each pipe row of its
    /// grid, `---` in its `|---|` line, and an `auto` track in its
    /// `column-tracks`, or one more where that is a number.
    ///
    /// Fails with [`EditError::NotInTable`] where the offset is in no pipe
    /// row of a grid, and with [`EditError::TableSpans`] where a cell of
    /// the grid spans columns or rows, a row has a cell of its own
    /// (`#cell`) outside pipe rows, or the grid's rows or tracks are
    /// computed, so that the column's cells cannot be told.
    pub fn insert_column(&mut self, at: usize, right: bool) -> Result<(), EditError> {
        self.column(at, Some(right))
    }

    /// Deletes the column of the cell of a pipe row that holds byte `at`:
    /// its cell in each pipe row of its grid, its `---` in the `|---|`
    /// line, and its track in `column-tracks`. A grid's last column is not
    /// deleted.
    ///
    /// Fails as [`insert_column`](Self::insert_column) fails.
    pub fn delete_column(&mut self, at: usize) -> Result<(), EditError> {
        self.column(at, None)
    }

    /// Inserts a column beside the one at `at` (`Some(right)`), or deletes
    /// it (`None`).
    fn column(&mut self, at: usize, insert: Option<bool>) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        let root = LinkedNode::new(self.source().root());
        let Row { row, grid } = row_at(&root, at)?;
        let width = columns(&row)?;
        let index = cell_index(&row, at);
        let rows = rows_of(&grid);
        let args = grid
            .children()
            .find(|c| c.kind() == SyntaxKind::Args)
            .ok_or(EditError::NotInTable(at))?;
        // Rows the grid's other ways of writing cells make: their columns
        // are not the pipe rows'.
        let text = self.text();
        let named = |name: &str| {
            args.children()
                .filter(|c| c.kind() == SyntaxKind::Named)
                .find(|c| {
                    c.children()
                        .next()
                        .is_some_and(|n| n.get().leaf_text() == name)
                })
        };
        if named("rows").is_some() || stray_cells(&grid) {
            return Err(EditError::TableSpans(at));
        }
        if insert.is_none() && width < 2 {
            return Err(EditError::TableSpans(at));
        }
        let mut edits = Edits::new();
        for r in &rows {
            if columns(r)? != width {
                return Err(EditError::TableSpans(at));
            }
            // A label alone after the row's last pipe is its last cell's: a
            // column put after that cell or that cell deleted would give it
            // to another.
            if index + 1 == width && insert != Some(false) && row_label(r) {
                return Err(EditError::TableSpans(at));
            }
            let pipes: Vec<_> = r
                .children()
                .filter(|c| c.kind() == SyntaxKind::TablePipe)
                .collect();
            let cell = if is_separator(r, text) { "---" } else { "  " };
            // A row written without a closing pipe has no pipe after its
            // last cell: the row's end stands for one.
            match (insert, pipes.get(index + 1)) {
                (Some(false), _) => {
                    edits.insert(pipes[index].range().end, eco_format!("{cell}|"));
                }
                (Some(true), Some(after)) => {
                    edits.insert(after.range().end, eco_format!("{cell}|"));
                }
                (Some(true), None) => {
                    let space = if is_separator(r, text) { "" } else { " " };
                    edits.insert(r.range().end, eco_format!("{space}|{cell}|"));
                }
                (None, Some(after)) => edits.delete(pipes[index].range().end..after.range().end),
                (None, None) => {
                    let pipe = pipes[index].offset();
                    let start =
                        pipe - (text[..pipe].len() - text[..pipe].trim_end_matches(' ').len());
                    // A comment after the row is not the row's: it stays.
                    edits.delete(start..r.range().end);
                }
            }
        }
        if let Some(tracks) = named("column-tracks") {
            let value = tracks
                .children()
                .next_back()
                .ok_or(EditError::TableSpans(at))?;
            match value.kind() {
                SyntaxKind::Int => {
                    let n: i64 = value
                        .get()
                        .leaf_text()
                        .parse()
                        .map_err(|_| EditError::TableSpans(at))?;
                    let n = if insert.is_some() { n + 1 } else { n - 1 };
                    edits.replace(value.range(), eco_format!("{n}"));
                }
                SyntaxKind::Array => {
                    let items: Vec<_> = value
                        .children()
                        .filter(|c| {
                            !matches!(
                                c.kind(),
                                SyntaxKind::LeftParen
                                    | SyntaxKind::RightParen
                                    | SyntaxKind::Comma
                                    | SyntaxKind::Space
                            )
                        })
                        .collect();
                    if items.len() != width {
                        return Err(EditError::TableSpans(at));
                    }
                    match insert {
                        Some(right) if right => {
                            edits.insert(items[index].range().end, ", auto");
                        }
                        Some(_) => edits.insert(items[index].offset(), "auto, "),
                        // One track left is written `(track,)`, an array.
                        None if items.len() == 2 => {
                            let kept = &items[1 - index];
                            let kept = &text[kept.range()];
                            edits.replace(value.range(), eco_format!("({kept},)"));
                        }
                        None if index + 1 < items.len() => {
                            edits.delete(items[index].offset()..items[index + 1].offset());
                        }
                        None => {
                            edits.delete(items[index - 1].range().end..items[index].range().end);
                        }
                    }
                }
                _ => return Err(EditError::TableSpans(at)),
            }
        }
        let grid = grid.range();
        self.edit_checked(edits)?;
        self.align(grid.start)
    }

    /// Aligns the pipes of the grid that starts at byte `start` as the
    /// formatter does, changing nothing outside its pipe rows.
    pub(crate) fn align(&mut self, start: usize) -> Result<(), EditError> {
        let root = LinkedNode::new(self.source().root());
        let Some(grid) = root
            .leaf_at(start + 1, Side::Before)
            .and_then(|leaf| ancestors(leaf).find(|n| n.kind() == SyntaxKind::FuncCall))
        else {
            return Ok(());
        };
        let rows: Vec<_> = rows_of(&grid).iter().map(|r| r.range()).collect();
        let Ok(all) = folio_syntax::fmt::format(self.source().root()) else {
            return Ok(());
        };
        let mut edits = Edits::new();
        for edit in all.iter() {
            if rows
                .iter()
                .any(|r| r.start <= edit.range.start && edit.range.end <= r.end)
            {
                edits.replace(edit.range.clone(), edit.text.clone());
            }
        }
        if edits.is_empty() {
            return Ok(());
        }
        self.edit_checked(edits)
    }
}

/// The pipe row that holds byte `at`, the innermost, and its grid.
pub(crate) fn row_at<'a>(root: &LinkedNode<'a>, at: usize) -> Result<Row<'a>, EditError> {
    let leaf = root
        .leaf_at(at, Side::After)
        .filter(|l| l.offset() <= at)
        .or_else(|| root.leaf_at(at, Side::Before))
        .ok_or(EditError::NotInTable(at))?;
    let row = ancestors(leaf)
        .find(|n| n.kind() == SyntaxKind::TableRow)
        .ok_or(EditError::NotInTable(at))?;
    let grid = grid_of(&row).ok_or(EditError::NotInTable(at))?;
    Ok(Row { row, grid })
}

/// The `grid` call whose body a pipe row is a row of.
fn grid_of<'a>(row: &LinkedNode<'a>) -> Option<LinkedNode<'a>> {
    ancestors(row.clone())
        .skip(1)
        .find_map(|n| match n.kind() {
            SyntaxKind::FuncCall => Some(callee(&n) == "grid").filter(|&g| g).map(|_| n),
            _ => None,
        })
        .filter(|grid| {
            // The nearest call around the row is the grid: a row inside a
            // cell's own call (`#cell[..]`) is not one of its rows.
            ancestors(row.clone())
                .skip(1)
                .find(|n| n.kind() == SyntaxKind::FuncCall)
                .is_some_and(|n| n.range() == grid.range())
        })
}

/// The name a call's callee is written as.
pub(crate) fn callee(call: &LinkedNode<'_>) -> EcoString {
    call.children()
        .next()
        .map(|c| c.get().leaf_text().clone())
        .unwrap_or_default()
}

/// The pipe rows of a grid, in source order: those of its body, and of the
/// loops, conditions and variant calls in it, not of grids nested in its
/// cells.
pub(crate) fn rows_of<'a>(grid: &LinkedNode<'a>) -> Vec<LinkedNode<'a>> {
    fn walk<'a>(node: &LinkedNode<'a>, grid: &LinkedNode<'a>, out: &mut Vec<LinkedNode<'a>>) {
        for child in node.children() {
            if child.kind() == SyntaxKind::TableRow {
                if grid_of(&child).is_some_and(|g| g.range() == grid.range()) {
                    out.push(child);
                }
            } else {
                walk(&child, grid, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(grid, grid, &mut out);
    out
}

/// Whether a grid's body holds a cell written as a call of its own,
/// outside its pipe rows, whose place among the columns is not written.
fn stray_cells(grid: &LinkedNode<'_>) -> bool {
    fn walk(node: &LinkedNode<'_>, grid: &LinkedNode<'_>) -> bool {
        node.children().any(|child| match child.kind() {
            SyntaxKind::TableRow => false,
            SyntaxKind::FuncCall if callee(&child) == "cell" => true,
            SyntaxKind::FuncCall if callee(&child) == "grid" && child.range() != grid.range() => {
                false
            }
            _ => walk(&child, grid),
        })
    }
    walk(grid, grid)
}

/// How many columns a pipe row has: its cells, each one column, or an
/// error where one spans columns or rows (`#cell(colspan: 2)[..]`). A
/// cell is the markup between two pipes or, as the parser reads it, after
/// the last one in a row written without a closing pipe.
fn columns(row: &LinkedNode<'_>) -> Result<usize, EditError> {
    let pipes = row
        .children()
        .filter(|c| c.kind() == SyntaxKind::TablePipe)
        .count();
    let cells = cells(row).len();
    let spans = row.children().any(|cell| {
        cell.kind() == SyntaxKind::Markup
            && cell.children().any(|n| {
                n.kind() == SyntaxKind::FuncCall
                    && callee(&n) == "cell"
                    && n.children()
                        .filter(|a| a.kind() == SyntaxKind::Args)
                        .flat_map(|a| a.children().collect::<Vec<_>>())
                        .any(|a| {
                            a.kind() == SyntaxKind::Named
                                && a.children().next().is_some_and(|k| {
                                    matches!(k.get().leaf_text().as_str(), "colspan" | "rowspan")
                                })
                        })
            })
    });
    // A row of one pipe is a cell only where it is written open: `| a`.
    if spans || cells == 0 || (pipes < 2 && !open_row(row)) {
        return Err(EditError::TableSpans(row.offset()));
    }
    Ok(cells)
}

/// The cells of a pipe row: the markup between two pipes and, as the
/// parser reads it, after the last one, except a label written alone
/// there (`| a | b | <t>`), which the evaluator gives the row's last cell.
fn cells<'a>(row: &LinkedNode<'a>) -> Vec<LinkedNode<'a>> {
    let mut cells: Vec<_> = row
        .children()
        .filter(|c| c.kind() == SyntaxKind::Markup)
        .collect();
    if open_row(row)
        && cells.len() > 1
        && let Some(last) = cells.last()
        && last.children().any(|c| c.kind() == SyntaxKind::Label)
        && last.children().all(|c| {
            matches!(
                c.kind(),
                SyntaxKind::Label
                    | SyntaxKind::Space
                    | SyntaxKind::LineComment
                    | SyntaxKind::BlockComment
            )
        })
    {
        cells.pop();
    }
    cells
}

/// Whether a pipe row is written without a closing pipe, its last child
/// the markup after its last pipe.
fn open_row(row: &LinkedNode<'_>) -> bool {
    row.children()
        .next_back()
        .is_some_and(|c| c.kind() == SyntaxKind::Markup)
}

/// Whether a pipe row ends with a label written alone after its last
/// pipe, which [`cells`] leaves out.
fn row_label(row: &LinkedNode<'_>) -> bool {
    cells(row).len()
        < row
            .children()
            .filter(|c| c.kind() == SyntaxKind::Markup)
            .count()
}

/// The column of the cell of a row that holds byte `at`: the number of
/// pipes before it, less the first, within the row's cells.
fn cell_index(row: &LinkedNode<'_>, at: usize) -> usize {
    let before = row
        .children()
        .filter(|c| c.kind() == SyntaxKind::TablePipe && c.range().end <= at)
        .count();
    let cells = cells(row).len();
    before.clamp(1, cells.max(1)) - 1
}

/// Whether a row is a grid's `|---|` line.
pub(crate) fn is_separator(row: &LinkedNode<'_>, text: &str) -> bool {
    let cells: Vec<_> = row
        .children()
        .filter(|c| c.kind() == SyntaxKind::Markup)
        .collect();
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let written = text[cell.range()].trim();
            !written.is_empty() && written.chars().all(|c| matches!(c, '-' | ':'))
        })
}

/// Whether a row is written in a loop, a function or a binding inside its
/// grid, which may write it more than once.
pub(crate) fn repeated(row: &LinkedNode<'_>, grid: &LinkedNode<'_>) -> bool {
    ancestors(row.clone())
        .skip(1)
        .take_while(|n| n.range() != grid.range())
        .any(|n| {
            matches!(
                n.kind(),
                SyntaxKind::ForLoop
                    | SyntaxKind::WhileLoop
                    | SyntaxKind::Closure
                    | SyntaxKind::LetBinding
            )
        })
        || ancestors(grid.clone()).any(|n| {
            matches!(
                n.kind(),
                SyntaxKind::ForLoop
                    | SyntaxKind::WhileLoop
                    | SyntaxKind::Closure
                    | SyntaxKind::LetBinding
            )
        })
}

/// The start of the line that holds byte `at`.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}
