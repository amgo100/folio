// The caret map of laid-out pages as the core sends it (`folio::caret::
// CaretMap`, serialised by its `to_json`), and the same moves on it: the
// stops a caret can stand at in reading order, up and down by line, a
// click's stop and the rectangles of a selection. The editor moves the
// caret here, on the host's side, without a call to the core per key; the
// arithmetic follows `crates/folio/src/caret.rs` step by step, so that a
// host and the core agree on every move, which `crates/folio-node/tests/
// it/editor_rules.rs` checks.

import { Rows } from "./rows.ts";
import { byteLength, graphemeAfter, sliceBytes, utf16At } from "./text.ts";

/** Words by UAX #29, for a double click: `don't` and `3.14` are one, `well-known` three with its hyphen. */
const words = new Intl.Segmenter(undefined, { granularity: "word" });

/**
 * A line of a page: runs of glyphs that share a baseline band, in points.
 * The line of an empty table cell or element body has `cell`, its box as
 * `[left, top, right, bottom]`, where a click finds it.
 */
export interface CaretLine {
  page: number;
  top: number;
  bottom: number;
  left: number;
  right: number;
  size: number;
  cell?: [number, number, number, number];
  /** The part of a table that holds an empty cell with this line, an index into the map's tables. */
  table?: number;
  /** Whether all of it shows text written for another place, as a running header does. */
  artifact?: boolean;
}

/** The part of a table on a page or in one of its columns of text. */
export interface TablePart {
  page: number;
  /** Its box, `[left, top, right, bottom]`. */
  box: [number, number, number, number];
  /** Where the table's grid is written, an index into the map's paths and bytes: one place for all the copies that a loop or a name makes of it. */
  file: number;
  start: number;
  end: number;
  /** Which of those copies it is of. */
  copy: string;
}

/** A place where a caret can stand. */
export interface CaretStop {
  /** The index of the page. */
  page: number;
  /** Its line, an index into the map's lines. */
  line: number;
  /** Where the caret is drawn across the page, in points from its left edge. */
  x: number;
  /** Its file, an index into the map's paths. */
  file: number;
  /** The byte offset in the file's text, at a grapheme boundary. */
  offset: number;
  /** Whether the text around it runs right to left. */
  rtl: boolean;
}

/** The stretch of a glyph between two neighbouring stops. */
export interface CaretSegment { line: number; file: number; start: number; end: number; left: number; right: number }

/**
 * Where a table cell that a page shows is written: the bytes between its
 * pipes or in the brackets of its `#cell[..]`, the spaces at its ends
 * included, and where the call of its grid starts, which tells its table.
 */
export interface CellPlace { page: number; file: number; start: number; end: number; grid: number }

/** A rectangle of a page: its left, top, right and bottom. */
type Box = readonly [number, number, number, number];

/** The caret map as JSON gives it. */
export interface CaretData {
  paths: string[];
  lines: CaretLine[];
  /** In reading order: a stop's index is its place here. */
  stops: CaretStop[];
  segments: CaretSegment[];
  /**
   * The boxes of table cells that hold text, as `[left, top, right,
   * bottom]`: a click in one stays out of the empty cells beside it. Each
   * with the part of a table that holds it, as a line's.
   */
  cells?: { page: number; box: [number, number, number, number]; table?: number }[];
  /** The parts of the tables that hold cells, a table's on one page in its order. */
  tables?: TablePart[];
  /**
   * The boxes that keep the space of content the variant leaves out, as a
   * paper's answer space: a click in one finds no stop.
   */
  spaces?: { page: number; box: [number, number, number, number] }[];
  /** Where the table cells are written, those that hold text and empty ones. */
  places?: CellPlace[];
}

/**
 * The pages whose caret maps a session asks a core for
 * (`folio::caret::CaretRequest`): each field adds pages.
 */
export interface CaretRequest {
  /** These pages. */
  pages?: number[];
  /** The page of the stop at a byte offset of a file, or else of the nearest, as `CaretMap.near` finds it. */
  at?: { path: string; offset: number };
  /** Every page that shows text between two bytes of a file. */
  range?: { path: string; start: number; end: number };
  /** This page and the nearest page with a stop on each side of it. */
  around?: number;
  /** The page of the first stop of the file at this path. */
  file?: string;
  /** The first page with a stop. */
  first?: boolean;
  /** The last page with a stop. */
  last?: boolean;
  /** Pages to leave out, as the session has their maps. */
  have?: number[];
}

/** The caret map of some pages, those without a stop among them. */
export interface CaretPages extends CaretData { pages: number[] }

/** Where a caret is drawn: its page, the top of it and its height, in points. */
export interface CaretBox { page: number; x: number; y: number; height: number }

/** A rectangle of a selection on a page, in points. */
export interface Area { page: number; x: number; y: number; width: number; height: number }

/**
 * The caret stops, lines and glyph segments of laid-out pages: of all of
 * them, or of those a session asked the core for (`pages`), when a move
 * from one page to the next holds only while the pages between are there.
 */
