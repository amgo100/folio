// Glyphs, rasterised by the core at the size they are drawn at (SPEC
// §12.2): a cache of their coverage masks, fetched in batches through any
// transport, with tinted copies per colour.

import { type AnyCanvas, createCanvas, context, css } from "./canvas.js";
import type { Paint } from "./wire.js";

/** The most glyphs one request asks for. */
export const GLYPHS_PER_REQUEST = 800;
/** The largest size in pixels glyphs are rasterised at; larger ones are scaled up. */
export const MAX_GLYPH_SIZE = 2048;
/** How long a glyph that could not be fetched waits before it is asked for again, in ms. */
export const RETRY_AFTER = 2000;

/** A glyph's coverage mask and where it stands from its origin, in pixels. */
export interface GlyphMask { left: number; top: number; width: number; height: number; mask: AnyCanvas }

/**
 * Fetches glyphs: those of `font` at `size` pixels, each `id.sub` (`sub` the
 * quarter-pixel offset 0–3), as the core's glyph message (`/glyphs/` in the
 * preview): a little-endian u32 count, then per glyph its u16 id, u8 offset,
 * a pad byte, i32 left and top, u32 width and height, and width × height
 * coverage bytes. Resolves to null when the core has no such font, and
 * rejects on a failure that may pass.
 */
export type GlyphRequest = (font: number, size: number, glyphs: string[]) => Promise<Uint8Array | null>;

/** Options of a glyph cache. */
export interface GlyphCacheOptions {
  /** Where glyphs come from. */
  request: GlyphRequest;
  /** Called when glyphs that were asked for arrive, to draw again. */
  onChange: () => void;
}

/** The glyph cache of one viewer or of several that share a core. */
export class GlyphCache {
  // `font|size|id|sub` → mask, null (no outline), or undefined while a
  // request is out.
  private cache = new Map<string, GlyphMask | null | undefined>();
  // `font|size` → `id.sub` wanted.
  private wants = new Map<string, Set<string>>();
  private timer: ReturnType<typeof setTimeout> | 0 = 0;
  // Tinted copies of masks: mask → colour → canvas.
  private tinted = new WeakMap<AnyCanvas, Map<string, AnyCanvas>>();
  // `font|size|id|sub` → when a glyph that could not be fetched is asked
  // for again.
  private failed = new Map<string, number>();
  private retryTimer: ReturnType<typeof setTimeout> | 0 = 0;

  constructor(private readonly options: GlyphCacheOptions) {}

  /** Drops every glyph, as when font ids may name other fonts. */
  drop(): void {
    this.cache = new Map();
    this.wants = new Map();
    this.tinted = new WeakMap();
    this.failed = new Map();
  }

  /**
   * A glyph: its mask, null when it has no outline, or undefined when it is
   * not here yet, in which case it is asked for unless a request is out or
   * it failed a moment ago.
   */
  get(font: number, size: number, id: number, sub: number): GlyphMask | null | undefined {
    const key = `${font}|${size}|${id}|${sub}`;
    const glyph = this.cache.get(key);
    if (glyph !== undefined) return glyph;
    const waiting = this.cache.has(key) || (this.failed.get(key) || 0) > Date.now();
    if (!waiting) {
      this.failed.delete(key);
      this.want(font, size, id, sub);
    }
    return undefined;
  }

  /** A glyph if it is here, without asking for it. */
  peek(font: number, size: number, id: number, sub: number): GlyphMask | null | undefined {
    return this.cache.get(`${font}|${size}|${id}|${sub}`);
  }

  /** The mask in a colour: black masks are drawn as they are. */
  inColour(glyph: GlyphMask, fill: Paint): AnyCanvas {
    if (fill.r === 0 && fill.g === 0 && fill.b === 0 && fill.a === 255) return glyph.mask;
    let copies = this.tinted.get(glyph.mask);
    if (!copies) this.tinted.set(glyph.mask, (copies = new Map()));
    const key = `${fill.r},${fill.g},${fill.b},${fill.a}`;
    let copy = copies.get(key);
    if (!copy) {
      copy = createCanvas(glyph.width, glyph.height);
      const ctx = context(copy);
      ctx.drawImage(glyph.mask, 0, 0);
      ctx.globalCompositeOperation = "source-in";
      ctx.fillStyle = css(fill);
      ctx.fillRect(0, 0, glyph.width, glyph.height);
      copies.set(key, copy);
    }
    return copy;
  }

