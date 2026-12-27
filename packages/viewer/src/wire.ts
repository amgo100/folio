// The wire format of display lists (`folio_render::wire`, versions 2 and 3;
// SPEC §12.2), decoded into plain objects that `draw` reads, and their span
// maps, which `hit` reads: read from a list's bytes the first time they are
// asked for (`spanMap`), or sent alone (`withSpans`), and an editor's
// overlay of a page, the kind version 3 added (#144), which `overlay.ts`
// draws.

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
/** A fragment's box, which draws nothing but is hit. */
export interface BoxItem { kind: "box"; rect: Rect }
/**
 * An image: `format` 0–3 a raster (JPEG, PNG, WebP, GIF), 4 an SVG figure,
 * 5 a PDF figure. `key` is its content hash, `known` whether its bytes were
 * left out because the transport carried them before.
 */
export interface ImageItem {
  kind: "image"; rect: Rect; format: number; bytes: Uint8Array;
  key: string | null; known: boolean; orientation: number;
  /**
   * Where the whole image is drawn when it does not fill its box as it
   * is (cropped, fitted or rounded): `view`, shown only inside `rect`
   * within corners of `radii` (top left, top right, bottom right, bottom
   * left). `null` stretches it over `rect`.
   */
  clip: ImageClip | null;
}
/** How an image is cropped and clipped ([`ImageItem.clip`]). */
export interface ImageClip { view: Rect; radii: [number, number, number, number] }
/** A command of a later version of the format, which draws nothing. */
export interface UnknownItem { kind: "unknown" }
/** An item of a display list. */
export type Item = GlyphsItem | PathItem | FrameItem | BoxItem | ImageItem | UnknownItem;

/**
 * A page or step: its size in points and its items in paint order. A
 * decoded list keeps the bytes it was read from, so that its span map is
 * read only when a hit test or a host asks for it (`spanMap`).
 */
export interface DisplayList {
  width: number; height: number; items: Item[];
  /** The span map sent alone after the list (`withSpans`), or read from its bytes. */
  spans?: SpanMap;
  /** Where each item's body starts in `bytes`, and the bytes: for `spanMap`. */
  raw?: { bytes: Uint8Array; bodies: Uint32Array; tags: Uint32Array };
}

/**
 * The node an item or glyph was made from (`folio_render::Span`): the node's
 * `SourceRef` and which instance of its element, keys only the core
 * interprets. Both are 64-bit, so bigints; a `source` of `0n` is no node.
 */
export interface Span { source: bigint; instance: bigint }

/**
 * A glyph's entry of the span map: the node whose text it shows and the
 * bytes of that text (`bytes`, `[start, end)`), and the bytes of its run's
 * text it shows (`text`): more than one character for a ligature.
 */
export interface GlyphSpan { source: bigint; bytes: [number, number]; text: [number, number] }

/** An item's entry of the span map: its span, and for a glyph run its text and glyphs' entries. */
export interface ItemSpans { span: Span; text: string; glyphs: GlyphSpan[] }

/** The span map of a list: the span of its fragment and an entry per item. */
export interface SpanMap { span: Span; items: ItemSpans[] }

/** What a handle is for (`folio_render::HandleKind`). */
export type HandleKind = "block" | "breadcrumb" | "drag" | "snap";
/** The severity of a diagnostic's mark. */
export type MarkSeverity = "error" | "warning" | "info";

/**
 * A mark of an editor's overlay (`folio_render::Mark`), in the page's
 * points: the caret, a selection's rectangle, a handle of an element (its
 * box, or for a snap target the line it snaps to, with the element's span
 * to send back and its name), a local override's marker, a diagnostic's
 * mark, a misspelled word's squiggle, a comment's highlight (which hosts
 * make from `Pages.find`, never the wire format; `chosen` for the comment
 * a panel shows, `glyphs` false for the box of an element that holds the
 * text), or a mark of a later version, which draws nothing.
 */
