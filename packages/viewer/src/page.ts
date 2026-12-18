// The headless core of a page view: one display list drawn on one canvas
// at a scale, keeping its last frame without holes while the next waits for
// glyphs or images (SPEC §12.2). It handles no input and no transport.

import { type AnyCanvas, createCanvas, context } from "./canvas.js";
import { drawList, type Resources } from "./draw.js";
import type { DisplayList } from "./wire.js";

/** The most pixels a page's canvas holds; past it, a page is drawn at a lower resolution. */
export const MAX_CANVAS_PIXELS = 16 * 1024 * 1024;
/** How long a page keeps its last frame without holes while the next waits, in ms. */
export const SHOW_AFTER = 1000;

/** What a call of `PageView.draw` showed. */
export interface Painted {
  /** Whether the canvas shows the current list. */
  current: boolean;
  /** Whether the frame shown has holes: glyphs or images not here yet. */
  holes: boolean;
  /** Whether the frame shown is exact: no holes, no glyph from another offset. */
  exact: boolean;
  /**
   * Whether this call showed a frame with holes before `SHOW_AFTER` ran
   * out: on a canvas that had no frame without holes to keep, or a fault.
   */
  early: boolean;
  /** Whether the list has images, which the view must draw again when one is ready. */
  images: boolean;
}

/** One page or step drawn on one canvas. */
export class PageView {
  /** The list shown, or null before the first. */
  list: DisplayList | null = null;
  private scratch: AnyCanvas | null = null;
  private shown: string | null = null;
  private shownList: DisplayList | null = null;
  private shownHoles = false;
  private waitingSince = 0;
  private lateTimer: ReturnType<typeof setTimeout> | 0 = 0;

  /**
   * A view drawing on `canvas` with `resources`; `redraw` is called when a
   * frame kept for a while should be drawn again with what it has. Frames
   * are drawn on `scratch` first: views that draw one after another, as a
   * viewer's pages do, may share one, so that each page holds one canvas,
   * not two; a view makes its own when none is given.
   */
  constructor(readonly canvas: AnyCanvas, readonly resources: Resources, private readonly redraw: () => void,
    scratch?: AnyCanvas) {
    this.scratch = scratch ?? null;
  }

  /**
   * Shows another list. With `keepFrame` false, its glyphs may be of other
   * fonts, so the last frame is not kept while it waits.
   */
  setList(list: DisplayList | null, keepFrame = true): void {
    this.list = list;
    if (!keepFrame) this.shown = null;
  }

  /** Draws the next frame from nothing, keeping no frame while it waits. */
  forget(): void {
    this.shown = null;
  }

  /** Waits afresh for what the list lacks, as when the page is shown again. */
  rewait(): void {
    this.waitingSince = 0;
  }

  /** Draws the list at `scale` canvas pixels per point. */
  draw(scale: number): Painted {
    const list = this.list;
    if (!list) return { current: true, holes: false, exact: true, early: false, images: false };
    const area = list.width * list.height;
    scale = Math.min(scale, Math.sqrt(MAX_CANVAS_PIXELS / Math.max(1, area)));
    const width = Math.max(1, Math.round(list.width * scale));
    const height = Math.max(1, Math.round(list.height * scale));
    const scratch = this.scratch ??= createCanvas(width, height);
    if (scratch.width !== width) scratch.width = width;
    if (scratch.height !== height) scratch.height = height;
    const state = drawList(context(scratch), list, scale, this.resources);
    const holes = state.missing > 0 || state.waiting;
    const size = `${width}x${height}`;
    const kept = this.shown === size;
    const now = Date.now();
    if (holes && kept && !this.waitingSince) this.waitingSince = now;
    const late = holes && kept && now - this.waitingSince >= SHOW_AFTER;
    let early = false;
    if (!holes || !kept || late) {
      const canvas = this.canvas;
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      const out = context(canvas);
      out.setTransform(1, 0, 0, 1, 0, 0);
      out.drawImage(scratch, 0, 0);
      this.shown = holes ? null : size;
      this.shownList = list;
      this.shownHoles = holes;
      early = holes && !late;
      this.waitingSince = 0;
    } else if (!this.lateTimer) {
      this.lateTimer = setTimeout(() => {
        this.lateTimer = 0;
        this.redraw();
      }, Math.max(0, this.waitingSince + SHOW_AFTER - now));
    }
    const current = this.shownList === list;
    return {
      current,
      // The frame on the canvas: this one, or the one kept while it waits.
      holes: current ? holes : this.shownHoles,
      exact: current && !holes && state.approximate === 0,
      early,
      images: state.images,
    };
  }
}

/** How a thumbnail is drawn. */
export interface ThumbnailOptions {
  /** The canvas to draw on; a new one when left out. */
  canvas?: AnyCanvas;
  /** How long to wait for glyphs and images, in ms: `SHOW_AFTER` when left out. */
  wait?: number;
}

/**
 * Draws a page or step as a thumbnail `width` pixels wide (its height in
 * proportion), with `resources`, once the glyphs and images it needs are
 * there or `wait` has passed, and gives the canvas and whether it has
 * holes. Glyphs at the thumbnail's size are asked for as any page's are.
 */
export async function drawThumbnail(list: DisplayList, resources: Resources, width: number,
  options: ThumbnailOptions = {}): Promise<{ canvas: AnyCanvas; holes: boolean }> {
  const scale = Math.max(1, Math.round(width)) / Math.max(1e-3, list.width);
  const w = Math.max(1, Math.round(list.width * scale));
  const h = Math.max(1, Math.round(list.height * scale));
  const canvas = options.canvas ?? createCanvas(w, h);
  if (canvas.width !== w) canvas.width = w;
  if (canvas.height !== h) canvas.height = h;
  const until = Date.now() + (options.wait ?? SHOW_AFTER);
  for (;;) {
    const state = drawList(context(canvas), list, scale, resources);
    const holes = state.missing > 0 || state.waiting;
    if (!holes || Date.now() >= until) return { canvas, holes };
    await new Promise((resolve) => setTimeout(resolve, 16));
  }
}