export class CaretMap {
  readonly paths: readonly string[];
  readonly lines: readonly CaretLine[];
  readonly stops: readonly CaretStop[];
  readonly segments: readonly CaretSegment[];
  /** The pages it is of, in order, or null for all the pages laid out. */
  readonly pages: readonly number[] | null;
  /** The boxes of table cells that hold text, by page. */
  readonly cells: readonly { page: number; box: [number, number, number, number]; table?: number }[];
  /** The parts of tables. */
  readonly tables: readonly TablePart[];
  /** The boxes that keep the space of content the variant leaves out, by page. */
  readonly spaces: readonly { page: number; box: [number, number, number, number] }[];
  /** Where the table cells are written, by page. */
  readonly places: readonly CellPlace[];
  /** Each line's stops in reading order. */
  private readonly lineStops: number[][];
  /** Its tables' cells, once Up or Down was asked for. */
  private rows: Rows | null = null;
  private readonly fileOf = new Map<string, number>();

  constructor(data: CaretData & { pages?: readonly number[] | null }) {
    this.pages = data.pages ?? null;
    this.paths = data.paths;
    this.lines = data.lines;
    this.stops = data.stops;
    this.segments = data.segments;
    this.cells = data.cells ?? [];
    this.tables = data.tables ?? [];
    this.spaces = data.spaces ?? [];
    this.places = data.places ?? [];
    this.lineStops = data.lines.map(() => []);
    data.stops.forEach((stop, i) => this.lineStops[stop.line]?.push(i));
    data.paths.forEach((path, i) => this.fileOf.set(path, i));
  }

  /** A map of no stops, as of pages that show no text. */
  static empty(): CaretMap {
    return new CaretMap({ paths: [], lines: [], stops: [], segments: [] });
  }

  /**
   * This map with the pages of `fresh` in place of its own of the same
   * numbers, or beside them. Only the pages `fresh` is of are taken from
   * it.
   */
  with(fresh: CaretPages): CaretMap {
    const taken = new Set(fresh.pages);
    const pages = this.pages ? [...new Set([...this.pages, ...taken])].sort((a, b) => a - b) : null;
    const paths = this.paths.slice();
    const files = fresh.paths.map((path) => {
      const i = paths.indexOf(path);
      return i < 0 ? paths.push(path) - 1 : i;
    });
    // The parts of tables, and where each of either map's went.
    const tables: TablePart[] = [];
    const oldTable = this.tables.map((t) => (taken.has(t.page) ? -1 : tables.push(t) - 1));
    const newTable = (fresh.tables ?? [])
      .map((t) => (taken.has(t.page) ? tables.push({ ...t, file: files[t.file]! }) - 1 : -1));
    const tabled = <T extends { table?: number }>(of: T, to: number[]): T =>
      (of.table === undefined ? of : { ...of, table: to[of.table]! });
    // Lines, stops and segments are in page order: each run of the new
    // ones of a page goes where the page's old ones were.
    const lines: CaretLine[] = [];
    const place = (from: readonly CaretLine[], keep: (page: number) => boolean) => from
      .map((line, i) => ({ line, i }))
      .filter(({ line }) => keep(line.page));
    const kept = place(this.lines, (page) => !taken.has(page));
    const added = place(fresh.lines, (page) => taken.has(page));
    const oldLine = new Map<number, number>();
    const newLine = new Map<number, number>();
    merge(kept, added, (l) => l.line.page, (l, fromFresh) => {
      (fromFresh ? newLine : oldLine).set(l.i, lines.push(tabled(l.line, fromFresh ? newTable : oldTable)) - 1);
    });
    const stops: CaretStop[] = [];
    merge(this.stops.filter((s) => !taken.has(s.page)), fresh.stops.filter((s) => taken.has(s.page)), (s) => s.page, (s, fromFresh) => {
      stops.push(fromFresh
        ? { ...s, line: newLine.get(s.line)!, file: files[s.file]! }
        : { ...s, line: oldLine.get(s.line)! });
    });
    const segments: CaretSegment[] = [];
    merge(
      this.segments.filter((g) => oldLine.has(g.line)),
      fresh.segments.filter((g) => newLine.has(g.line)),
      (g, fromFresh) => (fromFresh ? fresh.lines : this.lines)[g.line]!.page,
      (g, fromFresh) => {
        segments.push(fromFresh
          ? { ...g, line: newLine.get(g.line)!, file: files[g.file]! }
          : { ...g, line: oldLine.get(g.line)! });
      },
    );
    const cells = this.cells.filter((c) => !taken.has(c.page)).map((c) => tabled(c, oldTable))
      .concat((fresh.cells ?? []).filter((c) => taken.has(c.page)).map((c) => tabled(c, newTable)));
    const spaces = this.spaces.filter((c) => !taken.has(c.page))
      .concat((fresh.spaces ?? []).filter((c) => taken.has(c.page)));
    const places = this.places.filter((c) => !taken.has(c.page))
      .concat((fresh.places ?? []).filter((c) => taken.has(c.page)).map((c) => ({ ...c, file: files[c.file]! })));
    return new CaretMap({ paths, lines, stops, segments, cells, tables, spaces, places, pages });
  }

  /** Whether it holds page `page`. */
  has(page: number): boolean {
    return this.pages === null || this.pages.includes(page);
  }

  /** How many stops there are. */
  get length(): number {
    return this.stops.length;
  }

  /** The project path of a stop's file. */
  path(index: number): string | null {
    const stop = this.stops[index];
    return stop ? this.paths[stop.file] ?? null : null;
  }

