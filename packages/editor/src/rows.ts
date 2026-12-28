// Up and down through tables (#2027): from a line of a cell the caret goes
// to the cell's next line, then to the cell under it, and from the last row
// to the text after the table, where reading order would go to the cell
// beside. It follows `crates/folio/src/caret/rows.rs` step by step.

import type { CaretLine, CaretStop } from "./caret.ts";

/** A rectangle of a page: its left, top, right and bottom. */
type Box = readonly [number, number, number, number];
/** A cell's box, and its table: its file and where its grid is written. */
interface Cell { page: number; box: Box; table: string }

/** How far apart edges of cells that meet may stand. */
const NEAR = 1;

const area = (b: Box) => (b[2] - b[0]) * (b[3] - b[1]);

/** The lines and cells of a caret map, as Up and Down go through them. */
export class Rows {
  private readonly cells: Cell[];
  private readonly lines: readonly CaretLine[];
  private readonly stops: readonly CaretStop[];
  private readonly lineStops: readonly (readonly number[])[];

  constructor(
    lines: readonly CaretLine[],
    stops: readonly CaretStop[],
    lineStops: readonly (readonly number[])[],
    cells: readonly { page: number; box: Box; table?: readonly [number, number] }[],
  ) {
    this.lines = lines;
    this.stops = stops;
    this.lineStops = lineStops;
    const of = (page: number, box: Box | undefined, table: readonly [number, number] | undefined) =>
      (box && table ? [{ page, box, table: table.join(":") }] : []);
    this.cells = [...cells.flatMap((c) => of(c.page, c.box, c.table)), ...lines.flatMap((l) => of(l.page, l.cell, l.table))];
  }

  /** The line below (`down`) or above line `line`, for a caret at `x` across it, or null. */
  vertical(line: number, x: number, down: boolean): number | null {
    const around = this.tablesAround(line);
    const passed: string[] = [];
    const { page } = this.lines[line]!;
    const open = (l: number) => !passed.some((t) => this.inTable(l, t));
    for (const { table, box } of around) {
      // On in the cell, past a table in it that ends here.
      let to: number | null = null;
      for (const l of this.linesFrom(line, down)) {
        if (this.lines[l]!.page !== page) break;
        if (this.lineIn(l, page, box) && open(l)) {
          to = l;
          break;
        }
      }
      to ??= this.nextRow(line, table, box, x, down);
      if (to !== null) return this.enter(to, around, x, down);
      passed.push(table);
    }
    for (const l of this.linesFrom(line, down)) if (open(l)) return this.enter(l, around, x, down);
    return null;
  }

  /** The lines after line `line` in reading order, or before it, each where its stops start (or end). */
  private *linesFrom(line: number, down: boolean): Generator<number> {
    const own = this.lineStops[line]!;
    if (own.length === 0) return;
    let last = line;
    for (let i = down ? own[own.length - 1]! + 1 : own[0]! - 1; i >= 0 && i < this.stops.length; i += down ? 1 : -1) {
      const l = this.stops[i]!.line;
      if (l !== last) yield l;
      last = l;
    }
  }

  /** Whether line `line` stands in `box` of page `page`. */
  private lineIn(line: number, page: number, box: Box): boolean {
    const l = this.lines[line]!;
    const own = this.lineStops[line]!;
    if (l.page !== page || own.length === 0) return false;
    if (l.cell) {
      return box[0] - 0.01 <= l.cell[0] && l.cell[2] <= box[2] + 0.01 && box[1] - 0.01 <= l.cell[1] && l.cell[3] <= box[3] + 0.01;
    }
    const y = (l.top + l.bottom) / 2;
    if (y < box[1] || box[3] < y) return false;
    // Just after the start of its text, which may reach past the cell.
    const xs = own.map((i) => this.stops[i]!.x);
    const left = Math.min(...xs);
    const x = left + Math.min(NEAR, (Math.max(...xs) - left) / 2);
    return box[0] <= x && x <= box[2];
  }

  /** Whether line `line` stands in a cell of `table`. */
  private inTable(line: number, table: string): boolean {
    return this.cells.some((c) => c.table === table && this.lineIn(line, c.page, c.box));
  }

  /** The tables line `line` stands in, the innermost first, each with the largest box of the cell. */
  private tablesAround(line: number): { table: string; box: Box }[] {
    const out: { table: string; box: Box }[] = [];
    for (const { page, box, table } of this.cells) {
      if (!this.lineIn(line, page, box)) continue;
      const held = out.find((o) => o.table === table);
      if (!held) out.push({ table, box });
      else if (area(box) > area(held.box)) held.box = box;
    }
    return out.sort((a, b) => area(a.box) - area(b.box));
  }

