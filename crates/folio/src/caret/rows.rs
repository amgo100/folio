//! Up and down through tables (#2027): from a line of a cell the caret goes
//! to the cell's next line, then to the cell under it, and from the last
//! row to the text after the table, where reading order would go to the
//! cell beside. `packages/editor/src/rows.ts` follows this step by step.

use folio_component::{Abs, Point, Rect};

use super::{CaretMap, Table, holds, within};

/// How far apart edges of cells that meet may stand.
const NEAR: f64 = 1.0;

impl CaretMap {
    /// The stop on the line below (`down`) or above the line of stop
    /// `index`, nearest `x` across it.
    pub(super) fn vertical(&self, index: usize, x: Abs, down: bool) -> Option<usize> {
        let line = self.stops.get(index)?.line;
        let around = self.tables_around(line);
        let mut passed: Vec<Table> = Vec::new();
        for &(table, cell) in &around {
            // On in the cell, past a table in it that ends here.
            let page = self.lines[line].page;
            let on = self
                .lines_from(line, down)
                .take_while(|&l| self.lines[l].page == page)
                .find(|&l| {
                    self.line_in(l, page, cell) && !passed.iter().any(|&t| self.in_table(l, t))
                });
            if let Some(to) = on.or_else(|| self.next_row(line, table, cell, x, down)) {
                return self.enter(to, &around, x, down);
            }
            passed.push(table);
        }
        let to = self
            .lines_from(line, down)
            .find(|&l| !passed.iter().any(|&t| self.in_table(l, t)))?;
        self.enter(to, &around, x, down)
    }

    /// The lines after line `line` in reading order, or before it, each
    /// where its stops start (or end).
    fn lines_from(&self, line: usize, down: bool) -> impl Iterator<Item = usize> {
        let stops = &self.lines[line].stops;
        let (after, before) = if down {
            (stops.last().map_or(self.stops.len(), |i| i + 1), 0)
        } else {
            (self.stops.len(), stops.first().copied().unwrap_or(0))
        };
        let mut last = line;
        (after..self.stops.len())
            .chain((0..before).rev())
            .map(|i| self.stops[i].line)
            .filter(move |&l| std::mem::replace(&mut last, l) != l)
    }

    /// The boxes of the cells of tables, by page.
    fn boxes(&self) -> impl Iterator<Item = (usize, Rect, Table)> {
        let held = self
            .cells
            .iter()
            .filter_map(|c| Some((c.page, c.rect, c.table?)));
        let empty = self
            .lines
            .iter()
            .filter_map(|l| Some((l.page, l.cell?, l.table?)));
        held.chain(empty)
    }

    /// Whether line `line` stands in `cell`, a box of page `page`.
    fn line_in(&self, line: usize, page: usize, cell: Rect) -> bool {
        let l = &self.lines[line];
        if l.page != page || l.stops.is_empty() {
            return false;
        }
        if let Some(own) = l.cell {
            return within(own, cell);
        }
        let y = (l.top + l.bottom) / 2.0;
        if y < cell.origin.y || bottom(cell) < y {
            return false;
        }
        // Just after the start of its text, which may reach past the cell.
        let xs = || l.stops.iter().map(|&i| self.stops[i].x);
        let left = xs().min().unwrap_or(l.left);
        let right = xs().max().unwrap_or(l.left);
        let x = left + ((right - left) / 2.0).min(Abs::pt(NEAR));
        holds(cell, Point::new(x, y))
    }

    /// Whether line `line` stands in a cell of `table`.
    fn in_table(&self, line: usize, table: Table) -> bool {
        self.boxes()
            .any(|(page, cell, t)| t == table && self.line_in(line, page, cell))
    }

    /// The tables line `line` stands in, the innermost first, each with the
    /// largest box of the cell, which holds those of its padding.
    fn tables_around(&self, line: usize) -> Vec<(Table, Rect)> {
        let mut out: Vec<(Table, Rect)> = Vec::new();
        for (page, cell, table) in self.boxes() {
            if !self.line_in(line, page, cell) {
                continue;
            }
            match out.iter_mut().find(|(t, _)| *t == table) {
                Some((_, held)) if area(cell) > area(*held) => *held = cell,
                Some(_) => {}
                None => out.push((table, cell)),
            }
        }
        out.sort_by(|(_, a), (_, b)| area(*a).total_cmp(&area(*b)));
        out
    }

    /// The first line in `cell` in reading order, or the last going up.
    fn line_of(&self, page: usize, cell: Rect, down: bool) -> Option<usize> {
        let lines = (0..self.lines.len()).filter(|&l| self.line_in(l, page, cell));
        if down {
            lines.min_by_key(|&l| self.lines[l].stops.first())
        } else {
            lines.max_by_key(|&l| self.lines[l].stops.last())
        }
    }