  /** Where the caret at stop `index` is drawn: as tall as its line. */
  caret(index: number): CaretBox | null {
    const stop = this.stops[index];
    const line = stop && this.lines[stop.line];
    if (!stop || !line) return null;
    return { page: stop.page, x: stop.x, y: line.top, height: line.bottom - line.top };
  }

  /** The first stop in reading order at byte `offset` of the file at `path`, or null. */
  at(path: string, offset: number): number | null {
    const file = this.fileOf.get(path);
    if (file === undefined) return null;
    const i = this.stops.findIndex((s) => s.file === file && s.offset === offset);
    return i < 0 ? null : i;
  }

  /** Of the stops at byte `offset` of `path`, the one on page `page` nearest `y` down it, or else the first. */
  copyAt(path: string, offset: number, page: number, y: number): number | null {
    const file = this.fileOf.get(path);
    let best: number | null = null;
    let near = Infinity;
    this.stops.forEach((s, i) => {
      if (s.file !== file || s.offset !== offset) return;
      const line = this.lines[s.line]!;
      const off = s.page === page ? Math.max(line.top - y, y - line.bottom, 0) : Number.MAX_VALUE;
      if (off < near) [best, near] = [i, off];
    });
    return best;
  }

  /**
   * The stop at byte `offset` of `path`, or else the stop of that file
   * nearest after it, or the last before it: where a caret goes when its
   * offset shows no text, as after an edit that wrote markup.
   */
  near(path: string, offset: number): number | null {
    const exact = this.at(path, offset);
    if (exact !== null) return exact;
    const file = this.fileOf.get(path);
    if (file === undefined) return null;
    let before: number | null = null;
    let after: number | null = null;
    this.stops.forEach((s, i) => {
      if (s.file !== file) return;
      if (s.offset < offset && (before === null || s.offset >= this.stops[before]!.offset)) before = i;
      if (s.offset > offset && (after === null || s.offset < this.stops[after]!.offset)) after = i;
    });
    return after ?? before;
  }

  /** The boxes of the lines of text on page `page`, from their first stop to their last. */
  linesOn(page: number): { x: number; y: number; width: number; height: number }[] {
    return this.lines.flatMap((l, i) => {
      const xs = l.page === page ? this.lineStops[i]!.map((s) => this.stops[s]!.x) : [];
      if (xs.length === 0) return [];
      const x = Math.min(...xs);
      return [{ x, y: l.top, width: Math.max(...xs) - x, height: l.bottom - l.top }];
    });
  }

  /** The innermost table cell that byte `offset` of `path` is written in, or null. */
  cellAt(path: string, offset: number): CellPlace | null {
    const file = this.fileOf.get(path);
    let best: CellPlace | null = null;
    for (const c of this.places) {
      if (c.file !== file || offset < c.start || offset > c.end) continue;
      if (!best || c.end - c.start < best.end - best.start) best = c;
    }
    return best;
  }

  /**
   * The cells of `from`'s table written after it, in the order Tab goes
   * through them (with `back`, those before it, as Shift+Tab does).
   */
  cellsBeside(from: CellPlace, back: boolean): CellPlace[] {
    const table = this.table(from);
    // A pipe row's cell that holds a `#cell[..]` is that one.
    return table
      .filter((c) => (back ? c.end < from.start : c.start > from.end) && !table.some((d) => holds(c, d)))
      .sort((a, b) => (back ? b.start - a.start : a.start - b.start) || a.page - b.page);
  }

  /** The cell that `from`'s table stands in, or null. */
  cellAround(from: CellPlace): CellPlace | null {
    let around: CellPlace | null = null;
    for (const c of this.places) {
      if (c.file !== from.file || c.start > from.grid || c.end < from.end || c.grid === from.grid) continue;
      if (!around || holds(around, c)) around = c;
    }
    return around;
  }

  /** The cells of `from`'s table on the pages it holds. */
  table(from: CellPlace): CellPlace[] {
    return this.places.filter((c) => c.file === from.file && c.grid === from.grid);
  }

  /**
   * The last stop written in `cell`: of those at one offset, as a loop makes
   * them, the one of the copy that stop `here` is in, by its place among the
   * copies, or where they do not pair, the nearest to it.
   */
  lastIn(cell: CellPlace, here: number): number | null {
    const from = this.stops[here];
    const to = this.lastStops(cell);
    if (!from || to.length === 0) return null;
    const of = this.copies(from.file, from.offset);
    // A line's end and the next one's start are two stops at one offset.
    if (of.length % to.length === 0) return to[Math.floor(of.indexOf(here) * to.length / of.length)]!;
    const away = (i: number) => {
      const s = this.stops[i]!;
      return Math.abs(s.page - from.page) * 1e6 + Math.abs(this.lines[s.line]!.top - this.lines[from.line]!.top);
    };
    return to.reduce((a, b) => (away(b) < away(a) ? b : a));
  }

  /** Whether the pages it holds show a stop in `cell`: none in one of only a drawing, a note in it aside. */
  takesCaret(cell: CellPlace): boolean {
    return this.lastStops(cell).some((i) => this.boxesAround(i, cell).length > 0);
  }

  /** The stops at one offset, one for each copy of its text. */
  private copies(file: number, offset: number): number[] {
    return this.stops.flatMap((s, i) => (s.file === file && s.offset === offset ? [i] : []));
  }

