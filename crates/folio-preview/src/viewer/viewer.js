// The viewer of `folio watch` (SPEC §12.2): it receives the display lists
// of the pages over the websocket, in `folio-render`'s wire format, and
// draws them (`render.js`, loaded before it) on canvases with Canvas 2D, from glyphs that the server
// rasterises at the current zoom (SPEC §12.4), and images: raster ones
// decoded from the bytes in the list, SVG and PDF figures as the SVG the
// server makes of them (`/figure/`). A click asks the server for
// the source it shows; the server tells it where an editor's cursor is
// (`reveal`) and where the diagnostics point (`overlays`), and it shows
// each page's baseline grid on request (`grids`). The protocol is
// documented in `folio-preview`'s crate documentation.
"use strict";

const pagesEl = q("pages");
const statusLine = q("status");
const sourceLine = q("source");
const banner = q("banner");
const problems = q("problems");
const problemsSummary = q("problems-summary");
const list = q("diagnostics");

// Whether the zoom follows the width of the window.
let fitting = true;


// ---------------------------------------------------------------------
// Pages on screen.

const observer = new IntersectionObserver((entries) => {
  for (const entry of entries) {
    const i = Number(entry.target.dataset.index);
    if (entry.isIntersecting) visible.add(i);
    else {
      visible.delete(i);
      // Shown again, it waits afresh for what it lacks.
      if (pages[i]) pages[i].rewait = true;
    }
  }
  redrawVisible();
  sendVisible();
}, { rootMargin: "200px" });

let socket = null;
let lastVisible = "";
function sendVisible() {
  const pagesShown = [...visible].sort((a, b) => a - b);
  const text = JSON.stringify({ type: "visible", pages: pagesShown, images: true });
  if (socket && socket.readyState === WebSocket.OPEN && text !== lastVisible) {
    socket.send(text);
    lastVisible = text;
  }
}

function pageElement(i) {
  let page = pages[i];
  if (page) return page;
  const el = document.createElement("div");
  el.className = "page";
  el.dataset.index = String(i);
  el.setAttribute("aria-label", `Page ${i + 1}`);
  const canvas = document.createElement("canvas");
  el.appendChild(canvas);
  // On the page, so that clicks on marks count too.
  el.addEventListener("click", (event) => click(i, event));
  pagesEl.appendChild(el);
  observer.observe(el);
  page = {
    list: null, el, canvas, img: null, size: null, marks: [], drawn: 0, images: false, grid: null,
    // Its `FolioViewer.PageView` (`draw`), what that last showed, and
    // whether its next frame keeps no frame (`forgotten`) or waits afresh
    // (`rewait`).
    view: null, current: false, holes: false, forgotten: false, rewait: false,
    // The content hashes of the images of the last list sent for the page.
    imageKeys: [],
  };
  pages[i] = page;
  return page;
}

function layoutPage(page) {
  const size = page.list || page.size || { width: 595, height: 842 };
  const w = size.width;
  const h = size.height;
  page.el.style.width = `${w * zoom}px`;
  page.el.style.height = `${h * zoom}px`;
}

function fitZoom() {
  const widest = Math.max(1, ...pages.map((p) => (p && (p.list || p.size) ? (p.list || p.size).width : 0)));
  const room = Math.max(200, pagesEl.clientWidth - 32);
  return Math.min(4, Math.max(0.25, room / widest));
}

function setZoom(value) {
  zoom = value;
  for (const page of pages) if (page) layoutPage(page);
  placeMarks();
  redrawVisible();
}

// A page whose display list cannot be decoded is shown as the server
// renders it.
function showImage(page, i, revision) {
  if (page.list) page.size = { width: page.list.width, height: page.list.height };
  // The canvas, hidden behind the image, no longer holds a frame to keep.
  page.forgotten = true;
  page.list = null;
  if (!page.img) {
    page.img = document.createElement("img");
    page.img.alt = `Page ${i + 1}`;
    // The PNG is at 96 dpi: its size in points is three quarters of it.
    page.img.addEventListener("load", () => {
      page.size = { width: page.img.naturalWidth * 0.75, height: page.img.naturalHeight * 0.75 };
      layoutPage(page);
      placeMarks();
      // The grid is drawn over the page's size, known now.
      showGrid(i);
    });
    page.el.insertBefore(page.img, page.canvas.nextSibling);
  }
  page.img.src = `/page/${i}.png?token=${encodeURIComponent(token)}&r=${revision}`;
}

// ---------------------------------------------------------------------
// Source sync and diagnostics.

let revision = 0;
let overlays = [];
let diagnostics = [];

