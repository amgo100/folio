// The wire format of display lists (`folio_render::wire`, versions 2 and 3;
// SPEC §12.2), decoded into plain objects that `draw` reads. An editor's
// overlay, the kind version 3 added, is recognised but not read yet (#144).

/** A colour with 8-bit channels, alpha 255 opaque. */
export interface Paint { r: number; g: number; b: number; a: number }
/** A point in points, y down. */
export interface Point { x: number; y: number }
/** A rectangle in points. */
export interface Rect { x: number; y: number; width: number; height: number }

/** One glyph of a run: its id, advance and offset, in points. */
export interface Glyph { id: number; advance: number; dx: number; dy: number }

/** A run of glyphs in one font, size and colour. */
export interface GlyphsItem {
  kind: "glyphs"; origin: Point; font: number; size: number; fill: Paint; glyphs: Glyph[];
}
/** A path segment: move, line, cubic curve or close. */
export type Segment = ["M", Point] | ["L", Point] | ["C", Point, Point, Point] | ["Z"];
/** How a path is stroked. */
export interface Stroke {
  color: Paint; thickness: number; cap: CanvasLineCap; join: CanvasLineJoin; miterLimit: number;
  dash: { array: number[]; phase: number } | null;
}
/** A filled or stroked path. */
export interface PathItem {
  kind: "path"; segments: Segment[]; fill: Paint | null; evenOdd: boolean; stroke: Stroke | null;
}
/** An object's frame, drawn where no stage lays its content out. */
export interface FrameItem { kind: "frame"; rect: Rect }
/** A fragment's box, which draws nothing. */
export interface BoxItem { kind: "box" }
/**
 * An image: `format` 0–3 a raster (JPEG, PNG, WebP, GIF), 4 an SVG figure,
 * 5 a PDF figure. `key` is its content hash, `known` whether its bytes were
 * left out because the transport carried them before.
 */
export interface ImageItem {
  kind: "image"; rect: Rect; format: number; bytes: Uint8Array;
  key: string | null; known: boolean; orientation: number;
}
/** A command of a later version of the format, which draws nothing. */
export interface UnknownItem { kind: "unknown" }
/** An item of a display list. */
export type Item = GlyphsItem | PathItem | FrameItem | BoxItem | ImageItem | UnknownItem;

/** A page or step: its size in points and its items in paint order. */
export interface DisplayList { width: number; height: number; items: Item[] }

/** A decoded message: a whole list, or a span map or an editor's overlay
 * alone (neither read yet). */
export type Message =
  | { kind: "list"; list: DisplayList }
  | { kind: "spans" }
  | { kind: "overlay" };

/** Bytes that are not a display list this version reads. */
export class DecodeError extends Error {}

class Reader {
  readonly view: DataView;
  pos = 0;
  constructor(readonly bytes: Uint8Array) {
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  }
  left(): number { return this.bytes.length - this.pos; }
  u8(): number {
    if (this.pos >= this.bytes.length) throw new DecodeError("the display list ends early");
    return this.bytes[this.pos++];
  }
  // An unsigned varint, as a number: exact below 2^53, which every value
  // the viewer reads is; spans, which may be larger, are only skipped.
  uint(): number {
    let value = 0;
    let scale = 1;
    for (let i = 0; i < 10; i++) {
      const byte = this.u8();
      value += (byte & 0x7f) * scale;
      if ((byte & 0x80) === 0) return value;
      scale *= 128;
    }
    throw new DecodeError("a number in the display list is out of range");
  }
  int(): number {
    const v = this.uint();
    return v % 2 === 0 ? v / 2 : -(v + 1) / 2;
  }
  count(min: number): number {
    const n = this.uint();
    if (n * min > this.left()) throw new DecodeError("a count is larger than the message");
    return n;
  }
  f32(): number {
    if (this.left() < 4) throw new DecodeError("the display list ends early");
    const v = this.view.getFloat32(this.pos, true);
    this.pos += 4;
    if (!Number.isFinite(v)) throw new DecodeError("a length is not finite");
    return v;
  }
  point(): Point { return { x: this.f32(), y: this.f32() }; }
  rect(): Rect { return { x: this.f32(), y: this.f32(), width: this.f32(), height: this.f32() }; }
  paint(): Paint {
    if (this.u8() !== 0) throw new DecodeError("an unknown paint");
    const r = this.u8(), g = this.u8(), b = this.u8(), a = this.u8();
    return { r, g, b, a };
  }
  span(): void { this.uint(); this.uint(); }
  skip(n: number): void {
    if (n > this.left()) throw new DecodeError("the display list ends early");
    this.pos += n;
  }
}

