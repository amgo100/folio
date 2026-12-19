// Drawing an editor's overlay of a page (SPEC §12.2, §12.4; #144): the
// caret, a selection, handles of elements with their names, snap targets,
// override markers, diagnostic marks and misspelled words' squiggles, as
// `folio_render::render_overlay` draws them, and the highlights of comments
// (#173), which only hosts make, on a canvas of its own over the page's, so
// that moving the caret draws the overlay again and never the page.

import { type AnyCanvas, type Context2D, context, css } from "./canvas.js";
import type { Mark, MarkSeverity, Overlay, Paint, Rect } from "./wire.js";

/** The colour of a selection's rectangles: a translucent blue (`folio_render::SELECTION`). */
export const SELECTION: Paint = { r: 0x33, g: 0x88, b: 0xff, a: 0x55 };
/** The colour of the caret, handles and their grips (`folio_render::ACCENT`). */
export const ACCENT: Paint = { r: 0x1a, g: 0x5f, b: 0xd0, a: 0xff };
/** The colour of an override marker (`folio_render::OVERRIDE`). */
export const OVERRIDE: Paint = { r: 0xe0, g: 0x8a, b: 0x00, a: 0xff };
/** The colour of a misspelled word's squiggle (`folio_render::MISSPELLING`). */
export const MISSPELLING: Paint = { r: 0xe0, g: 0x30, b: 0x60, a: 0xff };
/** The colour of a comment's highlight: a translucent yellow. */
export const COMMENT: Paint = { r: 0xff, g: 0xc8, b: 0x00, a: 0x48 };
/** The colour of the highlight of the comment a panel shows. */
export const COMMENT_CHOSEN: Paint = { r: 0xff, g: 0xa8, b: 0x00, a: 0x88 };
/** The width of the bar beside an element a comment is on, in points. */
const COMMENT_BAR = 3;
/** The colour of each severity's marks (`folio_render::Severity::color`). */
export const SEVERITY: Record<MarkSeverity, Paint> = {
  error: { r: 0xd0, g: 0x1f, b: 0x1f, a: 0xff },
  warning: { r: 0xc8, g: 0x8a, b: 0x00, a: 0xff },
  info: { r: 0x1a, g: 0x5f, b: 0xd0, a: 0xff },
};

/** The side of a handle's grip, in points. */
const GRIP = 6;
/** The thickness of a handle's outline and of a snap target's line, in points. */
const OUTLINE = 1;
/** The size of an element's name beside its handle, in CSS pixels. */
const LABEL_SIZE = 11;

/** How an overlay is drawn. */
export interface OverlayOptions {
  /** Whether a block handle shows its element's name above it: true when left out. */
  labels?: boolean;
  /** The font of the names, as CSS, without its size: `sans-serif` when left out. */
  labelFont?: string;
  /** Canvas pixels per CSS pixel, for the names' size: 1 when left out. */
  pixelRatio?: number;
}

/**
 * Draws an overlay's marks on a context at `scale` canvas pixels per
 * point, over what it holds.
 */
export function drawOverlay(ctx: Context2D, overlay: Overlay, scale: number,
  options: OverlayOptions = {}): void {
  ctx.save();
  ctx.setTransform(scale, 0, 0, scale, 0, 0);
  for (const mark of overlay.marks) drawMark(ctx, mark, scale);
  if (options.labels ?? true) {
    const ratio = options.pixelRatio ?? 1;
    for (const mark of overlay.marks) {
      if (mark.kind === "handle" && mark.handle === "block" && mark.element) {
        label(ctx, mark.rect, mark.element, scale, ratio, options.labelFont ?? "sans-serif");
      }
    }
  }
  ctx.restore();
}