function click(i, event) {
  const page = pages[i];
  if (!page || !socket || socket.readyState !== WebSocket.OPEN || !zoom) return;
  const box = page.el.getBoundingClientRect();
  const x = (event.clientX - box.left) / zoom;
  const y = (event.clientY - box.top) / zoom;
  socket.send(JSON.stringify({ type: "click", revision, page: i, x, y }));
}

function where(location) {
  return `${location.path}:${location.start.line}:${location.start.column}`;
}

function showSource(message) {
  sourceLine.textContent = message.location ? where(message.location) : "";
}

function mark(page, rect, className, title) {
  const el = document.createElement("div");
  el.className = `mark ${className}`;
  el.dataset.rect = JSON.stringify(rect);
  if (title) el.title = title;
  page.el.appendChild(el);
  page.marks.push(el);
  placeMark(el);
  return el;
}

function placeMark(el) {
  const [x, y, w, h] = JSON.parse(el.dataset.rect);
  el.style.left = `${x * zoom}px`;
  el.style.top = `${y * zoom}px`;
  el.style.width = `${Math.max(2, w * zoom)}px`;
  el.style.height = `${Math.max(2, h * zoom)}px`;
}

function placeMarks() {
  for (const page of pages) if (page) for (const el of page.marks) placeMark(el);
}

function clearMarks(kind) {
  for (const page of pages) {
    if (!page) continue;
    page.marks = page.marks.filter((el) => {
      if (!el.classList.contains(kind)) return true;
      el.remove();
      return false;
    });
  }
}

function reveal(message) {
  if (message.revision !== revision) return;
  clearMarks("reveal");
  let first = null;
  for (const area of message.areas) {
    const page = pages[area.page];
    if (!page) continue;
    const el = mark(page, area.rect, "reveal");
    if (!first) first = el;
  }
  if (first) scrollToMark(first);
}

function scrollToMark(el) {
  const box = el.getBoundingClientRect();
  const header = document.querySelector("header").getBoundingClientRect().height;
  const roomy = box.top >= header + 40 && box.bottom <= window.innerHeight - 40;
  if (!roomy) {
    window.scrollBy({ top: box.top - (window.innerHeight + header) / 2, behavior: "auto" });
  }
}

// ---------------------------------------------------------------------
// The baseline grid (SPEC §7.3): each page's lines, and the body's lines
// off it, shown on request.

const SVG = "http://www.w3.org/2000/svg";
// The most grid lines drawn on a page.
const MAX_GRID_LINES = 2000;
const gridButton = q("grid");
// Each page's grid as the server last sent it, or null.
let grids = [];
let gridShown = false;
try {
  gridShown = localStorage.getItem("folio.grid") === "1";
} catch (e) {
  // Storage may be blocked; the grid starts hidden.
}
gridButton.setAttribute("aria-pressed", String(gridShown));

function setGrid(on) {
  gridShown = on;
  gridButton.setAttribute("aria-pressed", String(on));
  try {
    localStorage.setItem("folio.grid", on ? "1" : "0");
  } catch (e) {
    // Not remembered.
  }
  showGrids();
}

function svgLine(svg, className, x1, x2, y) {
  const line = document.createElementNS(SVG, "line");
  line.setAttribute("class", className);
  line.setAttribute("x1", String(x1));
  line.setAttribute("x2", String(x2));
  line.setAttribute("y1", String(y));
  line.setAttribute("y2", String(y));
  svg.appendChild(line);
}

function showGrids() {
  for (let i = 0; i < pages.length; i++) showGrid(i);
}

// Draws page i's grid, if it has one and the grid is shown.
function showGrid(i) {
  const page = pages[i];
  if (!page) return;
  if (page.grid) {
    page.grid.remove();
    page.grid = null;
  }
  const grid = grids[i];
  if (!gridShown || !grid) return;
  const size = page.list || page.size || { width: 595, height: 842 };
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("class", "grid");
  svg.setAttribute("viewBox", `0 0 ${size.width} ${size.height}`);
  svg.setAttribute("preserveAspectRatio", "none");
  svg.setAttribute("aria-hidden", "true");
  const [x, y, w, h] = grid.rect;
  for (let k = 0; k < MAX_GRID_LINES; k++) {
    const line = grid.first + k * grid.step;
    if (line > y + h + 0.01) break;
    svgLine(svg, "grid-line", x, x + w, line);
  }
  // A line off the grid is marked across the area, with a tick beside it.
  for (const off of grid.off) {
    svgLine(svg, "off-line", x, x + w, off);
    svgLine(svg, "off-tick", Math.max(0, x - 10), Math.max(0, x - 2), off);
  }
  page.el.appendChild(svg);
  page.grid = svg;
}