  /** The last stop written in `cell`, in each of its copies. */
  private lastStops(cell: CellPlace): number[] {
    const within = this.stops.filter((s) => s.file === cell.file && s.offset >= cell.start && s.offset <= cell.end);
    // Not the text of a note in the cell, which stands outside the table.
    const inTable = within.filter((s) => {
      const line = this.lines[s.line]!;
      const y = (line.top + line.bottom) / 2;
      return this.cells.some(({ page, box }) => page === s.page && box[0] <= s.x && s.x <= box[2] && box[1] <= y && y <= box[3]);
    });
    const last = Math.max(-1, ...(inTable.length > 0 ? inTable : within).map((s) => s.offset));
    return last < 0 ? [] : this.copies(cell.file, last);
  }

  /**
   * The last stop of the table cell on page `page` that stands under the
   * left edge of `cell`, in which stop `from` stands, the nearest on that
   * page: any row's of the table, those a loop makes from one line too. Null
   * where the page has none that takes a caret.
   */
  under(from: number, cell: CellPlace, page: number): number | null {
    const own = this.boxesAround(from, cell)[0];
    if (!own) return null;
    const edge = own[0] + Math.min(1, (own[2] - own[0]) / 2);
    const later = page - this.stops[from]!.page;
    let best: { stop: number; top: number } | null = null;
    const table = this.table(cell);
    for (const c of table) {
      // A pipe row's cell that holds a `#cell[..]` is that one.
      if (c.page !== page || table.some((d) => holds(c, d))) continue;
      const stops = this.lastStops(c);
      // The cell itself going on over the page, not another copy of it.
      if (c.start === cell.start && stops.length < 2) continue;
      for (const stop of stops) {
        // Past the boxes of tables in the cell.
        const { page: on, offset } = this.stops[stop]!;
        const inner = new Set(this.places
          .filter((p) => p.file === c.file && p.grid !== c.grid && holds(c, p) && p.start <= offset && offset <= p.end)
          .map((p) => p.grid)).size;
        const box = on === page ? this.boxesAround(stop, c)[inner] : undefined;
        if (!box || box[0] > edge || box[2] < edge || (later === 0 && box[1] < own[3] - 1)) continue;
        if (this.otherCopy(from, stop, cell)) continue;
        // A row written before this one is below it as a loop makes it, or
        // in the whole table shown again, which stands apart.
        if (c.start <= cell.start
          && !(later === 0 ? this.joined(page, edge, own[3], box[1]) : this.goesOn(from, stop, cell))) continue;
        if (!best || box[1] < best.top) best = { stop, top: box[1] };
      }
    }
    return best?.stop ?? null;
  }

  /**
   * Whether stops `a` and `b`, in cells of the table that `cell` is of, stand
   * in different copies of it, as a loop or a name used twice makes them.
   */
  private otherCopy(a: number, b: number, cell: CellPlace): boolean {
    const copy = (stop: number) => this.tableRows().copyAround(this.stops[stop]!.line, cell.file, cell.grid);
    const [one, other] = [copy(a), copy(b)];
    return one !== null && other !== null && one !== other;
  }

  private tableRows(): Rows {
    return this.rows ??= new Rows(this.lines, this.stops, this.lineStops, this.cells, this.tables);
  }

  /** Whether table cells stand one on the other at `x` of page `page`, from `top` down to `bottom`. */
  private joined(page: number, x: number, top: number, bottom: number): boolean {
    const boxes = this.cells.filter((c) => c.page === page).map((c): Box => c.box)
      .concat(this.lines.flatMap((l) => (l.page === page && l.cell ? [l.cell] : [])))
      .filter((b) => b[0] <= x && x <= b[2]).sort((a, b) => a[1] - b[1]);
    let reached = top;
    for (const b of boxes) if (b[1] <= reached + 1) reached = Math.max(reached, b[3]);
    return reached >= bottom - 1;
  }

  /** Whether no text written after `cell`'s table is shown from stop `from` to stop `to`, on a later page. */
  private goesOn(from: number, to: number, cell: CellPlace): boolean {
    const end = Math.max(...this.table(cell).map((c) => c.end));
    return !this.stops.slice(from, to).some((s) => s.file === cell.file && s.offset > end);
  }

  /** The boxes of table cells around stop `stop`, which stands in `cell`, the smallest first. */
  private boxesAround(stop: number, cell: CellPlace): Box[] {
    const { page, line, file, offset } = this.stops[stop]!;
    const { top, bottom, cell: empty } = this.lines[line]!;
    // Just after the start of the cell's text on the line, as its ends may
    // stand on an edge that two cells share.
    const xs = this.lineStops[line]!.map((i) => this.stops[i]!)
      .filter((s) => s.file === file && s.offset >= cell.start && s.offset <= cell.end).map((s) => s.x);
    const left = Math.min(...xs);
    const x = left + Math.min(1, (Math.max(...xs) - left) / 2);
    const y = (top + bottom) / 2;
    const area = (b: Box) => (b[2] - b[0]) * (b[3] - b[1]);
    const around = this.cells.filter((c) => c.page === page).map((c) => c.box)
      .filter((b) => b[0] <= x && x <= b[2] && b[1] <= y && y <= b[3]);
    // The text of an empty cell goes at its start, or after its first space;
    // the box of an empty body in a cell (`#answer[]`) is not a cell's.
    const own = empty && this.places.some((p) => p.file === file && p.start <= offset && offset <= Math.min(p.end, p.start + 1));
    return (own ? [empty, ...around] : around).sort((a, b) => area(a) - area(b));
  }

