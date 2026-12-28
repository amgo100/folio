// A drawing's coordinates and the page's, snapping, and what a pointer
// hits: the moves on a graphic as data, with no core. The coordinates,
// the snapping and `partAt` follow `folio::graphic::Graphic`, as
// `crates/folio-node/tests/it/editor_rules.rs` checks.

import type { Graphic, GraphicPart, PagePoint, PageRect } from "./types.ts";

/** Where a point of the drawing's coordinates stands on the page. */
export function toPage(graphic: Graphic, [x, y]: [number, number]): PagePoint {
  return { x: graphic.origin.x + x * graphic.unit[0], y: graphic.origin.y - y * graphic.unit[1] };
}

/** The drawing's coordinates of a point on the page. */
export function fromPage(graphic: Graphic, p: PagePoint): [number, number] {
  return [(p.x - graphic.origin.x) / graphic.unit[0], (graphic.origin.y - p.y) / graphic.unit[1]];
}

/** The nearest whole number, a half away from zero as the core rounds it: `Math.round` takes -0.5 to 0. */
const whole = (v: number) => Math.sign(v) * Math.round(Math.abs(v));

/** Rounds a coordinate as the core writes it: four decimal places. */
const tidy = (v: number) => whole(v * 10_000) / 10_000 + 0;

/** A point of the drawing's coordinates snapped to its grid, a point halfway to the line further from zero. */
export function snap(graphic: Graphic, [x, y]: [number, number]): [number, number] {
  const to = (v: number, d: number) => tidy(d > 0 ? whole(v / d) * d : v);
  return [to(x, graphic.grid[0]), to(y, graphic.grid[1])];
}

/** The distance from `p` to the segment from `a` to `b`. */
export function distance(p: PagePoint, a: PagePoint, b: PagePoint): number {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len = dx * dx + dy * dy;
  const t = len > 0 ? Math.min(1, Math.max(0, ((p.x - a.x) * dx + (p.y - a.y) * dy) / len)) : 0;
  return Math.hypot(a.x + t * dx - p.x, a.y + t * dy - p.y);
}

/** Whether a box, grown by `pad`, holds `p`. */
export function holds(r: PageRect, p: PagePoint, pad = 0): boolean {
  return p.x >= r.x - pad && p.x <= r.x + r.width + pad && p.y >= r.y - pad && p.y <= r.y + r.height + pad;
}

function segments(part: GraphicPart): [PagePoint, PagePoint][] {
  const o = part.outline;
  const out: [PagePoint, PagePoint][] = [];
  for (let i = 1; i < o.length; i++) out.push([o[i - 1]!, o[i]!]);
  if (part.closed && o.length > 2) out.push([o[o.length - 1]!, o[0]!]);
  return out;
}

function inside(part: GraphicPart, p: PagePoint): boolean {
  let odd = false;
  for (const [a, b] of segments(part)) {
    if (a.y > p.y !== b.y > p.y && p.x < a.x + ((p.y - a.y) / (b.y - a.y)) * (b.x - a.x)) odd = !odd;
  }
  return odd;
}

/** Whether a pointer at `p` selects a part: near its line, in its label's box, or inside its closed outline. */
export function hitsPart(part: GraphicPart, p: PagePoint, tolerance: number): boolean {
  if (part.labelBox && holds(part.labelBox, p, tolerance)) return true;
  const o = part.outline;
  if (o.length === 1) return distance(p, o[0]!, o[0]!) <= tolerance;
  if (segments(part).some(([a, b]) => distance(p, a, b) <= tolerance)) return true;
  return part.closed && inside(part, p);
}

/** The part a pointer at `p` selects: the last drawn of those it hits. */
export function partAt(graphic: Graphic, p: PagePoint, tolerance = 3): number | null {
  for (let i = graphic.parts.length - 1; i >= 0; i--) {
    if (hitsPart(graphic.parts[i]!, p, tolerance)) return i;
  }
  return null;
}

/** The draggable point of a part within `radius` of `p`, the nearest. */
export function pointAt(part: GraphicPart, p: PagePoint, radius = 5): number | null {
  let best: number | null = null;
  let near = radius;
  part.points.forEach((point, i) => {
    const d = Math.hypot(point.page.x - p.x, point.page.y - p.y);
    if (point.draggable && d <= near) {
      near = d;
      best = i;
    }
  });
  return best;
}

/** How far past a drawing's box the line of its baseline reaches at either side, in points: its grip is at the left end. */
export const BASELINE_REACH = 5;

/** Which of a drawing's own points is within `radius` of `p` and can be dragged: its centre, the grip of its baseline, or neither. */
export function ownAt(graphic: Graphic, p: PagePoint, radius = 5): "center" | "baseline" | null {
  const { center, baseline, frame } = graphic;
  if (center?.draggable && Math.hypot(p.x - center.page.x, p.y - center.page.y) <= radius) return "center";
  if (baseline?.draggable && Math.hypot(p.x - (frame.x - BASELINE_REACH), p.y - baseline.page.y) <= radius) return "baseline";
  return null;
}