export type Mark =
  | { kind: "caret"; x: number; y: number; height: number }
  | { kind: "selection"; rect: Rect }
  | { kind: "handle"; handle: HandleKind; rect: Rect; span: Span; element: string }
  | { kind: "override"; rect: Rect; span: Span }
  | { kind: "diagnostic"; rect: Rect; severity: MarkSeverity }
  | { kind: "misspelling"; rect: Rect }
  | { kind: "comment"; rect: Rect; chosen: boolean; glyphs: boolean }
  | { kind: "unknown" };

/** An editor's overlay of a page: its marks in painting order. */
export interface Overlay { marks: Mark[] }

/** A decoded message: a whole list, a span map alone, or an editor's overlay of a page. */
export type Message =
  | { kind: "list"; list: DisplayList }
  | { kind: "spans"; spans: SpanMap }
  | { kind: "overlay"; overlay: Overlay };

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
  // An unsigned varint as a bigint, exact to 64 bits.
  big(): bigint {
    let value = 0n;
    let shift = 0n;
    for (let i = 0; i < 10; i++) {
      const byte = this.u8();
      value |= BigInt(byte & 0x7f) << shift;
      if ((byte & 0x80) === 0) {
        if (value >= 1n << 64n) throw new DecodeError("a number in the display list is out of range");
        return value;
      }
      shift += 7n;
    }
    throw new DecodeError("a number in the display list is out of range");
  }
  // A zigzag-encoded signed varint as a bigint.
  bigInt(): bigint {
    const v = this.big();
    return v & 1n ? -((v + 1n) >> 1n) : v >> 1n;
  }
  spanOf(): Span { return { source: this.big(), instance: this.big() }; }
  // A range as the distance of its start from `base` and of its end from its start.
  range(base: number): [number, number] {
    const start = base + this.int();
    const end = start + this.int();
    if (!(start >= 0 && end >= start && end <= 0xffffffff)) {
      throw new DecodeError("a range in the display list is out of range");
    }
    return [start, end];
  }
  // A glyph's span-map entry, as differences from the previous glyph's
  // node and the end of its bytes (`Writer::glyph_source`).
  glyphSource(prev: { source: bigint; end: number }): { source: bigint; bytes: [number, number] } {
    const source = BigInt.asUintN(64, prev.source + this.bigInt());
    if (source !== prev.source) prev.end = 0;
    const bytes = this.range(prev.end);
    prev.source = source;
    prev.end = bytes[1];
    return { source, bytes };
  }
  skip(n: number): void {
    if (n > this.left()) throw new DecodeError("the display list ends early");
    this.pos += n;
  }
}

/**
 * The files of pictures that lists name without their bytes, by picture id:
 * the content hash and the format byte, as `<16 hexadecimal digits>/<format>`.
 */
export type Pictures = ReadonlyMap<string, Uint8Array>;

/** The id of a picture in `Pictures`. */
const pictureId = (key: string, format: number) => `${key}/${format}`;

/**
 * The ids of the pictures a list names without their bytes, each once: none
 * for bytes that are no list. It reads no other item, so a sender can call
 * it for every list it sends.
 */
export function picturesNamed(bytes: Uint8Array): string[] {
  const magic = [0x46, 0x44, 0x4c];
  if (bytes.length < 5 || magic.some((b, i) => bytes[i] !== b) || bytes[4] !== 0) return [];
  const r = new Reader(bytes);
  r.skip(5 + 8); // The header, the width and the height.
  r.span();
  const ids = new Set<string>();
  for (let i = r.count(2); i > 0; i--) {
    const tag = r.uint();
    const len = r.uint();
    const end = r.pos + len;
    if (tag === TAG_IMAGE) {
      const body = new Reader(bytes.subarray(r.pos, end));
      body.span();
      const item = command(tag, body);
      if (item.kind === "image" && item.known && item.key !== null) ids.add(pictureId(item.key, item.format));
    }
    r.skip(len);
  }
  return [...ids];
}

/**
 * Decodes a message of the wire format. The pictures a list names without
 * their bytes get them from `pictures`; one it does not hold stays `known`,
 * for an `ImageCache` that has seen it before.
 */