  /** The stop after `index` in reading order. */
  next(index: number): number | null {
    return index + 1 < this.stops.length ? index + 1 : null;
  }

  /** The stop before `index` in reading order. */
  prev(index: number): number | null {
    return index >= 1 && index <= this.stops.length ? index - 1 : null;
  }

  /**
   * The stop on the line after stop `index`'s, nearest `x` across it. In a
   * table that is the cell's next line, then the cell under it, and from
   * the last row what follows the table (`Rows`).
   */
  down(index: number, x: number): number | null {
    return this.vertical(index, x, true)?.stop ?? null;
  }

  /** The stop on the line before stop `index`'s, nearest `x` across it. */
  up(index: number, x: number): number | null {
    return this.vertical(index, x, false)?.stop ?? null;
  }

  /**
   * The stop that `down` or `up` goes to, and the place across that `x` is
   * there: a table that goes on in another column of text takes it along.
   */
  vertical(index: number, x: number, down: boolean): { stop: number; x: number } | null {
    const stop = this.stops[index];
    if (!stop) return null;
    const to = this.tableRows().vertical(stop.line, x, down);
    const at = to && this.nearest(...to);
    return at === null ? null : { stop: at, x: to![1] };
  }

  /**
   * The stop to the right of stop `index` as the eye sees it, where the
   * Right arrow key moves a caret: the nearest stop of its line further
   * right, whichever way the text runs; from the line's right end, the
   * left end of the line after it in reading order where the line reads
   * left to right, and of the line before it where it reads right to left.
   */
  right(index: number): number | null {
    return this.across(index, true);
  }

  /** The stop to the left of stop `index` as the eye sees it, as `right` moves right. */
  left(index: number): number | null {
    return this.across(index, false);
  }

  private across(index: number, rightwards: boolean): number | null {
    const stop = this.stops[index];
    const own = stop && this.lineStops[stop.line];
    if (!stop || !own || own.length === 0) return null;
    // Stops a hair apart count as one place, so a key press always moves
    // the caret visibly.
    const gap = 0.01;
    let near: number | null = null;
    for (const i of own) {
      const x = this.stops[i]!.x;
      if (rightwards ? !(x > stop.x + gap) : !(x < stop.x - gap)) continue;
      if (near === null || (rightwards ? x < this.stops[near]!.x : x > this.stops[near]!.x)) near = i;
    }
    if (near !== null) return near;
    const rtl = this.stops[own[0]!]!.rtl;
    let neighbour: number;
    if (rightwards !== rtl) {
      const next = this.stops[own[own.length - 1]! + 1];
      if (!next) return null;
      neighbour = next.line;
    } else {
      if (own[0]! === 0) return null;
      neighbour = this.stops[own[0]! - 1]!.line;
    }
    // Entered from the side the caret leaves by, the first in reading
    // order of the stops that stand there.
    let edge: number | null = null;
    for (const i of this.lineStops[neighbour] ?? []) {
      const x = this.stops[i]!.x;
      if (edge === null || (rightwards ? x < this.stops[edge]!.x : x > this.stops[edge]!.x)) edge = i;
    }
    return edge;
  }

  /** The first stop of stop `index`'s line in reading order: where Home goes. */
  lineStart(index: number): number | null {
    const stop = this.stops[index];
    return stop ? this.lineStops[stop.line]?.[0] ?? null : null;
  }

  /** The last stop of stop `index`'s line in reading order: where End goes. */
  lineEnd(index: number): number | null {
    const stop = this.stops[index];
    const own = stop && this.lineStops[stop.line];
    return own && own.length > 0 ? own[own.length - 1]! : null;
  }

  /** The stop of a line nearest `x` across it, the first in reading order of equals. */
  private nearest(line: number, x: number): number | null {
    let best: number | null = null;
    let distance = Infinity;
    for (const i of this.lineStops[line] ?? []) {
      const d = Math.abs(this.stops[i]!.x - x);
      if (d < distance) {
        best = i;
        distance = d;
      }
    }
    return best;
  }

