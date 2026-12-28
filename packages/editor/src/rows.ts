// Up and down through tables (#2027): from a line of a cell the caret goes
// to the cell's next line, then to the cell under it, on in the table's next
// column of text or page too, and from the last row to the text after the
// table, where reading order would go to the cell beside. It follows `crates/folio/src/caret/rows.rs` step by step.

import type { CaretLine, CaretStop, TablePart } from "./caret.ts";

/** A rectangle of a page: its left, top, right and bottom. */
type Box = readonly [number, number, number, number];
/** A cell's box, and the part of a table that holds it. */
interface Cell { box: Box; part: number }

/** How far apart edges of cells that meet may stand. */
const NEAR = 1;

const area = (b: Box) => (b[2] - b[0]) * (b[3] - b[1]);

/** The lines and cells of a caret map, as Up and Down go through them. */
export class Rows {
  private readonly cells: Cell[];
  private readonly tables: readonly TablePart[];
  private readonly lines: readonly CaretLine[];
  private readonly stops: readonly CaretStop[];
  private readonly lineStops: readonly (readonly number[])[];

  constructor(
    lines: readonly CaretLine[],
    stops: readonly CaretStop[],
    lineStops: readonly (readonly number[])[],
    cells: readonly { box: Box; table?: number }[],
    tables: readonly TablePart[],
  ) {
    this.lines = lines;
    this.stops = stops;
    this.lineStops = lineStops;
    this.tables = tables;
    const of = (box: Box | undefined, part: number | undefined) => (box && part !== undefined ? [{ box, part }] : []);
    this.cells = [...cells.flatMap((c) => of(c.box, c.table)), ...lines.flatMap((l) => of(l.cell, l.table))];
  }