export function decode(bytes: Uint8Array, pictures?: Pictures): Message {
  const r = new Reader(bytes);
  if (r.u8() !== 0x46 || r.u8() !== 0x44 || r.u8() !== 0x4c) {
    throw new DecodeError("not a display list");
  }
  const version = r.u8();
  if (version !== 2 && version !== 3) {
    throw new DecodeError(`display list format version ${version} is not supported`);
  }
  const kind = r.u8();
  if (kind === 1) return { kind: "spans", spans: spansMessage(r) };
  if (kind === 2 && version >= 3) return { kind: "overlay", overlay: overlayMessage(r) };
  if (kind !== 0) throw new DecodeError(`unknown display list message kind ${kind}`);
  const width = r.f32();
  const height = r.f32();
  r.span();
  const count = r.count(2);
  const items: Item[] = [];
  const bodies = new Uint32Array(count);
  const tags = new Uint32Array(count);
  for (let i = 0; i < count; i++) {
    const tag = r.uint();
    const len = r.uint();
    if (len > r.left()) throw new DecodeError("an item is longer than the message");
    const end = r.pos + len;
    bodies[i] = r.pos;
    tags[i] = tag;
    const body = new Reader(bytes.subarray(r.pos, end));
    body.span();
    const item = command(tag, body);
    if (item.kind === "image" && item.known && item.key !== null) {
      const file = pictures?.get(pictureId(item.key, item.format));
      if (file) {
        item.bytes = file;
        item.known = false;
      }
    }
    items.push(item);
    r.pos = end; // Fields a later version appends are skipped.
  }
  if (r.left() !== 0) throw new DecodeError("bytes follow the display list");
  return { kind: "list", list: { width, height, items, raw: { bytes, bodies, tags } } };
}

// A span map sent alone (`encode_spans`): the fragment's span, then each
// item's span and its glyphs' entries.
function spansMessage(r: Reader): SpanMap {
  const span = r.spanOf();
  const count = r.count(3);
  const items: ItemSpans[] = [];
  for (let i = 0; i < count; i++) {
    const item = r.spanOf();
    const n = r.count(3);
    const prev = { source: item.source, end: 0 };
    const glyphs: GlyphSpan[] = new Array(n);
    for (let g = 0; g < n; g++) glyphs[g] = { ...r.glyphSource(prev), text: [0, 0] };
    items.push({ span: item, text: "", glyphs });
  }
  if (r.left() !== 0) throw new DecodeError("bytes follow the span map");
  return { span, items };
}

/** The tag of an image item. */
const TAG_IMAGE = 4;

const TEXT = new TextDecoder("utf-8", { fatal: true });

const HANDLE_KINDS: HandleKind[] = ["block", "breadcrumb", "drag", "snap"];
const SEVERITIES: MarkSeverity[] = ["error", "warning", "info"];

// An overlay (`encode_overlay`): its marks, each a tag, its body's length
// and the body, whose bytes past what this version reads are skipped.
function overlayMessage(r: Reader): Overlay {
  const count = r.count(2);
  const marks: Mark[] = [];
  for (let i = 0; i < count; i++) {
    const tag = r.uint();
    const len = r.uint();
    if (len > r.left()) throw new DecodeError("a mark is longer than the message");
    const body = new Reader(r.bytes.subarray(r.pos, r.pos + len));
    r.pos += len;
    marks.push(mark(tag, body));
  }
  if (r.left() !== 0) throw new DecodeError("bytes follow the overlay");
  return { marks };
}

function mark(tag: number, r: Reader): Mark {
  switch (tag) {
    case 0: return { kind: "caret", x: r.f32(), y: r.f32(), height: r.f32() };
    case 1: return { kind: "selection", rect: r.rect() };
    case 2: {
      const handle = HANDLE_KINDS[r.u8()];
      if (!handle) throw new DecodeError("an unknown kind of handle");
      const rect = r.rect();
      const span = r.spanOf();
      const len = r.uint();
      if (len > r.left()) throw new DecodeError("an element's name is longer than its mark");
      const element = TEXT.decode(r.bytes.subarray(r.pos, r.pos + len));
      r.pos += len;
      return { kind: "handle", handle, rect, span, element };
    }
    case 3: return { kind: "override", rect: r.rect(), span: r.spanOf() };
    case 4: {
      const rect = r.rect();
      const severity = SEVERITIES[r.u8()];
      if (!severity) throw new DecodeError("an unknown severity");
      return { kind: "diagnostic", rect, severity };
    }
    case 5: return { kind: "misspelling", rect: r.rect() };
    default: return { kind: "unknown" }; // A mark of a later version.
  }
}