gridButton.addEventListener("click", () => setGrid(!gridShown));

function showOverlays() {
  clearMarks("error");
  clearMarks("warning");
  const marked = new Map();
  for (const overlay of overlays) {
    const d = diagnostics[overlay.diagnostic];
    const page = pages[overlay.page];
    if (!d || !page) continue;
    const kind = d.severity === "error" ? "error" : "warning";
    for (const rect of overlay.rects) {
      const el = mark(page, rect, kind, d.message);
      if (!marked.has(overlay.diagnostic)) marked.set(overlay.diagnostic, el);
    }
  }
  return marked;
}

function showDiagnostics(marked) {
  const errors = diagnostics.filter((d) => d.severity === "error").length;
  const warnings = diagnostics.length - errors;
  problems.hidden = diagnostics.length === 0;
  problemsSummary.textContent = [
    errors && `${errors} error${errors === 1 ? "" : "s"}`,
    warnings && `${warnings} warning${warnings === 1 ? "" : "s"}`,
  ].filter(Boolean).join(", ");
  if (errors) problems.open = true;
  list.replaceChildren(...diagnostics.map((d, i) => {
    const li = document.createElement("li");
    li.className = d.severity;
    const at = d.location ? `${where(d.location)}: ` : "";
    li.textContent = `${at}${d.severity}: ${d.message}`;
    const el = marked.get(i);
    if (el) {
      li.classList.add("marked");
      li.title = "Show on the page";
      li.addEventListener("click", () => scrollToMark(el));
    }
    return li;
  }));
}

// ---------------------------------------------------------------------
// The websocket.

// The revision being received: its update message and lists by page.
let incoming = null;

// Content hash and format (`hash/format`) → the bytes of the images of the
// pages the viewer has, which later lists name alone: the server sends an
// image whole once and then names it while the client's pages show it
// (the viewer says it keeps them in `visible`).
let knownImages = new Map();

