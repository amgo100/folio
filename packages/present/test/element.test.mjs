// `<folio-slide>` in Chromium: two windows of a test host, each a
// `<folio-slide>` on its own `PresentWindow`, drawn from a step a stand-in
// core gives, show the blank screen and the presenter's pointer in step,
// and a press in either reaches the core with the box the window draws
// the slide in. The page loads the package's TypeScript with its types
// stripped (`stripTypeScriptTypes`) and @folio/viewer's compiled modules,
// from a server on 127.0.0.1. Needs Playwright and its Chromium; without
// them the test is skipped.

import { test } from "node:test";
import assert from "node:assert/strict";
import { crc32, deflateSync } from "node:zlib";
import { chromium, imports, serve } from "./browser.mjs";
import { slideList } from "./lists.mjs";

const page = `<!doctype html>
${imports}
<style>body { margin: 0 } folio-slide { width: 400px } #b { width: 200px; margin-top: 20px }</style>
<folio-slide id="a" interactive></folio-slide>
<folio-slide id="b" interactive></folio-slide>
<folio-slide id="c" show="next"></folio-slide>
<script type="module">
  import { SessionController, PresentWindow } from "/present/index.ts";
  import { defineFolioSlide } from "/present/element.ts";
  defineFolioSlide();
  const list = Uint8Array.from(${JSON.stringify(slideList())});
  const second = Uint8Array.from(${JSON.stringify(slideList(50))});
  const log = [];
  // One step longer than its page: its second page is a place of its own.
  let part = 0;
  const core = {
    isStale: false,
    outline: () => ({ slides: [{ steps: 1 }] }),
    step: () => ({ width: 100, height: 50, lists: [list.slice(), second.slice()] }),
    painted: () => null,
    goTo: () => true, next: () => part === 0 && ((part = 1), true), previous: () => false,
    start() {}, pause() {}, tick() {}, key() {}, tab() {}, blur() {},
    pointer: (kind, x, y, vp) => log.push({ kind, x: (x - vp.x) / vp.width * 100, y: (y - vp.y) / vp.height * 50 }),
    frame: (took, painted) => (log.push({ frame: painted }), true),
    audience: () => ({ place: { slide: 0, step: 1, part }, now: 0, elements: [] }),
    presenter: () => ({ place: { slide: 0, step: 1, part },
      next: part === 0 ? { slide: 0, step: 1, part: 1 } : null, now: 0, elements: [], waiting: [],
      held: false, missed_count: 0, missed: [] }),
    checkLeaks: () => ({ hasErrors: false, diagnostics: "[]" }),
  };
  const controller = new SessionController(core);
  const windows = {};
  for (const [id, role] of [["a", "audience"], ["b", "presenter"]]) {
    const channel = new MessageChannel();
    if (role === "audience") controller.attachAudience(channel.port1);
    else controller.attachPresenter(channel.port1);
    windows[id] = new PresentWindow(channel.port2);
    const el = document.getElementById(id);
    el.source = { glyphs: async () => null };
    el.presentWindow = windows[id];
  }
  // A tick of the host's clock right away: a state that keeps the step
  // reaches the windows before they paint, and their paints still count.
  controller.tick(1);
  // A next-place view attached after its window had its first state: it
  // shows the second page, and nothing once that page is on screen.
  setTimeout(() => {
    const next = document.getElementById("c");
    next.source = { glyphs: async () => null };
    next.presentWindow = windows.b;
  }, 50);
  window.test = { log, windows, controller };
</script>`;