/**
 * The span map of a decoded list: the one sent after it (`withSpans`), or
 * read from the bytes it was decoded from, once. Null for a list that was
 * not decoded from bytes and has none.
 */
export function spanMap(list: DisplayList): SpanMap | null {
  if (list.spans) return list.spans;
  const raw = list.raw;
  if (!raw) return null;
  const r = new Reader(raw.bytes);
  r.pos = 5 + 8; // The header (magic, version, kind) and the list's size.
  const span = r.spanOf();
  const items: ItemSpans[] = new Array(list.items.length);
  for (let i = 0; i < list.items.length; i++) {
    r.pos = raw.bodies[i];
    const item = r.spanOf();
    let text = "";
    const glyphs: GlyphSpan[] = [];
    if (raw.tags[i] === 0) {
      r.skip(8); // The origin.
      r.uint(); // The font.
      r.skip(4); // The size.
      r.paint();
      const len = r.count(1);
      try {
        text = TEXT.decode(r.bytes.subarray(r.pos, r.pos + len));
      } catch {
        throw new DecodeError("a glyph run's text is not UTF-8");
      }
      r.pos += len;
      const n = r.count(6);
      let textEnd = 0;
      const prev = { source: item.source, end: 0 };
      for (let g = 0; g < n; g++) {
        r.uint(); // The id.
        r.skip(4); // The advance.
        const flags = r.u8();
        if (flags & 1) r.skip(4);
        if (flags & 2) r.skip(4);
        const range = r.range(textEnd);
        textEnd = range[1];
        glyphs.push({ ...r.glyphSource(prev), text: range });
      }
    }
    items[i] = { span: item, text, glyphs };
  }
  list.spans = { span, items };
  return list.spans;
}

/**
 * Gives a list the span map sent alone for it, for a page that looks the
 * same after an edit but whose sources moved (`Message::Spans`). Throws a
 * `DecodeError` when the map has another number of items or glyphs than
 * the list, as `DisplayList::set_spans` refuses it. The run texts and the
 * glyphs' ranges of them, which a span map does not carry, are kept.
 */
export function withSpans(list: DisplayList, spans: SpanMap): void {
  if (spans.items.length !== list.items.length) {
    throw new DecodeError("the span map has another number of items than the display list");
  }
  const old = spanMap(list);
  const items = spans.items.map((entry, i) => {
    const item = list.items[i];
    const count = item.kind === "glyphs" ? item.glyphs.length : 0;
    if (entry.glyphs.length !== count) {
      throw new DecodeError("the span map has another number of glyphs than the display list");
    }
    const before = old?.items[i];
    return {
      span: entry.span,
      text: before?.text ?? entry.text,
      glyphs: entry.glyphs.map((g, k) => ({ ...g, text: before?.glyphs[k]?.text ?? g.text })),
    };
  });
  list.spans = { span: spans.span, items };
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
    case 3: return { kind: "box", rect: r.rect() }; // Draws nothing.
    case TAG_IMAGE: {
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
      // How it is cropped and clipped, from a server that sends it, only
      // where it does not fill its box as it is.
      let clip: ImageClip | null = null;
      if (key !== null && r.left() >= 1) {
        if (r.u8() !== 1) throw new DecodeError("an image's clip flag is not 1");
        const view = r.rect();
        const radii: [number, number, number, number] = [r.f32(), r.f32(), r.f32(), r.f32()];
        clip = { view, radii };
      }
      return { kind: "image", rect, format, bytes, key, known, orientation, clip };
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