/** Decodes a message of the wire format. */
export function decode(bytes: Uint8Array): Message {
  const r = new Reader(bytes);
  if (r.u8() !== 0x46 || r.u8() !== 0x44 || r.u8() !== 0x4c) {
    throw new DecodeError("not a display list");
  }
  const version = r.u8();
  if (version !== 2 && version !== 3) {
    throw new DecodeError(`display list format version ${version} is not supported`);
  }
  const kind = r.u8();
  if (kind === 1) return { kind: "spans" };
  if (kind === 2 && version >= 3) return { kind: "overlay" };
  if (kind !== 0) throw new DecodeError(`unknown display list message kind ${kind}`);
  const width = r.f32();
  const height = r.f32();
  r.span();
  const count = r.count(2);
  const items: Item[] = [];
  for (let i = 0; i < count; i++) {
    const tag = r.uint();
    const len = r.uint();
    if (len > r.left()) throw new DecodeError("an item is longer than the message");
    const end = r.pos + len;
    const body = new Reader(bytes.subarray(r.pos, end));
    body.span();
    items.push(command(tag, body));
    r.pos = end; // Fields a later version appends are skipped.
  }
  if (r.left() !== 0) throw new DecodeError("bytes follow the display list");
  return { kind: "list", list: { width, height, items } };
}

const CAPS: CanvasLineCap[] = ["butt", "round", "square"];
const JOINS: CanvasLineJoin[] = ["miter", "round", "bevel"];

function command(tag: number, r: Reader): Item {
  switch (tag) {
    case 0: { // Glyphs
      const origin = r.point();
      const font = r.uint();
      const size = r.f32();
      const fill = r.paint();
      r.skip(r.count(1)); // The text: for selection, which comes later.
      const n = r.count(6);
      const glyphs: Glyph[] = new Array(n);
      for (let i = 0; i < n; i++) {
        const id = r.uint();
        const advance = r.f32();
        const flags = r.u8();
        const dx = flags & 1 ? r.f32() : 0;
        const dy = flags & 2 ? r.f32() : 0;
        r.int(); r.int(); // The glyph's range of the run's text.
        r.int(); r.int(); r.int(); // Its span-map entry.
        glyphs[i] = { id, advance, dx, dy };
      }
      return { kind: "glyphs", origin, font, size, fill, glyphs };
    }
    case 1: { // Path
      const n = r.count(1);
      const segments: Segment[] = [];
      for (let i = 0; i < n; i++) {
        const seg = r.u8();
        if (seg === 0) segments.push(["M", r.point()]);
        else if (seg === 1) segments.push(["L", r.point()]);
        else if (seg === 2) segments.push(["C", r.point(), r.point(), r.point()]);
        else if (seg === 3) segments.push(["Z"]);
        else throw new DecodeError("an unknown path segment");
      }
      const fill = r.u8() ? r.paint() : null;
      const evenOdd = r.u8() === 1;
      let stroke: Stroke | null = null;
      if (r.u8()) {
        const color = r.paint();
        const thickness = r.f32();
        const cap = CAPS[r.u8()] || "butt";
        const join = JOINS[r.u8()] || "miter";
        const miterLimit = r.f32();
        stroke = { color, thickness, cap, join, miterLimit, dash: null };
        if (r.u8()) {
          const k = r.count(4);
          const array: number[] = [];
          for (let i = 0; i < k; i++) array.push(r.f32());
          stroke.dash = { array, phase: r.f32() };
        }
      }
      return { kind: "path", segments, fill, evenOdd, stroke };
    }
    case 2: return { kind: "frame", rect: r.rect() };
    case 3: return { kind: "box" }; // Draws nothing.
    case 4: { // Image
      const rect = r.rect();
      const format = r.u8();
      const n = r.count(1);
      const bytes = r.bytes.subarray(r.pos, r.pos + n);
      r.pos += n;
      // Its content hash and whether its bytes were left out, because the
      // transport carried them before; without them, from an older
      // server, the key is hashed when the image is first drawn.
      let key: string | null = null;
      let known = false;
      if (r.left() >= 9) {
        const lo = r.view.getUint32(r.pos, true);
        const hi = r.view.getUint32(r.pos + 4, true);
        r.pos += 8;
        key = hi.toString(16).padStart(8, "0") + lo.toString(16).padStart(8, "0");
        const flag = r.u8();
        if (flag > 1) throw new DecodeError("an image's flag is not 0 or 1");
        known = flag === 1;
        if (known && n !== 0) throw new DecodeError("an image left out has bytes");
      }
      // How its pixels are turned to show them, as an Exif orientation
      // value (1 to 8, `Image::orientation`), from a server that sends it.
      let orientation = 1;
      if (key !== null && r.left() >= 1) {
        orientation = r.u8();
        if (orientation < 1 || orientation > 8) throw new DecodeError("an image's orientation is not 1 to 8");
      }
      return { kind: "image", rect, format, bytes, key, known, orientation };
    }
    default: return { kind: "unknown" }; // A command of a later version.
  }
}