function connect() {
  const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws?token=${encodeURIComponent(token)}`);
  ws.binaryType = "arraybuffer";
  socket = ws;
  ws.onmessage = (event) => {
    if (typeof event.data !== "string") {
      if (!incoming) return;
      const bytes = new Uint8Array(event.data);
      if (bytes.length < 4) return;
      const index = new DataView(event.data).getUint32(0, true);
      let decoded;
      try {
        decoded = decode(bytes.subarray(4));
      } catch (e) {
        decoded = { kind: "error", error: e };
      }
      incoming.frames.push([index, decoded]);
      return;
    }
    const message = JSON.parse(event.data);
    if (message.type === "update") incoming = { update: message, frames: [] };
    else if (message.type === "done" && incoming) apply(incoming);
    else if (message.type === "source") showSource(message);
    else if (message.type === "reveal") reveal(message);
  };
  ws.onopen = () => {
    statusLine.textContent = "Connected";
    lastVisible = "";
    sendVisible();
  };
  ws.onclose = () => {
    socket = null;
    incoming = null;
    // A new connection is sent every image again, and every grid.
    knownImages = new Map();
    grids = [];
    // The server may come back as another process, with other fonts.
    fontGeneration = null;
    figureGeneration = null;
    dropGlyphs();
    dropFigures(false);
    for (const page of pages) if (page) forget(page);
    statusLine.textContent = "Disconnected: is `folio watch` still running?";
    setTimeout(connect, 1000);
  };
}

// The hashes of images lists named alone that the viewer lacks, which it
// asks the server for after the update.
const missing = new Set();

function apply({ update, frames }) {
  incoming = null;
  revision = update.revision;
  if (update.fonts !== undefined && update.fonts !== fontGeneration) {
    if (fontGeneration !== null) {
      dropGlyphs();
      for (const page of pages) if (page) forget(page);
    }
    fontGeneration = update.fonts;
  }
  let figuresChanged = false;
  if (update.figures !== undefined && update.figures !== figureGeneration) {
    // Not on the first update of a connection, which shows every page.
    figuresChanged = figureGeneration !== null;
    // Set first: the pages drawn again fetch their figures by it. Figures
    // fetched before it was known (while disconnected) are dropped too.
    // The pages are drawn again at the end, from the lists of this update.
    figureGeneration = update.figures;
    if (imageCache.dropFigures()) {
      for (const page of pages) if (page && page.images) page.drawn = 0;
    }
  }
  while (pages.length > update.pages) {
    const page = pages.pop();
    if (page) {
      observer.unobserve(page.el);
      page.el.remove();
      visible.delete(pages.length);
    }
  }
  // Pages are made in order, since lists arrive visible pages first.
  for (let i = 0; i < update.pages; i++) pageElement(i);
  for (const [i, decoded] of frames) {
    if (i >= update.pages) continue;
    const page = pages[i];
    if (decoded.kind === "list") {
      // The images of the list the server sent, which it names alone from
      // now on, whether or not the page can be drawn from it.
      // By content hash and format, as the server names them.
      const stored = (item) => `${item.key}/${item.format}`;
      page.imageKeys = [];
      for (const item of decoded.list.items) {
        if (item.kind !== "image" || item.key === null) continue;
        page.imageKeys.push(stored(item));
        if (!item.known) knownImages.set(stored(item), item.bytes);
      }
      // An image named alone that the viewer does not have: the page is
      // shown as the server renders it, and the server is asked for the
      // image, which comes with the page again.
      const lacking = decoded.list.items.filter((item) => item.kind === "image" && item.known
        && !knownImages.has(stored(item)));
      if (lacking.length) {
        for (const item of lacking) missing.add(item.key);
        showImage(page, i, update.revision);
        continue;
      }
      page.list = decoded.list;
      for (const item of page.list.items) {
        if (item.kind === "image" && item.known) item.bytes = knownImages.get(stored(item));
      }
      if (page.img) {
        page.img.remove();
        page.img = null;
      }
      page.drawn = 0;
    } else if (decoded.kind === "error") {
      page.imageKeys = [];
      showImage(page, i, update.revision);
    }
    // A span map changes nothing that is drawn.
  }
  // A page shown as the server's image shows the figures in the fonts it
  // was rendered with: it is asked for again.
  if (figuresChanged) {
    for (let i = 0; i < pages.length; i++) {
      const page = pages[i];
      if (page && page.img && !page.list) showImage(page, i, update.revision);
    }
  }
  // The images of the lists the server sent for the pages the viewer has
  // are kept, as the server expects; the rest are dropped.
  const onPages = new Set();
  for (const page of pages) if (page) for (const key of page.imageKeys) onPages.add(key);
  for (const key of knownImages.keys()) if (!onPages.has(key)) knownImages.delete(key);
  retryFailedImages();
  if (fitting || !zoom) zoom = fitZoom();
  for (const page of pages) if (page) layoutPage(page);
  for (const entry of update.grids || []) grids[entry.page] = entry.grid;
  grids.length = update.pages;
  showGrids();
  diagnostics = update.diagnostics || [];
  overlays = update.overlays || [];
  showDiagnostics(showOverlays());
  banner.hidden = !update.banner;
  banner.textContent = update.banner || "";
  const build = [update.variant, update.version && `version ${update.version}`].filter(Boolean);
  const what = build.length ? `${build.join(", ")} (${update.target})` : update.target;
  statusLine.textContent = `${what}: ${update.pages} page${update.pages === 1 ? "" : "s"}, revision ${update.revision}`;
  redrawVisible();
  // After drawing, so that the visible pages have hashed their images.
  pruneImages();
  sendVisible();
  if (missing.size && socket && socket.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify({ type: "missing", images: [...missing] }));
  }
  missing.clear();
}

// ---------------------------------------------------------------------
// Zoom.

function zoomBy(factor) {
  fitting = false;
  const anchor = window.scrollY / Math.max(1, document.body.scrollHeight);
  setZoom(Math.min(8, Math.max(0.1, (zoom || 1) * factor)));
  window.scrollTo({ top: anchor * document.body.scrollHeight });
}

q("zoom-in").addEventListener("click", () => zoomBy(1.25));
q("zoom-out").addEventListener("click", () => zoomBy(0.8));
q("zoom-fit").addEventListener("click", () => {
  fitting = true;
  setZoom(fitZoom());
});
window.addEventListener("keydown", (event) => {
  if ((event.key || "").toLowerCase() === "g" && !event.ctrlKey && !event.metaKey && !event.altKey) {
    const target = event.target;
    if (target && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName))) return;
    setGrid(!gridShown);
    event.preventDefault();
    return;
  }
  if (!(event.ctrlKey || event.metaKey)) return;
  if (event.key === "+" || event.key === "=") zoomBy(1.25);
  else if (event.key === "-") zoomBy(0.8);
  else if (event.key === "0") { fitting = true; setZoom(fitZoom()); }
  else return;
  event.preventDefault();
});
window.addEventListener("resize", () => {
  if (fitting) setZoom(fitZoom());
  else redrawVisible();
});

connect();