  /**
   * The stop nearest a point of page `page`, as a click places a caret: on
   * the line whose band holds the point (an empty table cell's or body's
   * line, a point anywhere in its box, and none in the box of a cell that
   * holds text), or else the nearest line, by how far down
   * and then across, the nearest of its stops across. Null in a box that
   * keeps the space of content the variant leaves out, off any line in it
   * (`inSpace`): text typed there is not of the text beside it.
   */
  hit(page: number, x: number, y: number): number | null {
    const distance = (low: number, high: number, at: number) => Math.max(low - at, at - high, 0);
    const inside = (c: [number, number, number, number]) => c[0] <= x && x <= c[2] && c[1] <= y && y <= c[3];
    const inFilled = this.cells.some((c) => c.page === page && inside(c.box));
    // Where the innermost cell that holds the point holds an empty body
    // too, only the lines in it take the click.
    type Box = [number, number, number, number];
    const within = (b: Box, c: Box) =>
      c[0] - 0.01 <= b[0] && b[2] <= c[2] + 0.01 && c[1] - 0.01 <= b[1] && b[3] <= c[3] + 0.01;
    // Sizes that differ by rounding alone are equal.
    const size = (b: Box) => [Math.round((b[3] - b[1]) * 1000), Math.round((b[2] - b[0]) * 1000)] as const;
    let own: Box | null = null;
    for (const { page: p, box } of this.cells) {
      if (p !== page || !inside(box)) continue;
      const [h, w] = size(box);
      const [ownH, ownW] = own === null ? [Infinity, Infinity] : size(own);
      if (h < ownH || (h === ownH && w < ownW)) own = box;
    }
    if (own !== null && !this.lines.some((l) => l.page === page && l.cell !== undefined && within(l.cell, own!))) own = null;
    let best = -1;
    let key: [number, number] = [Infinity, Infinity];
    this.lines.forEach((l, i) => {
      if (l.page !== page || (this.lineStops[i]?.length ?? 0) === 0) return;
      if (own !== null) {
        const middle = (l.top + l.bottom) / 2;
        // A long word's line may reach past the cell.
        const there = l.cell ? within(l.cell, own)
          : l.left <= own[2] && own[0] <= l.right && own[1] <= middle && middle <= own[3];
        if (!there) return;
      }
      // An empty cell's line takes a click anywhere in its box; a click in
      // the blank of a cell that holds text stays in that cell; elsewhere
      // it goes by how far the box is.
      const c = l.cell;
      const k: [number, number] =
        c === undefined
          ? [distance(l.top, l.bottom, y), distance(l.left, l.right, x)]
          : inside(c)
            ? [0, 0]
            : inFilled && own === null
              ? [Infinity, 0]
              : [distance(c[1], c[3], y), distance(c[0], c[2], x)];
      if (k[0] < key[0] || (k[0] === key[0] && k[1] < key[1])) {
        best = i;
        key = k;
      }
    });
    if (best < 0 || ((key[0] > 0 || key[1] > 0) && this.inSpace(page, x, y))) return null;
    return this.nearest(best, x);
  }

  /** Whether a point of page `page` is in a box that keeps the space of content the variant leaves out. */
  inSpace(page: number, x: number, y: number): boolean {
    return this.spaces.some(({ page: p, box: [left, top, right, bottom] }) =>
      p === page && left <= x && x <= right && top <= y && y <= bottom);
  }

  /**
   * The rectangles that show bytes `start` to `end` of the file at `path`
   * selected: per line, one for each stretch of neighbouring glyphs, in
   * page order and then from the top and from the left.
   */
  selection(path: string, start: number, end: number): Area[] {
    const file = this.fileOf.get(path);
    if (file === undefined) return [];
    const chosen = (s: CaretSegment) => s.file === file && start <= s.start && s.end <= end;
    const parts = this.segments.filter(chosen).map((s) => ({ line: s.line, left: s.left, right: s.right }));
    // Two stretches of a line are one rectangle where they touch, or where
    // nothing that is not selected stands between them, as the space
    // around a formula's symbols.
    const lines = new Set(parts.map((p) => p.line));
    const others = new Map<number, [number, number][]>();
    for (const s of this.segments) {
      if (!lines.has(s.line) || chosen(s)) continue;
      const list = others.get(s.line) ?? [];
      list.push([s.left, s.right]);
      others.set(s.line, list);
    }
    const apart = (line: number, from: number, to: number) => to - from >= 0.01
      && (others.get(line) ?? []).some(([left, right]) => right > from + 0.01 && left < to);
    parts.sort((a, b) => {
      const la = this.lines[a.line]!;
      const lb = this.lines[b.line]!;
      return la.page - lb.page || la.top - lb.top || a.line - b.line || a.left - b.left;
    });
    const out: { line: number; left: number; right: number }[] = [];
    for (const p of parts) {
      const last = out[out.length - 1];
      if (last && last.line === p.line && !apart(p.line, last.right, p.left)) last.right = Math.max(last.right, p.right);
      else out.push({ ...p });
    }
    return out.map(({ line, left, right }) => {
      const l = this.lines[line]!;
      return { page: l.page, x: left, y: l.top, width: right - left, height: l.bottom - l.top };
    });
  }

  /**
   * Whether every byte from `start` to `end` of `path` is text the pages
   * show as written, or what stands between such text within a block:
   * spaces, tabs and one line break, which the pages show as a space. What
   * Backspace and Delete may take without touching markup or joining
   * blocks.
   */
  shows(path: string, text: string, start: number, end: number): boolean {
    const file = this.fileOf.get(path);
    if (file === undefined || start >= end) return false;
    // Only glyphs whose whole text is among them: a number or a word that
    // a template writes stands for its element's whole call, from which a
    // part cut out would leave broken markup.
    const covered = this.segments
      .filter((s) => s.file === file && s.start >= start && s.end <= end && s.end > start)
      .map((s) => [s.start, s.end] as const)
      .sort((a, b) => a[0] - b[0]);
    const bytes = new TextEncoder().encode(text);
    // A gap between shown text: blanks and at most one line break, which
    // joins two lines of one paragraph, not a heading's or a list item's
    // line to the next, nor a line of an element call.
    const gap = (from: number, to: number) => {
      let breaks = 0;
      for (let i = from; i < to; i++) {
        const b = bytes[i];
        if (b === 0x0a) {
          breaks++;
          if (endsBlock(bytes, i)) return false;
        } else if (b !== 0x20 && b !== 0x09 && b !== 0x0d) return false;
      }
      return breaks <= 1;
    };
    let at = start;
    for (const [s, e] of covered) {
      if (s > at && !gap(at, Math.min(s, end))) return false;
      at = Math.max(at, e);
      if (at >= end) return true;
    }
    return gap(at, end);
  }

