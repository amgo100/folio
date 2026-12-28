//! Up and down through tables (#2027): from a line of a cell the caret goes
//! to the cell's next line, then to the cell under it, on in the table's
//! next column of text or page too, and from the last row to the text after
//! the table, where reading order would go to the cell beside.
//! `packages/editor/src/rows.ts` follows this step by step.

use folio_component::{Abs, Point, Rect};

use super::{CaretMap, TablePart, holds, within};

/// How far apart edges of cells that meet may stand.
const NEAR: f64 = 1.0;

impl CaretMap {
    /// The stop on the line below (`down`) or above the line of stop
    /// `index`, nearest `x` across it.
    pub(super) fn vertical(&self, index: usize, x: Abs, down: bool) -> Option<usize> {
        let line = self.stops.get(index)?.line;
        let around = self.tables_around(line);
        let page = self.lines[line].page;
        let mut passed: Vec<usize> = Vec::new();
        for &(part, cell) in &around {
            // On in the cell, past a table in it that ends here.
            let on = self
                .lines_from(line, down)
                .take_while(|&l| self.lines[l].page == page)
                .find(|&l| {
                    self.line_in(l, page, cell) && !passed.iter().any(|&p| self.in_table(l, p))
                });
            if let Some(to) = on {
                return self.enter(to, &around, x, down);
            }
            if let Some((to, x)) = self.next_row(part, cell, x, down) {
                return self.enter(to, &around, x, down);
            }
            passed.push(part);
        }
        let to = match passed.last() {
            Some(&part) => self.beyond(line, part, down),
            None => self.lines_from(line, down).next(),
        };
        self.enter(to?, &around, x, down)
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

    /// The boxes of the cells of tables, each with the part that holds it.
    fn boxes(&self) -> impl Iterator<Item = (usize, Rect)> {
        let held = self.cells.iter().filter_map(|c| Some((c.table?, c.rect)));
        let empty = self.lines.iter().filter_map(|l| Some((l.table?, l.cell?)));
        held.chain(empty)
    }

    /// Whether parts `a` and `b` are of one table, the same copy of it.
    fn same_table(&self, a: usize, b: usize) -> bool {
        let (a, b) = (&self.tables[a], &self.tables[b]);
        (a.file, &a.bytes, a.copy) == (b.file, &b.bytes, b.copy)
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

    /// Whether line `line` stands in the table that `part` is of.
    fn in_table(&self, line: usize, part: usize) -> bool {
        (0..self.tables.len()).any(|p| {
            let t = &self.tables[p];
            self.line_in(line, t.page, t.rect) && self.same_table(p, part)
        })
    }

    /// The parts of tables line `line` stands in, the innermost first, each
    /// with the largest box of the cell, which holds those of its padding.
    fn tables_around(&self, line: usize) -> Vec<(usize, Rect)> {
        let mut out: Vec<(usize, Rect)> = Vec::new();
        for (part, cell) in self.boxes() {
            if !self.line_in(line, self.tables[part].page, cell) {
                continue;
            }
            match out.iter_mut().find(|(p, _)| *p == part) {
                Some((_, held)) if area(cell) > area(*held) => *held = cell,
                Some(_) => {}
                None => out.push((part, cell)),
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

    /// The line where the caret enters the row after that of `cell`, which
    /// stands in `part`: in the cell under `x`, further down the part or in
    /// the table's next, and the place across it that `x` is there.
    fn next_row(&self, part: usize, cell: Rect, x: Abs, down: bool) -> Option<(usize, Abs)> {
        let near = Abs::pt(NEAR);
        let (left, right) = (cell.origin.x, cell.origin.x + cell.size.width);
        let edge = near.min(cell.size.width / 2.0);
        let at = x.max(left + edge).min(right - edge);
        let mut parts: Vec<usize> = (0..self.tables.len())
            .filter(|&p| self.same_table(p, part))
            .filter(|&p| if down { p >= part } else { p <= part })
            .collect();
        if !down {
            parts.reverse();
        }
        for p in parts {
            let shift = self.tables[p].rect.origin.x - self.tables[part].rect.origin.x;
            let at = at + shift;
            let mut best: Option<(Abs, usize)> = None;
            for (_, b) in self.boxes().filter(|&(own, _)| own == p) {
                let on = if down {
                    b.origin.y >= bottom(cell) - near
                } else {
                    bottom(b) <= cell.origin.y + near
                };
                let under = b.origin.x <= at && at <= b.origin.x + b.size.width;
                if !under || (p == part && !on) {
                    continue;
                }
                let edge = if down { b.origin.y } else { -bottom(b) };
                if best.is_none_or(|(held, _)| edge < held)
                    && let Some(l) = self.line_of(self.tables[p].page, b, down)
                {
                    best = Some((edge, l));
                }
            }
            if let Some((_, l)) = best {
                return Some((l, x + shift));
            }
        }
        None
    }

    /// The line after the table of `part`, in which `line` stands, or
    /// before it: the nearest further down its column of text, or else the
    /// first in reading order on its page or a later one. On its own page
    /// only text written after the table counts, and other copies of it, so
    /// that the caret does not go round.
    fn beyond(&self, line: usize, part: usize, down: bool) -> Option<usize> {
        let own = &self.tables[part];
        let from = self.lines[line].stops.first();
        let copy = |i: usize| {
            let same = |t: &&TablePart| (t.file, &t.bytes) == (own.file, &own.bytes);
            let mut copies = self.tables.iter().filter(same);
            copies.any(|t| self.line_in(i, t.page, t.rect))
        };
        let (left, right) = (own.rect.origin.x, own.rect.origin.x + own.rect.size.width);
        let mut best: Option<((usize, bool, bool, Abs), usize)> = None;
        for (i, l) in self.lines.iter().enumerate() {
            let (Some(&first), Some(&last)) = (l.stops.first(), l.stops.last()) else {
                continue;
            };
            let away = if down {
                l.page.checked_sub(own.page)
            } else {
                own.page.checked_sub(l.page)
            };
            let Some(away) = away else { continue };
            if (away == 0 && l.artifact) || self.in_table(i, part) {
                continue;
            }
            let stop = &self.stops[first];
            let further = match (stop.file == own.file, down) {
                (true, true) => stop.offset >= own.bytes.end,
                (true, false) => stop.offset < own.bytes.start,
                (false, true) => Some(&first) > from,
                (false, false) => Some(&first) < from,
            };
            if away == 0 && !further && !copy(i) {
                continue;
            }
            let middle = (l.top + l.bottom) / 2.0;
            let on = if down {
                middle >= bottom(own.rect)
            } else {
                middle <= own.rect.origin.y
            };
            let under = away == 0 && on && l.left <= right && left <= l.right;
            if away == 0 && !under && !further {
                continue;
            }
            let at = if under {
                middle
            } else {
                Abs::pt(if down { first } else { last } as f64)
            };
            // A running header only where its page shows no other text.
            let key = (away, l.artifact, !under, if down { at } else { -at });
            if best.is_none_or(|(held, _)| key < held) {
                best = Some((key, i));
            }
        }
        best.map(|(_, i)| i)
    }

    /// The stop nearest `x` where the caret enters line `line` from a line
    /// in the cells `around`: in a table it was not in, that of the row's
    /// cell under `x`.
    fn enter(&self, line: usize, around: &[(usize, Rect)], x: Abs, down: bool) -> Option<usize> {
        let mut seen: Vec<usize> = around.iter().map(|&(p, _)| p).collect();
        let mut line = line;
        loop {
            let tables = self.tables_around(line);
            let new = |p: usize| !seen.iter().any(|&s| self.same_table(s, p));
            let Some(&(part, cell)) = tables.iter().rev().find(|&&(p, _)| new(p)) else {
                return self.nearest(line, x);
            };
            seen.push(part);
            let edge = |b: Rect| if down { b.origin.y } else { bottom(b) };
            let mut best: Option<(Abs, usize)> = None;
            for (p, b) in self.boxes() {
                if p != part || (edge(b) - edge(cell)).to_pt().abs() > NEAR {
                    continue;
                }
                let right = b.origin.x + b.size.width;
                let away = (b.origin.x - x).max(x - right).max(Abs::zero());
                if best.is_none_or(|(held, _)| away < held)
                    && let Some(l) = self.line_of(self.tables[part].page, b, down)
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
