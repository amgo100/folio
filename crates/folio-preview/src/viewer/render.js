// The drawing of display lists that `folio watch`'s viewer and `folio
// present`'s views share (SPEC §12.2, §11.4): it decodes `folio-render`'s
// wire format and draws lists on canvases with Canvas 2D, from glyphs
// that the server rasterises at the current zoom (SPEC §12.4), and images:
// raster ones decoded from the bytes in the list, SVG and PDF figures as
// the SVG the server makes of them (`/figure/`). It keeps the pages it
// draws in `pages`, those on screen in `visible`, and the scale in
// `zoom`, which the script loaded after it (`viewer.js`, `present.js`)
// fills; that script also defines `revision`, which `painted` reports,
// and may define `onPainted`, which `painted` calls first.
"use strict";

const token = new URLSearchParams(location.search).get("token") || "";
const q = (id) => document.getElementById(id);

// The thickness of an object's frame, in points (`FRAME_THICKNESS`).
const FRAME_THICKNESS = 0.5;
// The most glyphs one `/glyphs/` request asks for.
const GLYPHS_PER_REQUEST = 800;
// The largest size in pixels the server rasterises glyphs at; larger ones
// are scaled up from it.
const MAX_GLYPH_SIZE = 2048;
// The most pixels a page's canvas holds; past it, a page is drawn at a
// lower resolution and stretched.
const MAX_CANVAS_PIXELS = 16 * 1024 * 1024;
// How long a glyph that could not be fetched waits before it is asked for
// again, in milliseconds.
const RETRY_AFTER = 2000;
// How long a page keeps showing its last frame without holes while its new
// frame waits for glyphs or images, in milliseconds; after that the new
// frame is shown with what it has.
const SHOW_AFTER = 1000;

// ---------------------------------------------------------------------
// The wire format (`folio_render::wire`, versions 2 and 3; overlays, the
// kind version 3 added, are not drawn here yet).

class DecodeError extends Error {}