  /**
   * What the pages show of bytes `start` to `end` of `path`, as ranges in
   * order: only glyphs whose whole text is among them, as `shows` takes them.
   */
  shownIn(path: string, start: number, end: number): { start: number; end: number }[] {
    const file = this.fileOf.get(path);
    const parts = this.segments
      .filter((s) => s.file === file && s.start >= start && s.end <= end && s.end > s.start)
      .sort((a, b) => a.start - b.start);
    const out: { start: number; end: number }[] = [];
    for (const s of parts) {
      const last = out.at(-1);
      if (last && s.start <= last.end) last.end = Math.max(last.end, s.end);
      else out.push({ start: s.start, end: s.end });
    }
    return out;
  }

  /**
   * The bytes of the character the pages show nearest byte `offset` of
   * `path` on line `line`, before it or (`forward`) after it: the glyph
   * segment Backspace or Delete takes where markup stands between.
   */
  beside(path: string, offset: number, line: number | null, forward: boolean): { start: number; end: number } | null {
    const file = this.fileOf.get(path);
    if (file === undefined) return null;
    let best: CaretSegment | null = null;
    for (const s of this.segments) {
      if (s.file !== file || (line !== null && s.line !== line)) continue;
      if (forward ? s.start >= offset && (!best || s.start < best.start)
        : s.end <= offset && (!best || s.end > best.end)) best = s;
    }
    return best ? { start: best.start, end: best.end } : null;
  }

  /**
   * The glyph at a point of page `page`, a formula's among them, or beside
   * it by at most 4pt and above or below its line by at most `reach`: one
   * of a line that holds the point goes before one just above or below it.
   */
  glyphAt(page: number, x: number, y: number, reach: (line: CaretLine) => number = () => 2): CaretSegment | null {
    let best: CaretSegment | null = null;
    let near = [Infinity, Infinity];
    for (const s of this.segments) {
      const line = this.lines[s.line]!;
      if (line.page !== page) continue;
      const off = Math.max(line.top - y, y - line.bottom, 0);
      const away = Math.max(s.left - x, x - s.right, 0);
      if (this.paths[s.file] === undefined || off > reach(line) || away > 4) continue;
      if (off > near[0]! || (off === near[0] && away >= near[1]!)) continue;
      near = [off, away];
      best = s;
    }
    return best;
  }

  /** The glyph of stop `index`'s line nearest `x` across it, or null where the line shows none. */
  glyphNear(index: number, x: number): CaretSegment | null {
    const stop = this.stops[index];
    let best: CaretSegment | null = null;
    let near = Infinity;
    for (const s of this.segments) {
      if (!stop || s.line !== stop.line || s.file !== stop.file) continue;
      const away = Math.max(s.left - x, x - s.right, 0);
      if (away < near) [best, near] = [s, away];
    }
    return best;
  }

  /**
   * The bytes of the word a double click on the glyph at bytes `start` to
   * `end` of `path` selects, in its text as it stands: the word that holds
   * the glyph, a punctuation mark by itself, and for a space the word at
   * the caret's stop `beside` it. Only text the pages show as it is
   * written: null for a formula's symbols, the text a call or a template
   * writes and the dash of a `--`.
   */
  word(path: string, text: string, { start, end }: { start: number; end: number }, beside: number):
    { start: number; end: number } | null {
    const file = this.fileOf.get(path);
    if (file === undefined) return null;
    let found: { start: number; end: number } | null = null;
    if (/^\s+$/u.test(shownAs(sliceBytes(text, start, end)))) {
      const own = this.segments.filter((s) => s.file === file && s.end > s.start);
      const sides = [own.find((s) => s.end === start), own.find((s) => s.start === end)];
      if (beside === end) sides.reverse();
      for (const side of sides) found ??= side ? this.wordOf(file, text, side.start) : null;
    } else found = this.wordOf(file, text, start);
    // A formula's symbols have no stops between them.
    if (!found || this.at(path, found.start) === null || this.at(path, found.end) === null) return null;
    return found;
  }

  /** The word or the mark that holds the glyph at byte `offset`, null for a space. */
  private wordOf(file: number, text: string, offset: number): { start: number; end: number } | null {
    // No word goes on past its line of source, which is read once.
    const at = utf16At(text, offset);
    const head = text.lastIndexOf("\n", at - 1) + 1;
    const next = text.indexOf("\n", at);
    const bytes = new TextEncoder().encode(text.slice(head, next < 0 ? text.length : next));
    const from = offset - byteLength(text.slice(head, at));
    const written = (start: number, end: number) => decoder.decode(bytes.subarray(start - from, end - from));
    const glyphs = this.segments
      .filter((s) => s.file === file && s.start >= from && s.end <= from + bytes.length && s.end > s.start)
      .sort((a, b) => a.start - b.start || a.end - b.end);
    // The glyphs written side by side around it, each with where it starts in `run`.
    let parts: { start: number; end: number; index: number }[] = [];
    let run = "";
    let to = -1;
    const own = () => parts.find((p) => p.start <= offset && offset < p.end);
    for (const { start, end } of glyphs) {
      // Content the pages show twice.
      if (start < to) continue;
      const source = written(start, end);
      const shown = shownAs(source);
      const plain = graphemeAfter(shown, 0) === byteLength(shown);
      // A hyphen a break may insert (`-?`) is in the word.
      const soft = source === "-?";
      if (!soft && (!plain || (to >= 0 && start > to && written(to, start) !== "-?"))) {
        if (own()) break;
        parts = [];
        run = "";
      }
      to = end;
      if (soft || !plain) continue;
      parts.push({ start, end, index: run.length });
      run += shown;
    }
    const word = own() && words.segment(run).containing(own()!.index);
    if (!word || /^\s*$/u.test(word.segment)) return null;
    const inside = parts.filter((p) => p.index >= word.index && p.index < word.index + word.segment.length);
    return { start: inside[0]!.start, end: inside.at(-1)!.end };
  }