test("two <folio-slide> windows stay in step", { skip: !chromium && "Playwright's Chromium is not installed" }, async () => {
  const server = await serve(page);
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    const problems = [];
    tab.on("pageerror", (e) => problems.push(String(e)));
    tab.on("console", (m) => m.type() === "error" && problems.push(m.text()));
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    // Both windows paint, each in a frame of its own, and a paint is
    // reported; a page that failed says why.
    try {
      await tab.waitForFunction(() => window.test && window.test.log.some((e) => "frame" in e) && ["a", "b"].every((id) => {
        const canvas = document.getElementById(id).shadowRoot?.querySelector("folio-page")?.shadowRoot?.querySelector("canvas");
        if (!canvas?.width || !canvas.height) return false;
        const [, , , alpha] = canvas.getContext("2d").getImageData(canvas.width >> 1, canvas.height >> 1, 1, 1).data;
        return alpha > 0;
      }), null, { timeout: 10000 });
    } catch (error) {
      const log = await tab.evaluate(() => window.test?.log ?? null).catch(() => null);
      throw new Error(`a window did not paint, or no paint reached the core: ${error.message}; page problems ${JSON.stringify(problems)}; log ${JSON.stringify(log)}`);
    }
    // Both draw the step: red on the left half, white on the right.
    const pixels = await tab.evaluate(() => ["a", "b"].map((id) => {
      const canvas = document.getElementById(id).shadowRoot.querySelector("folio-page").shadowRoot.querySelector("canvas");
      const ctx = canvas.getContext("2d");
      const at = (fx) => [...ctx.getImageData(Math.floor(canvas.width * fx), Math.floor(canvas.height / 2), 1, 1).data];
      return [at(0.25), at(0.75)];
    }));
    for (const [left, right] of pixels) {
      assert.deepEqual(left, [255, 0, 0, 255]);
      assert.deepEqual(right, [255, 255, 255, 255]);
    }
    // The next-place view shows the step's second page (#2044), and the next
    // press brings it on screen in both windows.
    const secondPage = (id) => tab.waitForFunction((id) => {
      const canvas = document.getElementById(id).shadowRoot?.querySelector("folio-page")?.shadowRoot?.querySelector("canvas");
      if (!canvas?.width) return false;
      const at = (fx) => [...canvas.getContext("2d")
        .getImageData(Math.floor(canvas.width * fx), Math.floor(canvas.height / 2), 1, 1).data].join();
      return at(0.75) === "255,0,0,255" && at(0.25) === "255,255,255,255";
    }, id, { timeout: 10000 });
    await secondPage("c");
    await tab.evaluate(() => window.test.windows.b.send({ type: "next" }));
    await secondPage("a");
    await secondPage("b");
    // A press on the small window at three quarters of the slide reaches the
    // core as that point of the slide.
    const box = await tab.locator("#b").boundingBox();
    await tab.mouse.click(box.x + box.width * 0.75, box.y + box.height * 0.5);
    await tab.waitForFunction(() => window.test.log.filter((e) => e.kind).length >= 3);
    const presses = await tab.evaluate(() => window.test.log.filter((e) => e.kind));
    assert.deepEqual(presses.map((p) => p.kind), ["down", "up", "click"]);
    assert.ok(Math.abs(presses[0].x - 75) < 1 && Math.abs(presses[0].y - 25) < 1, JSON.stringify(presses[0]));
    // Another button than the main one presses nothing (#2120): the next
    // events are those of the click after it.
    const point = [box.x + box.width * 0.75, box.y + box.height * 0.5];
    await tab.mouse.click(...point, { button: "right" });
    await tab.mouse.click(...point);
    await tab.waitForFunction(() => window.test.log.filter((e) => e.kind).length >= 6);
    assert.deepEqual(
      await tab.evaluate(() => window.test.log.filter((e) => e.kind).map((e) => e.kind)),
      ["down", "up", "click", "down", "up", "click"],
    );
    // The presenter blanks the screen and points: both windows show it.
    await tab.evaluate(() => {
      window.test.windows.b.blank(true);
      window.test.windows.b.send({ type: "laser", at: [25, 10] });
    });
    await tab.waitForFunction(() => ["a", "b"].every((id) => {
      const root = document.getElementById(id).shadowRoot;
      return root.querySelector(".blank.on") && root.querySelector(".laser.on");
    }));
    const lasers = await tab.evaluate(() => ["a", "b"].map((id) => {
      const el = document.getElementById(id);
      const dot = el.shadowRoot.querySelector(".laser").getBoundingClientRect();
      const box = el.getBoundingClientRect();
      return [(dot.left + dot.width / 2 - box.left) / box.width, (dot.top + dot.height / 2 - box.top) / box.height];
    }));
    for (const [x, y] of lasers) {
      assert.ok(Math.abs(x - 0.25) < 0.02 && Math.abs(y - 0.2) < 0.02, JSON.stringify(lasers));
    }
    const nextHidden = await tab.evaluate(() =>
      document.getElementById("c").shadowRoot.querySelector("folio-page").classList.contains("empty"));
    assert.equal(nextHidden, true, "the next-step view shows nothing at the deck's end");
    assert.deepEqual(problems, []);
  } finally {
    await browser.close();
    server.close();
  }
});

