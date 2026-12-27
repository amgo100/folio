// The effects of the acceptance lesson through @folio/present (#2119): the
// real addon's session in this process, an audience and a presenter window
// in Chromium, each a `<folio-slide>`, stepped through the whole deck.
// Both must play the effects of `lesson-effects.txt`, which `folio
// present`'s test checks its views against too; a window that joins, a jump
// and a step back must play none, and a host that moves by the pages of a deck
// printed one page a slide must play every slide's transition.
//
//     node test/effects.mjs <path to folio.node> <lesson directory>
//
// `cargo test -p folio-node --test it present::` runs it where `node` is on
// the path; without Playwright and its Chromium it is skipped.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { SessionController } from "../src/index.ts";
import { chromium, imports, serve } from "./browser.mjs";
import { openSession } from "./lesson.mjs";

if (!chromium) {
  console.log("skipped: Playwright's Chromium is not installed");
  process.exit(0);
}

const { core } = openSession(...process.argv.slice(2));
const controller = new SessionController(core);
const expected = readFileSync(join(import.meta.dirname, "lesson-effects.txt"), "utf8").trim().split(/\s+/);

const page = `<!doctype html>
${imports}
<style>body { margin: 0 } folio-slide { width: 960px } #presenter { width: 480px }</style>
<folio-slide id="audience"></folio-slide>
<folio-slide id="presenter"></folio-slide>
<script type="module">
  import { PresentWindow } from "/present/index.ts";
  import { defineFolioSlide, EFFECT_EVENT } from "/present/element.ts";
  defineFolioSlide();
  const revive = (k, v) => v && v.bytes64 !== undefined ? Uint8Array.from(atob(v.bytes64), (c) => c.charCodeAt(0)) : v;
  const played = window.played = [];
  const ports = window.ports = {};
  window.join = (id, role) => {
    let el = document.getElementById(id);
    if (!el) document.body.append(el = Object.assign(document.createElement("folio-slide"), { id }));
    el.addEventListener(EFFECT_EVENT, (e) => played.push({ id, at: performance.now(), ...e.detail }));
    const listeners = [];
    ports[id] = { deliver: (text) => { const data = JSON.parse(text, revive); for (const l of listeners) l({ data }); } };
    el.source = {
      glyphs: async (font, size, part) => {
        const text = await window.glyphs(font, size, part);
        return text === null ? null : Uint8Array.from(atob(text), (c) => c.charCodeAt(0));
      },
    };
    el.presentWindow = new PresentWindow({
      postMessage: () => {}, addEventListener: (_type, listener) => listeners.push(listener),
    });
    return window.attach(id, role);
  };
  window.ready = true;
</script>`;

const base64 = (bytes) => Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64");
const server = await serve(page);
const browser = await chromium.launch();
try {
  const tab = await browser.newPage({ viewport: { width: 1000, height: 900 } });
  const problems = [];
  tab.on("pageerror", (e) => problems.push(String(e)));
  tab.on("console", (m) => m.type() === "error" && problems.push(m.text()));
  await tab.exposeFunction("glyphs", (font, size, part) => {
    const bytes = core.glyphs(font, size, part);
    return bytes && base64(bytes);
  });
  // Messages reach the page in the order they were sent.
  let sent = Promise.resolve();
  await tab.exposeFunction("attach", (id, role) => {
    const port = {
      postMessage: (message) => {
        const text = JSON.stringify(message, function (k, v) {
          const raw = this[k];
          return raw instanceof Uint8Array ? { bytes64: base64(raw) } : v;
        });
        sent = sent.then(() => tab.evaluate(([id, text]) => window.ports[id].deliver(text), [id, text]));
      },
      addEventListener: () => {},
    };
    if (role === "audience") controller.attachAudience(port);
    else controller.attachPresenter(port);
  });
  await tab.goto(`http://127.0.0.1:${server.address().port}/`);
  await tab.waitForFunction(() => window.ready);
  // Waits until the windows show where the deck is and nothing plays.
  const settle = async () => {
    await sent;
    await tab.waitForTimeout(120);
    await tab.waitForFunction(() => {
      const last = new Map(window.played.map((r) => [r.id, r.phase]));
      return [...last.values()].every((phase) => ["end", "stopped", "error"].includes(phase));
    }, null, { timeout: 20000 });
  };
  const move = async (command) => {
    controller.command(command);
    await settle();
  };
  const taken = async () => tab.evaluate(() => window.played.splice(0));

  // A window that joins in the middle shows its place at once, and so does
  // every one after a jump and a step back.
  await tab.evaluate(() => window.join("audience", "audience"));
  await settle();
  await move({ type: "goTo", slide: 3, step: 1 });
  await tab.evaluate(() => window.join("presenter", "presenter"));
  await settle();
  await move({ type: "previous" });
  await move({ type: "goTo", slide: 0, step: 1 });
  assert.deepEqual(await taken(), [], "a join, a jump or a step back played an effect");

  // Forward through the deck.
  while (core.presenter().next) await move({ type: "next" });
  const reports = await taken();
  for (const id of ["audience", "presenter"]) {
    const mine = reports.filter((r) => r.id === id);
    assert.deepEqual(mine.filter((r) => r.phase === "error"), []);
    const names = mine.filter((r) => r.phase === "start")
      .flatMap((r) => r.effects.filter((e) => !e.startsWith("emphasis-from:")));
    assert.deepEqual(names, expected, `the ${id} window's effects`);
  }
  // Both windows start each change together: within a few frames of each
  // other, as they draw on one page here.
  const starts = (id) => reports.filter((r) => r.id === id && r.phase === "start").map((r) => r.at);
  const other = starts("presenter");
  const apart = starts("audience").map((at, i) => Math.abs(at - other[i]));
  assert.ok(Math.max(...apart) < 250, `the windows start ${Math.max(...apart).toFixed(0)} ms apart`);
  // The effects uncover the page once they end.
  await move({ type: "goTo", slide: 0, step: 1 });
  assert.ok(await tab.evaluate(() => ["audience", "presenter"].every((id) =>
    document.getElementById(id).shadowRoot.querySelector(".effects").hidden)));
  // By the pages of a deck printed one page a slide: each slide at its last
  // step, the move marked as one forward.
  await taken();
  const { slides } = core.outline();
  for (let slide = 1; slide < slides.length; slide++) {
    await move({ type: "goTo", slide, step: slides[slide].steps, forward: true });
  }
  const entered = (await taken()).filter((r) => r.id === "audience" && r.phase === "start").flatMap((r) => r.effects);
  assert.deepEqual(entered, expected.filter((e) => e.startsWith("transition:")), "every slide's transition");
  assert.deepEqual(problems, []);
  console.log(`ok: ${expected.length} effects in each window`);
} finally {
  await browser.close();
  server.close();
}
