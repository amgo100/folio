// The marks a page view draws over a drawing being edited, in the shape of
// `@folio/viewer`'s overlay (`Overlay`, `Mark`), so that a host hands them
// to its page as it hands the core's: the drawing's frame dashed, the
// selected part's bounds outlined, a square at each point a drag can
// write, a small cross at the drawing's own centre and a line at its
// baseline with a square to drag it by, while a label is dragged, where it goes, and a primitive being
// drawn as its bounds and points. Types only from the
// viewer: they are written here structurally, so this package depends on
// nothing.

import type { GraphicEditorState } from "./editor.ts";
import { BASELINE_REACH, toPage } from "./geometry.ts";
import type { PageRect } from "./types.ts";

/** A mark of `@folio/viewer`'s overlay that this package makes. */
export interface GraphicMark {
  kind: "handle";
  handle: "block" | "breadcrumb" | "snap";
  rect: PageRect;
  span: { source: bigint; instance: bigint };
  element: string;
}

/** The marks over one page: `@folio/viewer`'s `Overlay` for page `page`. */
export interface GraphicOverlay {
  page: number;
  overlay: { marks: GraphicMark[] };
}

/** Options of the marks. */
export interface GraphicOverlayOptions {
  /** The side of a point's square, in points. */
  handle?: number;
}

/** Half the length of the arms of the centre's cross, in points. */
const CROSS = 4;

const NONE = { source: 0n, instance: 0n };

/** The bounds of points on a page, or null for none. */
function bounds(points: { x: number; y: number }[]): PageRect | null {
  if (points.length === 0) return null;
  const xs = points.map((p) => p.x);
  const ys = points.map((p) => p.y);
  const x = Math.min(...xs), y = Math.min(...ys);
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y };
}

/** The corners of the box of a circle about `c` through `edge`. */
function circleBox(c: { x: number; y: number }, edge: { x: number; y: number }): { x: number; y: number }[] {
  const r = Math.hypot(edge.x - c.x, edge.y - c.y);
  return [{ x: c.x - r, y: c.y - r }, { x: c.x + r, y: c.y + r }];
}

/** The marks of the editor's state, or null where no drawing is open. */
export function graphicOverlay(state: GraphicEditorState, options: GraphicOverlayOptions = {}): GraphicOverlay | null {
  const g = state.graphic;
  if (!g) return null;
  const side = options.handle ?? 5;
  const square = (x: number, y: number): PageRect => ({ x: x - side / 2, y: y - side / 2, width: side, height: side });
  const marks: GraphicMark[] = [{ kind: "handle", handle: "breadcrumb", rect: g.frame, span: NONE, element: "draw" }];
  const own = (rect: PageRect) => marks.push({ kind: "handle", handle: "snap", rect, span: NONE, element: "draw" });
  if (g.center) {
    const { x, y } = g.center.page;
    own({ x: x - CROSS, y, width: 2 * CROSS, height: 0 });
    own({ x, y: y - CROSS, width: 0, height: 2 * CROSS });
  }
  if (g.baseline) {
    const { y } = g.baseline.page;
    const left = g.frame.x - BASELINE_REACH;
    own({ x: left, y, width: g.frame.width + 2 * BASELINE_REACH, height: 0 });
    if (g.baseline.draggable) own(square(left, y));
  }
  const part = state.selected !== null ? g.parts[state.selected] : undefined;
  if (part) {
    const box = bounds(part.outline);
    if (box) marks.push({ kind: "handle", handle: "breadcrumb", rect: box, span: NONE, element: part.element });
    if (part.labelBox) marks.push({ kind: "handle", handle: "breadcrumb", rect: part.labelBox, span: NONE, element: part.element });
    for (const p of part.points) {
      if (p.draggable) marks.push({ kind: "handle", handle: "snap", rect: square(p.page.x, p.page.y), span: NONE, element: part.element });
    }
  }
  // A primitive being drawn: its bounds, and a square at each point.
  const draft = state.draft;
  if (draft) {
    const points = draft.points.map((p) => toPage(g, p));
    const box = bounds(draft.kind === "circle" && points.length === 2 ? circleBox(points[0]!, points[1]!) : points);
    if (box && (box.width > 0 || box.height > 0)) {
      marks.push({ kind: "handle", handle: "breadcrumb", rect: box, span: NONE, element: draft.kind });
    }
    for (const p of points) marks.push({ kind: "handle", handle: "snap", rect: square(p.x, p.y), span: NONE, element: draft.kind });
  }
  const drag = state.drag;
  if (drag?.kind === "label") {
    marks.push({ kind: "handle", handle: "snap", rect: square(drag.to.x, drag.to.y), span: NONE, element: "label" });
  }
  return { page: g.page, overlay: { marks } };
}

/** What a status line says of the selected part: its element and classes, and the rule that styles it with where it is written. */
export function describePart(state: GraphicEditorState): string | null {
  const part = state.selected !== null ? state.graphic?.parts[state.selected] : undefined;
  if (!part) return null;
  const name = [part.element, ...part.classes].join(".");
  const rule = part.rules[0];
  if (!rule) return `${name}: no rule of the project's stylesheets styles it`;
  const where = rule.path ? ` (${rule.path})` : "";
  return `${name}: ${rule.selector}${where} sets ${rule.properties.join(", ")}`;
}