function drawMark(ctx: Context2D, mark: Mark, scale: number): void {
  switch (mark.kind) {
    case "caret": {
      // One pixel wide at least, centred on its place.
      const width = Math.max(1 / scale, 0.75);
      fill(ctx, { x: mark.x - width / 2, y: mark.y, width, height: mark.height }, ACCENT);
      return;
    }
    case "selection":
      fill(ctx, mark.rect, SELECTION);
      return;
    case "handle": {
      const r = mark.rect;
      switch (mark.handle) {
        case "block":
          outline(ctx, r, null);
          fill(ctx, { x: r.x - GRIP / 2, y: r.y - GRIP / 2, width: GRIP, height: GRIP }, ACCENT);
          return;
        case "breadcrumb":
          outline(ctx, r, [3, 2]);
          return;
        case "drag": {
          const h = Math.min(r.height, 2 * GRIP);
          const top = r.y + Math.max(0, r.height - 2 * GRIP) / 2;
          fill(ctx, { x: r.x - GRIP - 2, y: top, width: GRIP, height: h }, ACCENT);
          return;
        }
        case "snap": {
          const w = Math.max(r.width, OUTLINE), h = Math.max(r.height, OUTLINE);
          fill(ctx, { x: r.x - (w - r.width) / 2, y: r.y - (h - r.height) / 2, width: w, height: h }, ACCENT);
          return;
        }
      }
      return;
    }
    case "override":
      fill(ctx, { x: mark.rect.x - 4, y: mark.rect.y, width: 2, height: mark.rect.height }, OVERRIDE);
      return;
    case "diagnostic":
      squiggle(ctx, mark.rect, SEVERITY[mark.severity]);
      return;
    case "misspelling":
      squiggle(ctx, mark.rect, MISSPELLING);
      return;
    case "comment": {
      const paint = mark.chosen ? COMMENT_CHOSEN : COMMENT;
      // Text is highlighted; an element's box gets a bar at its left, so
      // that its content stays readable.
      if (mark.glyphs) fill(ctx, mark.rect, paint);
      else fill(ctx, { x: mark.rect.x - COMMENT_BAR - 3, y: mark.rect.y, width: COMMENT_BAR, height: mark.rect.height }, paint);
      return;
    }
    case "unknown":
      return;
  }
}

function fill(ctx: Context2D, r: Rect, color: Paint): void {
  ctx.fillStyle = css(color);
  ctx.fillRect(r.x, r.y, r.width, r.height);
}

function outline(ctx: Context2D, r: Rect, dash: number[] | null): void {
  // Outside the box, so that the outline covers none of its content.
  ctx.strokeStyle = css(ACCENT);
  ctx.lineWidth = OUTLINE;
  ctx.setLineDash(dash ?? []);
  const half = OUTLINE / 2;
  ctx.strokeRect(r.x - half, r.y - half, r.width + OUTLINE, r.height + OUTLINE);
  ctx.setLineDash([]);
}

// A wavy line under a box, as editors mark a diagnostic.
function squiggle(ctx: Context2D, r: Rect, color: Paint): void {
  const step = 2, depth = 1.5;
  const y = r.y + r.height + 1;
  ctx.strokeStyle = css(color);
  ctx.lineWidth = OUTLINE;
  ctx.setLineDash([]);
  ctx.beginPath();
  ctx.moveTo(r.x, y);
  let x = r.x;
  let down = true;
  while (x < r.x + r.width) {
    x = Math.min(x + step, r.x + r.width);
    ctx.lineTo(x, down ? y + depth : y);
    down = !down;
  }
  ctx.stroke();
}

// An element's name in a tab above the top-left corner of its box, in
// CSS pixels whatever the scale.
function label(ctx: Context2D, r: Rect, text: string, scale: number, ratio: number, font: string): void {
  const size = (LABEL_SIZE * ratio) / scale;
  const pad = (3 * ratio) / scale;
  ctx.font = `${size}px ${font}`;
  const width = ctx.measureText(text).width + 2 * pad;
  const height = size + 2 * pad;
  const x = r.x - OUTLINE;
  const y = Math.max(0, r.y - OUTLINE - height);
  fill(ctx, { x, y, width, height }, ACCENT);
  ctx.fillStyle = "#fff";
  ctx.textBaseline = "top";
  ctx.fillText(text, x + pad, y + pad);
}

/**
 * An overlay drawn on a canvas of its own, as large as its page's: for a
 * host that stacks it over the page's canvas, so that a new overlay draws
 * it again and not the page.
 */
export class OverlayView {
  /** The overlay shown, or null for none. */
  overlay: Overlay | null = null;

  constructor(readonly canvas: AnyCanvas, private readonly options: OverlayOptions = {}) {}

  /**
   * Draws the overlay of a page `width` × `height` points at `scale`
   * canvas pixels per point, clearing what it showed before.
   */
  draw(width: number, height: number, scale: number): void {
    const w = Math.max(1, Math.round(width * scale));
    const h = Math.max(1, Math.round(height * scale));
    if (this.canvas.width !== w) this.canvas.width = w;
    if (this.canvas.height !== h) this.canvas.height = h;
    const ctx = context(this.canvas);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, w, h);
    if (this.overlay) drawOverlay(ctx, this.overlay, scale, this.options);
  }
}