/**
 * The content hash of an image file's bytes, as 16 hexadecimal digits: the
 * hash `folio_component::Image::content_hash` takes, in 64-bit arithmetic
 * on pairs of 32-bit halves, so that a viewer names a figure to the core as
 * the core does.
 */
export function contentHash(bytes: Uint8Array): string {
  let h = 0x243f6a88, l = 0x85a308d3;
  // (h, l) = (h, l) * (bh, bl) mod 2^64.
  const mul = (bh: number, bl: number) => {
    const a0 = l & 0xffff, a1 = l >>> 16, b0 = bl & 0xffff, b1 = bl >>> 16;
    const p00 = a0 * b0, p01 = a0 * b1, p10 = a1 * b0;
    const mid = (p00 >>> 16) + (p01 & 0xffff) + (p10 & 0xffff);
    const hi = (a1 * b1 + (p01 >>> 16) + (p10 >>> 16) + Math.floor(mid / 0x10000)
      + Math.imul(h, bl) + Math.imul(l, bh)) >>> 0;
    l = (((mid & 0xffff) << 16) | (p00 & 0xffff)) >>> 0;
    h = hi;
  };
  // state = (state.rotate_left(5) ^ word) * K.
  const mix = (wh: number, wl: number) => {
    const rh = ((h << 5) | (l >>> 27)) >>> 0;
    const rl = ((l << 5) | (h >>> 27)) >>> 0;
    h = (rh ^ wh) >>> 0;
    l = (rl ^ wl) >>> 0;
    mul(0x517cc1b7, 0x27220a95);
  };
  mix(Math.floor(bytes.length / 0x100000000), bytes.length >>> 0);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const whole = bytes.length - (bytes.length % 8);
  for (let i = 0; i < whole; i += 8) mix(view.getUint32(i + 4, true), view.getUint32(i, true));
  if (whole < bytes.length) {
    const word = new Uint8Array(8);
    word.set(bytes.subarray(whole));
    const w = new DataView(word.buffer);
    mix(w.getUint32(4, true), w.getUint32(0, true));
  }
  // The final avalanche: h ^= h >> 33, h *= C, h ^= h >> 33.
  l = (l ^ (h >>> 1)) >>> 0;
  mul(0xff51afd7, 0xed558ccd);
  l = (l ^ (h >>> 1)) >>> 0;
  return h.toString(16).padStart(8, "0") + l.toString(16).padStart(8, "0");
}
