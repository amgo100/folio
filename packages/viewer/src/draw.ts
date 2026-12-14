// Drawing display lists with Canvas 2D (SPEC §12.2).

import { type Context2D } from "./canvas.js";
import { css } from "./canvas.js";
import { type GlyphCache, type GlyphMask, MAX_GLYPH_SIZE } from "./glyphs.js";
import type { ImageSource, Images } from "./images.js";
import type { DisplayList, GlyphsItem, PathItem } from "./wire.js";

/** The thickness of an object's frame, in points (`FRAME_THICKNESS`). */
export const FRAME_THICKNESS = 0.5;

/** What a frame lacked: glyphs not drawn, glyphs drawn from another offset, images not ready. */
export interface DrawState { missing: number; approximate: number; waiting: boolean; images: boolean }

/** A new, empty draw state. */
export const drawState = (): DrawState => ({ missing: 0, approximate: 0, waiting: false, images: false });

/** What a list is drawn with. */
export interface Resources { glyphs: GlyphCache; images: Images }

/**
 * Draws an image's stored pixels turned as `orientation` (an Exif value, 1
 * to 8) says, to fill the box at (x, y), w × h in canvas pixels.
 */
export function drawOriented(ctx: Context2D, source: ImageSource, orientation: number,
  x: number, y: number, w: number, h: number): void {
  const swaps = orientation >= 5;
  const sw = swaps ? h : w, sh = swaps ? w : h;
  const maps: Record<number, number[]> = {
    1: [1, 0, 0, 1, 0, 0],
    2: [-1, 0, 0, 1, sw, 0],
    3: [-1, 0, 0, -1, sw, sh],
    4: [1, 0, 0, -1, 0, sh],
    5: [0, 1, 1, 0, 0, 0],
    6: [0, 1, -1, 0, sh, 0],
    7: [0, -1, -1, 0, sh, sw],
    8: [0, -1, 1, 0, 0, sw],
  };
  const [a, b, c, d, e, f] = maps[orientation] || maps[1];
  ctx.setTransform(a, b, c, d, x + e, y + f);
  try {
    ctx.drawImage(source, 0, 0, sw, sh);
  } finally {
    // Also when the browser cannot draw the image, so that what follows is
    // drawn where it belongs.
    ctx.setTransform(1, 0, 0, 1, 0, 0);
  }
}

/**
 * Draws a run's glyphs at `scale` canvas pixels per point; counts in
 * `state` those not drawn (`missing`) and those drawn from another
 * quarter-pixel offset (`approximate`).
 */
export function drawGlyphs(ctx: Context2D, run: GlyphsItem, scale: number, state: DrawState,
  glyphs: GlyphCache): void {
  const want = Math.round(run.size * scale * 4) / 4;
  if (!(want > 0)) return;
  // Glyphs larger than the core rasterises are scaled up.
  const size = Math.min(want, MAX_GLYPH_SIZE);
  const stretch = want / size;
  let pen = run.origin.x;
  for (const g of run.glyphs) {
    const x = (pen + g.dx) * scale;
    const y = Math.round((run.origin.y + g.dy) * scale);
    pen += g.advance;
    const ix = Math.floor(x);
    const sub = stretch > 1 ? 0 : Math.min(3, Math.floor((x - ix) * 4));
    let glyph: GlyphMask | null | undefined = glyphs.get(run.font, size, g.id, sub);
    // Where the mask is drawn, past `ix`, in pixels.
    let shift = 0;
    if (glyph === undefined) {
      // The nearest offset here stands in, a quarter pixel or so off;
      // stretched glyphs have only the one.
      for (const d of stretch > 1 ? [] : [1, -1, 2, -2, 3, -3]) {
        const other = sub + d;
        if (other < 0 || other > 3) continue;
        const near = glyphs.peek(run.font, size, g.id, other);
        if (near !== undefined) {
          glyph = near;
          shift = -d / 4;
          break;
        }
      }
      if (glyph === undefined) {
        state.missing++;
        continue;
      }
      state.approximate++;
    }
    if (glyph && stretch > 1) {
      ctx.drawImage(glyphs.inColour(glyph, run.fill), x + glyph.left * stretch, y + glyph.top * stretch,
        glyph.width * stretch, glyph.height * stretch);
    } else if (glyph) {
      ctx.drawImage(glyphs.inColour(glyph, run.fill), ix + glyph.left + shift, y + glyph.top);
    }
  }
}

/** Draws a path at `scale` canvas pixels per point. */
export function drawPath(ctx: Context2D, shape: PathItem, scale: number): void {
  const path = new Path2D();
  for (const seg of shape.segments) {
    if (seg[0] === "M") path.moveTo(seg[1].x, seg[1].y);
    else if (seg[0] === "L") path.lineTo(seg[1].x, seg[1].y);
    else if (seg[0] === "C") path.bezierCurveTo(seg[1].x, seg[1].y, seg[2].x, seg[2].y, seg[3].x, seg[3].y);
    else path.closePath();
  }
  ctx.setTransform(scale, 0, 0, scale, 0, 0);
  if (shape.fill) {
    ctx.fillStyle = css(shape.fill);
    ctx.fill(path, shape.evenOdd ? "evenodd" : "nonzero");
  }
  const s = shape.stroke;
  if (s) {
    ctx.strokeStyle = css(s.color);
    ctx.lineWidth = s.thickness;
    ctx.lineCap = s.cap;
    ctx.lineJoin = s.join;
    ctx.miterLimit = s.miterLimit;
    ctx.setLineDash(s.dash ? s.dash.array : []);
    ctx.lineDashOffset = s.dash ? s.dash.phase : 0;
    ctx.stroke(path);
  }
  ctx.setTransform(1, 0, 0, 1, 0, 0);
}

/**
 * Draws a list's items on a context whose canvas is `list` × `scale` pixels,
 * over a white page, and returns what the frame lacked.
 */
export function drawList(ctx: Context2D, list: DisplayList, scale: number, res: Resources): DrawState {
  // The state a list drawn before left.
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "low";
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = "source-over";
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  const state = drawState();
  for (const item of list.items) {
    if (item.kind === "image") {
      state.images = true;
      const source = res.images.get(item);
      if (source === undefined) state.waiting = true;
      else if (source && item.rect.width > 0 && item.rect.height > 0) {
        const { x, y, width: w, height: h } = item.rect;
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = "high";
        try {
          drawOriented(ctx, source, item.orientation, x * scale, y * scale, w * scale, h * scale);
        } catch {
          // An image the browser cannot draw (an SVG without a size) is
          // left out, and the rest of the page is drawn.
        }
      }
    } else if (item.kind === "glyphs") {
      drawGlyphs(ctx, item, scale, state, res.glyphs);
    } else if (item.kind === "path") {
      drawPath(ctx, item, scale);
    } else if (item.kind === "frame") {
      const t = FRAME_THICKNESS;
      const { x, y, width: w, height: h } = item.rect;
      ctx.setTransform(scale, 0, 0, scale, 0, 0);
      ctx.strokeStyle = "#000";
      ctx.lineWidth = t;
      ctx.setLineDash([]);
      ctx.strokeRect(x + t / 2, y + t / 2, Math.max(0, w - t), Math.max(0, h - t));
      ctx.setTransform(1, 0, 0, 1, 0, 0);
    }
  }
  return state;
}