    /// The line where the caret enters the row after `cell`'s, in which
    /// `line` stands: in the cell of `table` under `x`, further down the
    /// page, in the table's next column of text or on its next page.
    fn next_row(&self, line: usize, table: Table, cell: Rect, x: Abs, down: bool) -> Option<usize> {
        let near = Abs::pt(NEAR);
        let page = self.lines[line].page;
        let (left, right) = (cell.origin.x, cell.origin.x + cell.size.width);
        let edge = near.min(cell.size.width / 2.0);
        let x = x.clamp(left + edge, right - edge);
        let under = |b: &Rect| b.origin.x <= x && x <= b.origin.x + b.size.width;
        let own: Vec<(usize, Rect)> = self
            .boxes()
            .filter(|&(_, _, t)| t == table)
            .map(|(page, b, _)| (page, b))
            .collect();
        // The nearest of `boxes` of page `on` that has a line.
        let nearest = |on: usize, take: &dyn Fn(&Rect) -> bool| {
            let mut best: Option<(Abs, usize, Rect)> = None;
            for &(p, b) in &own {
                if p != on || !take(&b) {
                    continue;
                }
                let at = if down { b.origin.y } else { -bottom(b) };
                if best.is_none_or(|(held, ..)| at < held)
                    && let Some(l) = self.line_of(on, b, down)
                {
                    best = Some((at, l, b));
                }
            }
            best.map(|(_, l, b)| (l, b))
        };
        let below = |b: &Rect| b.origin.y >= bottom(cell) - near;
        let above = |b: &Rect| bottom(*b) <= cell.origin.y + near;
        let on = |b: &Rect| if down { below(b) } else { above(b) };
        if let Some((l, b)) = nearest(page, &|b| under(b) && on(b)) {
            // Another copy of the table, after text that follows this one.
            let (from, to) = if down {
                (bottom(cell), b.origin.y)
            } else {
                (bottom(b), cell.origin.y)
            };
            let between = (0..self.lines.len()).any(|i| {
                let l = &self.lines[i];
                let middle = (l.top + l.bottom) / 2.0;
                l.page == page
                    && !l.stops.is_empty()
                    && from < middle
                    && middle < to
                    && l.left <= right
                    && left <= l.right
                    && !self.in_table(i, table)
            });
            return (!between).then_some(l);
        }
        // The table goes on in the next column of text, from its top.
        let stops = &self.lines[line].stops;
        let further = |l: usize| {
            let (own, other) = (stops.first(), self.lines[l].stops.first());
            if down { other > own } else { other < own }
        };
        let beside = nearest(page, &|b| {
            (if down { above(b) } else { below(b) })
                && !under(b)
                && self.line_of(page, *b, down).is_some_and(further)
        });
        if let Some((l, _)) = beside {
            return Some(l);
        }
        // Or on the next page, with no text of the file between.
        let pages = own.iter().map(|&(p, _)| p);
        let next = if down {
            pages.filter(|&p| p > page).min()?
        } else {
            pages.filter(|&p| p < page).max()?
        };
        let (l, _) = nearest(next, &under)?;
        let offsets: Vec<usize> = (0..self.lines.len())
            .filter(|&l| self.in_table(l, table))
            .flat_map(|l| &self.lines[l].stops)
            .map(|&i| self.stops[i])
            .filter(|s| s.file == table.0)
            .map(|s| s.offset)
            .collect();
        let (first, last) = (*offsets.iter().min()?, *offsets.iter().max()?);
        let (from, to) = (*stops.first()?, *self.lines[l].stops.first()?);
        let between = self.stops[from.min(to)..from.max(to)].iter().any(|s| {
            s.file == table.0
                && if down {
                    s.offset > last
                } else {
                    s.offset < first
                }
        });
        (!between).then_some(l)
    }

    /// The stop nearest `x` where the caret enters line `line` from a line
    /// in the cells `around`: in a table it was not in, that of the row's
    /// cell under `x`.
    fn enter(&self, line: usize, around: &[(Table, Rect)], x: Abs, down: bool) -> Option<usize> {
        let mut seen: Vec<Table> = around.iter().map(|&(t, _)| t).collect();
        let mut line = line;
        loop {
            let tables = self.tables_around(line);
            let Some(&(table, cell)) = tables.iter().rev().find(|(t, _)| !seen.contains(t)) else {
                return self.nearest(line, x);
            };
            seen.push(table);
            let page = self.lines[line].page;
            let edge = |b: Rect| if down { b.origin.y } else { bottom(b) };
            let mut best: Option<(Abs, usize)> = None;
            for (p, b, t) in self.boxes() {
                if t != table || p != page || (edge(b) - edge(cell)).to_pt().abs() > NEAR {
                    continue;
                }
                let right = b.origin.x + b.size.width;
                let away = (b.origin.x - x).max(x - right).max(Abs::zero());
                if best.is_none_or(|(held, _)| away < held)
                    && let Some(l) = self.line_of(page, b, down)
                {
                    best = Some((away, l));
                }
            }
            line = best.map_or(line, |(_, l)| l);
        }
    }
}

fn bottom(b: Rect) -> Abs {
    b.origin.y + b.size.height
}

fn area(b: Rect) -> f64 {
    b.size.width.to_pt() * b.size.height.to_pt()
}
