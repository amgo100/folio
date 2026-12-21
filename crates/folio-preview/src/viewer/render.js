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
  FRAME_THICKNESS, MAX_CANVAS_PIXELS, SHOW_AFTER, clipRounded, decode, drawOriented,
  drawPath: drawPathWith, css,
} = FolioViewer;

// ---------------------------------------------------------------------
// Images.

// The server's figure generation: when it changes, the fonts of SVG text
// have changed, and every figure is fetched again (#532).
let figureGeneration = null;

// The images of the pages, by content hash (`FolioViewer.ImageCache`):
// rasters decoded from the bytes in the lists, figures fetched from
// `/figure/` as SVG, again after a failure that may pass, a few times,
// waiting longer each time, and after that with the next revision.
const imageCache = new FolioViewer.ImageCache(() => repaintImages(), (key, format) =>
  new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = "async";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("the figure did not load"));
    // The figure generation in the URL of an SVG figure, as the browser
    // reuses an image a document has loaded from the same URL whatever its
    // caching says. A PDF figure carries its fonts.
    const figures = format === 4 ? `figures=${figureGeneration}&` : "";
    img.src = `/figure/${key}.svg?${figures}token=${encodeURIComponent(token)}`;
  }));

// The image of a list item to draw (for `effects.js`), or undefined while
// it is not ready (the page is drawn again when it is); null when it
// cannot be shown.
function imageOf(item) {
  return imageCache.get(item);
}

// Drops the SVG figures the viewer has, so that the pages that show them
// are drawn with them fetched again, if `repaint`.
function dropFigures(repaint) {
  if (imageCache.dropFigures() && repaint) repaintImages();
}

// Figures that could not be fetched are asked for again with each
// revision.
function retryFailedImages() {
  imageCache.retryFailed();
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
  imageCache.prune(used);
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

// How many frames with holes were shown before SHOW_AFTER since the last
// report (`painted`).
let earlyHoles = 0;
// The canvas every page is drawn on first, and copied from to the page's
// own canvas once the frame is fit to show: one for every page's view.
const scratch = document.createElement("canvas");

// Draws a page at the current zoom through its `FolioViewer.PageView`. A
// frame with holes (glyphs or images not here yet) does not replace the
// last frame shown without holes at the same size: the old pixels stay
// until what is missing arrives, or for SHOW_AFTER at most (SPEC §12.2). A
// glyph at a quarter-pixel offset not here yet is drawn from another
// offset of it that is, which is no hole, and drawn again exactly when it
// comes. Returns whether the frame shown is exact.
function draw(page) {
  const { list, canvas } = page;
  if (!list || !canvas) return true;
  if (!page.view || page.view.canvas !== canvas) {
    page.view = new FolioViewer.PageView(canvas, { glyphs, images: imageCache }, () => redrawVisible(), scratch);
  }
  const view = page.view;
  if (view.list !== list) view.setList(list);
  if (page.forgotten) {
    view.forget();
    page.forgotten = false;
  }
  if (page.rewait) {
    view.rewait();
    page.rewait = false;
  }
  const dpr = window.devicePixelRatio || 1;
  const shown = view.draw(zoom * dpr);
  page.images = shown.images;
  page.holes = shown.holes;
  page.current = shown.current;
  // Holes shown before SHOW_AFTER, for whatever reason: not those shown
  // because what was missing took too long. Reported once.
  if (shown.early) earlyHoles++;
  page.drawn = shown.exact ? zoom * dpr : 0;
  return shown.exact;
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
  page.forgotten = true;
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
    if (!page.current) current = false;
    if (page.holes) holes = true;
    if (page.drawn !== zoom * dpr) exact = false;
  }
  const shown = [...visible].sort((a, b) => a - b);
  window.folioPainted({ revision, current, holes, early, exact, visible: shown });
}
