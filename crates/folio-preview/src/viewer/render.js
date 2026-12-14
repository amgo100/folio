// The drawing of display lists that `folio watch`'s viewer and `folio
// present`'s views share (SPEC §12.2, §11.4), on @folio/viewer
// (`packages/viewer`, bundled before this script as `FolioViewer`), which
// decodes `folio-render`'s wire format and draws lists with Canvas 2D: this
// script keeps the pages and the caches of one window, from glyphs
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

// What this script and those after it (`effects.js`, `viewer.js`) take
// from @folio/viewer. SHOW_AFTER is how long a page keeps showing its last
// frame without holes while its new frame waits for glyphs or images.
const {
  FRAME_THICKNESS, MAX_CANVAS_PIXELS, RASTER_TYPES, RETRY_AFTER, SHOW_AFTER,
  decode, contentHash, withoutExif, drawOriented, drawPath: drawPathWith, css,
} = FolioViewer;

// ---------------------------------------------------------------------
// Images.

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

// The glyphs, fetched from `/glyphs/` in batches (`FolioViewer.GlyphCache`).
let glyphs = newGlyphs();
// The server's font generation: when it changes, font ids may name other
// fonts, and every glyph is fetched again.
let fontGeneration = null;

function newGlyphs() {
  return new FolioViewer.GlyphCache({
    request: async (font, size, part) => {
      const url = `/glyphs/${font}?token=${encodeURIComponent(token)}&size=${size}&g=${part.join(",")}`;
      const response = await fetch(url);
      // The server has no such font: the glyphs are drawn as nothing until
      // the fonts change.
      if (response.status === 404) return null;
      if (!response.ok) throw new Error(`${response.status}`);
      return new Uint8Array(await response.arrayBuffer());
    },
    onChange: () => redrawVisible(),
  });
}

function dropGlyphs() {
  glyphs = newGlyphs();
}

// ---------------------------------------------------------------------
// Drawing.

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
  const state = FolioViewer.drawList(scratch.getContext("2d"), list, scale, { glyphs, images: { get: imageOf } });
  const waiting = state.waiting;
  page.images = state.images;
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

// Draws a run's glyphs (for `effects.js`); counts in `state` those not
// drawn (`missing`) and those drawn from another quarter-pixel offset
// (`approximate`).
function drawGlyphs(ctx, run, scale, state) {
  FolioViewer.drawGlyphs(ctx, run, scale, state, glyphs);
}

function drawPath(ctx, shape, scale) {
  drawPathWith(ctx, shape, scale);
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