  /** Reads a glyph message for `font` at `size`; returns how many glyphs it held. */
  read(font: number, size: number, bytes: Uint8Array): number {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    if (bytes.length < 4) return 0;
    const count = view.getUint32(0, true);
    let at = 4;
    let read = 0;
    for (let i = 0; i < count; i++) {
      if (at + 20 > bytes.length) break;
      const id = view.getUint16(at, true);
      const sub = bytes[at + 2];
      const left = view.getInt32(at + 4, true);
      const top = view.getInt32(at + 8, true);
      const width = view.getUint32(at + 12, true);
      const height = view.getUint32(at + 16, true);
      at += 20;
      if (at + width * height > bytes.length) break;
      let glyph: GlyphMask | null = null;
      if (width > 0 && height > 0) {
        const mask = createCanvas(width, height);
        const pixels = new ImageData(width, height);
        const coverage = bytes.subarray(at, at + width * height);
        for (let p = 0; p < coverage.length; p++) pixels.data[p * 4 + 3] = coverage[p];
        context(mask).putImageData(pixels, 0, 0);
        glyph = { left, top, width, height, mask };
      }
      at += width * height;
      this.cache.set(`${font}|${size}|${id}|${sub}`, glyph);
      read++;
    }
    return read;
  }

  private want(font: number, size: number, id: number, sub: number): void {
    const key = `${font}|${size}`;
    let set = this.wants.get(key);
    if (!set) this.wants.set(key, (set = new Set()));
    set.add(`${id}.${sub}`);
    if (!this.timer) this.timer = setTimeout(() => void this.fetch(), 0);
  }

  // A glyph that could not be fetched, for a reason that may pass: asked
  // for again after a while.
  private glyphFailed(key: string): void {
    this.cache.delete(key);
    this.failed.set(key, Date.now() + RETRY_AFTER);
    this.armRetry();
  }

  // Draws again when the earliest failed glyph is due.
  private armRetry(): void {
    if (this.retryTimer || this.failed.size === 0) return;
    let due = Infinity;
    for (const at of this.failed.values()) if (at < due) due = at;
    this.retryTimer = setTimeout(() => {
      this.retryTimer = 0;
      this.options.onChange();
      // Glyphs not due yet, or not on a page drawn, wait for the next.
      const now = Date.now();
      for (const [key, at] of this.failed) if (at <= now) this.failed.delete(key);
      this.armRetry();
    }, Math.max(0, due - Date.now()));
  }

  private async fetch(): Promise<void> {
    this.timer = 0;
    const wants = [...this.wants];
    this.wants.clear();
    const cache = this.cache;
    const requests: Promise<boolean>[] = [];
    for (const [key, set] of wants) {
      const [font, size] = key.split("|").map(Number);
      const keyOf = (g: string) => `${key}|${g.replace(".", "|")}`;
      const all = [...set].filter((g) => !cache.has(keyOf(g)));
      for (const g of all) cache.set(keyOf(g), undefined);
      for (let i = 0; i < all.length; i += GLYPHS_PER_REQUEST) {
        const part = all.slice(i, i + GLYPHS_PER_REQUEST);
        requests.push(this.options.request(font, size, part).then((bytes) => {
          // Glyphs of fonts replaced since are dropped.
          if (cache !== this.cache) return false;
          if (bytes === null) {
            // No such font: its glyphs are drawn as nothing until the
            // fonts change.
            for (const g of part) cache.set(keyOf(g), null);
            return true;
          }
          const count = this.read(font, size, bytes);
          // Glyphs an answer left out past its size limit are asked for
          // again at once, as long as answers hold some; otherwise later.
          for (const g of part) {
            if (cache.get(keyOf(g)) !== undefined) continue;
            if (count > 0) {
              cache.delete(keyOf(g));
              const [id, sub] = g.split(".").map(Number);
              this.want(font, size, id, sub);
            } else {
              this.glyphFailed(keyOf(g));
            }
          }
          return true;
        }).catch(() => {
          if (cache !== this.cache) return false;
          // Glyphs read before the answer broke off are kept.
          for (const g of part) if (cache.get(keyOf(g)) === undefined) this.glyphFailed(keyOf(g));
          return false;
        }));
      }
    }
    const done = await Promise.all(requests);
    if (done.some(Boolean)) this.options.onChange();
  }
}
