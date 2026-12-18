// Draws a step with @folio/viewer's `<folio-page>` through a MessagePort,
// without a server (#1380):
//
//     node viewer-port.cjs <the bundle, folio-viewer.js>
//
// A page in Chromium loads the bundle, defines `<folio-page>` and gives it
// one end of a MessageChannel; a stand-in core at the other end sends a
// display list in the wire format of SPEC §12.2 (a filled square and a run
// of two glyphs) and answers the element's glyph requests with masks. The
// element must report an exact paint, and its canvas must show the square
// in red and the glyphs in black where the list puts them. Exits with 1
// and a message on standard error when a check fails. Needs Node.js with
// Playwright and Chromium.
"use strict";
const fs = require("fs");
const { chromium } = require("playwright");

const bundle = fs.readFileSync(process.argv[2], "utf8");

// Runs in the page.
async function run() {
  FolioViewer.defineFolioPage();
  // The wire format, written as `folio_render::wire` writes it.
  const out = [];
  const u8 = (b) => out.push(b);
  const uint = (v) => { do { let b = v & 0x7f; v = Math.floor(v / 128); if (v) b |= 0x80; u8(b); } while (v); };
  const f32 = (v) => { const b = new Uint8Array(4); new DataView(b.buffer).setFloat32(0, v, true); out.push(...b); };
  const item = (tag, body) => { const mark = out.length; body(); const bytes = out.splice(mark); uint(tag); uint(bytes.length); out.push(...bytes); };
  u8(0x46); u8(0x44); u8(0x4c); u8(2); u8(0);
  f32(100); f32(50); uint(0); uint(0);
  uint(2);
  item(1, () => { // A red square, 10pt from the top left, 20pt wide.
    uint(0); uint(0);
    uint(5);
    u8(0); f32(10); f32(10); u8(1); f32(30); f32(10); u8(1); f32(30); f32(30); u8(1); f32(10); f32(30); u8(3);
    u8(1); u8(0); u8(255); u8(0); u8(0); u8(255);
    u8(0); u8(0);
  });
  item(0, () => { // Two glyphs of font 0 at 10pt, black, from (50, 30).
    uint(0); uint(0);
    f32(50); f32(30); uint(0); f32(10); u8(0); u8(0); u8(0); u8(0); u8(255);
    uint(0);
    uint(2);
    for (const id of [3, 4]) { uint(id); f32(10); u8(0); for (let k = 0; k < 5; k++) uint(0); }
  });
  const list = new Uint8Array(out);

  // The stand-in core: every glyph a solid square, 4 × 4 pixels per point
  // of size / 10, standing on its baseline.
  const channel = new MessageChannel();
  let requests = 0;
  const masks = (size, glyphs) => {
    const side = Math.max(1, Math.round(size / 2));
    const parts = [];
    for (const g of glyphs) {
      const [gid, sub] = g.split(".").map(Number);
      const head = new DataView(new ArrayBuffer(20));
      head.setUint16(0, gid, true); head.setUint8(2, sub);
      head.setInt32(4, 0, true); head.setInt32(8, -side, true);
      head.setUint32(12, side, true); head.setUint32(16, side, true);
      parts.push(new Uint8Array(head.buffer), new Uint8Array(side * side).fill(255));
    }
    const count = new Uint8Array(4); new DataView(count.buffer).setUint32(0, glyphs.length, true);
    const bytes = new Uint8Array(4 + parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of [count, ...parts]) { bytes.set(p, at); at += p.length; }
    return bytes;
  };
  channel.port1.onmessage = (event) => {
    const { id, size, glyphs } = event.data;
    requests++;
    channel.port1.postMessage({ type: "glyphs", id, bytes: masks(size, glyphs) });
  };

  const el = document.createElement("folio-page");
  el.style.width = "200px"; // 2 CSS pixels per point.
  document.body.append(el);
  const painted = new Promise((resolve) => {
    el.addEventListener("folio-painted", (e) => { if (e.detail.exact) resolve(e.detail); });
  });
  el.port = channel.port2;
  channel.port1.postMessage({ type: "list", bytes: list });
  const detail = await Promise.race([painted, new Promise((r) => setTimeout(() => r(null), 10000))]);
  const canvas = el.shadowRoot.querySelector("canvas");
  const px = (x, y) => [...canvas.getContext("2d").getImageData(x, y, 1, 1).data];
  // A hit on the square, in the viewport: the path, topmost.
  const box = el.getBoundingClientRect();
  const hit = el.hitTest(box.left + 40, box.top + 40);
  // A thumbnail 50 pixels wide, with glyphs of its own size.
  const resources = {
    glyphs: new FolioViewer.GlyphCache({ request: async (_font, size, part) => masks(size, part), onChange() {} }),
    images: new FolioViewer.ImageCache(() => {}),
  };
  const thumb = await FolioViewer.drawThumbnail(el.list, resources, 50);
  const tpx = (x, y) => [...thumb.canvas.getContext("2d").getImageData(x, y, 1, 1).data];
  return { detail, requests, width: canvas.width, height: canvas.height,
    square: px(40, 40), outside: px(5, 5), glyph: px(101, 58), between: px(140, 20), hit,
    thumb: { width: thumb.canvas.width, height: thumb.canvas.height, holes: thumb.holes,
      square: tpx(10, 10), outside: tpx(2, 2), glyph: tpx(25, 14) } };
}

(async () => {
  const browser = await chromium.launch();
  let failed = null;
  try {
    const page = await browser.newPage({ deviceScaleFactor: 1 });
    await page.setContent("<!doctype html><body style='margin:0'></body>");
    await page.addScriptTag({ content: bundle });
    const r = await page.evaluate(run);
    const same = (a, b) => a.every((v, i) => Math.abs(v - b[i]) <= 2);
    if (!r.detail) failed = "the element never reported an exact paint";
    else if (r.width !== 200 || r.height !== 100) failed = `the canvas is ${r.width} × ${r.height}`;
    else if (!same(r.square, [255, 0, 0, 255])) failed = `the square is ${r.square}`;
    else if (!same(r.outside, [255, 255, 255, 255])) failed = `the page is ${r.outside}`;
    else if (!same(r.glyph, [0, 0, 0, 255])) failed = `the glyph is ${r.glyph}`;
    else if (!same(r.between, [255, 255, 255, 255])) failed = `above the glyphs is ${r.between}`;
    else if (r.requests < 1) failed = "no glyphs were asked for";
    else if (JSON.stringify(r.hit) !== '[{"item":0,"glyph":null}]') failed = `the hit is ${JSON.stringify(r.hit)}`;
    else if (r.thumb.width !== 50 || r.thumb.height !== 25 || r.thumb.holes) failed = `the thumbnail is ${JSON.stringify(r.thumb)}`;
    else if (!same(r.thumb.square, [255, 0, 0, 255]) || !same(r.thumb.outside, [255, 255, 255, 255])
      || !same(r.thumb.glyph, [0, 0, 0, 255])) failed = `the thumbnail draws ${JSON.stringify(r.thumb)}`;
    console.log(JSON.stringify(r));
  } finally {
    await browser.close();
  }
  if (failed) {
    console.error(failed);
    process.exit(1);
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
