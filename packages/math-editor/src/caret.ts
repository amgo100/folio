// Where the structural math editor's caret is drawn on a page, from the
// caret map's data that `folio-node`'s `Project.pages` sends beside the
// pages (`CaretMap::to_json`), as `CaretMap::math_caret` and `math_hit`
// find it in the core.

import type { ByteRange } from "./types.ts";

/** The parts of a caret map's data that the math caret reads. */
export interface CaretMapData {
  paths: string[];
  lines: { page: number; top: number; bottom: number; left: number; right: number; size: number }[];
  segments: { line: number; file: number; start: number; end: number; left: number; right: number }[];
}

/** A caret drawn on a page, in points from its top-left corner. */
export interface DrawnCaret { page: number; x: number; y: number; height: number }

function segmentsOf(map: CaretMapData, path: string, formula: ByteRange) {
  const file = map.paths.indexOf(path);
  return map.segments.filter((s) => s.file === file && formula.start <= s.start && s.end <= formula.end);
}

/**
 * Where a caret at byte `offset` of the formula `formula` in the file at
 * `path` is drawn: at the left edge of the glyph whose node starts there,
 * else at the right edge of the one whose node ends there, else after the
 * nearest glyph before it, as in an empty slot, which draws nothing. As
 * tall as the glyph's line; null where the pages show none of the formula.
 */
export function mathCaretAt(map: CaretMapData, path: string, formula: ByteRange, offset: number): DrawnCaret | null {
  const segments = segmentsOf(map, path, formula);
  let found: { line: number; x: number } | null = null;
  const starting = segments.find((s) => s.start === offset);
  const ending = segments.find((s) => s.end === offset);
  if (starting) found = { line: starting.line, x: starting.left };
  else if (ending) found = { line: ending.line, x: ending.right };
  else {
    const before = segments
      .filter((s) => s.end <= offset)
      .sort((a, b) => b.end - a.end || b.right - a.right)[0];
    const after = segments
      .filter((s) => s.start >= offset)
      .sort((a, b) => a.start - b.start || a.left - b.left)[0];
    if (before) found = { line: before.line, x: before.right };
    else if (after) found = { line: after.line, x: after.left };
  }
  if (!found) return null;
  const line = map.lines[found.line]!;
  return { page: line.page, x: found.x, y: line.top, height: line.bottom - line.top };
}

/** The offset in a formula nearest a point on a page: the nearest edge of one of its glyphs, as a click places the caret. */
export function mathHit(map: CaretMapData, path: string, formula: ByteRange, page: number, x: number, y: number): number | null {
  let best: { key: [number, number]; offset: number } | null = null;
  for (const s of segmentsOf(map, path, formula)) {
    const line = map.lines[s.line]!;
    if (line.page !== page) continue;
    const dy = Math.max(line.top - y, y - line.bottom, 0);
    for (const [edge, offset] of [[s.left, s.start], [s.right, s.end]] as const) {
      const key: [number, number] = [dy, Math.abs(edge - x)];
      if (!best || key[0] < best.key[0] || (key[0] === best.key[0] && key[1] < best.key[1])) best = { key, offset };
    }
  }
  return best?.offset ?? null;
}