  /**
   * The line below (`down`) or above line `line`, for a caret at `x` across
   * it, and the place across that `x` is there, or null.
   */
  vertical(line: number, x: number, down: boolean): [line: number, x: number] | null {
    const around = this.tablesAround(line);
    const passed: number[] = [];
    const { page } = this.lines[line]!;
    const open = (l: number) => !passed.some((p) => this.inTable(l, p));
    const enter = (to: number, at: number): [number, number] => [this.enter(to, around, at, down), at];
    for (const { part, box } of around) {
      // On in the cell, past a table in it that ends here.
      for (const l of this.linesFrom(line, down)) {
        if (this.lines[l]!.page !== page) break;
        if (this.lineIn(l, page, box) && open(l)) return enter(l, x);
      }
      const next = this.nextRow(part, box, x, down);
      if (next) return enter(...next);
      passed.push(part);
    }
    const outer = passed.at(-1);
    if (outer !== undefined && this.copied(outer)) {
      const to = this.beyond(line, outer, down);
      return to === null ? null : enter(to, x);
    }
    for (const l of this.linesFrom(line, down)) if (open(l)) return enter(l, x);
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

  /** Whether parts `a` and `b` are of one table, the same copy of it. */
  private sameTable(a: number, b: number): boolean {
    const [one, other] = [this.tables[a]!, this.tables[b]!];
    return one.grid === other.grid && one.copy === other.copy;
  }

  /** Whether the pages show other copies of the table of `part`. */
  private copied(part: number): boolean {
    const own = this.tables[part]!;
    return this.tables.some((t) => t.grid === own.grid && t.copy !== own.copy);
  }

  /** Whether line `line` stands in the table that `part` is of. */
  private inTable(line: number, part: number): boolean {
    return this.tables.some((t, p) => this.lineIn(line, t.page, t.box) && this.sameTable(p, part));
  }

  /** The parts of tables line `line` stands in, the innermost first, each with the largest box of the cell. */
  private tablesAround(line: number): { part: number; box: Box }[] {
    const out: { part: number; box: Box }[] = [];
    for (const { box, part } of this.cells) {
      if (!this.lineIn(line, this.tables[part]!.page, box)) continue;
      const held = out.find((o) => o.part === part);
      if (!held) out.push({ part, box });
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

  /**
   * The line where the caret enters the row after that of `cell`, which
   * stands in `part`: in the cell under `x`, further down the part or in the
   * table's next, and the place across it that `x` is there; or null.
   */
  private nextRow(part: number, cell: Box, x: number, down: boolean): [number, number] | null {
    const [left, top, right, bottom] = cell;
    const edge = Math.min(NEAR, (right - left) / 2);
    const own = Math.min(Math.max(x, left + edge), right - edge);
    // In page order: a map put together page by page holds them in any.
    const before = (a: number, b: number) => this.tables[a]!.page - this.tables[b]!.page || a - b;
    const parts = this.tables.map((_, p) => p)
      .filter((p) => this.sameTable(p, part) && (down ? before(p, part) >= 0 : before(p, part) <= 0))
      .sort((a, b) => (down ? before(a, b) : before(b, a)));
    for (const p of parts) {
      const { page, box: whole } = this.tables[p]!;
      const shift = whole[0] - this.tables[part]!.box[0];
      const at = own + shift;
      let best: { edge: number; line: number } | null = null;
      for (const { box: b, part: held } of this.cells) {
        if (held !== p || b[0] > at || at > b[2]) continue;
        if (p === part && !(down ? b[1] >= bottom - NEAR : b[3] <= top + NEAR)) continue;
        const near = down ? b[1] : -b[3];
        if (best !== null && near >= best.edge) continue;
        const l = this.lineOf(page, b, down);
        if (l !== null) best = { edge: near, line: l };
      }
      if (best) return [best.line, x + shift];
    }
    return null;
  }

  /**
   * The line after the table of `part`, or before it, as the pages show
   * them: reading order goes through the copies of a table together. That
   * is the nearest further down its column of text, or else the first of the
   * text beside it or on a later page. On its own page only what `line`
   * comes before in reading order counts, and the copies, so that the caret
   * never goes round.
   */
  private beyond(line: number, part: number, down: boolean): number | null {
    const { page, grid, box: [left, top, right, bottom] } = this.tables[part]!;
    const from = this.lineStops[line]![0]!;
    const copy = (i: number) => this.tables.some((t) => t.grid === grid && this.lineIn(i, t.page, t.box));
    let best: { key: [number, number, number]; line: number } | null = null;
    this.lines.forEach((l, i) => {
      if (this.lineStops[i]!.length === 0 || l.artifact || this.inTable(i, part)) return;
      const middle = (l.top + l.bottom) / 2;
      const away = down ? l.page - page : page - l.page;
      if (away < 0) return;
      const under = (down ? middle >= bottom : middle <= top) && l.left <= right && left <= l.right;
      const beside = down ? l.left >= right : l.right <= left;
      const first = this.lineStops[i]![0]!;
      const further = down ? first > from : first < from;
      if (away === 0 && (!(under || beside) || !(further || copy(i)))) return;
      const key: [number, number, number] = [away, away === 0 && !under ? 1 : 0, down ? middle : -middle];
      const held = best?.key;
      const differs = held ? key.findIndex((k, n) => k !== held[n]) : 0;
      if (!held || (differs >= 0 && key[differs]! < held[differs]!)) best = { key, line: i };
    });
    return (best as { line: number } | null)?.line ?? null;
  }

  /** The line entered at `line` from a line in the cells `around`: in a table it was not in, that of the row's cell under `x`. */
  private enter(line: number, around: readonly { part: number }[], x: number, down: boolean): number {
    const seen = around.map((a) => a.part);
    for (;;) {
      const into = this.tablesAround(line).reverse().find((t) => !seen.some((s) => this.sameTable(s, t.part)));
      if (!into) return line;
      seen.push(into.part);
      const { page } = this.tables[into.part]!;
      const side = down ? 1 : 3;
      let best: { away: number; line: number } | null = null;
      for (const { box, part } of this.cells) {
        if (part !== into.part || Math.abs(box[side] - into.box[side]) > NEAR) continue;
        const away = Math.max(box[0] - x, x - box[2], 0);
        if (best !== null && away >= best.away) continue;
        const l = this.lineOf(page, box, down);
        if (l !== null) best = { away, line: l };
      }
      line = best?.line ?? line;
    }
  }
}