  /**
   * Bytes `start` to `end` of `path` as the pages show them: the text of
   * its glyph segments, a gap with a blank line between them a line
   * break, any other gap with a space or line break a space, and markup
   * left out.
   */
  shown(path: string, text: string, start: number, end: number): string {
    const file = this.fileOf.get(path);
    if (file === undefined) return "";
    const bytes = new TextEncoder().encode(text);
    const parts = this.segments
      .filter((s) => s.file === file && s.start >= start && s.end <= end)
      .sort((a, b) => a.start - b.start);
    let out = "";
    let at = -1;
    for (const s of parts) {
      if (s.start < at) continue;
      if (at >= 0 && s.start > at) {
        const gap = decoder.decode(bytes.subarray(at, s.start));
        let block = /\n[ \t\r]*\n/u.test(gap);
        for (let i = at; i < s.start && !block; i++) if (bytes[i] === 0x0a && endsBlock(bytes, i)) block = true;
        if (block) out += "\n";
        else if (/\s/u.test(gap)) out += " ";
      }
      // An escape shows the character it escapes.
      const written = decoder.decode(bytes.subarray(s.start, s.end));
      out += /^\\.$/su.test(written) ? written.slice(1) : written;
      at = s.end;
    }
    return out;
  }
}

/** The character a glyph's source shows: an escape the one it escapes, `~` a space that does not break. */
function shownAs(written: string): string {
  return written === "~" ? "\u00a0" : /^\\.$/su.test(written) ? written.slice(1) : written;
}

/** Whether cell `b` is written in cell `a`, which is longer. */
function holds(a: CellPlace, b: CellPlace): boolean {
  return a.start <= b.start && b.end <= a.end && a.end - a.start > b.end - b.start;
}

/** A caret map's data with the offsets in each file moved by `move`. */
export function moveCaret<T extends Pick<CaretMap, "paths" | "lines" | "stops" | "segments" | "cells" | "tables" | "spaces" | "places" | "pages"> | CaretPages>(
  map: T,
  move: (path: string, offset: number, bias?: "after" | "before") => number,
): CaretData & Pick<T, "pages"> {
  const at = (file: number, offset: number) => move(map.paths[file]!, offset);
  return {
    pages: map.pages,
    paths: map.paths.slice(),
    lines: map.lines.slice(),
    cells: (map.cells ?? []).slice(),
    tables: (map.tables ?? []).map((t) => ({
      ...t,
      start: move(map.paths[t.file]!, t.start, "before"),
      end: at(t.file, t.end),
    })),
    spaces: (map.spaces ?? []).slice(),
    places: (map.places ?? []).map((c) => ({
      ...c,
      start: move(map.paths[c.file]!, c.start, "before"),
      end: at(c.file, c.end),
      grid: at(c.file, c.grid),
    })),
    stops: map.stops.map((s) => ({ ...s, offset: at(s.file, s.offset) })),
    segments: map.segments.map((g) => ({ ...g, start: at(g.file, g.start), end: at(g.file, g.end) })),
  };
}

/** Visits two lists in page order as one, in page order. */
function merge<T>(old: readonly T[], fresh: readonly T[], page: (item: T, fresh: boolean) => number, visit: (item: T, fresh: boolean) => void): void {
  let i = 0;
  for (const item of fresh) {
    const at = page(item, true);
    while (i < old.length && page(old[i]!, false) < at) visit(old[i++]!, false);
    visit(item, true);
  }
  while (i < old.length) visit(old[i++]!, false);
}

const decoder = new TextDecoder();

/**
 * Whether the line break at byte `at` ends a block rather than a line of a
 * paragraph: the line before it or after it is a heading (`=`), a list,
 * enum or term item (`-`, `+`, `1.`, `/`), a table row (`|`) or starts
 * with a call (`#`). The markup's own rule, read from the text until the
 * core's caret map says which lines share a block.
 */
function endsBlock(bytes: Uint8Array, at: number): boolean {
  let start = at;
  while (start > 0 && bytes[start - 1] !== 0x0a) start--;
  let end = at + 1;
  while (end < bytes.length && bytes[end] !== 0x0a) end++;
  const marked = (line: string) => /^\s*(=+\s|[-+]\s|\d+\.\s|\/\s|\||#)/u.test(line);
  return marked(decoder.decode(bytes.subarray(start, at))) || marked(decoder.decode(bytes.subarray(at + 1, end)));
}