/** A PNG of one green pixel. */
function greenPng() {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type, "latin1"), Buffer.from(data)]);
    const [length, crc] = [Buffer.alloc(4), Buffer.alloc(4)];
    length.writeUInt32BE(data.length);
    crc.writeUInt32BE(crc32(body));
    return Buffer.concat([length, body, crc]);
  };
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", [0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]), chunk("IDAT", deflateSync(Buffer.from([0, 0, 255, 0]))),
    chunk("IEND", []),
  ]);
}

const picturePage = `<!doctype html>
${imports}
<style>body { margin: 0 } folio-slide { width: 400px }</style>
<folio-slide id="a"></folio-slide>
<folio-slide id="b"></folio-slide>
<script type="module">
  import { SessionController, PresentWindow } from "/present/index.ts";
  import { defineFolioSlide } from "/present/element.ts";
  defineFolioSlide();
  const file = Uint8Array.from(${JSON.stringify([...greenPng()])});
  // The step without the picture; painted with it, under rectangles that move.
  const lists = ${JSON.stringify([slideList(), slideList(0, undefined, "00000000000000aa"), slideList(50, undefined, "00000000000000aa")])}
    .map((list) => Uint8Array.from(list));
  let painted = null;
  let files = 0;
  const state = { place: { slide: 0, step: 1 }, now: 0, elements: [] };
  const controller = new SessionController({
    outline: () => ({}), step: () => ({ width: 100, height: 50, lists: [lists[0].slice()] }),
    painted: () => painted, picture: () => (files++, file), tick() {}, frame: () => true,
    audience: () => state, presenter: () => ({ ...state, next: null, waiting: [], held: false }),
    checkLeaks: () => ({ hasErrors: false, diagnostics: "[]" }),
  });
  const channel = new MessageChannel();
  controller.attachAudience(channel.port1);
  const w = new PresentWindow(channel.port2);
  const show = (id) => {
    const el = document.getElementById(id);
    el.source = { glyphs: async () => null };
    el.presentWindow = w;
  };
  show("a");
  // Two painted pages before a frame is drawn: the second draws the
  // picture that came with the first.
  for (const at of [1, 2]) {
    painted = lists[at];
    controller.tick(at);
  }
  // A view of the window that comes later draws what the window has.
  setTimeout(() => show("b"), 100);
  window.files = () => files;
</script>`;

test("a <folio-slide> draws pictures sent before", { skip: !chromium && "Playwright's Chromium is not installed" }, async () => {
  const server = await serve(picturePage);
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    await tab.waitForFunction(() => ["a", "b"].every((id) => {
      const canvas = document.getElementById(id).shadowRoot?.querySelector("folio-page").shadowRoot.querySelector("canvas");
      if (!canvas?.width) return false;
      const { data } = canvas.getContext("2d").getImageData(canvas.width >> 1, canvas.height >> 1, 1, 1);
      return data.join() === "0,255,0,255";
    }), null, { timeout: 10000 });
    assert.equal(await tab.evaluate(() => window.files()), 1);
  } finally {
    await browser.close();
    server.close();
  }
});