  /** The first line in `box` in reading order, or the last going up. */
  private lineOf(page: number, box: Box, down: boolean): number | null {
    let best: number | null = null;
    const at = (l: number) => (down ? this.lineStops[l]![0]! : -this.lineStops[l]!.at(-1)!);
    this.lines.forEach((_, l) => {
      if (this.lineIn(l, page, box) && (best === null || at(l) < at(best))) best = l;
    });
    return best;
  }

  /** The line where the caret enters the row after the one of `cell`, a cell of `table` in which `line` stands, or null. */
  private nextRow(line: number, table: string, cell: Box, goal: number, down: boolean): number | null {
    const { page } = this.lines[line]!;
    const [left, top, right, bottom] = cell;
    const edge = Math.min(NEAR, (right - left) / 2);
    const x = Math.min(Math.max(goal, left + edge), right - edge);
    const under = (b: Box) => b[0] <= x && x <= b[2];
    const own = this.cells.filter((c) => c.table === table);
    // The nearest box of page `on` that has a line.
    const nearest = (on: number, take: (b: Box) => boolean) => {
      let best: { at: number; line: number; box: Box } | null = null;
      for (const { page: p, box } of own) {
        if (p !== on || !take(box)) continue;
        const at = down ? box[1] : -box[3];
        if (best !== null && at >= best.at) continue;
        const l = this.lineOf(on, box, down);
        if (l !== null) best = { at, line: l, box };
      }
      return best;
    };
    const below = (b: Box) => b[1] >= bottom - NEAR;
    const above = (b: Box) => b[3] <= top + NEAR;
    const next = nearest(page, (b) => under(b) && (down ? below(b) : above(b)));
    if (next) {
      // Another copy of the table, after text that follows this one.
      const [from, to] = down ? [bottom, next.box[1]] : [next.box[3], top];
      const between = this.lines.some((l, i) => {
        const middle = (l.top + l.bottom) / 2;
        return l.page === page && this.lineStops[i]!.length > 0 && from < middle && middle < to
          && l.left <= right && left <= l.right && !this.inTable(i, table);
      });
      return between ? null : next.line;
    }
    // The table goes on in the next column of text, from its top.
    const start = this.lineStops[line]![0]!;
    const further = (l: number | null) => l !== null
      && (down ? this.lineStops[l]![0]! > start : this.lineStops[l]![0]! < start);
    const beside = nearest(page, (b) => (down ? above(b) : below(b)) && !under(b) && further(this.lineOf(page, b, down)));
    if (beside) return beside.line;
    // Or on the next page, with no text of the file between.
    const pages = own.map((c) => c.page).filter((p) => (down ? p > page : p < page));
    if (pages.length === 0) return null;
    const on = nearest(down ? Math.min(...pages) : Math.max(...pages), under);
    if (!on) return null;
    const file = Number(table.split(":")[0]);
    const offsets = this.lines.flatMap((_, l) => (this.inTable(l, table) ? this.lineStops[l]! : []))
      .map((i) => this.stops[i]!).filter((s) => s.file === file).map((s) => s.offset);
    const first = offsets.reduce((a, b) => Math.min(a, b), Infinity);
    const last = offsets.reduce((a, b) => Math.max(a, b), -Infinity);
    const to = this.lineStops[on.line]![0]!;
    const between = this.stops.slice(Math.min(start, to), Math.max(start, to))
      .some((s) => s.file === file && (down ? s.offset > last : s.offset < first));
    return between ? null : on.line;
  }

  /** The line entered at `line` from a line in the cells `around`: in a table it was not in, that of the row's cell under `x`. */
  private enter(line: number, around: readonly { table: string }[], x: number, down: boolean): number {
    const seen = new Set(around.map((a) => a.table));
    for (;;) {
      const into = this.tablesAround(line).reverse().find((t) => !seen.has(t.table));
      if (!into) return line;
      seen.add(into.table);
      const { page } = this.lines[line]!;
      const side = down ? 1 : 3;
      let best: { away: number; line: number } | null = null;
      for (const { page: p, box, table } of this.cells) {
        if (table !== into.table || p !== page || Math.abs(box[side] - into.box[side]) > NEAR) continue;
        const away = Math.max(box[0] - x, x - box[2], 0);
        if (best !== null && away >= best.away) continue;
        const l = this.lineOf(page, box, down);
        if (l !== null) best = { away, line: l };
      }
      line = best?.line ?? line;
    }
  }
}
