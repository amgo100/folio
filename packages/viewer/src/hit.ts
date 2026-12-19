// Hit-testing on display lists and their span maps (SPEC §12.2): which
// items and glyphs a point of a page shows, topmost first, and the source
// node of what it shows, for a host to resolve to a place in a file (as the
// preview's server does for a click) or to select. The geometry is that of
// `folio_render::DisplayList::hit`, in the same `f32` arithmetic, so that a
// viewer and the core agree on what a point shows.

import { type DisplayList, type GlyphSpan, type Rect, type Segment, type Span, spanMap } from "./wire.js";

/** An item that a point is in: its index in the list, and the glyph's index for a glyph run. */
export interface Hit { item: number; glyph: number | null }

/** What a point shows: the topmost hit with a source, with its span-map entries. */
export interface SourceHit extends Hit {
  /** The item's span. */
  span: Span;
  /** For a glyph, its entry: the node whose text it shows and those bytes. */
  glyphSpan: GlyphSpan | null;
  /** The node: the glyph's for a glyph, else the item's. Never `0n`. */
  source: bigint;
}

const f32 = Math.fround;

const inRect = (r: Rect, x: number, y: number): boolean =>
  x >= r.x && x <= f32(r.x + r.width) && y >= r.y && y <= f32(r.y + r.height);

/** The bounds of a path's points, control points included. */
export function pathBounds(segments: Segment[]): Rect | null {
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const seg of segments) {
    for (let i = 1; i < seg.length; i++) {
      const p = seg[i] as { x: number; y: number };
      x0 = Math.min(x0, p.x); y0 = Math.min(y0, p.y);
      x1 = Math.max(x1, p.x); y1 = Math.max(y1, p.y);
    }
  }
  if (x0 === Infinity) return null;
  return { x: x0, y: y0, width: f32(x1 - x0), height: f32(y1 - y0) };
}

/**
 * The items whose box contains a point, in points from the page's top-left
 * corner, topmost first: glyphs by the box from their pen position to the
 * next, a font size high above the baseline and a quarter of it below;
 * paths by the bounds of their points, widened by as far as their stroke
 * reaches; frames, images and fragments' boxes by their box.
 */
export function hitTest(list: DisplayList, x: number, y: number): Hit[] {
  const hits: Hit[] = [];
  if (!(Number.isFinite(x) && Number.isFinite(y))) return hits;
  x = f32(x);
  y = f32(y);
  for (let index = list.items.length - 1; index >= 0; index--) {
    const item = list.items[index];
    switch (item.kind) {
      case "glyphs": {
        const pens: number[] = [];
        let pen = item.origin.x;
        for (const g of item.glyphs) {
          pens.push(pen);
          pen = f32(pen + g.advance);
        }
        for (let g = item.glyphs.length - 1; g >= 0; g--) {
          const glyph = item.glyphs[g];
          // `pen + dx - dx`, as the core computes it from the placed glyph.
          const start = f32(f32(pens[g] + glyph.dx) - glyph.dx);
          const area = {
            x: Math.min(start, f32(start + glyph.advance)),
            y: f32(item.origin.y - item.size),
            width: Math.abs(glyph.advance),
            height: f32(item.size * 1.25),
          };
          if (inRect(area, x, y)) hits.push({ item: index, glyph: g });
        }
        break;
      }
      case "path": {
        const s = item.stroke;
        // A stroke reaches half its width past the path, and a miter join
        // up to the miter limit times that.
        let reach = 0;
        if (s) {
          const half = f32(Math.abs(s.thickness) / 2);
          reach = s.join === "miter" ? f32(half * Math.max(s.miterLimit, 1)) : half;
        }
        const b = pathBounds(item.segments);
        if (b && inRect({
          x: f32(b.x - reach), y: f32(b.y - reach),
          width: f32(b.width + f32(2 * reach)), height: f32(b.height + f32(2 * reach)),
        }, x, y)) hits.push({ item: index, glyph: null });
        break;
      }
      case "frame": case "box": case "image":
        if (inRect(item.rect, x, y)) hits.push({ item: index, glyph: null });
        break;
      default:
        break;
    }
  }
  return hits;
}

/**
 * What a point shows (the preview's source sync, SPEC §12.2): the topmost
 * glyph or item at the point whose node is known, a glyph by the node and
 * bytes of the text it shows, any other item by its node. Null where the
 * point shows no source, or the list has no span map.
 */
export function sourceAt(list: DisplayList, x: number, y: number): SourceHit | null {
  const hits = hitTest(list, x, y);
  if (hits.length === 0) return null;
  const spans = spanMap(list);
  if (!spans) return null;
  for (const hit of hits) {
    const entry = spans.items[hit.item];
    if (!entry) continue;
    const glyphSpan = hit.glyph === null ? null : entry.glyphs[hit.glyph] ?? null;
    const source = glyphSpan ? glyphSpan.source : entry.span.source;
    if (source !== 0n) return { ...hit, span: entry.span, glyphSpan, source };
  }
  return null;
}

/**
 * The areas of a list that show a node, in points: each glyph's box whose
 * node is `source` and whose bytes meet `bytes` (`[start, end)`; any bytes
 * when left out), and the box of each other item made from that node. What
 * a viewer marks when a host reveals a place (SPEC §12.2).
 */
export function areasOf(list: DisplayList, source: bigint, bytes?: [number, number]): Rect[] {
  const spans = spanMap(list);
  if (!spans) return [];
  const areas: Rect[] = [];
  const meets = (b: [number, number]) => !bytes
    || (b[0] < bytes[1] && bytes[0] < b[1]) || (b[0] === b[1] && b[0] >= bytes[0] && b[0] <= bytes[1]);
  list.items.forEach((item, i) => {
    const entry = spans.items[i];
    if (!entry) return;
    if (item.kind === "glyphs") {
      let pen = item.origin.x;
      item.glyphs.forEach((g, k) => {
        const s = entry.glyphs[k];
        if (s && s.source === source && meets(s.bytes)) {
          areas.push({
            x: Math.min(pen, pen + g.advance), y: item.origin.y - item.size,
            width: Math.abs(g.advance), height: item.size * 1.25,
          });
        }
        pen = f32(pen + g.advance);
      });
    } else if (entry.span.source === source && !bytes) {
      if (item.kind === "frame" || item.kind === "box" || item.kind === "image") areas.push(item.rect);
      else if (item.kind === "path") {
        const b = pathBounds(item.segments);
        if (b) areas.push(b);
      }
    }
  });
  return areas;
}