class Reader {
  constructor(bytes) {
    this.bytes = bytes;
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.pos = 0;
  }
  left() { return this.bytes.length - this.pos; }
  u8() {
    if (this.pos >= this.bytes.length) throw new DecodeError("the display list ends early");
    return this.bytes[this.pos++];
  }
  // An unsigned varint, as a Number: exact below 2^53, which every value
  // the viewer reads is; spans, which may be larger, are only skipped.
  uint() {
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
  int() {
    const v = this.uint();
    return v % 2 === 0 ? v / 2 : -(v + 1) / 2;
  }
  count(min) {
    const n = this.uint();
    if (n * min > this.left()) throw new DecodeError("a count is larger than the message");
    return n;
  }
  f32() {
    if (this.left() < 4) throw new DecodeError("the display list ends early");
    const v = this.view.getFloat32(this.pos, true);
    this.pos += 4;
    if (!Number.isFinite(v)) throw new DecodeError("a length is not finite");
    return v;
  }
  point() { return { x: this.f32(), y: this.f32() }; }
  rect() { return { x: this.f32(), y: this.f32(), width: this.f32(), height: this.f32() }; }
  paint() {
    if (this.u8() !== 0) throw new DecodeError("an unknown paint");
    const [r, g, b, a] = [this.u8(), this.u8(), this.u8(), this.u8()];
    return { r, g, b, a };
  }
  span() { this.uint(); this.uint(); }
  skip(n) {
    if (n > this.left()) throw new DecodeError("the display list ends early");
    this.pos += n;
  }
}

// Decodes a message: `{ kind: "list", list }` or `{ kind: "spans" }`.
function decode(bytes) {
  const r = new Reader(bytes);
  if (r.u8() !== 0x46 || r.u8() !== 0x44 || r.u8() !== 0x4c) {
    throw new DecodeError("not a display list");
  }
  const version = r.u8();
  if (version !== 2 && version !== 3) throw new DecodeError(`display list format version ${version} is not supported`);
  const kind = r.u8();
  if (kind === 1) return { kind: "spans" };
  if (kind !== 0) throw new DecodeError(`unknown display list message kind ${kind}`);
  const width = r.f32();
  const height = r.f32();
  r.span();
  const count = r.count(2);
  const items = [];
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

function command(tag, r) {
  switch (tag) {
    case 0: { // Glyphs
      const origin = r.point();
      const font = r.uint();
      const size = r.f32();
      const fill = r.paint();
      r.skip(r.count(1)); // The text: for selection, which comes later.
      const n = r.count(6);
      const glyphs = new Array(n);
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
      const segments = [];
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
      let stroke = null;
      if (r.u8()) {
        stroke = {
          color: r.paint(),
          thickness: r.f32(),
          cap: ["butt", "round", "square"][r.u8()] || "butt",
          join: ["miter", "round", "bevel"][r.u8()] || "miter",
          miterLimit: r.f32(),
          dash: null,
        };
        if (r.u8()) {
          const k = r.count(4);
          const array = [];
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
      // Its content hash and whether its bytes were left out, because
      // this connection carried them before (`knownImages`); without
      // them, from an older server, the key is hashed when the image is
      // first drawn.
      let key = null;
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

// The content hash of an image file's bytes, as 16 hexadecimal digits: the
// hash `folio_component::Image::content_hash` takes, in 64-bit arithmetic
// on pairs of 32-bit halves, so that the viewer names a figure to the
// server as the server does. `preview.rs` checks it against the server's.
function contentHash(bytes) {
  let h = 0x243f6a88, l = 0x85a308d3;
  // (h, l) = (h, l) * (bh, bl) mod 2^64.
  const mul = (bh, bl) => {
    const a0 = l & 0xffff, a1 = l >>> 16, b0 = bl & 0xffff, b1 = bl >>> 16;
    const p00 = a0 * b0, p01 = a0 * b1, p10 = a1 * b0;
    const mid = (p00 >>> 16) + (p01 & 0xffff) + (p10 & 0xffff);
    const hi = (a1 * b1 + (p01 >>> 16) + (p10 >>> 16) + Math.floor(mid / 0x10000)
      + Math.imul(h, bl) + Math.imul(l, bh)) >>> 0;
    l = (((mid & 0xffff) << 16) | (p00 & 0xffff)) >>> 0;
    h = hi;
  };
  // state = (state.rotate_left(5) ^ word) * K.
  const mix = (wh, wl) => {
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

// ---------------------------------------------------------------------
// Images.

// The media types of the raster formats of the wire format's format byte;
// 4 (SVG) and 5 (PDF) are figures the server converts.
const RASTER_TYPES = ["image/jpeg", "image/png", "image/webp", "image/gif"];

// Content hash → { source } once settled, `source` an ImageBitmap or an
// <img> to draw, or null when the image cannot be shown; { pending } while
// it is decoded or fetched, or waits to be fetched again, `pending` an
// object that names the request.
let imageCache = new Map();
// Content hash and format (`hash/format`) → the bytes of the images of the
// pages the viewer has,
// which later lists name alone: the server sends an image whole once and
// then names it while the client's pages show it (the viewer says it
// keeps them in `visible`).
let knownImages = new Map();
// Content hash → how many times fetching a figure has failed.
const imageFailures = new Map();
// How many times a figure is fetched again after a failure that may pass.
const IMAGE_RETRIES = 3;
// The content hashes of the SVG figures in `imageCache`, which the server
// converts with the fonts of SVG text.
const figureKeys = new Set();
// The server's figure generation: when it changes, the fonts of SVG text
// have changed, and every figure is fetched again (#532).
let figureGeneration = null;

// Drops the figures the viewer has, so that the pages that show them are
// drawn with them fetched again, if `repaint`.
function dropFigures(repaint) {
  for (const key of figureKeys) {
    const entry = imageCache.get(key);
    if (entry && entry.source && entry.source.close) entry.source.close();
    imageCache.delete(key);
    imageFailures.delete(key);
  }
  figureKeys.clear();
  if (repaint) repaintImages();
}

// A JPEG without its Exif segments (APP1 that starts with "Exif\0"), so
// that the browser decodes its pixels as stored: the viewer turns them as
// the server's orientation says (`drawOriented`), as the PDF writer and
// `folio-render` do, rather than as the browser reads Exif data.
function withoutExif(bytes) {
  if (bytes.length < 4 || bytes[0] !== 0xff || bytes[1] !== 0xd8) return bytes;
  const keep = [bytes.subarray(0, 2)];
  let at = 2;
  let dropped = false;
  // Segments up to the start of the scan, each a marker and a length,
  // read as `folio-component` reads them for the orientation: fill bytes
  // before a marker and markers without a length are kept as they are.
  while (at + 2 <= bytes.length && bytes[at] === 0xff) {
    const marker = bytes[at + 1];
    if (marker === 0xff) {
      keep.push(bytes.subarray(at, at + 1));
      at += 1;
      continue;
    }
    if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) {
      keep.push(bytes.subarray(at, at + 2));
      at += 2;
      continue;
    }
    if (marker === 0xda || marker === 0xd9 || at + 4 > bytes.length) break;
    const end = at + 2 + Math.max(2, (bytes[at + 2] << 8) | bytes[at + 3]);
    if (end > bytes.length) break;
    const exif = marker === 0xe1 && end - at >= 10 && bytes[at + 4] === 0x45
      && bytes[at + 5] === 0x78 && bytes[at + 6] === 0x69 && bytes[at + 7] === 0x66
      && bytes[at + 8] === 0;
    if (exif) dropped = true;
    else keep.push(bytes.subarray(at, end));
    at = end;
  }
  if (!dropped) return bytes;
  keep.push(bytes.subarray(at));
  return new Blob(keep);
}

// Draws an image's stored pixels turned as `orientation` (an Exif value,
// 1 to 8) says, to fill the box at (x, y), w × h in canvas pixels: the
// stored image is drawn at its size turned back, through the map that
// `Orientation::transform` of `folio-component` gives.
function drawOriented(ctx, source, orientation, x, y, w, h) {
  const swaps = orientation >= 5;
  const sw = swaps ? h : w, sh = swaps ? w : h;
  const maps = {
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
    // Also when the browser cannot draw the image, so that what follows on
    // the page is drawn where it belongs.
    ctx.setTransform(1, 0, 0, 1, 0, 0);
  }
}

// The image of a list item to draw, or undefined while it is not ready
// (the page is drawn again when it is); null when it cannot be shown.
// An item's bytes are hashed when it is first drawn, so pages that are
// not shown cost nothing.
function imageOf(item) {
  if (item.key === null) item.key = contentHash(item.bytes);
  const key = item.key;
  const cached = imageCache.get(key);
  if (cached) return cached.pending ? undefined : cached.source;
  const request = {};
  imageCache.set(key, { pending: request });
  // Whether this request is still the one the cache waits for.
  const current = () => {
    const entry = imageCache.get(key);
    return entry !== undefined && entry.pending === request;
  };
  const settle = (source) => {
    if (!current()) {
      if (source && source.close) source.close();
      return;
    }
    imageCache.set(key, { source });
    repaintImages();
  };
  if (item.format < RASTER_TYPES.length) {
    const type = RASTER_TYPES[item.format];
    const bytes = item.format === 0 ? withoutExif(item.bytes) : item.bytes;
    createImageBitmap(new Blob([bytes], { type })).then(
      (bitmap) => settle(bitmap),
      () => settle(null), // Bytes that do not decode never will.
    );
  } else if (item.format === 4 || item.format === 5) {
    // A PDF figure carries its fonts; an SVG figure's text is set in the
    // fonts of SVG text.
    if (item.format === 4) figureKeys.add(key);
    const img = new Image();
    img.decoding = "async";
    img.onload = () => {
      if (current()) imageFailures.delete(key);
      settle(img);
    };
    img.onerror = () => {
      if (!current()) return;
      // A failure that may pass (the network, the server): fetched again
      // after a while, a few times, waiting longer each time; after that,
      // with the next revision.
      const failures = (imageFailures.get(key) || 0) + 1;
      imageFailures.set(key, failures);
      if (failures > IMAGE_RETRIES) return settle(null);
      setTimeout(() => {
        if (!current()) return;
        imageCache.delete(key);
        repaintImages();
      }, RETRY_AFTER * 2 ** (failures - 1));
    };
    // The figure generation in the URL of an SVG figure, as the browser
    // reuses an image a document has loaded from the same URL whatever its
    // caching says.
    const figures = item.format === 4 ? `figures=${figureGeneration}&` : "";
    img.src = `/figure/${key}.svg?${figures}token=${encodeURIComponent(token)}`;
  } else {
    imageCache.set(key, { source: null }); // A format of a later version.
  }
  return undefined;
}

// Figures that could not be fetched are asked for again with each
// revision.
function retryFailedImages() {
  for (const key of imageFailures.keys()) {
    const entry = imageCache.get(key);
    if (entry && !entry.pending && entry.source === null) imageCache.delete(key);
    imageFailures.delete(key);
  }
}

// Draws again the pages with images, once one is ready or asked for again.
function repaintImages() {
  for (const page of pages) if (page && page.images) page.drawn = 0;
  redrawVisible();
}

// Drops the images that no page's list holds as far as the viewer knows:
// lists not drawn yet have not hashed their images, so an image only they
// hold is decoded again when they are drawn.
function pruneImages() {
  const used = new Set();
  for (const page of pages) {
    if (!page || !page.list) continue;
    for (const item of page.list.items) if (item.kind === "image" && item.key) used.add(item.key);
  }
  for (const [key, entry] of imageCache) {
    if (used.has(key)) continue;
    if (entry.source && entry.source.close) entry.source.close();
    imageCache.delete(key);
    imageFailures.delete(key);
    figureKeys.delete(key);
  }
}

// ---------------------------------------------------------------------
// Glyphs, rasterised by the server.

// `font|size|id|sub` → { left, top, width, height, mask } or null (no
// outline); undefined while a request is out.
let glyphCache = new Map();
// `font|size` → Set of `id.sub` wanted.
let glyphWants = new Map();
let glyphTimer = 0;
// Tinted copies of masks: mask → Map(colour → canvas).
let tinted = new WeakMap();
// `font|size|id|sub` → when a glyph that could not be fetched is asked for
// again.
let failed = new Map();
let retryTimer = 0;
// The server's font generation: when it changes, font ids may name other
// fonts, and every glyph is fetched again.
let fontGeneration = null;

function dropGlyphs() {
  glyphCache = new Map();
  glyphWants = new Map();
  tinted = new WeakMap();
  failed = new Map();
}

// A glyph that could not be fetched, for a reason that may pass (the
// network, the server): asked for again after a while.
function glyphFailed(key) {
  glyphCache.delete(key);
  failed.set(key, Date.now() + RETRY_AFTER);
  armRetry();
}

// Redraws when the earliest failed glyph is due again.
function armRetry() {
  if (retryTimer || failed.size === 0) return;
  let due = Infinity;
  for (const at of failed.values()) if (at < due) due = at;
  retryTimer = setTimeout(() => {
    retryTimer = 0;
    redrawVisible();
    // Glyphs not due yet, or not on a visible page, wait for the next.
    const now = Date.now();
    for (const [key, at] of failed) if (at <= now) failed.delete(key);
    armRetry();
  }, Math.max(0, due - Date.now()));
}

function wantGlyph(font, size, id, sub) {
  const key = `${font}|${size}`;
  let set = glyphWants.get(key);
  if (!set) glyphWants.set(key, (set = new Set()));
  set.add(`${id}.${sub}`);
  if (!glyphTimer) glyphTimer = setTimeout(fetchGlyphs, 0);
}

async function fetchGlyphs() {
  glyphTimer = 0;
  const wants = [...glyphWants];
  glyphWants.clear();
  const cache = glyphCache;
  const requests = [];
  for (const [key, set] of wants) {
    const [font, size] = key.split("|");
    const keyOf = (g) => `${key}|${g.replace(".", "|")}`;
    const all = [...set].filter((g) => !cache.has(keyOf(g)));
    for (const g of all) cache.set(keyOf(g), undefined);
    for (let i = 0; i < all.length; i += GLYPHS_PER_REQUEST) {
      const part = all.slice(i, i + GLYPHS_PER_REQUEST);
      const url = `/glyphs/${font}?token=${encodeURIComponent(token)}&size=${size}&g=${part.join(",")}`;
      requests.push(fetch(url).then(async (response) => {
        if (cache !== glyphCache) return false;
        if (response.status === 404) {
          // The server has no such font: the glyphs are drawn as nothing
          // until the fonts change.
          for (const g of part) cache.set(keyOf(g), null);
          return true;
        }
        if (!response.ok) throw new Error(`${response.status}`);
        const bytes = new Uint8Array(await response.arrayBuffer());
        // Glyphs of fonts the server has replaced since are dropped.
        if (cache !== glyphCache) return false;
        const count = readGlyphs(font, size, bytes);
        // Glyphs an answer left out past its size limit are asked for
        // again at once, as long as answers hold some; otherwise later.
        for (const g of part) {
          if (glyphCache.get(keyOf(g)) !== undefined) continue;
          if (count > 0) {
            glyphCache.delete(keyOf(g));
            wantGlyph(font, size, ...g.split("."));
          } else {
            glyphFailed(keyOf(g));
          }
        }
        return true;
      }).catch(() => {
        if (cache !== glyphCache) return false;
        // Glyphs read before the answer broke off are kept.
        for (const g of part) if (cache.get(keyOf(g)) === undefined) glyphFailed(keyOf(g));
        return false;
      }));
    }
  }
  const done = await Promise.all(requests);
  if (done.some(Boolean)) redrawVisible();
}

function readGlyphs(font, size, bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const count = view.getUint32(0, true);
  let at = 4;
  for (let i = 0; i < count; i++) {
    const id = view.getUint16(at, true);
    const sub = bytes[at + 2];
    const left = view.getInt32(at + 4, true);
    const top = view.getInt32(at + 8, true);
    const width = view.getUint32(at + 12, true);
    const height = view.getUint32(at + 16, true);
    at += 20;
    let glyph = null;
    if (width > 0 && height > 0) {
      const mask = document.createElement("canvas");
      mask.width = width;
      mask.height = height;
      const pixels = new ImageData(width, height);
      const coverage = bytes.subarray(at, at + width * height);
      for (let p = 0; p < coverage.length; p++) pixels.data[p * 4 + 3] = coverage[p];
      mask.getContext("2d").putImageData(pixels, 0, 0);
      glyph = { left, top, width, height, mask };
    }
    at += width * height;
    glyphCache.set(`${font}|${size}|${id}|${sub}`, glyph);
  }
  return count;
}

// The mask in a colour: black masks are drawn as they are.
function inColour(glyph, fill) {
  if (fill.r === 0 && fill.g === 0 && fill.b === 0 && fill.a === 255) return glyph.mask;
  let copies = tinted.get(glyph.mask);
  if (!copies) tinted.set(glyph.mask, (copies = new Map()));
  const key = `${fill.r},${fill.g},${fill.b},${fill.a}`;
  let copy = copies.get(key);
  if (!copy) {
    copy = document.createElement("canvas");
    copy.width = glyph.width;
    copy.height = glyph.height;
    const ctx = copy.getContext("2d");
    ctx.drawImage(glyph.mask, 0, 0);
    ctx.globalCompositeOperation = "source-in";
    ctx.fillStyle = css(fill);
    ctx.fillRect(0, 0, glyph.width, glyph.height);
    copies.set(key, copy);
  }
  return copy;
}

// ---------------------------------------------------------------------
// Drawing.

const css = (c) => `rgba(${c.r},${c.g},${c.b},${c.a / 255})`;

// The pages: { list, el, canvas, img, marks, drawn } by index.
let pages = [];
let zoom = 0; // CSS pixels per point; 0 until the first fit.
const visible = new Set();

// The canvas every page is drawn on first, and copied from to the page's
// own canvas once the frame is fit to show.
const scratch = document.createElement("canvas");
// When a page that kept its last frame is drawn again to show what it has,
// and the time it is due.
let lateTimer = 0;
let lateAt = 0;
// How many frames with holes were shown before SHOW_AFTER since the last
// report (`painted`).
let earlyHoles = 0;

// Draws a page at the current zoom. A frame with holes (glyphs or images
// not here yet) does not replace the last frame shown without holes at
// the same size: the old pixels stay until what is missing arrives, or for
// SHOW_AFTER at most (SPEC §12.2). A glyph at a quarter-pixel offset not
// here yet is drawn from another offset of it that is, which is no hole,
// and drawn again exactly when it comes. Returns whether the frame shown
// is exact.
function draw(page) {
  const { list, canvas } = page;
  if (!list || !canvas) return true;
  const dpr = window.devicePixelRatio || 1;
  const area = list.width * list.height;
  const scale = Math.min(zoom * dpr, Math.sqrt(MAX_CANVAS_PIXELS / Math.max(1, area)));
  const width = Math.max(1, Math.round(list.width * scale));
  const height = Math.max(1, Math.round(list.height * scale));
  if (scratch.width !== width) scratch.width = width;
  if (scratch.height !== height) scratch.height = height;
  const ctx = scratch.getContext("2d");
  // The state the page before left, which a page drawn first would not
  // see.
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "low";
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = "source-over";
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, width, height);
  const state = { missing: 0, approximate: 0 };
  let waiting = false;
  page.images = false;
  for (const item of list.items) {
    if (item.kind === "image") {
      page.images = true;
      const source = imageOf(item);
      if (source === undefined) waiting = true;
      else if (source && item.rect.width > 0 && item.rect.height > 0) {
        const { x, y, width: w, height: h } = item.rect;
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = "high";
        try {
          drawOriented(ctx, source, item.orientation, x * scale, y * scale, w * scale, h * scale);
        } catch (e) {
          // An image the browser cannot draw (an SVG without a size) is
          // left out, and the rest of the page is drawn.
        }
      }
    } else if (item.kind === "glyphs") {
      drawGlyphs(ctx, item, scale, state);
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
  const holes = state.missing > 0 || waiting;
  const exact = !holes && state.approximate === 0;
  const now = Date.now();
  const size = `${width}x${height}`;
  // The page's canvas holds a frame without holes at this size.
  const kept = page.shown === size;
  if (holes && kept && !page.waitingSince) page.waitingSince = now;
  const late = holes && kept && now - page.waitingSince >= SHOW_AFTER;
  if (!holes || !kept || late) {
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    const out = canvas.getContext("2d");
    out.setTransform(1, 0, 0, 1, 0, 0);
    out.drawImage(scratch, 0, 0);
    page.shown = holes ? null : size;
    page.shownList = list;
    page.holes = holes;
    // Holes shown before SHOW_AFTER, for whatever reason: not those shown
    // because what was missing took too long. Reported once.
    if (holes && !late) earlyHoles++;
    page.waitingSince = 0;
  } else {
    const due = page.waitingSince + SHOW_AFTER;
    if (!lateTimer || due < lateAt) {
      clearTimeout(lateTimer);
      lateAt = due;
      lateTimer = setTimeout(() => {
        lateTimer = 0;
        redrawVisible();
      }, Math.max(0, due - now));
    }
  }
  page.drawn = exact ? zoom * dpr : 0;
  return exact;
}

// Draws a run's glyphs; counts in `state` those not drawn (`missing`) and
// those drawn from another quarter-pixel offset (`approximate`).
function drawGlyphs(ctx, run, scale, state) {
  const want = Math.round(run.size * scale * 4) / 4;
  if (!(want > 0)) return;
  // Glyphs larger than the server rasterises are scaled up.
  const size = Math.min(want, MAX_GLYPH_SIZE);
  const stretch = want / size;
  let pen = run.origin.x;
  const now = Date.now();
  for (const g of run.glyphs) {
    const x = (pen + g.dx) * scale;
    const y = Math.round((run.origin.y + g.dy) * scale);
    pen += g.advance;
    const ix = Math.floor(x);
    const sub = stretch > 1 ? 0 : Math.min(3, Math.floor((x - ix) * 4));
    const key = `${run.font}|${size}|${g.id}|${sub}`;
    let glyph = glyphCache.get(key);
    // Where the mask is drawn, past `ix`, in pixels.
    let shift = 0;
    if (glyph === undefined) {
      const waiting = glyphCache.has(key) || (failed.get(key) || 0) > now;
      if (!waiting) {
        failed.delete(key);
        wantGlyph(run.font, size, g.id, sub);
      }
      // The nearest offset here stands in, a quarter pixel or so off;
      // stretched glyphs have only the one.
      for (const d of stretch > 1 ? [] : [1, -1, 2, -2, 3, -3]) {
        const other = sub + d;
        if (other < 0 || other > 3) continue;
        const near = glyphCache.get(`${run.font}|${size}|${g.id}|${other}`);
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
      ctx.drawImage(inColour(glyph, run.fill), x + glyph.left * stretch, y + glyph.top * stretch,
        glyph.width * stretch, glyph.height * stretch);
    } else if (glyph) {
      ctx.drawImage(inColour(glyph, run.fill), ix + glyph.left + shift, y + glyph.top);
    }
  }
}

function drawPath(ctx, shape, scale) {
  const path = new Path2D();
  for (const [op, a, b, c] of shape.segments) {
    if (op === "M") path.moveTo(a.x, a.y);
    else if (op === "L") path.lineTo(a.x, a.y);
    else if (op === "C") path.bezierCurveTo(a.x, a.y, b.x, b.y, c.x, c.y);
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

// Draws a page again from nothing: its glyphs may be of other fonts now,
// so its last frame is not kept either.
function forget(page) {
  page.drawn = 0;
  page.shown = null;
}

function redrawVisible() {
  const dpr = window.devicePixelRatio || 1;
  for (const i of visible) {
    const page = pages[i];
    if (page && page.drawn !== zoom * dpr) draw(page);
  }
  painted();
}

// Tells a test or benchmark that drives the viewer (`folioPainted`, which
// Playwright defines) what the visible pages show: the revision, whether
// every one shows its current list (`current`), whether any shows a frame
// with holes (`holes`), how many frames with holes were shown before
// SHOW_AFTER ran out since the last report (`early`: on a page that had
// no frame without holes to keep, or a fault), and whether every one is
// exact, with no glyph drawn from another quarter-pixel offset.
function painted() {
  // The script loaded after this one may follow each paint.
  if (typeof onPainted === "function") onPainted();
  if (typeof window.folioPainted !== "function") return;
  const dpr = window.devicePixelRatio || 1;
  let current = true;
  let holes = false;
  const early = earlyHoles;
  earlyHoles = 0;
  let exact = true;
  for (const i of visible) {
    const page = pages[i];
    if (!page || !page.list) continue;
    if (page.shownList !== page.list) current = false;
    if (page.holes) holes = true;
    if (page.drawn !== zoom * dpr) exact = false;
  }
  const shown = [...visible].sort((a, b) => a - b);
  window.folioPainted({ revision, current, holes, early, exact, visible: shown });
}
